//! Playlist clips and clip properties.
//!
//! The reference clip editor is `TPLClipPropForm` (2400 bytes, 115 slots).
//! Its published fields name the clip properties: time, start and length
//! selects; gain, pan and pitch wheels; levels; mute, reverse and set-mode
//! controls; and stretch reset. `TPLMergeArrangementForm` adds arrangement,
//! mode and position selects for merging.
//!
//! A clip is either a pattern reference or an audio source reference. The
//! model keeps the clip timing and the property controls; the audio source is
//! an id, not sample data.
//!
//! See `09-playlist.md` section 2.

use crate::{PlaylistError, Tick};

/// Clip source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipKind {
    /// A pattern from the pattern bank.
    Pattern {
        /// Pattern id.
        pattern: u32,
    },
    /// An audio source. The id names a source outside this crate.
    Audio {
        /// Audio source id.
        source: u32,
    },
}

impl ClipKind {
    /// Source id, either the pattern id or the audio source id.
    pub const fn source(self) -> u32 {
        match self {
            Self::Pattern { pattern } => pattern,
            Self::Audio { source } => source,
        }
    }

    /// True when both clips read the same source.
    pub const fn same_source(self, other: Self) -> bool {
        match (self, other) {
            (Self::Pattern { pattern: a }, Self::Pattern { pattern: b }) => a == b,
            (Self::Audio { source: a }, Self::Audio { source: b }) => a == b,
            _ => false,
        }
    }
}

/// Clip fade lengths in ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fades {
    /// Fade-in length.
    pub fade_in: Tick,
    /// Fade-out length.
    pub fade_out: Tick,
}

/// One clip on a playlist track.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaylistClip {
    /// Stable clip id, assigned by the playlist. Zero before insertion.
    pub id: u64,
    /// Track id.
    pub track: u32,
    /// Start tick on the timeline.
    pub start: Tick,
    /// Clip length in ticks.
    pub length: Tick,
    /// First source tick that the clip shows.
    pub offset: Tick,
    /// Pattern or audio source.
    pub kind: ClipKind,
    /// Linear clip gain. One is unity.
    pub gain: f32,
    /// Clip pan, -64..=64.
    pub pan: i8,
    /// Clip pitch offset in cents.
    pub pitch: f32,
    /// Muted clip.
    pub muted: bool,
    /// Reversed clip.
    pub reversed: bool,
    /// Time stretch ratio. One is unchanged.
    pub stretch: f32,
    /// Fade lengths.
    pub fades: Fades,
}

impl PlaylistClip {
    /// Build a clip with unity gain, centered pan, no pitch and no fades.
    pub fn new(
        kind: ClipKind,
        track: u32,
        start: Tick,
        length: Tick,
        offset: Tick,
    ) -> Result<Self, PlaylistError> {
        let clip = Self {
            id: 0,
            track,
            start,
            length,
            offset,
            kind,
            gain: 1.0,
            pan: 0,
            pitch: 0.0,
            muted: false,
            reversed: false,
            stretch: 1.0,
            fades: Fades::default(),
        };
        clip.validate()?;
        Ok(clip)
    }

    /// Exclusive end tick.
    pub fn end(&self) -> Tick {
        self.start.saturating_add(self.length)
    }

    /// True for a pattern clip.
    pub const fn is_pattern(&self) -> bool {
        matches!(self.kind, ClipKind::Pattern { .. })
    }

    /// Check every field that the clip editor can change.
    pub fn validate(&self) -> Result<(), PlaylistError> {
        if self.track == 0 {
            return Err(PlaylistError::InvalidTrack(0));
        }
        if self.start < 0 || self.offset < 0 {
            return Err(PlaylistError::InvalidTick(self.start.min(self.offset)));
        }
        if self.length < 1 {
            return Err(PlaylistError::InvalidLength(self.length));
        }
        if self.kind.source() == 0 {
            return Err(match self.kind {
                ClipKind::Pattern { .. } => PlaylistError::UnknownPattern(0),
                ClipKind::Audio { .. } => PlaylistError::UnknownClip(0),
            });
        }
        if !self.gain.is_finite() || self.gain < 0.0 {
            return Err(PlaylistError::InvalidGain(self.gain));
        }
        if !(-64..=64).contains(&self.pan) {
            return Err(PlaylistError::InvalidPan(self.pan));
        }
        if !self.pitch.is_finite() {
            return Err(PlaylistError::InvalidPitch(self.pitch));
        }
        if !self.stretch.is_finite() || self.stretch <= 0.0 {
            return Err(PlaylistError::InvalidStretch(self.stretch));
        }
        if self.fades.fade_in < 0
            || self.fades.fade_out < 0
            || self.fades.fade_in.saturating_add(self.fades.fade_out) > self.length
        {
            return Err(PlaylistError::InvalidFade);
        }
        Ok(())
    }

    /// Fade gain at a tick inside the clip. Outside the clip it is zero.
    pub fn fade_gain(&self, tick: Tick) -> f32 {
        if tick < self.start || tick >= self.end() {
            return 0.0;
        }
        let local = tick - self.start;
        let mut gain: f32 = 1.0;
        if self.fades.fade_in > 0 && local < self.fades.fade_in {
            gain = gain.min(local as f32 / self.fades.fade_in as f32);
        }
        let from_end = self.length - local;
        if self.fades.fade_out > 0 && from_end < self.fades.fade_out {
            gain = gain.min(from_end as f32 / self.fades.fade_out as f32);
        }
        gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_defaults_and_end() {
        let clip = PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 1, 96, 192, 24).unwrap();
        assert_eq!(clip.end(), 288);
        assert_eq!(clip.gain, 1.0);
        assert_eq!(clip.pan, 0);
        assert_eq!(clip.stretch, 1.0);
        assert!(clip.is_pattern());
        assert_eq!(clip.kind.source(), 1);
    }

    #[test]
    fn clip_properties_are_checked() {
        assert!(PlaylistClip::new(ClipKind::Pattern { pattern: 0 }, 1, 0, 4, 0).is_err());
        assert!(PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 0, 0, 4, 0).is_err());
        assert!(PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 1, -1, 4, 0).is_err());
        assert!(PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 1, 0, 0, 0).is_err());
        let mut clip = PlaylistClip::new(ClipKind::Audio { source: 2 }, 1, 0, 96, 0).unwrap();
        clip.pan = 65;
        assert!(clip.validate().is_err());
        clip.pan = 0;
        clip.stretch = 0.0;
        assert!(clip.validate().is_err());
        clip.stretch = 1.0;
        clip.fades.fade_in = 60;
        clip.fades.fade_out = 60;
        assert!(clip.validate().is_err());
    }

    #[test]
    fn fades_rise_and_fall() {
        let mut clip = PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 1, 100, 100, 0).unwrap();
        clip.fades.fade_in = 10;
        clip.fades.fade_out = 20;
        assert_eq!(clip.fade_gain(99), 0.0);
        assert_eq!(clip.fade_gain(100), 0.0);
        assert_eq!(clip.fade_gain(105), 0.5);
        assert_eq!(clip.fade_gain(150), 1.0);
        assert_eq!(clip.fade_gain(190), 0.5);
        assert_eq!(clip.fade_gain(200), 0.0);
    }
}
