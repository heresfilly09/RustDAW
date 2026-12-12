#![forbid(unsafe_code)]
//! RustDAW editor window.
//!
//! The window draws the existing sequencer models: `PianoRollView` geometry,
//! `NoteEditor` operations, `VelocityLane`, `ControllerLane` and
//! `StepSequencer`. It is deliberately a thin view. The model tests below run
//! headless and the binary only adds the eframe loop.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use rustdaw_playlist::automation_editor::AutomationEditor;
use rustdaw_project::browser::{PreviewOutput, SampleBrowser};
use rustdaw_project::history::SnapshotHistory;
use rustdaw_project::{Project, ProjectWindows};
use rustdaw_sequencer::lanes::{ControllerLane, VelocityLane};
use rustdaw_sequencer::note::Note;
use rustdaw_sequencer::piano_roll::{NoteEditor, PianoRollView, Rect as ModelRect};
use rustdaw_sequencer::rack::ChannelRack;
use rustdaw_sequencer::step::StepSequencer;
use rustdaw_sequencer::{PatternBank, Tick, TICKS_PER_STEP};

mod audio;
mod settings;

use audio::LiveAudio;
use settings::UiSettings;

const KEY_ROWS: i32 = 128;

/// One mixer strip's project values, copied before the UI borrows `self`.
type MixerTrackRow = (usize, u32, String, String, f32, i8, bool, bool);

/// Point under a pointer in the automation lane, with an 8 pixel tick radius
/// and a 0.05 value radius.
fn automation_hit(editor: &AutomationEditor, local: Vec2, size: Vec2) -> Option<usize> {
    let length = editor.clip().length.max(1) as f32;
    let tick = ((local.x / size.x.max(1.0)) * length) as Tick;
    let value = 1.0 - f64::from((local.y / size.y.max(1.0)).clamp(0.0, 1.0));
    let tick_tolerance = (length / size.x.max(1.0) * 8.0).ceil().max(1.0) as Tick;
    editor.hit_test(
        tick.clamp(0, length as Tick - 1),
        value,
        tick_tolerance,
        0.05,
    )
}

/// Which editor page is visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorTab {
    /// Piano roll and its velocity and controller lanes.
    PianoRoll,
    /// Step sequencer grid.
    Steps,
    /// Automation curve editor.
    Automation,
    /// Sample browser with audition and a drop timeline.
    Samples,
    /// Channel rack and its step grid.
    Rack,
    /// Playlist clips; a click opens the pattern in the rack.
    Playlist,
    /// Channel strips, sends and the master bus.
    Mixer,
    /// Scanned VST3 and CLAP plugins.
    Plugins,
}

/// One offline export encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExportFormat {
    Wav16,
    Wav24,
    Wav32,
    Mp3,
}

impl ExportFormat {
    const ALL: [Self; 4] = [Self::Wav16, Self::Wav24, Self::Wav32, Self::Mp3];

    const fn label(self) -> &'static str {
        match self {
            Self::Wav16 => "WAV 16-bit",
            Self::Wav24 => "WAV 24-bit",
            Self::Wav32 => "WAV 32-bit float",
            Self::Mp3 => "MP3 192 kbps",
        }
    }

    const fn suffix(self) -> &'static str {
        match self {
            Self::Wav16 | Self::Wav24 | Self::Wav32 => "wav",
            Self::Mp3 => "mp3",
        }
    }

    fn write(
        self,
        path: &std::path::Path,
        audio: &rustdaw_project::RenderedAudio,
    ) -> Result<(), String> {
        let result = match self {
            Self::Wav16 => {
                rustdaw_project::write_wav(path, audio, rustdaw_project::WavDepth::Int16)
            }
            Self::Wav24 => {
                rustdaw_project::write_wav(path, audio, rustdaw_project::WavDepth::Int24)
            }
            Self::Wav32 => {
                rustdaw_project::write_wav(path, audio, rustdaw_project::WavDepth::Float32)
            }
            Self::Mp3 => rustdaw_project::write_mp3(path, audio, 192),
        };
        result.map_err(|error| error.to_string())
    }
}

/// A safe, unique WAV base name for one stem.
fn stem_file_name(
    name: &str,
    index: usize,
    used: &mut std::collections::HashSet<String>,
) -> String {
    let cleaned: String = name
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || " -_()[]".contains(character) {
                character
            } else {
                '_'
            }
        })
        .collect();
    let base = cleaned.trim_matches([' ', '.']);
    let mut base = if base.is_empty() {
        format!("Track {}", index + 1)
    } else {
        base.to_string()
    };
    if base.len() > 96 {
        base.truncate(96);
    }
    let reserved = base.to_ascii_uppercase();
    if matches!(reserved.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || reserved.strip_prefix("COM").is_some_and(|number| {
            matches!(number, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
        })
        || reserved.strip_prefix("LPT").is_some_and(|number| {
            matches!(number, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
        })
    {
        base.insert(0, '_');
    }
    let mut candidate = base.clone();
    let mut suffix = 2;
    while used.contains(&candidate.to_ascii_lowercase()) {
        candidate = format!("{base} ({suffix})");
        suffix += 1;
    }
    used.insert(candidate.to_ascii_lowercase());
    candidate
}

/// The fallback editor for a plugin without an embeddable vendor view.
struct PluginParamEditor {
    title: String,
    track: u32,
    slot: usize,
    params: Vec<(u32, String, f64)>,
}

/// One background offline render.
struct ExportJob {
    progress: Arc<AtomicU32>,
    result: std::sync::mpsc::Receiver<Result<String, String>>,
    label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragKind {
    Move,
    Resize,
}

#[derive(Clone, Copy, Debug)]
struct DragState {
    kind: DragKind,
    start: Vec2,
}

/// Clip under a playlist drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaylistDrag {
    Pattern(usize),
    Audio(u64),
}

/// A snapshot of every editable editor model.
#[derive(Clone)]
struct NoteSnapshot {
    editor: NoteEditor,
    velocity: VelocityLane,
    cc: ControllerLane,
    steps: StepSequencer,
    automation: AutomationEditor,
    rack: ChannelRack,
    bank: PatternBank,
    project: Project,
    pattern_id: Option<u32>,
}

/// Editor state, independent of the window backend.
pub struct EditorState {
    /// Visible piano-roll range.
    pub view: PianoRollView,
    /// Notes and selection.
    pub editor: NoteEditor,
    /// Last captured velocities.
    pub velocity: VelocityLane,
    /// Controller 1 lane.
    pub cc: ControllerLane,
    /// Step grid.
    pub steps: StepSequencer,
    /// Automation curve editor for one volume clip.
    pub automation: AutomationEditor,
    /// Per-channel step grid for the selected pattern.
    pub rack: ChannelRack,
    /// Pattern bank for burn-to-pattern.
    pub bank: PatternBank,
    /// Pattern that the piano roll edits.
    pub pattern_id: Option<u32>,
    /// Folder of WAV, FLAC and MP3 files.
    pub browser: SampleBrowser,
    /// Folder scanned for VST3 and CLAP modules.
    pub plugin_root: String,
    /// Modules found by the last scan.
    pub plugins: Vec<rustdaw_plugins::PluginInfo>,
    /// Scan status line.
    pub plugin_status: String,
    /// Demo project that receives dragged samples.
    pub project: Project,
    /// Open project windows, each with its own engine and transport.
    pub project_windows: ProjectWindows,
    /// Real CPAL output for the visible project. It opens on first Play.
    audio: Option<LiveAudio>,
    /// False in unit tests, so they never open the sound device.
    audio_enabled: bool,
    /// Render target used to advance the project window transports.
    window_block: rustdaw_engine::AudioBlock,
    /// Native preview output, opened on the first audition.
    preview_output: Option<PreviewOutput>,
    /// Folder text field.
    folder_input: String,
    /// Where Ctrl+S writes the project.
    pub save_path: String,
    /// Path typed in the FLP import dialog.
    flp_path: String,
    /// True while the FLP import dialog is open.
    flp_dialog: bool,
    /// Path typed in the audio export dialog.
    export_path: String,
    /// Selected export encoding.
    export_format: ExportFormat,
    /// True while the audio export dialog is open.
    export_dialog: bool,
    /// Running offline render, when one exists.
    export_job: Option<ExportJob>,
    /// Directory typed in the stem export dialog.
    stems_path: String,
    /// True while the stem export dialog is open.
    stems_dialog: bool,
    /// Running stem render, when one exists.
    stem_job: Option<ExportJob>,
    /// Generic parameter editor used when no vendor view is available.
    plugin_params: Option<PluginParamEditor>,
    /// Saved theme and panel preferences.
    pub settings: UiSettings,
    /// Entry under the pointer while dragging.
    sample_drag: Option<usize>,
    /// Selected browser entry.
    selected_sample: Option<usize>,
    /// Browser status line.
    browser_status: String,
    /// Active page.
    pub tab: EditorTab,
    /// Show the left browser panel.
    pub show_browser: bool,
    /// Show the right inspector panel.
    pub show_inspector: bool,
    /// Show the bottom status bar.
    pub show_status: bool,
    /// Track selected in the inspector and mixer.
    pub selected_track: usize,
    /// Peak of the last master block.
    pub master_peak: f32,
    /// RMS of the last master block.
    pub master_rms: f32,
    /// Status line text.
    pub status: String,
    /// Undo and redo snapshots of the editable models.
    history: SnapshotHistory<NoteSnapshot>,
    drag: Option<DragState>,
    automation_drag: Option<usize>,
    automation_before: Option<NoteSnapshot>,
    playlist_drag: Option<PlaylistDrag>,
}

impl EditorState {
    /// Build the demo pattern used by the window and the tests.
    pub fn demo() -> Self {
        let mut view = PianoRollView::new(900.0, 340.0);
        view.tick_width = 1.2;
        view.scroll_y = 520.0;
        let mut editor = NoteEditor::new();
        for (key, tick, length) in [
            (60_u8, 0_i64, 24_i64),
            (64, 24, 24),
            (67, 48, 24),
            (72, 72, 24),
            (60, 96, 48),
            (67, 96, 48),
        ] {
            if let Ok(note) = Note::new(key, tick, length) {
                let _ = editor.add_note(note);
            }
        }
        let mut velocity = VelocityLane::new();
        velocity.capture(editor.notes());
        let mut cc = ControllerLane::new(1).expect("controller 1");
        let _ = cc.add(0, 0);
        let _ = cc.add(48, 64);
        let _ = cc.add(96, 127);
        let mut steps = StepSequencer::new();
        for key in [36_u8, 38, 42, 39] {
            let _ = steps.add_row(key);
        }
        for (row, columns) in [
            (0_usize, [0_usize, 4, 8, 12].as_slice()),
            (1, [4, 12].as_slice()),
            (2, [0, 2, 4, 6, 8, 10, 12, 14].as_slice()),
            (3, [7].as_slice()),
        ] {
            for step in columns {
                let _ = steps.set_step(row, *step, true);
            }
        }
        let mut automation = rustdaw_playlist::automation_editor::volume_envelope(
            1,
            0,
            4 * rustdaw_playlist::BAR_TICKS,
            &[(0, 1.0), (96, 0.3), (192, 0.8), (288, 0.45)],
        )
        .expect("demo volume curve");
        let folder = std::env::current_dir().unwrap_or_default();
        let browser = SampleBrowser::new(&folder).unwrap_or_default();
        let folder_input = folder.display().to_string();
        let plugin_root = rustdaw_plugins::default_vst3_root()
            .map_or_else(String::new, |path| path.display().to_string());
        let mut project = Project::new("RustDAW samples", 120.0).expect("demo sample project");
        for name in ["Drums", "Bass", "Audio"] {
            project.add_track(name).expect("demo track");
        }
        let automation_id = project
            .add_automation(automation.clone())
            .expect("demo automation clip");
        automation.id = automation_id;
        let rack_pattern = project
            .bank_mut()
            .create("Rack demo", 1)
            .expect("demo rack pattern");
        project
            .arrangement_mut()
            .add_clip(
                rustdaw_sequencer::pattern::Clip::new(
                    rack_pattern,
                    0,
                    0,
                    rustdaw_sequencer::BAR_TICKS,
                    0,
                )
                .expect("demo rack clip"),
            )
            .expect("demo rack placement");
        let mut rack = ChannelRack::new(16).expect("demo rack");
        rack.add_channel(0, "Lead", "synth", 60)
            .expect("lead channel");
        rack.add_channel(1, "Drums", "drums", 36)
            .expect("drum channel");
        for (channel, step) in [
            (0_usize, 0_usize),
            (0, 4),
            (0, 8),
            (1, 0),
            (1, 4),
            (1, 8),
            (1, 12),
        ] {
            rack.set_step(channel, step, true).expect("demo rack step");
        }
        rack.write_to_pattern(
            project
                .bank_mut()
                .get_mut(rack_pattern)
                .expect("demo rack pattern exists"),
        )
        .expect("demo rack notes");
        rack.select_pattern(project.bank(), rack_pattern)
            .expect("demo rack pattern load");
        let mut project_windows = ProjectWindows::new();
        project_windows
            .open_empty("Sketch", 90.0)
            .expect("sketch project window");
        project_windows
            .open(project.clone())
            .expect("demo project window");
        let window_block = rustdaw_engine::AudioBlock::new(2, 512).expect("window block");
        let mut state = Self {
            view,
            editor,
            velocity,
            cc,
            steps,
            automation: AutomationEditor::new(automation),
            rack,
            bank: PatternBank::new(),
            pattern_id: None,
            browser,
            plugin_root,
            plugins: Vec::new(),
            plugin_status: "Scan a VST3 or CLAP folder, then click a plugin to load it."
                .to_string(),
            project,
            project_windows,
            audio: None,
            audio_enabled: !cfg!(test),
            window_block,
            preview_output: None,
            folder_input,
            save_path: "rustdaw-project.json".to_string(),
            flp_path: String::new(),
            flp_dialog: false,
            export_path: "rustdaw-export.wav".to_string(),
            export_format: ExportFormat::Wav24,
            export_dialog: false,
            export_job: None,
            stems_path: "rustdaw-stems".to_string(),
            stems_dialog: false,
            stem_job: None,
            plugin_params: None,
            settings: UiSettings::default(),
            sample_drag: None,
            selected_sample: None,
            browser_status:
                "Choose a folder, click a file to audition it, or drag it to the timeline."
                    .to_string(),
            tab: EditorTab::PianoRoll,
            show_browser: true,
            show_inspector: true,
            show_status: true,
            selected_track: 0,
            master_peak: 0.0,
            master_rms: 0.0,
            status: "Click empty grid to add a note. Drag a note to move, drag its right edge to resize, right-click to delete."
                .to_string(),
            history: SnapshotHistory::new(128),
            drag: None,
            automation_drag: None,
            automation_before: None,
            playlist_drag: None,
        };
        state.load_pattern_into_editor(rack_pattern);
        state
    }

    fn snapshot(&self) -> NoteSnapshot {
        NoteSnapshot {
            editor: self.editor.clone(),
            velocity: self.velocity.clone(),
            cc: self.cc.clone(),
            steps: self.steps.clone(),
            automation: self.automation.clone(),
            rack: self.rack.clone(),
            bank: self.bank.clone(),
            project: self.project.clone(),
            pattern_id: self.pattern_id,
        }
    }

    fn commit(&mut self, label: impl Into<String>) {
        let snapshot = self.snapshot();
        self.history.commit(label, snapshot);
    }

    fn restore(&mut self, snapshot: NoteSnapshot) {
        self.editor = snapshot.editor;
        self.velocity = snapshot.velocity;
        self.cc = snapshot.cc;
        self.steps = snapshot.steps;
        self.automation = snapshot.automation;
        self.rack = snapshot.rack;
        self.bank = snapshot.bank;
        self.project = snapshot.project;
        self.pattern_id = snapshot.pattern_id;
    }

    /// True when an undo step waits.
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    /// True when a redo step waits.
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Label of the action that Ctrl+Z would undo.
    pub fn undo_label(&self) -> Option<&str> {
        self.history.undo_label()
    }

    /// Undo one note, lane, step or pattern edit.
    pub fn undo(&mut self) -> bool {
        let mut current = self.snapshot();
        let Some(label) = self.history.undo(&mut current) else {
            self.status = "Nothing to undo".to_string();
            return false;
        };
        self.restore(current);
        self.status = format!("Undid {label}");
        self.sync_editor_project();
        self.sync_audio_clips();
        self.sync_automation();
        true
    }

    /// Redo one edit.
    pub fn redo(&mut self) -> bool {
        let mut current = self.snapshot();
        let Some(label) = self.history.redo(&mut current) else {
            self.status = "Nothing to redo".to_string();
            return false;
        };
        self.restore(current);
        self.status = format!("Redid {label}");
        self.sync_editor_project();
        self.sync_audio_clips();
        self.sync_automation();
        true
    }

    /// Handle the editor shortcuts. Call once per frame.
    pub fn apply_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let redo = ctx.input_mut(|input| {
            input.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::Z)
        }) || ctx
            .input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::Y));
        if redo {
            self.redo();
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::Z)) {
            self.undo();
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::S)) {
            self.save_project();
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F5)) {
            self.tab = EditorTab::Playlist;
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F6)) {
            self.tab = EditorTab::PianoRoll;
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F7)) {
            self.tab = EditorTab::Mixer;
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Space)) {
            self.toggle_play();
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.stop_active();
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::R)) {
            self.record_active();
        }
    }

    /// Play or pause the active project window.
    fn toggle_play(&mut self) {
        let playing = self
            .project_windows
            .active()
            .is_some_and(|window| window.info().playing || window.info().recording);
        if playing {
            self.pause_active();
        } else {
            self.play_active();
        }
    }

    /// Copy the live VST3 state from the active session into the project.
    fn capture_plugin_states(&mut self) {
        let states: Vec<(u64, Vec<u8>)> = {
            let Some(window) = self.project_windows.active() else {
                return;
            };
            self.project
                .plugins()
                .iter()
                .filter_map(|plugin| {
                    let track = self
                        .project
                        .tracks()
                        .iter()
                        .position(|track| Some(track.id) == plugin.track)?;
                    let slot = usize::from(plugin.insert?);
                    let state = if let Some(audio) = &self.audio {
                        audio.plugin_state(track as u32, slot)?
                    } else {
                        window.session().plugin_state(track as u32, slot)?
                    };
                    Some((plugin.id, state))
                })
                .collect()
        };
        for (id, state) in states {
            if let Some(plugin) = self
                .project
                .plugins_mut()
                .iter_mut()
                .find(|plugin| plugin.id == id)
            {
                plugin.state = state;
            }
        }
    }

    /// Import an FL Studio project, replace the visible project, and load the
    /// first imported pattern into the piano roll.
    fn import_flp_file(&mut self) {
        let path = self.flp_path.trim().to_string();
        if path.is_empty() {
            self.status = "Type the path of a .flp file".to_string();
            return;
        }
        let import = match rustdaw_project::import_flp(&path) {
            Ok(import) => import,
            Err(error) => {
                self.status = error.to_string();
                return;
            }
        };
        let before = self.snapshot();
        let warnings = import.warnings.len();
        self.project = import.project;
        self.bank = self.project.bank().clone();
        self.audio = None;
        self.pattern_id = None;
        self.editor = NoteEditor::new();
        if let Some(id) = self
            .project
            .bank()
            .patterns()
            .first()
            .map(|pattern| pattern.id)
        {
            self.load_pattern_into_editor(id);
        }
        self.history.commit("Import FLP", before);
        if let Some(id) = self.project_windows.active_id() {
            if let Err(error) = self
                .project_windows
                .replace_project(id, self.project.clone())
            {
                self.status = error.to_string();
                return;
            }
        }
        self.flp_dialog = false;
        self.tab = EditorTab::Playlist;
        self.status = format!(
            "Imported {}: {} track(s), {} pattern(s), {} clip(s){}.",
            path,
            self.project.tracks().len(),
            self.project.bank().patterns().len(),
            self.project.arrangement().clips().len(),
            if warnings == 0 {
                String::new()
            } else {
                format!(", {warnings} warning(s)")
            }
        );
    }

    /// Open a plugin's own editor. If the plugin has no IPlugView, open the
    /// generic sliders for a loaded insert instead.
    fn open_plugin_editor(&mut self, name: &str, track: u32, slot: Option<u8>) {
        let Some(slot) = slot else {
            self.status = format!("{name}: the vendor editor opens from an insert slot");
            return;
        };
        #[cfg(windows)]
        {
            self.plugin_params = None;
            let title = format!("{name} - RustDAW VST3 editor");
            let result = if let Some(audio) = &self.audio {
                audio.open_insert_editor(track, usize::from(slot), &title)
            } else {
                self.project_windows
                    .active_mut()
                    .ok_or_else(|| "no active project".to_string())
                    .and_then(|window| {
                        window
                            .session_mut()
                            .open_insert_editor(track, usize::from(slot), &title)
                            .map_err(|error| error.to_string())
                    })
            };
            match result {
                Ok(()) => {
                    self.status = format!("{name}: vendor editor opened on the live insert");
                    return;
                }
                Err(error) => {
                    self.status = format!("{name}: vendor editor unavailable ({error})");
                }
            }
        }
        #[cfg(not(windows))]
        {
            self.status = format!("{name}: vendor editor needs Windows");
        }
        let params = self
            .project_windows
            .active()
            .map_or_else(Vec::new, |window| {
                window
                    .session()
                    .plugin_parameters(track, usize::from(slot))
                    .into_iter()
                    .map(|param| (param.id, param.name, param.value))
                    .collect()
            });
        if params.is_empty() {
            self.status = format!("{name}: vendor view and parameters are unavailable");
            return;
        }
        self.plugin_params = Some(PluginParamEditor {
            title: format!("{name} - Generic editor"),
            track,
            slot: usize::from(slot),
            params,
        });
    }

    /// Keep the live vendor window alive and responsive.
    #[cfg(windows)]
    fn pump_plugin_editor(&mut self, ctx: &egui::Context) {
        let open = if let Some(audio) = &self.audio {
            audio.has_insert_editor()
        } else {
            self.project_windows
                .active()
                .is_some_and(|window| window.session().insert_editor_open())
        };
        if !open {
            return;
        }
        let closed = if let Some(audio) = &self.audio {
            audio.pump_insert_editor()
        } else if let Some(window) = self.project_windows.active_mut() {
            window.session_mut().pump_insert_editor()
        } else {
            false
        };
        if closed {
            self.status = "Vendor editor closed".to_string();
        } else {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    /// Sliders for plugins whose editor view cannot be embedded.
    fn plugin_param_dialog(&mut self, ctx: &egui::Context) {
        let Some(editor) = self.plugin_params.as_mut() else {
            return;
        };
        let mut open = true;
        let mut updates = Vec::new();
        egui::Window::new(&editor.title)
            .collapsible(false)
            .resizable(true)
            .default_width(360.0)
            .open(&mut open)
            .show(ctx, |ui| {
                if editor.params.is_empty() {
                    ui.label("This plugin exposes no parameters.");
                }
                for (id, name, value) in &mut editor.params {
                    let mut next = *value;
                    if ui
                        .add(egui::Slider::new(&mut next, 0.0..=1.0).text(name.as_str()))
                        .changed()
                    {
                        *value = next;
                        updates.push((*id, next));
                    }
                }
            });
        let track = editor.track;
        let slot = editor.slot;
        if !open {
            self.plugin_params = None;
        }
        for (id, value) in updates {
            if let Err(error) = self
                .project_windows
                .active_mut()
                .ok_or_else(|| rustdaw_project::ProjectError::Transport("no active project".into()))
                .and_then(|window| {
                    window
                        .session_mut()
                        .set_plugin_parameter(track, slot, id, value)
                })
            {
                self.status = error.to_string();
            }
        }
    }

    /// Render each track alone, plus the master, into one directory.
    fn start_stem_export(&mut self) {
        if self.stem_job.is_some() {
            return;
        }
        let text = self.stems_path.trim().to_string();
        if text.is_empty() {
            self.status = "Type an output folder".to_string();
            return;
        }
        self.capture_plugin_states();
        let directory = std::path::PathBuf::from(text);
        let project = self.project.clone();
        let sample_rate = project.sample_rate();
        let track_count = project.tracks().len();
        let progress = Arc::new(AtomicU32::new(0));
        let worker_progress = Arc::clone(&progress);
        let (sender, receiver) = std::sync::mpsc::channel();
        let status_path = directory.clone();
        std::thread::spawn(move || {
            let outcome = (|| -> Result<String, String> {
                let options = rustdaw_project::ExportOptions {
                    sample_rate,
                    channels: 2,
                    ..rustdaw_project::ExportOptions::default()
                };
                let stems = rustdaw_project::render_stems_with_progress(
                    &project,
                    options,
                    |done, total| {
                        let ratio =
                            (done.min(total) * 1_000).checked_div(total).unwrap_or(0) as u32;
                        worker_progress.store(ratio, Ordering::Relaxed);
                    },
                )
                .map_err(|error| error.to_string())?;
                std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
                let mut used = std::collections::HashSet::new();
                for (index, stem) in stems.iter().enumerate() {
                    let name = stem_file_name(&stem.name, index, &mut used);
                    let path = directory.join(format!("{name}.wav"));
                    rustdaw_project::write_wav(
                        &path,
                        &stem.audio,
                        rustdaw_project::WavDepth::Int24,
                    )
                    .map_err(|error| error.to_string())?;
                }
                worker_progress.store(1_000, Ordering::Relaxed);
                Ok(format!(
                    "Exported {} stem(s) + master to {}",
                    stems.len().saturating_sub(1),
                    directory.display()
                ))
            })();
            let _ = sender.send(outcome);
        });
        self.stem_job = Some(ExportJob {
            progress,
            result: receiver,
            label: format!("Rendering {track_count} stem(s) + master"),
        });
        self.status = format!("Rendering stems to {}...", status_path.display());
    }

    /// Finish a stem export when its worker sends a result.
    fn poll_stem_export(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.stem_job else {
            return;
        };
        match job.result.try_recv() {
            Ok(Ok(message)) => {
                self.status = message;
                self.stem_job = None;
                self.stems_dialog = false;
            }
            Ok(Err(error)) => {
                self.status = format!("Stem export failed: {error}");
                self.stem_job = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.status = "Stem worker stopped without a result".to_string();
                self.stem_job = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
    }

    /// Render the visible project on a worker thread and write one file.
    fn start_export(&mut self) {
        if self.export_job.is_some() {
            return;
        }
        let text = self.export_path.trim();
        if text.is_empty() {
            self.status = "Type an export file path".to_string();
            return;
        }
        let format = self.export_format;
        let mut path = std::path::PathBuf::from(text);
        let matches = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case(format.suffix()));
        if !matches {
            path.set_extension(format.suffix());
        }
        self.capture_plugin_states();
        let status_path = path.clone();
        let project = self.project.clone();
        let sample_rate = project.sample_rate();
        let progress = Arc::new(AtomicU32::new(0));
        let worker_progress = Arc::clone(&progress);
        let (sender, receiver) = std::sync::mpsc::channel();
        let label = format.label().to_string();
        std::thread::spawn(move || {
            let outcome = (|| -> Result<String, String> {
                let options = rustdaw_project::ExportOptions {
                    sample_rate,
                    channels: 2,
                    ..rustdaw_project::ExportOptions::default()
                };
                let audio = rustdaw_project::render_project_with_progress(
                    &project,
                    options,
                    Vec::new(),
                    |done, total| {
                        let ratio =
                            (done.min(total) * 1_000).checked_div(total).unwrap_or(0) as u32;
                        worker_progress.store(ratio, Ordering::Relaxed);
                    },
                )
                .map_err(|error| error.to_string())?;
                format.write(&path, &audio)?;
                worker_progress.store(1_000, Ordering::Relaxed);
                Ok(format!(
                    "Exported {} ({:.2} s, peak {:.3}, {})",
                    path.display(),
                    audio.seconds(),
                    audio.peak(),
                    format.label()
                ))
            })();
            let _ = sender.send(outcome);
        });
        self.export_job = Some(ExportJob {
            progress,
            result: receiver,
            label: format!("Rendering {label}"),
        });
        self.status = format!(
            "Rendering {} as {}...",
            status_path.display(),
            format.label()
        );
    }

    /// Finish a background export when its worker sends a result.
    fn poll_export(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.export_job else {
            return;
        };
        let result = job.result.try_recv();
        match result {
            Ok(Ok(message)) => {
                self.status = message;
                self.export_job = None;
                self.export_dialog = false;
            }
            Ok(Err(error)) => {
                self.status = format!("Export failed: {error}");
                self.export_job = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.status = "Export worker stopped without a result".to_string();
                self.export_job = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
    }

    /// Native file dialogs. They use typed paths, so no extra GUI dependency.
    fn file_dialogs(&mut self, ctx: &egui::Context) {
        if self.flp_dialog {
            let mut open = true;
            egui::Window::new("Import FLP")
                .collapsible(false)
                .resizable(false)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label("FL Studio project (.flp)");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.flp_path)
                            .desired_width(460.0)
                            .hint_text(r"C:\Projects\song.flp"),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Import").clicked() {
                            self.import_flp_file();
                        }
                        if ui.button("Cancel").clicked() {
                            self.flp_dialog = false;
                        }
                    });
                });
            if !open {
                self.flp_dialog = false;
            }
        }
        if self.export_dialog {
            let mut open = true;
            let job_progress = self.export_job.as_ref().map_or(0.0, |job| {
                f32::from(job.progress.load(Ordering::Relaxed) as u16) / 1_000.0
            });
            let job_label = self
                .export_job
                .as_ref()
                .map_or(String::new(), |job| job.label.clone());
            egui::Window::new("Export Audio")
                .collapsible(false)
                .resizable(false)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label("Output file");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.export_path)
                            .desired_width(460.0)
                            .hint_text("song.wav"),
                    );
                    egui::ComboBox::from_label("Format")
                        .selected_text(self.export_format.label())
                        .show_ui(ui, |ui| {
                            for format in ExportFormat::ALL {
                                ui.selectable_value(
                                    &mut self.export_format,
                                    format,
                                    format.label(),
                                );
                            }
                        });
                    if self.export_job.is_some() {
                        ui.add(
                            egui::ProgressBar::new(job_progress.clamp(0.0, 1.0))
                                .show_percentage()
                                .animate(true),
                        );
                        ui.label(&job_label);
                    } else {
                        ui.horizontal(|ui| {
                            if ui.button("Render").clicked() {
                                self.start_export();
                            }
                            if ui.button("Close").clicked() {
                                self.export_dialog = false;
                            }
                        });
                    }
                });
            if !open {
                self.export_dialog = false;
            }
        }
        if self.stems_dialog {
            let mut open = true;
            let job_progress = self.stem_job.as_ref().map_or(0.0, |job| {
                f32::from(job.progress.load(Ordering::Relaxed) as u16) / 1_000.0
            });
            let job_label = self
                .stem_job
                .as_ref()
                .map_or(String::new(), |job| job.label.clone());
            egui::Window::new("Export Stems")
                .collapsible(false)
                .resizable(false)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label("Output folder");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.stems_path)
                            .desired_width(460.0)
                            .hint_text("stems"),
                    );
                    ui.label("One 24-bit WAV per track, plus Master.wav.");
                    if self.stem_job.is_some() {
                        ui.add(
                            egui::ProgressBar::new(job_progress.clamp(0.0, 1.0))
                                .show_percentage()
                                .animate(true),
                        );
                        ui.label(&job_label);
                    } else {
                        ui.horizontal(|ui| {
                            if ui.button("Render").clicked() {
                                self.start_stem_export();
                            }
                            if ui.button("Close").clicked() {
                                self.stems_dialog = false;
                            }
                        });
                    }
                });
            if !open {
                self.stems_dialog = false;
            }
        }
    }

    /// Save the editor project to `save_path`.
    fn save_project(&mut self) {
        self.capture_plugin_states();
        let path = self.save_path.clone();
        match self.project.save(&path) {
            Ok(()) => self.status = format!("Saved {path}"),
            Err(error) => self.status = format!("Save failed: {error}"),
        }
    }

    /// Select one note by index.
    pub fn select_note(&mut self, index: usize) {
        let Some(note) = self.editor.notes().get(index) else {
            return;
        };
        let note = note.clone();
        let rect = self.view.note_rect(&note);
        let hit = ModelRect::new(rect.x + 1.0, rect.y + 1.0, 1.0, 1.0);
        self.editor.select_in_rect(&self.view, hit);
    }

    fn selected_count(&self) -> usize {
        self.editor.selection().len()
    }

    fn refresh_velocity(&mut self) {
        self.velocity.capture(self.editor.notes());
    }

    /// Fill the piano roll from one project pattern.
    fn load_pattern_into_editor(&mut self, id: u32) {
        let Some(pattern) = self.project.bank().get(id).cloned() else {
            self.status = format!("Pattern {id} is missing");
            return;
        };
        let mut editor = NoteEditor::new();
        for note in pattern.notes.iter() {
            let _ = editor.add_note(note.clone());
        }
        self.editor = editor;
        self.pattern_id = Some(id);
        self.refresh_velocity();
    }

    /// Write the piano-roll notes back into the selected pattern.
    fn sync_editor_to_pattern(&mut self) {
        let Some(id) = self.pattern_id else {
            return;
        };
        let notes: Vec<Note> = self.editor.notes().iter().cloned().collect();
        let Some(pattern) = self.project.bank_mut().get_mut(id) else {
            return;
        };
        pattern.clear_notes();
        for note in notes {
            let _ = pattern.notes.add(note);
        }
        self.sync_editor_project();
    }

    /// Replace the active session's timeline clips from the editor project.
    pub fn sync_audio_clips(&mut self) {
        let specs = self.project.audio_clip_specs();
        if let Some(window) = self.project_windows.active_mut() {
            window.set_project(self.project.clone());
            if let Err(error) = window.session_mut().replace_audio_clips(specs.clone()) {
                self.status = error.to_string();
            }
        }
        if let Some(audio) = &self.audio {
            if let Err(error) = audio.replace_audio_clips(specs) {
                self.status = error;
            }
        }
    }

    /// Write the drawn automation curve into the project and live session.
    pub fn sync_automation(&mut self) {
        let clip = self.automation.clip().clone();
        if let Some(existing) = self.project.automation_mut(clip.id) {
            *existing = clip;
        } else {
            let _ = self.project.add_automation(clip);
        }
        let track_ids: Vec<u32> = self.project.tracks().iter().map(|track| track.id).collect();
        let automations = self.project.automation_clips().to_vec();
        if let Some(window) = self.project_windows.active_mut() {
            window.set_project(self.project.clone());
            if let Err(error) = window
                .session_mut()
                .set_automation(track_ids.clone(), automations.clone())
            {
                self.status = error.to_string();
            }
        }
        if let Some(audio) = &self.audio {
            if let Err(error) = audio.set_automation(track_ids, automations) {
                self.status = error;
            }
        }
    }

    /// Make the editor project the active window's project and reload the
    /// live session schedule. A running loop reschedules from the current
    /// playhead, so an edit is audible in the current pass; a stopped session
    /// rebuilds its queue immediately.
    pub fn sync_editor_project(&mut self) {
        let bank = self.project.bank().clone();
        let arrangement = self.project.arrangement().clone();
        if let Some(window) = self.project_windows.active_mut() {
            window.set_project(self.project.clone());
            if let Err(error) = window.session_mut().reload_timeline(&bank, &arrangement) {
                self.status = error.to_string();
            }
        }
        if let Some(audio) = &self.audio {
            if let Err(error) = audio.reload_timeline(&bank, &arrangement) {
                self.status = error;
            }
        }
    }

    /// Add a note at the first visible tick on key 60.
    fn add_note(&mut self) {
        self.add_note_at(self.view.scroll_tick, 60);
    }

    /// Add one note at a snapped tick and key. The piano roll calls this for a
    /// click on empty grid space.
    fn add_note_at(&mut self, tick: Tick, key: u8) -> bool {
        let tick = (tick.max(0) / TICKS_PER_STEP) * TICKS_PER_STEP;
        let note = match Note::new(key.min(127), tick, TICKS_PER_STEP) {
            Ok(note) => note,
            Err(error) => {
                self.status = error.to_string();
                return false;
            }
        };
        let before = self.snapshot();
        match self.editor.add_note(note) {
            Ok(index) => {
                self.history.commit("Add note", before);
                self.select_note(index);
                self.sync_editor_to_pattern();
                self.refresh_velocity();
                self.status = format!("Added note {} at tick {tick}", key);
                true
            }
            Err(error) => {
                self.status = error.to_string();
                false
            }
        }
    }

    fn delete_selected(&mut self) {
        if self.selected_count() > 0 {
            self.commit("Delete notes");
        }
        let removed = self.editor.delete_selected();
        self.sync_editor_to_pattern();
        self.status = format!("Deleted {removed} note(s)");
        self.refresh_velocity();
    }

    fn duplicate_selected(&mut self) {
        if self.selected_count() > 0 {
            self.commit("Duplicate notes");
        }
        let added = self.editor.duplicate_selected(24, 0);
        self.sync_editor_to_pattern();
        self.status = format!("Duplicated {added} note(s)");
        self.refresh_velocity();
    }

    fn transpose_selected(&mut self) {
        if self.selected_count() > 0 {
            self.commit("Transpose notes");
        }
        let moved = self.editor.transpose(12);
        self.sync_editor_to_pattern();
        self.status = format!("Transposed {moved} note(s) up an octave");
        self.refresh_velocity();
    }

    fn resize_selected(&mut self) {
        if self.selected_count() > 0 {
            self.commit("Resize notes");
        }
        let changed = self.editor.resize_selected(12);
        self.sync_editor_to_pattern();
        self.status = format!("Resized {changed} note(s) by one sixteenth");
        self.refresh_velocity();
    }

    fn move_selected(&mut self) {
        if self.selected_count() > 0 {
            self.commit("Move notes");
        }
        let moved = self.editor.move_selected(24, 0);
        self.sync_editor_to_pattern();
        self.status = format!("Moved {moved} note(s) one sixteenth");
        self.refresh_velocity();
    }

    /// Drag handling for a note under the pointer. The drag is applied on
    /// release so the model sees one edit, not one edit per frame.
    fn begin_drag(&mut self, pointer: Pos2, origin: Pos2) {
        let local: Vec2 = pointer - origin;
        let Some(index) = self.editor.hit_test(&self.view, local.x, local.y) else {
            self.drag = None;
            return;
        };
        if let Some(note) = self.editor.notes().get(index) {
            let rect = self.view.note_rect(note);
            self.drag = Some(DragState {
                kind: if local.x >= rect.x + rect.width - 6.0 {
                    DragKind::Resize
                } else {
                    DragKind::Move
                },
                start: local,
            });
            self.select_note(index);
            self.status = format!(
                "{} note {}",
                if self.drag.is_some_and(|drag| drag.kind == DragKind::Resize) {
                    "Resizing"
                } else {
                    "Moving"
                },
                index + 1
            );
        }
    }

    fn finish_drag(&mut self, pointer: Option<Pos2>, origin: Pos2) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        let Some(pointer) = pointer else {
            return;
        };
        let local: Vec2 = pointer - origin;
        let dx = local.x - drag.start.x;
        let dy = local.y - drag.start.y;
        let dtick = (dx / self.view.tick_width.max(1.0)).round() as Tick;
        let dkey = -(dy / self.view.row_height.max(1.0)).round() as i32;
        if dtick == 0 && dkey == 0 {
            return;
        }
        match drag.kind {
            DragKind::Move => {
                self.commit("Move notes");
                let moved = self.editor.move_selected(dtick, dkey);
                self.status = format!("Moved {moved} note(s)");
            }
            DragKind::Resize => {
                self.commit("Resize notes");
                let changed = self.editor.resize_selected(dtick);
                self.status = format!("Resized {changed} note(s)");
            }
        }
        self.sync_editor_to_pattern();
        self.refresh_velocity();
    }

    fn velocity_input(&mut self, local: Vec2, width: f32, height: f32) {
        let notes = self.editor.notes();
        let mut best: Option<(usize, f32)> = None;
        for (index, note) in notes.iter().enumerate() {
            let x = self.view.tick_x(note.start);
            if x < 0.0 || x > width {
                continue;
            }
            let distance = (x - local.x).abs();
            if best.is_none_or(|(_, known)| distance < known) {
                best = Some((index, distance));
            }
        }
        let Some((index, distance)) = best else {
            return;
        };
        if distance > 12.0 {
            return;
        }
        let value = ((1.0 - (local.y / height.clamp(1.0, f32::MAX))).clamp(0.0, 1.0) * 127.0)
            .round()
            .clamp(1.0, 127.0) as u8;
        self.select_note(index);
        if self.editor.set_selected_velocity(value).is_ok() {
            self.sync_editor_to_pattern();
            self.refresh_velocity();
            self.status = format!("Velocity {value}");
        }
    }

    fn cc_input(&mut self, local: Vec2, _width: f32, height: f32) {
        let tick = self.view.tick_at(local.x.max(0.0)).max(0);
        let value =
            ((1.0 - (local.y / height.clamp(1.0, f32::MAX))).clamp(0.0, 1.0) * 127.0).round() as u8;
        if self.cc.add(tick, value).is_ok() {
            self.status = format!("CC {} = {value} at tick {tick}", self.cc.controller());
        }
    }

    /// Keep every window transport alive. The in-memory session drives the
    /// playhead and window state; the real device meters come from LiveAudio.
    fn advance_window_transports(&mut self) {
        let ids: Vec<u64> = self
            .project_windows
            .list()
            .into_iter()
            .map(|info| info.id)
            .collect();
        let active = self.project_windows.active_id();
        for id in ids {
            let _ = self.project_windows.render(id, &mut self.window_block);
            if active == Some(id) {
                if let Some(window) = self.project_windows.window(id) {
                    let (peak, rms) = window.session().master_meter();
                    self.master_peak = peak;
                    self.master_rms = rms;
                }
            }
        }
        if let Some(audio) = &self.audio {
            let (peak, rms) = audio.master_meter();
            self.master_peak = peak;
            self.master_rms = rms;
        }
    }

    /// Make the visible editor follow a project window. The old device stream
    /// is closed; the next Play rebuilds from this project.
    fn follow_project_window(&mut self, id: u64) {
        self.audio = None;
        if let Some(project) = self
            .project_windows
            .window(id)
            .map(|window| window.project().clone())
        {
            self.project = project;
        }
        self.selected_track = 0;
        let pattern = self
            .project
            .bank()
            .patterns()
            .first()
            .map(|pattern| pattern.id);
        match pattern {
            Some(pattern) => self.load_pattern_into_editor(pattern),
            None => {
                self.pattern_id = None;
                self.editor = NoteEditor::new();
                self.refresh_velocity();
            }
        }
    }

    fn window_menu(&mut self, ui: &mut egui::Ui) {
        let windows = self.project_windows.list();
        let active = self.project_windows.active_id();
        ui.menu_button("Window", |ui| {
            if windows.is_empty() {
                ui.label("No open project");
            }
            for info in &windows {
                let suffix = if info.playing { "playing" } else { "stopped" };
                if ui
                    .selectable_label(active == Some(info.id), format!("{} ({suffix})", info.name))
                    .clicked()
                {
                    let _ = self.project_windows.activate(info.id);
                    self.follow_project_window(info.id);
                    self.status = format!("Activated window {}", info.name);
                    ui.close_menu();
                }
            }
            ui.separator();
            if ui.button("New project window").clicked() {
                let name = format!("Project {}", self.project_windows.len() + 1);
                match self.project_windows.open_empty(&name, 120.0) {
                    Ok(id) => {
                        self.follow_project_window(id);
                        self.status = format!("Opened {name} (window {id})");
                    }
                    Err(error) => self.status = error.to_string(),
                }
                ui.close_menu();
            }
        });
        if let Some(info) = active.and_then(|id| windows.iter().find(|info| info.id == id)) {
            ui.label(format!("Project: {}", info.name));
            if ui.button("Play").clicked() {
                if let Err(error) = self.project_windows.play(info.id) {
                    self.status = error.to_string();
                }
            }
            if ui.button("Stop").clicked() {
                if let Err(error) = self.project_windows.stop(info.id) {
                    self.status = error.to_string();
                }
            }
        }
    }

    /// Open the real output stream and start the visible project. A stopped
    /// session is rebuilt from the project so every edit reaches the device.
    fn start_audio(&mut self, record: bool) {
        if !self.audio_enabled {
            let _ = record;
            self.status = "Test mode: live audio is covered by the device smoke test".to_string();
            return;
        }
        self.start_audio_live(record);
    }

    /// Build the real output session. Unit tests disable this wrapper so they
    /// do not open a device; the audio module has its own device test.
    fn start_audio_live(&mut self, record: bool) {
        self.capture_plugin_states();
        self.audio = None;
        match LiveAudio::open(&self.project) {
            Ok(audio) => {
                if record {
                    audio.record();
                } else {
                    audio.play();
                }
                let config = audio.config();
                self.status = format!(
                    "{} at {} Hz, {} channel(s)",
                    if record { "Recording" } else { "Playing" },
                    config.sample_rate,
                    config.channels
                );
                self.audio = Some(audio);
            }
            Err(error) => {
                self.status =
                    format!("Audio device unavailable: {error}. Playback is visual only.");
            }
        }
    }

    /// Start the active project window's session. The visible editor project
    /// replaces the window project first, so Play hears what the panels show.
    fn play_active(&mut self) {
        let Some(id) = self.project_windows.active_id() else {
            self.status = "No project window is open".to_string();
            return;
        };
        let paused = self
            .project_windows
            .active()
            .is_some_and(|window| window.is_paused());
        if !paused {
            if let Err(error) = self
                .project_windows
                .replace_project(id, self.project.clone())
            {
                self.status = error.to_string();
                return;
            }
            if let Err(error) = self.project_windows.play(id) {
                self.status = error.to_string();
                return;
            }
            self.start_audio(false);
        } else {
            if let Err(error) = self.project_windows.play(id) {
                self.status = error.to_string();
                return;
            }
            match &self.audio {
                Some(audio) => {
                    audio.play();
                    self.status = "Playing".to_string();
                }
                None => self.start_audio(false),
            }
        }
    }

    /// Hold the active project window's playhead where it is.
    fn pause_active(&mut self) {
        let Some(id) = self.project_windows.active_id() else {
            self.status = "No project window is open".to_string();
            return;
        };
        match self.project_windows.pause(id) {
            Ok(()) => {
                if let Some(audio) = &self.audio {
                    audio.pause();
                }
                self.status = "Paused".to_string();
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    /// Stop the active project window's session.
    fn stop_active(&mut self) {
        let Some(id) = self.project_windows.active_id() else {
            self.status = "No project window is open".to_string();
            return;
        };
        match self.project_windows.stop(id) {
            Ok(()) => {
                if let Some(audio) = &self.audio {
                    audio.stop();
                }
                self.status = "Stopped".to_string();
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    /// Record into the active project window's session.
    fn record_active(&mut self) {
        let Some(id) = self.project_windows.active_id() else {
            self.status = "No project window is open".to_string();
            return;
        };
        if let Err(error) = self
            .project_windows
            .replace_project(id, self.project.clone())
        {
            self.status = error.to_string();
            return;
        }
        match self.project_windows.record(id) {
            Ok(()) => self.start_audio(true),
            Err(error) => self.status = error.to_string(),
        }
    }

    /// Playhead of the active project window, from the real audio clock when
    /// a device is open.
    fn active_position(&self) -> Tick {
        let paused = self
            .project_windows
            .active()
            .is_some_and(|window| window.is_paused());
        if !paused {
            if let Some(audio) = &self.audio {
                let position = audio.position_tick();
                if position > 0 {
                    return position;
                }
            }
        }
        self.project_windows
            .active()
            .map_or(0, |window| window.info().position_tick)
    }

    /// Apply the dark theme and the saved accent color.
    fn apply_theme(&self, ctx: &egui::Context) {
        let mut visuals = egui::Visuals::dark();
        let [red, green, blue] = self.settings.accent;
        let accent = Color32::from_rgb(red, green, blue);
        visuals.selection.bg_fill = accent;
        visuals.selection.stroke = Stroke::new(1.0_f32, accent);
        visuals.hyperlink_color = accent;
        visuals.widgets.hovered.bg_fill = Color32::from_rgba_unmultiplied(red, green, blue, 90);
        visuals.widgets.active.bg_fill = Color32::from_rgba_unmultiplied(red, green, blue, 128);
        ctx.set_visuals(visuals);
    }

    /// Copy the live panel flags into the saved settings.
    fn sync_settings(&mut self) {
        self.settings.show_browser = self.show_browser;
        self.settings.show_inspector = self.show_inspector;
        self.settings.show_status = self.show_status;
    }

    /// Copy the live panel flags into the saved settings and write the file.
    fn save_settings(&mut self) {
        self.sync_settings();
        if let Err(error) = self.settings.save() {
            self.status = format!("Cannot save settings: {error}");
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Play").clicked() {
                self.play_active();
            }
            if ui.button("Stop").clicked() {
                self.stop_active();
            }
            if ui.button("Record").clicked() {
                self.record_active();
            }
            ui.separator();
            let bpm = self
                .project
                .tempo()
                .points()
                .first()
                .map_or(120.0, |point| point.bpm);
            ui.label(format!("{bpm:.1} BPM"));
            ui.separator();
            ui.label(format!("Tick {}", self.active_position()));
            ui.separator();
            ui.label(format!("{} track(s)", self.project.tracks().len()));
        });
        ui.horizontal(|ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Import FLP...").clicked() {
                    self.flp_dialog = true;
                    ui.close_menu();
                }
                if ui.button("Export Audio...").clicked() {
                    self.export_dialog = true;
                    ui.close_menu();
                }
                if ui.button("Export Stems...").clicked() {
                    self.stems_dialog = true;
                    ui.close_menu();
                }
                if ui.button("Save project").clicked() {
                    self.save_project();
                    ui.close_menu();
                }
            });
            self.window_menu(ui);
            ui.menu_button("View", |ui| {
                let mut changed = false;
                if ui.checkbox(&mut self.show_browser, "Browser").changed() {
                    changed = true;
                }
                if ui.checkbox(&mut self.show_inspector, "Inspector").changed() {
                    changed = true;
                }
                if ui.checkbox(&mut self.show_status, "Status bar").changed() {
                    changed = true;
                }
                if changed {
                    self.save_settings();
                }
            });
            ui.menu_button("Theme", |ui| {
                ui.label("Accent color");
                let mut accent = self.settings.accent;
                if ui.color_edit_button_srgb(&mut accent).changed() {
                    self.settings.accent = accent;
                    self.save_settings();
                }
                if ui.button("Reset dark theme").clicked() {
                    self.settings.accent = UiSettings::default().accent;
                    self.save_settings();
                    ui.close_menu();
                }
            });
            ui.separator();
            if ui
                .add_enabled(self.can_undo(), egui::Button::new("Undo"))
                .clicked()
            {
                self.undo();
            }
            if ui
                .add_enabled(self.can_redo(), egui::Button::new("Redo"))
                .clicked()
            {
                self.redo();
            }
            ui.separator();
            if ui
                .selectable_label(self.tab == EditorTab::PianoRoll, "Piano roll")
                .clicked()
            {
                self.tab = EditorTab::PianoRoll;
            }
            if ui
                .selectable_label(self.tab == EditorTab::Steps, "Step sequencer")
                .clicked()
            {
                self.tab = EditorTab::Steps;
            }
            if ui
                .selectable_label(self.tab == EditorTab::Automation, "Automation")
                .clicked()
            {
                self.tab = EditorTab::Automation;
            }
            if ui
                .selectable_label(self.tab == EditorTab::Samples, "Samples")
                .clicked()
            {
                self.tab = EditorTab::Samples;
            }
            if ui
                .selectable_label(self.tab == EditorTab::Rack, "Channel rack")
                .clicked()
            {
                self.tab = EditorTab::Rack;
            }
            if ui
                .selectable_label(self.tab == EditorTab::Playlist, "Playlist")
                .clicked()
            {
                self.tab = EditorTab::Playlist;
            }
            if ui
                .selectable_label(self.tab == EditorTab::Mixer, "Mixer")
                .clicked()
            {
                self.tab = EditorTab::Mixer;
            }
            if ui
                .selectable_label(self.tab == EditorTab::Plugins, "Plugins")
                .clicked()
            {
                self.tab = EditorTab::Plugins;
            }
            ui.separator();
            if ui.button("Add").clicked() {
                self.add_note();
            }
            if ui.button("Delete").clicked() {
                self.delete_selected();
            }
            if ui.button("Duplicate").clicked() {
                self.duplicate_selected();
            }
            if ui.button("Move +1/16").clicked() {
                self.move_selected();
            }
            if ui.button("Resize +1/16").clicked() {
                self.resize_selected();
            }
            if ui.button("Transpose +12").clicked() {
                self.transpose_selected();
            }
        });
        ui.horizontal(|ui| {
            ui.label(format!(
                "{} note(s), {} selected",
                self.editor.notes().len(),
                self.selected_count()
            ));
            ui.separator();
            ui.label(&self.status);
        });
    }

    /// Left panel: audio files and the plugin list.
    fn browser_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Browser");
        ui.label("Audio files");
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.folder_input).desired_width(150.0));
            if ui.button("Scan").clicked() {
                match SampleBrowser::new(&self.folder_input) {
                    Ok(browser) => {
                        let count = browser.entries().len();
                        self.browser = browser;
                        self.selected_sample = None;
                        self.browser_status = format!("{count} audio file(s)");
                    }
                    Err(error) => self.browser_status = error.to_string(),
                }
            }
        });
        let entries = self.browser.entries().to_vec();
        egui::ScrollArea::vertical()
            .id_source("browser-files")
            .max_height(220.0)
            .show(ui, |ui| {
                if entries.is_empty() {
                    ui.label("No WAV, FLAC or MP3 files.");
                }
                for (index, entry) in entries.iter().enumerate() {
                    if ui
                        .selectable_label(self.selected_sample == Some(index), &entry.name)
                        .clicked()
                    {
                        self.selected_sample = Some(index);
                        self.audition(index);
                    }
                }
            });
        ui.separator();
        ui.label("Plugins");
        let plugin_count = self.plugins.len();
        ui.horizontal(|ui| {
            ui.label(format!("{plugin_count} scanned"));
            if ui.button("Scan").clicked() {
                self.scan_plugins();
            }
        });
        let plugins = self.plugins.clone();
        if plugins.is_empty() {
            ui.label("None scanned yet.");
        } else {
            egui::ScrollArea::vertical()
                .id_source("browser-plugins")
                .max_height(150.0)
                .show(ui, |ui| {
                    for (index, plugin) in plugins.iter().enumerate() {
                        if ui
                            .selectable_label(false, format!("{} ({:?})", plugin.name, plugin.kind))
                            .clicked()
                        {
                            self.load_plugin(index);
                        }
                    }
                });
        }
        if ui.button("Open plugin browser").clicked() {
            self.tab = EditorTab::Plugins;
        }
        ui.separator();
        ui.label(&self.browser_status);
    }

    /// Right panel: the selected track and the project summary.
    fn inspector_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Inspector");
        ui.label(format!("Project: {}", self.project.name()));
        ui.label(format!("{} track(s)", self.project.tracks().len()));
        ui.separator();
        ui.label("Tracks");
        let tracks: Vec<(usize, String)> = self
            .project
            .tracks()
            .iter()
            .enumerate()
            .map(|(index, track)| (index, track.name.clone()))
            .collect();
        for (index, name) in tracks {
            if ui
                .selectable_label(self.selected_track == index, name)
                .clicked()
            {
                self.selected_track = index;
            }
        }
        ui.separator();
        if let Some(track) = self.project.tracks().get(self.selected_track) {
            ui.label(format!("Gain {:.1} dB", track.gain_db));
            ui.label(format!("Pan {}", track.pan));
            ui.label(if track.mute {
                "Muted"
            } else if track.solo {
                "Solo"
            } else {
                "Audible"
            });
            ui.label(format!("Instrument: {}", track.instrument));
        }
    }

    /// Set one track's fader, pan, mute and solo in the project and the
    /// active window's session.
    fn set_track_mixer(&mut self, index: usize, gain_db: f32, pan: i8, mute: bool, solo: bool) {
        let Some(track) = self.project.track_mut(index) else {
            return;
        };
        track.gain_db = gain_db.clamp(-96.0, 24.0);
        track.pan = pan.clamp(-64, 64);
        track.mute = mute;
        track.solo = solo;
        let settings = rustdaw_project::TrackStripSettings {
            gain_db: track.gain_db,
            pan: track.pan,
            mute,
            solo,
        };
        if let Some(window) = self.project_windows.active_mut() {
            if let Some(track) = window.project_mut().track_mut(index) {
                track.gain_db = settings.gain_db;
                track.pan = settings.pan;
                track.mute = settings.mute;
                track.solo = settings.solo;
            }
            if let Err(error) = window.session_mut().set_track_strip(index as u32, settings) {
                self.status = error.to_string();
            }
        }
        if let Some(audio) = &self.audio {
            if let Err(error) = audio.set_track_strip(index as u32, settings) {
                self.status = error;
            }
        }
    }

    /// Set one send level on a track's mixer strip.
    fn set_send(&mut self, track_index: usize, bus: usize, value: f32) {
        let Some(track_id) = self.project.tracks().get(track_index).map(|track| track.id) else {
            return;
        };
        let value = value.clamp(0.0, 1.0);
        let channels = &mut self.project.mixer_mut().channels;
        if let Some(channel) = channels
            .iter_mut()
            .find(|channel| channel.track == track_id)
        {
            channel.sends[bus] = value;
        } else {
            let mut sends = [0.0_f32; 5];
            sends[bus] = value;
            channels.push(rustdaw_project::MixerChannelData {
                track: track_id,
                sends,
            });
        }
        if let Some(window) = self.project_windows.active_mut() {
            if let Err(error) = window
                .session_mut()
                .set_send_level(track_index as u32, bus, value)
            {
                self.status = error.to_string();
            }
        }
        if let Some(audio) = &self.audio {
            if let Err(error) = audio.set_send_level(track_index as u32, bus, value) {
                self.status = error;
            }
        }
    }

    /// Set the project master gain.
    fn set_master_gain(&mut self, gain_db: f32) {
        let gain_db = gain_db.clamp(-96.0, 12.0);
        self.project.mixer_mut().master.gain_db = gain_db;
        if let Some(window) = self.project_windows.active_mut() {
            window.project_mut().mixer_mut().master.gain_db = gain_db;
            if let Err(error) = window.session_mut().set_master_gain_db(gain_db) {
                self.status = error.to_string();
            }
        }
        if let Some(audio) = &self.audio {
            if let Err(error) = audio.set_master_gain(gain_db) {
                self.status = error;
            }
        }
    }

    /// Set the project master limiter.
    fn set_master_limiter(&mut self, enabled: bool) {
        self.project.mixer_mut().master.limiter_enabled = enabled;
        let ceiling = self.project.mixer().master.limiter_ceiling_db;
        if let Some(window) = self.project_windows.active_mut() {
            window.project_mut().mixer_mut().master.limiter_enabled = enabled;
            if let Err(error) = window.session_mut().set_master_limiter(enabled, ceiling) {
                self.status = error.to_string();
            }
        }
        if let Some(audio) = &self.audio {
            if let Err(error) = audio.set_master_limiter(enabled, ceiling) {
                self.status = error;
            }
        }
    }

    /// Set the master limiter ceiling in dB.
    fn set_master_limiter_ceiling(&mut self, ceiling_db: f32) {
        let ceiling_db = ceiling_db.clamp(-30.0, 0.0);
        self.project.mixer_mut().master.limiter_ceiling_db = ceiling_db;
        let enabled = self.project.mixer().master.limiter_enabled;
        if let Some(window) = self.project_windows.active_mut() {
            window.project_mut().mixer_mut().master.limiter_ceiling_db = ceiling_db;
            if let Err(error) = window.session_mut().set_master_limiter(enabled, ceiling_db) {
                self.status = error.to_string();
            }
        }
        if let Some(audio) = &self.audio {
            if let Err(error) = audio.set_master_limiter(enabled, ceiling_db) {
                self.status = error;
            }
        }
    }

    /// Scan the plugin folder for VST3 and CLAP modules.
    fn scan_plugins(&mut self) {
        let root = self.plugin_root.trim().to_string();
        if root.is_empty() {
            self.plugin_status = "Choose a plugin folder first".to_string();
            return;
        }
        let path = std::path::Path::new(&root);
        let cache =
            rustdaw_plugins::default_cache_path().unwrap_or_else(|| path.join("plugin-cache.json"));
        let result =
            rustdaw_plugins::scan_dir_cached(path, rustdaw_plugins::ScanOptions::default(), &cache)
                .map(|scan| scan.plugins)
                .or_else(|_| {
                    rustdaw_plugins::scan_dir(path, rustdaw_plugins::ScanOptions::default())
                });
        match result {
            Ok(plugins) => {
                let count = plugins.len();
                self.plugins = plugins;
                self.plugin_status = format!("{count} plugin(s) in {root}");
            }
            Err(error) => {
                self.plugins.clear();
                self.plugin_status = error.to_string();
            }
        }
    }

    /// Load one scanned plugin on the selected track's first free insert.
    fn load_plugin(&mut self, index: usize) {
        let Some(plugin) = self.plugins.get(index).cloned() else {
            return;
        };
        let Some(track) = self
            .project
            .tracks()
            .get(self.selected_track)
            .map(|track| track.id)
        else {
            self.status = "Select a track first".to_string();
            return;
        };
        let id = self
            .project
            .plugins()
            .iter()
            .map(|plugin| plugin.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        if plugin.kind == rustdaw_plugins::PluginKind::Vst3
            && Self::is_vst3_instrument(&plugin.path)
        {
            self.load_instrument_plugin(plugin, track, id);
            return;
        }
        let slot = (0..8_u8)
            .find(|slot| {
                !self
                    .project
                    .plugins()
                    .iter()
                    .any(|known| known.track == Some(track) && known.insert == Some(*slot))
            })
            .unwrap_or(0);
        let reference = rustdaw_project::PluginReferenceData {
            id,
            name: plugin.name.clone(),
            kind: format!("{:?}", plugin.kind).to_lowercase(),
            path: plugin.path.display().to_string(),
            track: Some(track),
            insert: Some(slot),
            state: Vec::new(),
        };
        let before = self.snapshot();
        match self.project.add_plugin(reference.clone()) {
            Ok(()) => {
                self.history.commit("Load plugin", before);
                let mut live = false;
                if let Some(window) = self.project_windows.active_mut() {
                    window.set_project(self.project.clone());
                    match window
                        .session_mut()
                        .add_project_plugin(self.selected_track as u32, &reference)
                    {
                        Ok(_) => live = true,
                        Err(error) => self.status = error.to_string(),
                    }
                }
                if let Some(audio) = &self.audio {
                    match audio.add_plugin(self.selected_track as u32, &reference) {
                        Ok(()) => live = true,
                        Err(error) => self.status = error,
                    }
                }
                self.status = format!(
                    "Loaded {} on track {} insert {}{}",
                    plugin.name,
                    track + 1,
                    slot + 1,
                    if live { " live" } else { " into the project" }
                );
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    /// Load a VST3 as the track's instrument. The live session is rebuilt on
    /// the next Play, so the new instrument receives every sequencer note.
    fn load_instrument_plugin(&mut self, plugin: rustdaw_plugins::PluginInfo, track: u32, id: u64) {
        let before = self.snapshot();
        let previous: Vec<u64> = self
            .project
            .plugins()
            .iter()
            .filter(|known| known.track == Some(track) && known.insert.is_none())
            .map(|known| known.id)
            .collect();
        for old in previous {
            self.project.remove_plugin(old);
        }
        let reference = rustdaw_project::PluginReferenceData {
            id,
            name: plugin.name.clone(),
            kind: "vst3".to_string(),
            path: plugin.path.display().to_string(),
            track: Some(track),
            insert: None,
            state: Vec::new(),
        };
        if let Err(error) = self.project.add_plugin(reference) {
            self.status = error.to_string();
            return;
        }
        if let Some(saved) = self.project.track_mut(self.selected_track) {
            saved.instrument = plugin.name.clone();
        }
        self.history.commit("Load instrument", before);
        self.audio = None;
        if let Some(window) = self.project_windows.active_mut() {
            window.set_project(self.project.clone());
        }
        self.status = format!(
            "Loaded instrument {} on track {}. Press Play to rebuild the audio session.",
            plugin.name,
            self.selected_track + 1
        );
    }

    /// True when a VST3 module has an instrument class. The check loads the
    /// plugin briefly; the real instance is built by the playback session.
    fn is_vst3_instrument(path: &std::path::Path) -> bool {
        rustdaw_plugins::Vst3Instance::load_with(path, 48_000.0, 512)
            .map(|instance| instance.is_instrument())
            .unwrap_or(false)
    }

    /// Remove every hosted insert from the selected track without stopping.
    fn remove_track_plugins(&mut self) {
        let Some(track_index) = self
            .project
            .tracks()
            .get(self.selected_track)
            .map(|_| self.selected_track)
        else {
            self.status = "Select a track first".to_string();
            return;
        };
        let Some(track_id) = self.project.tracks().get(track_index).map(|track| track.id) else {
            return;
        };
        let ids: Vec<u64> = self
            .project
            .plugins()
            .iter()
            .filter(|plugin| plugin.track == Some(track_id))
            .map(|plugin| plugin.id)
            .collect();
        if ids.is_empty() {
            self.status = format!("Track {} has no inserts", track_index + 1);
            return;
        }
        let before = self.snapshot();
        for id in ids {
            self.project.remove_plugin(id);
        }
        self.history.commit("Remove inserts", before);
        if let Some(window) = self.project_windows.active_mut() {
            window.set_project(self.project.clone());
            while window.session_mut().remove_insert(track_index as u32, 0) {}
        }
        if let Some(audio) = &self.audio {
            audio.clear_inserts(track_index as u32);
        }
        self.status = format!("Removed inserts from track {}", track_index + 1);
    }

    /// Remove the highest hosted insert on the selected track without stopping.
    fn remove_last_insert(&mut self) {
        let Some(track_index) = self
            .project
            .tracks()
            .get(self.selected_track)
            .map(|_| self.selected_track)
        else {
            self.status = "Select a track first".to_string();
            return;
        };
        let Some(track_id) = self.project.tracks().get(track_index).map(|track| track.id) else {
            return;
        };
        let Some(plugin) = self
            .project
            .plugins()
            .iter()
            .filter(|plugin| plugin.track == Some(track_id))
            .max_by_key(|plugin| plugin.insert.unwrap_or(0))
            .map(|plugin| (plugin.id, plugin.insert.unwrap_or(0)))
        else {
            self.status = format!("Track {} has no inserts", track_index + 1);
            return;
        };
        let before = self.snapshot();
        self.project.remove_plugin(plugin.0);
        self.history.commit("Remove insert", before);
        if let Some(window) = self.project_windows.active_mut() {
            window.set_project(self.project.clone());
            window
                .session_mut()
                .remove_insert(track_index as u32, usize::from(plugin.1));
        }
        if let Some(audio) = &self.audio {
            audio.remove_insert(track_index as u32, usize::from(plugin.1));
        }
        self.status = format!(
            "Removed insert {} on track {}",
            plugin.1 + 1,
            track_index + 1
        );
    }

    /// Plugin scanner page.
    fn plugin_browser(&mut self, ui: &mut egui::Ui) {
        ui.heading("Plugins");
        ui.horizontal(|ui| {
            ui.label("Scan folder");
            ui.add(egui::TextEdit::singleline(&mut self.plugin_root).desired_width(420.0));
            if ui.button("Scan").clicked() {
                self.scan_plugins();
            }
        });
        ui.label(&self.plugin_status);
        ui.horizontal(|ui| {
            ui.label(format!(
                "Load target: track {} ({})",
                self.selected_track + 1,
                self.project
                    .tracks()
                    .get(self.selected_track)
                    .map_or("none", |track| track.name.as_str())
            ));
            if ui.button("Remove last insert").clicked() {
                self.remove_last_insert();
            }
            if ui.button("Remove track inserts").clicked() {
                self.remove_track_plugins();
            }
        });
        ui.separator();
        let plugins = self.plugins.clone();
        egui::ScrollArea::vertical().show(ui, |ui| {
            if plugins.is_empty() {
                ui.label("No plugin scanned yet.");
            }
            for (index, plugin) in plugins.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.selectable_label(false, &plugin.name).clicked() {
                        self.load_plugin(index);
                    }
                    ui.label(format!("{:?}", plugin.kind));
                    ui.label(plugin.path.display().to_string());
                });
            }
        });
    }

    /// Draw one peak and RMS meter.
    fn meter_bar(ui: &mut egui::Ui, peak: f32, rms: f32) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(20.0, 92.0), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, 2.0, Color32::from_rgb(24, 28, 36));
        let peak_height = rect.height() * peak.clamp(0.0, 1.0);
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(rect.left(), rect.bottom() - peak_height),
                Pos2::new(rect.right(), rect.bottom()),
            ),
            2.0,
            Color32::from_rgb(89, 205, 144),
        );
        let rms_height = rect.height() * rms.clamp(0.0, 1.0);
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(rect.left() + 6.0, rect.bottom() - rms_height),
                Pos2::new(rect.right() - 6.0, rect.bottom()),
            ),
            1.0,
            Color32::from_rgb(255, 184, 76),
        );
        painter.text(
            Pos2::new(rect.left(), rect.top() - 12.0),
            Align2::LEFT_TOP,
            format!("{:.0}%", peak * 100.0),
            FontId::monospace(8.0),
            Color32::from_rgb(170, 180, 195),
        );
    }

    /// Channel strips, sends and the master bus.
    fn mixer_view(&mut self, ui: &mut egui::Ui) {
        let tracks: Vec<MixerTrackRow> = self
            .project
            .tracks()
            .iter()
            .enumerate()
            .map(|(index, track)| {
                (
                    index,
                    track.id,
                    track.name.clone(),
                    track.instrument.clone(),
                    track.gain_db,
                    track.pan,
                    track.mute,
                    track.solo,
                )
            })
            .collect();
        let master = self.project.mixer().master;
        egui::ScrollArea::horizontal().show(ui, |ui| {
            ui.horizontal(|ui| {
                for (index, track_id, name, instrument, gain_db, pan, mute, solo) in tracks {
                    let (peak, rms) = self
                        .project_windows
                        .active()
                        .and_then(|window| window.session().track_meter(index as u32))
                        .unwrap_or((0.0, 0.0));
                    let sends = self
                        .project
                        .mixer()
                        .channels
                        .iter()
                        .find(|channel| channel.track == track_id)
                        .map_or([0.0_f32; 5], |channel| channel.sends);
                    let inserts: Vec<(String, Option<u8>, String)> = self
                        .project
                        .plugins()
                        .iter()
                        .filter(|plugin| plugin.track == Some(track_id))
                        .map(|plugin| {
                            let label = plugin.insert.map_or_else(
                                || format!("Instrument: {}", plugin.name),
                                |slot| format!("Insert {}: {}", slot + 1, plugin.name),
                            );
                            (plugin.name.clone(), plugin.insert, label)
                        })
                        .collect();
                    ui.vertical(|ui| {
                        ui.set_width(136.0);
                        ui.label(egui::RichText::new(&name).strong());
                        ui.label(instrument);
                        ui.horizontal(|ui| {
                            Self::meter_bar(ui, peak, rms);
                            ui.vertical(|ui| {
                                let mut gain = gain_db;
                                let gain_response = ui.add(
                                    egui::Slider::new(&mut gain, -60.0..=12.0)
                                        .text("Gain")
                                        .fixed_decimals(1),
                                );
                                if gain_response.drag_started() {
                                    self.commit("Mixer gain");
                                }
                                if gain_response.changed() {
                                    self.set_track_mixer(index, gain, pan, mute, solo);
                                }
                                let mut pan_value = i32::from(pan);
                                let pan_response =
                                    ui.add(egui::Slider::new(&mut pan_value, -64..=64).text("Pan"));
                                if pan_response.drag_started() {
                                    self.commit("Mixer pan");
                                }
                                if pan_response.changed() {
                                    self.set_track_mixer(index, gain, pan_value as i8, mute, solo);
                                }
                                ui.horizontal(|ui| {
                                    if ui.selectable_label(mute, "Mute").clicked() {
                                        self.commit("Mixer mute");
                                        self.set_track_mixer(index, gain, pan, !mute, solo);
                                    }
                                    if ui.selectable_label(solo, "Solo").clicked() {
                                        self.commit("Mixer solo");
                                        self.set_track_mixer(index, gain, pan, mute, !solo);
                                    }
                                });
                            });
                        });
                        ui.label("Sends");
                        for (bus, value) in sends.iter().enumerate() {
                            let mut level = *value;
                            if ui
                                .add(
                                    egui::Slider::new(&mut level, 0.0..=1.0)
                                        .text(format!("A{}", bus + 1))
                                        .fixed_decimals(2),
                                )
                                .changed()
                            {
                                self.set_send(index, bus, level);
                            }
                        }
                        ui.label("Inserts");
                        if inserts.is_empty() {
                            ui.label("empty");
                        }
                        for (plugin_name, slot, label) in inserts {
                            let response = ui
                                .selectable_label(false, label)
                                .on_hover_text("Double-click for the plugin editor");
                            if response.double_clicked() {
                                self.open_plugin_editor(&plugin_name, index as u32, slot);
                            }
                        }
                    });
                    ui.separator();
                }
                ui.vertical(|ui| {
                    ui.set_width(150.0);
                    ui.label(egui::RichText::new("Master").strong());
                    Self::meter_bar(ui, self.master_peak, self.master_rms);
                    let mut gain = master.gain_db;
                    let response = ui.add(
                        egui::Slider::new(&mut gain, -60.0..=12.0)
                            .text("Gain")
                            .fixed_decimals(1),
                    );
                    if response.drag_started() {
                        self.commit("Master gain");
                    }
                    if response.changed() {
                        self.set_master_gain(gain);
                    }
                    let mut limiter = master.limiter_enabled;
                    if ui.checkbox(&mut limiter, "Limiter").changed() {
                        self.commit("Master limiter");
                        self.set_master_limiter(limiter);
                    }
                    let mut ceiling = master.limiter_ceiling_db;
                    if ui
                        .add(
                            egui::Slider::new(&mut ceiling, -30.0..=0.0)
                                .text("Ceiling")
                                .fixed_decimals(1),
                        )
                        .changed()
                    {
                        self.set_master_limiter_ceiling(ceiling);
                    }
                    ui.label("Returns A1-A5 are the five send buses.");
                });
            });
        });
    }

    /// Draw the whole window. Tests call this without an eframe backend.
    fn show(&mut self, ctx: &egui::Context) {
        self.apply_theme(ctx);
        self.poll_export(ctx);
        self.poll_stem_export(ctx);
        #[cfg(windows)]
        self.pump_plugin_editor(ctx);
        self.advance_window_transports();
        self.apply_shortcuts(ctx);
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            self.toolbar(ui);
        });
        let mut width_changed = false;
        if self.show_browser {
            let response = egui::SidePanel::left("browser")
                .resizable(true)
                .default_width(self.settings.left_width)
                .show(ctx, |ui| self.browser_panel(ui));
            let width = response.response.rect.width();
            if (width - self.settings.left_width).abs() > 0.5 {
                self.settings.left_width = width;
                width_changed = true;
            }
        }
        if self.show_inspector {
            let response = egui::SidePanel::right("inspector")
                .resizable(true)
                .default_width(self.settings.right_width)
                .show(ctx, |ui| self.inspector_panel(ui));
            let width = response.response.rect.width();
            if (width - self.settings.right_width).abs() > 0.5 {
                self.settings.right_width = width;
                width_changed = true;
            }
        }
        if width_changed && ctx.input(|input| input.pointer.any_released()) {
            self.save_settings();
        }
        if self.show_status {
            egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(&self.status);
                });
            });
        }
        egui::CentralPanel::default().show(ctx, |ui| match self.tab {
            EditorTab::PianoRoll => {
                self.piano_roll(ui);
                self.velocity_lane(ui);
                self.cc_lane(ui);
            }
            EditorTab::Steps => self.step_grid(ui),
            EditorTab::Automation => self.automation_curve(ui),
            EditorTab::Samples => self.sample_browser(ui),
            EditorTab::Rack => self.channel_rack(ui),
            EditorTab::Playlist => self.playlist_view(ui),
            EditorTab::Mixer => self.mixer_view(ui),
            EditorTab::Plugins => self.plugin_browser(ui),
        });
        self.file_dialogs(ctx);
        self.plugin_param_dialog(ctx);
    }

    fn piano_roll(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width().max(720.0);
        let height = 340.0;
        self.view.width = width;
        self.view.height = height;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let origin = rect.min;
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, Color32::from_rgb(22, 24, 30));

        let scroll = ui.input(|input| input.raw_scroll_delta);
        if response.hovered() && scroll != Vec2::ZERO {
            self.view
                .scroll_by((scroll.x / self.view.tick_width) as Tick, -scroll.y);
        }

        let row = self.view.row_height.max(1.0);
        for key in 0..KEY_ROWS {
            let y = origin.y + self.view.key_y(key as u8);
            if y + row < rect.top() || y > rect.bottom() {
                continue;
            }
            let black = rustdaw_sequencer::note::is_black_key(key as u8);
            let fill = if black {
                Color32::from_rgb(28, 30, 38)
            } else {
                Color32::from_rgb(35, 38, 47)
            };
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(origin.x, y), Vec2::new(width, row - 1.0)),
                0.0,
                fill,
            );
            if key % 12 == 0 {
                painter.text(
                    Pos2::new(origin.x + 4.0, y + 1.0),
                    Align2::LEFT_TOP,
                    format!("C{}", key / 12 - 1),
                    FontId::monospace(9.0),
                    Color32::from_rgb(150, 155, 170),
                );
            }
        }

        let first_tick = self.view.tick_at(0.0);
        let last_tick = self.view.tick_at(width);
        let mut tick = first_tick.div_euclid(TICKS_PER_STEP) * TICKS_PER_STEP;
        while tick <= last_tick {
            if tick >= 0 {
                let x = origin.x + self.view.tick_x(tick);
                let strong = tick % (TICKS_PER_STEP * 4) == 0;
                painter.line_segment(
                    [Pos2::new(x, origin.y), Pos2::new(x, origin.y + height)],
                    Stroke::new(
                        if strong { 1.0_f32 } else { 0.5_f32 },
                        if strong {
                            Color32::from_rgb(65, 70, 86)
                        } else {
                            Color32::from_rgb(44, 47, 57)
                        },
                    ),
                );
            }
            tick += TICKS_PER_STEP;
        }

        let selected: Vec<bool> = {
            let selection = self.editor.selection();
            (0..self.editor.notes().len())
                .map(|index| selection.contains(&index))
                .collect()
        };
        for (index, note) in self.editor.notes().iter().enumerate() {
            let note_rect = self.view.note_rect(note);
            let screen = Rect::from_min_size(
                Pos2::new(origin.x + note_rect.x, origin.y + note_rect.y),
                Vec2::new(note_rect.width, note_rect.height),
            );
            if !screen.intersects(rect) {
                continue;
            }
            let color = if selected.get(index).copied().unwrap_or(false) {
                Color32::from_rgb(255, 184, 76)
            } else {
                Color32::from_rgb(76, 160, 255)
            };
            painter.rect_filled(screen, 2.0, color);
            painter.rect_stroke(
                screen,
                2.0,
                Stroke::new(1.0_f32, Color32::from_rgb(12, 16, 24)),
            );
        }

        if response.secondary_clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                let local = pointer - origin;
                if let Some(index) = self.editor.hit_test(&self.view, local.x, local.y) {
                    self.select_note(index);
                    self.commit("Delete note");
                    let removed = self.editor.delete_selected();
                    self.sync_editor_to_pattern();
                    self.refresh_velocity();
                    self.status = format!("Deleted {removed} note(s)");
                }
            }
        }
        if response.drag_started() {
            if let Some(pointer) = response.interact_pointer_pos() {
                self.begin_drag(pointer, origin);
            }
        }
        if response.drag_stopped() {
            let pointer = ui.input(|input| input.pointer.interact_pos());
            self.finish_drag(pointer, origin);
        } else if response.clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                let local = pointer - origin;
                if let Some(index) = self.editor.hit_test(&self.view, local.x, local.y) {
                    self.select_note(index);
                    self.status = format!("Selected note {}", index + 1);
                } else if let Some(key) = self.view.key_at(local.y) {
                    let tick = self.view.tick_at(local.x.max(0.0));
                    self.add_note_at(tick, key);
                }
            }
        }
    }

    fn velocity_lane(&mut self, ui: &mut egui::Ui) {
        self.refresh_velocity();
        let width = ui.available_width().max(720.0);
        let height = 64.0;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, Color32::from_rgb(18, 20, 26));
        let origin = rect.min;
        let values = self.velocity.values().to_vec();
        for (index, note) in self.editor.notes().iter().enumerate() {
            let x = origin.x + self.view.tick_x(note.start);
            if x < rect.left() || x > rect.right() {
                continue;
            }
            let value = values.get(index).copied().unwrap_or(note.velocity);
            let bar = height * f32::from(value) / 127.0;
            painter.rect_filled(
                Rect::from_min_max(
                    Pos2::new(x, rect.bottom() - bar),
                    Pos2::new(x + 5.0, rect.bottom() - 1.0),
                ),
                1.0,
                Color32::from_rgb(89, 205, 144),
            );
        }
        painter.text(
            Pos2::new(origin.x + 4.0, origin.y + 2.0),
            Align2::LEFT_TOP,
            "Velocity",
            FontId::monospace(9.0),
            Color32::from_rgb(160, 170, 185),
        );
        if response.drag_started() || response.clicked() {
            self.commit("Change velocity");
        }
        if response.clicked() || response.dragged() {
            if let Some(pointer) = response.interact_pointer_pos() {
                self.velocity_input(pointer - origin, width, height);
            }
        }
    }

    fn cc_lane(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width().max(720.0);
        let height = 72.0;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, Color32::from_rgb(18, 20, 26));
        let origin = rect.min;
        let mut previous: Option<Pos2> = None;
        for (tick, value) in self.cc.points() {
            let x = origin.x + self.view.tick_x(*tick);
            let y = rect.bottom() - height * f32::from(*value) / 127.0;
            let point = Pos2::new(x, y);
            if let Some(previous) = previous {
                painter.line_segment(
                    [previous, point],
                    Stroke::new(1.0_f32, Color32::from_rgb(232, 128, 90)),
                );
            }
            painter.circle_filled(point, 2.5, Color32::from_rgb(255, 170, 120));
            previous = Some(point);
        }
        painter.text(
            Pos2::new(origin.x + 4.0, origin.y + 2.0),
            Align2::LEFT_TOP,
            format!("CC {}", self.cc.controller()),
            FontId::monospace(9.0),
            Color32::from_rgb(160, 170, 185),
        );
        if response.drag_started() || response.clicked() {
            self.commit("Add CC point");
        }
        if response.clicked() || response.dragged() {
            if let Some(pointer) = response.interact_pointer_pos() {
                self.cc_input(pointer - origin, width, height);
            }
        }
    }

    fn load_rack_pattern(&mut self, pattern: u32) {
        let Some(loaded) = self.project.bank().get(pattern).cloned() else {
            self.status = format!("Pattern {pattern} is missing");
            return;
        };
        let steps = loaded.length / TICKS_PER_STEP;
        self.rack.load_pattern(&loaded);
        self.load_pattern_into_editor(pattern);
        self.status = format!(
            "Editing pattern {pattern} ({} steps, {} channels)",
            steps,
            self.rack.len()
        );
    }

    /// First bar after every pattern clip on track 0.
    fn next_free_bar(&self) -> Tick {
        let end = self
            .project
            .arrangement()
            .clips()
            .iter()
            .filter(|clip| clip.track == 0)
            .map(|clip| clip.end())
            .max()
            .unwrap_or(0);
        if end <= 0 {
            return 0;
        }
        let bar = rustdaw_sequencer::BAR_TICKS;
        end.saturating_add(bar - 1) / bar * bar
    }

    /// Write the rack grid into the selected pattern. Without a selection,
    /// burn a new pattern and place its clip at the next free bar.
    fn write_rack(&mut self) {
        let before = self.snapshot();
        if let Some(id) = self.rack.pattern() {
            let result = match self.project.bank_mut().get_mut(id) {
                Some(pattern) => self.rack.write_to_pattern(pattern),
                None => {
                    self.status = format!("Pattern {id} is missing");
                    return;
                }
            };
            match result {
                Ok(written) => {
                    self.history.commit("Write rack to pattern", before);
                    self.load_pattern_into_editor(id);
                    self.status = format!("Wrote {written} step(s) to pattern {id}");
                }
                Err(error) => self.status = error.to_string(),
            }
            return;
        }
        let start = self.next_free_bar();
        let name = format!("Rack {}", self.project.bank().len() + 1);
        let id = match self.rack.burn_into(self.project.bank_mut(), &name) {
            Ok(id) => id,
            Err(error) => {
                self.status = error.to_string();
                return;
            }
        };
        let placed =
            rustdaw_sequencer::pattern::Clip::new(id, 0, start, rustdaw_sequencer::BAR_TICKS, 0)
                .and_then(|clip| self.project.arrangement_mut().add_clip(clip));
        match placed {
            Ok(index) => {
                self.history.commit("Burn rack pattern", before);
                self.load_pattern_into_editor(id);
                self.status =
                    format!("Burned the rack into pattern {id} at tick {start} (clip {index})");
            }
            Err(error) => {
                self.project.bank_mut().remove(id);
                self.rack = before.rack;
                self.status = error.to_string();
            }
        }
    }

    fn channel_rack(&mut self, ui: &mut egui::Ui) {
        let patterns: Vec<(u32, String)> = self
            .project
            .bank()
            .patterns()
            .iter()
            .map(|pattern| (pattern.id, pattern.name.clone()))
            .collect();
        let clips: Vec<(u32, Tick)> = self
            .project
            .arrangement()
            .clips()
            .iter()
            .map(|clip| (clip.pattern, clip.start))
            .collect();
        ui.horizontal(|ui| {
            ui.label("Pattern");
            let current = self
                .rack
                .pattern()
                .map_or_else(|| "None".to_string(), |id| format!("Pattern {id}"));
            egui::ComboBox::from_id_source("rack-pattern-picker")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for (id, name) in &patterns {
                        if ui
                            .selectable_label(
                                self.rack.pattern() == Some(*id),
                                format!("{id}: {name}"),
                            )
                            .clicked()
                        {
                            self.load_rack_pattern(*id);
                        }
                    }
                });
            if ui.button("Write rack to pattern").clicked() {
                self.write_rack();
            }
            if ui.button("Add channel").clicked() {
                self.commit("Add rack channel");
                let track = self.rack.len() as u32;
                match self
                    .rack
                    .add_channel(track, format!("Channel {}", track + 1), "sine", 60)
                {
                    Ok(_) => self.status = format!("Added channel {}", track + 1),
                    Err(error) => self.status = error.to_string(),
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Playlist clips:");
            for (pattern, start) in &clips {
                if ui.button(format!("Pattern {pattern} @ {start}")).clicked() {
                    self.load_rack_pattern(*pattern);
                }
            }
        });
        let rows = self.rack.channels().to_vec();
        if rows.is_empty() {
            ui.label("No channel. Burn a pattern or add one.");
            return;
        }
        for (channel, row) in rows.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("{:<12}", row.name));
                ui.label(format!("{:<6}", row.instrument));
                for step in 0..self.rack.step_count() {
                    let on = row.steps.get(step).copied().unwrap_or(false);
                    let label = if step % 4 == 0 {
                        if on {
                            "[x]"
                        } else {
                            "[ ]"
                        }
                    } else if on {
                        "x"
                    } else {
                        "."
                    };
                    if ui
                        .add(egui::Button::new(label).min_size(Vec2::new(24.0, 22.0)))
                        .clicked()
                    {
                        self.commit("Toggle rack step");
                        match self.rack.toggle(channel, step) {
                            Ok(value) => {
                                self.status = format!(
                                    "{} step {} is {}",
                                    row.name,
                                    step + 1,
                                    if value { "on" } else { "off" }
                                )
                            }
                            Err(error) => self.status = error.to_string(),
                        }
                    }
                }
            });
        }
        ui.separator();
        ui.label(
            "Each row sends its own instrument channel; burn the grid to hear it in the playlist.",
        );
    }

    /// Move one audio clip and rebuild the active session schedule.
    fn move_playlist_audio_clip(&mut self, id: u64, track: u32, start: Tick) {
        if track as usize >= self.project.tracks().len() {
            self.status = format!("Track {track} is missing");
            return;
        }
        let before = self.snapshot();
        let Some(clip) = self.project.audio_clip_mut(id) else {
            return;
        };
        clip.track = track;
        clip.start = start;
        self.history.commit("Move audio clip", before);
        self.sync_editor_project();
        self.sync_audio_clips();
        self.status = format!("Moved audio clip {id} to track {track} at tick {start}");
    }

    /// Move one pattern clip and rebuild the active session schedule.
    fn move_playlist_clip(&mut self, index: usize, track: u32, start: Tick) {
        let before = self.snapshot();
        match self.project.move_clip(index, track, start) {
            Ok(()) => {
                self.history.commit("Move clip", before);
                self.sync_editor_project();
                self.status = format!("Moved clip {index} to track {track} at tick {start}");
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    fn playlist_view(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width().max(720.0);
        let tracks = self.project.tracks().len().max(1);
        let row_height = 56.0;
        let height = (tracks as f32 * row_height + 24.0).max(220.0);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, Color32::from_rgb(20, 23, 29));
        let label_width = 96.0;
        let lane_left = rect.left() + label_width;
        let lane_width = (rect.width() - label_width).max(1.0);
        let song_ticks = self
            .project
            .arrangement()
            .clips()
            .iter()
            .map(|clip| clip.end())
            .chain(
                self.project
                    .audio_clips()
                    .iter()
                    .map(|clip| clip.start.saturating_add(clip.length)),
            )
            .max()
            .unwrap_or(4 * rustdaw_sequencer::BAR_TICKS)
            .max(4 * rustdaw_sequencer::BAR_TICKS);
        for step in 0..=16 {
            let x = lane_left + step as f32 / 16.0 * lane_width;
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(0.5_f32, Color32::from_rgb(44, 48, 58)),
            );
        }
        for (index, track) in self.project.tracks().iter().enumerate() {
            let top = rect.top() + index as f32 * row_height;
            let lane = Rect::from_min_max(
                Pos2::new(rect.left(), top),
                Pos2::new(rect.right(), top + row_height),
            );
            painter.rect_filled(
                lane,
                0.0,
                if index % 2 == 0 {
                    Color32::from_rgb(24, 27, 34)
                } else {
                    Color32::from_rgb(21, 24, 30)
                },
            );
            painter.text(
                Pos2::new(rect.left() + 6.0, top + 6.0),
                Align2::LEFT_TOP,
                &track.name,
                FontId::monospace(10.0),
                Color32::from_rgb(190, 198, 212),
            );
            painter.line_segment(
                [
                    Pos2::new(rect.left(), top + row_height),
                    Pos2::new(rect.right(), top + row_height),
                ],
                Stroke::new(0.5_f32, Color32::from_rgb(40, 44, 54)),
            );
        }
        let clips = self.project.arrangement().clips().to_vec();
        for clip in &clips {
            let left = lane_left + (clip.start as f32 / song_ticks as f32) * lane_width;
            let right = lane_left + (clip.end() as f32 / song_ticks as f32) * lane_width;
            let top = rect.top() + clip.track as f32 * row_height + 6.0;
            let bar = Rect::from_min_max(
                Pos2::new(left, top),
                Pos2::new(right.max(left + 8.0), top + row_height - 12.0),
            );
            let selected = self.rack.pattern() == Some(clip.pattern);
            painter.rect_filled(
                bar,
                3.0,
                if selected {
                    Color32::from_rgb(255, 184, 76)
                } else {
                    Color32::from_rgb(76, 160, 255)
                },
            );
            painter.text(
                Pos2::new(left + 4.0, top + 4.0),
                Align2::LEFT_TOP,
                format!("Pattern {}", clip.pattern),
                FontId::monospace(10.0),
                Color32::from_rgb(12, 16, 24),
            );
        }
        for clip in self.project.audio_clips() {
            let left = lane_left + (clip.start as f32 / song_ticks as f32) * lane_width;
            let right = lane_left + (clip.end() as f32 / song_ticks as f32) * lane_width;
            let top = rect.top() + clip.track as f32 * row_height + 6.0;
            let bar = Rect::from_min_max(
                Pos2::new(left, top),
                Pos2::new(right.max(left + 4.0), top + row_height - 12.0),
            );
            painter.rect_filled(bar, 3.0, Color32::from_rgb(70, 150, 210));
            painter.text(
                Pos2::new(left + 4.0, top + 4.0),
                Align2::LEFT_TOP,
                clip.path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("audio"),
                FontId::monospace(9.0),
                Color32::from_rgb(240, 246, 255),
            );
        }
        let position = self.active_position();
        if position > 0 {
            let x = lane_left + (position as f32 / song_ticks as f32) * lane_width;
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(1.5_f32, Color32::from_rgb(255, 96, 96)),
            );
        }
        if response.drag_started() {
            if let Some(pointer) = response.interact_pointer_pos() {
                if pointer.x >= lane_left {
                    let tick = (((pointer.x - lane_left) / lane_width) * song_ticks as f32) as Tick;
                    let track = ((pointer.y - rect.top()) / row_height).floor().max(0.0) as u32;
                    let pattern_hit = clips.iter().position(|clip| {
                        clip.track == track && tick >= clip.start && tick < clip.end()
                    });
                    let audio_hit = self
                        .project
                        .audio_clips()
                        .iter()
                        .find(|clip| clip.track == track && tick >= clip.start && tick < clip.end())
                        .map(|clip| clip.id);
                    self.playlist_drag = pattern_hit
                        .map(PlaylistDrag::Pattern)
                        .or_else(|| audio_hit.map(PlaylistDrag::Audio));
                }
            }
        }
        if response.drag_stopped() {
            let pointer = response
                .interact_pointer_pos()
                .or_else(|| ui.input(|input| input.pointer.interact_pos()));
            if let (Some(drag), Some(pointer)) = (self.playlist_drag.take(), pointer) {
                if pointer.x >= lane_left {
                    let tick = (((pointer.x - lane_left) / lane_width) * song_ticks as f32) as Tick;
                    let track = ((pointer.y - rect.top()) / row_height)
                        .floor()
                        .clamp(0.0, tracks.saturating_sub(1) as f32)
                        as u32;
                    let snapped = (tick / rustdaw_playlist::PPQ).max(0) * rustdaw_playlist::PPQ;
                    match drag {
                        PlaylistDrag::Pattern(index) => {
                            self.move_playlist_clip(index, track, snapped);
                        }
                        PlaylistDrag::Audio(id) => {
                            self.move_playlist_audio_clip(id, track, snapped);
                        }
                    }
                }
            }
        } else if response.clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                if pointer.x >= lane_left {
                    let tick = (((pointer.x - lane_left) / lane_width) * song_ticks as f32) as Tick;
                    let track = ((pointer.y - rect.top()) / row_height).floor().max(0.0) as u32;
                    if let Some(clip) = clips
                        .iter()
                        .find(|clip| clip.track == track && tick >= clip.start && tick < clip.end())
                    {
                        self.load_rack_pattern(clip.pattern);
                        self.tab = EditorTab::Rack;
                    }
                }
            }
        }
        ui.label("Drag a pattern clip to move it. Click a clip to edit its pattern.");
    }

    fn audition(&mut self, index: usize) {
        let Some(entry) = self.browser.get(index) else {
            return;
        };
        let path = entry.path.clone();
        let result = match &self.preview_output {
            Some(output) => output.play_file(&path),
            None => PreviewOutput::open(&path).map(|output| {
                self.preview_output = Some(output);
            }),
        };
        self.browser_status = match result {
            Ok(()) => format!("Previewing {}", entry.name),
            Err(error) => format!("Preview failed: {error}"),
        };
    }

    fn stop_preview(&mut self) {
        if let Some(output) = &self.preview_output {
            output.stop();
            self.browser_status = "Preview stopped".to_string();
        }
    }

    fn add_sample_to_timeline(&mut self, index: usize, tick: Tick) {
        let Some(entry) = self.browser.get(index) else {
            return;
        };
        let path = entry.path.clone();
        let name = entry.name.clone();
        let before = self.snapshot();
        match self.project.add_audio_clip(0, tick, &path) {
            Ok(id) => {
                self.history.commit("Add audio clip", before);
                self.sync_editor_project();
                self.sync_audio_clips();
                self.browser_status =
                    format!("Added {name} to the timeline at tick {tick} (clip {id})")
            }
            Err(error) => self.browser_status = format!("Cannot add the clip: {error}"),
        }
    }

    fn sample_browser(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Folder");
            ui.add(egui::TextEdit::singleline(&mut self.folder_input).desired_width(420.0));
            if ui.button("Scan").clicked() {
                match SampleBrowser::new(&self.folder_input) {
                    Ok(browser) => {
                        let count = browser.entries().len();
                        self.browser = browser;
                        self.selected_sample = None;
                        self.browser_status = format!("{count} audio file(s)");
                    }
                    Err(error) => self.browser_status = error.to_string(),
                }
            }
            if ui
                .add_enabled(self.selected_sample.is_some(), egui::Button::new("Preview"))
                .clicked()
            {
                if let Some(index) = self.selected_sample {
                    self.audition(index);
                }
            }
            if ui
                .add_enabled(self.preview_output.is_some(), egui::Button::new("Stop"))
                .clicked()
            {
                self.stop_preview();
            }
        });
        ui.horizontal(|ui| {
            ui.label(self.browser.folder().map_or_else(
                || "No folder".to_string(),
                |path| path.display().to_string(),
            ));
            ui.separator();
            ui.label(&self.browser_status);
        });
        let entries = self.browser.entries().to_vec();
        egui::ScrollArea::vertical()
            .max_height(180.0)
            .show(ui, |ui| {
                if entries.is_empty() {
                    ui.label("No WAV, FLAC or MP3 files in this folder.");
                }
                for (index, entry) in entries.iter().enumerate() {
                    let selected = self.selected_sample == Some(index);
                    let response = ui.add(
                        egui::Button::new(entry.name.clone())
                            .sense(Sense::click_and_drag())
                            .selected(selected),
                    );
                    if response.clicked() {
                        self.selected_sample = Some(index);
                        self.audition(index);
                    }
                    if response.drag_started() {
                        self.selected_sample = Some(index);
                        self.sample_drag = Some(index);
                        self.browser_status = format!("Dragging {}", entry.name);
                    }
                }
            });

        ui.separator();
        ui.label("Timeline - drop a sample here to create an audio clip");
        let width = ui.available_width().max(720.0);
        let height = 96.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, Color32::from_rgb(20, 23, 29));
        let song_ticks = 4 * rustdaw_playlist::BAR_TICKS;
        for step in 0..=16 {
            let x = rect.left() + step as f32 / 16.0 * rect.width();
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(0.5_f32, Color32::from_rgb(44, 48, 58)),
            );
        }
        for clip in self.project.audio_clips() {
            let left = rect.left() + (clip.start as f32 / song_ticks as f32) * rect.width();
            let right = rect.left() + (clip.end() as f32 / song_ticks as f32) * rect.width();
            let bar = Rect::from_min_max(
                Pos2::new(left, rect.top() + 28.0),
                Pos2::new(right.max(left + 4.0), rect.bottom() - 12.0),
            );
            painter.rect_filled(bar, 3.0, Color32::from_rgb(70, 150, 210));
            painter.text(
                Pos2::new(left + 4.0, rect.top() + 32.0),
                Align2::LEFT_TOP,
                clip.path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("audio"),
                FontId::monospace(9.0),
                Color32::from_rgb(240, 246, 255),
            );
        }
        if self.sample_drag.is_some() {
            painter.text(
                Pos2::new(rect.left() + 6.0, rect.top() + 6.0),
                Align2::LEFT_TOP,
                "Release to place the sample",
                FontId::monospace(10.0),
                Color32::from_rgb(255, 184, 76),
            );
        }
        let released = ui.input(|input| input.pointer.any_released());
        if let (Some(index), true) = (self.sample_drag, released) {
            let pointer = ui.input(|input| input.pointer.interact_pos());
            if let Some(pointer) = pointer {
                if rect.contains(pointer) {
                    let tick = (((pointer.x - rect.left()) / rect.width().max(1.0))
                        * song_ticks as f32) as Tick;
                    let snapped = (tick / rustdaw_playlist::PPQ).max(0) * rustdaw_playlist::PPQ;
                    self.add_sample_to_timeline(index, snapped);
                }
            }
            self.sample_drag = None;
        }
    }

    /// Convert a pointer position in the curve area to a clip-local tick and a
    /// normalized value.
    fn automation_pointer(&self, local: Vec2, size: Vec2) -> (Tick, f64) {
        let length = self.automation.clip().length.max(1) as f32;
        let tick = ((local.x / size.x.max(1.0)) * length) as Tick;
        let value = 1.0 - f64::from((local.y / size.y.max(1.0)).clamp(0.0, 1.0));
        (tick.clamp(0, length as Tick - 1), value.clamp(0.0, 1.0))
    }

    fn automation_curve(&mut self, ui: &mut egui::Ui) {
        let mut automation_changed = false;
        let clip = self.automation.clip();
        let length = clip.length.max(1);
        let target = clip.target.label.clone();
        ui.horizontal(|ui| {
            ui.label(format!("Automation: {target}"));
            ui.separator();
            ui.label(format!("{} point(s)", self.automation.points().len()));
            ui.separator();
            ui.label(format!("snap {} ticks", self.automation.grid()));
            if ui.button("Add point").clicked() {
                let before = self.snapshot();
                let tick = self.automation.snap_tick(length / 2);
                let value = self.automation.value_at_local(tick).clamp(0.0, 1.0);
                match self.automation.add_point(tick, value) {
                    Ok(index) => {
                        self.history.commit("Add automation point", before);
                        self.status = format!("Added automation point {}", index + 1);
                        automation_changed = true;
                    }
                    Err(error) => self.status = error.to_string(),
                }
            }
            if ui
                .add_enabled(
                    self.automation.selected().is_some(),
                    egui::Button::new("Delete point"),
                )
                .clicked()
            {
                let before = self.snapshot();
                match self.automation.delete_selected() {
                    Ok(point) => {
                        self.history.commit("Delete automation point", before);
                        self.status = format!("Deleted point at tick {}", point.tick);
                        automation_changed = true;
                    }
                    Err(error) => self.status = error.to_string(),
                }
            }
        });
        ui.label("Left-click to add or drag a point. Right-click a point to delete it.");
        let width = ui.available_width().max(720.0);
        let height = 260.0;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, Color32::from_rgb(20, 23, 29));
        for step in 0..=(length / self.automation.grid().max(1)) {
            let tick = step * self.automation.grid().max(1);
            let x = rect.left() + (tick as f32 / length as f32) * rect.width();
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(0.5_f32, Color32::from_rgb(43, 47, 58)),
            );
        }
        for line in 0..=4 {
            let y = rect.top() + line as f32 / 4.0 * rect.height();
            painter.line_segment(
                [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                Stroke::new(0.5_f32, Color32::from_rgb(40, 44, 54)),
            );
        }
        let mut previous: Option<Pos2> = None;
        let points = self.automation.points().to_vec();
        for point in &points {
            let x = rect.left() + (point.tick as f32 / length as f32) * rect.width();
            let y = rect.bottom() - (point.value.clamp(0.0, 1.0) as f32) * rect.height();
            let at = Pos2::new(x, y);
            if let Some(previous) = previous {
                painter.line_segment(
                    [previous, at],
                    Stroke::new(2.0_f32, Color32::from_rgb(93, 200, 255)),
                );
            }
            painter.circle_filled(at, 5.0, Color32::from_rgb(255, 184, 76));
            previous = Some(at);
        }
        if response.drag_started() {
            if let Some(pointer) = response.interact_pointer_pos() {
                let local = pointer - rect.min;
                if let Some(index) =
                    automation_hit(&self.automation, local, Vec2::new(width, height))
                {
                    self.automation_before = Some(self.snapshot());
                    self.automation.select(Some(index));
                    self.automation_drag = Some(index);
                } else {
                    let before = self.snapshot();
                    let (tick, value) = self.automation_pointer(local, Vec2::new(width, height));
                    match self.automation.add_point(tick, value) {
                        Ok(index) => {
                            self.history.commit("Add automation point", before);
                            self.automation_drag = Some(index);
                            self.status = format!("Added automation point {}", index + 1);
                            automation_changed = true;
                        }
                        Err(error) => self.status = error.to_string(),
                    }
                }
            }
        }
        if response.dragged() {
            if let Some(index) = self.automation_drag {
                if let Some(pointer) = response.interact_pointer_pos() {
                    let local = pointer - rect.min;
                    let (tick, value) = self.automation_pointer(local, Vec2::new(width, height));
                    match self.automation.move_point(index, tick, value) {
                        Ok(new_index) => {
                            if let Some(before) = self.automation_before.take() {
                                self.history.commit("Move automation point", before);
                            }
                            self.automation_drag = Some(new_index);
                            self.status = format!("Moved automation point {}", new_index + 1);
                            automation_changed = true;
                        }
                        Err(error) => self.status = error.to_string(),
                    }
                }
            }
        }
        if response.drag_stopped() {
            self.automation_drag = None;
            self.automation_before = None;
        }
        if response.secondary_clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                let local = pointer - rect.min;
                if let Some(index) =
                    automation_hit(&self.automation, local, Vec2::new(width, height))
                {
                    let before = self.snapshot();
                    match self.automation.delete_point(index) {
                        Ok(point) => {
                            self.history.commit("Delete automation point", before);
                            self.status = format!("Deleted point at tick {}", point.tick);
                            automation_changed = true;
                        }
                        Err(error) => self.status = error.to_string(),
                    }
                }
            }
        }
        if automation_changed {
            self.sync_automation();
        }
    }

    fn step_grid(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(
                egui::Slider::new(&mut self.steps.shuffle, 0.0..=1.0)
                    .text("Shuffle")
                    .fixed_decimals(2),
            );
            if ui.button("Next step").clicked() {
                self.steps.advance();
            }
            if ui.button("Burn to pattern").clicked() {
                self.commit("Burn pattern");
                match self.steps.burn_to_pattern(&mut self.bank, "steps") {
                    Ok(id) => {
                        let notes = self.bank.get(id).map_or(0, |pattern| pattern.notes.len());
                        self.status = format!("Burned step grid to pattern {id} ({notes} notes)");
                    }
                    Err(error) => self.status = error.to_string(),
                }
            }
        });
        let cell = Vec2::new(30.0, 26.0);
        let label_width = 54.0;
        let rows = self.steps.rows.len();
        let size = Vec2::new(
            label_width + self.steps.steps as f32 * cell.x,
            rows as f32 * cell.y + 8.0,
        );
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, Color32::from_rgb(18, 20, 26));
        for (row, data) in self.steps.rows.iter().enumerate() {
            let y = rect.top() + row as f32 * cell.y;
            painter.text(
                Pos2::new(rect.left() + 4.0, y + 4.0),
                Align2::LEFT_TOP,
                format!("{}", data.key),
                FontId::monospace(10.0),
                Color32::from_rgb(180, 185, 200),
            );
            for (step, value) in data.steps.iter().enumerate() {
                let x = rect.left() + label_width + step as f32 * cell.x;
                let cell_rect =
                    Rect::from_min_size(Pos2::new(x, y), Vec2::new(cell.x - 2.0, cell.y - 2.0));
                let fill = if step == self.steps.current {
                    Color32::from_rgb(92, 70, 30)
                } else if value.on {
                    Color32::from_rgb(255, 184, 76)
                } else if step % 4 == 0 {
                    Color32::from_rgb(48, 52, 64)
                } else {
                    Color32::from_rgb(34, 37, 46)
                };
                painter.rect_filled(cell_rect, 2.0, fill);
            }
        }
        if response.clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                let local = pointer - rect.min;
                if local.x >= label_width {
                    let step = ((local.x - label_width) / cell.x).floor() as usize;
                    let row = (local.y / cell.y).floor() as usize;
                    if row < rows && step < self.steps.steps {
                        self.commit("Toggle step");
                        match self.steps.toggle(row, step) {
                            Ok(on) => {
                                self.status = format!(
                                    "Step {} row {} is {}",
                                    step + 1,
                                    row + 1,
                                    if on { "on" } else { "off" }
                                );
                            }
                            Err(error) => self.status = error.to_string(),
                        }
                    }
                }
            }
        }
    }
}

impl eframe::App for EditorState {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.show(ctx);
        // Keep the transport, meters and playhead live while the window is
        // idle. eframe otherwise repaints only on input.
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

/// The native window application. It owns the editor state and delegates one
/// frame at a time to [`EditorState`].
pub struct RustDawApp {
    state: EditorState,
}

impl eframe::App for RustDawApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        <EditorState as eframe::App>::update(&mut self.state, ctx, frame);
    }
}

/// Run the editor window.
pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([760.0, 540.0]),
        ..Default::default()
    };
    eframe::run_native(
        "RustDAW editor",
        options,
        Box::new(|cc| {
            let mut state = EditorState::demo();
            state.settings = UiSettings::load();
            state.show_browser = state.settings.show_browser;
            state.show_inspector = state.settings.show_inspector;
            state.show_status = state.settings.show_status;
            state.apply_theme(&cc.egui_ctx);
            Ok(Box::new(RustDawApp { state }))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_has_roll_notes_lanes_and_steps() {
        let mut state = EditorState::demo();
        assert!(state.editor.notes().len() >= 6);
        assert!(!state.velocity.is_empty());
        assert!(state.cc.value_at(48) == Some(64));
        assert_eq!(state.steps.rows.len(), 4);
        assert_eq!(state.steps.steps, 16);
        let visible = state.view.visible(state.editor.notes());
        assert!(!visible.is_empty());
        state.select_note(0);
        assert_eq!(state.selected_count(), 1);
    }

    #[test]
    fn the_browser_separates_a_vst3_instrument_from_an_effect() {
        let instrument = std::path::Path::new(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT.vst3",
        );
        let effect = std::path::Path::new(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
        );
        if !instrument.is_dir() || !effect.is_dir() {
            eprintln!("Surge XT and Surge XT Effects are not installed; skipping");
            return;
        }
        assert!(EditorState::is_vst3_instrument(instrument));
        assert!(!EditorState::is_vst3_instrument(effect));
    }

    #[test]
    fn stem_file_names_keep_track_names_and_are_unique() {
        let mut used = std::collections::HashSet::new();
        assert_eq!(stem_file_name("Drums", 0, &mut used), "Drums");
        assert_eq!(stem_file_name("Drums", 1, &mut used), "Drums (2)");
        assert_eq!(stem_file_name("A/B:C*", 2, &mut used), "A_B_C_");
        assert_eq!(stem_file_name("  ", 3, &mut used), "Track 4");
        assert_eq!(stem_file_name("CON", 4, &mut used), "_CON");
        assert_eq!(stem_file_name("LPT1", 5, &mut used), "_LPT1");
    }

    #[test]
    fn every_export_format_writes_a_non_empty_file() {
        let audio = rustdaw_project::RenderedAudio {
            sample_rate: 48_000,
            channels: 2,
            frames: 4_800,
            samples: (0..9_600)
                .map(|index| if index % 2 == 0 { 0.35 } else { -0.35 })
                .collect(),
        };
        for format in ExportFormat::ALL {
            let path = std::env::temp_dir().join(format!(
                "rustdaw-ui-export-{}-{}.{}",
                std::process::id(),
                format.suffix(),
                format.suffix()
            ));
            format.write(&path, &audio).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            assert!(!bytes.is_empty(), "{} wrote an empty file", format.label());
            if format == ExportFormat::Mp3 {
                assert_eq!(bytes[0], 0xff);
            } else {
                assert_eq!(&bytes[..4], b"RIFF");
            }
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn every_panel_draws_without_panicking() {
        let mut state = EditorState::demo();
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.step_grid(ui);
                state.automation_curve(ui);
                state.sample_browser(ui);
                state.channel_rack(ui);
                state.playlist_view(ui);
                state.mixer_view(ui);
                state.plugin_browser(ui);
            });
        });
        assert_eq!(state.rack.len(), 2);
        assert!(!state.project.arrangement().clips().is_empty());
    }

    #[test]
    fn the_editor_plays_a_full_chain_to_the_device_block() {
        let surge = std::path::PathBuf::from(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
        );
        if !surge.is_dir() {
            eprintln!("Surge XT Effects is not installed; skipping");
            return;
        }
        let audio = std::env::temp_dir().join(format!(
            "rustdaw-full-chain-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let rendered = rustdaw_project::RenderedAudio {
            sample_rate: 48_000,
            channels: 1,
            frames: 8_000,
            samples: vec![0.5; 8_000],
        };
        rustdaw_project::write_wav(&audio, &rendered, rustdaw_project::WavDepth::Float32).unwrap();
        let mut state = EditorState::demo();
        state.project.add_audio_clip(0, 0, &audio).unwrap();
        let plugin_id = state
            .project
            .plugins()
            .iter()
            .map(|plugin| plugin.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        state
            .project
            .add_plugin(rustdaw_project::PluginReferenceData {
                id: plugin_id,
                name: "Surge XT Effects".to_string(),
                kind: "vst3".to_string(),
                path: surge.display().to_string(),
                track: Some(1),
                insert: Some(0),
                state: Vec::new(),
            })
            .unwrap();
        state.set_send(0, 0, 0.75);
        state.play_active();
        let id = state.project_windows.active_id().unwrap();
        let mut peak = 0.0_f32;
        let mut aux = 0.0_f32;
        for _ in 0..16 {
            state.advance_window_transports();
            let session = state.project_windows.window(id).unwrap().session();
            peak = peak.max(session.master_meter().0);
            aux = aux.max(session.aux_return_meter(0).unwrap().0);
        }
        let session = state.project_windows.window(id).unwrap().session();
        assert!(session.transport().is_running());
        assert_eq!(session.loaded_plugin_count(), 1);
        assert!(peak > 1e-4, "the full chain was silent: {peak}");
        assert!(aux > 0.0, "the send return stayed silent");
        state.stop_active();
        std::fs::remove_file(audio).unwrap();
    }

    #[test]
    fn the_browser_loads_surge_into_the_playing_session() {
        let surge = std::path::PathBuf::from(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
        );
        if !surge.is_dir() {
            eprintln!("Surge XT Effects is not installed; skipping");
            return;
        }
        let mut state = EditorState::demo();
        state.plugins =
            vec![
                rustdaw_plugins::PluginInfo::from_path(&surge, rustdaw_plugins::PluginKind::Vst3)
                    .unwrap(),
            ];
        state.selected_track = 0;
        state.play_active();
        state.advance_window_transports();
        state.advance_window_transports();
        let id = state.project_windows.active_id().unwrap();
        assert!(state.project_windows.window(id).unwrap().info().playing);
        state.load_plugin(0);
        assert!(state.project_windows.window(id).unwrap().info().playing);
        assert_eq!(
            state
                .project_windows
                .window(id)
                .unwrap()
                .session()
                .loaded_plugin_count(),
            1
        );
        let mut peak = 0.0_f32;
        for _ in 0..8 {
            state.advance_window_transports();
            peak = peak.max(
                state
                    .project_windows
                    .window(id)
                    .unwrap()
                    .session()
                    .master_meter()
                    .0,
            );
        }
        assert!(peak > 1e-4, "the browser-loaded plugin produced silence");
        state.remove_last_insert();
        assert!(state.project_windows.window(id).unwrap().info().playing);
        assert_eq!(
            state
                .project_windows
                .window(id)
                .unwrap()
                .session()
                .loaded_plugin_count(),
            0
        );
        let mut after = 0.0_f32;
        for _ in 0..4 {
            state.advance_window_transports();
            after = after.max(
                state
                    .project_windows
                    .window(id)
                    .unwrap()
                    .session()
                    .master_meter()
                    .0,
            );
        }
        assert!(
            after > 1e-4,
            "playback went silent after the insert removal"
        );
        state.stop_active();
    }

    #[test]
    fn saving_the_editor_captures_the_live_vst3_state() {
        let surge = std::path::PathBuf::from(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
        );
        if !surge.is_dir() {
            eprintln!("Surge XT Effects is not installed; skipping");
            return;
        }
        let parameter = {
            let plugin = rustdaw_plugins::Vst3Instance::load_with(&surge, 48_000.0, 512).unwrap();
            plugin
                .parameters()
                .iter()
                .find(|parameter| parameter.steps <= 0)
                .or_else(|| plugin.parameters().first())
                .unwrap()
                .id
        };
        let mut state = EditorState::demo();
        state
            .project
            .add_plugin(rustdaw_project::PluginReferenceData {
                id: 1,
                name: "Surge XT Effects".to_string(),
                kind: "vst3".to_string(),
                path: surge.display().to_string(),
                track: Some(1),
                insert: Some(0),
                state: Vec::new(),
            })
            .unwrap();
        let id = state.project_windows.active_id().unwrap();
        state
            .project_windows
            .replace_project(id, state.project.clone())
            .unwrap();
        state
            .project_windows
            .window_mut(id)
            .unwrap()
            .session_mut()
            .set_plugin_parameter(0, 0, parameter, 0.42)
            .unwrap();
        let file = std::env::temp_dir().join(format!(
            "rustdaw-save-state-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        state.save_path = file.display().to_string();
        state.save_project();
        let loaded = rustdaw_project::Project::load(&file).unwrap();
        std::fs::remove_file(file).unwrap();
        assert!(!loaded.plugins()[0].state.is_empty());
        let mut windows = rustdaw_project::ProjectWindows::new();
        let loaded_id = windows.open(loaded).unwrap();
        let restored = windows
            .window(loaded_id)
            .unwrap()
            .session()
            .plugin_parameter(0, 0, parameter)
            .unwrap();
        assert!(
            (restored - 0.42).abs() < 0.01,
            "saved parameter restored as {restored}"
        );
    }

    #[test]
    fn a_scanned_plugin_loads_on_the_selected_track() {
        let mut state = EditorState::demo();
        let root = std::env::temp_dir().join(format!(
            "rustdaw-ui-plugins-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("test.clap"), b"module").unwrap();
        state.plugin_root = root.display().to_string();
        state.scan_plugins();
        assert_eq!(state.plugins.len(), 1);
        state.selected_track = 1;
        state.load_plugin(0);
        assert_eq!(state.project.plugins().len(), 1);
        let plugin = &state.project.plugins()[0];
        assert_eq!(plugin.name, "test");
        assert_eq!(plugin.track, Some(2));
        assert_eq!(plugin.insert, Some(0));
        assert_eq!(plugin.kind, "clap");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_playlist_audio_move_updates_the_clip() {
        let mut state = EditorState::demo();
        let path = std::env::temp_dir().join(format!(
            "rustdaw-ui-audio-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let audio = rustdaw_project::RenderedAudio {
            sample_rate: 44_100,
            channels: 1,
            frames: 4_410,
            samples: vec![0.5; 4_410],
        };
        rustdaw_project::write_wav(&path, &audio, rustdaw_project::WavDepth::Float32).unwrap();
        let id = state.project.add_audio_clip(0, 0, &path).unwrap();
        state.move_playlist_audio_clip(id, 1, 96);
        let clip = state
            .project
            .audio_clips()
            .iter()
            .find(|clip| clip.id == id)
            .unwrap();
        assert_eq!(clip.track, 1);
        assert_eq!(clip.start, 96);
        assert!(state.undo());
        let clip = state
            .project
            .audio_clips()
            .iter()
            .find(|clip| clip.id == id)
            .unwrap();
        assert_eq!(clip.start, 0);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_playlist_move_updates_the_project_clip() {
        let mut state = EditorState::demo();
        let before = state.project.arrangement().clips()[0].start;
        state.move_playlist_clip(0, 0, 48);
        assert_eq!(state.project.arrangement().clips()[0].start, 48);
        assert!(state.undo());
        assert_eq!(state.project.arrangement().clips()[0].start, before);
    }

    #[test]
    fn piano_roll_edits_reach_the_selected_pattern() {
        let mut state = EditorState::demo();
        let id = state.pattern_id.expect("the piano roll edits a pattern");
        let before = state.project.bank().get(id).unwrap().notes.len();
        assert_eq!(state.editor.notes().len(), before);
        state.view.scroll_tick = 200;
        state.add_note();
        assert_eq!(
            state.project.bank().get(id).unwrap().notes.len(),
            before + 1
        );
        state.select_note(0);
        state.delete_selected();
        assert_eq!(state.project.bank().get(id).unwrap().notes.len(), before);
    }

    #[test]
    fn a_roll_coordinate_adds_a_note_to_the_pattern() {
        let mut state = EditorState::demo();
        let id = state.pattern_id.expect("the piano roll edits a pattern");
        let before = state.project.bank().get(id).unwrap().notes.len();
        assert!(state.add_note_at(47, 65));
        assert_eq!(
            state.project.bank().get(id).unwrap().notes.len(),
            before + 1
        );
        let note = state
            .project
            .bank()
            .get(id)
            .unwrap()
            .notes
            .iter()
            .find(|note| note.key == 65)
            .expect("the new note is in the pattern");
        assert_eq!(note.start, TICKS_PER_STEP);
    }

    #[test]
    fn loading_a_pattern_fills_the_piano_roll() {
        let mut state = EditorState::demo();
        let id = state.project.bank().patterns()[0].id;
        state.load_pattern_into_editor(id);
        let notes = state.project.bank().get(id).unwrap().notes.len();
        assert_eq!(state.pattern_id, Some(id));
        assert_eq!(state.editor.notes().len(), notes);
    }

    #[test]
    fn a_drawn_automation_point_moves_the_live_track_gain() {
        let mut state = EditorState::demo();
        let index = state
            .automation
            .points()
            .iter()
            .position(|point| point.tick == 0)
            .unwrap();
        state.automation.move_point(index, 0, 0.25).unwrap();
        state.sync_automation();
        assert_eq!(state.project.automation_clips()[0].points[0].value, 0.25);
        state.play_active();
        state.advance_window_transports();
        let gain = state
            .project_windows
            .active()
            .unwrap()
            .session()
            .track_gain_db(0)
            .unwrap();
        assert!((gain + 12.04).abs() < 0.5, "track gain is {gain} dB");
        state.stop_active();
    }

    #[test]
    fn a_piano_roll_edit_reaches_the_active_window_while_playing() {
        let mut state = EditorState::demo();
        let id = state.project_windows.active_id().unwrap();
        state.play_active();
        state.advance_window_transports();
        assert!(state.project_windows.window(id).unwrap().info().playing);
        let pattern = state.pattern_id.unwrap();
        state
            .editor
            .add_note(Note::new(72, 0, 24).unwrap())
            .unwrap();
        state.sync_editor_to_pattern();
        let window = state.project_windows.window(id).unwrap();
        assert!(window
            .project()
            .bank()
            .get(pattern)
            .unwrap()
            .notes
            .iter()
            .any(|note| note.key == 72));
        assert!(window.session().scheduled_note_keys().any(|key| key == 72));
        assert!(window.info().playing);
        state.stop_active();
    }

    #[test]
    fn mixer_controls_reach_the_project_and_the_active_session() {
        let mut state = EditorState::demo();
        state.set_track_mixer(0, -6.0, 12, true, false);
        let track_id = state.project.tracks()[0].id;
        assert_eq!(state.project.tracks()[0].gain_db, -6.0);
        assert_eq!(state.project.tracks()[0].pan, 12);
        assert!(state.project.tracks()[0].mute);
        let window_track = &state.project_windows.active().unwrap().project().tracks()[0];
        assert_eq!(window_track.gain_db, -6.0);
        assert_eq!(window_track.pan, 12);
        assert!(window_track.mute);
        assert_eq!(
            state
                .project_windows
                .active()
                .unwrap()
                .session()
                .track_gain_db(0),
            Some(-6.0)
        );
        state.set_send(0, 2, 0.5);
        let channel = state
            .project
            .mixer()
            .channels
            .iter()
            .find(|channel| channel.track == track_id)
            .unwrap();
        assert_eq!(channel.sends[2], 0.5);
        assert_eq!(
            state
                .project_windows
                .active()
                .unwrap()
                .session()
                .send_level(0, 2),
            Some(0.5)
        );
        state.set_master_gain(-3.0);
        assert_eq!(state.project.mixer().master.gain_db, -3.0);
        assert_eq!(
            state
                .project_windows
                .active()
                .unwrap()
                .session()
                .master_gain_db(),
            -3.0
        );
        state.set_master_limiter(false);
        assert!(!state.project.mixer().master.limiter_enabled);
        assert!(!state
            .project_windows
            .active()
            .unwrap()
            .session()
            .master_limiter_enabled());
        state.set_master_limiter_ceiling(-6.0);
        assert_eq!(
            state
                .project_windows
                .active()
                .unwrap()
                .session()
                .master_limiter_ceiling_db(),
            -6.0
        );
    }

    #[test]
    fn the_main_layout_draws_the_browser_inspector_and_every_view() {
        let mut state = EditorState::demo();
        let ctx = egui::Context::default();
        for tab in [
            EditorTab::PianoRoll,
            EditorTab::Playlist,
            EditorTab::Mixer,
            EditorTab::Plugins,
            EditorTab::Samples,
            EditorTab::Rack,
            EditorTab::Automation,
            EditorTab::Steps,
        ] {
            state.tab = tab;
            let _ = ctx.run(egui::RawInput::default(), |ctx| state.show(ctx));
        }
        assert!(state.show_browser);
        assert!(state.show_inspector);
        assert!(state.show_status);
        assert_eq!(state.selected_track, 0);
    }

    fn press_key(state: &mut EditorState, key: egui::Key, modifiers: egui::Modifiers) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| state.apply_shortcuts(ctx));
    }

    #[test]
    fn panel_toggles_and_sizes_are_remembered() {
        let mut state = EditorState::demo();
        state.show_browser = false;
        state.show_inspector = false;
        state.show_status = false;
        state.sync_settings();
        assert!(!state.settings.show_browser);
        assert!(!state.settings.show_inspector);
        assert!(!state.settings.show_status);
        state.settings.left_width = 300.0;
        state.settings.right_width = 180.0;
        let path = std::env::temp_dir().join(format!(
            "rustdaw-ui-panels-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        state.settings.save_to(&path).unwrap();
        let loaded = UiSettings::load_from(&path);
        assert_eq!(loaded.left_width, 300.0);
        assert_eq!(loaded.right_width, 180.0);
        assert!(!loaded.show_browser);
        std::fs::remove_file(path).unwrap();
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| state.show(ctx));
    }

    #[test]
    fn the_theme_accent_reaches_the_egui_visuals() {
        let mut state = EditorState::demo();
        state.settings.accent = [12, 34, 56];
        let ctx = egui::Context::default();
        state.apply_theme(&ctx);
        assert_eq!(
            ctx.style().visuals.selection.bg_fill,
            Color32::from_rgb(12, 34, 56)
        );
        assert_eq!(
            ctx.style().visuals.hyperlink_color,
            Color32::from_rgb(12, 34, 56)
        );
    }

    #[test]
    fn the_shortcuts_play_stop_switch_views_and_save() {
        let mut state = EditorState::demo();
        let id = state.project_windows.active_id().unwrap();
        press_key(&mut state, egui::Key::Space, egui::Modifiers::NONE);
        state.advance_window_transports();
        assert!(state.project_windows.window(id).unwrap().info().playing);
        let position = state.active_position();
        assert!(position > 0);
        press_key(&mut state, egui::Key::Space, egui::Modifiers::NONE);
        state.advance_window_transports();
        assert!(!state.project_windows.window(id).unwrap().info().playing);
        assert_eq!(state.active_position(), position);
        press_key(&mut state, egui::Key::Space, egui::Modifiers::NONE);
        state.advance_window_transports();
        assert!(state.project_windows.window(id).unwrap().info().playing);
        assert!(state.active_position() > position);
        press_key(&mut state, egui::Key::F5, egui::Modifiers::NONE);
        assert_eq!(state.tab, EditorTab::Playlist);
        press_key(&mut state, egui::Key::F6, egui::Modifiers::NONE);
        assert_eq!(state.tab, EditorTab::PianoRoll);
        press_key(&mut state, egui::Key::F7, egui::Modifiers::NONE);
        assert_eq!(state.tab, EditorTab::Mixer);
        press_key(&mut state, egui::Key::R, egui::Modifiers::NONE);
        state.advance_window_transports();
        assert!(state.project_windows.window(id).unwrap().info().recording);
        press_key(&mut state, egui::Key::Escape, egui::Modifiers::NONE);
        state.advance_window_transports();
        assert!(!state.project_windows.window(id).unwrap().info().recording);
        let path = std::env::temp_dir().join(format!(
            "rustdaw-ui-save-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        state.save_path = path.display().to_string();
        press_key(&mut state, egui::Key::S, egui::Modifiers::CTRL);
        assert!(path.is_file(), "Ctrl+S did not write the project");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn ctrl_z_and_ctrl_y_undo_and_redo_a_note() {
        let mut state = EditorState::demo();
        let before = state.editor.notes().len();
        state.add_note();
        assert_eq!(state.editor.notes().len(), before + 1);
        press_key(&mut state, egui::Key::Z, egui::Modifiers::CTRL);
        assert_eq!(state.editor.notes().len(), before);
        press_key(&mut state, egui::Key::Y, egui::Modifiers::CTRL);
        assert_eq!(state.editor.notes().len(), before + 1);
        press_key(&mut state, egui::Key::Z, egui::Modifiers::CTRL);
        assert_eq!(state.editor.notes().len(), before);
        press_key(
            &mut state,
            egui::Key::Z,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
        );
        assert_eq!(state.editor.notes().len(), before + 1);
    }

    #[test]
    fn writing_the_rack_updates_the_selected_pattern() {
        let mut state = EditorState::demo();
        let id = state.rack.pattern().expect("the demo rack edits a pattern");
        let before = state.project.bank().get(id).unwrap().notes.len();
        state.rack.set_step(0, 2, true).unwrap();
        state.write_rack();
        let after = state.project.bank().get(id).unwrap().notes.len();
        assert!(after > before, "the grid adds one note to the pattern");
        assert_eq!(state.undo_label(), Some("Write rack to pattern"));
        assert!(state.undo());
        assert_eq!(state.project.bank().get(id).unwrap().notes.len(), before);
    }

    #[test]
    fn a_burn_without_a_selected_pattern_lands_on_the_next_free_bar() {
        let mut state = EditorState::demo();
        state.rack = ChannelRack::new(16).unwrap();
        state.rack.add_channel(0, "Bass", "sine", 40).unwrap();
        state.rack.set_step(0, 0, true).unwrap();
        let patterns = state.project.bank().len();
        let clips = state.project.arrangement().clips().len();
        state.write_rack();
        assert_eq!(state.project.bank().len(), patterns + 1);
        assert_eq!(state.project.arrangement().clips().len(), clips + 1);
        let added = state.project.arrangement().clips().last().unwrap();
        assert_eq!(added.track, 0);
        assert_eq!(added.start, rustdaw_sequencer::BAR_TICKS);
        assert!(state.undo());
        assert_eq!(state.project.bank().len(), patterns);
        assert_eq!(state.project.arrangement().clips().len(), clips);
    }

    #[test]
    fn the_rack_lists_two_channels_and_undoes_a_step() {
        let mut state = EditorState::demo();
        assert_eq!(state.rack.len(), 2);
        assert_eq!(state.rack.pattern(), Some(1));
        assert!(state.rack.step(0, 0).unwrap());
        let before = state.rack.step(0, 1).unwrap();
        state.commit("Toggle rack step");
        state.rack.toggle(0, 1).unwrap();
        assert_ne!(state.rack.step(0, 1).unwrap(), before);
        assert!(state.undo());
        assert_eq!(state.rack.step(0, 1).unwrap(), before);
    }

    #[test]
    fn the_toolbar_transport_drives_the_active_project_session() {
        let mut state = EditorState::demo();
        let id = state.project_windows.active_id().unwrap();
        state.play_active();
        state.advance_window_transports();
        assert!(state.project_windows.window(id).unwrap().info().playing);
        assert_eq!(
            state.project_windows.window(id).unwrap().project().name(),
            state.project.name()
        );
        assert!(state.active_position() > 0);
        state.stop_active();
        state.advance_window_transports();
        assert!(!state.project_windows.window(id).unwrap().info().playing);
    }

    #[test]
    fn project_windows_keep_independent_transports() {
        let mut state = EditorState::demo();
        assert_eq!(state.project_windows.len(), 2);
        let ids: Vec<u64> = state
            .project_windows
            .list()
            .iter()
            .map(|info| info.id)
            .collect();
        assert_eq!(state.project_windows.active_id(), Some(ids[1]));
        state.project_windows.play(ids[0]).unwrap();
        state.advance_window_transports();
        let first = state.project_windows.window(ids[0]).unwrap().info();
        let second = state.project_windows.window(ids[1]).unwrap().info();
        assert!(first.playing);
        assert!(first.position_tick > 0);
        assert!(!second.playing);
        assert_eq!(second.position_tick, 0);
        state.project_windows.activate(ids[0]).unwrap();
        assert_eq!(state.project_windows.active_id(), Some(ids[0]));
    }

    #[test]
    fn a_note_can_be_added_undone_and_redone() {
        let mut state = EditorState::demo();
        let before = state.editor.notes().len();
        state.add_note();
        assert_eq!(state.editor.notes().len(), before + 1);
        assert!(state.can_undo());
        assert!(state.undo());
        assert_eq!(state.editor.notes().len(), before);
        assert!(state.can_redo());
        assert!(state.redo());
        assert_eq!(state.editor.notes().len(), before + 1);
    }

    #[test]
    fn undo_restores_a_burned_pattern_and_its_clip() {
        let mut state = EditorState::demo();
        let patterns = state.project.bank().len();
        let clips = state.project.arrangement().clips().len();
        state.commit("Burn rack pattern");
        let id = state
            .rack
            .burn_into(state.project.bank_mut(), "Undo burn")
            .unwrap();
        let start = 4 * rustdaw_playlist::BAR_TICKS;
        state
            .project
            .arrangement_mut()
            .add_clip(
                rustdaw_sequencer::pattern::Clip::new(
                    id,
                    0,
                    start,
                    rustdaw_sequencer::BAR_TICKS,
                    0,
                )
                .unwrap(),
            )
            .unwrap();
        assert_eq!(state.project.bank().len(), patterns + 1);
        assert_eq!(state.project.arrangement().clips().len(), clips + 1);
        assert!(state.undo());
        assert_eq!(state.project.bank().len(), patterns);
        assert_eq!(state.project.arrangement().clips().len(), clips);
        assert!(state.redo());
        assert_eq!(state.project.bank().len(), patterns + 1);
        assert_eq!(state.project.arrangement().clips().len(), clips + 1);
    }

    #[test]
    fn undo_also_restores_automation_points() {
        let mut state = EditorState::demo();
        let before = state.automation.points().len();
        state.commit("Add automation point");
        state.automation.add_point(48, 0.6).unwrap();
        assert_eq!(state.automation.points().len(), before + 1);
        assert!(state.undo());
        assert_eq!(state.automation.points().len(), before);
        assert!(state.redo());
        assert_eq!(state.automation.points().len(), before + 1);
    }

    #[test]
    fn undo_also_restores_step_edits() {
        let mut state = EditorState::demo();
        let before = state.steps.row(0).unwrap().steps[1].on;
        state.commit("Toggle step");
        state.steps.toggle(0, 1).unwrap();
        assert_ne!(state.steps.row(0).unwrap().steps[1].on, before);
        assert!(state.undo());
        assert_eq!(state.steps.row(0).unwrap().steps[1].on, before);
    }

    #[test]
    fn note_editing_selects_moves_resizes_and_duplicates() {
        let mut state = EditorState::demo();
        let before = state.editor.notes().len();
        state.select_note(0);
        assert_eq!(state.editor.move_selected(24, 2), 1);
        state.select_note(0);
        assert_eq!(state.editor.resize_selected(12), 1);
        state.select_note(0);
        let length = state.editor.notes().get(0).map(|note| note.length);
        assert!(length.is_some_and(|length| length >= 36));
        state.select_note(0);
        assert_eq!(state.editor.duplicate_selected(48, 0), 1);
        assert_eq!(state.editor.notes().len(), before + 1);
        state.select_note(0);
        assert_eq!(state.editor.delete_selected(), 1);
        assert_eq!(state.editor.notes().len(), before);
    }

    #[test]
    fn velocity_lane_tracks_selected_note_velocity() {
        let mut state = EditorState::demo();
        state.select_note(1);
        assert_eq!(state.editor.set_selected_velocity(42), Ok(1));
        state.refresh_velocity();
        assert_eq!(state.velocity.values()[1], 42);
        state.velocity.set(1, 99).unwrap();
        assert_eq!(state.velocity.values()[1], 99);
    }

    #[test]
    fn cc_lane_adds_ordered_points() {
        let mut state = EditorState::demo();
        state.cc.add(200, 20).unwrap();
        state.cc.add(150, 60).unwrap();
        assert_eq!(state.cc.value_at(160), Some(60));
        assert_eq!(state.cc.value_at(250), Some(20));
    }

    #[test]
    fn step_grid_toggles_and_burns_a_pattern() {
        let mut state = EditorState::demo();
        assert!(state.steps.toggle(0, 1).unwrap());
        assert!(state.steps.row(0).unwrap().steps[1].on);
        let before = state.bank.len();
        let id = state
            .steps
            .burn_to_pattern(&mut state.bank, "test")
            .unwrap();
        assert_eq!(state.bank.len(), before + 1);
        assert!(state
            .bank
            .get(id)
            .is_some_and(|pattern| !pattern.notes.is_empty()));
    }
}
