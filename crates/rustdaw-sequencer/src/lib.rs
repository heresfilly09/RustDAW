#![forbid(unsafe_code)]
//! Sequencer and piano roll model from `reference-engine.dll`.
//!
//! The reference runs at 96 ticks per quarter note. Its tempo map stores
//! 44-byte records with milliseconds per tick, its MIDI file parser shares one
//! event base with five subclasses, and its piano roll, pattern, step and
//! recording layers are separate classes over one note store.
//!
//! This crate keeps those layers:
//!
//! - `event`: MIDI wire codec, running status, clock and song position.
//! - `tempo`: 96 PPQ tempo points and tick-to-millisecond conversion.
//! - `note`: the note record and the sorted note set.
//! - `piano_roll`: view geometry and index-based note editing.
//! - `lanes`: velocity and controller lanes.
//! - `quantize`: grid, strength, scopes and groove.
//! - `pattern`: patterns, clips and arrangement playback.
//! - `step`: the step grid and burn-to-pattern.
//! - `record`: MIDI recording, loop takes and commit.
//! - `playback`: tick-to-sample scheduling into the engine event queue.
//!
//! The crate is safe: it has no FFI and no raw pointer.
//!
//! See `docs/re-notes/08-sequencer.md`.

pub mod event;
pub mod lanes;
pub mod note;
pub mod pattern;
pub mod piano_roll;
pub mod playback;
pub mod quantize;
pub mod rack;
pub mod record;
pub mod step;
pub mod tempo;

pub use event::{MidiClockReceiver, MidiDecoder, MidiEncoder, MidiEvent, MidiMessage};
pub use lanes::{ControllerLane, VelocityLane};
pub use note::{is_black_key, note_name, Note, NoteSet, KEY_COUNT};
pub use pattern::{Arrangement, Clip, Pattern, PatternBank, PlayEvent};
pub use piano_roll::{NoteEditor, PianoRollView, Rect};
pub use playback::{NoteEvent, NoteEventKind, PlaybackScheduler};
pub use quantize::{quantize_notes, snap_floor, snap_tick, Grid, GrooveTemplate, QuantizeOptions};
pub use record::{MidiRecorder, RecordMode};
pub use step::{Step, StepRow, StepSequencer};
pub use tempo::{TempoMap, TempoPoint};

use core::fmt;

/// One sequencer position in ticks. The reference uses a 96 PPQ grid.
pub type Tick = i64;

/// Ticks per quarter note, read from the reference global at `0x15D03CC`.
pub const PPQ: Tick = 96;

/// Ticks in one 4/4 bar.
pub const BAR_TICKS: Tick = PPQ * 4;

/// MIDI wire clock pulses per quarter note.
pub const MIDI_CLOCK_PPQN: Tick = 24;

/// Ticks in one MIDI clock pulse. 96 PPQ / 24 PPQN = 4.
pub const TICKS_PER_CLOCK: Tick = PPQ / MIDI_CLOCK_PPQN;

/// One step of a sixteenth-note grid.
pub const TICKS_PER_STEP: Tick = PPQ / 4;

/// A sequencer error. It names the rejected value.
#[derive(Debug, Clone, PartialEq)]
pub enum SequencerError {
    /// A note key is outside 0..=127.
    InvalidKey(u8),
    /// A MIDI value is outside its 7-bit range.
    InvalidVelocity(u8),
    /// A tick is negative.
    InvalidTick(Tick),
    /// A note length is below one tick.
    InvalidLength(Tick),
    /// A grid resolution is zero or negative.
    InvalidGrid(Tick),
    /// A quantize strength is outside 0..=1.
    InvalidStrength(f32),
    /// A tempo is zero, negative or not finite.
    InvalidTempo(f64),
    /// A sample rate is outside the playback range.
    InvalidSampleRate(u32),
    /// A step index is outside the grid.
    InvalidStep(usize),
    /// A loop range is empty or outside the step grid.
    InvalidLoop {
        /// First step.
        start: usize,
        /// Exclusive end step.
        end: usize,
    },
    /// A MIDI channel is above 15.
    InvalidChannel(u8),
    /// A controller number is above 127.
    InvalidController(u8),
    /// A track index is outside the arrangement.
    InvalidTrack(u32),
    /// A pattern id is zero.
    InvalidPattern(u32),
    /// A pattern id is already in the bank.
    DuplicatePattern(u32),
    /// A clip points at a pattern that is not in the bank.
    UnknownPattern(u32),
    /// Two clips overlap on one track.
    Overlap {
        /// Track of the new clip.
        track: u32,
        /// Start tick of the new clip.
        tick: Tick,
    },
    /// A note index is not in the set.
    NoteNotFound(usize),
    /// A note has a pan or pitch outside its range.
    InvalidNote,
    /// A step gate is outside 1..=100 percent.
    InvalidGate(u8),
    /// A velocity lane does not match the note count.
    LaneMismatch {
        /// Captured values.
        values: usize,
        /// Notes in the set.
        notes: usize,
    },
    /// A note-off arrived without an open note of that key.
    NoteOffWithoutOn(u8),
    /// Recording is not active.
    NotRecording,
    /// A MIDI message or recorder rule failed.
    Midi(String),
    /// The engine event queue refused a playback event.
    Engine(rustdaw_engine::EngineError),
}

impl fmt::Display for SequencerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKey(key) => write!(f, "invalid note key {key}"),
            Self::InvalidVelocity(value) => write!(f, "invalid MIDI value {value}"),
            Self::InvalidTick(tick) => write!(f, "invalid tick {tick}"),
            Self::InvalidLength(length) => write!(f, "invalid note length {length}"),
            Self::InvalidGrid(ticks) => write!(f, "invalid grid of {ticks} ticks"),
            Self::InvalidStrength(value) => write!(f, "invalid quantize strength {value}"),
            Self::InvalidTempo(bpm) => write!(f, "invalid tempo {bpm}"),
            Self::InvalidSampleRate(rate) => write!(f, "invalid sample rate {rate}"),
            Self::InvalidStep(index) => write!(f, "invalid step {index}"),
            Self::InvalidLoop { start, end } => {
                write!(f, "invalid step loop {start}..{end}")
            }
            Self::InvalidChannel(channel) => write!(f, "invalid MIDI channel {channel}"),
            Self::InvalidController(controller) => {
                write!(f, "invalid MIDI controller {controller}")
            }
            Self::InvalidTrack(track) => write!(f, "invalid track {track}"),
            Self::InvalidPattern(id) => write!(f, "invalid pattern id {id}"),
            Self::DuplicatePattern(id) => write!(f, "pattern {id} is already in the bank"),
            Self::UnknownPattern(id) => write!(f, "pattern {id} is not in the bank"),
            Self::Overlap { track, tick } => {
                write!(f, "clip overlaps on track {track} at tick {tick}")
            }
            Self::NoteNotFound(index) => write!(f, "note index {index} is not in the set"),
            Self::InvalidNote => f.write_str("note pan or pitch is outside its range"),
            Self::InvalidGate(gate) => write!(f, "invalid step gate {gate}"),
            Self::LaneMismatch { values, notes } => {
                write!(f, "velocity lane has {values} values for {notes} notes")
            }
            Self::NoteOffWithoutOn(key) => write!(f, "note-off for key {key} without note-on"),
            Self::NotRecording => f.write_str("MIDI recording is not active"),
            Self::Midi(message) => write!(f, "MIDI error: {message}"),
            Self::Engine(error) => write!(f, "playback error: {error}"),
        }
    }
}

impl From<rustdaw_engine::EngineError> for SequencerError {
    fn from(error: rustdaw_engine::EngineError) -> Self {
        Self::Engine(error)
    }
}

impl std::error::Error for SequencerError {}
