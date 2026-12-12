//! Undo and redo history for project edits.
//!
//! The history is snapshot based: an edit clones the project, runs on the
//! clone, and only replaces the live project when it succeeds. A failed edit
//! leaves both the project and the history unchanged.
//!
//! Every editable action records one label: note add, remove and move, clip
//! add, remove and move, track gain, pan and mute, master gain, and plugin
//! load and unload. `undo` and `redo` swap whole snapshots, so audio clip
//! buffers stay shared through their `Arc` and no file is decoded again.

use rustdaw_sequencer::note::Note;
use rustdaw_sequencer::pattern::{Clip, PatternBank};
use rustdaw_sequencer::Tick;

use crate::project::{PluginReferenceData, Project};
use crate::ProjectError;

/// Default number of undo steps.
pub const DEFAULT_HISTORY_LIMIT: usize = 128;

/// A fixed-size snapshot stack. The caller keeps the live value.
#[derive(Clone, Debug)]
pub struct SnapshotHistory<T> {
    undo: Vec<(String, T)>,
    redo: Vec<(String, T)>,
    limit: usize,
}

impl<T> SnapshotHistory<T> {
    /// Build an empty history with a step limit. Zero is raised to one.
    pub fn new(limit: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit: limit.max(1),
        }
    }

    /// True when an undo step waits.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// True when a redo step waits.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Number of undo steps.
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// Number of redo steps.
    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    /// Label of the next undo step.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|(label, _)| label.as_str())
    }

    /// Label of the next redo step.
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|(label, _)| label.as_str())
    }

    /// Drop every step.
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

impl<T: Clone> SnapshotHistory<T> {
    /// Record the state before an edit. A new edit clears the redo branch.
    pub fn commit(&mut self, label: impl Into<String>, before: T) {
        self.redo.clear();
        self.undo.push((label.into(), before));
        while self.undo.len() > self.limit {
            self.undo.remove(0);
        }
    }

    /// Undo one step. The current value goes to the redo stack and the
    /// snapshot takes its place. Returns the action label.
    pub fn undo(&mut self, current: &mut T) -> Option<String> {
        let (label, snapshot) = self.undo.pop()?;
        let previous = std::mem::replace(current, snapshot);
        self.redo.push((label.clone(), previous));
        Some(label)
    }

    /// Redo one step. Returns the action label.
    pub fn redo(&mut self, current: &mut T) -> Option<String> {
        let (label, snapshot) = self.redo.pop()?;
        let previous = std::mem::replace(current, snapshot);
        self.undo.push((label.clone(), previous));
        Some(label)
    }
}

/// Undo history around one live [`Project`].
#[derive(Clone, Debug)]
pub struct ProjectHistory {
    project: Project,
    history: SnapshotHistory<Project>,
}

impl ProjectHistory {
    /// Wrap a project with the default step limit.
    pub fn new(project: Project) -> Self {
        Self::with_limit(project, DEFAULT_HISTORY_LIMIT)
    }

    /// Wrap a project with a step limit.
    pub fn with_limit(project: Project, limit: usize) -> Self {
        Self {
            project,
            history: SnapshotHistory::new(limit),
        }
    }

    /// The live project.
    pub const fn project(&self) -> &Project {
        &self.project
    }

    /// True when an undo step waits.
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    /// True when a redo step waits.
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Label of the next undo step.
    pub fn undo_label(&self) -> Option<&str> {
        self.history.undo_label()
    }

    /// Label of the next redo step.
    pub fn redo_label(&self) -> Option<&str> {
        self.history.redo_label()
    }

    /// Number of undo steps.
    pub fn undo_depth(&self) -> usize {
        self.history.undo_depth()
    }

    /// Number of redo steps.
    pub fn redo_depth(&self) -> usize {
        self.history.redo_depth()
    }

    /// Undo one action and return its label.
    pub fn undo(&mut self) -> Option<String> {
        self.history.undo(&mut self.project)
    }

    /// Redo one action and return its label.
    pub fn redo(&mut self) -> Option<String> {
        self.history.redo(&mut self.project)
    }

    /// Drop the history and keep the current project.
    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    /// Unwrap the project.
    pub fn into_project(self) -> Project {
        self.project
    }

    /// Run one edit on a clone and record it only when it succeeds.
    pub fn edit<T>(
        &mut self,
        label: impl Into<String>,
        edit: impl FnOnce(&mut Project) -> Result<T, ProjectError>,
    ) -> Result<T, ProjectError> {
        let mut draft = self.project.clone();
        let value = edit(&mut draft)?;
        let label = label.into();
        let before = std::mem::replace(&mut self.project, draft);
        self.history.commit(label, before);
        Ok(value)
    }

    /// Add one note to a pattern.
    pub fn add_note(&mut self, pattern: u32, note: Note) -> Result<usize, ProjectError> {
        self.edit("Add note", |project| {
            let pattern = pattern_ref(project.bank_mut(), pattern)?;
            pattern
                .notes
                .add(note)
                .map_err(|error| ProjectError::InvalidProject(error.to_string()))
        })
    }

    /// Remove one note from a pattern.
    pub fn remove_note(&mut self, pattern: u32, index: usize) -> Result<Note, ProjectError> {
        self.edit("Remove note", |project| {
            let pattern = pattern_ref(project.bank_mut(), pattern)?;
            pattern
                .notes
                .remove(index)
                .map_err(|error| ProjectError::InvalidProject(error.to_string()))
        })
    }

    /// Move one note to a new start tick and key.
    pub fn move_note(
        &mut self,
        pattern: u32,
        index: usize,
        start: Tick,
        key: u8,
    ) -> Result<(), ProjectError> {
        self.edit("Move note", |project| {
            let pattern = pattern_ref(project.bank_mut(), pattern)?;
            let mut note = pattern
                .notes
                .remove(index)
                .map_err(|error| ProjectError::InvalidProject(error.to_string()))?;
            note.start = start;
            note.key = key;
            if !note.is_valid() {
                return Err(ProjectError::InvalidProject(
                    "the moved note is outside its range".into(),
                ));
            }
            pattern
                .notes
                .add(note)
                .map(|_| ())
                .map_err(|error| ProjectError::InvalidProject(error.to_string()))
        })
    }

    /// Place one pattern clip on the arrangement.
    pub fn add_clip(&mut self, clip: Clip) -> Result<usize, ProjectError> {
        self.edit("Add clip", |project| {
            project
                .arrangement_mut()
                .add_clip(clip)
                .map_err(|error| ProjectError::InvalidProject(error.to_string()))
        })
    }

    /// Remove one pattern clip by arrangement index.
    pub fn remove_clip(&mut self, index: usize) -> Result<Clip, ProjectError> {
        self.edit("Remove clip", |project| {
            project
                .arrangement_mut()
                .remove_clip(index)
                .ok_or_else(|| ProjectError::InvalidProject(format!("clip {index} is missing")))
        })
    }

    /// Move one pattern clip to a track and start tick.
    pub fn move_clip(&mut self, index: usize, track: u32, start: Tick) -> Result<(), ProjectError> {
        self.edit("Move clip", |project| {
            project
                .arrangement_mut()
                .move_clip(index, track, start)
                .map_err(|error| ProjectError::InvalidProject(error.to_string()))
        })
    }

    /// Set one track fader in dB.
    pub fn set_track_gain_db(&mut self, index: usize, gain_db: f32) -> Result<(), ProjectError> {
        if !gain_db.is_finite() || !(-96.0..=24.0).contains(&gain_db) {
            return Err(ProjectError::InvalidProject(format!(
                "track gain {gain_db} is outside -96..=24 dB"
            )));
        }
        self.edit("Change track gain", |project| {
            let track = project
                .track_mut(index)
                .ok_or_else(|| ProjectError::InvalidProject(format!("track {index} is missing")))?;
            track.gain_db = gain_db;
            Ok(())
        })
    }

    /// Set one track pan in -64..=64.
    pub fn set_track_pan(&mut self, index: usize, pan: i8) -> Result<(), ProjectError> {
        if !(-64..=64).contains(&pan) {
            return Err(ProjectError::InvalidProject(format!(
                "track pan {pan} is outside -64..=64"
            )));
        }
        self.edit("Change track pan", |project| {
            let track = project
                .track_mut(index)
                .ok_or_else(|| ProjectError::InvalidProject(format!("track {index} is missing")))?;
            track.pan = pan;
            Ok(())
        })
    }

    /// Mute or unmute one track.
    pub fn set_track_mute(&mut self, index: usize, mute: bool) -> Result<(), ProjectError> {
        self.edit("Mute track", |project| {
            let track = project
                .track_mut(index)
                .ok_or_else(|| ProjectError::InvalidProject(format!("track {index} is missing")))?;
            track.mute = mute;
            Ok(())
        })
    }

    /// Set the master gain in dB.
    pub fn set_master_gain_db(&mut self, gain_db: f32) -> Result<(), ProjectError> {
        if !gain_db.is_finite() || !(-96.0..=12.0).contains(&gain_db) {
            return Err(ProjectError::InvalidProject(format!(
                "master gain {gain_db} is outside -96..=12 dB"
            )));
        }
        self.edit("Change master gain", |project| {
            project.mixer_mut().master.gain_db = gain_db;
            Ok(())
        })
    }

    /// Load one plugin reference into the project.
    pub fn add_plugin(&mut self, plugin: PluginReferenceData) -> Result<(), ProjectError> {
        self.edit("Load plugin", |project| project.add_plugin(plugin))
    }

    /// Unload one plugin reference by id.
    pub fn remove_plugin(&mut self, id: u64) -> Result<PluginReferenceData, ProjectError> {
        self.edit("Unload plugin", |project| {
            project
                .remove_plugin(id)
                .ok_or_else(|| ProjectError::InvalidProject(format!("plugin {id} is missing")))
        })
    }
}

fn pattern_ref(
    bank: &mut PatternBank,
    id: u32,
) -> Result<&mut rustdaw_sequencer::pattern::Pattern, ProjectError> {
    bank.get_mut(id)
        .ok_or_else(|| ProjectError::InvalidProject(format!("pattern {id} is missing")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::PluginReferenceData;
    use rustdaw_sequencer::pattern::Clip;

    fn project() -> Project {
        Project::new("History", 120.0).unwrap()
    }

    fn pattern(history: &mut ProjectHistory) -> u32 {
        history
            .edit("Create pattern", |project| {
                project
                    .bank_mut()
                    .create("Pattern 1", 1)
                    .map_err(|error| ProjectError::InvalidProject(error.to_string()))
            })
            .unwrap()
    }

    fn note(history: &ProjectHistory, pattern: u32) -> usize {
        history
            .project()
            .bank()
            .get(pattern)
            .map_or(0, |pattern| pattern.notes.len())
    }

    fn plugin(id: u64) -> PluginReferenceData {
        PluginReferenceData {
            id,
            name: "Test".to_string(),
            kind: "vst3".to_string(),
            path: "test.vst3".to_string(),
            track: None,
            insert: None,
            state: Vec::new(),
        }
    }

    #[test]
    fn a_note_is_added_undone_and_redone() {
        let mut history = ProjectHistory::new(project());
        let id = pattern(&mut history);
        history.add_note(id, Note::new(60, 0, 24).unwrap()).unwrap();
        assert_eq!(note(&history, id), 1);
        assert!(history.can_undo());
        assert_eq!(history.undo_label(), Some("Add note"));
        assert_eq!(history.undo().as_deref(), Some("Add note"));
        assert_eq!(note(&history, id), 0);
        assert!(history.can_redo());
        assert_eq!(history.redo_label(), Some("Add note"));
        assert_eq!(history.redo().as_deref(), Some("Add note"));
        assert_eq!(note(&history, id), 1);
        assert!(!history.can_redo());
    }

    #[test]
    fn a_failed_edit_leaves_the_project_and_history_alone() {
        let mut history = ProjectHistory::new(project());
        let depth = history.undo_depth();
        assert!(history.add_note(99, Note::new(60, 0, 24).unwrap()).is_err());
        assert_eq!(history.undo_depth(), depth);
        assert!(!history.can_undo());
        assert_eq!(history.project().bank().len(), 0);
    }

    #[test]
    fn note_move_and_remove_are_reversible() {
        let mut history = ProjectHistory::new(project());
        let id = pattern(&mut history);
        history.add_note(id, Note::new(60, 0, 24).unwrap()).unwrap();
        history
            .add_note(id, Note::new(64, 24, 24).unwrap())
            .unwrap();
        history.move_note(id, 0, 48, 67).unwrap();
        assert!(history
            .project()
            .bank()
            .get(id)
            .unwrap()
            .notes
            .iter()
            .any(|note| note.start == 48 && note.key == 67));
        history.remove_note(id, 1).unwrap();
        assert_eq!(note(&history, id), 1);
        assert_eq!(history.undo().as_deref(), Some("Remove note"));
        assert_eq!(note(&history, id), 2);
        assert_eq!(history.undo().as_deref(), Some("Move note"));
        assert!(history
            .project()
            .bank()
            .get(id)
            .unwrap()
            .notes
            .iter()
            .any(|note| note.start == 0 && note.key == 60));
        assert_eq!(history.redo().as_deref(), Some("Move note"));
        assert!(history
            .project()
            .bank()
            .get(id)
            .unwrap()
            .notes
            .iter()
            .any(|note| note.start == 48 && note.key == 67));
    }

    #[test]
    fn clips_are_added_moved_and_removed_through_the_history() {
        let mut history = ProjectHistory::new(project());
        let id = pattern(&mut history);
        let clip = Clip::new(id, 0, 0, 96, 0).unwrap();
        history.add_clip(clip).unwrap();
        assert_eq!(history.project().arrangement().clips().len(), 1);
        history.move_clip(0, 0, 192).unwrap();
        assert_eq!(history.project().arrangement().clips()[0].start, 192);
        history.remove_clip(0).unwrap();
        assert!(history.project().arrangement().clips().is_empty());
        assert_eq!(history.undo().as_deref(), Some("Remove clip"));
        assert_eq!(history.project().arrangement().clips().len(), 1);
        assert_eq!(history.undo().as_deref(), Some("Move clip"));
        assert_eq!(history.project().arrangement().clips()[0].start, 0);
        assert_eq!(history.undo().as_deref(), Some("Add clip"));
        assert!(history.project().arrangement().clips().is_empty());
    }

    #[test]
    fn mixer_changes_are_reversible() {
        let mut history = ProjectHistory::new(project());
        history.set_track_gain_db(0, -6.0).unwrap();
        history.set_track_pan(0, -12).unwrap();
        history.set_track_mute(0, true).unwrap();
        history.set_master_gain_db(-3.0).unwrap();
        let track = &history.project().tracks()[0];
        assert_eq!(track.gain_db, -6.0);
        assert_eq!(track.pan, -12);
        assert!(track.mute);
        assert_eq!(history.project().mixer().master.gain_db, -3.0);
        assert_eq!(history.undo().as_deref(), Some("Change master gain"));
        assert_eq!(history.undo().as_deref(), Some("Mute track"));
        assert!(!history.project().tracks()[0].mute);
        assert_eq!(history.undo().as_deref(), Some("Change track pan"));
        assert_eq!(history.undo().as_deref(), Some("Change track gain"));
        assert_eq!(history.project().tracks()[0].gain_db, 0.0);
        assert!(history.set_track_gain_db(0, 100.0).is_err());
        assert!(history.set_track_pan(0, 100).is_err());
        assert!(history.set_master_gain_db(30.0).is_err());
    }

    #[test]
    fn plugin_load_and_unload_are_reversible() {
        let mut history = ProjectHistory::new(project());
        history.add_plugin(plugin(1)).unwrap();
        assert_eq!(history.project().plugins().len(), 1);
        history.remove_plugin(1).unwrap();
        assert!(history.project().plugins().is_empty());
        assert_eq!(history.undo().as_deref(), Some("Unload plugin"));
        assert_eq!(history.project().plugins().len(), 1);
        assert_eq!(history.undo().as_deref(), Some("Load plugin"));
        assert!(history.project().plugins().is_empty());
        assert!(history.remove_plugin(9).is_err());
    }

    #[test]
    fn the_step_limit_drops_the_oldest_entry() {
        let mut history = ProjectHistory::with_limit(project(), 2);
        let id = pattern(&mut history);
        history.add_note(id, Note::new(60, 0, 24).unwrap()).unwrap();
        history
            .add_note(id, Note::new(64, 24, 24).unwrap())
            .unwrap();
        history
            .add_note(id, Note::new(67, 48, 24).unwrap())
            .unwrap();
        assert_eq!(history.undo_depth(), 2);
        assert_eq!(history.undo().as_deref(), Some("Add note"));
        assert_eq!(history.undo().as_deref(), Some("Add note"));
        assert!(history.undo().is_none());
        assert_eq!(note(&history, id), 1);
    }

    #[test]
    fn a_new_edit_drops_the_redo_branch() {
        let mut history = ProjectHistory::new(project());
        let id = pattern(&mut history);
        history.add_note(id, Note::new(60, 0, 24).unwrap()).unwrap();
        history.undo();
        assert!(history.can_redo());
        history
            .add_note(id, Note::new(64, 24, 24).unwrap())
            .unwrap();
        assert!(!history.can_redo());
        assert_eq!(note(&history, id), 1);
    }
}
