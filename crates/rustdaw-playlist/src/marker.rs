//! Time markers and regions.
//!
//! `TUndoEvent_PLMarker` is a 48-byte class with 3 slots. The playlist marker
//! commands are visible in strings: add, delete, rename, move left and right,
//! add every 1/2/4/8 bars, add a time-signature marker, add a song-loop
//! marker, and switch between marker select and marker jump mode. The marker
//! settings form carries `CountSelect` and `SpacingSelect`, so markers can be
//! created in a counted series.
//!
//! A region is the same time range concept with an end: the strings name
//! "Turn into region", "Turn into marker", "add region" and "delete regions".
//!
//! The exact 24-byte undo payload is not field-mapped. The Rust model keeps
//! tick, end, name and color.
//!
//! See `09-playlist.md` section 4.

use crate::{PlaylistError, Tick};

/// One point marker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    /// Timeline tick.
    pub tick: Tick,
    /// Display name.
    pub name: String,
    /// Color index.
    pub color: u8,
}

impl Marker {
    /// Build a marker.
    pub fn new(tick: Tick, name: impl Into<String>, color: u8) -> Result<Self, PlaylistError> {
        if tick < 0 {
            return Err(PlaylistError::InvalidTick(tick));
        }
        let name = name.into();
        if name.trim().is_empty() {
            return Err(PlaylistError::EmptyName);
        }
        Ok(Self { tick, name, color })
    }
}

/// One time region.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    /// First tick.
    pub start: Tick,
    /// Exclusive end tick.
    pub end: Tick,
    /// Display name.
    pub name: String,
    /// Color index.
    pub color: u8,
}

impl Region {
    /// Build a region. The end must be after the start.
    pub fn new(
        start: Tick,
        end: Tick,
        name: impl Into<String>,
        color: u8,
    ) -> Result<Self, PlaylistError> {
        if start < 0 || end <= start {
            return Err(PlaylistError::InvalidRange { start, end });
        }
        let name = name.into();
        if name.trim().is_empty() {
            return Err(PlaylistError::EmptyName);
        }
        Ok(Self {
            start,
            end,
            name,
            color,
        })
    }

    /// Region length in ticks.
    pub fn length(&self) -> Tick {
        self.end - self.start
    }

    /// True when `tick` is inside the region.
    pub fn contains(&self, tick: Tick) -> bool {
        self.start <= tick && tick < self.end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_and_region_bounds() {
        let marker = Marker::new(96, "Verse", 2).unwrap();
        assert_eq!(marker.tick, 96);
        assert_eq!(marker.name, "Verse");
        assert!(Marker::new(-1, "bad", 0).is_err());
        assert_eq!(Marker::new(0, " ", 0), Err(PlaylistError::EmptyName));

        let region = Region::new(0, 384, "Intro", 1).unwrap();
        assert_eq!(region.length(), 384);
        assert!(region.contains(0));
        assert!(region.contains(383));
        assert!(!region.contains(384));
        assert!(Region::new(10, 10, "bad", 0).is_err());
    }
}
