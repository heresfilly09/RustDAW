//! One block engine that joins the six layers.
//!
//! `Engine` owns the lane set, the sample clock, the control and note queues,
//! the note sink, the block pool and the PDC. It dispatches scheduled notes at
//! their block offset, applies scheduled lane gains at the block start, renders
//! the lanes, aligns the lanes and returns one block. `open_device` connects
//! the same path to the CPAL callback.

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

/// The block engine.
pub struct Engine {
    config: DeviceConfig,
    lanes: LaneSet,
    schedule: EventQueue<EngineEvent>,
    notes: EventQueue<NoteEvent>,
    note_sink: Box<dyn NoteSink>,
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
        let mut lanes = lanes;
        lanes.enable_latency_compensation()?;
        lanes.prepare(workers)?;
        let pool = BufferPool::new(config.channels, config.block_frames)?;
        Ok(Self {
            config,
            lanes,
            schedule: EventQueue::new(),
            notes: EventQueue::new(),
            note_sink: Box::new(NullNoteSink),
            instrument: None,
            clock: SampleClock::new(config.sample_rate),
            workers,
            pool,
        })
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

    /// Output latency after PDC, in samples.
    pub fn latency(&self) -> u32 {
        self.lanes.latency()
    }

    /// Schedule a lane gain at an absolute sample.
    pub fn schedule_gain(&mut self, at: u64, lane: usize, gain: f32) -> Result<u64, EngineError> {
        self.schedule.push(at, EngineEvent::LaneGain { lane, gain })
    }

    /// Schedule a note event at an absolute sample.
    pub fn schedule_note(&mut self, at: u64, note: NoteEvent) -> Result<u64, EngineError> {
        self.notes.push(at, note)
    }

    /// Replace the note sink. The sink is called on the render thread.
    pub fn set_note_sink(&mut self, sink: impl NoteSink + 'static) {
        self.note_sink = Box::new(sink);
    }

    /// Set the instrument that renders scheduled notes into the block. The
    /// instrument must use the engine sample rate.
    pub fn set_instrument(&mut self, instrument: impl Instrument + 'static) {
        self.instrument = Some(Box::new(instrument));
    }

    /// Install the built-in sine instrument at the engine sample rate.
    pub fn set_sine_instrument(&mut self, gain: f32) {
        let mut instrument = SineInstrument::at_rate(self.config.sample_rate);
        instrument.set_gain(gain);
        self.instrument = Some(Box::new(instrument));
    }

    /// Remove the instrument. Notes still reach the note sink.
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
        let Self {
            lanes,
            schedule,
            notes,
            note_sink,
            instrument,
            workers,
            ..
        } = self;
        let note_events = notes.drain_block(context.start_sample, context.frames)?;
        for event in note_events {
            if let Some(offset) = event.offset_in(context.start_sample, context.frames) {
                note_sink.handle(&event.data, offset);
                if let Some(instrument) = instrument.as_mut() {
                    instrument.note(&event.data, offset);
                }
            }
        }
        let events = schedule.drain_block(context.start_sample, context.frames)?;
        for event in events {
            match event.data {
                EngineEvent::LaneGain { lane, gain } => lanes.set_gain(lane, gain)?,
            }
        }
        lanes.render(context, output, *workers)?;
        if let Some(instrument) = instrument.as_mut() {
            instrument.render(output)?;
        }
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

    #[test]
    fn engine_enables_pdc_and_locks_lane_adds() {
        let mut lanes = LaneSet::new(1, 4).unwrap();
        lanes.add(lane(1.0)).unwrap();
        let mut delayed = Lane::new("delayed", 1, 4).unwrap();
        delayed.add(Constant::new(1.0)).unwrap();
        delayed.add(Delayed).unwrap();
        lanes.add(delayed).unwrap();
        let mut engine = Engine::new(DeviceConfig::new(48_000, 1, 4).unwrap(), lanes, 1).unwrap();
        assert_eq!(engine.latency(), 2);

        let lanes = engine.lanes_mut();
        let result = lanes.add(lane(1.0));
        assert_eq!(result, Err(EngineError::LatencyLocked));
    }
}
