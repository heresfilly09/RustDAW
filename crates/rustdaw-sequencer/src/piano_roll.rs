//! Piano roll geometry and index-based note editing.
//!
//! The reference editor is `TEventEditForm` (3680 B, 111 slots) with
//! `TEventPanel_PR` (1672 B, 74 slots). The piano-roll tools are subclasses of
//! `TPRBaseToolForm` (1992 B, 115 slots): quantize, note properties, legato,
//! strum, flam, arp, flip, random, key limit, level scale, slicing and time
//! signature. The scripting API names add, delete, clear and count.
//!
//! See `08-sequencer.md` sections 4 and 5.

use std::collections::BTreeSet;

use crate::{
    note::{Note, NoteSet},
    quantize::{quantize_notes, snap_tick, Grid, QuantizeOptions},
    SequencerError, Tick,
};

/// An axis-aligned rectangle in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width in pixels.
    pub width: f32,
    /// Height in pixels.
    pub height: f32,
}

impl Rect {
    /// Build a rectangle.
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// True when a point is inside the rectangle, edges included.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.width && y >= self.y && y <= self.y + self.height
    }

    /// True when two rectangles overlap, edges included.
    pub fn intersects(&self, other: &Self) -> bool {
        self.x <= other.x + other.width
            && other.x <= self.x + self.width
            && self.y <= other.y + other.height
            && other.y <= self.y + self.height
    }
}

/// The visible part of a 128-key piano roll.
#[derive(Clone, Debug, PartialEq)]
pub struct PianoRollView {
    /// Height of one key row in pixels.
    pub row_height: f32,
    /// Width of one tick in pixels.
    pub tick_width: f32,
    /// Leftmost visible tick.
    pub scroll_tick: Tick,
    /// Vertical scroll in pixels.
    pub scroll_y: f32,
    /// View width in pixels.
    pub width: f32,
    /// View height in pixels.
    pub height: f32,
}

impl Default for PianoRollView {
    fn default() -> Self {
        Self {
            row_height: 12.0,
            tick_width: 0.5,
            scroll_tick: 0,
            scroll_y: 0.0,
            width: 800.0,
            height: 600.0,
        }
    }
}

impl PianoRollView {
    /// Build a view of one size with the default zoom.
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            width: width.max(1.0),
            height: height.max(1.0),
            ..Self::default()
        }
    }

    /// Top edge of one key row. Key 127 is at the top.
    pub fn key_y(&self, key: u8) -> f32 {
        f32::from(127 - key.min(127)) * self.row_height - self.scroll_y
    }

    /// Key under a y coordinate, or `None` outside the 128 rows.
    pub fn key_at(&self, y: f32) -> Option<u8> {
        if self.row_height <= 0.0 {
            return None;
        }
        let row = ((y + self.scroll_y) / self.row_height).floor();
        if !row.is_finite() || row < 0.0 || row > 127.0 {
            return None;
        }
        Some(127 - row as u8)
    }

    /// Left edge of a tick.
    pub fn tick_x(&self, tick: Tick) -> f32 {
        (tick - self.scroll_tick) as f32 * self.tick_width
    }

    /// Tick under an x coordinate.
    pub fn tick_at(&self, x: f32) -> Tick {
        if self.tick_width <= 0.0 {
            return self.scroll_tick;
        }
        self.scroll_tick + (x / self.tick_width).floor() as Tick
    }

    /// Rectangle of one note.
    pub fn note_rect(&self, note: &Note) -> Rect {
        Rect::new(
            self.tick_x(note.start),
            self.key_y(note.key),
            (note.length as f32 * self.tick_width).max(1.0),
            self.row_height.max(1.0),
        )
    }

    /// The 128-row content height.
    pub fn content_height(&self) -> f32 {
        128.0 * self.row_height
    }

    /// Highest vertical scroll that still shows the lowest key.
    pub fn max_scroll_y(&self) -> f32 {
        (self.content_height() - self.height).max(0.0)
    }

    /// Indexes of notes that touch the viewport.
    pub fn visible(&self, notes: &NoteSet) -> Vec<usize> {
        let view = Rect::new(0.0, 0.0, self.width, self.height);
        notes
            .iter()
            .enumerate()
            .filter(|(_, note)| view.intersects(&self.note_rect(note)))
            .map(|(index, _)| index)
            .collect()
    }

    /// Scroll by ticks and pixels. Both stops are clamped.
    pub fn scroll_by(&mut self, dtick: Tick, dy: f32) {
        self.scroll_tick = self.scroll_tick.saturating_add(dtick).max(0);
        self.scroll_y = (self.scroll_y + dy).clamp(0.0, self.max_scroll_y());
    }

    /// Set the zoom. A non-finite or non-positive value is ignored.
    pub fn zoom(&mut self, row_height: f32, tick_width: f32) {
        if row_height.is_finite() && row_height > 0.0 {
            self.row_height = row_height;
            self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y());
        }
        if tick_width.is_finite() && tick_width > 0.0 {
            self.tick_width = tick_width;
        }
    }
}

/// A note editor with a grid, a snap switch and an index selection.
#[derive(Clone, Debug)]
pub struct NoteEditor {
    notes: NoteSet,
    grid: Grid,
    snap: bool,
    selection: BTreeSet<usize>,
}

impl Default for NoteEditor {
    fn default() -> Self {
        Self {
            notes: NoteSet::new(),
            grid: Grid::Sixteenth,
            snap: true,
            selection: BTreeSet::new(),
        }
    }
}

impl NoteEditor {
    /// Start an empty editor on a sixteenth grid with snap on.
    pub fn new() -> Self {
        Self::default()
    }

    /// The note set.
    pub fn notes(&self) -> &NoteSet {
        &self.notes
    }

    /// Mutable access for flag edits that keep note order (mute, slide, porta).
    pub fn notes_mut(&mut self) -> &mut NoteSet {
        &mut self.notes
    }

    /// The current snap grid.
    pub const fn grid(&self) -> Grid {
        self.grid
    }

    /// Change the snap grid.
    pub fn set_grid(&mut self, grid: Grid) -> Result<(), SequencerError> {
        if grid.ticks() < 1 {
            return Err(SequencerError::InvalidGrid(grid.ticks()));
        }
        self.grid = grid;
        Ok(())
    }

    /// True when a drag snaps to the grid.
    pub const fn snap(&self) -> bool {
        self.snap
    }

    /// Turn snapping on or off.
    pub fn set_snap(&mut self, snap: bool) {
        self.snap = snap;
    }

    /// Selected note indexes in order.
    pub fn selection(&self) -> &BTreeSet<usize> {
        &self.selection
    }

    /// Add one note. The selection is cleared because the insert can shift
    /// every index after it.
    pub fn add_note(&mut self, note: Note) -> Result<usize, SequencerError> {
        let index = self.notes.add(note)?;
        self.selection.clear();
        Ok(index)
    }

    /// Delete every selected note. Returns how many were removed.
    pub fn delete_selected(&mut self) -> usize {
        let indexes: Vec<usize> = self.selection.iter().rev().copied().collect();
        let mut removed = 0;
        for index in indexes {
            if self.notes.remove(index).is_ok() {
                removed += 1;
            }
        }
        self.selection.clear();
        removed
    }

    /// Move every selected note by ticks and keys. The start cannot go below
    /// zero and the key is clamped to 0..=127. A snapped move uses the first
    /// selected note as its anchor, so the selection keeps its internal
    /// timing. The set is sorted again and the selection is cleared.
    pub fn move_selected(&mut self, dtick: Tick, dkey: i32) -> usize {
        let indexes: Vec<usize> = self.selection.iter().copied().collect();
        let anchor = indexes
            .first()
            .and_then(|index| self.notes.get(*index))
            .map(|note| note.start);
        let delta = match anchor {
            Some(anchor) if self.snap => {
                snap_tick((anchor + dtick).max(0), self.grid).max(0) - anchor
            }
            _ => dtick,
        };
        let mut moved = 0;
        for index in indexes {
            let Some(note) = self.notes.get(index) else {
                continue;
            };
            let start = (note.start + delta).max(0);
            let key = clamp_key(i32::from(note.key) + dkey);
            if (note.start, note.key) == (start, key) {
                continue;
            }
            if let Some(note) = self.notes.get_mut(index) {
                note.start = start;
                note.key = key;
                moved += 1;
            }
        }
        if moved > 0 {
            self.notes.sort();
            self.selection.clear();
        }
        moved
    }

    /// Change every selected note length. The length stays at least one tick.
    pub fn resize_selected(&mut self, dtick: Tick) -> usize {
        let indexes: Vec<usize> = self.selection.iter().copied().collect();
        let mut resized = 0;
        for index in indexes {
            if let Some(note) = self.notes.get_mut(index) {
                let length = (note.length + dtick).max(1);
                if length != note.length {
                    resized += 1;
                }
                note.length = length;
            }
        }
        resized
    }

    /// Copy every selected note by ticks and keys. New copies are not
    /// selected. Returns how many copies were added.
    pub fn duplicate_selected(&mut self, dtick: Tick, dkey: i32) -> usize {
        let copies: Vec<Note> = self
            .selection
            .iter()
            .filter_map(|index| self.notes.get(*index).cloned())
            .collect();
        let mut added = 0;
        for mut note in copies {
            note.start = (note.start + dtick).max(0);
            note.key = clamp_key(i32::from(note.key) + dkey);
            if self.notes.add(note).is_ok() {
                added += 1;
            }
        }
        self.selection.clear();
        added
    }

    /// Select every note.
    pub fn select_all(&mut self) {
        self.selection = (0..self.notes.len()).collect();
    }

    /// Drop the selection.
    pub fn clear_selection(&mut self) {
        self.selection.clear();
    }

    /// Select the notes whose rectangle touches a view rectangle.
    pub fn select_in_rect(&mut self, view: &PianoRollView, rect: Rect) -> usize {
        self.selection.clear();
        for (index, note) in self.notes.iter().enumerate() {
            if rect.intersects(&view.note_rect(note)) {
                self.selection.insert(index);
            }
        }
        self.selection.len()
    }

    /// Topmost note under a point in the view.
    pub fn hit_test(&self, view: &PianoRollView, x: f32, y: f32) -> Option<usize> {
        self.notes
            .iter()
            .enumerate()
            .rev()
            .find(|(_, note)| view.note_rect(note).contains(x, y))
            .map(|(index, _)| index)
    }

    /// Set the velocity of every selected note.
    pub fn set_selected_velocity(&mut self, velocity: u8) -> Result<usize, SequencerError> {
        if velocity > 127 {
            return Err(SequencerError::InvalidVelocity(velocity));
        }
        let indexes: Vec<usize> = self.selection.iter().copied().collect();
        let mut changed = 0;
        for index in indexes {
            if let Some(note) = self.notes.get_mut(index) {
                if note.velocity != velocity {
                    note.velocity = velocity;
                    changed += 1;
                }
            }
        }
        Ok(changed)
    }

    /// Transpose the selection. Keys are clamped to 0..=127. The set is
    /// sorted again and the selection is cleared.
    pub fn transpose(&mut self, semitones: i32) -> usize {
        let indexes: Vec<usize> = self.selection.iter().copied().collect();
        let mut moved = 0;
        for index in indexes {
            let new_key = self
                .notes
                .get(index)
                .map(|note| clamp_key(i32::from(note.key) + semitones));
            if let (Some(key), Some(note)) = (new_key, self.notes.get_mut(index)) {
                if note.key != key {
                    note.key = key;
                    moved += 1;
                }
            }
        }
        if moved > 0 {
            self.notes.sort();
            self.selection.clear();
        }
        moved
    }

    /// Quantize the selection. Returns how many notes changed. The set is
    /// sorted again and the selection is cleared.
    pub fn quantize_selected(
        &mut self,
        options: &QuantizeOptions,
    ) -> Result<usize, SequencerError> {
        options.validate()?;
        let indexes: Vec<usize> = self.selection.iter().copied().collect();
        let mut selected: Vec<Note> = indexes
            .iter()
            .filter_map(|index| self.notes.get(*index).cloned())
            .collect();
        let changed = quantize_notes(&mut selected, options)?;
        for (index, note) in indexes.into_iter().zip(selected) {
            if let Some(slot) = self.notes.get_mut(index) {
                *slot = note;
            }
        }
        if changed > 0 {
            self.notes.sort();
            self.selection.clear();
        }
        Ok(changed)
    }
}

fn clamp_key(key: i32) -> u8 {
    key.clamp(0, 127) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> PianoRollView {
        PianoRollView {
            row_height: 10.0,
            tick_width: 1.0,
            ..PianoRollView::new(400.0, 700.0)
        }
    }

    #[test]
    fn key_rows_start_at_the_top() {
        let view = view();
        assert_eq!(view.key_y(127), 0.0);
        assert_eq!(view.key_y(60), 670.0);
        assert_eq!(view.key_at(5.0), Some(127));
        assert_eq!(view.key_at(670.0), Some(60));
        assert_eq!(view.key_at(-1.0), None);
        assert_eq!(view.content_height(), 1280.0);
    }

    #[test]
    fn note_rectangles_and_hit_tests_use_the_view() {
        let view = view();
        let note = Note::new(60, 24, 12).unwrap();
        let rect = view.note_rect(&note);
        assert_eq!(rect, Rect::new(24.0, 670.0, 12.0, 10.0));
        assert_eq!(view.tick_at(25.0), 25);
        assert_eq!(view.tick_at(-2.0), -2);
        assert_eq!(view.key_at(675.0), Some(60));
    }

    #[test]
    fn scrolling_clamps_at_both_ends() {
        let mut view = view();
        view.scroll_by(48, -20.0);
        assert_eq!(view.scroll_tick, 48);
        assert_eq!(view.scroll_y, 0.0);
        view.scroll_by(-100, 10_000.0);
        assert_eq!(view.scroll_tick, 0);
        assert_eq!(view.scroll_y, view.max_scroll_y());
        view.zoom(0.0, 0.0);
        assert_eq!(view.row_height, 10.0);
        assert_eq!(view.tick_width, 1.0);
        view.zoom(20.0, 2.0);
        assert_eq!(view.row_height, 20.0);
        assert_eq!(view.tick_width, 2.0);
    }

    #[test]
    fn visible_notes_follow_the_viewport() {
        let mut notes = NoteSet::new();
        notes.add(Note::new(60, 0, 12).unwrap()).unwrap();
        notes.add(Note::new(64, 200, 12).unwrap()).unwrap();
        notes.add(Note::new(67, 24, 12).unwrap()).unwrap();
        let mut view = view();
        assert_eq!(view.visible(&notes), vec![0, 1, 2]);
        view.scroll_by(190, 0.0);
        assert_eq!(view.visible(&notes), vec![2]);
    }

    #[test]
    fn editor_adds_and_deletes_notes() {
        let mut editor = NoteEditor::new();
        assert_eq!(editor.add_note(Note::new(60, 0, 12).unwrap()).unwrap(), 0);
        assert_eq!(editor.add_note(Note::new(64, 24, 12).unwrap()).unwrap(), 1);
        editor.select_all();
        assert_eq!(editor.delete_selected(), 2);
        assert!(editor.notes().is_empty());
        assert!(editor.selection().is_empty());
        assert_eq!(editor.delete_selected(), 0);
    }

    #[test]
    fn move_snaps_and_clamps() {
        let mut editor = NoteEditor::new();
        editor.add_note(Note::new(60, 10, 12).unwrap()).unwrap();
        editor.select_all();
        assert_eq!(editor.move_selected(7, 5), 1);
        assert_eq!(editor.notes().notes()[0].start, 24);
        assert_eq!(editor.notes().notes()[0].key, 65);
        assert!(editor.selection().is_empty());

        editor.select_all();
        editor.move_selected(-1_000, 500);
        assert_eq!(editor.notes().notes()[0].start, 0);
        assert_eq!(editor.notes().notes()[0].key, 127);

        editor.set_snap(false);
        editor.select_all();
        editor.move_selected(5, 0);
        assert_eq!(editor.notes().notes()[0].start, 5);
    }

    #[test]
    fn snapped_move_keeps_relative_timing() {
        let mut editor = NoteEditor::new();
        editor.add_note(Note::new(60, 10, 12).unwrap()).unwrap();
        editor.add_note(Note::new(64, 34, 12).unwrap()).unwrap();
        editor.select_all();
        assert_eq!(editor.move_selected(7, 0), 2);
        assert_eq!(editor.notes().notes()[0].start, 24);
        assert_eq!(editor.notes().notes()[1].start, 48);
    }

    #[test]
    fn resize_keeps_one_tick() {
        let mut editor = NoteEditor::new();
        editor.add_note(Note::new(60, 0, 12).unwrap()).unwrap();
        editor.select_all();
        assert_eq!(editor.resize_selected(12), 1);
        assert_eq!(editor.notes().notes()[0].length, 24);
        assert_eq!(editor.resize_selected(-100), 1);
        assert_eq!(editor.notes().notes()[0].length, 1);
        assert_eq!(editor.resize_selected(-1), 0);
    }

    #[test]
    fn duplicate_and_selection_rectangle() {
        let mut editor = NoteEditor::new();
        editor.add_note(Note::new(60, 0, 12).unwrap()).unwrap();
        editor.add_note(Note::new(64, 24, 12).unwrap()).unwrap();
        editor.select_all();
        assert_eq!(editor.duplicate_selected(48, 0), 2);
        assert_eq!(editor.notes().len(), 4);
        assert!(editor.selection().is_empty());

        let view = view();
        let count = editor.select_in_rect(&view, Rect::new(40.0, 600.0, 50.0, 100.0));
        assert_eq!(count, 2);
        assert_eq!(editor.hit_test(&view, 50.0, 675.0), Some(2));
        assert_eq!(editor.hit_test(&view, 0.0, 0.0), None);
    }

    #[test]
    fn transpose_and_velocity_apply_to_the_selection() {
        let mut editor = NoteEditor::new();
        editor.add_note(Note::new(60, 0, 12).unwrap()).unwrap();
        editor.add_note(Note::new(64, 24, 12).unwrap()).unwrap();
        editor.select_all();
        assert_eq!(editor.set_selected_velocity(90).unwrap(), 2);
        assert_eq!(editor.notes().notes()[0].velocity, 90);
        assert_eq!(
            editor.set_selected_velocity(128),
            Err(SequencerError::InvalidVelocity(128))
        );
        assert_eq!(editor.transpose(12), 2);
        assert_eq!(editor.notes().notes()[0].key, 72);
        assert!(editor.selection().is_empty());
    }

    #[test]
    fn selected_quantize_only_touches_the_selection() {
        let mut editor = NoteEditor::new();
        editor.add_note(Note::new(60, 10, 12).unwrap()).unwrap();
        editor.add_note(Note::new(64, 30, 12).unwrap()).unwrap();
        editor.selection.insert(0);
        let options = QuantizeOptions::new(Grid::Sixteenth);
        assert_eq!(editor.quantize_selected(&options).unwrap(), 1);
        assert_eq!(editor.notes().notes()[0].start, 0);
        assert_eq!(editor.notes().notes()[1].start, 30);
        assert!(editor.selection().is_empty());
    }

    #[test]
    fn a_bad_grid_is_refused() {
        let mut editor = NoteEditor::new();
        assert_eq!(
            editor.set_grid(Grid::Custom(0)),
            Err(SequencerError::InvalidGrid(0))
        );
        assert_eq!(editor.grid(), Grid::Sixteenth);
    }
}
