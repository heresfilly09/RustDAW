//! Playlist track lanes.
//!
//! The reference track array uses a 276-byte `TPLTrackInfo` record and an
//! 8-byte `TPLTrackInfo_LiveCache`. `TPLTrackControls` adds 56 bytes for the
//! header controls. The exact field offsets are not read; the Rust model keeps
//! the controls that the reference names: name, color, mute, solo, lock, arm,
//! height, collapse and automation.
//!
//! See `09-playlist.md` section 1.

use crate::PlaylistError;

/// One playlist track lane.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// Stable id, starting at 1.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// Color index.
    pub color: u8,
    /// Muted lane.
    pub muted: bool,
    /// Soloed lane.
    pub solo: bool,
    /// Locked lane. Edits are refused by the caller.
    pub locked: bool,
    /// Record-armed lane.
    pub armed: bool,
    /// Lane height in display units.
    pub height: u16,
    /// Collapsed lane.
    pub collapsed: bool,
    /// Automation lane enabled for this track.
    pub automation: bool,
}

impl Track {
    /// Build a track with height 64 and every control off.
    pub fn new(id: u32, name: impl Into<String>) -> Result<Self, PlaylistError> {
        if id == 0 {
            return Err(PlaylistError::InvalidTrack(0));
        }
        let name = name.into();
        if name.trim().is_empty() {
            return Err(PlaylistError::EmptyName);
        }
        Ok(Self {
            id,
            name,
            color: 0,
            muted: false,
            solo: false,
            locked: false,
            armed: false,
            height: 64,
            collapsed: false,
            automation: false,
        })
    }

    /// True when this track can sound under the current solo set.
    pub fn is_audible(&self, any_solo: bool) -> bool {
        !self.muted && (!any_solo || self.solo)
    }

    /// The reference header has a fixed track height range. The model keeps
    /// the same upper bound as a display guard.
    pub fn set_height(&mut self, height: u16) -> Result<(), PlaylistError> {
        if !(16..=512).contains(&height) {
            return Err(PlaylistError::InvalidHeight(height));
        }
        self.height = height;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_controls_start_off() {
        let mut track = Track::new(1, "Track 1").unwrap();
        assert_eq!(track.height, 64);
        assert!(!track.muted && !track.solo && !track.locked && !track.armed);
        assert!(track.is_audible(false));
        track.muted = true;
        assert!(!track.is_audible(false));
        track.muted = false;
        track.solo = true;
        assert!(track.is_audible(true));
        track.set_height(96).unwrap();
        assert_eq!(track.height, 96);
        assert!(track.set_height(8).is_err());
    }

    #[test]
    fn track_names_and_ids_are_checked() {
        assert!(Track::new(0, "x").is_err());
        assert_eq!(Track::new(1, "  "), Err(PlaylistError::EmptyName));
        assert_eq!(Track::new(2, "Bass").unwrap().name, "Bass");
    }
}
