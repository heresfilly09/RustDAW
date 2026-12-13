#![forbid(unsafe_code)]
//! Built-in instruments from `reference-engine.dll`.
//!
//! The reference hosts generators as channels over the plugin rack
//! (`TChanPlugin` 336 B / 34 slots, `TExPlugin` 312 B / 34 slots) and renders
//! them through the mixer voices. The generator editors and the DSP blocks
//! live in the engine:
//!
//! - `DSP_MEnvelope`: `TCustomMEnvelope` 160 B / 16 slots, `TMEnvelope`
//!   208 B / 16 slots, `TMLFO` 240 B / 16 slots, `TMMap` 200 B / 17 slots and
//!   `TArticulator` 56 B / 8 slots.
//! - `TS404`: `TTS404` 256 B / 0 slots, with `TMixVoice404` 688 B / 17 slots.
//! - `DSP_FFTFilter`: `TFFTFilter` 96 B / 0 slots.
//! - `Instruments`: `TChanWAVSample` 1176 B / 3 slots over `TWAVSample` 376 B.
//! - `StepSeq`: `TStepSeqForm` 2704 B / 129 slots; `Patterns`: `TSSGrid`
//!   8992 B / 59 slots.
//!
//! This crate keeps the instruments behind the engine `Instrument` boundary:
//!
//! - `synth`: the two-oscillator subtractive voice.
//! - `sampler`: key, velocity and round-robin sample layers.
//! - `drums`: sixteen pads with gain, pan, tune, decay and choke groups.
//! - `fm`: six sine operators with eight algorithms.
//!
//! The crate is safe: it has no FFI and no raw pointer. The render calls do
//! not allocate. See `docs/re-notes/11-instruments.md`.

pub mod common;
pub mod drums;
pub mod fm;
pub mod presets;
pub mod sampler;
pub mod synth;

pub use common::{midi_hz, pan_gains, sample_rate_for, Adsr, AdsrState, Waveform};
pub use drums::{DrumMachine, DrumPad, MAX_PADS};
pub use fm::{FmAlgorithm, FmOperator, FmSynth, ALGORITHMS, OPERATORS};
pub use presets::preset_instrument;
pub use sampler::{Sample, Sampler, SamplerLayer};
pub use synth::{FilterType, LfoTarget, SubSynth, SynthParams};

use core::fmt;

/// Polyphony of every instrument in this crate.
pub const MAX_VOICES: usize = 16;

/// Note events that one block can hold per instrument.
pub const MAX_PENDING: usize = 64;

/// An instrument error. It names the rejected value.
#[derive(Clone, Debug, PartialEq)]
pub enum InstrumentError {
    /// A sample rate is outside `8000..=384000`.
    InvalidSampleRate(u32),
    /// A parameter is outside its range or is not finite.
    InvalidValue {
        /// Parameter name.
        field: &'static str,
        /// Rejected value.
        value: f32,
    },
    /// A coarse tune is outside `-24..=24` semitones.
    InvalidTuning {
        /// Parameter name.
        field: &'static str,
        /// Rejected semitone value.
        semitones: i8,
    },
    /// A MIDI key is above 127.
    InvalidKey(u8),
    /// A sample has no frames.
    EmptySample,
    /// A loop range is empty, too short or outside the sample.
    InvalidLoop {
        /// First frame.
        start: usize,
        /// Exclusive end frame.
        end: usize,
        /// Sample length in frames.
        len: usize,
    },
    /// A layer or pad points at a sample that is not in the instrument.
    UnknownSample(usize),
    /// The instrument holds its maximum sample count.
    TooManySamples(usize),
    /// The sampler holds its maximum layer count.
    TooManyLayers(usize),
    /// A round-robin group is outside `0..16`.
    InvalidGroup(u8),
    /// A key zone is reversed or outside MIDI.
    InvalidKeyRange {
        /// Low key.
        low: u8,
        /// High key.
        high: u8,
    },
    /// A velocity zone is reversed or outside MIDI.
    InvalidVelocityRange {
        /// Low velocity.
        low: u8,
        /// High velocity.
        high: u8,
    },
    /// A pad index is outside the pad array.
    InvalidPad(usize),
    /// A trigger velocity is zero or above 127.
    InvalidVelocity(u8),
    /// Two pads use the same MIDI note.
    DuplicatePadNote(u8),
    /// An FM algorithm index is outside the table.
    InvalidAlgorithm(usize),
    /// An FM operator index is outside the operator array.
    InvalidOperator(usize),
}

impl fmt::Display for InstrumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSampleRate(rate) => write!(f, "invalid sample rate {rate}"),
            Self::InvalidValue { field, value } => write!(f, "invalid {field} value {value}"),
            Self::InvalidTuning { field, semitones } => {
                write!(f, "invalid {field} coarse tune {semitones}")
            }
            Self::InvalidKey(key) => write!(f, "invalid MIDI key {key}"),
            Self::EmptySample => f.write_str("sample has no frames"),
            Self::InvalidLoop { start, end, len } => {
                write!(f, "invalid loop {start}..{end} for {len} frames")
            }
            Self::UnknownSample(index) => write!(f, "sample {index} is not loaded"),
            Self::TooManySamples(limit) => write!(f, "sample limit {limit} reached"),
            Self::TooManyLayers(limit) => write!(f, "layer limit {limit} reached"),
            Self::InvalidGroup(group) => write!(f, "invalid round-robin group {group}"),
            Self::InvalidKeyRange { low, high } => {
                write!(f, "invalid key range {low}..={high}")
            }
            Self::InvalidVelocityRange { low, high } => {
                write!(f, "invalid velocity range {low}..={high}")
            }
            Self::InvalidPad(index) => write!(f, "invalid drum pad {index}"),
            Self::InvalidVelocity(velocity) => write!(f, "invalid trigger velocity {velocity}"),
            Self::DuplicatePadNote(note) => write!(f, "drum note {note} is already assigned"),
            Self::InvalidAlgorithm(index) => write!(f, "invalid FM algorithm {index}"),
            Self::InvalidOperator(index) => write!(f, "invalid FM operator {index}"),
        }
    }
}

impl std::error::Error for InstrumentError {}
