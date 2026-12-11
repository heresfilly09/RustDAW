#![forbid(unsafe_code)]
//! Audio recording model from `reference-engine.dll`.
//!
//! The reference keeps audio recording in unit `Mixer.Recording`:
//! `TAudioRecorder` (248 bytes, 4 virtual slots) and `TAudioRecorderTake`
//! (200 bytes). Input monitoring is `TWAVMonitor` (112 bytes, unit
//! `DSP_Monitor`). Punch markers and loop takes are organised by the recorder
//! and the playlist marker layer.
//!
//! This crate keeps those layers:
//!
//! - `monitor`: external input monitoring modes, gain, separation, metering
//!   and latency compensation.
//! - `recorder`: armed tracks, takes, take buffers and disk recording.
//! - `punch`: punch-in and punch-out ranges around the transport position.
//! - `looprec`: loop passes, take groups and comping.
//!
//! The crate is safe: it has no FFI and no raw pointer.
//!
//! See `docs/re-notes/10-audio-recording.md`.

pub mod monitor;

pub use monitor::{MonitorBus, MonitorInput, MonitorMode};

use core::fmt;

/// An audio recording error. It names the rejected value.
#[derive(Clone, Debug, PartialEq)]
pub enum RecordError {
    /// A block has no channels.
    InvalidChannels(usize),
    /// A block has no frames.
    InvalidFrames(usize),
    /// Two blocks must have the same shape.
    ShapeMismatch {
        /// Expected channels.
        expected_channels: usize,
        /// Expected frames.
        expected_frames: usize,
        /// Actual channels.
        actual_channels: usize,
        /// Actual frames.
        actual_frames: usize,
    },
    /// An input gain is negative or not finite.
    InvalidGain(f32),
    /// A stereo separation is outside 0..=2.
    InvalidSeparation(f32),
    /// A latency is too large for the monitor delay.
    InvalidLatency(usize),
    /// A sample range is empty or runs backwards.
    InvalidRange {
        /// Start sample.
        start: i64,
        /// Exclusive end sample.
        end: i64,
    },
    /// A track is not armed for recording.
    NotArmed(u32),
    /// Recording is not active.
    NotRecording,
    /// Recording is already active.
    AlreadyRecording,
    /// A take id is not in the recorder.
    UnknownTake(u64),
    /// A take buffer cannot grow past the addressable size.
    BufferTooLarge(usize),
    /// An engine buffer operation failed.
    Engine(rustdaw_engine::EngineError),
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidChannels(channels) => write!(f, "invalid channel count {channels}"),
            Self::InvalidFrames(frames) => write!(f, "invalid frame count {frames}"),
            Self::ShapeMismatch {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            } => write!(
                f,
                "block shape {actual_channels}x{actual_frames} does not match {expected_channels}x{expected_frames}"
            ),
            Self::InvalidGain(gain) => write!(f, "invalid input gain {gain}"),
            Self::InvalidSeparation(value) => write!(f, "invalid stereo separation {value}"),
            Self::InvalidLatency(samples) => write!(f, "invalid monitor latency {samples}"),
            Self::InvalidRange { start, end } => write!(f, "invalid range {start}..{end}"),
            Self::NotArmed(track) => write!(f, "track {track} is not armed"),
            Self::NotRecording => f.write_str("recording is not active"),
            Self::AlreadyRecording => f.write_str("recording is already active"),
            Self::UnknownTake(id) => write!(f, "unknown take {id}"),
            Self::BufferTooLarge(samples) => write!(f, "take buffer too large: {samples} samples"),
            Self::Engine(error) => write!(f, "audio buffer error: {error}"),
        }
    }
}

impl From<rustdaw_engine::EngineError> for RecordError {
    fn from(error: rustdaw_engine::EngineError) -> Self {
        match error {
            rustdaw_engine::EngineError::InvalidChannels(channels) => {
                Self::InvalidChannels(channels)
            }
            rustdaw_engine::EngineError::InvalidFrames(frames) => Self::InvalidFrames(frames),
            rustdaw_engine::EngineError::ShapeMismatch {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            } => Self::ShapeMismatch {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            },
            other => Self::Engine(other),
        }
    }
}

impl std::error::Error for RecordError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_text_names_the_value() {
        assert_eq!(
            RecordError::InvalidGain(-1.0).to_string(),
            "invalid input gain -1"
        );
        assert_eq!(
            RecordError::ShapeMismatch {
                expected_channels: 2,
                expected_frames: 4,
                actual_channels: 1,
                actual_frames: 4,
            }
            .to_string(),
            "block shape 1x4 does not match 2x4"
        );
    }
}
