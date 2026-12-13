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
use egui::{Align2, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, Vec2};
use fl_theme as fl;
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
mod fl_theme;
mod settings;

use audio::LiveAudio;
use settings::UiSettings;

const KEY_ROWS: i32 = 128;

/// One mixer strip's project values, copied before the UI borrows `self`.
type MixerTrackRow = (usize, u32, String, String, f32, i8, bool, bool);

/// Browser tab in the FL-style tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserTab {
    /// Every folder.
    All,
    /// Project tracks and patterns.
    Project,
    /// Scanned plugins.
    Plugins,
    /// Instruments on the project tracks.
    Presets,
    /// Audio files.
    Sounds,
    /// Starred selection.
    Starred,
}

impl BrowserTab {
    const ALL: [Self; 6] = [
        Self::All,
        Self::Project,
        Self::Plugins,
        Self::Presets,
        Self::Sounds,
        Self::Starred,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Project => "PROJECT",
            Self::Plugins => "PLUGINS",
            Self::Presets => "PRESETS",
            Self::Sounds => "SOUNDS",
            Self::Starred => "STARRED",
        }
    }
}

/// Playlist snap grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapGrid {
    /// No snapping.
    Off,
    /// One bar.
    Bar,
    /// One beat.
    Beat,
    /// One sixteenth.
    Sixteenth,
}

impl SnapGrid {
    const ALL: [Self; 4] = [Self::Off, Self::Bar, Self::Beat, Self::Sixteenth];

    const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Bar => "1 Bar",
            Self::Beat => "1/4 Beat",
            Self::Sixteenth => "1/16 Step",
        }
    }

    const fn ticks(self) -> Tick {
        match self {
            Self::Off => 1,
            Self::Bar => rustdaw_sequencer::BAR_TICKS,
            Self::Beat => rustdaw_sequencer::PPQ as Tick,
            Self::Sixteenth => TICKS_PER_STEP as Tick,
        }
    }
}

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
    /// Path typed in the open project dialog.
    open_path: String,
    /// True while the open project dialog is open.
    open_dialog: bool,
    /// Last open failure, shown inside the dialog.
    open_error: String,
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
    /// Browser tab, retained while the window stays open.
    browser_tab: BrowserTab,
    /// Playlist snap selector.
    snap: SnapGrid,
    /// Playlist horizontal zoom, 1 is the whole song.
    playlist_zoom: f32,
    /// First visible playlist tick at zoom above one.
    playlist_scroll: Tick,
    /// Show the channel rack beside the playlist.
    show_channel_rack: bool,
    /// Header-only channel rack.
    rack_minimized: bool,
    /// Channel rack swing knob.
    rack_swing: f32,
    /// Channel rack note length knob, as a percent of one step.
    rack_step_length: f32,
    /// Decoded peaks for the browser preview.
    browser_waveform: Vec<f32>,
    /// Active browser filter chip.
    browser_filter: u8,
    /// Smoothed editor frame load for the CPU readout.
    frame_cpu: f32,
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
            open_path: "projects/osamason-beat.json".to_string(),
            open_dialog: false,
            open_error: String::new(),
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
            tab: EditorTab::Playlist,
            show_browser: true,
            show_inspector: false,
            show_status: true,
            selected_track: 0,
            master_peak: 0.0,
            master_rms: 0.0,
            status: "Double-click an insert to open its editor. Drag clips in the playlist. Space plays."
                .to_string(),
            browser_tab: BrowserTab::All,
            snap: SnapGrid::Sixteenth,
            playlist_zoom: 1.0,
            playlist_scroll: 0,
            show_channel_rack: true,
            rack_minimized: false,
            rack_swing: 0.0,
            rack_step_length: 50.0,
            browser_waveform: Vec::new(),
            browser_filter: 0,
            frame_cpu: 0.0,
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
    fn pump_plugin_editor(&mut self) {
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
    fn poll_stem_export(&mut self) {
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
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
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
    fn poll_export(&mut self) {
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
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    /// Native file dialogs. They use typed paths, so no extra GUI dependency.
    fn file_dialogs(&mut self, ctx: &egui::Context) {
        if self.open_dialog {
            let mut open = true;
            egui::Window::new("Open Project")
                .collapsible(false)
                .resizable(false)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label("RustDAW project (.json)");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.open_path)
                            .desired_width(460.0)
                            .hint_text("projects/osamason-beat.json"),
                    );
                    ui.label(
                        "The project loads into the panels and the active window. Space plays it.",
                    );
                    if !self.open_error.is_empty() {
                        ui.label(egui::RichText::new(&self.open_error).color(fl::ORANGE));
                    }
                    let folder = std::env::current_dir()
                        .map_or_else(|_| "unknown".to_string(), |path| path.display().to_string());
                    ui.label(
                        egui::RichText::new(format!("Working folder: {folder}"))
                            .size(9.0)
                            .color(fl::MUTED),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Open").clicked() {
                            let path = self.open_path.clone();
                            self.open_project_path(&path);
                        }
                        if ui.button("Cancel").clicked() {
                            self.open_dialog = false;
                        }
                    });
                });
            if !open {
                self.open_dialog = false;
            }
        }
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

    /// Load a saved project, show it in the panels, and rebuild the active
    /// window session so Play hears the file. The path is read from the
    /// working directory of the editor.
    fn open_project_path(&mut self, path: &str) {
        let path = path.trim();
        if path.is_empty() {
            self.open_failed("Type the path of a project file");
            return;
        }
        let project = match rustdaw_project::Project::load(path) {
            Ok(project) => project,
            Err(error) => {
                self.open_failed(&format!("{path}: {error}"));
                return;
            }
        };
        let Some(window_id) = self.project_windows.active_id() else {
            self.open_failed("No project window is open");
            return;
        };
        // Build the new session before the editor shows the file. A project
        // that cannot load leaves the old project and transport in place.
        if let Err(error) = self
            .project_windows
            .replace_project(window_id, project.clone())
        {
            self.open_failed(&format!("{path}: {error}"));
            return;
        }
        self.audio = None;
        let before = self.snapshot();
        self.project = project;
        self.bank = self.project.bank().clone();
        self.selected_track = 0;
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
        self.history.commit("Open project", before);
        if let Some(id) = self.pattern_id {
            if let Err(error) = self.rack.select_pattern(self.project.bank(), id) {
                self.open_dialog = false;
                self.tab = EditorTab::Playlist;
                self.status =
                    format!("Opened {path}, but the channel rack was not loaded: {error}");
                return;
            }
        }
        let bpm = self
            .project
            .tempo()
            .points()
            .first()
            .map_or(120.0, |point| point.bpm);
        self.open_error.clear();
        self.open_dialog = false;
        self.tab = EditorTab::Playlist;
        self.status = format!(
            "Opened {path}: {bpm:.0} BPM, {} track(s), {} pattern(s), {} clip(s)",
            self.project.tracks().len(),
            self.project.bank().patterns().len(),
            self.project.arrangement().clips().len()
        );
    }

    /// Report an open failure in the dialog and the status bar.
    fn open_failed(&mut self, message: &str) {
        self.open_error = message.to_string();
        self.status = format!("Open failed: {message}");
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

    /// True when moving content needs a periodic frame: the transport, an
    /// export worker or a hosted plugin editor. A still window repaints only
    /// when egui receives input.
    fn needs_periodic_repaint(&self) -> bool {
        let transport = self.project_windows.any_transport_active();
        let vendor_editor = self
            .audio
            .as_ref()
            .is_some_and(LiveAudio::has_insert_editor)
            || self
                .project_windows
                .active()
                .is_some_and(|window| window.session().insert_editor_open());
        transport || vendor_editor || self.export_job.is_some() || self.stem_job.is_some()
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

    /// Apply the fixed FL Studio palette and compact control metrics.
    fn apply_theme(&self, ctx: &egui::Context) {
        fl::apply(ctx);
    }

    /// Bars, beats and ticks from the live playhead.
    fn time_position(&self) -> String {
        let tick = self.active_position().max(0);
        let bar_ticks = rustdaw_sequencer::BAR_TICKS;
        let bar = tick / bar_ticks + 1;
        let beat = (tick % bar_ticks) / rustdaw_sequencer::PPQ + 1;
        let sub = tick % rustdaw_sequencer::PPQ;
        format!("{bar}:{beat}:{sub:03}")
    }

    /// Approximate memory held by project samples, notes and plugin state.
    fn memory_mb(&self) -> f32 {
        let audio = self
            .project
            .audio_clips()
            .iter()
            .map(|clip| {
                clip.source
                    .frames()
                    .saturating_mul(clip.source.channels())
                    .saturating_mul(4)
            })
            .sum::<usize>();
        let notes = self
            .project
            .bank()
            .patterns()
            .iter()
            .map(|pattern| pattern.notes.len().saturating_mul(48))
            .sum::<usize>();
        let state = self
            .project
            .plugins()
            .iter()
            .map(|plugin| plugin.state.len())
            .sum::<usize>();
        (audio.saturating_add(notes).saturating_add(state) + 64 * 1024 * 1024) as f32
            / (1024.0 * 1024.0)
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

    /// Dark display cell used for tempo and time readouts.
    fn fl_display(ui: &mut egui::Ui, label: &str, value: &str, width: f32, big: bool) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, 2.0, fl::DEEP);
        painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
        painter.text(
            Pos2::new(rect.left() + 5.0, rect.top() + 3.0),
            Align2::LEFT_TOP,
            label,
            FontId::proportional(7.5),
            fl::MUTED,
        );
        painter.text(
            Pos2::new(rect.left() + 5.0, rect.bottom() - 4.0),
            Align2::LEFT_BOTTOM,
            value,
            FontId::monospace(if big { 18.0 } else { 13.0 }),
            fl::ORANGE_LIGHT,
        );
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let playing = self
            .project_windows
            .active()
            .is_some_and(|window| window.info().playing);
        let recording = self
            .project_windows
            .active()
            .is_some_and(|window| window.info().recording);
        ui.horizontal(|ui| {
            let (logo, _) = ui.allocate_exact_size(Vec2::new(78.0, 36.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(logo, 2.0, Color32::from_rgb(0x20, 0x20, 0x20));
            painter.rect_stroke(logo, 2.0, Stroke::new(1.0_f32, fl::BORDER));
            painter.text(
                Pos2::new(logo.left() + 7.0, logo.top() + 6.0),
                Align2::LEFT_TOP,
                "RUST",
                FontId::monospace(13.0),
                fl::WHITE,
            );
            painter.text(
                Pos2::new(logo.left() + 7.0, logo.top() + 19.0),
                Align2::LEFT_TOP,
                "DAW",
                FontId::monospace(11.0),
                fl::ORANGE,
            );
            painter.text(
                Pos2::new(logo.right() - 5.0, logo.bottom() - 3.0),
                Align2::RIGHT_BOTTOM,
                "FL SKIN",
                FontId::proportional(6.5),
                fl::MUTED,
            );
            ui.add_space(2.0);
            if fl::transport_button(ui, fl::TransportIcon::Play, playing).clicked() {
                self.toggle_play();
            }
            if fl::transport_button(ui, fl::TransportIcon::Stop, false).clicked() {
                self.stop_active();
            }
            if fl::transport_button(ui, fl::TransportIcon::Record, recording).clicked() {
                self.record_active();
            }
            ui.add_space(4.0);
            if fl::chip(ui, "PAT", self.tab == EditorTab::Rack).clicked() {
                self.tab = EditorTab::Rack;
                self.show_channel_rack = true;
                self.rack_minimized = false;
            }
            if fl::chip(ui, "SONG", self.tab == EditorTab::Playlist).clicked() {
                self.tab = EditorTab::Playlist;
                self.show_channel_rack = true;
                self.rack_minimized = false;
            }
            let bpm = self
                .project
                .tempo()
                .points()
                .first()
                .map_or(120.0, |point| point.bpm);
            Self::fl_display(ui, "TEMPO", &format!("{bpm:.2}"), 74.0, true);
            Self::fl_display(ui, "BAR : BEAT : TICK", &self.time_position(), 102.0, false);
            ui.label(egui::RichText::new("SNAP").size(8.0).color(fl::MUTED));
            egui::ComboBox::from_id_source("fl-snap")
                .width(80.0)
                .selected_text(self.snap.label())
                .show_ui(ui, |ui| {
                    for snap in SnapGrid::ALL {
                        ui.selectable_value(&mut self.snap, snap, snap.label());
                    }
                });
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                let mut master = self.project.mixer().master.gain_db;
                let response = fl::knob(ui, &mut master, -60.0..=12.0, "MASTER", 30.0, 0.0);
                if response.drag_started() {
                    self.commit("Master gain");
                }
                if response.changed() {
                    self.set_master_gain(master);
                }
                fl::bar_meter(ui, "MEM", self.memory_mb() / 2048.0, 68.0, fl::BLUE);
                fl::bar_meter(ui, "CPU", self.frame_cpu, 68.0, fl::GREEN);
            });
        });
        ui.horizontal(|ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Open Project...").clicked() {
                    self.open_error.clear();
                    self.open_dialog = true;
                    ui.close_menu();
                }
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
            ui.menu_button("Edit", |ui| {
                for (label, action) in [
                    ("Add note", 0_u8),
                    ("Delete selected", 1),
                    ("Duplicate", 2),
                    ("Move +1/16", 3),
                    ("Resize +1/16", 4),
                    ("Transpose +12", 5),
                ] {
                    if ui.button(label).clicked() {
                        match action {
                            0 => self.add_note(),
                            1 => self.delete_selected(),
                            2 => self.duplicate_selected(),
                            3 => self.move_selected(),
                            4 => self.resize_selected(),
                            _ => self.transpose_selected(),
                        }
                        ui.close_menu();
                    }
                }
            });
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
                ui.label("FL Studio orange skin");
                if ui.button("Reset panel layout").clicked() {
                    self.settings = UiSettings::default();
                    self.show_browser = true;
                    self.show_inspector = false;
                    self.show_status = true;
                    self.save_settings();
                    ui.close_menu();
                }
            });
            ui.separator();
            if ui
                .add_enabled(self.can_undo(), egui::Button::new("UNDO"))
                .clicked()
            {
                self.undo();
            }
            if ui
                .add_enabled(self.can_redo(), egui::Button::new("REDO"))
                .clicked()
            {
                self.redo();
            }
            ui.separator();
            egui::ScrollArea::horizontal()
                .id_source("fl-view-tabs")
                .max_width(610.0)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (tab, label) in [
                            (EditorTab::Playlist, "PLAYLIST"),
                            (EditorTab::Rack, "CHANNEL RACK"),
                            (EditorTab::PianoRoll, "PIANO ROLL"),
                            (EditorTab::Steps, "STEP SEQ"),
                            (EditorTab::Mixer, "MIXER"),
                            (EditorTab::Plugins, "PLUGINS"),
                            (EditorTab::Automation, "AUTOMATION"),
                            (EditorTab::Samples, "SAMPLES"),
                        ] {
                            if fl::view_tab(ui, label, self.tab == tab).clicked() {
                                self.tab = tab;
                                if tab == EditorTab::Rack || tab == EditorTab::Playlist {
                                    self.show_channel_rack = true;
                                    self.rack_minimized = false;
                                }
                            }
                        }
                    });
                });
        });
    }

    /// Re-decode a short preview and cache its waveform peaks.
    fn refresh_browser_waveform(&mut self, index: usize) {
        self.browser_waveform = self
            .browser
            .preview(index, 8_000)
            .map_or_else(|_| Vec::new(), |preview| preview.peaks(96));
    }

    /// Left panel: FL browser tabs, collapsible folders and sound preview.
    fn browser_panel(&mut self, ui: &mut egui::Ui) {
        fl::header_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("BROWSER")
                        .size(10.0)
                        .strong()
                        .color(fl::WHITE),
                );
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!("{} FILES", self.browser.entries().len()))
                            .size(7.5)
                            .color(fl::MUTED),
                    );
                });
            });
        });
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            for tab in BrowserTab::ALL {
                let width = (tab.label().len() as f32 * 5.1 + 7.0).max(31.0);
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::click());
                let painter = ui.painter();
                let active = self.browser_tab == tab;
                painter.rect_filled(
                    rect,
                    1.0,
                    if active {
                        fl::ORANGE
                    } else if response.hovered() {
                        fl::PANEL_LIGHT
                    } else {
                        fl::HEADER
                    },
                );
                painter.rect_stroke(rect, 1.0, Stroke::new(1.0_f32, fl::BORDER));
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    tab.label(),
                    FontId::proportional(7.5),
                    if active { Color32::BLACK } else { fl::MUTED },
                );
                if response.clicked() {
                    self.browser_tab = tab;
                }
            }
        });
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 60.0).max(80.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.folder_input)
                    .desired_width(width)
                    .font(FontId::proportional(9.0)),
            );
            if fl::chip(ui, "SCAN", false).clicked() {
                match SampleBrowser::new(&self.folder_input) {
                    Ok(browser) => {
                        let count = browser.entries().len();
                        self.browser = browser;
                        self.selected_sample = None;
                        self.browser_waveform.clear();
                        self.browser_status = format!("{count} audio file(s)");
                    }
                    Err(error) => self.browser_status = error.to_string(),
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (index, label) in ["GENRE", "INSTRUMENT", "ONE-SHOT", "LOOP"]
                .into_iter()
                .enumerate()
            {
                if fl::chip(ui, label, self.browser_filter == index as u8 + 1).clicked() {
                    self.browser_filter = if self.browser_filter == index as u8 + 1 {
                        0
                    } else {
                        index as u8 + 1
                    };
                }
            }
        });
        fl::separator(ui);
        let entries = self.browser.entries().to_vec();
        let plugins = self.plugins.clone();
        let patterns: Vec<(u32, String)> = self
            .project
            .bank()
            .patterns()
            .iter()
            .map(|pattern| (pattern.id, pattern.name.clone()))
            .collect();
        let tracks: Vec<(usize, String, String)> = self
            .project
            .tracks()
            .iter()
            .enumerate()
            .map(|(index, track)| (index, track.name.clone(), track.instrument.clone()))
            .collect();
        let show_project = matches!(self.browser_tab, BrowserTab::All | BrowserTab::Project);
        let show_sounds = matches!(self.browser_tab, BrowserTab::All | BrowserTab::Sounds);
        let show_plugins = matches!(self.browser_tab, BrowserTab::All | BrowserTab::Plugins);
        let show_presets = matches!(self.browser_tab, BrowserTab::All | BrowserTab::Presets);
        let preview_height = 132.0;
        let scroll_height = (ui.available_height() - preview_height).max(120.0);
        egui::ScrollArea::vertical()
            .id_source("fl-browser-tree")
            .max_height(scroll_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.browser_tab == BrowserTab::Starred {
                    if let Some(index) = self.selected_sample {
                        if let Some(entry) = entries.get(index) {
                            let _ = ui.selectable_label(true, format!("* {}", entry.name));
                        }
                    } else {
                        ui.label(
                            egui::RichText::new("No starred sample.")
                                .size(9.0)
                                .color(fl::MUTED),
                        );
                    }
                    return;
                }
                if show_project {
                    egui::CollapsingHeader::new(
                        egui::RichText::new("Project").size(9.5).color(fl::WHITE),
                    )
                    .default_open(true)
                    .show(ui, |ui| {
                        for (id, name) in &patterns {
                            let selected = self.rack.pattern() == Some(*id);
                            if ui
                                .selectable_label(selected, format!("PAT  {id}: {name}"))
                                .clicked()
                            {
                                self.load_rack_pattern(*id);
                            }
                        }
                        for (index, name, instrument) in &tracks {
                            let selected = self.selected_track == *index;
                            if ui
                                .selectable_label(selected, format!("CH   {name} - {instrument}"))
                                .clicked()
                            {
                                self.selected_track = *index;
                            }
                        }
                    });
                }
                if show_sounds {
                    egui::CollapsingHeader::new(
                        egui::RichText::new("Packs / Audio clips")
                            .size(9.5)
                            .color(fl::WHITE),
                    )
                    .default_open(true)
                    .show(ui, |ui| {
                        if entries.is_empty() {
                            ui.label(
                                egui::RichText::new("No WAV, FLAC or MP3 files.")
                                    .size(9.0)
                                    .color(fl::MUTED),
                            );
                        }
                        for (index, entry) in entries.iter().enumerate() {
                            let label = format!("~  {}", entry.name);
                            if ui
                                .selectable_label(self.selected_sample == Some(index), label)
                                .clicked()
                            {
                                self.selected_sample = Some(index);
                                self.refresh_browser_waveform(index);
                                self.audition(index);
                            }
                        }
                    });
                }
                if show_presets {
                    egui::CollapsingHeader::new(
                        egui::RichText::new("Presets / Instruments")
                            .size(9.5)
                            .color(fl::WHITE),
                    )
                    .default_open(true)
                    .show(ui, |ui| {
                        for (index, name, instrument) in &tracks {
                            if ui
                                .selectable_label(false, format!("[] {name} / {instrument}"))
                                .clicked()
                            {
                                self.selected_track = *index;
                            }
                        }
                    });
                }
                if show_plugins {
                    egui::CollapsingHeader::new(
                        egui::RichText::new(format!("Plugins ({})", plugins.len()))
                            .size(9.5)
                            .color(fl::WHITE),
                    )
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if fl::chip(ui, "SCAN VST3", false).clicked() {
                                self.scan_plugins();
                            }
                            if fl::chip(ui, "OPEN", false).clicked() {
                                self.tab = EditorTab::Plugins;
                            }
                        });
                        if plugins.is_empty() {
                            ui.label(
                                egui::RichText::new("None scanned yet.")
                                    .size(9.0)
                                    .color(fl::MUTED),
                            );
                        }
                        for (index, plugin) in plugins.iter().enumerate() {
                            let label = format!("FX  {}  {:?}", plugin.name, plugin.kind);
                            if ui.selectable_label(false, label).clicked() {
                                self.load_plugin(index);
                            }
                        }
                    });
                }
            });
        fl::separator(ui);
        ui.label(egui::RichText::new("PREVIEW").size(8.0).color(fl::MUTED));
        let (wave_rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(wave_rect, 2.0, fl::DEEP);
        painter.rect_stroke(wave_rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
        let middle = wave_rect.center().y;
        painter.line_segment(
            [
                Pos2::new(wave_rect.left() + 2.0, middle),
                Pos2::new(wave_rect.right() - 2.0, middle),
            ],
            Stroke::new(1.0_f32, fl::GRID),
        );
        if self.browser_waveform.is_empty() {
            painter.text(
                wave_rect.center(),
                Align2::CENTER_CENTER,
                "SELECT A SAMPLE",
                FontId::proportional(8.0),
                fl::MUTED,
            );
        } else {
            let width = wave_rect.width() - 4.0;
            let count = self.browser_waveform.len().max(1);
            for (index, peak) in self.browser_waveform.iter().enumerate() {
                let x = wave_rect.left() + 2.0 + index as f32 / count as f32 * width;
                let height =
                    (peak * wave_rect.height() * 0.46).clamp(0.5, wave_rect.height() * 0.46);
                painter.line_segment(
                    [Pos2::new(x, middle - height), Pos2::new(x, middle + height)],
                    Stroke::new(1.0_f32, fl::ORANGE_LIGHT),
                );
            }
        }
        ui.horizontal(|ui| {
            let selected = self.selected_sample;
            if fl::chip(ui, "PLAY", selected.is_some()).clicked() {
                if let Some(index) = selected {
                    self.refresh_browser_waveform(index);
                    self.audition(index);
                }
            }
            if fl::chip(ui, "STOP", false).clicked() {
                self.stop_preview();
            }
            ui.label(
                egui::RichText::new(&self.browser_status)
                    .size(7.5)
                    .color(fl::MUTED),
            );
        });
    }

    /// Right panel: the selected track and the project summary.
    fn inspector_panel(&mut self, ui: &mut egui::Ui) {
        fl::header_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("INSPECTOR")
                        .size(10.0)
                        .strong()
                        .color(fl::WHITE),
                );
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if fl::mini_button(ui, "x", true).clicked() {
                        self.show_inspector = false;
                        self.save_settings();
                    }
                });
            });
        });
        ui.add_space(3.0);
        ui.label(
            egui::RichText::new(self.project.name())
                .size(11.0)
                .color(fl::ORANGE_LIGHT),
        );
        ui.label(
            egui::RichText::new(format!(
                "{} TRACKS   {} PATTERNS",
                self.project.tracks().len(),
                self.project.bank().patterns().len()
            ))
            .size(8.0)
            .color(fl::MUTED),
        );
        fl::separator(ui);
        fl::section(ui, "TRACKS");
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
        fl::separator(ui);
        fl::section(ui, "SELECTED CHANNEL");
        if let Some(track) = self.project.tracks().get(self.selected_track) {
            ui.label(egui::RichText::new(&track.name).size(11.0).color(fl::WHITE));
            ui.label(
                egui::RichText::new(format!("{:.1} dB   PAN {:+}", track.gain_db, track.pan))
                    .size(9.0)
                    .color(fl::TEXT),
            );
            ui.label(
                egui::RichText::new(if track.mute {
                    "MUTED"
                } else if track.solo {
                    "SOLO"
                } else {
                    "AUDIBLE"
                })
                .size(8.5)
                .color(if track.mute { fl::RED } else { fl::GREEN }),
            );
            ui.label(
                egui::RichText::new(format!("INSTRUMENT  {}", track.instrument))
                    .size(8.5)
                    .color(fl::MUTED),
            );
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
        fl::header_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("PLUGIN DATABASE")
                        .size(10.0)
                        .strong()
                        .color(fl::WHITE),
                );
                ui.label(
                    egui::RichText::new(format!("{} SCANNED", self.plugins.len()))
                        .size(8.0)
                        .color(fl::ORANGE_LIGHT),
                );
            });
        });
        ui.horizontal(|ui| {
            ui.label("Scan folder");
            ui.add(
                egui::TextEdit::singleline(&mut self.plugin_root)
                    .desired_width((ui.available_width() - 90.0).max(180.0)),
            );
            if fl::chip(ui, "SCAN", false).clicked() {
                self.scan_plugins();
            }
        });
        ui.label(
            egui::RichText::new(&self.plugin_status)
                .size(8.0)
                .color(fl::MUTED),
        );
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "LOAD TARGET  TRACK {}  {}",
                    self.selected_track + 1,
                    self.project
                        .tracks()
                        .get(self.selected_track)
                        .map_or("none", |track| track.name.as_str())
                ))
                .size(8.0)
                .color(fl::MUTED),
            );
            if fl::chip(ui, "REMOVE LAST", false).clicked() {
                self.remove_last_insert();
            }
            if fl::chip(ui, "REMOVE TRACK", false).clicked() {
                self.remove_track_plugins();
            }
        });
        fl::separator(ui);
        let plugins = self.plugins.clone();
        egui::ScrollArea::vertical()
            .id_source("fl-plugin-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if plugins.is_empty() {
                    ui.label(
                        egui::RichText::new("No plugin scanned yet.")
                            .size(9.0)
                            .color(fl::MUTED),
                    );
                }
                for (index, plugin) in plugins.iter().enumerate() {
                    let (row, response) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::click());
                    let painter = ui.painter();
                    painter.rect_filled(
                        row,
                        1.0,
                        if response.hovered() {
                            fl::PANEL_LIGHT
                        } else {
                            fl::ROW
                        },
                    );
                    painter.text(
                        Pos2::new(row.left() + 6.0, row.center().y),
                        Align2::LEFT_CENTER,
                        &plugin.name,
                        FontId::proportional(9.5),
                        fl::WHITE,
                    );
                    painter.text(
                        Pos2::new(row.right() - 6.0, row.center().y),
                        Align2::RIGHT_CENTER,
                        format!("{:?}", plugin.kind),
                        FontId::proportional(7.5),
                        fl::MUTED,
                    );
                    if response.clicked() {
                        self.load_plugin(index);
                    }
                    response.on_hover_text(plugin.path.display().to_string());
                }
            });
    }

    /// Painted FL mixer: numbered strips, send menus and a wide master strip.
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
        fl::header_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("MIXER")
                        .size(10.0)
                        .strong()
                        .color(fl::WHITE),
                );
                ui.label(egui::RichText::new("MASTER").size(8.0).color(fl::ORANGE));
                ui.label(egui::RichText::new("CURRENT").size(8.0).color(fl::MUTED));
                if let Some((_, _, name, _, _, _, _, _)) = tracks.get(self.selected_track) {
                    ui.label(egui::RichText::new(name).size(8.5).color(fl::ORANGE_LIGHT));
                }
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new("ROUTING  1 > 2 > 3 > MASTER")
                            .size(7.5)
                            .color(fl::MUTED),
                    );
                });
            });
        });
        let track_count = tracks.len();
        let fader_height = (ui.available_height() - 158.0).clamp(48.0, 132.0);
        let inserts_height = (ui.available_height() - fader_height - 92.0).clamp(12.0, 32.0);
        egui::ScrollArea::horizontal()
            .id_source("fl-mixer-strips")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(52.0);
                        ui.add_space(18.0);
                        ui.label(egui::RichText::new("MASTER").size(7.5).color(fl::ORANGE));
                        ui.label(egui::RichText::new("CURRENT").size(7.5).color(fl::MUTED));
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(format!("{}/10", self.selected_track + 1))
                                .size(7.0)
                                .color(fl::MUTED),
                        );
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.set_width(142.0);
                        let (header, _) =
                            ui.allocate_exact_size(Vec2::new(142.0, 17.0), Sense::hover());
                        let painter = ui.painter();
                        painter.rect_filled(header, 1.0, fl::ORANGE);
                        painter.text(
                            Pos2::new(header.left() + 5.0, header.center().y),
                            Align2::LEFT_CENTER,
                            "MASTER",
                            FontId::monospace(9.0),
                            Color32::BLACK,
                        );
                        painter.text(
                            Pos2::new(header.right() - 4.0, header.center().y),
                            Align2::RIGHT_CENTER,
                            "OUT",
                            FontId::proportional(7.0),
                            Color32::BLACK,
                        );
                        ui.label(egui::RichText::new("Master bus").size(7.5).color(fl::WHITE));
                        let mut gain = master.gain_db;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            let response = fl::fader(ui, &mut gain, fader_height);
                            if response.drag_started() {
                                self.commit("Master gain");
                            }
                            if response.changed() {
                                self.set_master_gain(gain);
                            }
                            fl::meter(ui, self.master_peak, self.master_rms, fader_height);
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new("LIMITER").size(7.0).color(fl::MUTED));
                                let mut limiter = master.limiter_enabled;
                                if fl::round_toggle(ui, "L", limiter, fl::GREEN).clicked() {
                                    limiter = !limiter;
                                    self.commit("Master limiter");
                                    self.set_master_limiter(limiter);
                                }
                                let mut ceiling = master.limiter_ceiling_db;
                                let response =
                                    fl::knob(ui, &mut ceiling, -30.0..=0.0, "CEIL", 26.0, 0.0);
                                if response.drag_started() {
                                    self.commit("Master ceiling");
                                }
                                if response.changed() {
                                    self.set_master_limiter_ceiling(ceiling);
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{track_count} TRACKS"))
                                    .size(7.0)
                                    .color(fl::MUTED),
                            );
                            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(
                                    egui::RichText::new("A1-A5 RETURNS")
                                        .size(6.5)
                                        .color(fl::MUTED),
                                );
                            });
                        });
                    });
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
                                    || format!("IN: {}", plugin.name),
                                    |slot| format!("{}: {}", slot + 1, plugin.name),
                                );
                                (plugin.name.clone(), plugin.insert, label)
                            })
                            .collect();
                        ui.vertical(|ui| {
                            ui.set_width(76.0);
                            let (header, header_response) =
                                ui.allocate_exact_size(Vec2::new(76.0, 17.0), Sense::click());
                            let painter = ui.painter();
                            painter.rect_filled(
                                header,
                                1.0,
                                if self.selected_track == index {
                                    fl::ORANGE
                                } else {
                                    Color32::from_rgb(0x26, 0x26, 0x26)
                                },
                            );
                            painter.rect_stroke(header, 1.0, Stroke::new(1.0_f32, fl::BORDER));
                            painter.text(
                                Pos2::new(header.left() + 4.0, header.center().y),
                                Align2::LEFT_CENTER,
                                format!("{:02}", index + 1),
                                FontId::monospace(9.0),
                                if self.selected_track == index {
                                    Color32::BLACK
                                } else {
                                    fl::ORANGE_LIGHT
                                },
                            );
                            painter.text(
                                Pos2::new(header.right() - 3.0, header.center().y),
                                Align2::RIGHT_CENTER,
                                instrument,
                                FontId::proportional(6.5),
                                if self.selected_track == index {
                                    Color32::BLACK
                                } else {
                                    fl::MUTED
                                },
                            );
                            if header_response.clicked() {
                                self.selected_track = index;
                            }
                            ui.label(egui::RichText::new(&name).size(7.5).color(
                                if self.selected_track == index {
                                    fl::WHITE
                                } else {
                                    fl::TEXT
                                },
                            ));
                            let mut pan_value = f32::from(pan);
                            let response = ui.allocate_ui_with_layout(
                                Vec2::new(76.0, 35.0),
                                Layout::top_down(egui::Align::Center),
                                |ui| fl::knob(ui, &mut pan_value, -64.0..=64.0, "PAN", 24.0, 0.0),
                            );
                            let response = response.inner;
                            if response.drag_started() {
                                self.commit("Mixer pan");
                            }
                            if response.changed() {
                                self.set_track_mixer(
                                    index,
                                    gain_db,
                                    pan_value.round() as i8,
                                    mute,
                                    solo,
                                );
                            }
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                let mut gain = gain_db;
                                let fader = fl::fader(ui, &mut gain, fader_height);
                                if fader.drag_started() {
                                    self.commit("Mixer gain");
                                }
                                if fader.changed() {
                                    self.set_track_mixer(index, gain, pan, mute, solo);
                                }
                                fl::meter(ui, peak, rms, fader_height);
                            });
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                if fl::round_toggle(ui, "M", mute, fl::YELLOW).clicked() {
                                    self.commit("Mixer mute");
                                    self.set_track_mixer(index, gain_db, pan, !mute, solo);
                                }
                                if fl::round_toggle(ui, "S", solo, fl::GREEN).clicked() {
                                    self.commit("Mixer solo");
                                    self.set_track_mixer(index, gain_db, pan, mute, !solo);
                                }
                                ui.menu_button("SND", |ui| {
                                    ui.label(
                                        egui::RichText::new("SEND BUSES")
                                            .size(8.5)
                                            .color(fl::ORANGE),
                                    );
                                    for (bus, value) in sends.iter().enumerate() {
                                        let mut level = *value;
                                        if fl::mini_slider(
                                            ui,
                                            &mut level,
                                            &format!("A{}", bus + 1),
                                            96.0,
                                        )
                                        .changed()
                                        {
                                            self.set_send(index, bus, level);
                                        }
                                    }
                                });
                            });
                            ui.add_space(1.0);
                            egui::ScrollArea::vertical()
                                .id_source(("mixer-inserts", index))
                                .max_height(inserts_height)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    if inserts.is_empty() {
                                        ui.label(
                                            egui::RichText::new("EMPTY").size(6.5).color(fl::MUTED),
                                        );
                                    }
                                    for (plugin_name, slot, label) in &inserts {
                                        let short: String = label.chars().take(11).collect();
                                        let response = ui
                                            .add(
                                                egui::Label::new(
                                                    egui::RichText::new(short)
                                                        .size(6.5)
                                                        .color(fl::TEXT),
                                                )
                                                .sense(Sense::click()),
                                            )
                                            .on_hover_text("Double-click for the plugin editor");
                                        if response.double_clicked() {
                                            self.open_plugin_editor(
                                                plugin_name,
                                                index as u32,
                                                *slot,
                                            );
                                        }
                                    }
                                });
                            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(egui::RichText::new("v").size(7.0).color(fl::ORANGE));
                            });
                        });
                        ui.vertical(|ui| {
                            ui.add_space(fader_height * 0.35);
                            ui.label(egui::RichText::new(">").size(12.0).color(fl::ORANGE))
                                .on_hover_text("Route to the next channel");
                        });
                        ui.separator();
                    }
                });
            });
    }

    /// Draw the whole window. Tests call this without an eframe backend.
    fn show(&mut self, ctx: &egui::Context) {
        let frame_start = std::time::Instant::now();
        self.apply_theme(ctx);
        self.poll_export();
        self.poll_stem_export();
        #[cfg(windows)]
        self.pump_plugin_editor();
        self.advance_window_transports();
        self.apply_shortcuts(ctx);
        egui::TopBottomPanel::top("toolbar")
            .frame(
                egui::Frame::none()
                    .fill(fl::HEADER)
                    .inner_margin(egui::Margin::symmetric(6.0, 3.0)),
            )
            .show(ctx, |ui| {
                self.toolbar(ui);
            });
        let mut width_changed = false;
        if self.show_browser {
            let response = egui::SidePanel::left("browser")
                .resizable(true)
                .default_width(self.settings.left_width)
                .width_range(190.0..=380.0)
                .frame(egui::Frame::none().fill(fl::PANEL))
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
                .frame(egui::Frame::none().fill(fl::PANEL))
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
            egui::TopBottomPanel::bottom("status")
                .exact_height(22.0)
                .frame(
                    egui::Frame::none()
                        .fill(fl::HEADER)
                        .inner_margin(egui::Margin::symmetric(7.0, 2.0)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(&self.status)
                                .size(9.5)
                                .color(fl::ORANGE_LIGHT),
                        );
                        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} TRACKS   {} PATS   {} PLUGINS",
                                    self.project.tracks().len(),
                                    self.project.bank().patterns().len(),
                                    self.project.plugins().len()
                                ))
                                .size(8.5)
                                .color(fl::MUTED),
                            );
                        });
                    });
                });
        }
        if self.tab != EditorTab::Mixer {
            egui::TopBottomPanel::bottom("fl-mixer")
                .resizable(true)
                .default_height(302.0)
                .height_range(238.0..=460.0)
                .frame(
                    egui::Frame::none()
                        .fill(fl::BG)
                        .inner_margin(egui::Margin::same(2.0)),
                )
                .show(ctx, |ui| self.mixer_view(ui));
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(fl::BG)
                    .inner_margin(egui::Margin::same(2.0)),
            )
            .show(ctx, |ui| match self.tab {
                EditorTab::PianoRoll => {
                    self.piano_roll(ui);
                    self.velocity_lane(ui);
                    self.cc_lane(ui);
                }
                EditorTab::Steps => self.step_grid(ui),
                EditorTab::Automation => self.automation_curve(ui),
                EditorTab::Samples => self.sample_browser(ui),
                EditorTab::Rack => self.channel_rack(ui),
                EditorTab::Playlist => {
                    if self.show_channel_rack && ui.available_width() > 820.0 {
                        let size = ui.available_size();
                        let rack_width = if self.rack_minimized {
                            220.0
                        } else {
                            (size.x * 0.48).clamp(380.0, 620.0)
                        };
                        ui.horizontal_top(|ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new(rack_width, size.y),
                                Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_width(rack_width);
                                    self.channel_rack(ui);
                                },
                            );
                            ui.allocate_ui_with_layout(
                                Vec2::new((size.x - rack_width - 8.0).max(280.0), size.y),
                                Layout::top_down(egui::Align::Min),
                                |ui| {
                                    self.playlist_view(ui);
                                },
                            );
                        });
                    } else {
                        self.playlist_view(ui);
                    }
                }
                EditorTab::Mixer => self.mixer_view(ui),
                EditorTab::Plugins => self.plugin_browser(ui),
            });
        self.file_dialogs(ctx);
        self.plugin_param_dialog(ctx);
        let used = frame_start.elapsed().as_secs_f32();
        let target = (used / 0.016_667).clamp(0.0, 1.0);
        self.frame_cpu = self.frame_cpu.mul_add(0.86, target * 0.14);
    }

    fn piano_roll(&mut self, ui: &mut egui::Ui) {
        fl::header_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("PIANO ROLL")
                        .size(10.0)
                        .strong()
                        .color(fl::WHITE),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "PAT {}",
                        self.pattern_id.unwrap_or(self.rack.pattern().unwrap_or(0))
                    ))
                    .size(8.0)
                    .color(fl::ORANGE_LIGHT),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "{} NOTES   {} SELECTED",
                        self.editor.notes().len(),
                        self.selected_count()
                    ))
                    .size(8.0)
                    .color(fl::MUTED),
                );
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new("SCROLL: WHEEL   NOTE: CLICK   DELETE: RIGHT CLICK")
                            .size(7.0)
                            .color(fl::MUTED),
                    );
                });
            });
        });
        let keyboard_width = 42.0;
        let width = ui.available_width().max(320.0);
        let height = (ui.available_height() - 150.0).clamp(100.0, 340.0);
        self.view.width = (width - keyboard_width).max(120.0);
        self.view.height = height;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let origin = Pos2::new(rect.left() + keyboard_width, rect.top());
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, fl::DEEP);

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
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(origin.x, y),
                    Vec2::new(width - keyboard_width, row - 1.0),
                ),
                0.0,
                if black { fl::ROW } else { fl::PANEL },
            );
            if key % 12 == 0 {
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(origin.x, y), Vec2::new(width, 1.0)),
                    0.0,
                    fl::BORDER,
                );
            }
            let key_rect = Rect::from_min_size(
                Pos2::new(rect.left(), y),
                Vec2::new(keyboard_width - 1.0, row - 1.0),
            );
            painter.rect_filled(
                key_rect,
                0.0,
                if black {
                    Color32::from_rgb(0x18, 0x18, 0x18)
                } else {
                    Color32::from_rgb(0xd8, 0xd8, 0xd8)
                },
            );
            painter.rect_stroke(key_rect, 0.0, Stroke::new(1.0_f32, fl::BORDER));
            if key % 12 == 0 {
                painter.text(
                    Pos2::new(rect.left() + 4.0, y + 1.0),
                    Align2::LEFT_TOP,
                    format!("C{}", key / 12 - 1),
                    FontId::monospace(8.0),
                    Color32::BLACK,
                );
            }
        }
        painter.line_segment(
            [
                Pos2::new(rect.left() + keyboard_width, rect.top()),
                Pos2::new(rect.left() + keyboard_width, rect.bottom()),
            ],
            Stroke::new(1.0_f32, fl::BORDER),
        );

        let first_tick = self.view.tick_at(0.0);
        let last_tick = self.view.tick_at(self.view.width);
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
                            Color32::from_rgb(0x4a, 0x4a, 0x4a)
                        } else {
                            fl::GRID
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
                fl::ORANGE_LIGHT
            } else {
                fl::BLUE
            };
            painter.rect_filled(screen, 2.0, color);
            painter.rect_stroke(screen, 2.0, Stroke::new(1.0_f32, fl::DEEP));
        }

        if response.secondary_clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                let local = pointer - origin;
                if local.x < 0.0 {
                    return;
                }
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
                if pointer.x >= origin.x {
                    self.begin_drag(pointer, origin);
                }
            }
        }
        if response.drag_stopped() {
            let pointer = ui.input(|input| input.pointer.interact_pos());
            if pointer.is_some_and(|pointer| pointer.x >= origin.x) {
                self.finish_drag(pointer, origin);
            }
        } else if response.clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                let local = pointer - origin;
                if local.x < 0.0 {
                    return;
                }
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
        let width = ui.available_width().max(320.0);
        let height = 64.0;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, fl::DEEP);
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
                fl::GREEN,
            );
        }
        painter.text(
            Pos2::new(origin.x + 4.0, origin.y + 2.0),
            Align2::LEFT_TOP,
            "Velocity",
            FontId::monospace(9.0),
            fl::TEXT,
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
        let width = ui.available_width().max(320.0);
        let height = 72.0;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, fl::DEEP);
        let origin = rect.min;
        let mut previous: Option<Pos2> = None;
        for (tick, value) in self.cc.points() {
            let x = origin.x + self.view.tick_x(*tick);
            let y = rect.bottom() - height * f32::from(*value) / 127.0;
            let point = Pos2::new(x, y);
            if let Some(previous) = previous {
                painter.line_segment([previous, point], Stroke::new(1.0_f32, fl::ORANGE));
            }
            painter.circle_filled(point, 2.5, fl::ORANGE_LIGHT);
            previous = Some(point);
        }
        painter.text(
            Pos2::new(origin.x + 4.0, origin.y + 2.0),
            Align2::LEFT_TOP,
            format!("CC {}", self.cc.controller()),
            FontId::monospace(9.0),
            fl::TEXT,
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
        fl::panel_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(ui.available_height());
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("CHANNEL RACK")
                        .size(10.0)
                        .strong()
                        .color(fl::WHITE),
                );
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if fl::mini_button(ui, "x", true).clicked() {
                        self.show_channel_rack = false;
                        self.tab = EditorTab::Playlist;
                    }
                    if fl::mini_button(ui, "-", false).clicked() {
                        self.rack_minimized = !self.rack_minimized;
                    }
                    ui.label(
                        egui::RichText::new(format!("PAT {}", self.rack.pattern().unwrap_or(0)))
                            .size(8.0)
                            .color(fl::ORANGE_LIGHT),
                    );
                });
            });
            fl::separator(ui);
            if self.rack_minimized {
                ui.label(
                    egui::RichText::new("Channel rack minimized")
                        .size(9.0)
                        .color(fl::MUTED),
                );
                return;
            }
            let patterns: Vec<(u32, String)> = self
                .project
                .bank()
                .patterns()
                .iter()
                .map(|pattern| (pattern.id, pattern.name.clone()))
                .collect();
            ui.horizontal(|ui| {
                let current = self
                    .rack
                    .pattern()
                    .map_or_else(|| "No pattern".to_string(), |id| format!("Pattern {id}"));
                egui::ComboBox::from_id_source("rack-pattern-picker")
                    .width(118.0)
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
                let mut swing = self.rack_swing;
                let response = fl::knob(ui, &mut swing, 0.0..=1.0, "SWING", 27.0, 0.0);
                if response.drag_started() {
                    self.commit("Rack swing");
                }
                if response.changed() {
                    self.rack_swing = swing;
                    let _ = self.steps.set_shuffle(swing);
                }
                let mut length = self.rack_step_length;
                let response = fl::knob(ui, &mut length, 8.0..=100.0, "STEP", 27.0, 50.0);
                if response.changed() {
                    self.rack_step_length = length;
                    let gate = length.clamp(1.0, 100.0).round() as u8;
                    for row in 0..self.steps.rows.len() {
                        let _ = self.steps.set_gate(row, gate);
                    }
                }
                if fl::chip(ui, "WRITE", false).clicked() {
                    self.write_rack();
                }
            });
            ui.add_space(2.0);
            let rows = self.rack.channels().to_vec();
            if rows.is_empty() {
                ui.label(
                    egui::RichText::new("No channel. Add one or burn a pattern.")
                        .size(9.0)
                        .color(fl::MUTED),
                );
            }
            for (channel, row) in rows.iter().enumerate() {
                let color = fl::CLIP_COLORS[channel % fl::CLIP_COLORS.len()];
                let (row_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 27.0), Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(
                    row_rect,
                    1.0,
                    if channel % 2 == 0 { fl::ROW } else { fl::PANEL },
                );
                painter.rect_filled(
                    Rect::from_min_size(row_rect.min, Vec2::new(3.0, row_rect.height())),
                    0.0,
                    if row.muted { fl::MUTED } else { color },
                );
                let led_center = Pos2::new(row_rect.left() + 12.0, row_rect.center().y);
                fl::led(painter, led_center, color, !row.muted);
                let keyboard = Rect::from_min_size(
                    Pos2::new(row_rect.left() + 66.0, row_rect.center().y - 8.0),
                    Vec2::new(30.0, 16.0),
                );
                fl::piano_icon(painter, keyboard);
                painter.text(
                    Pos2::new(row_rect.left() + 22.0, row_rect.top() + 4.0),
                    Align2::LEFT_TOP,
                    &row.name,
                    FontId::proportional(9.5),
                    if row.muted { fl::MUTED } else { fl::WHITE },
                );
                painter.text(
                    Pos2::new(row_rect.left() + 22.0, row_rect.top() + 15.0),
                    Align2::LEFT_TOP,
                    &row.instrument,
                    FontId::proportional(7.0),
                    fl::MUTED,
                );
                let step_count = self.rack.step_count().max(1);
                let step_gap = 2.0;
                let step_span = (row_rect.width() - 132.0).max(step_count as f32 * 14.0);
                let step_width = ((step_span - step_gap * (step_count as f32 - 1.0))
                    / step_count as f32)
                    .clamp(14.0, 36.0);
                let mut x = row_rect.left() + 102.0;
                for step in 0..step_count {
                    let cell = Rect::from_min_size(
                        Pos2::new(x, row_rect.center().y - 8.0),
                        Vec2::new(step_width, 16.0),
                    );
                    let id = ui.id().with(("rack-step", channel, step));
                    let response = ui.interact(cell, id, Sense::click());
                    let on = row.steps.get(step).copied().unwrap_or(false);
                    let current = !self.rack_minimized && step == self.steps.current % step_count;
                    let painter = ui.painter();
                    painter.rect_filled(
                        cell,
                        2.0,
                        if on {
                            color
                        } else if response.hovered() {
                            Color32::from_rgb(0x48, 0x48, 0x48)
                        } else {
                            Color32::from_rgb(0x23, 0x23, 0x23)
                        },
                    );
                    painter.rect_stroke(
                        cell,
                        2.0,
                        Stroke::new(1.0_f32, if current { fl::WHITE } else { fl::BORDER }),
                    );
                    if step % 4 == 0 {
                        painter.line_segment(
                            [
                                Pos2::new(cell.left() + 2.0, cell.top() + 2.0),
                                Pos2::new(cell.left() + 2.0, cell.bottom() - 2.0),
                            ],
                            Stroke::new(1.0_f32, if on { fl::WHITE } else { fl::GRID }),
                        );
                    }
                    if response.clicked() {
                        self.commit("Toggle rack step");
                        match self.rack.toggle(channel, step) {
                            Ok(value) => {
                                self.status = format!(
                                    "{} step {} is {}",
                                    row.name,
                                    step + 1,
                                    if value { "on" } else { "off" }
                                );
                            }
                            Err(error) => self.status = error.to_string(),
                        }
                    }
                    x += step_width + step_gap;
                }
                if ui
                    .interact(
                        Rect::from_min_size(
                            Pos2::new(row_rect.right() - 22.0, row_rect.center().y - 7.0),
                            Vec2::splat(14.0),
                        ),
                        ui.id().with(("rack-mute", channel)),
                        Sense::click(),
                    )
                    .on_hover_text("Mute channel")
                    .clicked()
                {
                    self.commit("Mute rack channel");
                    if let Some(channel) = self.rack.channel_mut(channel) {
                        channel.muted = !channel.muted;
                    }
                }
            }
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                if fl::chip(ui, "+", false)
                    .on_hover_text("Add channel")
                    .clicked()
                {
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
                ui.label(
                    egui::RichText::new(
                        "Click steps to build the pattern. WRITE stores the rack in the pattern.",
                    )
                    .size(7.5)
                    .color(fl::MUTED),
                );
            });
        });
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
        fl::panel_frame()
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.set_min_height(ui.available_height());
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("PLAYLIST")
                            .size(10.0)
                            .strong()
                            .color(fl::WHITE),
                    );
                    for (tab, label) in [
                        (EditorTab::PianoRoll, "NOTE"),
                        (EditorTab::Rack, "CHAN"),
                        (EditorTab::Playlist, "PAT"),
                    ] {
                        if fl::chip(ui, label, self.tab == tab).clicked() {
                            self.tab = tab;
                        }
                    }
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        if fl::mini_button(ui, "+", false).clicked()
                            && self.playlist_zoom > 1.0
                        {
                            self.playlist_zoom = (self.playlist_zoom / 1.5).max(1.0);
                        }
                        if fl::mini_button(ui, "-", false).clicked()
                            && self.playlist_zoom < 8.0
                        {
                            self.playlist_zoom = (self.playlist_zoom * 1.5).min(8.0);
                        }
                        ui.label(
                            egui::RichText::new(format!("ZOOM {:.2}x", self.playlist_zoom))
                                .size(8.0)
                                .color(fl::MUTED),
                        );
                    });
                });
                fl::separator(ui);
                let page_height = ui.available_height();
                egui::ScrollArea::vertical()
                    .id_source("fl-playlist-vertical")
                    .max_height(page_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                let tracks = self.project.tracks().len().max(1);
                let available = ui.available_size();
                let label_width = 86.0;
                let ruler_height = 20.0;
                let scroll_height = 8.0;
                let row_height = 30.0;
                let canvas_height =
                    (tracks as f32 * row_height + ruler_height + scroll_height)
                        .max(page_height - 2.0);
                let width = available.x.max(280.0);
                let (rect, response) = ui.allocate_exact_size(
                    Vec2::new(width, canvas_height),
                    Sense::click_and_drag(),
                );
                let painter = ui.painter().with_clip_rect(rect);
                painter.rect_filled(rect, 2.0, fl::DEEP);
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
                    .unwrap_or(16 * rustdaw_sequencer::BAR_TICKS)
                    .max(16 * rustdaw_sequencer::BAR_TICKS);
                let visible_ticks = (song_ticks as f32 / self.playlist_zoom).max(1.0);
                let max_scroll = (song_ticks as f32 - visible_ticks).max(0.0);
                self.playlist_scroll = self.playlist_scroll.clamp(0, max_scroll as Tick);
                let first_tick = self.playlist_scroll as f32;
                let bar_ticks = rustdaw_sequencer::BAR_TICKS as f32;
                let lines_at = rect.top() + ruler_height;
                painter.rect_filled(
                    Rect::from_min_size(rect.min, Vec2::new(rect.width(), ruler_height)),
                    0.0,
                    fl::HEADER,
                );
                painter.text(
                    Pos2::new(rect.left() + 6.0, rect.top() + 5.0),
                    Align2::LEFT_TOP,
                    "BAR",
                    FontId::proportional(7.5),
                    fl::MUTED,
                );
                let bar_pixels = lane_width * bar_ticks / visible_ticks;
                let bar_stride = if bar_pixels < 28.0 {
                    (28.0 / bar_pixels.max(1.0)).ceil() as usize
                } else {
                    1
                };
                let first_bar = (first_tick / bar_ticks).floor().max(0.0) as usize;
                let last_bar = ((first_tick + visible_ticks) / bar_ticks).ceil() as usize + 1;
                for bar in first_bar..last_bar {
                    let x = lane_left + (bar as f32 * bar_ticks - first_tick) / visible_ticks * lane_width;
                    if x < lane_left - 1.0 || x > rect.right() {
                        continue;
                    }
                    let strong = (bar + 1) % bar_stride == 0;
                    painter.line_segment(
                        [Pos2::new(x, lines_at), Pos2::new(x, rect.bottom() - scroll_height)],
                        Stroke::new(
                            if strong { 1.0_f32 } else { 0.5_f32 },
                            if strong { fl::GRID } else { Color32::from_rgb(0x2b, 0x2b, 0x2b) },
                        ),
                    );
                    if strong && x + 8.0 < rect.right() {
                        painter.text(
                            Pos2::new(x + 4.0, rect.top() + 4.0),
                            Align2::LEFT_TOP,
                            format!("{}", bar + 1),
                            FontId::monospace(8.0),
                            fl::TEXT,
                        );
                    }
                }
                for (index, track) in self.project.tracks().iter().enumerate() {
                    let top = lines_at + index as f32 * row_height;
                    let lane = Rect::from_min_max(
                        Pos2::new(rect.left(), top),
                        Pos2::new(rect.right(), top + row_height),
                    );
                    painter.rect_filled(
                        lane,
                        0.0,
                        if index % 2 == 0 { fl::ROW } else { fl::PANEL },
                    );
                    painter.rect_filled(
                        Rect::from_min_size(lane.min, Vec2::new(3.0, lane.height())),
                        0.0,
                        if self.selected_track == index {
                            fl::ORANGE
                        } else {
                            fl::CLIP_COLORS[index % fl::CLIP_COLORS.len()]
                        },
                    );
                    painter.text(
                        Pos2::new(rect.left() + 8.0, top + 4.0),
                        Align2::LEFT_TOP,
                        format!("TRACK {}", index + 1),
                        FontId::proportional(7.5),
                        fl::MUTED,
                    );
                    painter.text(
                        Pos2::new(rect.left() + 8.0, top + 14.0),
                        Align2::LEFT_TOP,
                        &track.name,
                        FontId::proportional(9.0),
                        if self.selected_track == index { fl::WHITE } else { fl::TEXT },
                    );
                    painter.line_segment(
                        [
                            Pos2::new(rect.left(), top + row_height),
                            Pos2::new(rect.right(), top + row_height),
                        ],
                        Stroke::new(1.0_f32, fl::BORDER),
                    );
                }
                let clips = self.project.arrangement().clips().to_vec();
                for clip in &clips {
                    let left =
                        lane_left + (clip.start as f32 - first_tick) / visible_ticks * lane_width;
                    let right =
                        lane_left + (clip.end() as f32 - first_tick) / visible_ticks * lane_width;
                    if right < lane_left || left > rect.right() {
                        continue;
                    }
                    let top = lines_at + clip.track as f32 * row_height + 3.0;
                    let bar = Rect::from_min_max(
                        Pos2::new(left, top),
                        Pos2::new(
                            right.max(left + 6.0),
                            (top + row_height - 5.0).min(rect.bottom() - scroll_height),
                        ),
                    );
                    let color = fl::CLIP_COLORS[clip.pattern as usize % fl::CLIP_COLORS.len()];
                    painter.rect_filled(bar, 2.0, color);
                    painter.rect_stroke(
                        bar,
                        2.0,
                        Stroke::new(
                            if self.rack.pattern() == Some(clip.pattern) {
                                 1.5_f32
                            } else {
                                 1.0_f32
                            },
                            if self.rack.pattern() == Some(clip.pattern) {
                                fl::ORANGE_LIGHT
                            } else {
                                fl::BORDER
                            },
                        ),
                    );
                    painter.rect_filled(
                        Rect::from_min_size(bar.min, Vec2::new(bar.width(), 11.0)),
                        2.0,
                        color.gamma_multiply(0.72),
                    );
                    let name = self
                        .project
                        .bank()
                        .get(clip.pattern)
                        .map_or("Pattern", |pattern| pattern.name.as_str());
                    painter.text(
                        Pos2::new(bar.left() + 3.0, bar.top() + 1.0),
                        Align2::LEFT_TOP,
                        name,
                        FontId::proportional(7.5),
                        fl::WHITE,
                    );
                    if let Some(pattern) = self.project.bank().get(clip.pattern) {
                        let length = clip.length.max(1) as f32;
                        let preview = Rect::from_min_max(
                            Pos2::new(bar.left() + 1.0, bar.top() + 12.0),
                            Pos2::new(bar.right() - 1.0, bar.bottom() - 1.0),
                        );
                        for note in pattern.notes.iter() {
                            let relative = note.start - clip.offset;
                            if relative < 0 || relative >= clip.length {
                                continue;
                            }
                            let x = preview.left() + relative as f32 / length * preview.width();
                            let key = (note.key.max(24) as f32 - 24.0) / 72.0;
                            let y = preview.bottom() - key.clamp(0.0, 1.0) * preview.height();
                            painter.line_segment(
                                [
                                    Pos2::new(x, y),
                                    Pos2::new((x + 3.0).min(preview.right()), y),
                                ],
                                Stroke::new(1.0_f32, fl::WHITE.gamma_multiply(0.7)),
                            );
                        }
                    }
                }
                for clip in self.project.audio_clips() {
                    let left =
                        lane_left + (clip.start as f32 - first_tick) / visible_ticks * lane_width;
                    let right =
                        lane_left + (clip.end() as f32 - first_tick) / visible_ticks * lane_width;
                    if right < lane_left || left > rect.right() {
                        continue;
                    }
                    let top = lines_at + clip.track as f32 * row_height + 3.0;
                    let bar = Rect::from_min_max(
                        Pos2::new(left, top),
                        Pos2::new(
                            right.max(left + 4.0),
                            (top + row_height - 5.0).min(rect.bottom() - scroll_height),
                        ),
                    );
                    painter.rect_filled(bar, 2.0, Color32::from_rgb(0x2d, 0x55, 0x68));
                    painter.rect_stroke(bar, 2.0, Stroke::new(1.0_f32, fl::BORDER));
                    painter.rect_filled(
                        Rect::from_min_size(bar.min, Vec2::new(bar.width(), 11.0)),
                        2.0,
                        Color32::from_rgb(0x22, 0x43, 0x52),
                    );
                    painter.text(
                        Pos2::new(bar.left() + 3.0, bar.top() + 1.0),
                        Align2::LEFT_TOP,
                        clip.path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("audio"),
                        FontId::proportional(7.5),
                        fl::WHITE,
                    );
                    let preview = Rect::from_min_max(
                        Pos2::new(bar.left() + 2.0, bar.top() + 13.0),
                        Pos2::new(bar.right() - 2.0, bar.bottom() - 1.0),
                    );
                    let middle = preview.center().y;
                    let columns = (preview.width() / 3.0).clamp(4.0, 64.0) as usize;
                    for column in 0..columns {
                        let frame = clip.offset_frames
                            + column * clip.source.frames().saturating_sub(clip.offset_frames).max(1)
                                / columns;
                        let sample = clip.source.channel_sample(0, 2, frame).abs();
                        let x = preview.left() + preview.width() * column as f32 / columns as f32;
                        let height = (sample * preview.height() * 0.45).max(0.5);
                        painter.line_segment(
                            [Pos2::new(x, middle - height), Pos2::new(x, middle + height)],
                            Stroke::new(1.0_f32, Color32::from_rgb(0x8a, 0xc6, 0xd8)),
                        );
                    }
                }
                let position = self.active_position();
                if position >= self.playlist_scroll
                    && position < self.playlist_scroll + visible_ticks as Tick
                {
                    let x = lane_left
                        + (position as f32 - first_tick) / visible_ticks * lane_width;
                    painter.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                        Stroke::new(1.5_f32, fl::ORANGE_LIGHT),
                    );
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            Pos2::new(x - 4.0, rect.top()),
                            Pos2::new(x + 4.0, rect.top()),
                            Pos2::new(x, rect.top() + 6.0),
                        ],
                        fl::ORANGE,
                        Stroke::NONE,
                    ));
                }
                let scroll_rect = Rect::from_min_max(
                    Pos2::new(lane_left, rect.bottom() - scroll_height + 1.0),
                    Pos2::new(rect.right(), rect.bottom() - 1.0),
                );
                painter.rect_filled(scroll_rect, 1.0, fl::DEEP);
                if self.playlist_zoom > 1.0 {
                    let thumb_width = (scroll_rect.width() / self.playlist_zoom).max(24.0);
                    let travel = (scroll_rect.width() - thumb_width).max(1.0);
                    let thumb_x = scroll_rect.left()
                        + if max_scroll > 0.0 {
                            self.playlist_scroll as f32 / max_scroll * travel
                        } else {
                            0.0
                        };
                    let thumb = Rect::from_min_size(
                        Pos2::new(thumb_x, scroll_rect.top()),
                        Vec2::new(thumb_width, scroll_rect.height()),
                    );
                    painter.rect_filled(thumb, 1.0, fl::MUTED);
                }
                let scroll_response = ui.interact(
                    scroll_rect,
                    ui.id().with("playlist-scrollbar"),
                    Sense::click_and_drag(),
                );
                let scrolled = ui.input(|input| input.raw_scroll_delta);
                if response.hovered() && scrolled != Vec2::ZERO && self.playlist_zoom > 1.0 {
                    self.playlist_scroll = (self.playlist_scroll
                        - (scrolled.x + scrolled.y) as Tick * 2)
                        .clamp(0, max_scroll as Tick);
                }
                if scroll_response.dragged() {
                    let delta = ui.input(|input| input.pointer.delta().x);
                    self.playlist_scroll = (self.playlist_scroll
                        + (delta / lane_width * visible_ticks) as Tick)
                        .clamp(0, max_scroll as Tick);
                }
                let pointer_tick = |local_x: f32| -> Tick {
                    ((local_x / lane_width) * visible_ticks) as Tick + self.playlist_scroll
                };
                if response.drag_started() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        if pointer.x >= lane_left {
                            let tick = pointer_tick(pointer.x - lane_left);
                            let track = ((pointer.y - lines_at) / row_height)
                                .floor()
                                .clamp(0.0, tracks.saturating_sub(1) as f32)
                                as u32;
                            let pattern_hit = clips.iter().position(|clip| {
                                clip.track == track && tick >= clip.start && tick < clip.end()
                            });
                            let audio_hit = self
                                .project
                                .audio_clips()
                                .iter()
                                .find(|clip| {
                                    clip.track == track && tick >= clip.start && tick < clip.end()
                                })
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
                            let tick = pointer_tick(pointer.x - lane_left);
                            let track = ((pointer.y - lines_at) / row_height)
                                .floor()
                                .clamp(0.0, tracks.saturating_sub(1) as f32)
                                as u32;
                            let grid = self.snap.ticks().max(1);
                            let snapped = if self.snap == SnapGrid::Off {
                                tick.max(0)
                            } else {
                                tick.max(0) / grid * grid
                            };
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
                        let track = ((pointer.y - lines_at) / row_height)
                            .floor()
                            .clamp(0.0, tracks.saturating_sub(1) as f32)
                            as u32;
                        if pointer.x < lane_left {
                            self.selected_track = track as usize;
                        } else {
                            let tick = pointer_tick(pointer.x - lane_left);
                            if let Some(clip) = clips
                                .iter()
                                .find(|clip| {
                                    clip.track == track && tick >= clip.start && tick < clip.end()
                                })
                            {
                                self.load_rack_pattern(clip.pattern);
                                self.status = format!(
                                    "Editing pattern {} from the playlist",
                                    clip.pattern
                                );
                                if response.double_clicked() {
                                    self.tab = EditorTab::Rack;
                                    self.show_channel_rack = true;
                                    self.rack_minimized = false;
                                }
                            }
                        }
                    }
                }
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(
                            "Drag clips to move. Click a clip to edit its pattern. Wheel scrolls when zoomed.",
                        )
                        .size(7.5)
                        .color(fl::MUTED),
                    );
                });
                    });
            });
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
        fl::header_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("SAMPLE BROWSER")
                        .size(10.0)
                        .strong()
                        .color(fl::WHITE),
                );
                ui.label(
                    egui::RichText::new(self.browser.folder().map_or_else(
                        || "NO FOLDER".to_string(),
                        |path| path.display().to_string(),
                    ))
                    .size(7.5)
                    .color(fl::MUTED),
                );
            });
        });
        ui.horizontal(|ui| {
            ui.label("Folder");
            ui.add(
                egui::TextEdit::singleline(&mut self.folder_input)
                    .desired_width((ui.available_width() - 260.0).max(160.0)),
            );
            if fl::chip(ui, "SCAN", false).clicked() {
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
            if fl::chip(ui, "PREVIEW", self.selected_sample.is_some()).clicked() {
                if let Some(index) = self.selected_sample {
                    self.refresh_browser_waveform(index);
                    self.audition(index);
                }
            }
            if fl::chip(ui, "STOP", false).clicked() {
                self.stop_preview();
            }
        });
        ui.label(
            egui::RichText::new(&self.browser_status)
                .size(8.0)
                .color(fl::MUTED),
        );
        let entries = self.browser.entries().to_vec();
        egui::ScrollArea::vertical()
            .max_height(120.0)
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
                        self.refresh_browser_waveform(index);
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
        let width = ui.available_width().max(320.0);
        let height = 96.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, fl::DEEP);
        let song_ticks = 4 * rustdaw_playlist::BAR_TICKS;
        for step in 0..=16 {
            let x = rect.left() + step as f32 / 16.0 * rect.width();
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(0.5_f32, fl::GRID),
            );
        }
        for clip in self.project.audio_clips() {
            let left = rect.left() + (clip.start as f32 / song_ticks as f32) * rect.width();
            let right = rect.left() + (clip.end() as f32 / song_ticks as f32) * rect.width();
            let bar = Rect::from_min_max(
                Pos2::new(left, rect.top() + 28.0),
                Pos2::new(right.max(left + 4.0), rect.bottom() - 12.0),
            );
            painter.rect_filled(bar, 3.0, fl::BLUE);
            painter.text(
                Pos2::new(left + 4.0, rect.top() + 32.0),
                Align2::LEFT_TOP,
                clip.path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("audio"),
                FontId::monospace(9.0),
                fl::WHITE,
            );
        }
        if self.sample_drag.is_some() {
            painter.text(
                Pos2::new(rect.left() + 6.0, rect.top() + 6.0),
                Align2::LEFT_TOP,
                "Release to place the sample",
                FontId::monospace(10.0),
                fl::ORANGE_LIGHT,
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
        fl::header_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("AUTOMATION")
                        .size(10.0)
                        .strong()
                        .color(fl::WHITE),
                );
                ui.label(
                    egui::RichText::new(&target)
                        .size(8.0)
                        .color(fl::ORANGE_LIGHT),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "{} POINTS   GRID {}",
                        self.automation.points().len(),
                        self.automation.grid()
                    ))
                    .size(7.5)
                    .color(fl::MUTED),
                );
                if fl::chip(ui, "ADD", false).clicked() {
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
                if self.automation.selected().is_some() && fl::chip(ui, "DELETE", true).clicked() {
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
        });
        ui.label(
            egui::RichText::new(
                "Left-click to add or drag a point. Right-click a point to delete it.",
            )
            .size(8.0)
            .color(fl::MUTED),
        );
        let width = ui.available_width().max(320.0);
        let height = 260.0;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, fl::DEEP);
        for step in 0..=(length / self.automation.grid().max(1)) {
            let tick = step * self.automation.grid().max(1);
            let x = rect.left() + (tick as f32 / length as f32) * rect.width();
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(0.5_f32, fl::GRID),
            );
        }
        for line in 0..=4 {
            let y = rect.top() + line as f32 / 4.0 * rect.height();
            painter.line_segment(
                [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                Stroke::new(0.5_f32, fl::BORDER),
            );
        }
        let mut previous: Option<Pos2> = None;
        let points = self.automation.points().to_vec();
        for point in &points {
            let x = rect.left() + (point.tick as f32 / length as f32) * rect.width();
            let y = rect.bottom() - (point.value.clamp(0.0, 1.0) as f32) * rect.height();
            let at = Pos2::new(x, y);
            if let Some(previous) = previous {
                painter.line_segment([previous, at], Stroke::new(2.0_f32, fl::BLUE));
            }
            painter.circle_filled(at, 5.0, fl::ORANGE_LIGHT);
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
        fl::panel_frame()
            .inner_margin(egui::Margin::same(6.0))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("STEP SEQUENCER")
                            .size(10.0)
                            .strong()
                            .color(fl::WHITE),
                    );
                    ui.label(
                        egui::RichText::new(format!("{} STEPS", self.steps.steps))
                            .size(7.5)
                            .color(fl::MUTED),
                    );
                    let mut shuffle = self.steps.shuffle;
                    let response = fl::knob(ui, &mut shuffle, 0.0..=1.0, "SHUFFLE", 28.0, 0.0);
                    if response.drag_started() {
                        self.commit("Step shuffle");
                    }
                    if response.changed() {
                        self.steps.shuffle = shuffle;
                    }
                    if fl::chip(ui, "NEXT", false).clicked() {
                        self.steps.advance();
                    }
                    if fl::chip(ui, "BURN", false).clicked() {
                        self.commit("Burn pattern");
                        match self.steps.burn_to_pattern(&mut self.bank, "steps") {
                            Ok(id) => {
                                let notes =
                                    self.bank.get(id).map_or(0, |pattern| pattern.notes.len());
                                self.status =
                                    format!("Burned step grid to pattern {id} ({notes} notes)");
                            }
                            Err(error) => self.status = error.to_string(),
                        }
                    }
                });
                fl::separator(ui);
                let rows = self.steps.rows.clone();
                let current = self.steps.current;
                egui::ScrollArea::both()
                    .id_source("fl-step-grid")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (row_index, row) in rows.iter().enumerate() {
                            ui.horizontal(|ui| {
                                let (label, _) =
                                    ui.allocate_exact_size(Vec2::new(54.0, 18.0), Sense::hover());
                                let painter = ui.painter();
                                painter.text(
                                    Pos2::new(label.left() + 2.0, label.center().y),
                                    Align2::LEFT_CENTER,
                                    format!("KEY {}", row.key),
                                    FontId::monospace(8.0),
                                    fl::TEXT,
                                );
                                for (step, value) in row.steps.iter().enumerate() {
                                    let response = fl::step_button(
                                        ui,
                                        value.on,
                                        step == current,
                                        fl::ORANGE,
                                        16.0,
                                    );
                                    if response
                                        .on_hover_text(format!(
                                            "Step {} velocity {}",
                                            step + 1,
                                            value.velocity
                                        ))
                                        .clicked()
                                    {
                                        self.commit("Toggle step");
                                        match self.steps.toggle(row_index, step) {
                                            Ok(on) => {
                                                self.status = format!(
                                                    "Step {} row {} is {}",
                                                    step + 1,
                                                    row_index + 1,
                                                    if on { "on" } else { "off" }
                                                );
                                            }
                                            Err(error) => self.status = error.to_string(),
                                        }
                                    }
                                }
                            });
                        }
                        if rows.is_empty() {
                            ui.label(
                                egui::RichText::new(
                                    "No step rows. Load a pattern in the channel rack.",
                                )
                                .size(9.0)
                                .color(fl::MUTED),
                            );
                        }
                    });
            });
    }
}

impl eframe::App for EditorState {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.show(ctx);
        // Input already schedules a frame. Only moving content needs a timer:
        // the transport, an export worker or a hosted plugin editor.
        if self.needs_periodic_repaint() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }
}

/// Run the editor window.
pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 720.0])
            .with_min_inner_size([1024.0, 620.0]),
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
            Ok(Box::new(state))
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
    fn opening_the_beat_project_loads_it_into_the_editor_and_its_session() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../projects/osamason-beat.json"
        );
        let loaded = rustdaw_project::Project::load(path).unwrap();
        let end = loaded
            .arrangement()
            .clips()
            .iter()
            .map(|clip| clip.end())
            .max()
            .unwrap();
        let expected = loaded
            .arrangement()
            .events(loaded.bank(), 0, end)
            .unwrap()
            .len();

        let mut state = EditorState::demo();
        state.open_project_path(path);
        assert_eq!(state.project.name(), "Osamason Beat");
        assert!(state.status.starts_with("Opened"), "{}", state.status);
        assert_eq!(state.project.tracks().len(), 4);
        assert_eq!(
            state
                .project
                .tempo()
                .points()
                .first()
                .map(|point| point.bpm),
            Some(147.0)
        );
        assert!(
            state.pattern_id.is_some(),
            "a pattern reaches the piano roll"
        );

        let id = state.project_windows.active_id().expect("an active window");
        let window = state.project_windows.window(id).unwrap();
        assert_eq!(window.project().name(), "Osamason Beat");
        assert_eq!(
            window.session().scheduled_note_keys().count(),
            expected,
            "the session must schedule the beat notes, not the demo notes"
        );
        state.play_active();
        assert!(
            state
                .project_windows
                .window(id)
                .unwrap()
                .handle()
                .is_playing(),
            "Play must start the opened window: {}",
            state.status
        );
        for _ in 0..8 {
            state.advance_window_transports();
        }
        let (peak, _) = state
            .project_windows
            .window(id)
            .unwrap()
            .session()
            .master_meter();
        assert!(peak > 1e-4, "the opened beat rendered silence: {peak}");
        assert!(state.active_position() > 0, "the playhead did not move");
    }

    #[test]
    fn opening_a_missing_project_keeps_the_current_project() {
        let mut state = EditorState::demo();
        let before = state.project.name().to_string();
        state.open_project_path("projects/does-not-exist.json");
        assert_eq!(state.project.name(), before);
        assert!(
            state.open_error.contains("does-not-exist.json"),
            "{}",
            state.open_error
        );
        assert!(
            state.status.contains("does-not-exist.json"),
            "{}",
            state.status
        );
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
    fn the_fl_skin_opens_on_the_song_view_with_snap() {
        let state = EditorState::demo();
        assert_eq!(state.tab, EditorTab::Playlist);
        assert!(!state.show_inspector);
        assert!(state.show_channel_rack);
        assert_eq!(state.browser_tab, BrowserTab::All);
        assert_eq!(state.snap, SnapGrid::Sixteenth);
        assert_eq!(state.time_position(), "1:1:000");
        assert!(state.memory_mb() >= 64.0);
        assert!(state.playlist_zoom >= 1.0);
        assert_eq!(state.rack.len(), 2);
        assert!(!state.project.arrangement().clips().is_empty());
    }

    #[test]
    fn a_stopped_editor_asks_for_no_periodic_frame() {
        let mut state = EditorState::demo();
        assert!(!state.needs_periodic_repaint());
        let playing = state.project_windows.active_id().expect("demo window");
        state.project_windows.play(playing).expect("window play");
        let stopped = state
            .project_windows
            .open_empty("Second", 120.0)
            .expect("second window");
        assert_eq!(state.project_windows.active_id(), Some(stopped));
        assert!(
            state.needs_periodic_repaint(),
            "a background transport must keep frames coming"
        );
        state.project_windows.stop(playing).expect("window stop");
        assert!(!state.needs_periodic_repaint());
    }

    #[test]
    fn the_demo_play_button_reaches_the_output_device() {
        let mut state = EditorState::demo();
        state.audio_enabled = true;
        state.play_active();
        let Some(audio) = state.audio.as_ref() else {
            eprintln!("skipping the demo device test: {}", state.status);
            return;
        };
        std::thread::sleep(Duration::from_millis(400));
        let peak = audio.device_peak();
        state.stop_active();
        assert!(
            peak > 1e-4,
            "the demo Play button reached the device silent: {peak}"
        );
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
    fn the_fixed_theme_uses_fl_orange() {
        let state = EditorState::demo();
        let ctx = egui::Context::default();
        state.apply_theme(&ctx);
        assert_eq!(ctx.style().visuals.panel_fill, fl::BG);
        assert_eq!(ctx.style().visuals.selection.bg_fill, fl::ORANGE_DARK);
        assert_eq!(ctx.style().visuals.hyperlink_color, fl::ORANGE_LIGHT);
        assert_eq!(ctx.style().visuals.override_text_color, Some(fl::TEXT));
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
