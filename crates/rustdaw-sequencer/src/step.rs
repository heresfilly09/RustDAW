//! The step sequencer grid and burn-to-pattern.
//!
//! `TSSGrid` is 8992 B with 59 slots in unit `Patterns`. `TStepSeqForm` is
//! 2704 B with 110 slots. Its controls include `ShuffleSlider`, the loop step
//! and channel menus, the burn-to-pattern menus, `PatternLengthSelect` with
//! 1/2/4/8/16 bar entries, `SongModePanel` and `DropPosIndicator`. The help
//! string is "HOW TO USE STEP SEQUENCER".
//!
//! See `08-sequencer.md` section 8.

use crate::{
    note::Note,
    pattern::{PatternBank, MAX_PATTERN_BARS},
    SequencerError, Tick, BAR_TICKS, TICKS_PER_STEP,
};

/// Most steps the grid can hold: 16 bars of sixteenth notes.
pub const MAX_STEPS: usize = 256;

/// One step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// True when the step fires.
    pub on: bool,
    /// Step velocity 0..=127.
    pub velocity: u8,
}

impl Default for Step {
    fn default() -> Self {
        Self {
            on: false,
            velocity: 100,
        }
    }
}

/// One channel row of the grid.
#[derive(Clone, Debug, PartialEq)]
pub struct StepRow {
    /// MIDI key that the row plays.
    pub key: u8,
    /// One step per grid column.
    pub steps: Vec<Step>,
    /// Note length as a percentage of one step, 1..=100.
    pub gate: u8,
    /// Pan -64..=64.
    pub pan: i8,
}

impl StepRow {
    fn new(key: u8, steps: usize) -> Self {
        Self {
            key,
            steps: vec![Step::default(); steps],
            gate: 50,
            pan: 0,
        }
    }
}

/// A step grid with a loop range and shuffle.
#[derive(Clone, Debug, PartialEq)]
pub struct StepSequencer {
    /// Channel rows.
    pub rows: Vec<StepRow>,
    /// Number of steps per row.
    pub steps: usize,
    /// Shuffle 0..=1. It delays every second step.
    pub shuffle: f32,
    /// Current step.
    pub current: usize,
    loop_start: usize,
    loop_end: usize,
}

impl Default for StepSequencer {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            steps: 16,
            shuffle: 0.0,
            current: 0,
            loop_start: 0,
            loop_end: 16,
        }
    }
}

impl StepSequencer {
    /// A 16-step grid with no rows.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add one channel row for a key.
    pub fn add_row(&mut self, key: u8) -> Result<usize, SequencerError> {
        if key >= 128 {
            return Err(SequencerError::InvalidKey(key));
        }
        self.rows.push(StepRow::new(key, self.steps));
        Ok(self.rows.len() - 1)
    }

    /// One row.
    pub fn row(&self, index: usize) -> Option<&StepRow> {
        self.rows.get(index)
    }

    /// One row, for a direct field edit.
    pub fn row_mut(&mut self, index: usize) -> Option<&mut StepRow> {
        self.rows.get_mut(index)
    }

    /// Set the number of steps. New steps are off. The loop resets to the
    /// full grid.
    pub fn set_steps(&mut self, steps: usize) -> Result<(), SequencerError> {
        if steps == 0 || steps > MAX_STEPS {
            return Err(SequencerError::InvalidStep(steps));
        }
        for row in &mut self.rows {
            row.steps.resize(steps, Step::default());
        }
        self.steps = steps;
        self.loop_start = 0;
        self.loop_end = steps;
        self.current = self.current.min(steps - 1);
        Ok(())
    }

    /// Flip one step and return the new state.
    pub fn toggle(&mut self, row: usize, step: usize) -> Result<bool, SequencerError> {
        let row = self
            .rows
            .get_mut(row)
            .ok_or(SequencerError::InvalidStep(row))?;
        let cell = row
            .steps
            .get_mut(step)
            .ok_or(SequencerError::InvalidStep(step))?;
        cell.on = !cell.on;
        Ok(cell.on)
    }

    /// Set one step state.
    pub fn set_step(&mut self, row: usize, step: usize, on: bool) -> Result<(), SequencerError> {
        let row = self
            .rows
            .get_mut(row)
            .ok_or(SequencerError::InvalidStep(row))?;
        let cell = row
            .steps
            .get_mut(step)
            .ok_or(SequencerError::InvalidStep(step))?;
        cell.on = on;
        Ok(())
    }

    /// Clear one row.
    pub fn clear_row(&mut self, row: usize) -> Result<(), SequencerError> {
        let row = self
            .rows
            .get_mut(row)
            .ok_or(SequencerError::InvalidStep(row))?;
        for step in &mut row.steps {
            step.on = false;
        }
        Ok(())
    }

    /// Change one row gate in percent.
    pub fn set_gate(&mut self, row: usize, gate: u8) -> Result<(), SequencerError> {
        if gate == 0 || gate > 100 {
            return Err(SequencerError::InvalidGate(gate));
        }
        let row = self
            .rows
            .get_mut(row)
            .ok_or(SequencerError::InvalidStep(row))?;
        row.gate = gate;
        Ok(())
    }

    /// Rotate every row left by `steps` columns.
    pub fn rotate(&mut self, steps: i64) -> Result<(), SequencerError> {
        if self.steps == 0 {
            return Err(SequencerError::InvalidStep(0));
        }
        let shift = steps.rem_euclid(self.steps as i64) as usize;
        for row in &mut self.rows {
            row.steps.rotate_left(shift);
        }
        Ok(())
    }

    /// Set the shuffle amount.
    pub fn set_shuffle(&mut self, shuffle: f32) -> Result<(), SequencerError> {
        if !shuffle.is_finite() || !(0.0..=1.0).contains(&shuffle) {
            return Err(SequencerError::InvalidStrength(shuffle));
        }
        self.shuffle = shuffle;
        Ok(())
    }

    /// Set the loop range. The end is exclusive.
    pub fn set_loop(&mut self, start: usize, end: usize) -> Result<(), SequencerError> {
        if start >= end || end > self.steps {
            return Err(SequencerError::InvalidLoop { start, end });
        }
        self.loop_start = start;
        self.loop_end = end;
        if self.current < start || self.current >= end {
            self.current = start;
        }
        Ok(())
    }

    /// The loop range.
    pub fn loop_range(&self) -> (usize, usize) {
        (self.loop_start, self.loop_end)
    }

    /// Shuffle delay for one step. Every second step moves later by
    /// `shuffle * step / 3`; full shuffle gives a 2:1 pair.
    pub fn swing_offset(&self, step: usize) -> Tick {
        if step.is_multiple_of(2) {
            return 0;
        }
        (self.shuffle * TICKS_PER_STEP as f32 / 3.0).round() as Tick
    }

    /// Start tick of one step.
    pub fn step_tick(&self, step: usize) -> Tick {
        step as Tick * TICKS_PER_STEP + self.swing_offset(step)
    }

    /// Move the playhead inside the loop.
    pub fn advance(&mut self) {
        if self.current + 1 >= self.loop_end {
            self.current = self.loop_start;
        } else {
            self.current += 1;
        }
    }

    /// Write every active step into a new pattern. Returns the pattern id.
    pub fn burn_to_pattern(
        &self,
        bank: &mut PatternBank,
        name: impl Into<String>,
    ) -> Result<u32, SequencerError> {
        let mut last_end: Tick = 0;
        for row in &self.rows {
            for (index, step) in row.steps.iter().enumerate() {
                if step.on {
                    last_end = last_end.max(self.step_tick(index) + TICKS_PER_STEP);
                }
            }
        }
        let bars =
            ((last_end + BAR_TICKS - 1) / BAR_TICKS).clamp(1, Tick::from(MAX_PATTERN_BARS)) as u32;
        let id = bank.create(name, bars)?;
        let pattern = bank.get_mut(id).ok_or(SequencerError::UnknownPattern(id))?;
        for row in &self.rows {
            for (index, step) in row.steps.iter().enumerate() {
                if !step.on {
                    continue;
                }
                let length = (TICKS_PER_STEP * Tick::from(row.gate) / 100).max(1);
                let mut note = Note::new(row.key, self.step_tick(index), length)?
                    .with_velocity(step.velocity)?;
                note.pan = row.pan;
                pattern.notes.add(note)?;
            }
        }
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> StepSequencer {
        let mut grid = StepSequencer::new();
        grid.add_row(36).unwrap();
        grid.add_row(38).unwrap();
        grid
    }

    #[test]
    fn defaults_are_a_sixteen_step_bar() {
        let grid = StepSequencer::new();
        assert_eq!(grid.steps, 16);
        assert_eq!(grid.loop_range(), (0, 16));
        assert_eq!(grid.rows.len(), 0);
        assert_eq!(grid.step_tick(4), 96);
        assert_eq!(TICKS_PER_STEP, 24);
    }

    #[test]
    fn rows_toggle_and_clear() {
        let mut grid = grid();
        assert_eq!(grid.row(0).unwrap().key, 36);
        assert_eq!(grid.row(0).unwrap().gate, 50);
        assert!(grid.toggle(0, 0).unwrap());
        assert!(grid.toggle(1, 15).unwrap());
        assert!(grid.row(0).unwrap().steps[0].on);
        grid.clear_row(0).unwrap();
        assert!(!grid.row(0).unwrap().steps[0].on);
        assert_eq!(grid.toggle(9, 0), Err(SequencerError::InvalidStep(9)));
        assert_eq!(grid.toggle(0, 16), Err(SequencerError::InvalidStep(16)));
        assert_eq!(grid.add_row(128), Err(SequencerError::InvalidKey(128)));
    }

    #[test]
    fn resize_keeps_steps_and_resets_the_loop() {
        let mut grid = grid();
        grid.toggle(0, 15).unwrap();
        grid.set_steps(32).unwrap();
        assert_eq!(grid.steps, 32);
        assert_eq!(grid.row(0).unwrap().steps.len(), 32);
        assert!(grid.row(0).unwrap().steps[15].on);
        assert_eq!(grid.loop_range(), (0, 32));
        assert_eq!(grid.set_steps(0), Err(SequencerError::InvalidStep(0)));
        assert_eq!(grid.set_steps(257), Err(SequencerError::InvalidStep(257)));
    }

    #[test]
    fn rotate_wraps_every_row() {
        let mut grid = grid();
        grid.toggle(0, 0).unwrap();
        grid.rotate(1).unwrap();
        assert!(!grid.row(0).unwrap().steps[0].on);
        assert!(grid.row(0).unwrap().steps[15].on);
        grid.rotate(-1).unwrap();
        assert!(grid.row(0).unwrap().steps[0].on);
    }

    #[test]
    fn loop_and_shuffle_are_checked() {
        let mut grid = grid();
        grid.set_loop(4, 12).unwrap();
        assert_eq!(grid.loop_range(), (4, 12));
        assert_eq!(
            grid.set_loop(12, 12),
            Err(SequencerError::InvalidLoop { start: 12, end: 12 })
        );
        assert_eq!(
            grid.set_loop(0, 17),
            Err(SequencerError::InvalidLoop { start: 0, end: 17 })
        );
        grid.current = 11;
        grid.advance();
        assert_eq!(grid.current, 4);
        grid.current = 4;
        grid.advance();
        assert_eq!(grid.current, 5);

        assert_eq!(
            grid.set_shuffle(2.0),
            Err(SequencerError::InvalidStrength(2.0))
        );
        assert_eq!(grid.set_gate(0, 0), Err(SequencerError::InvalidGate(0)));
        grid.set_shuffle(1.0).unwrap();
        assert_eq!(grid.swing_offset(0), 0);
        assert_eq!(grid.swing_offset(1), 8);
        assert_eq!(grid.step_tick(1), 32);
        assert_eq!(grid.step_tick(2), 48);
    }

    #[test]
    fn burn_writes_notes_with_gate_and_velocity() {
        let mut grid = grid();
        grid.toggle(0, 0).unwrap();
        grid.toggle(0, 4).unwrap();
        grid.row_mut(0).unwrap().steps[4].velocity = 80;
        grid.set_gate(0, 50).unwrap();
        grid.set_shuffle(1.0).unwrap();
        grid.toggle(0, 5).unwrap();

        let mut bank = PatternBank::new();
        let id = grid.burn_to_pattern(&mut bank, "drums").unwrap();
        let pattern = bank.get(id).unwrap();
        assert_eq!(pattern.notes.len(), 3);
        let notes = pattern.notes.notes();
        assert_eq!(notes[0].start, 0);
        assert_eq!(notes[0].length, 12);
        assert_eq!(notes[0].key, 36);
        assert_eq!(notes[1].start, 96);
        assert_eq!(notes[1].velocity, 80);
        assert_eq!(notes[2].start, 128);
        assert_eq!(pattern.bars(), 1);
    }

    #[test]
    fn burn_extends_the_pattern_to_the_last_step() {
        let mut grid = grid();
        grid.set_steps(64).unwrap();
        grid.toggle(0, 63).unwrap();
        let mut bank = PatternBank::new();
        let id = grid.burn_to_pattern(&mut bank, "long").unwrap();
        assert_eq!(bank.get(id).unwrap().bars(), 4);
    }
}
