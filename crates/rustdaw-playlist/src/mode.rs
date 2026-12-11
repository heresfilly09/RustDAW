//! Song mode and Pattern mode.
//!
//! The reference has a `Toolbar: Playback mode` control and a `Toolbar: Song
//! mode` button. Its tutorial strings state the rule:
//!
//! - "This plays the loops in Playlist."
//! - "Notice we are now in Song (SONG) mode."
//! - "Switch to Song (SONG) mode and press the Play button to hear the
//!   Pattern in the Playlist."
//! - "Drag that into the Playlist on Track 1's header."
//!
//! Pattern mode loops the selected pattern; Song mode reads the playlist
//! clips. The Rust model uses the same split. The exact toolbar state machine
//! is not read, so the mode switch is a model, not a reference claim.
//!
//! See `09-playlist.md` section 5.

use rustdaw_sequencer::Tick;

/// Playback mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlayMode {
    /// Loop the selected pattern.
    #[default]
    Pattern,
    /// Play the playlist timeline.
    Song,
}

impl PlayMode {
    /// Display name used by the reference toolbar.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pattern => "Pattern",
            Self::Song => "Song",
        }
    }

    /// Toggle to the other mode.
    pub const fn toggled(self) -> Self {
        match self {
            Self::Pattern => Self::Song,
            Self::Song => Self::Pattern,
        }
    }
}

/// One note resolved from Pattern mode or Song mode.
///
/// In Song mode the clip properties are already applied: `gain` includes the
/// clip gain and the fade, `pan` includes the clip pan, `pitch` includes the
/// clip pitch, and `reversed` and `stretch` describe the clip time mapping.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaylistEvent {
    /// Absolute start tick.
    pub tick: Tick,
    /// MIDI key.
    pub key: u8,
    /// Attack velocity.
    pub velocity: u8,
    /// Played length, trimmed at the pattern or clip end.
    pub length: Tick,
    /// Pan -64..=64, with the clip pan added in Song mode.
    pub pan: i8,
    /// Pitch offset in cents, with the clip pitch added in Song mode.
    pub pitch: f32,
    /// Linear gain, with the clip gain and fade applied in Song mode.
    pub gain: f32,
    /// Fade gain alone. One means no fade.
    pub fade: f32,
    /// True when the clip plays its source backwards.
    pub reversed: bool,
    /// Clip time stretch. One is unchanged.
    pub stretch: f32,
    /// Slide flag.
    pub slide: bool,
    /// Portamento flag.
    pub porta: bool,
    /// Track id. Zero in Pattern mode.
    pub track: u32,
    /// Source pattern id.
    pub pattern: u32,
    /// Source clip id. Zero in Pattern mode.
    pub clip: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_toggle() {
        assert_eq!(PlayMode::default(), PlayMode::Pattern);
        assert_eq!(PlayMode::Pattern.name(), "Pattern");
        assert_eq!(PlayMode::Pattern.toggled(), PlayMode::Song);
        assert_eq!(PlayMode::Song.toggled(), PlayMode::Pattern);
    }
}
