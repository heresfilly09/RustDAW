//! Sample-accurate playback into the engine.
//!
//! The sequencer works in 96 PPQ ticks. The engine works in absolute samples
//! and drains an event queue block by block. This layer joins the two:
//! `Arrangement::events` resolves the notes of every clip, `TempoMap` turns
//! their ticks into milliseconds, and the sample rate turns those into sample
//! positions.
//!
//! `PlaybackScheduler::schedule` returns a standalone
//! `EventQueue<NoteEvent>`. `PlaybackScheduler::schedule_into` pushes the same
//! events into `Engine::schedule_note`, so the engine owns and dispatches them
//! through its note sink during `render_block_into`.
//!
//! Note-on and note-off have the same `note_id`, so a sink can pair them. The
//! queue keeps the engine ordering rule: sample first, then insertion.
//!
//! The note keeps its clip track, and the engine sends a note to the
//! instrument on that channel. `Engine::set_channel_instrument` therefore
//! selects the sound of a pattern clip. A channel without an instrument uses
//! the engine default instrument.
//!
//! The sample position is `round(ms * rate / 1000)`. The reference tempo map
//! stores milliseconds per tick; its rounding at the device boundary is not
//! recovered, so the rounding mode is candidate.
//!
//! See `08-sequencer.md` section 9.

pub use rustdaw_engine::{NoteEvent, NoteEventKind};

use rustdaw_engine::{Engine, EventQueue};

use crate::{
    pattern::{Arrangement, PatternBank},
    tempo::TempoMap,
    SequencerError, Tick,
};

/// Lowest sample rate that the playback layer accepts.
pub const MIN_SAMPLE_RATE: u32 = 8_000;

/// Highest sample rate that the playback layer accepts.
pub const MAX_SAMPLE_RATE: u32 = 384_000;

/// Turns arrangement notes into engine sample events.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackScheduler {
    sample_rate: u32,
    tempo: TempoMap,
}

impl PlaybackScheduler {
    /// Build a scheduler for a sample rate and a tempo map.
    pub fn new(sample_rate: u32, tempo: TempoMap) -> Result<Self, SequencerError> {
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&sample_rate) {
            return Err(SequencerError::InvalidSampleRate(sample_rate));
        }
        Ok(Self { sample_rate, tempo })
    }

    /// Sample rate in Hz.
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The tempo map.
    pub const fn tempo(&self) -> &TempoMap {
        &self.tempo
    }

    /// Absolute sample of a tick. A tick at or below zero maps to sample zero.
    pub fn sample_at(&self, tick: Tick) -> u64 {
        if tick <= 0 {
            return 0;
        }
        let milliseconds = self.tempo.ticks_to_ms(tick);
        (milliseconds * f64::from(self.sample_rate) / 1_000.0).round() as u64
    }

    /// Schedule every note that starts before `until_tick` into a new queue.
    ///
    /// The queue starts at sample zero and holds each full note. A note that
    /// starts before the end and ends after it keeps its off event; an event
    /// is never cut at the horizon.
    pub fn schedule(
        &self,
        bank: &PatternBank,
        arrangement: &Arrangement,
        until_tick: Tick,
    ) -> Result<EventQueue<NoteEvent>, SequencerError> {
        let mut queue = EventQueue::new();
        for (sample, event) in self.collect(bank, arrangement, until_tick)? {
            queue.push(sample, event)?;
        }
        Ok(queue)
    }

    /// Schedule every note that starts before `until_tick` into the engine.
    ///
    /// The engine must not have rendered past the first event. Returns the
    /// number of notes, not the number of events.
    pub fn schedule_into(
        &self,
        engine: &mut Engine,
        bank: &PatternBank,
        arrangement: &Arrangement,
        until_tick: Tick,
    ) -> Result<usize, SequencerError> {
        let events = self.collect(bank, arrangement, until_tick)?;
        let notes = events.len() / 2;
        for (sample, event) in events {
            engine.schedule_note(sample, event)?;
        }
        Ok(notes)
    }

    fn collect(
        &self,
        bank: &PatternBank,
        arrangement: &Arrangement,
        until_tick: Tick,
    ) -> Result<Vec<(u64, NoteEvent)>, SequencerError> {
        if until_tick < 0 {
            return Err(SequencerError::InvalidTick(until_tick));
        }
        if until_tick == 0 {
            return Ok(Vec::new());
        }
        let mut events = Vec::new();
        for (index, event) in arrangement
            .events(bank, 0, until_tick)?
            .into_iter()
            .enumerate()
        {
            let end = event.tick.saturating_add(event.length);
            let on_sample = self.sample_at(event.tick);
            let off_sample = self.sample_at(end).max(on_sample + 1);
            let note_id = index as u64 + 1;
            let note = NoteEvent {
                kind: NoteEventKind::On,
                tick: event.tick,
                track: event.track,
                pattern: event.pattern,
                key: event.key,
                velocity: event.velocity,
                pan: event.pan,
                pitch: event.pitch,
                slide: event.slide,
                porta: event.porta,
                note_id,
            };
            events.push((on_sample, note));
            events.push((
                off_sample,
                NoteEvent {
                    kind: NoteEventKind::Off,
                    tick: end,
                    velocity: 0,
                    ..note
                },
            ));
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        note::Note,
        pattern::{Clip, Pattern, PatternBank},
        BAR_TICKS,
    };
    use rustdaw_engine::graph::Constant;
    use rustdaw_engine::{
        AudioBlock, DeviceConfig, Lane, LaneSet, NoteEventKind as EngineNoteKind, NoteSink,
    };
    use rustdaw_instruments::{
        DrumMachine, DrumPad, FmSynth, Sample, Sampler, SamplerLayer, SubSynth, SynthParams,
    };
    use std::sync::{Arc, Mutex};

    fn single_note_clip() -> (PatternBank, Arrangement) {
        let mut bank = PatternBank::new();
        let id = bank.create("sine", 1).unwrap();
        let pattern: &mut Pattern = bank.get_mut(id).unwrap();
        pattern
            .notes
            .add(Note::new(60, 0, 96).unwrap().with_velocity(127).unwrap())
            .unwrap();
        let mut arrangement = Arrangement::new(1).unwrap();
        arrangement
            .add_clip(Clip::new(id, 0, 0, 96, 0).unwrap())
            .unwrap();
        (bank, arrangement)
    }

    fn clip_fixture() -> (PatternBank, Arrangement) {
        let mut bank = PatternBank::new();
        let id = bank.create("clip", 1).unwrap();
        let pattern: &mut Pattern = bank.get_mut(id).unwrap();
        pattern.notes.add(Note::new(60, 0, 48).unwrap()).unwrap();
        pattern.notes.add(Note::new(64, 24, 24).unwrap()).unwrap();
        pattern.notes.add(Note::new(67, 48, 48).unwrap()).unwrap();
        let mut arrangement = Arrangement::new(1).unwrap();
        arrangement
            .add_clip(Clip::new(id, 0, 0, BAR_TICKS, 0).unwrap())
            .unwrap();
        (bank, arrangement)
    }

    #[test]
    fn ticks_convert_to_samples_at_48k() {
        let scheduler = PlaybackScheduler::new(48_000, TempoMap::new(120.0).unwrap()).unwrap();
        assert_eq!(scheduler.sample_rate(), 48_000);
        assert_eq!(scheduler.sample_at(0), 0);
        assert_eq!(scheduler.sample_at(1), 250);
        assert_eq!(scheduler.sample_at(24), 6_000);
        assert_eq!(scheduler.sample_at(48), 12_000);
        assert_eq!(scheduler.sample_at(96), 24_000);
    }

    #[test]
    fn a_tempo_change_moves_the_sample_position() {
        let mut tempo = TempoMap::new(120.0).unwrap();
        tempo.add(96, 60.0).unwrap();
        let scheduler = PlaybackScheduler::new(48_000, tempo).unwrap();
        assert_eq!(scheduler.sample_at(96), 24_000);
        assert_eq!(scheduler.sample_at(192), 72_000);
    }

    #[test]
    fn a_clip_across_a_tempo_change_keeps_block_offsets() {
        let mut bank = PatternBank::new();
        let id = bank.create("tempo", 1).unwrap();
        let pattern: &mut Pattern = bank.get_mut(id).unwrap();
        pattern.notes.add(Note::new(60, 0, 48).unwrap()).unwrap();
        pattern.notes.add(Note::new(64, 96, 48).unwrap()).unwrap();
        let mut arrangement = Arrangement::new(1).unwrap();
        arrangement
            .add_clip(Clip::new(id, 0, 0, BAR_TICKS, 0).unwrap())
            .unwrap();
        let mut tempo = TempoMap::new(120.0).unwrap();
        tempo.add(96, 60.0).unwrap();
        let scheduler = PlaybackScheduler::new(48_000, tempo).unwrap();
        let mut queue = scheduler.schedule(&bank, &arrangement, 192).unwrap();

        let first = queue.drain_block(0, 8_192).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].at, 0);
        let second = queue.drain_block(8_192, 8_192).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].at, 12_000);
        assert_eq!(second[0].offset_in(8_192, 8_192), Some(3_808));
        let third = queue.drain_block(16_384, 8_192).unwrap();
        assert_eq!(third.len(), 1);
        assert_eq!(third[0].at, 24_000);
        assert_eq!(third[0].offset_in(16_384, 8_192), Some(7_616));
        let late = queue.drain_block(24_576, 49_152).unwrap();
        assert_eq!(late.len(), 1);
        assert_eq!(late[0].at, 48_000);
        assert_eq!(late[0].offset_in(24_576, 49_152), Some(23_424));
    }

    #[test]
    fn sample_rate_range_is_checked() {
        let tempo = TempoMap::new(120.0).unwrap();
        assert_eq!(
            PlaybackScheduler::new(0, tempo.clone()),
            Err(SequencerError::InvalidSampleRate(0))
        );
        assert_eq!(
            PlaybackScheduler::new(400_000, tempo),
            Err(SequencerError::InvalidSampleRate(400_000))
        );
    }

    #[test]
    fn one_pattern_clip_lands_in_engine_blocks() {
        let (bank, arrangement) = clip_fixture();
        let scheduler = PlaybackScheduler::new(48_000, TempoMap::new(120.0).unwrap()).unwrap();
        let mut queue = scheduler.schedule(&bank, &arrangement, BAR_TICKS).unwrap();
        assert_eq!(queue.read_sample(), 0);

        let first = queue.drain_block(0, 8_192).unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].at, 0);
        assert_eq!(first[0].offset_in(0, 8_192), Some(0));
        assert_eq!(first[0].data.kind, NoteEventKind::On);
        assert_eq!(first[0].data.key, 60);
        assert_eq!(first[1].at, 6_000);
        assert_eq!(first[1].offset_in(0, 8_192), Some(6_000));
        assert_eq!(first[1].data.key, 64);
        assert_ne!(first[0].data.note_id, first[1].data.note_id);
        let first_ids = [first[0].data.note_id, first[1].data.note_id];

        let second = queue.drain_block(8_192, 8_192).unwrap();
        assert_eq!(second.len(), 3);
        assert_eq!(second[0].at, 12_000);
        assert_eq!(second[0].offset_in(8_192, 8_192), Some(3_808));
        assert_eq!(second[0].data.kind, NoteEventKind::Off);
        assert_eq!(second[0].data.key, 60);
        assert_eq!(second[1].data.kind, NoteEventKind::Off);
        assert_eq!(second[1].data.key, 64);
        assert_eq!(second[2].data.kind, NoteEventKind::On);
        assert_eq!(second[2].data.key, 67);
        assert_eq!(second[0].data.note_id, first_ids[0]);
        assert_eq!(second[1].data.note_id, first_ids[1]);

        let third = queue.drain_block(16_384, 8_192).unwrap();
        assert_eq!(third.len(), 1);
        assert_eq!(third[0].at, 24_000);
        assert_eq!(third[0].offset_in(16_384, 8_192), Some(7_616));
        assert_eq!(third[0].data.kind, NoteEventKind::Off);
        assert_eq!(third[0].data.key, 67);
        assert!(queue.is_empty());
        assert_eq!(queue.read_sample(), 24_576);
    }

    #[test]
    fn one_pattern_clip_plays_through_a_real_engine() {
        let (bank, arrangement) = clip_fixture();
        let scheduler = PlaybackScheduler::new(48_000, TempoMap::new(120.0).unwrap()).unwrap();
        let mut lanes = LaneSet::new(1, 512).unwrap();
        let mut lane = Lane::new("silent", 1, 512).unwrap();
        lane.add(Constant::new(0.0)).unwrap();
        lanes.add(lane).unwrap();
        let config = DeviceConfig::new(48_000, 1, 512).unwrap();
        let mut engine = Engine::new(config, lanes, 1).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        engine.set_note_sink(CollectNotes {
            seen: Arc::clone(&seen),
        });
        assert_eq!(
            scheduler
                .schedule_into(&mut engine, &bank, &arrangement, BAR_TICKS)
                .unwrap(),
            3
        );

        let mut block = AudioBlock::new(1, 512).unwrap();
        let mut absolute = Vec::new();
        for index in 0..47_u64 {
            engine.render_next(&mut block).unwrap();
            let seen = seen.lock().unwrap();
            while absolute.len() < seen.len() {
                let (offset, event) = seen[absolute.len()];
                absolute.push((index * 512 + offset as u64, event));
            }
        }
        assert_eq!(absolute.len(), 6);
        let samples: Vec<u64> = absolute.iter().map(|(sample, _)| *sample).collect();
        assert_eq!(samples, [0, 6_000, 12_000, 12_000, 12_000, 24_000]);
        assert_eq!(absolute[0].1.kind, EngineNoteKind::On);
        assert_eq!(absolute[0].1.key, 60);
        assert_eq!(absolute[1].1.key, 64);
        assert_eq!(absolute[2].1.kind, EngineNoteKind::Off);
        assert_eq!(absolute[2].1.key, 60);
        assert_eq!(absolute[3].1.key, 64);
        assert_eq!(absolute[4].1.kind, EngineNoteKind::On);
        assert_eq!(absolute[4].1.key, 67);
        assert_eq!(absolute[5].1.kind, EngineNoteKind::Off);
        assert_eq!(absolute[5].1.key, 67);
        assert_eq!(absolute[2].1.note_id, absolute[0].1.note_id);
        assert_eq!(absolute[3].1.note_id, absolute[1].1.note_id);
    }

    #[test]
    fn one_pattern_clip_renders_sine_audio() {
        let (bank, arrangement) = single_note_clip();
        let scheduler = PlaybackScheduler::new(48_000, TempoMap::new(120.0).unwrap()).unwrap();
        let mut lanes = LaneSet::new(1, 512).unwrap();
        let mut lane = Lane::new("silent", 1, 512).unwrap();
        lane.add(Constant::new(0.0)).unwrap();
        lanes.add(lane).unwrap();
        let config = DeviceConfig::new(48_000, 1, 512).unwrap();
        let mut engine = Engine::new(config, lanes, 1).unwrap();
        engine.set_sine_instrument(0.5);
        assert_eq!(
            scheduler
                .schedule_into(&mut engine, &bank, &arrangement, 96)
                .unwrap(),
            1
        );

        let mut block = AudioBlock::new(1, 512).unwrap();
        let mut samples = Vec::new();
        for _ in 0..47 {
            block.clear();
            engine.render_next(&mut block).unwrap();
            samples.extend_from_slice(block.channel(0));
        }
        assert_eq!(samples.len(), 24_064);
        let frequency = 440.0 * 2.0_f64.powf((60.0 - 69.0) / 12.0);
        let step = std::f64::consts::TAU * frequency / 48_000.0;
        for (index, sample) in samples[..24_000].iter().enumerate() {
            let expected = (index as f64 * step).sin() as f32 * 0.5;
            assert!(
                (sample - expected).abs() < 1e-5,
                "sample {index}: {sample} != {expected}"
            );
        }
        assert!(samples[24_000..].iter().all(|&sample| sample == 0.0));
    }

    #[test]
    fn one_pattern_clip_renders_overlapping_sine_audio() {
        let (bank, arrangement) = clip_fixture();
        let scheduler = PlaybackScheduler::new(48_000, TempoMap::new(120.0).unwrap()).unwrap();
        let mut lanes = LaneSet::new(1, 512).unwrap();
        let mut lane = Lane::new("silent", 1, 512).unwrap();
        lane.add(Constant::new(0.0)).unwrap();
        lanes.add(lane).unwrap();
        let config = DeviceConfig::new(48_000, 1, 512).unwrap();
        let mut engine = Engine::new(config, lanes, 1).unwrap();
        engine.set_sine_instrument(0.25);
        assert_eq!(
            scheduler
                .schedule_into(&mut engine, &bank, &arrangement, BAR_TICKS)
                .unwrap(),
            3
        );

        let mut block = AudioBlock::new(1, 512).unwrap();
        let mut samples = Vec::new();
        for _ in 0..47 {
            block.clear();
            engine.render_next(&mut block).unwrap();
            samples.extend_from_slice(block.channel(0));
        }
        assert_eq!(samples.len(), 24_064);
        let voices = [(0, 12_000, 60), (6_000, 12_000, 64), (12_000, 24_000, 67)];
        let amplitude = 0.25 * 100.0 / 127.0;
        for (index, sample) in samples[..24_000].iter().enumerate() {
            let mut expected = 0.0;
            for &(start, end, key) in &voices {
                if index >= start && index < end {
                    let frequency = 440.0 * 2.0_f64.powf((f64::from(key) - 69.0) / 12.0);
                    let step = std::f64::consts::TAU * frequency / 48_000.0;
                    expected += (step * (index - start) as f64).sin();
                }
            }
            let expected = (expected * amplitude) as f32;
            assert!(
                (sample - expected).abs() < 1e-5,
                "sample {index}: {sample} != {expected}"
            );
        }
        assert!(samples[24_000..].iter().all(|&sample| sample == 0.0));
    }

    fn silent_engine(frames: usize) -> Engine {
        let mut lanes = LaneSet::new(1, frames).unwrap();
        let mut lane = Lane::new("silent", 1, frames).unwrap();
        lane.add(Constant::new(0.0)).unwrap();
        lanes.add(lane).unwrap();
        let config = DeviceConfig::new(48_000, 1, frames).unwrap();
        Engine::new(config, lanes, 1).unwrap()
    }

    fn render_all(engine: &mut Engine, frames: usize, blocks: usize) -> Vec<f32> {
        let mut block = AudioBlock::new(1, frames).unwrap();
        let mut samples = Vec::new();
        for _ in 0..blocks {
            block.clear();
            engine.render_next(&mut block).unwrap();
            samples.extend_from_slice(block.channel(0));
        }
        samples
    }

    fn drum_machine() -> DrumMachine {
        let mut machine = DrumMachine::new(48_000).unwrap();
        let sample = machine
            .add_sample(Sample::new(vec![1.0, 0.5, 0.25, 0.0], 48_000, 60).unwrap())
            .unwrap();
        for (pad_index, note) in [(0usize, 60u8), (1, 64), (2, 67)] {
            let mut pad = DrumPad::new(note);
            pad.sample = Some(sample);
            machine.set_pad(pad_index, pad).unwrap();
        }
        machine
    }

    #[test]
    fn one_pattern_clip_renders_through_the_chosen_channel_instrument() {
        let (bank, arrangement) = clip_fixture();
        let scheduler = PlaybackScheduler::new(48_000, TempoMap::new(120.0).unwrap()).unwrap();
        let mut engine = silent_engine(512);
        engine.set_channel_instrument(0, drum_machine()).unwrap();
        assert_eq!(
            scheduler
                .schedule_into(&mut engine, &bank, &arrangement, BAR_TICKS)
                .unwrap(),
            3
        );

        let samples = render_all(&mut engine, 512, 47);
        let level = 100.0 / 127.0;
        assert!((samples[0] - level).abs() < 1e-6);
        assert!((samples[1] - 0.5 * level).abs() < 1e-6);
        assert!((samples[2] - 0.25 * level).abs() < 1e-6);
        assert_eq!(samples[3], 0.0);
        assert!(samples[4..6_000].iter().all(|sample| *sample == 0.0));
        assert!((samples[6_000] - level).abs() < 1e-6);
        assert!((samples[12_000] - level).abs() < 1e-6);
        assert!(samples[24_000..].iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn every_built_in_instrument_renders_the_clip() {
        for name in ["synth", "sampler", "drums", "fm"] {
            let (bank, arrangement) = clip_fixture();
            let scheduler = PlaybackScheduler::new(48_000, TempoMap::new(120.0).unwrap()).unwrap();
            let mut engine = silent_engine(512);
            match name {
                "synth" => engine
                    .set_channel_instrument(
                        0,
                        SubSynth::new(48_000, SynthParams::default()).unwrap(),
                    )
                    .unwrap(),
                "sampler" => {
                    let mut sampler = Sampler::new(48_000).unwrap();
                    let data: Vec<f32> = (0..4_800)
                        .map(|index| (index as f32 / 48.0).sin() * 0.5)
                        .collect();
                    let sample = sampler
                        .add_sample(Sample::new(data, 48_000, 60).unwrap())
                        .unwrap();
                    sampler.add_layer(SamplerLayer::new(sample)).unwrap();
                    engine.set_channel_instrument(0, sampler).unwrap();
                }
                "drums" => engine.set_channel_instrument(0, drum_machine()).unwrap(),
                "fm" => engine
                    .set_channel_instrument(0, FmSynth::new(48_000).unwrap())
                    .unwrap(),
                other => panic!("unexpected instrument {other}"),
            }
            assert_eq!(
                scheduler
                    .schedule_into(&mut engine, &bank, &arrangement, BAR_TICKS)
                    .unwrap(),
                3
            );
            let samples = render_all(&mut engine, 512, 47);
            assert!(
                samples[..24_000].iter().any(|sample| sample.abs() > 1e-4),
                "{name} rendered silence for a pattern clip"
            );
            assert!(samples.iter().all(|sample| sample.is_finite()));
        }
    }

    struct CollectNotes {
        seen: Arc<Mutex<Vec<(usize, NoteEvent)>>>,
    }

    impl NoteSink for CollectNotes {
        fn handle(&mut self, event: &NoteEvent, offset: usize) {
            self.seen.lock().unwrap().push((offset, *event));
        }
    }

    #[test]
    fn the_horizon_keeps_the_note_off() {
        let (bank, arrangement) = clip_fixture();
        let scheduler = PlaybackScheduler::new(48_000, TempoMap::new(120.0).unwrap()).unwrap();
        let mut queue = scheduler.schedule(&bank, &arrangement, 24).unwrap();
        let events = queue.drain_block(0, 32_768).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].data.kind, NoteEventKind::On);
        assert_eq!(events[1].data.kind, NoteEventKind::Off);
        assert_eq!(events[1].at, 12_000);
    }

    #[test]
    fn an_empty_or_negative_range_is_handled() {
        let (bank, arrangement) = clip_fixture();
        let scheduler = PlaybackScheduler::new(48_000, TempoMap::new(120.0).unwrap()).unwrap();
        let mut empty = scheduler.schedule(&bank, &arrangement, 0).unwrap();
        assert!(empty.drain_block(0, 128).unwrap().is_empty());
        assert!(matches!(
            scheduler.schedule(&bank, &arrangement, -1),
            Err(SequencerError::InvalidTick(-1))
        ));
    }
}
