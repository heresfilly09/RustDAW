//! Interactive automation curve editor.
//!
//! The playlist model puts automation points in clip-local ticks. This module
//! adds the editing behaviour the playlist view needs: grid snapping, add on
//! click, drag to move, right-click to delete, hit testing and the current
//! value under the playhead. The editor never holds the pointing device; the
//! window converts pixels to ticks and calls these methods.

use crate::automation::{
    AutomationClip, AutomationMode, AutomationPoint, AutomationTarget, CurveMode,
};
use crate::{PlaylistError, Tick};
use rustdaw_sequencer::TICKS_PER_STEP;

/// A curve editor over one automation clip.
#[derive(Clone, Debug, PartialEq)]
pub struct AutomationEditor {
    clip: AutomationClip,
    grid: Tick,
    selected: Option<usize>,
}

impl AutomationEditor {
    /// Wrap a clip with a sixteenth-note grid.
    pub fn new(clip: AutomationClip) -> Self {
        Self {
            clip,
            grid: TICKS_PER_STEP,
            selected: None,
        }
    }

    /// Wrap a clip with an explicit grid. Zero and negative grids are refused.
    pub fn with_grid(clip: AutomationClip, grid: Tick) -> Result<Self, PlaylistError> {
        if grid < 1 {
            return Err(PlaylistError::InvalidGrid(grid));
        }
        Ok(Self {
            clip,
            grid,
            selected: None,
        })
    }

    /// The edited clip.
    pub const fn clip(&self) -> &AutomationClip {
        &self.clip
    }

    /// Grid size in ticks.
    pub const fn grid(&self) -> Tick {
        self.grid
    }

    /// Change the snap grid. A non-positive grid is refused.
    pub fn set_grid(&mut self, grid: Tick) -> Result<(), PlaylistError> {
        if grid < 1 {
            return Err(PlaylistError::InvalidGrid(grid));
        }
        self.grid = grid;
        Ok(())
    }

    /// Points in tick order.
    pub fn points(&self) -> &[AutomationPoint] {
        &self.clip.points
    }

    /// Selected point index.
    pub const fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Select one point, or clear the selection with `None`.
    pub fn select(&mut self, index: Option<usize>) {
        self.selected = index.filter(|index| *index < self.clip.points.len());
    }

    /// Snap a tick to the nearest grid line inside the clip. A tick past the
    /// last full grid line lands on that line, not on the clip end.
    pub fn snap_tick(&self, tick: Tick) -> Tick {
        let length = self.clip.length.max(1);
        let tick = tick.clamp(0, length - 1);
        let snapped = ((tick + self.grid / 2) / self.grid) * self.grid;
        if snapped >= length {
            ((length - 1) / self.grid) * self.grid
        } else {
            snapped
        }
    }

    /// Add a point at a snapped tick. The value must be finite. Returns the
    /// point index after the list is sorted.
    pub fn add_point(&mut self, tick: Tick, value: f64) -> Result<usize, PlaylistError> {
        if !value.is_finite() {
            return Err(PlaylistError::InvalidGain(value as f32));
        }
        let point = AutomationPoint::new(self.snap_tick(tick), value)?;
        let index = self.clip.add_point(point)?;
        self.selected = Some(index);
        Ok(index)
    }

    /// Move one point to a snapped tick and a new value. Returns the point
    /// index after the list is sorted.
    pub fn move_point(
        &mut self,
        index: usize,
        tick: Tick,
        value: f64,
    ) -> Result<usize, PlaylistError> {
        if !value.is_finite() {
            return Err(PlaylistError::InvalidGain(value as f32));
        }
        let tick = self.snap_tick(tick);
        self.clip.move_point(index, tick, value)?;
        let new_index = self
            .clip
            .points
            .iter()
            .position(|point| point.tick == tick)
            .unwrap_or(index);
        self.selected = Some(new_index);
        Ok(new_index)
    }

    /// Delete one point, as a right-click does. The mode minimum still holds.
    pub fn delete_point(&mut self, index: usize) -> Result<AutomationPoint, PlaylistError> {
        let point = self.clip.remove_point(index)?;
        self.selected = None;
        Ok(point)
    }

    /// Delete the selected point.
    pub fn delete_selected(&mut self) -> Result<AutomationPoint, PlaylistError> {
        match self.selected {
            Some(index) => self.delete_point(index),
            None => Err(PlaylistError::InvalidPoint(0)),
        }
    }

    /// Find a point near a tick and value. The window passes its pixel
    /// tolerances converted to ticks and value units.
    pub fn hit_test(
        &self,
        tick: Tick,
        value: f64,
        tick_tolerance: Tick,
        value_tolerance: f64,
    ) -> Option<usize> {
        let mut best: Option<(usize, Tick)> = None;
        for (index, point) in self.clip.points.iter().enumerate() {
            let tick_distance = (point.tick - tick).abs();
            let value_distance = (point.value - value).abs();
            if tick_distance <= tick_tolerance
                && value_distance <= value_tolerance
                && best.is_none_or(|(_, known)| tick_distance < known)
            {
                best = Some((index, tick_distance));
            }
        }
        best.map(|(index, _)| index)
    }

    /// Clip-local value at a clip-local tick.
    pub fn value_at_local(&self, tick: Tick) -> f64 {
        self.clip.value_at(self.clip.start.saturating_add(tick))
    }

    /// Song-tick value, using the clip start.
    pub fn value_at(&self, tick: Tick) -> f64 {
        self.clip.value_at(tick)
    }

    /// Set the curve shape that starts at one point.
    pub fn set_curve(&mut self, index: usize, curve: CurveMode) -> Result<(), PlaylistError> {
        self.clip.set_curve(index, curve)
    }

    /// Finish editing and return the clip.
    pub fn finish(self) -> AutomationClip {
        self.clip
    }
}

/// Build a normalized volume envelope for one track over a clip length.
/// This is the shape the playlist "draw volume" tool uses before the user
/// drags its points.
pub fn volume_envelope(
    track: u32,
    start: Tick,
    length: Tick,
    points: &[(Tick, f64)],
) -> Result<AutomationClip, PlaylistError> {
    let target = AutomationTarget::new(0, "Volume")?;
    let mut clip = AutomationClip::new(track, target, start, length, 0, AutomationMode::Envelope)?;
    for (tick, value) in points {
        if !value.is_finite() {
            return Err(PlaylistError::InvalidGain(*value as f32));
        }
        clip.add_point(AutomationPoint::new(*tick, *value)?)?;
    }
    Ok(clip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip() -> AutomationClip {
        AutomationClip::new(
            1,
            AutomationTarget::new(0, "Volume").unwrap(),
            0,
            96,
            0,
            AutomationMode::Envelope,
        )
        .unwrap()
    }

    #[test]
    fn clicks_snap_to_the_grid_and_keep_the_points_sorted() {
        let mut editor = AutomationEditor::new(clip());
        assert_eq!(editor.grid(), TICKS_PER_STEP);
        assert_eq!(editor.add_point(3, 0.2).unwrap(), 0);
        assert_eq!(editor.add_point(20, 0.8).unwrap(), 1);
        assert_eq!(editor.add_point(47, 0.5).unwrap(), 2);
        assert_eq!(editor.points()[0].tick, 0);
        assert_eq!(editor.points()[1].tick, 24);
        assert_eq!(editor.points()[2].tick, 48);
        assert_eq!(editor.selected(), Some(2));
        assert_eq!(editor.snap_tick(95), 72);
        assert_eq!(editor.snap_tick(-4), 0);
    }

    #[test]
    fn a_click_on_an_occupied_tick_is_refused() {
        let mut editor = AutomationEditor::new(clip());
        editor.add_point(24, 0.5).unwrap();
        assert_eq!(
            editor.add_point(24, 0.7),
            Err(PlaylistError::DuplicatePoint(24))
        );
        assert_eq!(editor.points().len(), 1);
    }

    #[test]
    fn a_drag_moves_a_point_and_reorders_it() {
        let mut editor = AutomationEditor::new(clip());
        editor.add_point(0, 0.0).unwrap();
        editor.add_point(40, 0.4).unwrap();
        editor.add_point(72, 1.0).unwrap();
        let moved = editor.move_point(2, 72, 0.75).unwrap();
        assert_eq!(moved, 2);
        assert_eq!(editor.points()[2].tick, 72);
        assert!((editor.points()[2].value - 0.75).abs() < 1e-9);
        let moved = editor.move_point(2, 18, 0.1).unwrap();
        assert_eq!(moved, 1);
        assert_eq!(editor.points()[1].tick, 24);
        assert_eq!(editor.selected(), Some(1));
        assert_eq!(editor.points()[0].tick, 0);
        assert_eq!(editor.points()[2].tick, 48);
    }

    #[test]
    fn a_right_click_deletes_a_point_but_keeps_the_minimum() {
        let mut editor = AutomationEditor::new(clip());
        editor.add_point(0, 0.0).unwrap();
        editor.add_point(48, 1.0).unwrap();
        editor.add_point(80, 0.25).unwrap();
        assert_eq!(editor.delete_point(2).unwrap().tick, 72);
        assert_eq!(editor.points().len(), 2);
        assert!(editor.delete_point(0).is_err(), "envelope minimum is two");
        assert_eq!(editor.points().len(), 2);
        assert_eq!(editor.points()[0].tick, 0);
    }

    #[test]
    fn hit_test_finds_the_nearest_point() {
        let mut editor = AutomationEditor::new(clip());
        editor.add_point(0, 0.0).unwrap();
        editor.add_point(48, 1.0).unwrap();
        assert_eq!(editor.hit_test(50, 0.98, 4, 0.05), Some(1));
        assert_eq!(editor.hit_test(60, 0.98, 4, 0.05), None);
        assert_eq!(editor.hit_test(0, 0.5, 16, 0.6), Some(0));
    }

    #[test]
    fn the_curve_value_follows_the_points() {
        let mut editor = AutomationEditor::new(clip());
        editor.add_point(0, 0.0).unwrap();
        editor.add_point(48, 1.0).unwrap();
        editor.add_point(80, 0.2).unwrap();
        editor.set_curve(0, CurveMode::Linear).unwrap();
        assert!((editor.value_at_local(24) - 0.5).abs() < 1e-9);
        assert!((editor.value_at(72) - 0.2).abs() < 1e-9);
        assert_eq!(editor.value_at_local(200), 0.0);
        let finished = editor.finish();
        assert_eq!(finished.points.len(), 3);
        assert_eq!(finished.target.parameter, 0);
    }

    #[test]
    fn a_volume_envelope_builder_creates_a_gain_clip() {
        let clip = volume_envelope(2, 96, 192, &[(0, 1.0), (96, 0.0)]).unwrap();
        assert_eq!(clip.track, 2);
        assert_eq!(clip.target.parameter, 0);
        assert_eq!(clip.length, 192);
        assert!((clip.value_at(96) - 1.0).abs() < 1e-9);
        assert!((clip.value_at(144) - 0.5).abs() < 1e-9);
    }
}
