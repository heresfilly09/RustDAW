#![forbid(unsafe_code)]
//! Safe Rust model of the `Mixer.Voices` subsystem in `reference-engine.dll`.
//!
//! The reference is the reference DAW (x64 Delphi). The model keeps the
//! documented field offsets, class sizes, virtual-slot indices and constants.
//! It does not call the reference module. RVAs are evidence labels only.
//!
//! See `docs/re-notes/05-mixer-voices.md` and `code-review-graph.md`.

pub mod buffer;
pub mod callback_tables;
pub mod chan_sample;
pub mod channel;
pub mod inserts;
pub mod layout;
pub mod master;
pub mod matrix;
pub mod meter;
pub mod records;
pub mod resampler;
pub mod sends;
pub mod voice;

pub use buffer::{
    callback_bucket, callback_index, Buffer, BufferGeometry, CallbackBucket, CopyBody, FrameCopy,
    FramePick, SampleSource, TailAction, BUFFER_MIN_BYTES, FORMAT_TABLE, MAX_ALLOCATION_MODE,
};
pub use callback_tables::{
    bucket3_callback, table_layout, Bucket3Callback, CallbackFrame, CallbackTables, TableLayout,
    BUCKET3_CALLBACKS,
};
pub use chan_sample::{
    ChanWavSampleClass, SampleSends, CHAN_SEND_BASE, CHAN_SEND_COUNT, CHAN_SEND_END,
    CHAN_SEND_STRIDE, CHAN_WAV_SAMPLE_CLASS, CHAN_WAV_SAMPLE_CLASS_REF, CHAN_WAV_SAMPLE_SIZE,
};
pub use channel::{ChannelError, ChannelStrip, MAX_GAIN_DB, MIN_GAIN_DB};
pub use inserts::{
    InsertChain, InsertEffect, InsertError, InsertSlot, InsertedInstrument, MAX_INSERTS,
};
pub use layout::{
    Slot, VoiceKind, BASE_SLOT_ADDRESSES, CLASS_REF_TMIXVOICE, CLASS_REF_TMIXVOICE_AUDIOCLIP,
    CLASS_REF_TMIXVOICE_AUTOMATIONCLIP, CLASS_REF_TMIXVOICE_GENPLUG, CLASS_REF_TMIXVOICE_HYBRID,
    SIZE_TMIXVOICE, SIZE_TMIXVOICE_AUDIOCLIP, SIZE_TMIXVOICE_AUTOMATIONCLIP,
    SIZE_TMIXVOICE_GENPLUG, SIZE_TMIXVOICE_HYBRID, SLOT_COUNT,
};
pub use master::{MasterBus, MasterError};
pub use matrix::{Connection, RoutingError, RoutingMatrix};
pub use meter::{Meter, MeterError, MeterReading, MAX_METER_CHANNELS};
pub use records::{RouteRecord, SendRecord, SendSource, ROUTE_RECORD_SIZE, SEND_RECORD_COUNT};
pub use resampler::{apply_resampler_defaults, ResamplerClass, RESAMPLER_CLASS};
pub use sends::{AuxBus, Send, SendBank, SendError, MAX_SENDS};
pub use voice::live::{LiveVoice, VoiceMixer};
pub use voice::{
    AudioClipInit, AutomationClipInit, GenPlugInit, HybridInit, MixVoice, VoiceState,
    AUTOMATION_MAX, NO_HANDLE,
};

use core::fmt;

/// A mixer model error. It never hides an invalid reference offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixerError {
    /// A slot index above 16.
    InvalidSlot(u8),
    /// A caller used an initializer on the wrong voice class.
    WrongVoiceKind {
        /// The class of the voice being changed.
        actual: VoiceKind,
        /// The class the operation requires.
        expected: VoiceKind,
    },
    /// A format code outside the documented 0..=2 table.
    InvalidFormat(u8),
    /// An audio source with zero channels.
    InvalidChannels(u8),
    /// A byte range does not fit in the target storage.
    BufferTooShort {
        /// Required bytes.
        needed: usize,
        /// Available bytes.
        available: usize,
    },
    /// A sample-copy destination index is outside the output buffer.
    OutputOutOfBounds,
    /// A buffer mode below one.
    InvalidMode(i32),
    /// A frame shift outside the safe 0..=31 range.
    InvalidFrameShift(i32),
    /// A sample range whose start is negative or whose end is not after it.
    InvalidRange {
        /// First valid frame.
        start: i64,
        /// Exclusive end frame.
        end: i64,
    },
    /// A staging image smaller than the `2 * mode` fill.
    StagingTooShort {
        /// Required bytes.
        needed: usize,
        /// Available bytes.
        available: usize,
    },
}

impl fmt::Display for MixerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSlot(index) => write!(f, "invalid voice slot {index}"),
            Self::WrongVoiceKind { actual, expected } => {
                write!(
                    f,
                    "voice is {}, expected {}",
                    actual.name(),
                    expected.name()
                )
            }
            Self::InvalidFormat(code) => write!(f, "invalid source format {code}"),
            Self::InvalidChannels(count) => write!(f, "invalid channel count {count}"),
            Self::BufferTooShort { needed, available } => {
                write!(f, "buffer too short: need {needed} bytes, have {available}")
            }
            Self::OutputOutOfBounds => write!(f, "sample-copy destination is out of bounds"),
            Self::InvalidMode(mode) => write!(f, "invalid buffer mode {mode}"),
            Self::InvalidFrameShift(shift) => write!(f, "invalid frame shift {shift}"),
            Self::InvalidRange { start, end } => {
                write!(f, "invalid sample range {start}..{end}")
            }
            Self::StagingTooShort { needed, available } => {
                write!(
                    f,
                    "staging block too short: need {needed} bytes, have {available}"
                )
            }
        }
    }
}

impl std::error::Error for MixerError {}
