//! Patterns, clips and arrangement note resolution.
//!
//! The reference keeps one 138400-byte `TPLArrangement` object with no virtual
//! slots. `TPatternObserver` is 24 B, `TUndoEvent_PatternData` is 64 B with 3
//! slots, and `TPLClipPropForm` is 2400 B with 115 slots. The string table
//! names pattern length get/set/increment, "find first / next empty" pattern
//! creation, clip properties and playlist track locks.
//!
//! See `08-sequencer.md` section 8.

use crate::{lanes::ControllerLane, note::NoteSet, SequencerError, Tick, BAR_TICKS};

/// Longest pattern length in bars. The reference menu stops at 16 bars; the
/// model allows 64 for longer recordings.
pub const MAX_PATTERN_BARS: u32 = 64;

/// One pattern: notes, lanes and a length.
#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    /// Stable id, starting at 1.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// Note color index.
    pub color: u8,
    /// Length in ticks.
    pub length: Tick,
    /// Notes in start order.
    pub notes: NoteSet,
    /// Controller lanes.
    pub lanes: Vec<ControllerLane>,
}

impl Pattern {
    /// Build a pattern of `bars` 4/4 bars.
    pub fn new(id: u32, name: impl Into<String>, bars: u32) -> Result<Self, SequencerError> {
        if id == 0 {
            return Err(SequencerError::InvalidPattern(0));
        }
        if bars == 0 || bars > MAX_PATTERN_BARS {
            return Err(SequencerError::InvalidLength(Tick::from(bars) * BAR_TICKS));
        }
        Ok(Self {
            id,
            name: name.into(),
            color: 0,
            length: Tick::from(bars) * BAR_TICKS,
            notes: NoteSet::new(),
            lanes: Vec::new(),
        })
    }

    /// Length in whole bars.
    pub fn bars(&self) -> u32 {
        (self.length / BAR_TICKS).max(0) as u32
    }

    /// Set the length in bars. The notes are not moved.
    pub fn set_bars(&mut self, bars: u32) -> Result<(), SequencerError> {
        if bars == 0 || bars > MAX_PATTERN_BARS {
            return Err(SequencerError::InvalidLength(Tick::from(bars) * BAR_TICKS));
        }
        self.length = Tick::from(bars) * BAR_TICKS;
        Ok(())
    }

    /// Remove every note. Lanes stay.
    pub fn clear_notes(&mut self) {
        self.notes.clear();
    }

    /// One controller lane.
    pub fn lane(&self, controller: u8) -> Option<&ControllerLane> {
        self.lanes
            .iter()
            .find(|lane| lane.controller() == controller)
    }

    /// One controller lane, created on first use.
    pub fn lane_mut(&mut self, controller: u8) -> Result<&mut ControllerLane, SequencerError> {
        if let Some(index) = self
            .lanes
            .iter()
            .position(|lane| lane.controller() == controller)
        {
            return Ok(&mut self.lanes[index]);
        }
        self.lanes.push(ControllerLane::new(controller)?);
        Ok(self.lanes.last_mut().expect("the lane was just pushed"))
    }
}

/// Patterns by id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PatternBank {
    patterns: Vec<Pattern>,
}

impl PatternBank {
    /// Start with no pattern.
    pub const fn new() -> Self {
        Self {
            patterns: Vec::new(),
        }
    }

    /// Number of patterns.
    pub fn len(&self) -> usize {
        self.patterns.len()
    }

    /// True when the bank is empty.
    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    /// All patterns.
    pub fn patterns(&self) -> &[Pattern] {
        &self.patterns
    }

    /// One pattern by id.
    pub fn get(&self, id: u32) -> Option<&Pattern> {
        self.patterns.iter().find(|pattern| pattern.id == id)
    }

    /// One pattern by id, for editing.
    pub fn get_mut(&mut self, id: u32) -> Option<&mut Pattern> {
        self.patterns.iter_mut().find(|pattern| pattern.id == id)
    }

    /// True when the id is used.
    pub fn contains(&self, id: u32) -> bool {
        self.get(id).is_some()
    }

    /// Add a pattern. A duplicate id is refused.
    pub fn insert(&mut self, pattern: Pattern) -> Result<usize, SequencerError> {
        if self.contains(pattern.id) {
            return Err(SequencerError::DuplicatePattern(pattern.id));
        }
        self.patterns.push(pattern);
        Ok(self.patterns.len() - 1)
    }

    /// Create a pattern with the lowest free id, starting at 1. This is the
    /// reference "find first / next empty" rule.
    pub fn create(&mut self, name: impl Into<String>, bars: u32) -> Result<u32, SequencerError> {
        let mut id = 1;
        while self.contains(id) {
            id += 1;
        }
        let pattern = Pattern::new(id, name, bars)?;
        self.insert(pattern)?;
        Ok(id)
    }

    /// Remove one pattern.
    pub fn remove(&mut self, id: u32) -> Option<Pattern> {
        let index = self.patterns.iter().position(|pattern| pattern.id == id)?;
        Some(self.patterns.remove(index))
    }
}

/// One placed pattern on a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clip {
    /// Pattern id.
    pub pattern: u32,
    /// Track index.
    pub track: u32,
    /// Start tick on the timeline.
    pub start: Tick,
    /// Clip length in ticks.
    pub length: Tick,
    /// First pattern tick that the clip shows.
    pub offset: Tick,
}

impl Clip {
    /// Build a clip.
    pub fn new(
        pattern: u32,
        track: u32,
        start: Tick,
        length: Tick,
        offset: Tick,
    ) -> Result<Self, SequencerError> {
        if pattern == 0 {
            return Err(SequencerError::InvalidPattern(0));
        }
        if start < 0 {
            return Err(SequencerError::InvalidTick(start));
        }
        if length < 1 {
            return Err(SequencerError::InvalidLength(length));
        }
        if offset < 0 {
            return Err(SequencerError::InvalidTick(offset));
        }
        Ok(Self {
            pattern,
            track,
            start,
            length,
            offset,
        })
    }

    /// Exclusive end tick.
    pub fn end(&self) -> Tick {
        self.start.saturating_add(self.length)
    }
}

/// One note resolved from a clip into the timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayEvent {
    /// Absolute start tick.
    pub tick: Tick,
    /// MIDI key.
    pub key: u8,
    /// Attack velocity.
    pub velocity: u8,
    /// Played length, trimmed at the clip and pattern ends.
    pub length: Tick,
    /// Pan -64..=64.
    pub pan: i8,
    /// Pitch offset in cents.
    pub pitch: f32,
    /// Slide flag.
    pub slide: bool,
    /// Portamento flag.
    pub porta: bool,
    /// Track index.
    pub track: u32,
    /// Source pattern id.
    pub pattern: u32,
}

/// A clip timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Arrangement {
    /// Number of tracks. Track indexes are 0..track_count.
    pub track_count: u32,
    clips: Vec<Clip>,
}

impl Arrangement {
    /// Build an arrangement with at least one track.
    pub fn new(track_count: u32) -> Result<Self, SequencerError> {
        if track_count == 0 {
            return Err(SequencerError::InvalidTrack(0));
        }
        Ok(Self {
            track_count,
            clips: Vec::new(),
        })
    }

    /// Clips in insertion order.
    pub fn clips(&self) -> &[Clip] {
        &self.clips
    }

    /// Clips on one track.
    pub fn clips_on(&self, track: u32) -> Vec<&Clip> {
        self.clips
            .iter()
            .filter(|clip| clip.track == track)
            .collect()
    }

    /// Add a clip. A clip cannot overlap another clip on the same track.
    pub fn add_clip(&mut self, clip: Clip) -> Result<usize, SequencerError> {
        if clip.track >= self.track_count {
            return Err(SequencerError::InvalidTrack(clip.track));
        }
        if clip.start.checked_add(clip.length).is_none() {
            return Err(SequencerError::InvalidTick(clip.start));
        }
        let end = clip.end();
        let overlaps = self.clips.iter().any(|known| {
            known.track == clip.track && known.start < end && clip.start < known.end()
        });
        if overlaps {
            return Err(SequencerError::Overlap {
                track: clip.track,
                tick: clip.start,
            });
        }
        self.clips.push(clip);
        Ok(self.clips.len() - 1)
    }

    /// Remove one clip by index.
    pub fn remove_clip(&mut self, index: usize) -> Option<Clip> {
        if index >= self.clips.len() {
            return None;
        }
        Some(self.clips.remove(index))
    }

    /// Move a clip to a track and start tick.
    pub fn move_clip(
        &mut self,
        index: usize,
        track: u32,
        start: Tick,
    ) -> Result<(), SequencerError> {
        if index >= self.clips.len() {
            return Err(SequencerError::InvalidTick(index as Tick));
        }
        if track >= self.track_count {
            return Err(SequencerError::InvalidTrack(track));
        }
        if start < 0 || start.checked_add(self.clips[index].length).is_none() {
            return Err(SequencerError::InvalidTick(start));
        }
        let end = start.saturating_add(self.clips[index].length);
        let overlaps = self.clips.iter().enumerate().any(|(other, clip)| {
            other != index && clip.track == track && clip.start < end && start < clip.end()
        });
        if overlaps {
            return Err(SequencerError::Overlap { track, tick: start });
        }
        self.clips[index].track = track;
        self.clips[index].start = start;
        Ok(())
    }

    /// Change one clip's length without moving its start. The new end must
    /// not overlap the next clip on the same track.
    pub fn resize_clip(&mut self, index: usize, length: Tick) -> Result<(), SequencerError> {
        if length < 1 {
            return Err(SequencerError::InvalidLength(length));
        }
        let Some(clip) = self.clips.get(index).copied() else {
            return Err(SequencerError::InvalidTick(index as Tick));
        };
        let end = clip
            .start
            .checked_add(length)
            .ok_or(SequencerError::InvalidTick(clip.start))?;
        let overlaps = self.clips.iter().enumerate().any(|(other, known)| {
            other != index
                && known.track == clip.track
                && known.start < end
                && clip.start < known.end()
        });
        if overlaps {
            return Err(SequencerError::Overlap {
                track: clip.track,
                tick: clip.start,
            });
        }
        self.clips[index].length = length;
        Ok(())
    }

    /// Split a clip at a tick inside it. The right half is inserted after the
    /// left half and keeps the source offset that matches the split.
    pub fn split_clip(&mut self, index: usize, at: Tick) -> Result<usize, SequencerError> {
        let clip = self
            .clips
            .get(index)
            .ok_or(SequencerError::InvalidTick(index as Tick))?;
        if at <= clip.start || at >= clip.end() {
            return Err(SequencerError::InvalidTick(at));
        }
        let mut right = *clip;
        let left_length = at - clip.start;
        let right_length = clip.end() - at;
        let offset = clip.offset.saturating_add(left_length);
        self.clips[index].length = left_length;
        right.start = at;
        right.length = right_length;
        right.offset = offset;
        self.clips.insert(index + 1, right);
        Ok(index + 1)
    }

    /// Copy a clip to a track and start tick.
    pub fn duplicate_clip(
        &mut self,
        index: usize,
        track: u32,
        start: Tick,
    ) -> Result<usize, SequencerError> {
        let mut copy = *self
            .clips
            .get(index)
            .ok_or(SequencerError::InvalidTick(index as Tick))?;
        copy.track = track;
        copy.start = start;
        self.add_clip(copy)
    }

    /// Merge two adjacent clips that use the same pattern.
    pub fn merge_clips(&mut self, left: usize, right: usize) -> Result<(), SequencerError> {
        if left == right || left >= self.clips.len() || right >= self.clips.len() {
            return Err(SequencerError::InvalidTick(right as Tick));
        }
        let left_clip = &self.clips[left];
        let right_clip = &self.clips[right];
        if left_clip.track != right_clip.track
            || left_clip.pattern != right_clip.pattern
            || left_clip.end() != right_clip.start
        {
            return Err(SequencerError::InvalidTick(right_clip.start));
        }
        let length = left_clip.length.saturating_add(right_clip.length);
        self.clips[left].length = length;
        self.clips.remove(right);
        Ok(())
    }

    /// Resolve every note that starts in `from..to`. A clip trims the pattern
    /// content at its own end, the pattern length trims it too, and the
    /// content is not looped.
    pub fn events(
        &self,
        bank: &PatternBank,
        from: Tick,
        to: Tick,
    ) -> Result<Vec<PlayEvent>, SequencerError> {
        if from < 0 {
            return Err(SequencerError::InvalidTick(from));
        }
        if to <= from {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for clip in &self.clips {
            let pattern = bank
                .get(clip.pattern)
                .ok_or(SequencerError::UnknownPattern(clip.pattern))?;
            let clip_end = clip.end();
            for note in pattern.notes.iter() {
                if note.muted || note.start >= pattern.length {
                    continue;
                }
                let tick = clip.start - clip.offset + note.start;
                if tick < clip.start || tick >= clip_end {
                    continue;
                }
                if tick < from || tick >= to {
                    continue;
                }
                let note_end = note.end().min(pattern.length);
                out.push(PlayEvent {
                    tick,
                    key: note.key,
                    velocity: note.velocity,
                    length: (note_end - note.start).min(clip_end - tick).max(1),
                    pan: note.pan,
                    pitch: note.pitch,
                    slide: note.slide,
                    porta: note.porta,
                    track: note.track.unwrap_or(clip.track),
                    pattern: clip.pattern,
                });
            }
        }
        out.sort_by_key(|event| (event.tick, event.track, event.key));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::note::Note;

    #[test]
    fn pattern_length_is_whole_bars() {
        let mut pattern = Pattern::new(1, "intro", 2).unwrap();
        assert_eq!(pattern.length, 2 * BAR_TICKS);
        assert_eq!(pattern.bars(), 2);
        pattern.set_bars(4).unwrap();
        assert_eq!(pattern.bars(), 4);
        assert_eq!(pattern.set_bars(0), Err(SequencerError::InvalidLength(0)));
        assert_eq!(
            Pattern::new(0, "bad", 1),
            Err(SequencerError::InvalidPattern(0))
        );
    }

    #[test]
    fn bank_uses_the_lowest_free_id() {
        let mut bank = PatternBank::new();
        assert!(bank.is_empty());
        assert_eq!(bank.create("a", 1).unwrap(), 1);
        assert_eq!(bank.create("b", 1).unwrap(), 2);
        bank.remove(1).unwrap();
        assert_eq!(bank.create("c", 1).unwrap(), 1);
        assert_eq!(bank.len(), 2);
        assert!(bank.contains(1));
        assert_eq!(
            bank.insert(Pattern::new(1, "dup", 1).unwrap()).unwrap_err(),
            SequencerError::DuplicatePattern(1)
        );
        assert_eq!(bank.get(2).unwrap().name, "b");
        bank.get_mut(2).unwrap().name = "b2".into();
        assert_eq!(bank.get(2).unwrap().name, "b2");
    }

    #[test]
    fn lane_is_created_once() {
        let mut pattern = Pattern::new(1, "p", 1).unwrap();
        assert!(pattern.lane(1).is_none());
        pattern.lane_mut(1).unwrap().add(0, 64).unwrap();
        pattern.lane_mut(1).unwrap().add(24, 100).unwrap();
        assert_eq!(pattern.lanes.len(), 1);
        assert_eq!(pattern.lane(1).unwrap().len(), 2);
        assert_eq!(
            pattern.lane_mut(200).unwrap_err(),
            SequencerError::InvalidController(200)
        );
    }

    #[test]
    fn clips_refuse_overlap_and_bad_tracks() {
        let mut arrangement = Arrangement::new(2).unwrap();
        arrangement
            .add_clip(Clip::new(1, 0, 0, 96, 0).unwrap())
            .unwrap();
        arrangement
            .add_clip(Clip::new(1, 1, 0, 96, 0).unwrap())
            .unwrap();
        assert_eq!(
            arrangement.add_clip(Clip::new(1, 0, 48, 96, 0).unwrap()),
            Err(SequencerError::Overlap { track: 0, tick: 48 })
        );
        assert_eq!(
            arrangement.add_clip(Clip::new(1, 2, 200, 96, 0).unwrap()),
            Err(SequencerError::InvalidTrack(2))
        );
        assert_eq!(arrangement.clips_on(1).len(), 1);
        assert!(arrangement.remove_clip(9).is_none());
    }

    #[test]
    fn clips_trim_and_offset_the_pattern_content() {
        let mut bank = PatternBank::new();
        let id = bank.create("p", 1).unwrap();
        let pattern = bank.get_mut(id).unwrap();
        pattern.notes.add(Note::new(60, 0, 24).unwrap()).unwrap();
        pattern.notes.add(Note::new(62, 48, 24).unwrap()).unwrap();
        pattern.notes.add(Note::new(64, 96, 72).unwrap()).unwrap();

        let mut arrangement = Arrangement::new(1).unwrap();
        arrangement
            .add_clip(Clip::new(id, 0, 100, 96, 24).unwrap())
            .unwrap();
        let events = arrangement.events(&bank, 0, 1000).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].tick, 124);
        assert_eq!(events[0].key, 62);
        assert_eq!(events[0].length, 24);
        assert_eq!(events[1].tick, 172);
        assert_eq!(events[1].key, 64);
        assert_eq!(events[1].length, 24);
        assert_eq!(events[1].track, 0);
        assert_eq!(events[1].pattern, id);
    }

    #[test]
    fn a_note_channel_overrides_the_clip_track_only_when_it_is_set() {
        let mut bank = PatternBank::new();
        let id = bank.create("p", 1).unwrap();
        let pattern = bank.get_mut(id).unwrap();
        pattern.notes.add(Note::new(60, 0, 24).unwrap()).unwrap();
        pattern
            .notes
            .add(Note::new(36, 24, 24).unwrap().with_track(1))
            .unwrap();
        let mut arrangement = Arrangement::new(3).unwrap();
        arrangement
            .add_clip(Clip::new(id, 2, 0, 96, 0).unwrap())
            .unwrap();
        let events = arrangement.events(&bank, 0, 96).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].track, 2, "a plain note follows the clip track");
        assert_eq!(events[1].track, 1, "an explicit channel wins");
    }

    #[test]
    fn events_are_sorted_and_filtered_by_block() {
        let mut bank = PatternBank::new();
        let id = bank.create("p", 1).unwrap();
        let pattern = bank.get_mut(id).unwrap();
        pattern.notes.add(Note::new(64, 0, 12).unwrap()).unwrap();
        pattern.notes.add(Note::new(60, 24, 12).unwrap()).unwrap();
        let mut arrangement = Arrangement::new(2).unwrap();
        arrangement
            .add_clip(Clip::new(id, 1, 0, 96, 0).unwrap())
            .unwrap();
        arrangement
            .add_clip(Clip::new(id, 0, 0, 96, 0).unwrap())
            .unwrap();
        let events = arrangement.events(&bank, 0, 96).unwrap();
        assert_eq!(events[0].tick, 0);
        assert!(events[0].track <= events[1].track);
        assert_eq!(events.len(), 4);
        assert!(arrangement.events(&bank, 30, 30).unwrap().is_empty());
        assert_eq!(
            arrangement.events(&bank, -1, 10),
            Err(SequencerError::InvalidTick(-1))
        );
    }

    #[test]
    fn a_shortened_pattern_trims_its_notes() {
        let mut bank = PatternBank::new();
        let id = bank.create("p", 4).unwrap();
        let pattern = bank.get_mut(id).unwrap();
        pattern.notes.add(Note::new(60, 0, 500).unwrap()).unwrap();
        pattern.notes.add(Note::new(64, 400, 24).unwrap()).unwrap();
        pattern.set_bars(1).unwrap();

        let mut arrangement = Arrangement::new(1).unwrap();
        arrangement
            .add_clip(Clip::new(id, 0, 0, 4 * BAR_TICKS, 0).unwrap())
            .unwrap();
        let events = arrangement.events(&bank, 0, 4 * BAR_TICKS).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].key, 60);
        assert_eq!(events[0].length, BAR_TICKS);
    }

    #[test]
    fn a_missing_pattern_is_an_error() {
        let mut arrangement = Arrangement::new(1).unwrap();
        arrangement
            .add_clip(Clip::new(9, 0, 0, 96, 0).unwrap())
            .unwrap();
        assert_eq!(
            arrangement.events(&PatternBank::new(), 0, 96),
            Err(SequencerError::UnknownPattern(9))
        );
    }
}
