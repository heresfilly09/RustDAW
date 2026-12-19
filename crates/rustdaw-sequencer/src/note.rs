//! The MIDI note record and the sorted note set.
//!
//! The reference recording channel keeps the note array at `+8`, a record
//! stride at `+0x10` and a count at `+0x14` (helper `0xEDD0E0`). The max-end
//! body at `0xC5C980` reads the start at `+0`, clamps the length at `+8` to at
//! least one tick, and keeps `start + length`. The piano-roll API names the
//! note fields: pitch, velocity, pan, color, selected, slide and porta.
//!
//! See `08-sequencer.md` section 3.

use crate::{SequencerError, Tick};

/// Number of MIDI keys.
pub const KEY_COUNT: u8 = 128;

/// One note in a pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    /// MIDI key 0..=127.
    pub key: u8,
    /// Start tick.
    pub start: Tick,
    /// Length in ticks, at least one.
    pub length: Tick,
    /// Engine instrument channel. `None` follows the arrangement clip track.
    pub track: Option<u32>,
    /// Attack velocity 0..=127.
    pub velocity: u8,
    /// Pan -64..=64.
    pub pan: i8,
    /// Pitch offset in cents.
    pub pitch: f32,
    /// Note color index.
    pub color: u8,
    /// Mirrors the reference note property. `NoteEditor` keeps its own index
    /// selection, so this flag is for display and storage.
    pub selected: bool,
    /// True when the note slides to the next note.
    pub slide: bool,
    /// True when the note uses portamento.
    pub porta: bool,
    /// True when the note is muted and skipped during playback.
    pub muted: bool,
}

impl Note {
    /// Build a note with velocity 100, centered pan and no flags.
    pub fn new(key: u8, start: Tick, length: Tick) -> Result<Self, SequencerError> {
        if key >= KEY_COUNT {
            return Err(SequencerError::InvalidKey(key));
        }
        if start < 0 {
            return Err(SequencerError::InvalidTick(start));
        }
        if length < 1 {
            return Err(SequencerError::InvalidLength(length));
        }
        Ok(Self {
            key,
            start,
            length,
            track: None,
            velocity: 100,
            pan: 0,
            pitch: 0.0,
            color: 0,
            selected: false,
            slide: false,
            porta: false,
            muted: false,
        })
    }

    /// Put the note on one instrument channel.
    pub fn with_track(mut self, track: u32) -> Self {
        self.track = Some(track);
        self
    }

    /// Set the attack velocity.
    pub fn with_velocity(mut self, velocity: u8) -> Result<Self, SequencerError> {
        if velocity > 127 {
            return Err(SequencerError::InvalidVelocity(velocity));
        }
        self.velocity = velocity;
        Ok(self)
    }

    /// Exclusive end tick.
    pub fn end(&self) -> Tick {
        self.start.saturating_add(self.length)
    }

    /// True when every field is inside its range.
    pub fn is_valid(&self) -> bool {
        self.key < KEY_COUNT
            && self.start >= 0
            && self.length >= 1
            && self.velocity <= 127
            && (-64..=64).contains(&self.pan)
            && self.pitch.is_finite()
    }
}

/// Note name with the scientific octave: MIDI 60 is C4.
pub fn note_name(key: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let octave = i32::from(key / 12) - 1;
    format!("{}{}", NAMES[usize::from(key % 12)], octave)
}

/// True for the five black keys in each octave.
pub fn is_black_key(key: u8) -> bool {
    matches!(key % 12, 1 | 3 | 6 | 8 | 10)
}

/// A note collection ordered by start tick, then key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NoteSet {
    notes: Vec<Note>,
}

impl NoteSet {
    /// Start with no notes.
    pub const fn new() -> Self {
        Self { notes: Vec::new() }
    }

    /// Build a set from notes and sort it. Invalid notes are dropped.
    pub fn from_notes(notes: Vec<Note>) -> Self {
        let mut set = Self {
            notes: notes.into_iter().filter(Note::is_valid).collect(),
        };
        set.sort();
        set
    }

    /// Number of notes.
    pub fn len(&self) -> usize {
        self.notes.len()
    }

    /// True when there are no notes.
    pub fn is_empty(&self) -> bool {
        self.notes.is_empty()
    }

    /// The notes in order.
    pub fn notes(&self) -> &[Note] {
        &self.notes
    }

    /// One note by index.
    pub fn get(&self, index: usize) -> Option<&Note> {
        self.notes.get(index)
    }

    /// One note by index, for a direct field edit.
    pub fn get_mut(&mut self, index: usize) -> Option<&mut Note> {
        self.notes.get_mut(index)
    }

    /// Add one note and keep the order. Returns the new index.
    pub fn add(&mut self, note: Note) -> Result<usize, SequencerError> {
        if !note.is_valid() {
            if note.key >= KEY_COUNT {
                return Err(SequencerError::InvalidKey(note.key));
            }
            if note.start < 0 {
                return Err(SequencerError::InvalidTick(note.start));
            }
            if note.length < 1 {
                return Err(SequencerError::InvalidLength(note.length));
            }
            if note.velocity > 127 {
                return Err(SequencerError::InvalidVelocity(note.velocity));
            }
            return Err(SequencerError::InvalidNote);
        }
        let index = self
            .notes
            .partition_point(|known| (known.start, known.key) <= (note.start, note.key));
        self.notes.insert(index, note);
        Ok(index)
    }

    /// Remove and return one note.
    pub fn remove(&mut self, index: usize) -> Result<Note, SequencerError> {
        if index >= self.notes.len() {
            return Err(SequencerError::NoteNotFound(index));
        }
        Ok(self.notes.remove(index))
    }

    /// Remove every note.
    pub fn clear(&mut self) {
        self.notes.clear();
    }

    /// Restore the `(start, key)` order.
    pub fn sort(&mut self) {
        self.notes.sort_by_key(|note| (note.start, note.key));
    }

    /// Highest note end, or zero for an empty set. This is the reference
    /// recording-channel scan.
    pub fn max_end(&self) -> Tick {
        self.notes.iter().map(Note::end).max().unwrap_or(0).max(0)
    }

    /// Notes that start inside `start..end`.
    pub fn range(&self, start: Tick, end: Tick) -> Vec<&Note> {
        if end <= start {
            return Vec::new();
        }
        self.notes
            .iter()
            .filter(|note| note.start >= start && note.start < end)
            .collect()
    }

    /// Notes in order.
    pub fn iter(&self) -> std::slice::Iter<'_, Note> {
        self.notes.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_validates_its_range() {
        assert_eq!(Note::new(128, 0, 1), Err(SequencerError::InvalidKey(128)));
        assert_eq!(Note::new(0, -1, 1), Err(SequencerError::InvalidTick(-1)));
        assert_eq!(Note::new(0, 0, 0), Err(SequencerError::InvalidLength(0)));
        let note = Note::new(60, 0, 24).unwrap();
        assert_eq!(note.velocity, 100);
        assert_eq!(note.end(), 24);
        assert_eq!(note.clone().with_velocity(127).unwrap().velocity, 127);
        assert_eq!(
            note.with_velocity(128),
            Err(SequencerError::InvalidVelocity(128))
        );
    }

    #[test]
    fn names_and_black_keys_follow_the_keyboard() {
        assert_eq!(note_name(60), "C4");
        assert_eq!(note_name(61), "C#4");
        assert_eq!(note_name(127), "G9");
        assert!(is_black_key(61));
        assert!(!is_black_key(60));
        assert!(!is_black_key(64));
        assert_eq!(KEY_COUNT, 128);
    }

    #[test]
    fn add_refuses_an_out_of_range_pan() {
        let mut set = NoteSet::new();
        let mut note = Note::new(60, 0, 12).unwrap();
        note.pan = 100;
        assert_eq!(set.add(note), Err(SequencerError::InvalidNote));
        assert!(set.is_empty());
    }

    #[test]
    fn set_orders_notes_and_keeps_indexes() {
        let mut set = NoteSet::new();
        assert_eq!(set.add(Note::new(60, 48, 12).unwrap()).unwrap(), 0);
        assert_eq!(set.add(Note::new(64, 0, 12).unwrap()).unwrap(), 0);
        assert_eq!(set.add(Note::new(62, 48, 12).unwrap()).unwrap(), 2);
        assert_eq!(set.notes()[0].key, 64);
        assert_eq!(set.notes()[1].key, 60);
        assert_eq!(set.notes()[2].key, 62);
        assert_eq!(set.len(), 3);
        assert!(!set.is_empty());
        assert_eq!(set.get(1).unwrap().key, 60);
        set.get_mut(1).unwrap().velocity = 50;
        assert_eq!(set.notes()[1].velocity, 50);
        assert_eq!(set.remove(1).unwrap().key, 60);
        assert_eq!(set.remove(9), Err(SequencerError::NoteNotFound(9)));
    }

    #[test]
    fn max_end_uses_the_reference_clamp() {
        let mut set = NoteSet::new();
        assert_eq!(set.max_end(), 0);
        set.add(Note::new(60, 10, 5).unwrap()).unwrap();
        set.add(Note::new(64, 30, 1).unwrap()).unwrap();
        set.add(Note::new(67, 20, 8).unwrap()).unwrap();
        assert_eq!(set.max_end(), 31);
    }

    #[test]
    fn range_filters_by_start() {
        let mut set = NoteSet::new();
        set.add(Note::new(60, 0, 24).unwrap()).unwrap();
        set.add(Note::new(64, 24, 24).unwrap()).unwrap();
        assert_eq!(set.range(0, 24).len(), 1);
        assert_eq!(set.range(0, 25).len(), 2);
        assert!(set.range(24, 24).is_empty());
        assert!(set.range(30, 20).is_empty());
    }

    #[test]
    fn from_notes_drops_invalid_notes_and_sorts() {
        let mut broken = Note::new(60, 0, 12).unwrap();
        broken.length = 0;
        let set = NoteSet::from_notes(vec![
            Note::new(64, 8, 8).unwrap(),
            broken,
            Note::new(62, 0, 8).unwrap(),
        ]);
        assert_eq!(set.len(), 2);
        assert_eq!(set.notes()[0].key, 62);
        assert_eq!(set.notes()[1].key, 64);
    }
}
