#![forbid(unsafe_code)]
//! Playlist and arrangement model from `reference-engine.dll`.
//!
//! The reference keeps one 138400-byte `TPLArrangement` object with no virtual
//! slots. Its track array holds `TPLTrackInfo` records of 276 bytes and
//! 8-byte live caches. Clip editing has a separate 2400-byte property form,
//! automation points are 24-byte records, and markers and regions have their
//! own undo events.
//!
//! This crate keeps the model around the arrangement:
//!
//! - `track`: playlist track lanes and their controls.
//! - `clip`: pattern and audio clips plus clip editing.
//! - `automation`: automation clips, points and values.
//! - `marker`: time markers and regions.
//! - `mode`: Song mode and Pattern mode event resolution.
//! - `playlist`: the aggregate playlist and its operations.
//!
//! The crate is safe: it has no FFI and no raw pointer.
//!
//! See `docs/re-notes/09-playlist.md`.

pub mod automation;
pub mod clip;
pub mod marker;
pub mod mode;
pub mod playlist;
pub mod track;

pub use automation::{
    AutomationClip, AutomationMode, AutomationPoint, AutomationTarget, CurveMode,
};
pub use clip::{ClipKind, Fades, PlaylistClip};
pub use marker::{Marker, Region};
pub use mode::{PlayMode, PlaylistEvent};
pub use playlist::Playlist;
pub use rustdaw_sequencer::{PatternBank, Tick, BAR_TICKS};
pub use track::Track;

use core::fmt;

/// A playlist or arrangement error. It names the rejected value.
#[derive(Clone, Debug, PartialEq)]
pub enum PlaylistError {
    /// A track id is zero or not in the playlist.
    InvalidTrack(u32),
    /// A clip id is not in the playlist.
    UnknownClip(u64),
    /// Two clips overlap on one track.
    Overlap {
        /// Track id of the rejected clip.
        track: u32,
        /// Start tick of the rejected clip.
        tick: Tick,
    },
    /// A tick is negative.
    InvalidTick(Tick),
    /// A length is below one tick.
    InvalidLength(Tick),
    /// A track height is outside its display range.
    InvalidHeight(u16),
    /// A range is empty or runs backwards.
    InvalidRange {
        /// Start tick.
        start: Tick,
        /// Exclusive end tick.
        end: Tick,
    },
    /// Gain is negative or not finite.
    InvalidGain(f32),
    /// Pan is outside -64..=64.
    InvalidPan(i8),
    /// Pitch is not finite.
    InvalidPitch(f32),
    /// Stretch is zero, negative or not finite.
    InvalidStretch(f32),
    /// A fade is negative or the two fades exceed the clip length.
    InvalidFade,
    /// An automation point index is not in the clip.
    InvalidPoint(usize),
    /// Removing a point would go below the mode minimum.
    TooFewPoints {
        /// Smallest allowed count.
        minimum: usize,
        /// Count after the refused removal.
        remaining: usize,
    },
    /// The selected pattern is not in the bank.
    UnknownPattern(u32),
    /// A marker index is not in the list.
    InvalidMarker(usize),
    /// A region index is not in the list.
    InvalidRegion(usize),
    /// A marker, region or target has an empty name.
    EmptyName,
    /// An automation point already uses the tick.
    DuplicatePoint(Tick),
}

impl fmt::Display for PlaylistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTrack(id) => write!(f, "invalid track {id}"),
            Self::UnknownClip(id) => write!(f, "unknown clip {id}"),
            Self::Overlap { track, tick } => {
                write!(f, "clip at tick {tick} overlaps track {track}")
            }
            Self::InvalidTick(tick) => write!(f, "invalid tick {tick}"),
            Self::InvalidLength(length) => write!(f, "invalid length {length}"),
            Self::InvalidHeight(height) => write!(f, "invalid track height {height}"),
            Self::InvalidRange { start, end } => {
                write!(f, "invalid range {start}..{end}")
            }
            Self::InvalidGain(gain) => write!(f, "invalid gain {gain}"),
            Self::InvalidPan(pan) => write!(f, "invalid pan {pan}"),
            Self::InvalidPitch(pitch) => write!(f, "invalid pitch {pitch}"),
            Self::InvalidStretch(stretch) => write!(f, "invalid stretch {stretch}"),
            Self::InvalidFade => f.write_str("invalid clip fade"),
            Self::InvalidPoint(index) => write!(f, "invalid automation point {index}"),
            Self::TooFewPoints { minimum, remaining } => write!(
                f,
                "removing the point leaves {remaining}, minimum is {minimum}"
            ),
            Self::UnknownPattern(id) => write!(f, "unknown pattern {id}"),
            Self::InvalidMarker(index) => write!(f, "invalid marker {index}"),
            Self::InvalidRegion(index) => write!(f, "invalid region {index}"),
            Self::EmptyName => f.write_str("name must not be empty"),
            Self::DuplicatePoint(tick) => write!(f, "automation point at tick {tick} exists"),
        }
    }
}

impl std::error::Error for PlaylistError {}
