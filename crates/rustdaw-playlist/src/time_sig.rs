//! Playlist time signatures.
//!
//! The reference names the playlist time-signature path in its command and
//! message strings:
//!
//! - `add time signature change` (0x1087B44) and `edit time signature change`
//!   (0x1088791) are the undo command names.
//! - `Time signature conflict|The playlist already has defined time signatures
//!   in that section` (0x108256D) confirms a sorted change list on the
//!   playlist.
//! - `EEMarkerAddTimeSigMenu` (0xD6712F) and `EEMarkerEditTimeSigMenu`
//!   (0xD66ED5) put the add and edit actions on the marker menu.
//! - `Time signature numerator` (0x1093325), `Time signature denominator`
//!   (0x108265B) and `Beats per bar (time signature numerator)` (0x1067553)
//!   name the two fields.
//! - `TPRTimeSigForm` is a 2000-byte form with 110 slots in unit `PRTimeSig`;
//!   its resources name `numselect` and `denselect` inside `vectorpanel1`.
//!
//! The reference has no playlist time-signature RTTI class, so the record
//! layout is open. The Rust model keeps a change tick and a numerator and
//! denominator pair. Bars restart at each change.
//!
//! See `09-playlist.md` section 6.

use rustdaw_sequencer::{Tick, PPQ};

use crate::PlaylistError;

/// Ticks in one whole note: 96 PPQ times four quarters.
pub const WHOLE_TICKS: Tick = PPQ * 4;

/// One time signature: beats per bar and the note value of one beat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeSignature {
    numerator: u8,
    denominator: u8,
}

impl Default for TimeSignature {
    fn default() -> Self {
        Self {
            numerator: 4,
            denominator: 4,
        }
    }
}

impl TimeSignature {
    /// Build a signature. The numerator is 1..=64 and the denominator is a
    /// power of two up to 64, which keeps every bar on a whole tick.
    pub fn new(numerator: u8, denominator: u8) -> Result<Self, PlaylistError> {
        if !(1..=64).contains(&numerator)
            || !(1..=64).contains(&denominator)
            || !denominator.is_power_of_two()
        {
            return Err(PlaylistError::InvalidTimeSignature {
                numerator,
                denominator,
            });
        }
        Ok(Self {
            numerator,
            denominator,
        })
    }

    /// Beats per bar, 1..=64.
    pub const fn numerator(self) -> u8 {
        self.numerator
    }

    /// Beat note value, a power of two from 1 to 64.
    pub const fn denominator(self) -> u8 {
        self.denominator
    }

    /// Ticks in one beat, for example 96 in 4/4 and 48 in 6/8.
    pub const fn ticks_per_beat(self) -> Tick {
        WHOLE_TICKS / self.denominator as Tick
    }

    /// Ticks in one bar.
    pub const fn bar_ticks(self) -> Tick {
        self.ticks_per_beat() * self.numerator as Tick
    }

    /// Display form, for example `3/4`.
    pub fn name(self) -> String {
        format!("{}/{}", self.numerator, self.denominator)
    }
}

/// One time-signature change at a playlist tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeSigChange {
    /// First tick of the new signature.
    pub tick: Tick,
    /// Signature from this tick on.
    pub signature: TimeSignature,
}

/// A sorted time-signature map. The first change is always at tick zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeSigMap {
    changes: Vec<TimeSigChange>,
}

impl Default for TimeSigMap {
    fn default() -> Self {
        Self::new(TimeSignature::default())
    }
}

impl TimeSigMap {
    /// Start a map with one signature at tick zero.
    pub fn new(signature: TimeSignature) -> Self {
        Self {
            changes: vec![TimeSigChange { tick: 0, signature }],
        }
    }

    /// Every change in tick order. The list always starts at tick zero.
    pub fn changes(&self) -> &[TimeSigChange] {
        &self.changes
    }

    /// Add a change or replace the change at the same tick. Tick zero can be
    /// replaced but not removed.
    pub fn set(&mut self, tick: Tick, signature: TimeSignature) -> Result<(), PlaylistError> {
        if tick < 0 {
            return Err(PlaylistError::InvalidTick(tick));
        }
        match self
            .changes
            .binary_search_by_key(&tick, |change| change.tick)
        {
            Ok(index) => self.changes[index].signature = signature,
            Err(index) => self
                .changes
                .insert(index, TimeSigChange { tick, signature }),
        }
        Ok(())
    }

    /// Remove the change at a tick. The tick-zero change stays.
    pub fn remove(&mut self, tick: Tick) -> Result<TimeSigChange, PlaylistError> {
        if tick <= 0 {
            return Err(PlaylistError::InvalidTick(tick));
        }
        let index = self
            .changes
            .binary_search_by_key(&tick, |change| change.tick)
            .map_err(|_| PlaylistError::MissingTimeSignature(tick))?;
        Ok(self.changes.remove(index))
    }

    /// Signature in force at a tick. Before the first change the first
    /// signature holds.
    pub fn signature_at(&self, tick: Tick) -> TimeSignature {
        let index = self.changes.partition_point(|change| change.tick <= tick);
        if index == 0 {
            self.changes[0].signature
        } else {
            self.changes[index - 1].signature
        }
    }

    /// Bar length at a tick, in ticks.
    pub fn bar_ticks_at(&self, tick: Tick) -> Tick {
        self.signature_at(tick).bar_ticks()
    }

    /// Zero-based bar and beat of a tick. Bars restart at each change, so a
    /// change always starts a new bar.
    pub fn bar_beat(&self, tick: Tick) -> Result<(u64, u8), PlaylistError> {
        if tick < 0 {
            return Err(PlaylistError::InvalidTick(tick));
        }
        let mut bars = 0_u64;
        let mut segment_start = self.changes[0].tick;
        let mut signature = self.changes[0].signature;
        for change in self.changes.iter().skip(1) {
            if change.tick > tick {
                break;
            }
            bars += bars_in(change.tick - segment_start, signature.bar_ticks());
            segment_start = change.tick;
            signature = change.signature;
        }
        let local = tick - segment_start;
        let bar_ticks = signature.bar_ticks();
        bars += (local / bar_ticks) as u64;
        let beat = ((local % bar_ticks) / signature.ticks_per_beat()) as u8;
        Ok((bars, beat))
    }

    /// First tick of a zero-based bar and beat. A change that is not on a bar
    /// line still starts the next bar number, so the short bar before it can
    /// be addressed by `bar_beat` but not by a full `bar_tick` range.
    pub fn bar_tick(&self, bar: u64, beat: u8) -> Result<Tick, PlaylistError> {
        let mut remaining = bar;
        for (index, change) in self.changes.iter().enumerate() {
            let bar_ticks = change.signature.bar_ticks();
            let segment_bars = match self.changes.get(index + 1) {
                Some(next) => bars_in(next.tick - change.tick, bar_ticks),
                None => u64::MAX,
            };
            if remaining < segment_bars {
                if beat >= change.signature.numerator() {
                    return Err(PlaylistError::InvalidBar { bar, beat });
                }
                return Ok(change.tick
                    + (remaining as Tick) * bar_ticks
                    + i64::from(beat) * change.signature.ticks_per_beat());
            }
            if segment_bars == u64::MAX {
                break;
            }
            remaining -= segment_bars;
        }
        Err(PlaylistError::InvalidBar { bar, beat })
    }

    /// Length in ticks from `start` to the start of the bar `bars` bars later.
    /// The bar numbering is the same as `bar_beat`, so an off-bar change and a
    /// start inside a bar both stop at the right bar line.
    pub fn length_for_bars(&self, start: Tick, bars: u32) -> Tick {
        let start = start.max(0);
        let Ok((bar, _)) = self.bar_beat(start) else {
            return 0;
        };
        match self.bar_tick(bar.saturating_add(u64::from(bars)), 0) {
            Ok(end) => (end - start).max(0),
            Err(_) => 0,
        }
    }
}

/// Full or partial bars in a segment. A partial bar counts as one bar so that
/// a change always increments the bar number.
fn bars_in(ticks: Tick, bar_ticks: Tick) -> u64 {
    if ticks <= 0 || bar_ticks <= 0 {
        return 0;
    }
    ((ticks + bar_ticks - 1) / bar_ticks) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_math_follows_the_note_value() {
        let common = TimeSignature::new(4, 4).unwrap();
        assert_eq!(common.ticks_per_beat(), 96);
        assert_eq!(common.bar_ticks(), 384);
        assert_eq!(common.name(), "4/4");
        let six_eight = TimeSignature::new(6, 8).unwrap();
        assert_eq!(six_eight.ticks_per_beat(), 48);
        assert_eq!(six_eight.bar_ticks(), 288);
        assert_eq!(TimeSignature::default(), common);
    }

    #[test]
    fn bad_signatures_are_refused() {
        assert!(TimeSignature::new(0, 4).is_err());
        assert!(TimeSignature::new(65, 4).is_err());
        assert!(TimeSignature::new(5, 0).is_err());
        assert!(TimeSignature::new(5, 3).is_err());
        assert!(TimeSignature::new(7, 8).is_ok());
        assert!(TimeSignature::new(3, 64).is_ok());
    }

    #[test]
    fn bars_restart_at_each_change() {
        let mut map = TimeSigMap::default();
        map.set(768, TimeSignature::new(3, 4).unwrap()).unwrap();
        assert_eq!(map.changes().len(), 2);
        assert_eq!(map.signature_at(0).name(), "4/4");
        assert_eq!(map.signature_at(767).name(), "4/4");
        assert_eq!(map.signature_at(768).name(), "3/4");
        assert_eq!(map.bar_beat(0).unwrap(), (0, 0));
        assert_eq!(map.bar_beat(384).unwrap(), (1, 0));
        assert_eq!(map.bar_beat(768).unwrap(), (2, 0));
        assert_eq!(map.bar_beat(1056).unwrap(), (3, 0));
        assert_eq!(map.bar_beat(1152).unwrap(), (3, 1));
        assert_eq!(map.bar_tick(2, 0).unwrap(), 768);
        assert_eq!(map.bar_tick(3, 2).unwrap(), 1248);
        assert_eq!(map.bar_ticks_at(1056), 288);
    }

    #[test]
    fn changes_replace_and_tick_zero_stays() {
        let mut map = TimeSigMap::default();
        map.set(0, TimeSignature::new(7, 8).unwrap()).unwrap();
        assert_eq!(map.changes().len(), 1);
        assert_eq!(map.signature_at(0).name(), "7/8");
        assert!(map.remove(0).is_err());
        assert_eq!(map.remove(96), Err(PlaylistError::MissingTimeSignature(96)));
        map.set(384, TimeSignature::new(5, 4).unwrap()).unwrap();
        assert_eq!(map.remove(384).unwrap().signature.numerator(), 5);
        assert_eq!(map.changes().len(), 1);
        assert!(map.set(-1, TimeSignature::default()).is_err());
        assert!(map.bar_tick(0, 7).is_err());
        assert!(map.bar_beat(-1).is_err());
    }

    #[test]
    fn a_change_off_the_bar_line_starts_the_next_bar() {
        let mut map = TimeSigMap::default();
        map.set(100, TimeSignature::new(3, 4).unwrap()).unwrap();
        assert_eq!(map.bar_beat(99).unwrap(), (0, 1));
        assert_eq!(map.bar_beat(100).unwrap(), (1, 0));
        assert_eq!(map.bar_tick(1, 0).unwrap(), 100);
        assert_eq!(map.bar_beat(388).unwrap(), (2, 0));
    }

    #[test]
    fn a_later_beat_uses_the_signature_of_its_own_section() {
        let mut map = TimeSigMap::default();
        map.set(768, TimeSignature::new(7, 8).unwrap()).unwrap();
        assert_eq!(map.bar_tick(2, 5).unwrap(), 768 + 5 * 48);
        assert_eq!(map.bar_beat(1008).unwrap(), (2, 5));
        assert!(map.bar_tick(2, 7).is_err());
    }

    #[test]
    fn bar_lengths_follow_each_change() {
        let mut map = TimeSigMap::default();
        map.set(768, TimeSignature::new(3, 4).unwrap()).unwrap();
        assert_eq!(map.length_for_bars(0, 1), 384);
        assert_eq!(map.length_for_bars(0, 2), 768);
        assert_eq!(map.length_for_bars(0, 3), 1056);
        assert_eq!(map.length_for_bars(768, 2), 576);
        assert_eq!(map.length_for_bars(0, 0), 0);
    }

    #[test]
    fn bar_lengths_stop_at_off_bar_changes_and_mid_bar_starts() {
        let mut map = TimeSigMap::default();
        map.set(100, TimeSignature::new(3, 4).unwrap()).unwrap();
        assert_eq!(map.length_for_bars(0, 1), 100);
        assert_eq!(map.length_for_bars(0, 2), 388);
        assert_eq!(map.length_for_bars(99, 1), 1);

        let mut map = TimeSigMap::default();
        map.set(384, TimeSignature::new(3, 4).unwrap()).unwrap();
        assert_eq!(map.length_for_bars(200, 1), 184);
        assert_eq!(map.length_for_bars(200, 2), 472);
    }
}
