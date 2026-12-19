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

pub mod input;
pub mod looprec;
pub mod monitor;
pub mod punch;
pub mod recorder;

pub use input::{
    has_default_input, input_device_names, CaptureBuffer, InputCapture, InputChunk, InputConfig,
    InputError,
};

pub use looprec::{CompSegment, CompSet, LoopAction, LoopRange, LoopRecorder};
pub use monitor::{MonitorBus, MonitorInput, MonitorMode};
pub use punch::{PunchAction, PunchRange, PunchRecorder};
pub use recorder::{
    ArmedTrack, BitDepth, RecordFormat, RecordOptions, Recorder, RecorderState, Take, SILENCE_PEAK,
    TAKE_GROWTH, TAKE_INITIAL_CAPACITY, TAKE_PATH_LIMIT,
};

use core::fmt;
use rustdaw_engine::AudioBlock;

/// Copy a sample window out of a block. The punch and loop layers use it to
/// record only the frames inside a range.
pub(crate) fn copy_window(
    block: &AudioBlock,
    offset: usize,
    frames: usize,
) -> Result<AudioBlock, RecordError> {
    if offset + frames > block.frames() {
        return Err(RecordError::WindowOutsideBlock {
            offset,
            frames,
            block_frames: block.frames(),
        });
    }
    let mut output = AudioBlock::new(block.channels(), frames)?;
    for channel in 0..block.channels() {
        output
            .channel_mut(channel)
            .copy_from_slice(&block.channel(channel)[offset..offset + frames]);
    }
    Ok(output)
}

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
    /// A sample window is outside its block.
    WindowOutsideBlock {
        /// Window offset.
        offset: usize,
        /// Window frames.
        frames: usize,
        /// Block frames.
        block_frames: usize,
    },
    /// A take id is not in the recorder.
    UnknownTake(u64),
    /// A take buffer cannot grow past the addressable size.
    BufferTooLarge(usize),
    /// An engine buffer operation failed.
    Engine(rustdaw_engine::EngineError),
    /// A block has the wrong channel count for a take.
    ChannelMismatch {
        /// Expected channels.
        expected: usize,
        /// Actual channels.
        actual: usize,
    },
    /// A sample rate is zero.
    InvalidSampleRate(u32),
    /// A tempo is zero, negative or not finite.
    InvalidTempo(f64),
    /// A track is already armed.
    AlreadyArmed(u32),
    /// A track or take name is empty.
    EmptyName,
    /// A take path is longer than the 0x104 character limit.
    PathTooLong(usize),
    /// Two comp segments overlap on one track.
    CompOverlap {
        /// Track id.
        track: u32,
        /// Start of the rejected segment.
        start: i64,
    },
    /// A take belongs to a different track.
    TakeTrackMismatch {
        /// Take id.
        take_id: u64,
        /// Requested track.
        track: u32,
    },
    /// A WAV file could not be written or encoded.
    Wav(String),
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
            Self::WindowOutsideBlock {
                offset,
                frames,
                block_frames,
            } => write!(
                f,
                "window {offset}+{frames} is outside a block of {block_frames} frames"
            ),
            Self::UnknownTake(id) => write!(f, "unknown take {id}"),
            Self::BufferTooLarge(samples) => write!(f, "take buffer too large: {samples} samples"),
            Self::Engine(error) => write!(f, "audio buffer error: {error}"),
            Self::ChannelMismatch { expected, actual } => {
                write!(f, "block has {actual} channels, expected {expected}")
            }
            Self::InvalidSampleRate(rate) => write!(f, "invalid sample rate {rate}"),
            Self::InvalidTempo(bpm) => write!(f, "invalid tempo {bpm}"),
            Self::AlreadyArmed(track) => write!(f, "track {track} is already armed"),
            Self::EmptyName => f.write_str("name must not be empty"),
            Self::PathTooLong(length) => write!(f, "take path has {length} characters"),
            Self::CompOverlap { track, start } => {
                write!(f, "comp segment at sample {start} overlaps track {track}")
            }
            Self::TakeTrackMismatch { take_id, track } => {
                write!(f, "take {take_id} is not on track {track}")
            }
            Self::Wav(message) => write!(f, "WAV error: {message}"),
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
