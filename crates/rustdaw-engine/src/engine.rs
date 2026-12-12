//! One block engine that joins the six layers.
//!
//! `Engine` owns the lane set, the sample clock, the control and note queues,
//! the note sink, the block pool, the PDC and the channel instruments. It
//! dispatches scheduled notes at their block offset, applies scheduled lane
//! gains at the block start, renders every channel instrument into its own
//! block, then mixes the lanes and the instrument blocks through one PDC. So
//! an insert chain on a channel is delayed and aligned against the lanes.
//! `open_device` connects the same path to the CPAL callback.
//!
//! A note goes to the instrument on its `track` channel. A channel without an
//! instrument uses the default instrument, so an unassigned note still
//! sounds.
//!
//! The input list and the PDC are fixed at the first render, or in
//! `start_routing` before the device opens. Install and clear channel
//! instruments before that point; a later change returns `LatencyLocked`.

use crate::buffer::{AudioBlock, BufferPool};
use crate::device::{CpalDevice, DeviceConfig, StreamHandle};
use crate::graph::BlockContext;
use crate::instrument::{Instrument, SineInstrument};
use crate::notes::{NoteEvent, NoteSink, NullNoteSink};
use crate::render::LaneSet;
use crate::schedule::{EventQueue, SampleClock};
use crate::EngineError;

/// A control event that the engine can apply at a sample position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EngineEvent {
    /// Set one lane's post-chain gain.
    LaneGain {
        /// Lane index.
        lane: usize,
        /// Linear gain.
        gain: f32,
    },
}

/// Instrument channel slots in one engine.
pub const MAX_INSTRUMENT_CHANNELS: usize = 64;

/// The block engine.
pub struct Engine {
    config: DeviceConfig,
    lanes: LaneSet,
    schedule: EventQueue<EngineEvent>,
    notes: EventQueue<NoteEvent>,
    note_sink: Box<dyn NoteSink>,
    channel_instruments: [Option<Box<dyn Instrument>>; MAX_INSTRUMENT_CHANNELS],
    channel_blocks: [Option<AudioBlock>; MAX_INSTRUMENT_CHANNELS],
    channel_slot: [Option<usize>; MAX_INSTRUMENT_CHANNELS],
    render_blocks: Vec<AudioBlock>,
    isolate_channel_instruments: bool,
    default_block: Option<AudioBlock>,
    default_slot: usize,
    routing_started: bool,
    instrument: Option<Box<dyn Instrument>>,
    clock: SampleClock,
    workers: usize,
    pool: BufferPool,
}

impl Engine {
    /// Build an engine. The lane shape must match the device block.
    pub fn new(config: DeviceConfig, lanes: LaneSet, workers: usize) -> Result<Self, EngineError> {
        config.validate()?;
        if workers == 0 {
            return Err(EngineError::ZeroWorkers);
        }
        if lanes.shape() != (config.channels, config.block_frames) {
            return Err(EngineError::ShapeMismatch {
                expected_channels: config.channels,
                expected_frames: config.block_frames,
                actual_channels: lanes.shape().0,
                actual_frames: lanes.shape().1,
            });
        }
        let pool = BufferPool::new(config.channels, config.block_frames)?;
        Ok(Self {
            config,
            lanes,
            schedule: EventQueue::new(),
            notes: EventQueue::new(),
            note_sink: Box::new(NullNoteSink),
            channel_instruments: [const { None }; MAX_INSTRUMENT_CHANNELS],
            channel_blocks: [const { None }; MAX_INSTRUMENT_CHANNELS],
            channel_slot: [None; MAX_INSTRUMENT_CHANNELS],
            render_blocks: Vec::new(),
            isolate_channel_instruments: false,
            default_block: Some(AudioBlock::new(config.channels, config.block_frames)?),
            default_slot: 0,
            routing_started: false,
            instrument: None,
            clock: SampleClock::new(config.sample_rate),
            workers,
            pool,
        })
    }

    /// Build the input list, the PDC and the worker pool. This is called by
    /// the first render and by `open_device`. It is idempotent.
    pub fn start_routing(&mut self) -> Result<(), EngineError> {
        if self.routing_started {
            return Ok(());
        }
        if self.lanes.is_empty() {
            return Err(EngineError::NoLanes);
        }
        if !self.isolate_channel_instruments {
            for channel in 0..MAX_INSTRUMENT_CHANNELS {
                let Some(instrument) = self.channel_instruments[channel].as_ref() else {
                    continue;
                };
                let latency = instrument.latency();
                let block = self.channel_blocks[channel].take().ok_or_else(|| {
                    EngineError::Worker(format!("channel {channel} has no render block"))
                })?;
                self.lanes.add_input(latency)?;
                self.channel_slot[channel] = Some(self.render_blocks.len());
                self.render_blocks.push(block);
            }
            let default = self
                .default_block
                .take()
                .ok_or_else(|| EngineError::Worker("default input has no block".into()))?;
            self.lanes.add_input(0)?;
            self.default_slot = self.render_blocks.len();
            self.render_blocks.push(default);
        }
        self.lanes.enable_latency_compensation()?;
        self.lanes.prepare(self.workers)?;
        self.routing_started = true;
        Ok(())
    }

    /// True when the input list and the PDC are fixed.
    pub const fn routing_started(&self) -> bool {
        self.routing_started
    }

    /// Keep channel instruments out of the mixed output. The caller reads each
    /// channel block with [`Self::channel_block`] and processes it separately.
    /// Call this before routing starts.
    pub fn set_channel_instruments_isolated(&mut self, isolated: bool) -> Result<(), EngineError> {
        if self.routing_started {
            return Err(EngineError::LatencyLocked);
        }
        self.isolate_channel_instruments = isolated;
        Ok(())
    }

    /// The last rendered block of one channel instrument, when isolated.
    pub fn channel_block(&self, channel: usize) -> Option<&AudioBlock> {
        self.channel_blocks.get(channel)?.as_ref()
    }

    /// Device block shape.
    pub const fn config(&self) -> DeviceConfig {
        self.config
    }

    /// The lane set.
    pub const fn lanes(&self) -> &LaneSet {
        &self.lanes
    }

    /// Mutable lane access for construction-time wiring.
    pub fn lanes_mut(&mut self) -> &mut LaneSet {
        &mut self.lanes
    }

    /// Current sample clock.
    pub const fn clock(&self) -> SampleClock {
        self.clock
    }

    /// Output latency after PDC, in samples. Before routing starts this is
    /// the longest lane or installed channel instrument.
    pub fn latency(&self) -> u32 {
        let channel = self
            .channel_instruments
            .iter()
            .flatten()
            .map(|instrument| instrument.latency())
            .max()
            .unwrap_or(0);
        self.lanes.latency().max(channel)
    }

    /// Schedule a lane gain at an absolute sample.
    pub fn schedule_gain(&mut self, at: u64, lane: usize, gain: f32) -> Result<u64, EngineError> {
        self.schedule.push(at, EngineEvent::LaneGain { lane, gain })
    }

    /// Reserve room for future note events before playback starts.
    pub fn reserve_notes(&mut self, additional: usize) {
        self.notes.reserve(additional);
    }

    /// Schedule a note event at an absolute sample.
    pub fn schedule_note(&mut self, at: u64, note: NoteEvent) -> Result<u64, EngineError> {
        self.notes.push(at, note)
    }

    /// Move the clock and both event queues to a sample and reset voices.
    ///
    /// The next `render_next` starts at `sample`. Every queued note is dropped;
    /// the caller schedules the new timeline after this call. The installed
    /// instruments reset their voices, so a stop or seek does not leave a
    /// sustained note behind.
    pub fn seek_playback(&mut self, sample: u64) {
        self.schedule.seek(sample);
        self.notes.seek(sample);
        self.clock.set_position(sample);
        for instrument in self.channel_instruments.iter_mut().flatten() {
            instrument.reset();
        }
        if let Some(instrument) = &mut self.instrument {
            instrument.reset();
        }
    }

    /// Replace the note sink. The sink is called on the render thread.
    pub fn set_note_sink(&mut self, sink: impl NoteSink + 'static) {
        self.note_sink = Box::new(sink);
    }

    /// Set the default instrument. It renders the notes of every channel
    /// that has no instrument of its own. The instrument must use the engine
    /// sample rate.
    pub fn set_instrument(&mut self, instrument: impl Instrument + 'static) {
        self.instrument = Some(Box::new(instrument));
    }

    /// Set the instrument for one channel. A note whose `track` equals the
    /// channel index goes to this instrument. Up to `MAX_INSTRUMENT_CHANNELS`
    /// channels hold one instrument each.
    pub fn set_channel_instrument(
        &mut self,
        channel: usize,
        instrument: impl Instrument + 'static,
    ) -> Result<(), EngineError> {
        if channel >= MAX_INSTRUMENT_CHANNELS {
            return Err(EngineError::InvalidInstrumentChannel(channel));
        }
        if self.routing_started {
            return Err(EngineError::LatencyLocked);
        }
        if self.channel_blocks[channel].is_none() {
            self.channel_blocks[channel] = Some(AudioBlock::new(
                self.config.channels,
                self.config.block_frames,
            )?);
        }
        self.channel_instruments[channel] = Some(Box::new(instrument));
        Ok(())
    }

    /// Remove the instrument of one channel. Its notes fall back to the
    /// default instrument. This is refused after routing starts.
    pub fn clear_channel_instrument(&mut self, channel: usize) -> Result<(), EngineError> {
        if channel >= MAX_INSTRUMENT_CHANNELS {
            return Err(EngineError::InvalidInstrumentChannel(channel));
        }
        if self.routing_started {
            return Err(EngineError::LatencyLocked);
        }
        self.channel_instruments[channel] = None;
        self.channel_blocks[channel] = None;
        Ok(())
    }

    /// True when the channel holds an instrument.
    pub fn has_channel_instrument(&self, channel: usize) -> bool {
        self.channel_instruments
            .get(channel)
            .is_some_and(Option::is_some)
    }

    /// Install the built-in sine instrument at the engine sample rate.
    pub fn set_sine_instrument(&mut self, gain: f32) {
        let mut instrument = SineInstrument::at_rate(self.config.sample_rate);
        instrument.set_gain(gain);
        self.instrument = Some(Box::new(instrument));
    }

    /// Remove the default instrument. Notes still reach the note sink and the
    /// channel instruments.
    pub fn clear_instrument(&mut self) {
        self.instrument = None;
    }

    /// Render one block at an explicit sample position.
    pub fn render_block_into(
        &mut self,
        context: &BlockContext,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        if context.frames != self.config.block_frames {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.config.channels,
                expected_frames: self.config.block_frames,
                actual_channels: output.channels(),
                actual_frames: context.frames,
            });
        }
        self.start_routing()?;
        let Self {
            lanes,
            schedule,
            notes,
            note_sink,
            channel_instruments,
            channel_blocks,
            channel_slot,
            render_blocks,
            isolate_channel_instruments,
            default_slot,
            instrument,
            workers,
            ..
        } = self;
        let note_events = notes.drain_block(context.start_sample, context.frames)?;
        for event in note_events {
            if let Some(offset) = event.offset_in(context.start_sample, context.frames) {
                note_sink.handle(&event.data, offset);
                let channel = event.data.track as usize;
                let target = channel_instruments
                    .get_mut(channel)
                    .and_then(Option::as_mut)
                    .or(instrument.as_mut());
                if let Some(target) = target {
                    target.note(&event.data, offset);
                }
            }
        }
        let events = schedule.drain_block(context.start_sample, context.frames)?;
        for event in events {
            match event.data {
                EngineEvent::LaneGain { lane, gain } => lanes.set_gain(lane, gain)?,
            }
        }
        if *isolate_channel_instruments {
            for (channel, instrument) in channel_instruments.iter_mut().enumerate() {
                let Some(instrument) = instrument else {
                    continue;
                };
                let block = channel_blocks
                    .get_mut(channel)
                    .and_then(Option::as_mut)
                    .ok_or_else(|| {
                        EngineError::Worker(format!("channel {channel} has no render block"))
                    })?;
                block.clear();
                instrument.render(block)?;
            }
            lanes.render_mixed(context, output, *workers, &[])?;
            return Ok(());
        }
        for (channel, instrument) in channel_instruments.iter_mut().enumerate() {
            let Some(instrument) = instrument else {
                continue;
            };
            let slot = channel_slot[channel].ok_or_else(|| {
                EngineError::Worker(format!("channel {channel} has no input slot"))
            })?;
            render_blocks[slot].clear();
            instrument.render(&mut render_blocks[slot])?;
        }
        let default = render_blocks
            .get_mut(*default_slot)
            .ok_or_else(|| EngineError::Worker("default input slot is missing".into()))?;
        default.clear();
        if let Some(instrument) = instrument.as_mut() {
            instrument.render(default)?;
        }
        lanes.render_mixed(context, output, *workers, render_blocks)?;
        Ok(())
    }

    /// Acquire a pooled block and render at an explicit sample position.
    pub fn render_block(&mut self, context: &BlockContext) -> Result<AudioBlock, EngineError> {
        let mut out = self.pool.acquire()?;
        self.render_block_into(context, &mut out)?;
        Ok(out)
    }

    /// Render the next block at the internal clock position.
    pub fn render_next(&mut self, output: &mut AudioBlock) -> Result<(), EngineError> {
        let context = BlockContext::new(
            self.config.sample_rate,
            self.config.block_frames,
            self.clock.position(),
        );
        let result = self.render_block_into(&context, output);
        self.clock.advance(self.config.block_frames);
        result
    }

    /// Open the default CPAL device and render this engine.
    pub fn open_device(mut self) -> Result<StreamHandle, EngineError> {
        self.start_routing()?;
        let config = self.config;
        CpalDevice::open_default(config, move |block| {
            if self.render_next(block).is_err() {
                block.clear();
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Constant, Inputs, Processor};
    use crate::notes::NoteEventKind;
    use crate::render::Lane;
    use std::sync::{Arc, Mutex};

    struct Delayed;

    impl Processor for Delayed {
        fn process(
            &mut self,
            _context: &BlockContext,
            inputs: Inputs<'_>,
            output: &mut AudioBlock,
        ) -> Result<(), EngineError> {
            if inputs.len() != 1 {
                return Err(EngineError::InputCount {
                    expected: 1,
                    actual: inputs.len(),
                });
            }
            output.copy_from(&inputs[0])
        }

        fn latency(&self) -> u32 {
            2
        }
    }

    fn lane(value: f32) -> Lane {
        let mut lane = Lane::new("lane", 1, 4).unwrap();
        lane.add(Constant::new(value)).unwrap();
        lane
    }

    fn engine(value: f32, workers: usize) -> Engine {
        let mut lanes = LaneSet::new(1, 4).unwrap();
        lanes.add(lane(value)).unwrap();
        Engine::new(DeviceConfig::new(48_000, 1, 4).unwrap(), lanes, workers).unwrap()
    }

    #[test]
    fn engine_applies_sample_scheduled_gain() {
        let mut engine = engine(1.0, 1);
        engine.schedule_gain(4, 0, 0.5).unwrap();
        let mut first = AudioBlock::new(1, 4).unwrap();
        engine
            .render_block_into(&BlockContext::new(48_000, 4, 0), &mut first)
            .unwrap();
        assert_eq!(first.channel(0), &[1.0; 4]);

        let mut second = AudioBlock::new(1, 4).unwrap();
        engine
            .render_block_into(&BlockContext::new(48_000, 4, 4), &mut second)
            .unwrap();
        assert_eq!(second.channel(0), &[0.5; 4]);
    }

    #[test]
    fn seek_playback_moves_the_clock_and_stops_voices() {
        let mut engine = engine(0.0, 1);
        engine
            .set_channel_instrument(0, SineInstrument::new(48_000).unwrap())
            .unwrap();
        let note = NoteEvent {
            kind: NoteEventKind::On,
            tick: 0,
            track: 0,
            pattern: 1,
            key: 69,
            velocity: 127,
            pan: 0,
            pitch: 0.0,
            slide: false,
            porta: false,
            note_id: 1,
        };
        engine.schedule_note(0, note).unwrap();
        let mut first = AudioBlock::new(1, 4).unwrap();
        engine.render_next(&mut first).unwrap();
        assert!(first.channel(0).iter().any(|sample| *sample != 0.0));

        engine.seek_playback(8);
        assert_eq!(engine.clock().position(), 8);
        let mut silent = AudioBlock::new(1, 4).unwrap();
        engine.render_next(&mut silent).unwrap();
        assert_eq!(silent.channel(0), &[0.0; 4]);

        engine.schedule_note(12, note).unwrap();
        let mut again = AudioBlock::new(1, 4).unwrap();
        engine.render_next(&mut again).unwrap();
        assert!(again.channel(0).iter().any(|sample| *sample != 0.0));
    }

    #[test]
    fn engine_dispatches_notes_inside_the_block() {
        use std::sync::{Arc, Mutex};

        struct Collect(Arc<Mutex<Vec<(usize, u8, u64)>>>);
        impl NoteSink for Collect {
            fn handle(&mut self, event: &NoteEvent, offset: usize) {
                self.0
                    .lock()
                    .unwrap()
                    .push((offset, event.key, event.note_id));
            }
        }

        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut engine = engine(0.0, 1);
        engine.set_note_sink(Collect(Arc::clone(&seen)));
        let note = |kind, key, note_id| NoteEvent {
            kind,
            tick: 0,
            track: 0,
            pattern: 1,
            key,
            velocity: 100,
            pan: 0,
            pitch: 0.0,
            slide: false,
            porta: false,
            note_id,
        };
        engine
            .schedule_note(2, note(NoteEventKind::On, 60, 7))
            .unwrap();
        engine
            .schedule_note(5, note(NoteEventKind::Off, 60, 7))
            .unwrap();

        let mut block = AudioBlock::new(1, 4).unwrap();
        engine.render_next(&mut block).unwrap();
        block.clear();
        engine.render_next(&mut block).unwrap();
        assert_eq!(*seen.lock().unwrap(), [(2, 60, 7), (1, 60, 7)]);
    }

    #[test]
    fn engine_tracks_clock_and_pool() {
        let mut engine = engine(0.25, 2);
        let mut first = AudioBlock::new(1, 4).unwrap();
        engine.render_next(&mut first).unwrap();
        assert_eq!(engine.clock().position(), 4);
        assert_eq!(first.channel(0), &[0.25; 4]);
        let second = engine
            .render_block(&BlockContext::new(48_000, 4, 4))
            .unwrap();
        assert_eq!(second.channel(0), &[0.25; 4]);
    }

    #[test]
    fn engine_aligns_lanes_at_output() {
        let mut lanes = LaneSet::new(1, 4).unwrap();
        lanes.add(lane(1.0)).unwrap();
        let mut delayed = Lane::new("delayed", 1, 4).unwrap();
        delayed.add(Constant::new(2.0)).unwrap();
        delayed.add(Delayed).unwrap();
        lanes.add(delayed).unwrap();
        let mut engine = Engine::new(DeviceConfig::new(48_000, 1, 4).unwrap(), lanes, 2).unwrap();

        let first = engine
            .render_block(&BlockContext::new(48_000, 4, 0))
            .unwrap();
        assert_eq!(first.channel(0), &[2.0, 2.0, 3.0, 3.0]);
        let second = engine
            .render_block(&BlockContext::new(48_000, 4, 4))
            .unwrap();
        assert_eq!(second.channel(0), &[3.0; 4]);
    }

    struct Spy(Arc<Mutex<Vec<u8>>>);

    impl Instrument for Spy {
        fn note(&mut self, event: &NoteEvent, _offset: usize) {
            self.0.lock().unwrap().push(event.key);
        }

        fn render(&mut self, _output: &mut AudioBlock) -> Result<(), EngineError> {
            Ok(())
        }
    }

    fn track_note(key: u8, track: u32) -> NoteEvent {
        NoteEvent {
            kind: NoteEventKind::On,
            tick: 0,
            track,
            pattern: 1,
            key,
            velocity: 100,
            pan: 0,
            pitch: 0.0,
            slide: false,
            porta: false,
            note_id: u64::from(key),
        }
    }

    #[test]
    fn channel_instrument_takes_only_its_track() {
        let mut engine = engine(0.0, 1);
        let seen = Arc::new(Mutex::new(Vec::new()));
        engine
            .set_channel_instrument(1, Spy(Arc::clone(&seen)))
            .unwrap();
        engine.set_sine_instrument(0.5);
        engine.schedule_note(0, track_note(60, 0)).unwrap();
        engine.schedule_note(0, track_note(64, 1)).unwrap();
        engine.schedule_note(0, track_note(67, 2)).unwrap();

        let mut block = AudioBlock::new(1, 4).unwrap();
        engine.render_next(&mut block).unwrap();
        assert_eq!(*seen.lock().unwrap(), [64]);
        assert!(block.channel(0).iter().any(|sample| *sample != 0.0));
    }

    #[test]
    fn channel_instrument_index_is_checked() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut engine = engine(0.0, 1);
        assert_eq!(
            engine.set_channel_instrument(MAX_INSTRUMENT_CHANNELS, Spy(Arc::clone(&seen))),
            Err(EngineError::InvalidInstrumentChannel(
                MAX_INSTRUMENT_CHANNELS
            ))
        );
        assert_eq!(
            engine.clear_channel_instrument(MAX_INSTRUMENT_CHANNELS),
            Err(EngineError::InvalidInstrumentChannel(
                MAX_INSTRUMENT_CHANNELS
            ))
        );
        assert!(!engine.has_channel_instrument(0));
        engine.set_channel_instrument(0, Spy(seen)).unwrap();
        assert!(engine.has_channel_instrument(0));
        engine.clear_channel_instrument(0).unwrap();
        assert!(!engine.has_channel_instrument(0));
    }

    #[test]
    fn engine_enables_pdc_and_locks_lane_adds() {
        let mut lanes = LaneSet::new(1, 4).unwrap();
        lanes.add(lane(1.0)).unwrap();
        let mut delayed = Lane::new("delayed", 1, 4).unwrap();
        delayed.add(Constant::new(1.0)).unwrap();
        delayed.add(Delayed).unwrap();
        lanes.add(delayed).unwrap();
        let mut engine = Engine::new(DeviceConfig::new(48_000, 1, 4).unwrap(), lanes, 1).unwrap();
        let mut out = AudioBlock::new(1, 4).unwrap();
        engine
            .render_block_into(&BlockContext::new(48_000, 4, 0), &mut out)
            .unwrap();
        assert!(engine.routing_started());
        assert_eq!(engine.latency(), 2);

        let lanes = engine.lanes_mut();
        let result = lanes.add(lane(1.0));
        assert_eq!(result, Err(EngineError::LatencyLocked));
    }

    /// Writes one sample at its reported latency, so a test can see whether
    /// the PDC moves the other channels to meet it.
    struct Impulse {
        delay: u32,
    }

    impl Instrument for Impulse {
        fn note(&mut self, _event: &NoteEvent, _offset: usize) {}

        fn render(&mut self, output: &mut AudioBlock) -> Result<(), EngineError> {
            let frame = self.delay as usize;
            if frame < output.frames() {
                output.channel_mut(0)[frame] += 1.0;
            }
            Ok(())
        }

        fn latency(&self) -> u32 {
            self.delay
        }
    }

    fn impulse_engine(frames: usize) -> Engine {
        let mut lanes = LaneSet::new(1, frames).unwrap();
        let mut silent = Lane::new("silent", 1, frames).unwrap();
        silent.add(Constant::new(0.0)).unwrap();
        lanes.add(silent).unwrap();
        Engine::new(DeviceConfig::new(48_000, 1, frames).unwrap(), lanes, 1).unwrap()
    }

    #[test]
    fn channel_insert_latency_aligns_with_lanes() {
        let mut engine = impulse_engine(8);
        engine
            .set_channel_instrument(0, Impulse { delay: 4 })
            .unwrap();
        engine
            .set_channel_instrument(1, Impulse { delay: 0 })
            .unwrap();

        let mut block = AudioBlock::new(1, 8).unwrap();
        engine
            .render_block_into(&BlockContext::new(48_000, 8, 0), &mut block)
            .unwrap();
        assert_eq!(block.channel(0), &[0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn default_instrument_joins_the_same_alignment() {
        let mut engine = impulse_engine(8);
        engine.set_instrument(Impulse { delay: 0 });
        engine
            .set_channel_instrument(0, Impulse { delay: 4 })
            .unwrap();

        let mut block = AudioBlock::new(1, 8).unwrap();
        engine
            .render_block_into(&BlockContext::new(48_000, 8, 0), &mut block)
            .unwrap();
        assert_eq!(block.channel(0), &[0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn a_channel_instrument_is_fixed_after_routing_starts() {
        let mut engine = engine(0.0, 1);
        engine
            .set_channel_instrument(0, Impulse { delay: 2 })
            .unwrap();
        let mut block = AudioBlock::new(1, 4).unwrap();
        engine.render_next(&mut block).unwrap();

        assert_eq!(
            engine.set_channel_instrument(1, Impulse { delay: 0 }),
            Err(EngineError::LatencyLocked)
        );
        assert_eq!(
            engine.clear_channel_instrument(0),
            Err(EngineError::LatencyLocked)
        );
        assert_eq!(engine.latency(), 2);
    }
}
