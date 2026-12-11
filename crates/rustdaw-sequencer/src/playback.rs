//! Sample-accurate playback into the engine event queue.
//!
//! The sequencer works in 96 PPQ ticks. The engine works in absolute samples
//! and drains an `EventQueue` block by block. This layer joins the two:
//! `Arrangement::events` resolves the notes of every clip, `TempoMap` turns
//! their ticks into milliseconds, and the sample rate turns those into sample
//! positions. The result is one `rustdaw_engine::EventQueue<NoteEvent>`.
//!
//! The queue is filled once, then drained by the engine at each block. Note-on
//! and note-off have the same `note_id`, so a consumer can pair them. The
//! queue keeps the engine ordering rule: sample first, then insertion.
//!
//! The sample position is `round(ms * rate / 1000)`. The reference tempo map
//! stores milliseconds per tick; its rounding at the device boundary is not
//! recovered, so the rounding mode is candidate.
//!
//! See `08-sequencer.md` section 9.

use rustdaw_engine::EventQueue;

use crate::{
    pattern::{Arrangement, PatternBank},
    tempo::TempoMap,
    SequencerError, Tick,
};

/// Lowest sample rate that the playback layer accepts.
pub const MIN_SAMPLE_RATE: u32 = 8_000;

/// Highest sample rate that the playback layer accepts.
pub const MAX_SAMPLE_RATE: u32 = 384_000;

/// Note-on or note-off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteEventKind {
    /// The note starts.
    On,
    /// The note ends.
    Off,
}

/// One note event at an absolute sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoteEvent {
    /// On or off.
    pub kind: NoteEventKind,
    /// Musical position in ticks.
    pub tick: Tick,
    /// Track index.
    pub track: u32,
    /// Source pattern id.
    pub pattern: u32,
    /// MIDI key.
    pub key: u8,
    /// Attack velocity. It is zero on an off event.
    pub velocity: u8,
    /// Pan -64..=64.
    pub pan: i8,
    /// Pitch offset in cents.
    pub pitch: f32,
    /// Slide flag.
    pub slide: bool,
    /// Portamento flag.
    pub porta: bool,
    /// Pairs the on and the off of one note.
    pub note_id: u64,
}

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

    /// Schedule every note that starts before `until_tick`.
    ///
    /// The queue starts at sample zero and holds the full note. A note that
    /// starts before the end and ends after it keeps its off event; an event
    /// is never cut at the horizon. Drain the queue block by block with
    /// `EventQueue::drain_block`.
    pub fn schedule(
        &self,
        bank: &PatternBank,
        arrangement: &Arrangement,
        until_tick: Tick,
    ) -> Result<EventQueue<NoteEvent>, SequencerError> {
        if until_tick < 0 {
            return Err(SequencerError::InvalidTick(until_tick));
        }
        let mut queue = EventQueue::new();
        if until_tick == 0 {
            return Ok(queue);
        }
        for (index, event) in arrangement
            .events(bank, 0, until_tick)?
            .into_iter()
            .enumerate()
        {
            let end = event.tick.saturating_add(event.length);
            let on_sample = self.sample_at(event.tick);
            let off_sample = self.sample_at(end).max(on_sample + 1);
            let note_id = index as u64 + 1;
            queue.push(
                on_sample,
                NoteEvent {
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
                },
            )?;
            queue.push(
                off_sample,
                NoteEvent {
                    kind: NoteEventKind::Off,
                    tick: end,
                    track: event.track,
                    pattern: event.pattern,
                    key: event.key,
                    velocity: 0,
                    pan: event.pan,
                    pitch: event.pitch,
                    slide: event.slide,
                    porta: event.porta,
                    note_id,
                },
            )?;
        }
        Ok(queue)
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
