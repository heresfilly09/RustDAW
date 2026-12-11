//! Quantization: grid, strength, start/end/duration scopes and groove.
//!
//! `TPRQuantizeForm` is 2224 B with 115 slots in unit `PRQuantize`. Its
//! published controls are `LevelsLabel`, `QuickLabel9..14`, `PitchWheel`,
//! `FResWheel`, `FCutWheel`, `RelWheel`, `VolWheel`, `PanWheel`, `ModeSelect`,
//! `SensitivityWheel`, `TimeWheel`, `DurationWheel`, `GrooveBox`, `PresetBtn`
//! and `ResetBtn`. The help string is "Quick quantization using the current
//! resolution". The recording menus quantize note start, note end, note
//! duration and automation separately.
//!
//! See `08-sequencer.md` section 7.

use crate::{note::Note, SequencerError, Tick, BAR_TICKS, PPQ};

/// One snap resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grid {
    /// One bar of four beats.
    Bar,
    /// Two beats.
    Half,
    /// One beat.
    Beat,
    /// Half a beat.
    Eighth,
    /// One sixteenth.
    Sixteenth,
    /// One thirty-second.
    ThirtySecond,
    /// One third of a beat.
    TripletEighth,
    /// One third of an eighth, a sixteenth-note triplet.
    TripletSixteenth,
    /// Any positive tick count.
    Custom(Tick),
}

impl Grid {
    /// Resolution in ticks at 96 PPQ.
    pub const fn ticks(self) -> Tick {
        match self {
            Self::Bar => BAR_TICKS,
            Self::Half => PPQ * 2,
            Self::Beat => PPQ,
            Self::Eighth => PPQ / 2,
            Self::Sixteenth => PPQ / 4,
            Self::ThirtySecond => PPQ / 8,
            Self::TripletEighth => PPQ / 3,
            Self::TripletSixteenth => PPQ / 6,
            Self::Custom(ticks) => ticks,
        }
    }
}

/// A per-cell groove. The offsets cycle over the grid cells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrooveTemplate {
    /// Display name.
    pub name: String,
    /// Tick offsets, applied in order.
    pub offsets: Vec<Tick>,
}

impl GrooveTemplate {
    /// Build a groove. It must have at least one cell.
    pub fn new(name: impl Into<String>, offsets: Vec<Tick>) -> Result<Self, SequencerError> {
        if offsets.is_empty() {
            return Err(SequencerError::Midi("groove has no cells".into()));
        }
        Ok(Self {
            name: name.into(),
            offsets,
        })
    }

    /// Offset for one grid cell. Negative cells wrap.
    pub fn offset_for(&self, cell: Tick) -> Tick {
        if self.offsets.is_empty() {
            return 0;
        }
        let index = cell.rem_euclid(self.offsets.len() as Tick) as usize;
        self.offsets[index]
    }
}

/// How to quantize a group of notes.
#[derive(Clone, Debug, PartialEq)]
pub struct QuantizeOptions {
    /// Snap resolution.
    pub grid: Grid,
    /// 0 leaves the note alone, 1 puts it on the grid.
    pub strength: f32,
    /// Move the note start.
    pub start: bool,
    /// Move the note end.
    pub end: bool,
    /// Snap the note length.
    pub duration: bool,
    /// Optional per-cell offsets.
    pub groove: Option<GrooveTemplate>,
}

impl Default for QuantizeOptions {
    fn default() -> Self {
        Self {
            grid: Grid::Sixteenth,
            strength: 1.0,
            start: true,
            end: false,
            duration: false,
            groove: None,
        }
    }
}

impl QuantizeOptions {
    /// Options for one grid at full strength, start only.
    pub fn new(grid: Grid) -> Self {
        Self {
            grid,
            ..Self::default()
        }
    }

    /// Check the grid and the strength.
    pub fn validate(&self) -> Result<(), SequencerError> {
        if self.grid.ticks() < 1 {
            return Err(SequencerError::InvalidGrid(self.grid.ticks()));
        }
        if !self.strength.is_finite() || !(0.0..=1.0).contains(&self.strength) {
            return Err(SequencerError::InvalidStrength(self.strength));
        }
        Ok(())
    }
}

/// Round a tick to the nearest grid line.
pub fn snap_tick(tick: Tick, grid: Grid) -> Tick {
    let step = grid.ticks();
    if step < 1 {
        return tick;
    }
    let cells = (tick as f64 / step as f64).round();
    (cells * step as f64) as Tick
}

/// Round a tick down to the grid line at or before it.
pub fn snap_floor(tick: Tick, grid: Grid) -> Tick {
    let step = grid.ticks();
    if step < 1 {
        return tick;
    }
    tick.div_euclid(step) * step
}

/// Quantize notes in place and return how many changed.
///
/// The start is snapped first. Then the end or the duration is snapped, but
/// never both: end wins when both switches are set. Every note stays at least
/// one tick long.
pub fn quantize_notes(
    notes: &mut [Note],
    options: &QuantizeOptions,
) -> Result<usize, SequencerError> {
    options.validate()?;
    let grid = options.grid;
    let step = grid.ticks();
    let strength = options.strength;
    let mut changed = 0;

    for note in notes.iter_mut() {
        let old_start = note.start;
        let old_length = note.length;

        if options.start {
            let mut target = snap_tick(note.start, grid);
            if let Some(groove) = &options.groove {
                target += groove.offset_for(note.start.div_euclid(step));
            }
            note.start = blend(note.start, target, strength).max(0);
        }

        if options.end {
            let end = note.start.saturating_add(note.length);
            let mut target = snap_tick(end, grid);
            if let Some(groove) = &options.groove {
                target += groove.offset_for(end.div_euclid(step));
            }
            let new_end = blend(end, target, strength).max(note.start + 1);
            note.length = new_end - note.start;
        } else if options.duration {
            let target = snap_tick(note.length, grid).max(1);
            note.length = blend(note.length, target, strength).max(1);
        }

        if note.start != old_start || note.length != old_length {
            changed += 1;
        }
    }
    Ok(changed)
}

fn blend(from: Tick, to: Tick, strength: f32) -> Tick {
    if strength <= 0.0 {
        return from;
    }
    if strength >= 1.0 {
        return to;
    }
    (from as f64 + (to - from) as f64 * f64::from(strength)).round() as Tick
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_notes() -> Vec<Note> {
        vec![
            Note::new(60, 10, 22).unwrap(),
            Note::new(64, 100, 50).unwrap(),
        ]
    }

    #[test]
    fn grid_sizes_follow_96_ppq() {
        assert_eq!(Grid::Bar.ticks(), 384);
        assert_eq!(Grid::Half.ticks(), 192);
        assert_eq!(Grid::Beat.ticks(), 96);
        assert_eq!(Grid::Eighth.ticks(), 48);
        assert_eq!(Grid::Sixteenth.ticks(), 24);
        assert_eq!(Grid::ThirtySecond.ticks(), 12);
        assert_eq!(Grid::TripletEighth.ticks(), 32);
        assert_eq!(Grid::TripletSixteenth.ticks(), 16);
        assert_eq!(Grid::Custom(7).ticks(), 7);
    }

    #[test]
    fn snap_helpers_round_and_floor() {
        assert_eq!(snap_tick(10, Grid::Sixteenth), 0);
        assert_eq!(snap_tick(13, Grid::Sixteenth), 24);
        assert_eq!(snap_tick(-13, Grid::Sixteenth), -24);
        assert_eq!(snap_floor(47, Grid::Sixteenth), 24);
        assert_eq!(snap_floor(-1, Grid::Sixteenth), -24);
        assert_eq!(snap_tick(5, Grid::Custom(0)), 5);
    }

    #[test]
    fn full_strength_moves_start_to_the_grid() {
        let mut notes = sample_notes();
        let changed = quantize_notes(&mut notes, &QuantizeOptions::new(Grid::Sixteenth)).unwrap();
        assert_eq!(changed, 2);
        assert_eq!(notes[0].start, 0);
        assert_eq!(notes[0].length, 22);
        assert_eq!(notes[1].start, 96);
    }

    #[test]
    fn half_strength_moves_part_of_the_way() {
        let mut notes = sample_notes();
        let options = QuantizeOptions {
            strength: 0.5,
            ..QuantizeOptions::new(Grid::Sixteenth)
        };
        quantize_notes(&mut notes, &options).unwrap();
        assert_eq!(notes[0].start, 5);
        assert_eq!(notes[1].start, 98);
    }

    #[test]
    fn zero_strength_keeps_every_note() {
        let mut notes = sample_notes();
        let options = QuantizeOptions {
            strength: 0.0,
            ..QuantizeOptions::new(Grid::Sixteenth)
        };
        assert_eq!(quantize_notes(&mut notes, &options).unwrap(), 0);
        assert_eq!(notes, sample_notes());
    }

    #[test]
    fn end_and_duration_scopes_keep_a_tick() {
        let mut notes = sample_notes();
        let options = QuantizeOptions {
            start: false,
            end: true,
            ..QuantizeOptions::new(Grid::Sixteenth)
        };
        quantize_notes(&mut notes, &options).unwrap();
        assert_eq!(notes[0].start, 10);
        assert_eq!(notes[0].length, 14);

        let mut notes = sample_notes();
        let options = QuantizeOptions {
            start: false,
            duration: true,
            ..QuantizeOptions::new(Grid::Sixteenth)
        };
        quantize_notes(&mut notes, &options).unwrap();
        assert_eq!(notes[0].length, 24);

        let mut tiny = vec![Note::new(60, 0, 3).unwrap()];
        let options = QuantizeOptions {
            start: false,
            duration: true,
            strength: 1.0,
            ..QuantizeOptions::new(Grid::ThirtySecond)
        };
        quantize_notes(&mut tiny, &options).unwrap();
        assert_eq!(tiny[0].length, 1);
    }

    #[test]
    fn end_wins_when_both_end_and_duration_are_set() {
        let mut notes = vec![Note::new(60, 10, 22).unwrap()];
        let options = QuantizeOptions {
            start: false,
            end: true,
            duration: true,
            ..QuantizeOptions::new(Grid::Sixteenth)
        };
        quantize_notes(&mut notes, &options).unwrap();
        assert_eq!(notes[0].length, 14);
    }

    #[test]
    fn groove_offsets_cycle_over_cells() {
        let mut notes = vec![
            Note::new(60, 0, 12).unwrap(),
            Note::new(62, 24, 12).unwrap(),
            Note::new(64, 48, 12).unwrap(),
        ];
        let groove = GrooveTemplate::new("test", vec![0, 4, -2]).unwrap();
        let options = QuantizeOptions {
            groove: Some(groove),
            ..QuantizeOptions::new(Grid::Sixteenth)
        };
        quantize_notes(&mut notes, &options).unwrap();
        assert_eq!(notes[0].start, 0);
        assert_eq!(notes[1].start, 28);
        assert_eq!(notes[2].start, 46);
        assert_eq!(
            GrooveTemplate::new("bad", vec![]).unwrap_err(),
            SequencerError::Midi("groove has no cells".into())
        );
    }

    #[test]
    fn options_reject_a_bad_grid_and_strength() {
        let bad_grid = QuantizeOptions::new(Grid::Custom(0));
        assert_eq!(bad_grid.validate(), Err(SequencerError::InvalidGrid(0)));
        let bad_strength = QuantizeOptions {
            strength: 1.5,
            ..QuantizeOptions::new(Grid::Beat)
        };
        assert_eq!(
            bad_strength.validate(),
            Err(SequencerError::InvalidStrength(1.5))
        );
        let nan = QuantizeOptions {
            strength: f32::NAN,
            ..QuantizeOptions::new(Grid::Beat)
        };
        assert!(nan.validate().is_err());
    }
}
