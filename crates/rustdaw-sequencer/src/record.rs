//! MIDI recording: note pairing, takes, loop wrap and commit.
//!
//! `TMidiRecorder` is 176 B in unit `Mixer.Recording.MIDI`.
//! `TMidiLoopRecorder` is 120 B in `LiveRec.MidiLoopRec`. The recording
//! channel scans notes with the helper at `0xEDD0E0` and the max-end body at
//! `0xC5C980`, which clamps every note length to at least one tick. Strings
//! name loop recording, blend-recorded-notes and the four rec-quantize menus.
//!
//! See `08-sequencer.md` section 10.

use crate::{
    note::Note,
    pattern::Pattern,
    quantize::{quantize_notes, QuantizeOptions},
    SequencerError, Tick,
};

/// How a take is written into a pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordMode {
    /// Clear the pattern and write the take.
    Replace,
    /// Keep the pattern and add the take.
    Blend,
}

/// Records MIDI notes into one take or a sequence of loop takes.
#[derive(Clone, Debug, PartialEq)]
pub struct MidiRecorder {
    mode: RecordMode,
    quantize: Option<QuantizeOptions>,
    active: bool,
    open: Vec<(u8, Tick, u8)>,
    notes: Vec<Note>,
    loop_range: Option<(Tick, Tick)>,
    takes: Vec<Vec<Note>>,
}

impl Default for MidiRecorder {
    fn default() -> Self {
        Self {
            mode: RecordMode::Replace,
            quantize: None,
            active: false,
            open: Vec::new(),
            notes: Vec::new(),
            loop_range: None,
            takes: Vec::new(),
        }
    }
}

impl MidiRecorder {
    /// Start with replace mode and no quantization.
    pub fn new() -> Self {
        Self::default()
    }

    /// The commit mode.
    pub const fn mode(&self) -> RecordMode {
        self.mode
    }

    /// Change the commit mode.
    pub fn set_mode(&mut self, mode: RecordMode) {
        self.mode = mode;
    }

    /// The quantize setting, if one is set.
    pub fn quantize(&self) -> Option<&QuantizeOptions> {
        self.quantize.as_ref()
    }

    /// Set or clear the quantize setting. A bad setting is refused.
    pub fn set_quantize(&mut self, options: Option<QuantizeOptions>) -> Result<(), SequencerError> {
        if let Some(options) = &options {
            options.validate()?;
        }
        self.quantize = options;
        Ok(())
    }

    /// True while a take is open.
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// The loop range, if loop recording is on.
    pub const fn loop_range(&self) -> Option<(Tick, Tick)> {
        self.loop_range
    }

    /// Every finished take, oldest first.
    pub fn takes(&self) -> &[Vec<Note>] {
        &self.takes
    }

    /// Notes of the open take.
    pub fn notes(&self) -> &[Note] {
        &self.notes
    }

    /// Open a take. Earlier takes stay.
    pub fn start(&mut self) {
        self.open.clear();
        self.notes.clear();
        self.active = true;
    }

    /// Set or clear the loop range. Ticks are pattern-local.
    pub fn set_loop(&mut self, range: Option<(Tick, Tick)>) -> Result<(), SequencerError> {
        if let Some((start, end)) = range {
            if start < 0 || end <= start {
                return Err(SequencerError::Midi(format!(
                    "invalid record loop {start}..{end}"
                )));
            }
        }
        self.loop_range = range;
        Ok(())
    }

    /// Record a note-on at a pattern-local tick.
    pub fn note_on(&mut self, tick: Tick, key: u8, velocity: u8) -> Result<(), SequencerError> {
        if !self.active {
            return Err(SequencerError::NotRecording);
        }
        if key >= 128 {
            return Err(SequencerError::InvalidKey(key));
        }
        if velocity > 127 {
            return Err(SequencerError::InvalidVelocity(velocity));
        }
        if tick < 0 {
            return Err(SequencerError::InvalidTick(tick));
        }
        let at = self.wrap_on(tick);
        // A retrigger closes the previous note of the same key at this tick.
        self.close_key(key, at)?;
        self.open.push((key, at, velocity));
        Ok(())
    }

    /// Record a note-off at a pattern-local tick.
    pub fn note_off(&mut self, tick: Tick, key: u8) -> Result<(), SequencerError> {
        if !self.active {
            return Err(SequencerError::NotRecording);
        }
        if tick < 0 {
            return Err(SequencerError::InvalidTick(tick));
        }
        let Some(index) = self.open.iter().rposition(|(open, _, _)| *open == key) else {
            return Err(SequencerError::NoteOffWithoutOn(key));
        };
        let (_, start, velocity) = self.open.remove(index);
        let end = self.wrap_off(tick, start);
        self.push_note(key, start, end.max(start + 1), velocity)?;
        Ok(())
    }

    /// Close the take at a pattern-local tick. Open notes end at the stop or
    /// at the loop end. Returns the finished take.
    pub fn stop(&mut self, tick: Tick) -> Result<Vec<Note>, SequencerError> {
        if !self.active {
            return Err(SequencerError::NotRecording);
        }
        if tick < 0 {
            return Err(SequencerError::InvalidTick(tick));
        }
        let close_at = match self.loop_range {
            Some((_, end)) => tick.min(end),
            None => tick,
        };
        let open = std::mem::take(&mut self.open);
        for (key, start, velocity) in open {
            self.push_note(key, start, close_at.max(start + 1), velocity)?;
        }
        let mut take = std::mem::take(&mut self.notes);
        take.sort_by_key(|note| (note.start, note.key));
        if let Some(options) = &self.quantize {
            quantize_notes(&mut take, options)?;
            take.sort_by_key(|note| (note.start, note.key));
        }
        self.takes.push(take.clone());
        self.active = false;
        Ok(take)
    }

    /// Drop the open take. Earlier takes stay.
    pub fn cancel(&mut self) {
        self.open.clear();
        self.notes.clear();
        self.active = false;
    }

    /// Write the last take into a pattern.
    pub fn commit(&mut self, pattern: &mut Pattern) -> Result<usize, SequencerError> {
        let take = self
            .takes
            .last()
            .ok_or_else(|| SequencerError::Midi("no recorded take".into()))?
            .clone();
        if self.mode == RecordMode::Replace {
            pattern.notes.clear();
        }
        let count = take.len();
        for note in take {
            pattern.notes.add(note)?;
        }
        Ok(count)
    }

    fn close_key(&mut self, key: u8, at: Tick) -> Result<(), SequencerError> {
        if let Some(index) = self.open.iter().rposition(|(open, _, _)| *open == key) {
            let (_, start, velocity) = self.open.remove(index);
            self.push_note(key, start, at.max(start + 1), velocity)?;
        }
        Ok(())
    }

    fn push_note(
        &mut self,
        key: u8,
        start: Tick,
        end: Tick,
        velocity: u8,
    ) -> Result<(), SequencerError> {
        let end = match self.loop_range {
            Some((_, loop_end)) => end.min(loop_end).max(start + 1),
            None => end.max(start + 1),
        };
        let note = Note::new(key, start, end - start)?.with_velocity(velocity)?;
        self.notes.push(note);
        Ok(())
    }

    fn wrap_on(&self, tick: Tick) -> Tick {
        match self.loop_range {
            Some((start, end)) => {
                if tick < start {
                    start
                } else if tick >= end {
                    start + (tick - start) % (end - start)
                } else {
                    tick
                }
            }
            None => tick,
        }
    }

    fn wrap_off(&self, tick: Tick, note_start: Tick) -> Tick {
        match self.loop_range {
            Some((_, end)) => {
                let mapped = self.wrap_on(tick);
                if mapped <= note_start {
                    end
                } else {
                    mapped
                }
            }
            None => tick,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quantize::Grid;

    fn recorder() -> MidiRecorder {
        let mut recorder = MidiRecorder::new();
        recorder.start();
        recorder
    }

    #[test]
    fn pairs_note_on_and_off() {
        let mut recorder = recorder();
        recorder.note_on(0, 60, 100).unwrap();
        recorder.note_on(48, 64, 90).unwrap();
        recorder.note_off(96, 60).unwrap();
        recorder.note_off(120, 64).unwrap();
        let take = recorder.stop(200).unwrap();
        assert_eq!(take.len(), 2);
        assert_eq!(take[0].key, 60);
        assert_eq!(take[0].start, 0);
        assert_eq!(take[0].length, 96);
        assert_eq!(take[1].length, 72);
        assert_eq!(recorder.takes().len(), 1);
        assert!(!recorder.is_active());
    }

    #[test]
    fn retrigger_closes_the_previous_note() {
        let mut recorder = recorder();
        recorder.note_on(0, 60, 100).unwrap();
        recorder.note_on(24, 60, 90).unwrap();
        recorder.note_off(48, 60).unwrap();
        let take = recorder.stop(96).unwrap();
        assert_eq!(take.len(), 2);
        assert_eq!(take[0].length, 24);
        assert_eq!(take[1].start, 24);
        assert_eq!(take[1].velocity, 90);
    }

    #[test]
    fn unmatched_and_inactive_events_are_errors() {
        let mut recorder = MidiRecorder::new();
        assert_eq!(
            recorder.note_on(0, 60, 100),
            Err(SequencerError::NotRecording)
        );
        recorder.start();
        assert_eq!(
            recorder.note_off(0, 60),
            Err(SequencerError::NoteOffWithoutOn(60))
        );
        assert_eq!(
            recorder.note_on(0, 128, 100),
            Err(SequencerError::InvalidKey(128))
        );
        assert_eq!(
            recorder.note_on(0, 60, 200),
            Err(SequencerError::InvalidVelocity(200))
        );
    }

    #[test]
    fn stop_closes_open_notes_with_one_tick() {
        let mut recorder = recorder();
        recorder.note_on(10, 60, 100).unwrap();
        let take = recorder.stop(10).unwrap();
        assert_eq!(take.len(), 1);
        assert_eq!(take[0].length, 1);
        assert_eq!(recorder.stop(20), Err(SequencerError::NotRecording));
    }

    #[test]
    fn quantize_applies_when_the_take_ends() {
        let mut recorder = MidiRecorder::new();
        recorder
            .set_quantize(Some(QuantizeOptions::new(Grid::Sixteenth)))
            .unwrap();
        recorder.start();
        recorder.note_on(10, 60, 100).unwrap();
        recorder.note_off(34, 60).unwrap();
        let take = recorder.stop(96).unwrap();
        assert_eq!(take[0].start, 0);
        assert_eq!(take[0].length, 24);
        assert!(recorder.quantize().is_some());
        assert_eq!(
            recorder.set_quantize(Some(QuantizeOptions {
                strength: 2.0,
                ..QuantizeOptions::new(Grid::Beat)
            })),
            Err(SequencerError::InvalidStrength(2.0))
        );
    }

    #[test]
    fn commit_replaces_or_blends() {
        let mut recorder = recorder();
        recorder.note_on(0, 60, 100).unwrap();
        recorder.note_off(24, 60).unwrap();
        recorder.stop(96).unwrap();

        let mut pattern = Pattern::new(1, "p", 1).unwrap();
        pattern.notes.add(Note::new(64, 48, 12).unwrap()).unwrap();
        recorder.set_mode(RecordMode::Blend);
        assert_eq!(recorder.commit(&mut pattern).unwrap(), 1);
        assert_eq!(pattern.notes.len(), 2);

        recorder.set_mode(RecordMode::Replace);
        assert_eq!(recorder.commit(&mut pattern).unwrap(), 1);
        assert_eq!(pattern.notes.len(), 1);
        assert_eq!(pattern.notes.notes()[0].key, 60);
    }

    #[test]
    fn loop_wraps_new_notes_and_clamps_the_end() {
        let mut recorder = MidiRecorder::new();
        recorder.set_loop(Some((0, 96))).unwrap();
        assert_eq!(recorder.loop_range(), Some((0, 96)));
        recorder.start();
        recorder.note_on(100, 60, 100).unwrap();
        recorder.note_off(110, 60).unwrap();
        recorder.note_on(90, 64, 90).unwrap();
        recorder.note_off(140, 64).unwrap();
        let take = recorder.stop(196).unwrap();
        assert_eq!(take[0].key, 60);
        assert_eq!(take[0].start, 4);
        assert_eq!(take[0].length, 10);
        assert_eq!(take[1].key, 64);
        assert_eq!(take[1].start, 90);
        assert_eq!(take[1].length, 6);
    }

    #[test]
    fn stopping_before_the_loop_end_keeps_open_notes_short() {
        let mut recorder = MidiRecorder::new();
        recorder.set_loop(Some((0, 96))).unwrap();
        recorder.start();
        recorder.note_on(40, 60, 100).unwrap();
        let take = recorder.stop(48).unwrap();
        assert_eq!(take[0].start, 40);
        assert_eq!(take[0].length, 8);
    }

    #[test]
    fn each_loop_pass_is_a_take() {
        let mut recorder = MidiRecorder::new();
        recorder.set_loop(Some((0, 48))).unwrap();
        recorder.start();
        recorder.note_on(0, 36, 100).unwrap();
        recorder.note_off(48, 36).unwrap();
        recorder.stop(48).unwrap();
        recorder.start();
        recorder.note_on(24, 38, 100).unwrap();
        recorder.note_off(72, 38).unwrap();
        recorder.stop(96).unwrap();
        assert_eq!(recorder.takes().len(), 2);
        assert_eq!(recorder.takes()[0][0].key, 36);
        assert_eq!(recorder.takes()[1][0].key, 38);
        assert_eq!(recorder.takes()[1][0].start, 24);
    }

    #[test]
    fn cancel_drops_the_open_take() {
        let mut recorder = recorder();
        recorder.note_on(0, 60, 100).unwrap();
        recorder.cancel();
        assert!(!recorder.is_active());
        assert!(recorder.notes().is_empty());
        assert!(recorder.takes().is_empty());
        assert_eq!(
            recorder.note_on(0, 60, 100),
            Err(SequencerError::NotRecording)
        );
    }

    #[test]
    fn loop_range_must_be_positive() {
        let mut recorder = MidiRecorder::new();
        assert!(recorder.set_loop(Some((10, 10))).is_err());
        assert!(recorder.set_loop(Some((-1, 10))).is_err());
        recorder.set_loop(None).unwrap();
        assert_eq!(recorder.loop_range(), None);
    }
}
