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
use egui::{Align2, Color32, FontId, Layout, Pos2, Rect, Response, Sense, Stroke, Vec2};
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

/// FL Studio snap grid. The labels follow the FL snap selector menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapGrid {
    /// No snapping.
    Off,
    /// One sixth of a step (4 ticks).
    SixthStep,
    /// One quarter of a step (6 ticks).
    QuarterStep,
    /// One third of a step (8 ticks).
    ThirdStep,
    /// Half a step (12 ticks).
    HalfStep,
    /// One sixteenth step (24 ticks).
    Step,
    /// One sixth of a beat (16 ticks).
    SixthBeat,
    /// One quarter of a beat (24 ticks).
    QuarterBeat,
    /// One third of a beat (32 ticks).
    ThirdBeat,
    /// Half a beat (48 ticks).
    HalfBeat,
    /// One beat (96 ticks).
    Beat,
    /// One bar (384 ticks at 4/4).
    Bar,
}

impl SnapGrid {
    const ALL: [Self; 12] = [
        Self::Off,
        Self::SixthStep,
        Self::QuarterStep,
        Self::ThirdStep,
        Self::HalfStep,
        Self::Step,
        Self::SixthBeat,
        Self::QuarterBeat,
        Self::ThirdBeat,
        Self::HalfBeat,
        Self::Beat,
        Self::Bar,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::SixthStep => "1/6 step",
            Self::QuarterStep => "1/4 step",
            Self::ThirdStep => "1/3 step",
            Self::HalfStep => "1/2 step",
            Self::Step => "Step",
            Self::SixthBeat => "1/6 beat",
            Self::QuarterBeat => "1/4 beat",
            Self::ThirdBeat => "1/3 beat",
            Self::HalfBeat => "1/2 beat",
            Self::Beat => "Beat",
            Self::Bar => "Bar",
        }
    }

    const fn ticks(self) -> Tick {
        match self {
            Self::Off => 1,
            Self::SixthStep => 4,
            Self::QuarterStep => 6,
            Self::ThirdStep => 8,
            Self::HalfStep => 12,
            Self::Step => TICKS_PER_STEP as Tick,
            Self::SixthBeat => 16,
            Self::QuarterBeat => 24,
            Self::ThirdBeat => 32,
            Self::HalfBeat => 48,
            Self::Beat => rustdaw_sequencer::PPQ as Tick,
            Self::Bar => rustdaw_sequencer::BAR_TICKS,
        }
    }
}

/// FL piano roll tool. The toolbar selects one tool at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PianoTool {
    /// Click adds a note; drag moves or resizes.
    Draw,
    /// Drag paints a run of notes.
    Paint,
    /// Click deletes a note.
    Delete,
    /// Click mutes or unmutes a note.
    Mute,
    /// Click toggles the slide flag.
    Slide,
    /// Click selects notes only.
    Select,
    /// Click stamps a triad.
    Chord,
}

impl PianoTool {
    const ALL: [Self; 7] = [
        Self::Draw,
        Self::Paint,
        Self::Delete,
        Self::Mute,
        Self::Slide,
        Self::Select,
        Self::Chord,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Draw => "DRAW",
            Self::Paint => "PAINT",
            Self::Delete => "DELETE",
            Self::Mute => "MUTE",
            Self::Slide => "SLIDE",
            Self::Select => "SELECT",
            Self::Chord => "CHORD",
        }
    }
}

/// Bottom piano roll lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneKind {
    /// Note velocity bars.
    Velocity,
    /// Note pan values.
    Pan,
    /// Note fine pitch in cents.
    Pitch,
    /// Controller 1 curve.
    Cc,
}

impl LaneKind {
    const ALL: [Self; 4] = [Self::Velocity, Self::Pan, Self::Pitch, Self::Cc];

    const fn label(self) -> &'static str {
        match self {
            Self::Velocity => "VELOCITY",
            Self::Pan => "PAN",
            Self::Pitch => "PITCH",
            Self::Cc => "CC 1",
        }
    }
}

/// Where the mixer panel is docked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelDock {
    /// Bottom panel (FL default).
    Bottom,
    /// Dock on the left side.
    Left,
    /// Dock on the right side.
    Right,
    /// Free floating window.
    Floating,
}

impl PanelDock {
    #[allow(dead_code)]
    const ALL: [Self; 4] = [Self::Bottom, Self::Left, Self::Right, Self::Floating];

    #[allow(dead_code)]
    const fn label(self) -> &'static str {
        match self {
            Self::Bottom => "BOTTOM",
            Self::Left => "LEFT",
            Self::Right => "RIGHT",
            Self::Floating => "DETACH",
        }
    }
}

/// Per-step velocity, release and fine pitch editor state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepEdit {
    /// Rack channel index.
    pub channel: usize,
    /// Step index.
    pub step: usize,
    /// Velocity 1..=127.
    pub velocity: u8,
    /// Gate length as a percent of one step, 5..=200.
    pub release: u8,
    /// Fine pitch in cents, -100..=100.
    pub pitch: i8,
}

/// A playlist track group header with its lane range.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackGroup {
    /// Group name.
    pub name: String,
    /// First track index.
    pub first: usize,
    /// Number of lanes in the group.
    pub count: usize,
    /// True when the lanes are hidden.
    pub collapsed: bool,
}

/// What a plugin picker selection will do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerTarget {
    /// Add a channel to the rack.
    Channel,
    /// Add an insert to the selected mixer track.
    Insert,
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
    Flac,
}

impl ExportFormat {
    const ALL: [Self; 5] = [Self::Wav16, Self::Wav24, Self::Wav32, Self::Mp3, Self::Flac];

    const fn label(self) -> &'static str {
        match self {
            Self::Wav16 => "WAV 16-bit",
            Self::Wav24 => "WAV 24-bit",
            Self::Wav32 => "WAV 32-bit float",
            Self::Mp3 => "MP3",
            Self::Flac => "FLAC 24-bit",
        }
    }

    const fn suffix(self) -> &'static str {
        match self {
            Self::Wav16 | Self::Wav24 | Self::Wav32 => "wav",
            Self::Mp3 => "mp3",
            Self::Flac => "flac",
        }
    }

    fn write(
        self,
        path: &std::path::Path,
        audio: &rustdaw_project::RenderedAudio,
        bitrate_kbps: u32,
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
            Self::Mp3 => rustdaw_project::write_mp3(path, audio, bitrate_kbps),
            Self::Flac => rustdaw_project::flac_encode::write_flac(
                path,
                &audio.samples,
                audio.sample_rate,
                audio.channels,
                audio.frames,
                24,
            )
            .map_err(|error| rustdaw_project::ProjectError::Encode(error.to_string())),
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
    ResizePattern(usize),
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
    /// False shows bars:beats:ticks; true shows min:sec:ms.
    pub time_mode_secs: bool,
    /// Show the toolbar oscilloscope.
    pub show_scope: bool,
    /// Last master scope samples, copied before drawing.
    scope_samples: Vec<f32>,
    /// Active piano roll tool.
    pub piano_tool: PianoTool,
    /// Active bottom lane.
    pub lane_kind: LaneKind,
    /// Highlight the active scale in the piano roll.
    pub show_scale: bool,
    /// Scale root pitch class 0..=11.
    pub scale_root: u8,
    /// True for a minor scale.
    pub scale_minor: bool,
    /// Draw ghost notes from other patterns.
    pub ghost_notes: bool,
    /// Open per-step edit popup.
    step_edit: Option<StepEdit>,
    /// Channel shown in the rack velocity graph.
    rack_graph_channel: usize,
    /// Per-step velocity, release and pitch for rack editing.
    rack_step_velocity: Vec<Vec<u8>>,
    /// Rack channel volume in dB.
    rack_volume: Vec<f32>,
    /// Rack channel pan, -64..=64.
    rack_pan: Vec<f32>,
    /// Mixer dock position.
    pub mixer_dock: PanelDock,
    /// Show the mixer panel.
    pub show_mixer: bool,
    /// Stereo separation per strip, -64..=64.
    mixer_stereo: Vec<f32>,
    /// Inline mixer rename state.
    mixer_rename: Option<(usize, String)>,
    /// Track header colour index per lane.
    track_colors: Vec<u8>,
    /// Per-lane pixel height in the playlist.
    track_heights: Vec<f32>,
    /// Locked playlist lanes.
    track_locks: Vec<bool>,
    /// Collapsible playlist track groups.
    track_groups: Vec<TrackGroup>,
    /// Selected automation clip in the playlist.
    pub playlist_selected_auto: Option<u64>,
    /// Pattern being dragged from the picker onto the playlist.
    picker_drag: Option<u32>,
    /// Browser search text.
    pub browser_search: String,
    /// Starred sample names.
    browser_starred: Vec<String>,
    /// Project settings dialog open.
    project_settings_open: bool,
    /// Audio settings dialog open.
    audio_settings_open: bool,
    /// Plugin picker dialog open.
    plugin_picker_open: bool,
    /// Channel or insert target for the plugin picker.
    picker_target: PickerTarget,
    /// Default output device name.
    audio_output_name: String,
    /// Selected audio input device.
    audio_input_name: String,
    /// Last input capture peak.
    audio_input_peak: f32,
    /// Input capture status line.
    audio_input_status: String,
    /// Automation clip editor window open.
    automation_editor_open: bool,
    /// Edison sample editor window open.
    edison_open: bool,
    /// Edison editor buffer.
    edison: Option<rustdaw_stock::EdisonBuffer>,
    /// Path loaded into Edison.
    edison_path: String,
    /// Edison status line.
    edison_status: String,
    /// Recently opened project paths.
    recent_projects: Vec<String>,
    /// Requested buffer size in the audio settings.
    audio_buffer_size: usize,
    /// Requested sample rate in the audio settings.
    audio_sample_rate: u32,
    /// Requested buffer size in the audio settings.
    /// Plugin parameter dialog base state for stock windows later.
    /// MP3 export bitrate in kbps.
    export_bitrate: u32,
    /// Copied piano roll notes for paste.
    note_clipboard: Vec<Note>,
    /// Time of the last autosave backup.
    autosave_last: std::time::Instant,
    /// Autosave toggle, mirrored into settings.
    autosave_enabled: bool,
    /// Autosave interval in minutes.
    autosave_minutes: f32,
    /// Note index shown in the piano roll properties dialog.
    note_props: Option<usize>,
    /// Open stock plugin editor window.
    stock_editor: Option<StockEditor>,
    /// Show the keyboard shortcut reference window.
    shortcuts_open: bool,
    /// The window moved or resized since the last settings save.
    window_dirty: bool,
    /// Piano roll event list editor window open.
    event_editor_open: bool,
    /// True when the audio dialog opened from a mixer record-arm button.
    audio_dialog_arm: bool,
}

/// True when one browser sound passes the search text and the active filter
/// chip. The filters use FL-style name keywords because sample files carry no
/// embedded tags.
fn browser_entry_visible(
    entry: &rustdaw_project::browser::SampleEntry,
    filter: u8,
    search: &str,
) -> bool {
    let haystack = format!("{} {}", entry.name, entry.path.display()).to_ascii_lowercase();
    for token in search.split_whitespace() {
        if !haystack.contains(&token.to_ascii_lowercase()) {
            return false;
        }
    }
    let any = |keywords: &[&str]| keywords.iter().any(|keyword| haystack.contains(keyword));
    match filter {
        1 => any(&[
            "edm",
            "hip",
            "hop",
            "trap",
            "house",
            "techno",
            "trance",
            "dubstep",
            "rock",
            "jazz",
            "pop",
            "dnb",
            "lofi",
            "lo-fi",
            "ambient",
            "funk",
            "reggae",
            "classical",
            "rnb",
            "r&b",
            "world",
            "genre",
        ]),
        2 => any(&[
            "kick", "snare", "hat", "clap", "rim", "tom", "perc", "bass", "lead", "pad", "piano",
            "keys", "organ", "guitar", "string", "brass", "synth", "arp", "pluck", "bell", "vox",
            "vocal", "choir", "fx", "riser", "impact",
        ]),
        3 => {
            any(&[
                "kick", "snare", "hat", "clap", "rim", "shot", "one-shot", "oneshot", "hit", "tom",
                "perc", "stab", "impact", "sub",
            ]) && !any(&["loop", "break", "groove", "fill"])
        }
        4 => any(&["loop", "break", "beat", "groove", "fill", "melody"]),
        _ => true,
    }
}

/// Display name for a stock plugin key.
fn stock_display_name(key: &str) -> String {
    match key {
        "three_osc" => "3xOsc".to_string(),
        "sytrus" => "Sytrus".to_string(),
        "flex" => "FLEX".to_string(),
        "directwave" => "DirectWave".to_string(),
        "fpc" => "FPC".to_string(),
        "slicex" => "Slicex".to_string(),
        "gross_beat" => "Gross Beat".to_string(),
        "soundgoodizer" => "Soundgoodizer".to_string(),
        "maximus" => "Maximus".to_string(),
        "parametric_eq2" => "Parametric EQ 2".to_string(),
        "fruity_limiter" => "Fruity Limiter".to_string(),
        other => other.to_string(),
    }
}

/// Editor window state for one rustdaw-stock effect or generator clone.
struct StockEditor {
    key: String,
    title: String,
    track: u32,
    slot: u8,
    status: String,
    eq: rustdaw_stock::ParametricEq2,
    eq_selected: usize,
    eq_drag: Option<usize>,
    limiter: rustdaw_stock::FruityLimiter,
    limiter_params: rustdaw_stock::FruityLimiterParams,
    gross_beat: rustdaw_stock::GrossBeat,
    gb_params: rustdaw_stock::GrossBeatParams,
    soundgoodizer: rustdaw_stock::Soundgoodizer,
    sg_params: rustdaw_stock::SoundgoodizerParams,
    maximus: rustdaw_stock::Maximus,
    maximus_params: rustdaw_stock::MaximusParams,
    three_osc: rustdaw_stock::ThreeOsc,
    sytrus: rustdaw_stock::Sytrus,
    flex: rustdaw_stock::Flex,
    flex_preset: usize,
    directwave: rustdaw_stock::DirectWave,
    fpc: rustdaw_stock::Fpc,
    slicex: rustdaw_stock::Slicex,
    slice_stretch: f32,
    dw_gain: f32,
    selected_pad: usize,
    patcher: rustdaw_stock::Patcher,
    patcher_selected: Option<u32>,
    patcher_from: Option<u32>,
    dashboard: rustdaw_stock::ControlSurface,
}

impl StockEditor {
    fn new(key: &str, title: &str, track: u32, slot: u8) -> Option<Self> {
        const RATE: u32 = 48_000;
        let mut patcher = rustdaw_stock::Patcher::new(RATE, 2, 512).ok()?;
        let input = patcher
            .add_node(rustdaw_stock::NodeKind::Input, "Input", (36.0, 70.0))
            .ok()?;
        let gain = patcher
            .add_node(rustdaw_stock::NodeKind::Gain, "Gain", (190.0, 70.0))
            .ok()?;
        let output = patcher
            .add_node(rustdaw_stock::NodeKind::Output, "Output", (350.0, 70.0))
            .ok()?;
        let _ = patcher.add_connection(input, gain, 1.0);
        let _ = patcher.add_connection(gain, output, 1.0);
        let mut dashboard = rustdaw_stock::ControlSurface::new();
        if let Ok(source) = rustdaw_stock::MidiSource::control_change(0, 1) {
            let _ = dashboard.add_mapping(
                "CC 1 - Insert 1 Volume",
                source,
                200,
                "Insert 1 Volume",
                0.0,
                1.0,
                rustdaw_stock::MappingCurve::Linear,
            );
        }
        let limiter_params = rustdaw_stock::FruityLimiterParams::default();
        let gb_params = rustdaw_stock::GrossBeatParams::default();
        let sg_params = rustdaw_stock::SoundgoodizerParams::default();
        let maximus_params = rustdaw_stock::MaximusParams::default();
        Some(Self {
            key: key.to_string(),
            title: title.to_string(),
            track,
            slot,
            status: String::new(),
            eq: rustdaw_stock::ParametricEq2::new(RATE).ok()?,
            eq_selected: 0,
            eq_drag: None,
            limiter: rustdaw_stock::FruityLimiter::new(RATE).ok()?,
            limiter_params,
            gross_beat: rustdaw_stock::GrossBeat::new(RATE).ok()?,
            gb_params,
            soundgoodizer: rustdaw_stock::Soundgoodizer::new(RATE).ok()?,
            sg_params,
            maximus: rustdaw_stock::Maximus::new(RATE).ok()?,
            maximus_params,
            three_osc: rustdaw_stock::ThreeOsc::new(RATE).ok()?,
            sytrus: rustdaw_stock::Sytrus::new(RATE).ok()?,
            flex: rustdaw_stock::Flex::new(RATE).ok()?,
            flex_preset: 0,
            directwave: rustdaw_stock::DirectWave::new(RATE).ok()?,
            fpc: rustdaw_stock::Fpc::new(RATE).ok()?,
            slicex: rustdaw_stock::Slicex::new(RATE).ok()?,
            slice_stretch: 1.0,
            dw_gain: 1.0,
            selected_pad: 0,
            patcher,
            patcher_selected: None,
            patcher_from: None,
            dashboard,
        })
    }
}

/// Map a stock display name or key to the canonical stock key.
fn stock_key_from_name(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "parametric eq 2" | "parametric_eq2" | "fruity parametric eq 2" => Some("parametric_eq2"),
        "fruity limiter" | "fruity_limiter" | "limiter" => Some("fruity_limiter"),
        "gross beat" | "gross_beat" => Some("gross_beat"),
        "soundgoodizer" => Some("soundgoodizer"),
        "maximus" => Some("maximus"),
        "3xosc" | "3x osc" | "three_osc" | "3x osc (stock)" => Some("three_osc"),
        "sytrus" => Some("sytrus"),
        "flex" => Some("flex"),
        "directwave" => Some("directwave"),
        "fpc" => Some("fpc"),
        "slicex" => Some("slicex"),
        "patcher" => Some("patcher"),
        "dashboard" => Some("dashboard"),
        _ => None,
    }
}

/// Draw a labelled f32 slider row clamped to a range.
fn stock_slider(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
) -> bool {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).size(8.5).color(fl::TEXT));
        ui.add(
            egui::Slider::new(value, range)
                .show_value(true)
                .suffix(suffix),
        )
        .changed()
    })
    .inner
}

/// Deferred channel rack edits, applied after the row loop releases the borrow.
enum RackAction {
    Toggle(usize, usize),
    Mute(usize),
    Add,
    Clone(usize),
    Delete(usize),
    MoveUp(usize),
    MoveDown(usize),
    Assign(usize, u32),
    EditStep(usize, usize),
    OpenPiano(usize),
    Graph(usize),
    #[allow(dead_code)]
    StepVelocity(usize, usize, u8),
}

/// Small painted rack knob with vertical drag and double-click reset.
fn rack_knob(
    ui: &mut egui::Ui,
    rect: Rect,
    value: &mut f32,
    min: f32,
    max: f32,
    default: f32,
    label: &str,
) -> Response {
    let mut response = ui.interact(rect, egui::Id::new(("rack-knob", rect.min.x as i32, rect.min.y as i32, label)), Sense::click_and_drag());
    if response.dragged() {
        let delta = ui.input(|input| input.pointer.delta().y);
        *value = (*value - delta * (max - min) / 110.0).clamp(min, max);
        response.mark_changed();
    }
    if response.double_clicked() {
        *value = default;
        response.mark_changed();
    }
    let center = Pos2::new(rect.center().x, rect.top() + rect.width() * 0.45);
    let radius = rect.width() * 0.42;
    let painter = ui.painter();
    painter.circle_filled(center, radius + 1.5, fl::DEEP);
    painter.circle_filled(center, radius, fl::PANEL_LIGHT);
    painter.circle_stroke(center, radius, Stroke::new(1.0_f32, fl::BORDER));
    let fraction = ((*value - min) / (max - min).max(f32::EPSILON)).clamp(0.0, 1.0);
    let angle = (135.0 + 270.0 * fraction).to_radians();
    let direction = Vec2::new(angle.cos(), angle.sin());
    painter.line_segment(
        [
            center + direction * 1.5,
            center + direction * (radius - 1.5),
        ],
        Stroke::new(1.5_f32, fl::ORANGE_LIGHT),
    );
    painter.text(
        Pos2::new(rect.center().x, rect.bottom()),
        Align2::CENTER_BOTTOM,
        label,
        FontId::proportional(6.5),
        fl::MUTED,
    );
    response.on_hover_text(format!("{label}: {:.2} (double-click reset)", *value))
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
        let project_track_count = project.tracks().len();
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
            snap: SnapGrid::Step,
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
            time_mode_secs: false,
            show_scope: true,
            scope_samples: Vec::new(),
            piano_tool: PianoTool::Draw,
            lane_kind: LaneKind::Velocity,
            show_scale: false,
            scale_root: 0,
            scale_minor: true,
            ghost_notes: true,
            step_edit: None,
            rack_graph_channel: 0,
            rack_step_velocity: Vec::new(),
            rack_volume: Vec::new(),
            rack_pan: Vec::new(),
            mixer_dock: PanelDock::Bottom,
            show_mixer: true,
            mixer_stereo: Vec::new(),
            mixer_rename: None,
            track_colors: vec![0; project_track_count],
            track_heights: vec![30.0; project_track_count],
            track_locks: vec![false; project_track_count],
            track_groups: Vec::new(),
            playlist_selected_auto: None,
            picker_drag: None,
            browser_search: String::new(),
            browser_starred: Vec::new(),
            project_settings_open: false,
            audio_settings_open: false,
            plugin_picker_open: false,
            picker_target: PickerTarget::Channel,
            audio_output_name: String::new(),
            audio_input_name: String::new(),
            audio_input_peak: 0.0,
            audio_input_status: "Open Audio Settings to test the input device.".to_string(),
            automation_editor_open: false,
            edison_open: false,
            edison: None,
            edison_path: String::new(),
            edison_status: String::new(),
            recent_projects: Vec::new(),
            audio_buffer_size: 512,
            audio_sample_rate: 48_000,
            export_bitrate: 192,
            note_clipboard: Vec::new(),
            autosave_last: std::time::Instant::now(),
            autosave_enabled: true,
            autosave_minutes: 5.0,
            note_props: None,
            stock_editor: None,
            shortcuts_open: false,
            window_dirty: false,
            event_editor_open: false,
            audio_dialog_arm: false,
        };
        state.rack_step_velocity = vec![vec![100; 16]; state.rack.len()];
        state.rack_volume = vec![0.0; state.rack.len()];
        state.rack_pan = vec![0.0; state.rack.len()];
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
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::C)) {
            self.copy_notes(false);
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::X)) {
            self.copy_notes(true);
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::V)) {
            self.paste_notes();
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::A)) {
            self.editor.select_all();
            self.status = format!("Selected {} note(s)", self.selected_count());
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::D)) {
            self.duplicate_selected();
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::N)) {
            self.new_project();
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::O)) {
            self.open_error.clear();
            self.open_dialog = true;
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::E)) {
            self.export_dialog = true;
            return;
        }
        if ctx.input_mut(|input| {
            input.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                || input.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
        }) {
            if self.selected_count() > 0 {
                self.delete_selected();
            }
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F8)) {
            self.tab = EditorTab::Rack;
            self.show_channel_rack = true;
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F9)) {
            self.show_browser = !self.show_browser;
            self.save_settings();
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F11)) {
            self.project_settings_open = true;
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::P)) {
            self.picker_target = PickerTarget::Channel;
            self.plugin_picker_open = true;
        }
    }

    /// Copy the selected notes (or every note when none is selected) and
    /// optionally delete them for a cut.
    fn copy_notes(&mut self, cut: bool) {
        let selection = self.editor.selection().clone();
        let notes: Vec<Note> = self
            .editor
            .notes()
            .iter()
            .enumerate()
            .filter(|(index, _)| selection.is_empty() || selection.contains(index))
            .map(|(_, note)| note.clone())
            .collect();
        if notes.is_empty() {
            return;
        }
        let count = notes.len();
        self.note_clipboard = notes;
        if cut {
            self.commit("Cut notes");
            let removed = self.editor.delete_selected();
            self.sync_editor_to_pattern();
            self.refresh_velocity();
            self.status = format!("Cut {removed} note(s)");
        } else {
            self.status = format!("Copied {count} note(s)");
        }
    }

    /// Paste the note clipboard starting at the playhead or the first visible tick.
    fn paste_notes(&mut self) {
        if self.note_clipboard.is_empty() {
            self.status = "Note clipboard is empty".to_string();
            return;
        }
        let base = self
            .note_clipboard
            .iter()
            .map(|note| note.start)
            .min()
            .unwrap_or(0);
        let target = {
            let playhead = self.active_position();
            if playhead > 0 {
                playhead
            } else {
                self.view.scroll_tick.max(0)
            }
        };
        let grid = self.snap.ticks().max(1);
        let target = target / grid * grid;
        let mut added = 0;
        let mut new_indices = Vec::new();
        let clipboard = self.note_clipboard.clone();
        for note in &clipboard {
            let mut copy = note.clone();
            copy.start = target + (note.start - base).max(0);
            copy.selected = false;
            let before = self.snapshot();
            match self.editor.add_note(copy) {
                Ok(index) => {
                    self.history.commit("Paste notes", before);
                    new_indices.push(index);
                    added += 1;
                }
                Err(error) => self.status = error.to_string(),
            }
        }
        if added > 0 {
            // NoteSet keeps notes sorted; select the pasted notes by tick range.
            self.editor.clear_selection();
            let pasted_indices: Vec<usize> = self
                .editor
                .notes()
                .iter()
                .enumerate()
                .filter(|(_, note)| {
                    note.start >= target
                        && clipboard
                            .iter()
                            .any(|source| note.start == target + (source.start - base).max(0))
                })
                .map(|(index, _)| index)
                .collect();
            for index in pasted_indices {
                self.select_note(index);
            }
            let _ = new_indices;
            self.sync_editor_to_pattern();
            self.refresh_velocity();
            self.status = format!("Pasted {added} note(s) at tick {target}");
        }
    }

    /// Create a four-bar automation clip for one parameter on the selected track.
    fn create_automation_clip(&mut self, label: &str, parameter: u32, value: f64) {
        let Some(track_id) = self
            .project
            .tracks()
            .get(self.selected_track)
            .map(|track| track.id)
        else {
            self.status = "Select a track before creating an automation clip".to_string();
            return;
        };
        let start = self.active_position().max(0);
        let length = 4 * rustdaw_sequencer::BAR_TICKS;
        let target = rustdaw_playlist::automation::AutomationTarget {
            parameter,
            label: label.to_string(),
        };
        let value = value.clamp(0.0, 1.0);
        let mut clip = match rustdaw_playlist::automation::AutomationClip::new(
            track_id,
            target,
            start,
            length,
            0,
            rustdaw_playlist::automation::AutomationMode::Envelope,
        ) {
            Ok(clip) => clip,
            Err(error) => {
                self.status = error.to_string();
                return;
            }
        };
        for point in [
            rustdaw_playlist::automation::AutomationPoint {
                tick: 0,
                value,
                tension: 0.0,
                curve: rustdaw_playlist::automation::CurveMode::Linear,
            },
            rustdaw_playlist::automation::AutomationPoint {
                tick: length / 2,
                value,
                tension: 0.0,
                curve: rustdaw_playlist::automation::CurveMode::Linear,
            },
            rustdaw_playlist::automation::AutomationPoint {
                tick: length - 1,
                value,
                tension: 0.0,
                curve: rustdaw_playlist::automation::CurveMode::Linear,
            },
        ] {
            if let Err(error) = clip.add_point(point) {
                self.status = error.to_string();
                return;
            }
        }
        let before = self.snapshot();
        match self.project.add_automation(clip.clone()) {
            Ok(id) => {
                clip.id = id;
                self.automation = AutomationEditor::new(clip);
                self.playlist_selected_auto = Some(id);
                self.history.commit("Create automation clip", before);
                self.sync_automation();
                self.status = format!("Created automation clip: {label}");
            }
            Err(error) => self.status = error.to_string(),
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
        // A project plugin records its kind, so a VST3 or CLAP module with a
        // stock-looking name still opens its vendor editor.
        let project_plugin = slot.and_then(|slot| {
            self.project
                .plugins()
                .iter()
                .find(|plugin| plugin.track == Some(track) && plugin.insert == Some(slot))
                .cloned()
        });
        let stock = match project_plugin.as_ref() {
            Some(plugin) if plugin.kind == "stock" => {
                Some((plugin.path.clone(), plugin.name.clone()))
            }
            Some(_) => None,
            None => stock_key_from_name(name).map(|key| (key.to_string(), name.to_string())),
        };
        if let Some((key, title)) = stock {
            self.open_stock_editor(&key, &title, track, slot.unwrap_or(255));
            return;
        }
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

    /// Keyboard shortcut reference, opened from HELP > Keyboard shortcuts.
    fn shortcuts_dialog(&mut self, ctx: &egui::Context) {
        if !self.shortcuts_open {
            return;
        }
        let mut open = true;
        egui::Window::new("Keyboard shortcuts")
            .collapsible(false)
            .resizable(false)
            .default_width(430.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(egui::RichText::new("TRANSPORT").size(8.5).color(fl::ORANGE));
                for (keys, action) in [
                    ("Space", "Play / pause"),
                    ("Esc", "Stop and return to start"),
                    ("R", "Toggle record"),
                    ("L", "Toggle pattern / song mode"),
                ] {
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [150.0, 16.0],
                            egui::Label::new(
                                egui::RichText::new(keys).monospace().size(9.0).color(fl::ORANGE_LIGHT),
                            ),
                        );
                        ui.label(egui::RichText::new(action).size(9.0).color(fl::TEXT));
                    });
                }
                ui.separator();
                ui.label(egui::RichText::new("WINDOWS").size(8.5).color(fl::ORANGE));
                for (keys, action) in [
                    ("F5", "Playlist"),
                    ("F6", "Piano roll"),
                    ("F7", "Mixer"),
                    ("F8", "Channel rack"),
                    ("F9", "Browser"),
                    ("F11", "Project settings"),
                ] {
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [150.0, 16.0],
                            egui::Label::new(
                                egui::RichText::new(keys).monospace().size(9.0).color(fl::ORANGE_LIGHT),
                            ),
                        );
                        ui.label(egui::RichText::new(action).size(9.0).color(fl::TEXT));
                    });
                }
                ui.separator();
                ui.label(egui::RichText::new("EDITING AND FILES").size(8.5).color(fl::ORANGE));
                for (keys, action) in [
                    ("Ctrl+Z / Ctrl+Shift+Z", "Undo / redo"),
                    ("Ctrl+Y", "Redo"),
                    ("Ctrl+C / Ctrl+X / Ctrl+V", "Copy / cut / paste notes"),
                    ("Ctrl+A", "Select all notes"),
                    ("Ctrl+D", "Duplicate selection"),
                    ("Delete / Backspace", "Delete selection"),
                    ("Ctrl+S", "Save project"),
                    ("Ctrl+N", "New project"),
                    ("Ctrl+O", "Open project"),
                    ("Ctrl+E", "Export audio"),
                    ("Ctrl+P", "Open plugin picker"),
                ] {
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [170.0, 16.0],
                            egui::Label::new(
                                egui::RichText::new(keys).monospace().size(9.0).color(fl::ORANGE_LIGHT),
                            ),
                        );
                        ui.label(egui::RichText::new(action).size(9.0).color(fl::TEXT));
                    });
                }
                ui.separator();
                ui.label(
                    egui::RichText::new("Right-click steps, knobs, inserts, clips and tracks for FL context menus. Double-click an insert to open its editor.")
                        .size(8.0)
                        .color(fl::MUTED),
                );
            });
        if !open {
            self.shortcuts_open = false;
        }
    }

    /// Open the stock editor for one rustdaw-stock plugin key.
    fn open_stock_editor(&mut self, key: &str, title: &str, track: u32, slot: u8) {
        match StockEditor::new(key, title, track, slot) {
            Some(editor) => {
                self.plugin_params = None;
                self.stock_editor = Some(editor);
                self.status = format!("{title}: stock editor opened");
            }
            None => self.status = format!("{title}: stock editor could not start"),
        }
    }

    /// Open the stock editor for the generator loaded on one rack channel.
    fn open_instrument_editor(&mut self, instrument: &str, name: &str, track: u32) {
        if let Some(key) = stock_key_from_name(instrument) {
            self.open_stock_editor(key, name, track, 255);
        } else {
            self.status = format!("{name}: no stock editor for instrument '{instrument}'");
        }
    }

    /// Visual editors for the fourteen rustdaw-stock clones.
    fn stock_editor_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.stock_editor.take() else {
            return;
        };
        let mut open = true;
        egui::Window::new(format!("{} - stock editor", editor.title))
            .collapsible(false)
            .resizable(true)
            .default_size([580.0, 460.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{}   track {}   slot {}   clean-room Rust DSP clone",
                        editor.key,
                        editor.track + 1,
                        if editor.slot == 255 {
                            "instrument".to_string()
                        } else {
                            (editor.slot + 1).to_string()
                        }
                    ))
                    .size(8.0)
                    .color(fl::MUTED),
                );
                fl::separator(ui);
                match editor.key.as_str() {
                    "parametric_eq2" => {
                        ui.label(
                            egui::RichText::new("FRUITY PARAMETRIC EQ 2")
                                .size(10.0)
                                .strong()
                                .color(fl::ORANGE),
                        );
                        let graph_width = ui.available_width().max(360.0);
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(graph_width, 190.0),
                            Sense::click_and_drag(),
                        );
                        let painter = ui.painter().with_clip_rect(rect);
                        painter.rect_filled(rect, 2.0, fl::DEEP);
                        painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
                        let log_min = 20.0_f32.log10();
                        let fx = |freq: f32| -> f32 {
                            let clamped = freq.clamp(20.0, 20_000.0);
                            rect.left()
                                + rect.width() * (clamped.log10() - log_min) / 3.0
                        };
                        let fy = |db: f32| -> f32 {
                            rect.top() + rect.height() * (0.5 - db.clamp(-24.0, 24.0) / 48.0)
                        };
                        for db in [-24.0_f32, -12.0, 0.0, 12.0, 24.0] {
                            let y = fy(db);
                            painter.line_segment(
                                [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                                Stroke::new(
                                    if db == 0.0 { 1.0_f32 } else { 0.5_f32 },
                                    if db == 0.0 { fl::GRID_STRONG } else { fl::GRID },
                                ),
                            );
                            painter.text(
                                Pos2::new(rect.left() + 3.0, y - 1.0),
                                Align2::LEFT_BOTTOM,
                                format!("{db:+.0}"),
                                FontId::monospace(7.0),
                                fl::MUTED,
                            );
                        }
                        for (freq, label) in [
                            (50.0_f32, "50"),
                            (100.0, "100"),
                            (500.0, "500"),
                            (1_000.0, "1k"),
                            (5_000.0, "5k"),
                            (10_000.0, "10k"),
                        ] {
                            let x = fx(freq);
                            painter.line_segment(
                                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                                Stroke::new(0.5_f32, fl::GRID),
                            );
                            painter.text(
                                Pos2::new(x + 2.0, rect.bottom() - 1.0),
                                Align2::LEFT_BOTTOM,
                                label,
                                FontId::monospace(7.0),
                                fl::MUTED,
                            );
                        }
                        // Combined magnitude response.
                        let mut line: Vec<Pos2> = Vec::with_capacity(97);
                        for step in 0..=96 {
                            let t = step as f32 / 96.0;
                            let freq = 10.0_f32.powf(log_min + 3.0 * t);
                            let db = editor.eq.magnitude_db(freq);
                            line.push(Pos2::new(rect.left() + rect.width() * t, fy(db)));
                        }
                        for pair in line.windows(2) {
                            painter.line_segment(
                                [pair[0], pair[1]],
                                Stroke::new(1.8_f32, fl::GREEN),
                            );
                        }
                        let mut handles: Vec<(usize, Pos2)> = Vec::new();
                        for index in 0..rustdaw_stock::EQ2_BANDS {
                            if let Some(band) = editor.eq.band(index) {
                                let center = Pos2::new(fx(band.frequency), fy(band.gain_db));
                                handles.push((index, center));
                                let rgb = rustdaw_stock::BAND_COLORS[index];
                                let color = Color32::from_rgb(
                                    ((rgb >> 16) & 0xff) as u8,
                                    ((rgb >> 8) & 0xff) as u8,
                                    (rgb & 0xff) as u8,
                                );
                                let fill = if band.enabled {
                                    color
                                } else {
                                    color.gamma_multiply(0.3)
                                };
                                painter.circle_filled(
                                    center,
                                    if editor.eq_selected == index { 7.0 } else { 5.0 },
                                    fill,
                                );
                                painter.circle_stroke(
                                    center,
                                    7.5,
                                    Stroke::new(
                                        1.4_f32,
                                        if editor.eq_selected == index {
                                            fl::WHITE
                                        } else {
                                            fl::BORDER
                                        },
                                    ),
                                );
                                painter.text(
                                    Pos2::new(center.x, center.y - 9.0),
                                    Align2::CENTER_BOTTOM,
                                    format!("{}", index + 1),
                                    FontId::monospace(7.0),
                                    fl::WHITE,
                                );
                            }
                        }
                        let freq_at = |x: f32| -> f32 {
                            let t = ((x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                            10.0_f32.powf(log_min + 3.0 * t)
                        };
                        let gain_at = |y: f32| -> f32 {
                            ((0.5 - (y - rect.top()) / rect.height()) * 48.0).clamp(-24.0, 24.0)
                        };
                        if response.drag_started() || response.clicked() {
                            if let Some(pointer) = response.interact_pointer_pos() {
                                if let Some((index, _)) = handles
                                    .iter()
                                    .min_by(|a, b| {
                                        let da = a.1.distance(pointer);
                                        let db = b.1.distance(pointer);
                                        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                                    })
                                    .filter(|(_, center)| center.distance(pointer) <= 18.0)
                                {
                                    editor.eq_selected = *index;
                                    if response.drag_started() {
                                        editor.eq_drag = Some(*index);
                                    }
                                }
                            }
                        }
                        if response.dragged() {
                            if let (Some(index), Some(pointer)) =
                                (editor.eq_drag, response.interact_pointer_pos())
                            {
                                if let Some(mut band) = editor.eq.band(index) {
                                    band.frequency = freq_at(pointer.x);
                                    band.gain_db = gain_at(pointer.y);
                                    let _ = editor.eq.set_band(index, band);
                                    editor.eq_selected = index;
                                }
                            }
                        }
                        if response.drag_stopped() {
                            editor.eq_drag = None;
                        }
                        ui.horizontal(|ui| {
                            for index in 0..rustdaw_stock::EQ2_BANDS {
                                let rgb = rustdaw_stock::BAND_COLORS[index];
                                let color = Color32::from_rgb(
                                    ((rgb >> 16) & 0xff) as u8,
                                    ((rgb >> 8) & 0xff) as u8,
                                    (rgb & 0xff) as u8,
                                );
                                if fl::chip(ui, &format!("{}", index + 1), editor.eq_selected == index)
                                    .clicked()
                                {
                                    editor.eq_selected = index;
                                }
                                let _ = color;
                            }
                            if fl::chip(ui, "RESET", false).clicked() {
                                editor.eq.reset();
                                editor.status = "EQ reset to flat bands".to_string();
                            }
                        });
                        let selected = editor.eq_selected;
                        if let Some(mut band) = editor.eq.band(selected) {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(rustdaw_stock::BAND_NAMES[selected])
                                        .size(9.0)
                                        .color(fl::ORANGE_LIGHT),
                                );
                                egui::ComboBox::from_id_source("eq-band-kind")
                                    .selected_text(band.kind.label())
                                    .show_ui(ui, |ui| {
                                        for kind in rustdaw_stock::Eq2BandType::ALL {
                                            if ui
                                                .selectable_label(band.kind == kind, kind.label())
                                                .clicked()
                                            {
                                                band.kind = kind;
                                                let _ = editor.eq.set_band(selected, band);
                                            }
                                        }
                                    });
                                let mut enabled = band.enabled;
                                if ui.checkbox(&mut enabled, "On").changed() {
                                    band.enabled = enabled;
                                    let _ = editor.eq.set_enabled(selected, enabled);
                                }
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{:.0} Hz  {:+.1} dB  Q {:.2}",
                                        band.frequency, band.gain_db, band.q
                                    ))
                                    .size(8.0)
                                    .color(fl::MUTED),
                                );
                            });
                            let mut gain = band.gain_db;
                            if ui
                                .add(egui::Slider::new(&mut gain, -24.0..=24.0).text("Gain dB"))
                                .changed()
                            {
                                band.gain_db = gain;
                                let _ = editor.eq.set_band(selected, band);
                            }
                            let mut q = band.q;
                            if ui
                                .add(egui::Slider::new(&mut q, 0.1..=20.0).text("Q"))
                                .changed()
                            {
                                band.q = q;
                                let _ = editor.eq.set_band(selected, band);
                            }
                            let mut freq = band.frequency;
                            if stock_slider(ui, "Frequency", &mut freq, 20.0..=20_000.0, " Hz") {
                                band.frequency = freq;
                                let _ = editor.eq.set_band(selected, band);
                            }
                        }
                    }
                    "fruity_limiter" => {
                        ui.label(
                            egui::RichText::new("FRUITY LIMITER")
                                .size(10.0)
                                .strong()
                                .color(fl::ORANGE),
                        );
                        ui.horizontal(|ui| {
                            for mode in rustdaw_stock::LimiterMode::ALL {
                                if fl::chip(ui, &mode.label().to_uppercase(), editor.limiter_params.mode == mode)
                                    .clicked()
                                {
                                    editor.limiter_params.mode = mode;
                                    let _ = editor.limiter.set_params(editor.limiter_params);
                                }
                            }
                            ui.label(
                                egui::RichText::new(format!(
                                    "GR {:.1} dB   limiter {:.1} dB",
                                    editor.limiter.current_gain_reduction_db(),
                                    editor.limiter.limiter_reduction_db()
                                ))
                                .size(8.0)
                                .color(fl::MUTED),
                            );
                        });
                        // Envelope display.
                        let env = editor.limiter.envelope();
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width().max(360.0), 100.0),
                            Sense::hover(),
                        );
                        let painter = ui.painter().with_clip_rect(rect);
                        painter.rect_filled(rect, 2.0, fl::DEEP);
                        painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
                        painter.text(
                            Pos2::new(rect.left() + 4.0, rect.top() + 2.0),
                            Align2::LEFT_TOP,
                            "GAIN REDUCTION ENVELOPE",
                            FontId::monospace(7.5),
                            fl::MUTED,
                        );
                        let max_gr = 24.0_f32;
                        let mut previous: Option<Pos2> = None;
                        for (index, value) in env.iter().enumerate() {
                            let x = rect.left() + rect.width() * index as f32 / env.len().max(1) as f32;
                            let reduction = value.abs().clamp(0.0, max_gr) / max_gr;
                            let point = Pos2::new(x, rect.top() + 14.0 + reduction * (rect.height() - 18.0));
                            if let Some(previous) = previous {
                                painter.line_segment([previous, point], Stroke::new(1.4_f32, fl::ORANGE_LIGHT));
                            }
                            previous = Some(point);
                        }
                        let mut params = editor.limiter_params;
                        let mut changed = false;
                        changed |= stock_slider(ui, "Threshold", &mut params.threshold_db, -60.0..=0.0, " dB");
                        changed |= stock_slider(ui, "Ratio", &mut params.ratio, 1.0..=40.0, ":1");
                        changed |= stock_slider(ui, "Gain", &mut params.gain_db, -24.0..=24.0, " dB");
                        changed |= stock_slider(ui, "Attack", &mut params.attack_ms, 0.1..=100.0, " ms");
                        changed |= stock_slider(ui, "Release", &mut params.release_ms, 1.0..=1000.0, " ms");
                        changed |= stock_slider(ui, "Knee", &mut params.knee_db, 0.0..=24.0, " dB");
                        changed |= stock_slider(ui, "Ceiling", &mut params.ceiling_db, -30.0..=0.0, " dB");
                        if changed {
                            editor.limiter_params = params;
                            let _ = editor.limiter.set_params(params);
                        }
                    }
                    "gross_beat" => {
                        ui.label(
                            egui::RichText::new("GROSS BEAT")
                                .size(10.0)
                                .strong()
                                .color(fl::ORANGE),
                        );
                        ui.horizontal_wrapped(|ui| {
                            for pattern in rustdaw_stock::GrossBeatPattern::ALL {
                                if fl::chip(ui, &pattern.label().to_uppercase(), editor.gb_params.pattern == pattern)
                                    .clicked()
                                {
                                    editor.gb_params.pattern = pattern;
                                    let _ = editor.gross_beat.set_params(editor.gb_params);
                                }
                            }
                        });
                        // Time mapping preview grid.
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width().max(360.0), 120.0),
                            Sense::hover(),
                        );
                        let painter = ui.painter().with_clip_rect(rect);
                        painter.rect_filled(rect, 2.0, fl::DEEP);
                        painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
                        painter.text(
                            Pos2::new(rect.left() + 4.0, rect.top() + 2.0),
                            Align2::LEFT_TOP,
                            format!("TIME MAP - {}", editor.gb_params.pattern.label().to_uppercase()),
                            FontId::monospace(7.5),
                            fl::MUTED,
                        );
                        let slices = 16;
                        let center_y = rect.center().y + 6.0;
                        let half = (rect.height() - 28.0) * 0.4;
                        let mut line: Vec<Pos2> = Vec::new();
                        for step in 0..=64 {
                            let t = step as f32 / 64.0;
                            let value = match editor.gb_params.pattern {
                                rustdaw_stock::GrossBeatPattern::Stutter => {
                                    let slice = (t * 4.0).fract();
                                    (slice - 0.5) * 1.6 * editor.gb_params.amount
                                }
                                rustdaw_stock::GrossBeatPattern::Gate => {
                                    if (t * 2.0).fract() < editor.gb_params.time {
                                        -0.6
                                    } else {
                                        0.4
                                    }
                                }
                                rustdaw_stock::GrossBeatPattern::Reverse => {
                                    if (t * 4.0).floor() as i32 % 2 == 0 { 0.3 } else { -0.3 }
                                }
                                rustdaw_stock::GrossBeatPattern::TapeStop => -t * editor.gb_params.amount,
                                rustdaw_stock::GrossBeatPattern::Scratch => {
                                    (t * std::f32::consts::TAU * 2.0).sin() * editor.gb_params.amount
                                }
                                rustdaw_stock::GrossBeatPattern::Sidechain => {
                                    -((t * 2.0).fract() * std::f32::consts::PI).sin().abs() * editor.gb_params.amount
                                }
                            };
                            line.push(Pos2::new(
                                rect.left() + 4.0 + t * (rect.width() - 8.0),
                                center_y - value.clamp(-1.0, 1.0) * half,
                            ));
                        }
                        for column in 0..slices {
                            let x = rect.left() + 4.0 + (rect.width() - 8.0) * column as f32 / slices as f32;
                            painter.line_segment(
                                [Pos2::new(x, rect.top() + 14.0), Pos2::new(x, rect.bottom())],
                                Stroke::new(0.5_f32, fl::GRID),
                            );
                        }
                        for pair in line.windows(2) {
                            painter.line_segment([pair[0], pair[1]], Stroke::new(1.6_f32, fl::ORANGE_LIGHT));
                        }
                        let mut params = editor.gb_params;
                        let mut changed = false;
                        changed |= stock_slider(ui, "Time", &mut params.time, 0.0..=1.0, "");
                        changed |= stock_slider(ui, "Amount", &mut params.amount, 0.0..=1.0, "");
                        changed |= stock_slider(ui, "Volume", &mut params.volume, 0.0..=1.0, "");
                        changed |= stock_slider(ui, "Mix", &mut params.mix, 0.0..=1.0, "");
                        changed |= stock_slider(ui, "Smooth", &mut params.smooth_ms, 0.0..=200.0, " ms");
                        if changed {
                            editor.gb_params = params;
                            let _ = editor.gross_beat.set_params(params);
                        }
                    }
                    "soundgoodizer" => {
                        ui.label(
                            egui::RichText::new("SOUNDGOODIZER")
                                .size(10.0)
                                .strong()
                                .color(fl::ORANGE),
                        );
                        ui.horizontal(|ui| {
                            for mode in rustdaw_stock::SoundgoodizerMode::ALL {
                                if fl::chip(ui, mode.label(), editor.sg_params.mode == mode).clicked() {
                                    editor.sg_params.mode = mode;
                                    let _ = editor.soundgoodizer.set_params(editor.sg_params);
                                }
                            }
                        });
                        let mut amount = editor.sg_params.amount;
                        if ui
                            .add(egui::Slider::new(&mut amount, 0.0..=1.0).text("Amount"))
                            .changed()
                        {
                            editor.sg_params.amount = amount;
                            let _ = editor.soundgoodizer.set_params(editor.sg_params);
                        }
                        ui.add_space(8.0);
                        for (label, value) in [
                            ("Compressor reduction", editor.soundgoodizer.compressor_reduction_db()),
                            ("Limiter reduction", editor.soundgoodizer.limiter_reduction_db()),
                            ("Total gain reduction", editor.soundgoodizer.gain_reduction_db()),
                        ] {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(label).size(8.5).color(fl::TEXT));
                                ui.add(
                                    egui::ProgressBar::new((value.abs() / 24.0).clamp(0.0, 1.0))
                                        .desired_width(180.0)
                                        .text(format!("{value:.1} dB")),
                                );
                            });
                        }
                        ui.label(
                            egui::RichText::new("Four FL character modes: A warm, B punch, C dense, D loud.")
                                .size(8.0)
                                .color(fl::MUTED),
                        );
                    }
                    "maximus" => {
                        ui.label(
                            egui::RichText::new("MAXIMUS")
                                .size(10.0)
                                .strong()
                                .color(fl::ORANGE),
                        );
                        let mut params = editor.maximus_params;
                        let mut changed = false;
                        changed |= stock_slider(ui, "Low/Mid crossover", &mut params.crossover_low_hz, 20.0..=1000.0, " Hz");
                        changed |= stock_slider(ui, "Mid/High crossover", &mut params.crossover_high_hz, 200.0..=16_000.0, " Hz");
                        changed |= stock_slider(ui, "Master ceiling", &mut params.master_ceiling_db, -30.0..=0.0, " dB");
                        changed |= stock_slider(ui, "Master release", &mut params.master_release_ms, 1.0..=1000.0, " ms");
                        changed |= stock_slider(ui, "Low emphasis", &mut params.low_emphasis_db, -12.0..=12.0, " dB");
                        changed |= stock_slider(ui, "High emphasis", &mut params.high_emphasis_db, -12.0..=12.0, " dB");
                        changed |= stock_slider(ui, "Mix", &mut params.mix, 0.0..=1.0, "");
                        ui.separator();
                        ui.columns(3, |columns| {
                            for (index, band) in rustdaw_stock::MaximusBand::ALL.iter().enumerate() {
                                let ui = &mut columns[index];
                                ui.label(
                                    egui::RichText::new(band.label().to_uppercase())
                                        .size(9.0)
                                        .color(fl::ORANGE_LIGHT),
                                );
                                let values = &mut params.bands[index];
                                let mut band_changed = false;
                                band_changed |= stock_slider(ui, "Thresh", &mut values.threshold_db, -60.0..=0.0, " dB");
                                band_changed |= stock_slider(ui, "Ratio", &mut values.ratio, 1.0..=40.0, ":1");
                                band_changed |= stock_slider(ui, "Attack", &mut values.attack_ms, 0.1..=200.0, " ms");
                                band_changed |= stock_slider(ui, "Release", &mut values.release_ms, 1.0..=2000.0, " ms");
                                changed |= band_changed;
                                let gr = editor.maximus.band_gain_reduction_db(*band);
                                ui.add(
                                    egui::ProgressBar::new((gr.abs() / 24.0).clamp(0.0, 1.0))
                                        .text(format!("GR {gr:.1} dB")),
                                );
                            }
                        });
                        if changed {
                            if params.validate().is_ok() {
                                editor.maximus_params = params;
                                let _ = editor.maximus.set_params(params);
                            } else {
                                editor.status = "Maximus: crossover order must satisfy low < high".to_string();
                            }
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "Master gain reduction {:.1} dB",
                                editor.maximus.master_gain_reduction_db()
                            ))
                            .size(8.0)
                            .color(fl::MUTED),
                        );
                    }
                    "three_osc" => {
                        ui.label(
                            egui::RichText::new("3x OSC")
                                .size(10.0)
                                .strong()
                                .color(fl::ORANGE),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "{} active voices",
                                editor.three_osc.active_voices()
                            ))
                            .size(8.0)
                            .color(fl::MUTED),
                        );
                        ui.columns(3, |columns| {
                            for (index, column) in columns.iter_mut().enumerate() {
                                let ui = column;
                                let Some(osc) = editor.three_osc.oscillator(index).copied() else {
                                    continue;
                                };
                                ui.label(
                                    egui::RichText::new(format!("OSC {}", index + 1))
                                        .size(9.0)
                                        .color(fl::ORANGE_LIGHT),
                                );
                                egui::ComboBox::from_id_source(("osc-wave", index))
                                    .selected_text(format!("{:?}", osc.waveform))
                                    .show_ui(ui, |ui| {
                                        for wave in [
                                            rustdaw_stock::OscWave::Sine,
                                            rustdaw_stock::OscWave::Triangle,
                                            rustdaw_stock::OscWave::Saw,
                                            rustdaw_stock::OscWave::Square,
                                            rustdaw_stock::OscWave::Noise,
                                        ] {
                                            if ui
                                                .selectable_label(osc.waveform == wave, format!("{wave:?}"))
                                                .clicked()
                                            {
                                                let _ = editor.three_osc.set_waveform(index, wave);
                                            }
                                        }
                                    });
                                let mut coarse = i32::from(osc.coarse);
                                if ui.add(egui::Slider::new(&mut coarse, -24..=24).text("Coarse")).changed() {
                                    let _ = editor.three_osc.set_coarse(index, coarse as i8);
                                }
                                let mut fine = osc.fine;
                                if ui.add(egui::Slider::new(&mut fine, -100.0..=100.0).text("Fine")).changed() {
                                    let _ = editor.three_osc.set_fine(index, fine);
                                }
                                let mut pan = i32::from(osc.pan);
                                if ui.add(egui::Slider::new(&mut pan, -64..=64).text("Pan")).changed() {
                                    let _ = editor.three_osc.set_pan(index, pan as i8);
                                }
                                let mut volume = osc.volume;
                                if ui.add(egui::Slider::new(&mut volume, 0.0..=1.0).text("Volume")).changed() {
                                    let _ = editor.three_osc.set_volume(index, volume);
                                }
                            }
                        });
                        ui.separator();
                        ui.label(
                            egui::RichText::new("Each oscillator has waveform, phase, coarse, fine, pan and volume controls.")
                                .size(8.0)
                                .color(fl::MUTED),
                        );
                    }
                    "sytrus" => {
                        ui.label(
                            egui::RichText::new("SYTRUS")
                                .size(10.0)
                                .strong()
                                .color(fl::ORANGE),
                        );
                        ui.horizontal(|ui| {
                            ui.label("Preset");
                            egui::ComboBox::from_id_source("sytrus-preset")
                                .width(180.0)
                                .selected_text(editor.sytrus.preset_name())
                                .show_ui(ui, |ui| {
                                    for (index, name) in rustdaw_stock::SYTRUS_PRESETS.iter().enumerate() {
                                        if ui
                                            .selectable_label(editor.sytrus.preset_name() == *name, *name)
                                            .clicked()
                                        {
                                            let _ = editor.sytrus.set_preset(index);
                                        }
                                    }
                                });
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} active voices",
                                    editor.sytrus.active_voices()
                                ))
                                .size(8.0)
                                .color(fl::MUTED),
                            );
                        });
                        ui.label(
                            egui::RichText::new("OPERATORS")
                                .size(8.5)
                                .color(fl::ORANGE_LIGHT),
                        );
                        ui.columns(6, |columns| {
                            for (index, column) in columns.iter_mut().enumerate() {
                                let ui = column;
                                let Some(op) = editor.sytrus.operator(index) else {
                                    continue;
                                };
                                ui.label(
                                    egui::RichText::new(format!("OP {}", index + 1))
                                        .size(8.5)
                                        .color(fl::WHITE),
                                );
                                ui.label(
                                    egui::RichText::new(format!("ratio {:.2}", op.ratio))
                                        .size(7.5)
                                        .color(fl::MUTED),
                                );
                                let mut level = editor.sytrus.output_level(index).unwrap_or(0.0);
                                if ui
                                    .add(egui::Slider::new(&mut level, 0.0..=1.0).show_value(false).vertical())
                                    .on_hover_text(format!("OP {} output level {:.2}", index + 1, level))
                                    .changed()
                                {
                                    let _ = editor.sytrus.set_output_level(index, level);
                                }
                            }
                        });
                        ui.label(
                            egui::RichText::new("MODULATION MATRIX (source row -> destination column)")
                                .size(8.5)
                                .color(fl::ORANGE_LIGHT),
                        );
                        let matrix = editor.sytrus.modulation_matrix();
                        egui::Grid::new("sytrus-matrix")
                            .spacing([10.0, 2.0])
                            .show(ui, |ui| {
                                ui.label("");
                                for column in 0..rustdaw_stock::OPERATORS {
                                    ui.label(
                                        egui::RichText::new(format!("{}", column + 1))
                                            .size(8.0)
                                            .color(fl::ORANGE),
                                    );
                                }
                                ui.end_row();
                                for (row, values) in matrix.iter().enumerate() {
                                    ui.label(
                                        egui::RichText::new(format!("{}", row + 1))
                                            .size(8.0)
                                            .color(fl::ORANGE),
                                    );
                                    for value in values {
                                        let value = *value;
                                        ui.label(
                                            egui::RichText::new(format!("{value:.2}"))
                                                .size(7.5)
                                                .monospace()
                                                .color(if value.abs() > 0.001 {
                                                    fl::WHITE
                                                } else {
                                                    fl::MUTED
                                                }),
                                        );
                                    }
                                    ui.end_row();
                                }
                            });
                    }
                    "flex" => {
                        ui.label(
                            egui::RichText::new("FLEX")
                                .size(10.0)
                                .strong()
                                .color(fl::ORANGE),
                        );
                        let presets = rustdaw_stock::flex_presets();
                        let names: Vec<&str> = presets.iter().map(|preset| preset.name).collect();
                        let selected = names.get(editor.flex_preset).copied().unwrap_or("Preset");
                        egui::ComboBox::from_id_source("flex-preset")
                            .width(220.0)
                            .selected_text(selected)
                            .show_ui(ui, |ui| {
                                for (index, preset) in presets.iter().enumerate() {
                                    if ui
                                        .selectable_label(editor.flex_preset == index, preset.name)
                                        .clicked()
                                        && editor.flex.load_preset(preset.name).is_ok()
                                    {
                                        editor.flex_preset = index;
                                        editor.status = format!("FLEX preset: {}", preset.name);
                                    }
                                }
                            });
                        if let Some(preset) = presets.get(editor.flex_preset) {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{:?} - {}",
                                    preset.category, preset.description
                                ))
                                .size(8.5)
                                .color(fl::TEXT),
                            );
                        }
                        ui.separator();
                        ui.label(
                            egui::RichText::new("MACROS")
                                .size(8.5)
                                .color(fl::ORANGE_LIGHT),
                        );
                        for index in 0..rustdaw_stock::flex::MACROS {
                            let mut value = editor.flex.macro_value(index).unwrap_or(0.5);
                            if stock_slider(ui, &format!("Macro {}", index + 1), &mut value, 0.0..=1.0, "") {
                                let _ = editor.flex.set_macro(index, value);
                            }
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "{} active voices   {} sample frames",
                                editor.flex.active_voices(),
                                editor.flex.sample_frames()
                            ))
                            .size(8.0)
                            .color(fl::MUTED),
                        );
                    }
                    "directwave" => {
                        ui.label(
                            egui::RichText::new("DIRECTWAVE")
                                .size(10.0)
                                .strong()
                                .color(fl::ORANGE),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "{} sample(s)   {} layer zone(s)   {} active voices",
                                editor.directwave.sample_count(),
                                editor.directwave.layer_count(),
                                editor.directwave.active_voices()
                            ))
                            .size(8.5)
                            .color(fl::TEXT),
                        );
                        ui.horizontal(|ui| {
                            if fl::chip(ui, "ADD SINE SAMPLE + LAYER", false).clicked() {
                                let frames = 24_000_usize;
                                let data: Vec<f32> = (0..frames)
                                    .map(|frame| {
                                        (frame as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin()
                                            * 0.4
                                    })
                                    .collect();
                                match rustdaw_stock::SampleData::new("Sine 440", 48_000, 1, data) {
                                    Ok(sample) => match editor.directwave.add_sample(sample) {
                                        Ok(index) => {
                                            let zone = rustdaw_stock::LayerZone::full(index);
                                            match editor.directwave.add_layer(zone) {
                                                Ok(()) => {
                                                    editor.status = format!(
                                                        "Added sample {index} with a full-range zone"
                                                    );
                                                }
                                                Err(error) => editor.status = error.to_string(),
                                            }
                                        }
                                        Err(error) => editor.status = error.to_string(),
                                    },
                                    Err(error) => editor.status = error.to_string(),
                                }
                            }
                        });
                        let mut gain = editor.dw_gain;
                        if stock_slider(ui, "Gain", &mut gain, 0.0..=1.0, "") {
                            editor.dw_gain = gain;
                            let _ = editor.directwave.set_gain(gain);
                        }
                        for (index, zone) in editor.directwave.layers().iter().enumerate() {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Zone {}: sample {}  keys {}..{}  vel {}..{}",
                                    index + 1,
                                    zone.sample,
                                    zone.key_low,
                                    zone.key_high,
                                    zone.vel_low,
                                    zone.vel_high
                                ))
                                .size(8.0)
                                .color(fl::MUTED),
                            );
                        }
                    }
                    "fpc" => {
                        ui.label(
                            egui::RichText::new("FPC - DRUM PADS")
                                .size(10.0)
                                .strong()
                                .color(fl::ORANGE),
                        );
                        let states = editor.fpc.pad_state();
                        ui.label(
                            egui::RichText::new(format!(
                                "{} active voices   bank 1   click a pad to trigger it with the sine layer",
                                editor.fpc.active_voices()
                            ))
                            .size(8.0)
                            .color(fl::MUTED),
                        );
                        egui::Grid::new("fpc-pads").spacing([6.0, 6.0]).show(ui, |ui| {
                            for (index, state) in states.iter().take(16).enumerate() {
                                let selected = editor.selected_pad == index;
                                let color = if state.has_sample {
                                    fl::ORANGE_DARK
                                } else if selected {
                                    fl::PANEL_LIGHT
                                } else {
                                    fl::ROW
                                };
                                let label = format!("{}\n{}", state.name, state.note);
                                if ui
                                    .add_sized(
                                        [96.0, 42.0],
                                        egui::Button::new(
                                            egui::RichText::new(label)
                                                .size(8.5)
                                                .color(fl::WHITE),
                                        )
                                        .fill(color),
                                    )
                                    .clicked()
                                {
                                    editor.selected_pad = index;
                                    let _ = editor.fpc.render_pad(index, 100);
                                    editor.status = format!(
                                        "Pad {} ({}) triggered",
                                        index + 1,
                                        state.name
                                    );
                                }
                                if (index + 1) % 4 == 0 {
                                    ui.end_row();
                                }
                            }
                        });
                        if let Some(mut pad) = editor.fpc.pad(editor.selected_pad).cloned() {
                            ui.label(
                                egui::RichText::new(format!(
                                    "PAD {} - {} (note {})",
                                    editor.selected_pad + 1,
                                    pad.name,
                                    pad.note
                                ))
                                .size(8.5)
                                .color(fl::ORANGE_LIGHT),
                            );
                            let mut changed = false;
                            changed |= stock_slider(ui, "Pad gain", &mut pad.gain, 0.0..=2.0, "");
                            let mut pan = i32::from(pad.pan);
                            if ui.add(egui::Slider::new(&mut pan, -64..=64).text("Pan")).changed() {
                                pad.pan = pan as i8;
                                changed = true;
                            }
                            changed |= stock_slider(ui, "Tune", &mut pad.tune_cents, -2400.0..=2400.0, " ct");
                            changed |= stock_slider(ui, "Decay", &mut pad.decay, 0.0..=8.0, " s");
                            if changed {
                                let _ = editor.fpc.set_pad(editor.selected_pad, pad);
                            }
                        }
                    }
                    "slicex" => {
                        ui.label(
                            egui::RichText::new("SLICEX")
                                .size(10.0)
                                .strong()
                                .color(fl::ORANGE),
                        );
                        let frame_count = editor.slicex.sample().map_or(0, |sample| sample.frames());
                        ui.label(
                            egui::RichText::new(format!(
                                "{} sample frames   {} slice(s)   {} active voices",
                                frame_count,
                                editor.slicex.slice_count(),
                                editor.slicex.active_voices()
                            ))
                            .size(8.5)
                            .color(fl::TEXT),
                        );
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width().max(360.0), 110.0),
                            Sense::hover(),
                        );
                        let painter = ui.painter().with_clip_rect(rect);
                        painter.rect_filled(rect, 2.0, fl::DEEP);
                        painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
                        if let Some(sample) = editor.slicex.sample() {
                            let data = sample.data();
                            let channels = sample.channels();
                            let frames = sample.frames();
                            let columns = (rect.width() / 2.0).clamp(8.0, 240.0) as usize;
                            let middle = rect.center().y;
                            for column in 0..columns {
                                let frame = column * frames.max(1) / columns;
                                let value = sample.value(frame, 0).abs().max(if channels > 1 {
                                    sample.value(frame, 1).abs()
                                } else {
                                    0.0
                                });
                                let x = rect.left() + rect.width() * column as f32 / columns as f32;
                                let height = (value * rect.height() * 0.46).clamp(0.5, rect.height() * 0.46);
                                painter.line_segment(
                                    [Pos2::new(x, middle - height), Pos2::new(x, middle + height)],
                                    Stroke::new(1.0_f32, fl::LED_GREEN),
                                );
                            }
                            let _ = data;
                        }
                        ui.horizontal_wrapped(|ui| {
                            if fl::chip(ui, "LOAD SINE SAMPLE", false).clicked() {
                                let frames = 48_000_usize;
                                let data: Vec<f32> = (0..frames)
                                    .map(|frame| {
                                        let t = frame as f32 / 48_000.0;
                                        ((t * 110.0 * std::f32::consts::TAU).sin() * 0.5
                                            + (t * 220.0 * std::f32::consts::TAU).sin() * 0.25)
                                            * (-t * 1.2).exp()
                                    })
                                    .collect();
                                match rustdaw_stock::SliceSample::new("Slice demo", 48_000, 1, data) {
                                    Ok(sample) => match editor.slicex.load_sample(sample) {
                                        Ok(()) => editor.status = "Loaded slice demo sample".to_string(),
                                        Err(error) => editor.status = error.to_string(),
                                    },
                                    Err(error) => editor.status = error.to_string(),
                                }
                            }
                            if fl::chip(ui, "DETECT TRANSIENTS", false).clicked() {
                                let count = editor.slicex.detect_transients();
                                editor.status = format!("Detected {count} transient(s)");
                            }
                            if fl::chip(ui, "16 BEAT SLICES", false).clicked() {
                                match editor.slicex.set_beat_slices(16) {
                                    Ok(()) => editor.status = "Set 16 equal beat slices".to_string(),
                                    Err(error) => editor.status = error.to_string(),
                                }
                            }
                        });
                        let mut sensitivity = editor.slicex.sensitivity();
                        if stock_slider(ui, "Sensitivity", &mut sensitivity, 0.0..=1.0, "") {
                            let _ = editor.slicex.set_sensitivity(sensitivity);
                        }
                        let mut stretch = editor.slice_stretch;
                        if stock_slider(ui, "Time stretch", &mut stretch, 0.25..=4.0, "x") {
                            editor.slice_stretch = stretch;
                            let _ = editor.slicex.set_time_stretch(stretch);
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "Root key {}   slice keys follow the first slice key",
                                editor.slicex.root_key()
                            ))
                            .size(8.0)
                            .color(fl::MUTED),
                        );
                    }
                    "patcher" => {
                        ui.label(
                            egui::RichText::new("PATCHER - VISUAL SIGNAL ROUTING")
                                .size(10.0)
                                .strong()
                                .color(fl::ORANGE),
                        );
                        ui.horizontal_wrapped(|ui| {
                            for kind in [
                                rustdaw_stock::NodeKind::Gain,
                                rustdaw_stock::NodeKind::Eq,
                                rustdaw_stock::NodeKind::Reverb,
                                rustdaw_stock::NodeKind::Delay,
                                rustdaw_stock::NodeKind::Distortion,
                                rustdaw_stock::NodeKind::Limiter,
                                rustdaw_stock::NodeKind::Filter,
                                rustdaw_stock::NodeKind::Merge,
                            ] {
                                if fl::chip(ui, &format!("+ {}", kind.label().to_uppercase()), false).clicked() {
                                    let count = editor.patcher.node_count() as f32;
                                    let column = count % 4.0;
                                    let row = (count / 4.0).floor();
                                    match editor.patcher.add_node(
                                        kind,
                                        kind.label(),
                                        (40.0 + column * 110.0, 120.0 + row * 70.0),
                                    ) {
                                        Ok(id) => editor.status = format!("Added {} node {id}", kind.label()),
                                        Err(error) => editor.status = error.to_string(),
                                    }
                                }
                            }
                            if fl::chip(ui, "CLEAR SELECTION", false).clicked() {
                                editor.patcher_from = None;
                                editor.patcher_selected = None;
                            }
                        });
                        let canvas_width = ui.available_width().max(360.0);
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(canvas_width, 230.0),
                            Sense::click(),
                        );
                        let painter = ui.painter().with_clip_rect(rect);
                        painter.rect_filled(rect, 2.0, fl::DEEP);
                        painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
                        let nodes = editor.patcher.nodes().to_vec();
                        let node_pos = |node: &rustdaw_stock::PatcherNode| -> Pos2 {
                            Pos2::new(rect.left() + node.position.0, rect.top() + node.position.1)
                        };
                        for connection in editor.patcher.connections() {
                            let from = nodes.iter().find(|node| node.id == connection.from);
                            let to = nodes.iter().find(|node| node.id == connection.to);
                            if let (Some(from), Some(to)) = (from, to) {
                                let a = node_pos(from) + Vec2::new(40.0, 14.0);
                                let b = node_pos(to) + Vec2::new(0.0, 14.0);
                                painter.line_segment(
                                    [a, b],
                                    Stroke::new(
                                        1.4_f32,
                                        if connection.gain > 0.0 { fl::ORANGE } else { fl::MUTED },
                                    ),
                                );
                                painter.circle_filled(b, 2.5, fl::ORANGE_LIGHT);
                            }
                        }
                        for node in &nodes {
                            let origin = node_pos(node);
                            let box_rect = Rect::from_min_size(origin, Vec2::new(80.0, 28.0));
                            let selected = editor.patcher_selected == Some(node.id);
                            let from = editor.patcher_from == Some(node.id);
                            painter.rect_filled(
                                box_rect,
                                3.0,
                                if from {
                                    fl::ORANGE_DARK
                                } else if selected {
                                    fl::PANEL_LIGHT
                                } else if node.enabled {
                                    fl::ROW
                                } else {
                                    fl::BG
                                },
                            );
                            painter.rect_stroke(
                                box_rect,
                                3.0,
                                Stroke::new(
                                    if selected { 1.6_f32 } else { 1.0_f32 },
                                    if selected { fl::ORANGE_LIGHT } else { fl::BORDER },
                                ),
                            );
                            painter.text(
                                box_rect.center(),
                                Align2::CENTER_CENTER,
                                &node.name,
                                FontId::proportional(8.0),
                                fl::WHITE,
                            );
                        }
                        if response.clicked() {
                            if let Some(pointer) = response.interact_pointer_pos() {
                                if let Some(node) = nodes.iter().find(|node| {
                                    Rect::from_min_size(node_pos(node), Vec2::new(80.0, 28.0))
                                        .contains(pointer)
                                }) {
                                    editor.patcher_selected = Some(node.id);
                                    match editor.patcher_from {
                                        None => {
                                            editor.patcher_from = Some(node.id);
                                            editor.status = format!(
                                                "Routing from {}: click a second node to connect",
                                                node.name
                                            );
                                        }
                                        Some(from) if from != node.id => {
                                            match editor.patcher.add_connection(from, node.id, 1.0) {
                                                Ok(()) => {
                                                    editor.status = format!(
                                                        "Connected {from} -> {}",
                                                        node.id
                                                    );
                                                }
                                                Err(error) => editor.status = error.to_string(),
                                            }
                                            editor.patcher_from = None;
                                        }
                                        Some(_) => editor.patcher_from = None,
                                    }
                                }
                            }
                        }
                        if let Some(id) = editor.patcher_selected {
                            if let Some(node) = editor.patcher.node(id).cloned() {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!("{} ({})", node.name, id))
                                            .size(9.0)
                                            .color(fl::ORANGE_LIGHT),
                                    );
                                    let mut enabled = node.enabled;
                                    if ui.checkbox(&mut enabled, "Enabled").changed() {
                                        let _ = editor.patcher.set_node_enabled(id, enabled);
                                    }
                                    if fl::chip(ui, "REMOVE NODE", true).clicked() {
                                        editor.patcher.remove_node(id);
                                        editor.patcher_selected = None;
                                        editor.patcher_from = None;
                                    }
                                });
                                let mut params = node.params;
                                let mut changed = false;
                                changed |= stock_slider(ui, "Gain", &mut params.gain_db, -60.0..=24.0, " dB");
                                changed |= stock_slider(ui, "Frequency", &mut params.frequency, 20.0..=20_000.0, " Hz");
                                changed |= stock_slider(ui, "Resonance/Mix", &mut params.mix, 0.0..=1.0, "");
                                if changed && params.validate().is_ok() {
                                    let _ = editor.patcher.set_node_params(id, params);
                                }
                            }
                        }
                    }
                    "dashboard" => {
                        ui.label(
                            egui::RichText::new("DASHBOARD - MIDI CONTROLLER MAPPING")
                                .size(10.0)
                                .strong()
                                .color(fl::ORANGE),
                        );
                        let mappings = editor.dashboard.mappings().to_vec();
                        ui.horizontal(|ui| {
                            if fl::chip(ui, "+ ADD MAPPING", false).clicked() {
                                let used: Vec<rustdaw_stock::MidiSource> = mappings
                                    .iter()
                                    .map(|mapping| mapping.source)
                                    .collect();
                                let mut added = false;
                                for cc in 1..=128_u8 {
                                    if let Ok(source) =
                                        rustdaw_stock::MidiSource::control_change(0, cc)
                                    {
                                        if !used.contains(&source) {
                                            let target = 300 + mappings.len() as u32;
                                            match editor.dashboard.add_mapping(
                                                format!("CC {cc}"),
                                                source,
                                                target,
                                                format!("Insert {} Volume", 1 + mappings.len() % 4),
                                                0.0,
                                                1.0,
                                                rustdaw_stock::MappingCurve::Linear,
                                            ) {
                                                Ok(id) => {
                                                    editor.status = format!("Added mapping {id} on CC {cc}");
                                                    added = true;
                                                    break;
                                                }
                                                Err(error) => {
                                                    editor.status = error.to_string();
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                                if !added && editor.status.is_empty() {
                                    editor.status = "No free CC source".to_string();
                                }
                            }
                            ui.label(
                                egui::RichText::new(format!("{} mapping(s)", mappings.len()))
                                    .size(8.0)
                                    .color(fl::MUTED),
                            );
                        });
                        let mut remove: Option<u32> = None;
                        egui::ScrollArea::vertical()
                            .id_source("dashboard-mappings")
                            .max_height(240.0)
                            .show(ui, |ui| {
                                for mapping in &mappings {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(&mapping.name)
                                                .size(8.5)
                                                .color(fl::WHITE),
                                        );
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{}  ->  {}",
                                                mapping.source.label(),
                                                mapping.target_name
                                            ))
                                            .size(8.0)
                                            .color(fl::MUTED),
                                        );
                                        let mut raw = mapping.raw;
                                        if ui
                                            .add(egui::Slider::new(&mut raw, 0.0..=1.0).show_value(false))
                                            .on_hover_text(format!(
                                                "MIDI value -> {:.3}",
                                                mapping.value
                                            ))
                                            .changed()
                                        {
                                            let _ = editor.dashboard.set_raw(mapping.id, raw);
                                        }
                                        if fl::mini_button(ui, "x", true).clicked() {
                                            remove = Some(mapping.id);
                                        }
                                    });
                                }
                            });
                        if let Some(id) = remove {
                            editor.dashboard.remove_mapping(id);
                            editor.status = format!("Removed mapping {id}");
                        }
                    }
                    other => {
                        ui.label(
                            egui::RichText::new(format!("No custom editor for {other}"))
                                .size(9.0)
                                .color(fl::MUTED),
                        );
                    }
                }
                if !editor.status.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(&editor.status)
                            .size(8.0)
                            .color(fl::ORANGE_LIGHT),
                    );
                }
            });
        if open {
            self.sync_stock_editor(&editor);
            self.stock_editor = Some(editor);
        }
    }

    /// Push the edited stock effect parameters into the live insert slot.
    fn sync_stock_editor(&self, editor: &StockEditor) {
        let Some(audio) = self.audio.as_ref() else {
            return;
        };
        if usize::from(editor.slot) >= 10 {
            return;
        }
        let track = editor.track;
        let slot = usize::from(editor.slot);
        match editor.key.as_str() {
            "parametric_eq2" => {
                let _ = audio.with_insert_effect_mut::<rustdaw_stock::ParametricEq2>(
                    track,
                    slot,
                    |live| {
                        for index in 0..rustdaw_stock::EQ2_BANDS {
                            if let Some(band) = editor.eq.band(index) {
                                let _ = live.set_band(index, band);
                            }
                        }
                    },
                );
            }
            "fruity_limiter" => {
                let params = editor.limiter_params;
                let _ = audio.with_insert_effect_mut::<rustdaw_stock::FruityLimiter>(
                    track,
                    slot,
                    |live| {
                        let _ = live.set_params(params);
                    },
                );
            }
            "gross_beat" => {
                let params = editor.gb_params;
                let _ =
                    audio.with_insert_effect_mut::<rustdaw_stock::GrossBeat>(track, slot, |live| {
                        let _ = live.set_params(params);
                    });
            }
            "soundgoodizer" => {
                let params = editor.sg_params;
                let _ = audio.with_insert_effect_mut::<rustdaw_stock::Soundgoodizer>(
                    track,
                    slot,
                    |live| {
                        let _ = live.set_params(params);
                    },
                );
            }
            "maximus" => {
                let params = editor.maximus_params;
                let _ =
                    audio.with_insert_effect_mut::<rustdaw_stock::Maximus>(track, slot, |live| {
                        let _ = live.set_params(params);
                    });
            }
            _ => {}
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

    /// Project settings: name, tempo map, time signature, PPQ and sample rate.
    fn project_settings_dialog(&mut self, ctx: &egui::Context) {
        if !self.project_settings_open {
            return;
        }
        let mut open = true;
        egui::Window::new("Project settings")
            .collapsible(false)
            .resizable(false)
            .default_width(430.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("PROJECT NAME")
                            .size(8.0)
                            .color(fl::MUTED),
                    );
                    let mut name = self.project.name().to_string();
                    if ui
                        .add(egui::TextEdit::singleline(&mut name).desired_width(240.0))
                        .changed()
                    {
                        let trimmed = name.trim().to_string();
                        if !trimmed.is_empty() {
                            let _ = self.project.set_name(trimmed);
                        }
                    }
                });
                fl::separator(ui);
                ui.label(
                    egui::RichText::new("TEMPO (right-click the toolbar tempo for quick changes)")
                        .size(8.5)
                        .color(fl::ORANGE),
                );
                let playhead = self.active_position().max(0);
                let mut points: Vec<(i64, f64)> = self
                    .project
                    .tempo()
                    .points()
                    .iter()
                    .map(|point| (point.tick, point.bpm))
                    .collect();
                let mut tempo_changed = false;
                let mut remove_tempo: Option<usize> = None;
                for (index, (tick, bpm)) in points.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("tick {tick:>6}"))
                                .size(8.5)
                                .color(fl::TEXT),
                        );
                        let mut value = *bpm;
                        if ui
                            .add(
                                egui::DragValue::new(&mut value)
                                    .speed(0.05)
                                    .range(10.0..=522.0)
                                    .suffix(" BPM"),
                            )
                            .changed()
                        {
                            *bpm = value.clamp(10.0, 522.0);
                            tempo_changed = true;
                        }
                        if index > 0 && fl::mini_button(ui, "x", true).clicked() {
                            remove_tempo = Some(index);
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if fl::chip(ui, "ADD TEMPO CHANGE AT PLAYHEAD", false).clicked() {
                        let bpm = self.project.tempo().bpm_at(playhead);
                        points.push((playhead, bpm));
                        points.sort_by_key(|point| point.0);
                        tempo_changed = true;
                    }
                    if fl::chip(ui, "SET 120", false).clicked() {
                        self.set_bpm(120.0);
                        points = self
                            .project
                            .tempo()
                            .points()
                            .iter()
                            .map(|point| (point.tick, point.bpm))
                            .collect();
                    }
                });
                if let Some(index) = remove_tempo {
                    points.remove(index);
                    tempo_changed = true;
                }
                if tempo_changed {
                    let before = self.snapshot();
                    if let Some((_, first)) = points.first().copied() {
                        if let Ok(mut map) = rustdaw_sequencer::tempo::TempoMap::new(first) {
                            for (tick, bpm) in points.iter().skip(1) {
                                let _ = map.add(*tick, *bpm);
                            }
                            self.project.set_tempo_map(map);
                            self.history.commit("Tempo map", before);
                            self.status = format!("Tempo map: {} point(s)", points.len());
                        }
                    }
                }
                fl::separator(ui);
                ui.label(
                    egui::RichText::new("TIME SIGNATURE")
                        .size(8.5)
                        .color(fl::ORANGE),
                );
                let signature = self.project.time_signature().signature_at(0);
                let mut numerator = signature.numerator();
                let mut denominator = signature.denominator();
                ui.horizontal(|ui| {
                    ui.label("Beats per bar");
                    let change_num = ui
                        .add(egui::DragValue::new(&mut numerator).range(1..=32))
                        .changed();
                    ui.label("Beat note");
                    let mut change_den = false;
                    egui::ComboBox::from_id_source("time-sig-den")
                        .width(70.0)
                        .selected_text(format!("1/{denominator}"))
                        .show_ui(ui, |ui| {
                            for value in [1_u8, 2, 4, 8, 16, 32] {
                                if ui
                                    .selectable_label(denominator == value, format!("1/{value}"))
                                    .clicked()
                                    && denominator != value
                                {
                                    denominator = value;
                                    change_den = true;
                                }
                            }
                        });
                    if change_num || change_den {
                        let before = self.snapshot();
                        match self.project.set_time_signature(0, numerator, denominator) {
                            Ok(()) => {
                                self.history.commit("Time signature", before);
                                self.status = format!("Time signature {numerator}/{denominator}");
                            }
                            Err(error) => self.status = error.to_string(),
                        }
                    }
                    if fl::chip(ui, "ADD CHANGE AT PLAYHEAD", false).clicked() {
                        let before = self.snapshot();
                        match self
                            .project
                            .set_time_signature(playhead, numerator, denominator)
                        {
                            Ok(()) => {
                                self.history.commit("Time signature change", before);
                                self.status = format!(
                                    "Time signature {numerator}/{denominator} at tick {playhead}"
                                );
                            }
                            Err(error) => self.status = error.to_string(),
                        }
                    }
                });
                fl::separator(ui);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("PPQ").size(8.5).color(fl::MUTED));
                    ui.label(
                        egui::RichText::new(format!(
                            "{} ticks per quarter note (FL timebase)",
                            rustdaw_sequencer::PPQ
                        ))
                        .size(8.5)
                        .color(fl::TEXT),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("SAMPLE RATE")
                            .size(8.5)
                            .color(fl::MUTED),
                    );
                    let current = self.project.sample_rate();
                    egui::ComboBox::from_id_source("project-sample-rate")
                        .width(100.0)
                        .selected_text(format!("{current} Hz"))
                        .show_ui(ui, |ui| {
                            for rate in [44_100_u32, 48_000, 88_200, 96_000, 176_400, 192_000] {
                                if ui
                                    .selectable_label(current == rate, format!("{rate} Hz"))
                                    .clicked()
                                    && current != rate
                                {
                                    match self.project.set_sample_rate(rate) {
                                        Ok(()) => self.status = format!("Project rate {rate} Hz"),
                                        Err(error) => self.status = error.to_string(),
                                    }
                                }
                            }
                        });
                });
                ui.label(
                    egui::RichText::new(format!(
                        "{} tracks   {} patterns   {} BPM base",
                        self.project.tracks().len(),
                        self.project.bank().patterns().len(),
                        self.project
                            .tempo()
                            .points()
                            .first()
                            .map_or(120.0, |p| p.bpm)
                    ))
                    .size(8.0)
                    .color(fl::MUTED),
                );
            });
        if !open {
            self.project_settings_open = false;
        }
    }

    /// Audio settings: output device, input device, driver, rate and buffer.
    fn audio_settings_dialog(&mut self, ctx: &egui::Context) {
        if !self.audio_settings_open {
            return;
        }
        let devices = rustdaw_record::input_device_names().unwrap_or_default();
        let mut open = true;
        let mut refresh = false;
        let mut test = false;
        let mut record = false;
        egui::Window::new("Audio settings")
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(egui::RichText::new("DRIVER").size(8.5).color(fl::ORANGE));
                ui.label(
                    egui::RichText::new("WASAPI (shared) via CPAL - output stream opens on Play")
                        .size(9.0)
                        .color(fl::TEXT),
                );
                fl::separator(ui);
                ui.label(
                    egui::RichText::new("OUTPUT DEVICE")
                        .size(8.5)
                        .color(fl::ORANGE),
                );
                ui.label(
                    egui::RichText::new(&self.audio_output_name)
                        .size(9.0)
                        .color(fl::WHITE),
                );
                fl::separator(ui);
                ui.label(
                    egui::RichText::new("INPUT DEVICE")
                        .size(8.5)
                        .color(fl::ORANGE),
                );
                egui::ComboBox::from_id_source("audio-input-device")
                    .width(330.0)
                    .selected_text(if self.audio_input_name.is_empty() {
                        "No input selected".to_string()
                    } else {
                        self.audio_input_name.clone()
                    })
                    .show_ui(ui, |ui| {
                        for name in &devices {
                            if ui
                                .selectable_label(&self.audio_input_name == name, name)
                                .clicked()
                            {
                                self.audio_input_name = name.clone();
                            }
                        }
                    });
                fl::separator(ui);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("SAMPLE RATE")
                            .size(8.5)
                            .color(fl::ORANGE),
                    );
                    egui::ComboBox::from_id_source("audio-sample-rate")
                        .width(100.0)
                        .selected_text(format!("{} Hz", self.audio_sample_rate))
                        .show_ui(ui, |ui| {
                            for rate in [44_100_u32, 48_000, 88_200, 96_000, 192_000] {
                                if ui
                                    .selectable_label(
                                        self.audio_sample_rate == rate,
                                        format!("{rate} Hz"),
                                    )
                                    .clicked()
                                {
                                    self.audio_sample_rate = rate;
                                    let _ = self.project.set_sample_rate(rate);
                                }
                            }
                        });
                    ui.label(
                        egui::RichText::new("BUFFER SIZE")
                            .size(8.5)
                            .color(fl::ORANGE),
                    );
                    egui::ComboBox::from_id_source("audio-buffer-size")
                        .width(84.0)
                        .selected_text(format!("{} samples", self.audio_buffer_size))
                        .show_ui(ui, |ui| {
                            for size in [64_usize, 128, 256, 512, 1024, 2048] {
                                if ui
                                    .selectable_label(
                                        self.audio_buffer_size == size,
                                        format!("{size} samples"),
                                    )
                                    .clicked()
                                {
                                    self.audio_buffer_size = size;
                                }
                            }
                        });
                });
                let latency =
                    1_000.0 * self.audio_buffer_size as f32 / self.audio_sample_rate.max(1) as f32;
                ui.label(
                    egui::RichText::new(format!(
                        "Buffer latency about {latency:.1} ms   output: {}",
                        self.audio_output_name
                    ))
                    .size(8.5)
                    .color(fl::MUTED),
                );
                if self.audio_dialog_arm {
                    ui.label(
                        egui::RichText::new(format!(
                            "RECORD ARMED: track {} ({})",
                            self.selected_track + 1,
                            self.project
                                .tracks()
                                .get(self.selected_track)
                                .map_or("none", |track| track.name.as_str())
                        ))
                        .size(8.5)
                        .color(fl::RED),
                    );
                }
                fl::separator(ui);
                ui.label(
                    egui::RichText::new(&self.audio_input_status)
                        .size(8.0)
                        .color(fl::TEXT),
                );
                ui.horizontal(|ui| {
                    if fl::chip(ui, "REFRESH DEVICES", false).clicked() {
                        refresh = true;
                    }
                    if fl::chip(ui, "TEST INPUT 300 MS", false).clicked() {
                        test = true;
                    }
                    if fl::chip(ui, "ARM & RECORD 2s", true).clicked() {
                        record = true;
                    }
                });
            });
        if refresh {
            self.refresh_audio_devices();
        }
        if test {
            self.test_audio_input();
        }
        if record {
            self.record_input_to_clip();
        }
        if !open {
            self.audio_settings_open = false;
            self.audio_dialog_arm = false;
        }
    }

    /// Capture two seconds from the selected input into a clip on the selected track.
    fn record_input_to_clip(&mut self) {
        if self.audio_input_name.is_empty() {
            self.refresh_audio_devices();
        }
        let rate = self.audio_sample_rate.max(8_000);
        let config = match rustdaw_record::InputConfig::new(rate, 2, self.audio_buffer_size.max(64))
        {
            Ok(config) => config,
            Err(error) => {
                self.audio_input_status = format!("Input capture failed: {error}");
                return;
            }
        };
        let mut buffer = match rustdaw_record::CaptureBuffer::from_config(config) {
            Ok(buffer) => buffer,
            Err(error) => {
                self.audio_input_status = format!("Input capture failed: {error}");
                return;
            }
        };
        let result = (|| -> Result<(), rustdaw_record::InputError> {
            let capture =
                rustdaw_record::InputCapture::open_named(&self.audio_input_name, config, 128)?;
            capture.start()?;
            capture.capture_for(Duration::from_millis(2_000), &mut buffer)?;
            Ok(())
        })();
        if let Err(error) = result {
            self.audio_input_status = format!("Input capture failed: {error}");
            self.status = self.audio_input_status.clone();
            return;
        }
        let frames = buffer.frames();
        if frames == 0 {
            self.audio_input_status = "Input capture returned no frames.".to_string();
            self.status = self.audio_input_status.clone();
            return;
        }
        let channels = buffer.channels();
        let mut samples = Vec::with_capacity(frames * channels);
        for channel in 0..channels {
            samples.extend_from_slice(buffer.plane(channel));
        }
        let audio = rustdaw_project::RenderedAudio {
            sample_rate: rate,
            channels,
            frames,
            samples,
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis());
        let path =
            std::env::temp_dir().join(format!("rustdaw-input-{}-{stamp}.wav", std::process::id()));
        if let Err(error) =
            rustdaw_project::write_wav(&path, &audio, rustdaw_project::WavDepth::Int24)
        {
            self.audio_input_status = format!("Record failed: {error}");
            self.status = self.audio_input_status.clone();
            return;
        }
        let track = self
            .selected_track
            .min(self.project.tracks().len().saturating_sub(1));
        let start = self.active_position().max(0);
        let before = self.snapshot();
        match self.project.add_audio_clip(track as u32, start, &path) {
            Ok(id) => {
                self.history.commit("Record input", before);
                self.audio_input_peak = buffer.peak();
                self.audio_input_status = format!(
                    "Recorded {} frames ({:.2} s, peak {:.3}) from {} to audio clip {id} on track {}",
                    frames,
                    frames as f32 / rate as f32,
                    buffer.peak(),
                    self.audio_input_name,
                    track + 1
                );
                self.status = self.audio_input_status.clone();
            }
            Err(error) => {
                self.audio_input_status = format!("Record failed: {error}");
                self.status = self.audio_input_status.clone();
            }
        }
    }

    /// FL plugin picker: stock generators, stock effects and scanned modules.
    fn plugin_picker_dialog(&mut self, ctx: &egui::Context) {
        if !self.plugin_picker_open {
            return;
        }
        const GENERATORS: [(&str, &str); 6] = [
            ("3xOsc", "three_osc"),
            ("Sytrus", "sytrus"),
            ("FLEX", "flex"),
            ("DirectWave", "directwave"),
            ("FPC", "fpc"),
            ("Slicex", "slicex"),
        ];
        const EFFECTS: [(&str, &str); 5] = [
            ("Gross Beat", "gross_beat"),
            ("Soundgoodizer", "soundgoodizer"),
            ("Maximus", "maximus"),
            ("Parametric EQ 2", "parametric_eq2"),
            ("Fruity Limiter", "fruity_limiter"),
        ];
        let mut open = true;
        let mut chosen: Option<(bool, &'static str)> = None;
        let mut scanned: Option<usize> = None;
        let target = self.picker_target;
        let track_name = self
            .project
            .tracks()
            .get(self.selected_track)
            .map_or_else(|| "none".to_string(), |track| track.name.clone());
        egui::Window::new("Plugin picker")
            .collapsible(false)
            .resizable(true)
            .default_size([420.0, 420.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{} -> TRACK {} ({})",
                        match target {
                            PickerTarget::Channel => "ADD CHANNEL",
                            PickerTarget::Insert => "ADD EFFECT TO INSERT",
                        },
                        self.selected_track + 1,
                        track_name
                    ))
                    .size(8.5)
                    .color(fl::ORANGE),
                );
                egui::ScrollArea::vertical()
                    .id_source("plugin-picker-scroll")
                    .max_height(360.0)
                    .show(ui, |ui| {
                        fl::section(ui, "GENERATORS");
                        for (name, key) in GENERATORS {
                            let enabled = target == PickerTarget::Channel;
                            let response = ui.add_enabled(
                                enabled,
                                egui::Button::new(
                                    egui::RichText::new(format!("{name}   (stock)"))
                                        .size(9.5)
                                        .color(fl::WHITE),
                                )
                                .fill(fl::ROW),
                            );
                            if response
                                .on_hover_text(if enabled {
                                    "FL Studio stock generator clone; click to load on the selected channel"
                                } else {
                                    "Generators load on the channel rack, not in an insert slot"
                                })
                                .clicked()
                            {
                                chosen = Some((true, key));
                            }
                        }
                        fl::section(ui, "EFFECTS");
                        for (name, key) in EFFECTS {
                            let response = ui.add(
                                egui::Button::new(
                                    egui::RichText::new(format!("{name}   (stock)"))
                                        .size(9.5)
                                        .color(fl::WHITE),
                                )
                                .fill(fl::ROW),
                            );
                            if response
                                .on_hover_text("FL Studio stock effect clone; click to add to the selected insert")
                                .clicked()
                            {
                                chosen = Some((false, key));
                            }
                        }
                        fl::section(ui, "SCANNED VST3 / CLAP");
                        if self.plugins.is_empty() {
                            ui.label(
                                egui::RichText::new("No scanned plugin. Use TOOLS > Scan VST3/CLAP plugins.")
                                    .size(8.5)
                                    .color(fl::MUTED),
                            );
                        }
                        for (index, plugin) in self.plugins.iter().enumerate() {
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(format!(
                                            "{}   ({:?})",
                                            plugin.name, plugin.kind
                                        ))
                                        .size(9.0)
                                        .color(fl::TEXT),
                                    )
                                    .fill(fl::DEEP),
                                )
                                .clicked()
                            {
                                scanned = Some(index);
                            }
                        }
                    });
            });
        if let Some((generator, key)) = chosen {
            self.add_stock_plugin(key, generator);
            if target == PickerTarget::Channel || !generator {
                self.plugin_picker_open = false;
            }
        }
        if let Some(index) = scanned {
            self.load_plugin(index);
            self.plugin_picker_open = false;
        }
        if !open {
            self.plugin_picker_open = false;
        }
    }

    /// Add one stock generator or effect to the selected track.
    fn add_stock_plugin(&mut self, key: &str, generator: bool) {
        let display = stock_display_name(key);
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
        let before = self.snapshot();
        if generator {
            if let Some(track) = self.project.track_mut(track_index) {
                track.instrument = key.to_string();
            }
            self.history.commit("Load stock generator", before);
            self.audio = None;
            if let Some(window) = self.project_windows.active_mut() {
                window.set_project(self.project.clone());
            }
            self.status = format!(
                "Loaded {display} on channel {}. Press Play to rebuild the audio session.",
                track_index + 1
            );
            return;
        }
        let slot = (0..10_u8)
            .find(|slot| {
                !self
                    .project
                    .plugins()
                    .iter()
                    .any(|known| known.track == Some(track_id) && known.insert == Some(*slot))
            })
            .unwrap_or(0);
        let id = self
            .project
            .plugins()
            .iter()
            .map(|plugin| plugin.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let reference = rustdaw_project::PluginReferenceData {
            id,
            name: display.clone(),
            kind: "stock".to_string(),
            path: key.to_string(),
            track: Some(track_id),
            insert: Some(slot),
            state: Vec::new(),
        };
        if let Err(error) = self.project.add_plugin(reference.clone()) {
            self.status = error.to_string();
            return;
        }
        self.history.commit("Load stock effect", before);
        let mut live = false;
        if let Some(window) = self.project_windows.active_mut() {
            window.set_project(self.project.clone());
            match window
                .session_mut()
                .add_project_plugin(track_index as u32, &reference)
            {
                Ok(_) => live = true,
                Err(error) => self.status = error.to_string(),
            }
        }
        if let Some(audio) = &self.audio {
            match audio.add_plugin(track_index as u32, &reference) {
                Ok(()) => live = true,
                Err(error) => self.status = error,
            }
        }
        self.status = format!(
            "Loaded {display} on track {} insert {}{}",
            track_index + 1,
            slot + 1,
            if live { " live" } else { " into the project" }
        );
    }

    /// Automation clip editor with hold, smooth, single and double curve tools.
    fn automation_editor_dialog(&mut self, ctx: &egui::Context) {
        if !self.automation_editor_open {
            return;
        }
        let mut open = true;
        egui::Window::new("Automation clip editor")
            .collapsible(false)
            .resizable(true)
            .default_size([560.0, 360.0])
            .open(&mut open)
            .show(ctx, |ui| {
                let clip = self.automation.clip().clone();
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(&clip.target.label)
                            .size(9.5)
                            .color(fl::ORANGE_LIGHT),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "length {} ticks   {} points   grid {}",
                            clip.length,
                            self.automation.points().len(),
                            self.automation.grid()
                        ))
                        .size(8.0)
                        .color(fl::MUTED),
                    );
                });
                // Curve preview with points.
                let width = ui.available_width().max(320.0);
                let height = 150.0;
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
                let painter = ui.painter().with_clip_rect(rect);
                painter.rect_filled(rect, 2.0, fl::DEEP);
                painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
                for step in 1..8 {
                    let x = rect.left() + rect.width() * step as f32 / 8.0;
                    painter.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                        Stroke::new(1.0_f32, fl::GRID.gamma_multiply(0.6)),
                    );
                }
                let length = self.automation.clip().length.max(1) as f32;
                let plot_value = |value: f64| -> f32 {
                    rect.bottom() - 8.0 - (value.clamp(0.0, 1.0) as f32) * (rect.height() - 16.0)
                };
                let mut line: Vec<Pos2> = Vec::new();
                let samples = 128;
                for sample in 0..=samples {
                    let tick = (length * sample as f32 / samples as f32).round() as Tick;
                    let value = self.automation.value_at_local(tick);
                    let x = rect.left() + rect.width() * sample as f32 / samples as f32;
                    line.push(Pos2::new(x, plot_value(value)));
                }
                for pair in line.windows(2) {
                    painter.line_segment([pair[0], pair[1]], Stroke::new(1.6_f32, fl::GREEN));
                }
                let points: Vec<(i64, f64)> = self
                    .automation
                    .points()
                    .iter()
                    .map(|point| (point.tick, point.value))
                    .collect();
                for (index, (tick, value)) in points.iter().enumerate() {
                    let x = rect.left() + rect.width() * (*tick as f32 / length);
                    let center = Pos2::new(x, plot_value(*value));
                    let selected = self.automation.selected() == Some(index);
                    painter.circle_filled(center, if selected { 5.0 } else { 4.0 }, fl::ORANGE);
                    painter.circle_stroke(
                        center,
                        5.0,
                        Stroke::new(1.0_f32, if selected { fl::WHITE } else { fl::BORDER }),
                    );
                }
                if response.clicked() || response.dragged() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        let tick = (((pointer.x - rect.left()) / rect.width()) * length)
                            .clamp(0.0, length) as Tick;
                        let value = ((rect.bottom() - 8.0 - pointer.y) / (rect.height() - 16.0))
                            .clamp(0.0, 1.0) as f64;
                        if response.drag_started() {
                            self.automation_before = Some(self.snapshot());
                        }
                        if let Some(hit) =
                            self.automation
                                .hit_test(tick, value, (length * 0.05) as Tick, 0.08)
                        {
                            self.automation.select(Some(hit));
                            match self.automation.move_point(hit, tick, value) {
                                Ok(new_index) => self.automation_drag = Some(new_index),
                                Err(error) => self.status = error.to_string(),
                            }
                        } else if response.clicked() {
                            if let Some(before) = self.automation_before.take() {
                                self.history.commit("Automation point", before);
                            }
                            match self.automation.add_point(tick, value) {
                                Ok(_) => self.sync_automation(),
                                Err(error) => self.status = error.to_string(),
                            }
                        } else if let Some(index) = self.automation_drag {
                            match self.automation.move_point(index, tick, value) {
                                Ok(new_index) => self.automation_drag = Some(new_index),
                                Err(error) => self.status = error.to_string(),
                            }
                        }
                    }
                }
                if response.drag_stopped() {
                    self.automation_drag = None;
                    self.sync_automation();
                }
                ui.horizontal(|ui| {
                    let selected = self.automation.selected();
                    for (label, mode) in [
                        ("HOLD", rustdaw_playlist::automation::CurveMode::Hold),
                        ("SMOOTH", rustdaw_playlist::automation::CurveMode::Curve),
                        (
                            "SINGLE CURVE",
                            rustdaw_playlist::automation::CurveMode::Linear,
                        ),
                        (
                            "DOUBLE CURVE",
                            rustdaw_playlist::automation::CurveMode::Curve,
                        ),
                    ] {
                        if fl::chip(ui, label, false).clicked() {
                            if let Some(index) = selected {
                                let before = self.snapshot();
                                match self.automation.set_curve(index, mode) {
                                    Ok(()) => {
                                        self.history.commit("Automation curve", before);
                                        self.sync_automation();
                                        self.status = format!("Point {} curve: {label}", index + 1);
                                    }
                                    Err(error) => self.status = error.to_string(),
                                }
                            } else {
                                self.status = format!("Select a point before applying {label}");
                            }
                        }
                    }
                });
                ui.horizontal(|ui| {
                    if fl::chip(ui, "ADD MID POINT", false).clicked() {
                        let tick = self.automation.snap_tick(length as Tick / 2);
                        let value = self.automation.value_at_local(tick).clamp(0.0, 1.0);
                        let before = self.snapshot();
                        match self.automation.add_point(tick, value) {
                            Ok(_) => {
                                self.history.commit("Automation point", before);
                                self.sync_automation();
                            }
                            Err(error) => self.status = error.to_string(),
                        }
                    }
                    if fl::chip(ui, "DELETE POINT", true).clicked() {
                        let before = self.snapshot();
                        match self.automation.delete_selected() {
                            Ok(_) => {
                                self.history.commit("Automation point", before);
                                self.sync_automation();
                            }
                            Err(error) => self.status = error.to_string(),
                        }
                    }
                    if fl::chip(ui, "APPLY TO CLIP", true).clicked() {
                        self.sync_automation();
                        self.status = "Automation clip updated".to_string();
                    }
                });
            });
        if !open {
            self.automation_editor_open = false;
            self.sync_automation();
        }
    }

    /// Edison-style sample editor window.
    fn edison_dialog(&mut self, ctx: &egui::Context) {
        if !self.edison_open {
            return;
        }
        let mut open = true;
        let mut action: Option<&'static str> = None;
        egui::Window::new("Edison - sample editor")
            .collapsible(false)
            .resizable(true)
            .default_size([620.0, 380.0])
            .open(&mut open)
            .show(ctx, |ui| {
                let (preview, selection, frames, channels, rate, can_undo, can_redo) =
                    if let Some(buffer) = &self.edison {
                        (
                            buffer.waveform_preview(240),
                            buffer.selection(),
                            buffer.frames(),
                            buffer.channel_count(),
                            buffer.sample_rate(),
                            buffer.can_undo(),
                            buffer.can_redo(),
                        )
                    } else {
                        (Vec::new(), None, 0, 0, 0, false, false)
                    };
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(
                            std::path::Path::new(&self.edison_path)
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or(&self.edison_path),
                        )
                        .size(9.5)
                        .color(fl::ORANGE_LIGHT),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "{frames} frames   {:.2} s   {channels} ch   {rate} Hz{}",
                            frames as f32 / rate.max(1) as f32,
                            selection.map_or(String::new(), |(start, end)| format!(
                                "   selection {start}..{end}"
                            ))
                        ))
                        .size(8.0)
                        .color(fl::MUTED),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    for (label, key, danger) in [
                        ("SELECT ALL", "select_all", false),
                        ("CUT", "cut", false),
                        ("COPY", "copy", false),
                        ("PASTE", "paste", false),
                        ("TRIM", "trim", false),
                        ("NORMALIZE", "normalize", false),
                        ("FADE IN", "fade_in", false),
                        ("FADE OUT", "fade_out", false),
                        ("REVERSE", "reverse", false),
                        ("STRETCH x1.25", "stretch", false),
                        ("UNDO", "undo", false),
                        ("REDO", "redo", false),
                        ("SAVE TO CLIP", "to_clip", true),
                    ] {
                        let enabled = match key {
                            "undo" => can_undo,
                            "redo" => can_redo,
                            _ => self.edison.is_some(),
                        };
                        if ui
                            .add_enabled(
                                enabled,
                                egui::Button::new(
                                    egui::RichText::new(label).size(8.0).color(fl::TEXT),
                                )
                                .fill(if danger {
                                    fl::ORANGE_DARK
                                } else {
                                    fl::PANEL_LIGHT
                                }),
                            )
                            .clicked()
                        {
                            action = Some(key);
                        }
                    }
                });
                let width = ui.available_width().max(320.0);
                let height = 190.0;
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
                let painter = ui.painter().with_clip_rect(rect);
                painter.rect_filled(rect, 2.0, fl::DEEP);
                painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
                painter.line_segment(
                    [
                        Pos2::new(rect.left(), rect.center().y),
                        Pos2::new(rect.right(), rect.center().y),
                    ],
                    Stroke::new(1.0_f32, fl::GRID),
                );
                if let Some((start, end)) = selection {
                    if frames > 0 {
                        let x0 = rect.left() + rect.width() * start as f32 / frames as f32;
                        let x1 = rect.left() + rect.width() * end as f32 / frames as f32;
                        painter.rect_filled(
                            Rect::from_min_max(
                                Pos2::new(x0, rect.top()),
                                Pos2::new(x1, rect.bottom()),
                            ),
                            0.0,
                            Color32::from_rgba_unmultiplied(0xe0, 0x86, 0x2f, 38),
                        );
                    }
                }
                let half = rect.height() * 0.45;
                let count = preview.len().max(1);
                for (index, value) in preview.iter().enumerate() {
                    let x = rect.left() + rect.width() * (index as f32 + 0.5) / count as f32;
                    let amplitude = value.clamp(-1.0, 1.0) * half;
                    painter.line_segment(
                        [
                            Pos2::new(x, rect.center().y - amplitude),
                            Pos2::new(x, rect.center().y + amplitude),
                        ],
                        Stroke::new(1.2_f32, fl::LED_GREEN),
                    );
                }
                if response.clicked() || response.dragged() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        let position = (((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0)
                            * frames as f32) as usize;
                        let anchor = selection.map_or(position, |(start, _)| start);
                        if let Some(buffer) = self.edison.as_mut() {
                            let (start, end) = if response.drag_started() {
                                (position.min(frames), position.min(frames))
                            } else if position >= anchor {
                                (anchor, position.min(frames))
                            } else {
                                (position.min(frames), anchor)
                            };
                            let _ = buffer.set_selection(start, end);
                        }
                    }
                }
                ui.label(
                    egui::RichText::new(&self.edison_status)
                        .size(8.5)
                        .color(fl::TEXT),
                );
                ui.horizontal(|ui| {
                    if fl::chip(ui, "LOAD SELECTED BROWSER SOUND", false).clicked() {
                        action = Some("reload");
                    }
                    if fl::chip(ui, "REVERSE SELECTION", false).clicked() {
                        action = Some("reverse");
                    }
                });
            });
        if let Some(key) = action {
            self.apply_edison_action(key);
        }
        if !open {
            self.edison_open = false;
        }
    }

    fn apply_edison_action(&mut self, key: &str) {
        let Some(buffer) = self.edison.as_mut() else {
            return;
        };
        let result: Result<String, rustdaw_stock::StockError> = match key {
            "select_all" => {
                buffer.select_all();
                Ok("Selected all audio".to_string())
            }
            "cut" => buffer
                .cut()
                .map(|clip| format!("Cut {} channel(s)", clip.channels)),
            "copy" => buffer
                .copy()
                .map(|clip| format!("Copied {} channel(s)", clip.channels)),
            "paste" => buffer
                .paste_at_selection_or_end()
                .map(|frames| format!("Pasted {frames} frames")),
            "trim" => buffer.trim().map(|()| "Trimmed to selection".to_string()),
            "normalize" => buffer
                .normalize(0.0)
                .map(|gain| format!("Normalized, gain {gain:.2} dB")),
            "fade_in" => buffer
                .fade_in(rustdaw_stock::FadeCurve::Linear)
                .map(|()| "Fade in applied".to_string()),
            "fade_out" => buffer
                .fade_out(rustdaw_stock::FadeCurve::Linear)
                .map(|()| "Fade out applied".to_string()),
            "reverse" => buffer.reverse().map(|()| "Reversed audio".to_string()),
            "stretch" => buffer
                .time_stretch(1.25, rustdaw_stock::TimeStretchMode::Wsola)
                .map(|()| "Time stretched x1.25 (WSOLA)".to_string()),
            "undo" => Ok(format!(
                "Undo: {}",
                if buffer.undo() {
                    "done"
                } else {
                    "nothing to undo"
                }
            )),
            "redo" => Ok(format!(
                "Redo: {}",
                if buffer.redo() {
                    "done"
                } else {
                    "nothing to redo"
                }
            )),
            "to_clip" | "reload" => Ok(String::new()),
            _ => Ok(String::new()),
        };
        match result {
            Ok(message) => {
                if !message.is_empty() {
                    self.edison_status = message;
                }
            }
            Err(error) => self.edison_status = format!("Edison: {error}"),
        }
        if key == "to_clip" {
            let saved = self.edison.as_ref().map(|buffer| {
                buffer
                    .to_wav_bytes(rustdaw_stock::edison::WavDepth::Pcm24)
                    .map_err(|error| error.to_string())
            });
            match saved {
                Some(Ok(bytes)) => {
                    let path = std::env::temp_dir()
                        .join(format!("rustdaw-edison-{}.wav", std::process::id()));
                    match std::fs::write(&path, bytes) {
                        Ok(()) => {
                            let track = self
                                .selected_track
                                .min(self.project.tracks().len().saturating_sub(1));
                            let before = self.snapshot();
                            match self.project.add_audio_clip(track as u32, 0, &path) {
                                Ok(id) => {
                                    self.history.commit("Edison to playlist", before);
                                    self.edison_status = format!(
                                        "Added edited audio to playlist as clip {id} on track {}",
                                        track + 1
                                    );
                                }
                                Err(error) => self.edison_status = error.to_string(),
                            }
                        }
                        Err(error) => self.edison_status = format!("Save failed: {error}"),
                    }
                }
                Some(Err(error)) => self.edison_status = error,
                None => self.edison_status = "No audio loaded".to_string(),
            }
        }
        if key == "reload" {
            self.open_edison();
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
        let bitrate = self.export_bitrate;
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
                format.write(&path, &audio, bitrate)?;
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
                    ui.horizontal(|ui| {
                        ui.label("Quality");
                        match self.export_format {
                            ExportFormat::Mp3 => {
                                egui::ComboBox::from_id_source("export-bitrate")
                                    .selected_text(format!("{} kbps", self.export_bitrate))
                                    .show_ui(ui, |ui| {
                                        for rate in [128_u32, 160, 192, 256, 320] {
                                            ui.selectable_value(
                                                &mut self.export_bitrate,
                                                rate,
                                                format!("{rate} kbps"),
                                            );
                                        }
                                    });
                            }
                            ExportFormat::Flac => {
                                ui.label("24-bit lossless FLAC");
                            }
                            _ => {
                                ui.label("Uncompressed PCM WAV");
                            }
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
        self.save_path = path.to_string();
        self.remember_recent(path);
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
            Ok(()) => {
                self.remember_recent(&path);
                self.status = format!("Saved {path}");
            }
            Err(error) => self.status = format!("Save failed: {error}"),
        }
    }

    /// Put one opened or saved path at the top of the recent projects list.
    fn remember_recent(&mut self, path: &str) {
        self.recent_projects.retain(|known| known != path);
        self.recent_projects.insert(0, path.to_string());
        self.recent_projects.truncate(12);
        self.save_settings();
    }

    /// Save a backup copy when the autosave interval has passed.
    fn autosave_tick(&mut self) {
        if !self.autosave_enabled {
            return;
        }
        let interval = (self.autosave_minutes.max(0.1) * 60.0) as u64;
        if self.autosave_last.elapsed().as_secs() < interval {
            return;
        }
        self.autosave_last = std::time::Instant::now();
        let folder = std::env::temp_dir().join("rustdaw-autosave");
        if std::fs::create_dir_all(&folder).is_err() {
            return;
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let path = folder.join(format!("autosave-{stamp}.json"));
        if self.project.save(&path).is_ok() {
            self.status = format!("Autosaved backup: {}", path.display());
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
        let grid = self.snap.ticks().max(1);
        let tick = (tick.max(0) / grid) * grid;
        let note = match Note::new(key.min(127), tick, grid) {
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
        let grid = self.snap.ticks().max(1);
        let raw = ((dx / self.view.tick_width.max(1.0)) / grid as f32).round() as Tick * grid;
        let dtick = raw;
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
    #[allow(dead_code)]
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

    #[allow(dead_code)]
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
        self.settings.recent_projects = self.recent_projects.clone();
        self.settings.autosave_enabled = self.autosave_enabled;
        self.settings.autosave_minutes = self.autosave_minutes;
    }

    /// Copy the live panel flags into the saved settings and write the file.
    fn save_settings(&mut self) {
        self.sync_settings();
        if let Err(error) = self.settings.save() {
            self.status = format!("Cannot save settings: {error}");
        }
    }

    /// Dark display cell used for tempo and time readouts.
    #[allow(dead_code)]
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
        self.scope_samples = if let Some(window) = self.project_windows.active() {
            window.session().scope_samples().to_vec()
        } else if let Some(audio) = &self.audio {
            audio.scope()
        } else {
            Vec::new()
        };
        let bpm = self
            .project
            .tempo()
            .points()
            .first()
            .map_or(120.0, |point| point.bpm);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let (logo, _) = ui.allocate_exact_size(Vec2::new(78.0, 22.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(logo, 2.0, fl::DEEP);
            painter.rect_stroke(logo, 2.0, Stroke::new(1.0_f32, fl::BORDER));
            let fruit = Pos2::new(logo.left() + 14.0, logo.center().y + 1.0);
            painter.circle_filled(fruit, 7.5, fl::ORANGE);
            painter.circle_filled(fruit + Vec2::new(3.5, -1.5), 6.0, fl::DEEP);
            painter.circle_filled(fruit + Vec2::new(-3.0, -6.5), 2.2, fl::GREEN);
            painter.text(
                Pos2::new(logo.left() + 28.0, logo.center().y),
                Align2::LEFT_CENTER,
                "FL",
                FontId::monospace(12.0),
                fl::WHITE,
            );
            painter.text(
                Pos2::new(logo.left() + 46.0, logo.center().y),
                Align2::LEFT_CENTER,
                "RUST",
                FontId::monospace(9.0),
                fl::ORANGE_LIGHT,
            );
            ui.add_space(2.0);
            ui.menu_button(
                egui::RichText::new("FILE").size(9.5).color(fl::ORANGE),
                |ui| {
                    if ui.button("New project").clicked() {
                        self.new_project();
                        ui.close_menu();
                    }
                    if ui.button("Open Project...").clicked() {
                        self.open_error.clear();
                        self.open_dialog = true;
                        ui.close_menu();
                    }
                    if !self.recent_projects.is_empty() {
                        ui.menu_button("Recent projects", |ui| {
                            let recent = self.recent_projects.clone();
                            for path in recent {
                                if ui.button(&path).clicked() {
                                    self.open_project_path(&path);
                                    ui.close_menu();
                                }
                            }
                        });
                    }
                    if ui.button("Save project   Ctrl+S").clicked() {
                        self.save_project();
                        ui.close_menu();
                    }
                    if ui.button("Import FLP...").clicked() {
                        self.flp_dialog = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Export Audio...").clicked() {
                        self.export_dialog = true;
                        ui.close_menu();
                    }
                    if ui.button("Export Stems...").clicked() {
                        self.stems_dialog = true;
                        ui.close_menu();
                    }
                },
            );
            ui.menu_button(
                egui::RichText::new("EDIT").size(9.5).color(fl::ORANGE),
                |ui| {
                    if ui
                        .add_enabled(self.can_undo(), egui::Button::new("Undo   Ctrl+Z"))
                        .clicked()
                    {
                        self.undo();
                        ui.close_menu();
                    }
                    if ui
                        .add_enabled(self.can_redo(), egui::Button::new("Redo   Ctrl+Shift+Z"))
                        .clicked()
                    {
                        self.redo();
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Add note").clicked() {
                        self.add_note();
                        ui.close_menu();
                    }
                    if ui.button("Delete selected").clicked() {
                        self.delete_selected();
                        ui.close_menu();
                    }
                    if ui.button("Duplicate").clicked() {
                        self.duplicate_selected();
                        ui.close_menu();
                    }
                    if ui.button("Move +1/16").clicked() {
                        self.move_selected();
                        ui.close_menu();
                    }
                    if ui.button("Resize +1/16").clicked() {
                        self.resize_selected();
                        ui.close_menu();
                    }
                    if ui.button("Transpose +12").clicked() {
                        self.transpose_selected();
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Quantize selected notes").clicked() {
                        self.quantize_selected();
                        ui.close_menu();
                    }
                },
            );
            ui.menu_button(
                egui::RichText::new("ADD").size(9.5).color(fl::ORANGE),
                |ui| {
                    if ui.button("Channel...").clicked() {
                        self.picker_target = PickerTarget::Channel;
                        self.plugin_picker_open = true;
                        ui.close_menu();
                    }
                    if ui.button("Insert (mixer slot)...").clicked() {
                        self.picker_target = PickerTarget::Insert;
                        self.plugin_picker_open = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    let name = format!("Track {}", self.project.tracks().len() + 1);
                    if ui.button("Add mixer track").clicked() {
                        self.commit("Add track");
                        match self.project.add_track(name) {
                            Ok(index) => {
                                self.ensure_track_state();
                                self.selected_track = index;
                                self.status = format!("Added track {}", index + 1);
                            }
                            Err(error) => self.status = error.to_string(),
                        }
                        ui.close_menu();
                    }
                    if ui.button("Audio clip (browser)").clicked() {
                        self.tab = EditorTab::Samples;
                        ui.close_menu();
                    }
                    if ui.button("Pattern").clicked() {
                        self.new_pattern();
                        ui.close_menu();
                    }
                },
            );
            ui.menu_button(
                egui::RichText::new("PATTERNS").size(9.5).color(fl::ORANGE),
                |ui| {
                    if ui.button("New pattern").clicked() {
                        self.new_pattern();
                        ui.close_menu();
                    }
                    if ui.button("Clone pattern").clicked() {
                        self.clone_current_pattern();
                        ui.close_menu();
                    }
                    if ui.button("Delete pattern").clicked() {
                        self.delete_current_pattern();
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Previous pattern").clicked() {
                        self.select_pattern_step(-1);
                        ui.close_menu();
                    }
                    if ui.button("Next pattern").clicked() {
                        self.select_pattern_step(1);
                        ui.close_menu();
                    }
                },
            );
            ui.menu_button(
                egui::RichText::new("VIEW").size(9.5).color(fl::ORANGE),
                |ui| {
                    let mut changed = false;
                    if ui.checkbox(&mut self.show_browser, "Browser").changed() {
                        changed = true;
                    }
                    if ui
                        .checkbox(&mut self.show_channel_rack, "Channel rack")
                        .changed()
                    {
                        changed = true;
                    }
                    if ui.checkbox(&mut self.show_mixer, "Mixer").changed() {
                        changed = true;
                    }
                    if ui.checkbox(&mut self.show_scope, "Toolbar scope").changed() {
                        changed = true;
                    }
                    if ui.checkbox(&mut self.show_inspector, "Inspector").changed() {
                        changed = true;
                    }
                    if ui.checkbox(&mut self.show_status, "Status bar").changed() {
                        changed = true;
                    }
                    ui.separator();
                    for (tab, label) in [
                        (EditorTab::Playlist, "Playlist   F5"),
                        (EditorTab::PianoRoll, "Piano roll   F6"),
                        (EditorTab::Rack, "Channel rack"),
                        (EditorTab::Mixer, "Mixer   F7"),
                        (EditorTab::Steps, "Step sequencer"),
                        (EditorTab::Automation, "Automation"),
                        (EditorTab::Samples, "Sample browser"),
                        (EditorTab::Plugins, "Plugin browser"),
                    ] {
                        if ui.button(label).clicked() {
                            self.tab = tab;
                            ui.close_menu();
                        }
                    }
                    if changed {
                        self.save_settings();
                    }
                },
            );
            ui.menu_button(
                egui::RichText::new("OPTIONS").size(9.5).color(fl::ORANGE),
                |ui| {
                    if ui.button("Project settings...   F11").clicked() {
                        self.project_settings_open = true;
                        ui.close_menu();
                    }
                    if ui.button("Audio settings...").clicked() {
                        self.refresh_audio_devices();
                        self.audio_settings_open = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui
                        .checkbox(&mut self.autosave_enabled, "Autosave backups")
                        .changed()
                    {
                        self.save_settings();
                    }
                    if self.autosave_enabled {
                        ui.horizontal(|ui| {
                            ui.label("Autosave minutes");
                            if ui
                                .add(
                                    egui::DragValue::new(&mut self.autosave_minutes)
                                        .speed(0.5)
                                        .range(0.5..=60.0),
                                )
                                .changed()
                            {
                                self.save_settings();
                            }
                        });
                    }
                    ui.separator();
                    if ui.button("Reset panel layout").clicked() {
                        self.settings = UiSettings::default();
                        self.show_browser = true;
                        self.show_inspector = false;
                        self.show_status = true;
                        self.show_mixer = true;
                        self.mixer_dock = PanelDock::Bottom;
                        self.save_settings();
                        ui.close_menu();
                    }
                },
            );
            ui.menu_button(
                egui::RichText::new("TOOLS").size(9.5).color(fl::ORANGE),
                |ui| {
                    if ui.button("Plugin picker...").clicked() {
                        self.picker_target = PickerTarget::Channel;
                        self.plugin_picker_open = true;
                        ui.close_menu();
                    }
                    if ui.button("Edison sample editor...").clicked() {
                        self.open_edison();
                        ui.close_menu();
                    }
                    if ui.button("Patcher routing editor...").clicked() {
                        let track = self.selected_track as u32;
                        self.open_stock_editor("patcher", "Patcher", track, 255);
                        ui.close_menu();
                    }
                    if ui.button("Dashboard MIDI mapping...").clicked() {
                        let track = self.selected_track as u32;
                        self.open_stock_editor("dashboard", "Dashboard", track, 255);
                        ui.close_menu();
                    }
                    if ui.button("Automation clip editor...").clicked() {
                        self.automation_editor_open = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Scan VST3/CLAP plugins").clicked() {
                        self.scan_plugins();
                        ui.close_menu();
                    }
                    if ui.button("Freeze selected track").clicked() {
                        self.freeze_selected_track();
                        ui.close_menu();
                    }
                },
            );
            ui.menu_button(
                egui::RichText::new("HELP").size(9.5).color(fl::ORANGE),
                |ui| {
                    if ui.button("Keyboard shortcuts").clicked() {
                        self.shortcuts_open = true;
                        self.status = "Keyboard shortcut reference opened".to_string();
                        ui.close_menu();
                    }
                    if ui.button("About RustDAW").clicked() {
                        self.status = format!(
                            "RustDAW editor - FL Studio 2026 layout - {} tracks, {} patterns",
                            self.project.tracks().len(),
                            self.project.bank().patterns().len()
                        );
                        ui.close_menu();
                    }
                },
            );
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(format!("{:.0} MB", self.memory_mb()))
                        .size(8.5)
                        .color(fl::MUTED),
                );
                fl::bar_meter(ui, "MEM", self.memory_mb() / 2048.0, 62.0, fl::BLUE);
                fl::bar_meter(ui, "CPU", self.frame_cpu, 62.0, fl::GREEN);
            });
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let pat = matches!(
                self.tab,
                EditorTab::Rack | EditorTab::Steps | EditorTab::PianoRoll
            );
            let (mode_rect, mode_response) =
                ui.allocate_exact_size(Vec2::new(30.0, 34.0), Sense::click());
            let painter = ui.painter();
            let top = Rect::from_min_max(
                mode_rect.left_top(),
                Pos2::new(mode_rect.right(), mode_rect.center().y),
            );
            let bottom = Rect::from_min_max(
                Pos2::new(mode_rect.left(), mode_rect.center().y),
                mode_rect.right_bottom(),
            );
            painter.rect_filled(top, 1.0, if pat { fl::ORANGE } else { fl::PANEL_LIGHT });
            painter.rect_filled(bottom, 1.0, if pat { fl::PANEL_LIGHT } else { fl::ORANGE });
            painter.rect_stroke(mode_rect, 1.0, Stroke::new(1.0_f32, fl::BORDER));
            painter.text(
                top.center(),
                Align2::CENTER_CENTER,
                "PAT",
                FontId::proportional(7.5),
                if pat { Color32::BLACK } else { fl::TEXT },
            );
            painter.text(
                bottom.center(),
                Align2::CENTER_CENTER,
                "SONG",
                FontId::proportional(7.0),
                if pat { fl::TEXT } else { Color32::BLACK },
            );
            if mode_response.clicked() {
                if pat {
                    self.tab = EditorTab::Playlist;
                } else {
                    self.tab = EditorTab::Rack;
                    self.show_channel_rack = true;
                    self.rack_minimized = false;
                }
            }
            if fl::transport_button(ui, fl::TransportIcon::Play, playing).clicked() {
                self.toggle_play();
            }
            if fl::transport_button(ui, fl::TransportIcon::Stop, false).clicked() {
                self.stop_active();
            }
            if fl::transport_button(ui, fl::TransportIcon::Record, recording).clicked() {
                self.record_active();
            }
            let (tempo_rect, tempo_response) =
                ui.allocate_exact_size(Vec2::new(86.0, 34.0), Sense::click_and_drag());
            let mut new_bpm: Option<f64> = None;
            if tempo_response.drag_started() {
                self.commit("Tempo");
            }
            if tempo_response.dragged() {
                let delta = ui.input(|input| input.pointer.delta().y);
                let step = if ui.input(|input| input.modifiers.shift) {
                    0.01
                } else {
                    0.25
                };
                new_bpm = Some((bpm - f64::from(delta) * step).clamp(10.0, 522.0));
            }
            if tempo_response.double_clicked() {
                new_bpm = Some(120.0);
            }
            {
                let painter = ui.painter();
                painter.rect_filled(tempo_rect, 2.0, fl::DEEP);
                painter.rect_stroke(tempo_rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
                painter.text(
                    Pos2::new(tempo_rect.left() + 5.0, tempo_rect.top() + 3.0),
                    Align2::LEFT_TOP,
                    "TEMPO",
                    FontId::proportional(7.0),
                    fl::MUTED,
                );
                painter.text(
                    Pos2::new(tempo_rect.left() + 5.0, tempo_rect.bottom() - 4.0),
                    Align2::LEFT_BOTTOM,
                    format!("{bpm:.3}"),
                    FontId::monospace(16.0),
                    fl::ORANGE_LIGHT,
                );
            }
            let _ =
                tempo_response.on_hover_text("Drag to change tempo (Shift fine), double-click 120");
            if let Some(value) = new_bpm {
                self.set_bpm(value);
            }
            let (time_rect, time_response) =
                ui.allocate_exact_size(Vec2::new(108.0, 34.0), Sense::click());
            {
                let painter = ui.painter();
                painter.rect_filled(time_rect, 2.0, fl::DEEP);
                painter.rect_stroke(time_rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
                let (label, value) = if self.time_mode_secs {
                    ("MIN : SEC : MS", self.time_position_secs())
                } else {
                    ("BAR : BEAT : TICK", self.time_position())
                };
                painter.text(
                    Pos2::new(time_rect.left() + 5.0, time_rect.top() + 3.0),
                    Align2::LEFT_TOP,
                    label,
                    FontId::proportional(7.0),
                    fl::MUTED,
                );
                painter.text(
                    Pos2::new(time_rect.left() + 5.0, time_rect.bottom() - 4.0),
                    Align2::LEFT_BOTTOM,
                    value,
                    FontId::monospace(15.0),
                    fl::WHITE,
                );
            }
            if time_response
                .on_hover_text("Click to switch bars:beats:ticks and min:sec:ms")
                .clicked()
            {
                self.time_mode_secs = !self.time_mode_secs;
            }
            let patterns: Vec<(u32, String)> = self
                .project
                .bank()
                .patterns()
                .iter()
                .map(|pattern| (pattern.id, pattern.name.clone()))
                .collect();
            let current_id = self.rack.pattern().or(self.pattern_id);
            let current_name = current_id
                .and_then(|id| patterns.iter().find(|(known, _)| *known == id))
                .map_or_else(
                    || "Pattern".to_string(),
                    |(id, name)| format!("{id}: {name}"),
                );
            ui.label(egui::RichText::new("PATTERN").size(7.5).color(fl::MUTED));
            egui::ComboBox::from_id_source("fl-pattern-selector")
                .width(116.0)
                .selected_text(current_name)
                .show_ui(ui, |ui| {
                    for (id, name) in &patterns {
                        if ui
                            .selectable_label(current_id == Some(*id), format!("{id}: {name}"))
                            .clicked()
                        {
                            self.load_rack_pattern(*id);
                        }
                    }
                });
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                if fl::arrow_button(ui, true)
                    .on_hover_text("Previous pattern")
                    .clicked()
                {
                    self.select_pattern_step(-1);
                }
                if fl::arrow_button(ui, false)
                    .on_hover_text("Next pattern")
                    .clicked()
                {
                    self.select_pattern_step(1);
                }
            });
            if fl::chip(ui, "+", false)
                .on_hover_text("New pattern")
                .clicked()
            {
                self.new_pattern();
            }
            ui.add_space(4.0);
            ui.label(egui::RichText::new("SNAP").size(7.5).color(fl::MUTED));
            egui::ComboBox::from_id_source("fl-snap")
                .width(78.0)
                .selected_text(self.snap.label())
                .show_ui(ui, |ui| {
                    for snap in SnapGrid::ALL {
                        ui.selectable_value(&mut self.snap, snap, snap.label());
                    }
                });
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                let mut master = self.project.mixer().master.gain_db;
                let response = fl::knob(ui, &mut master, -60.0..=12.0, "MASTER", 26.0, 0.0);
                if response.drag_started() {
                    self.commit("Master gain");
                }
                if response.changed() {
                    self.set_master_gain(master);
                }
                if self.show_scope {
                    let (scope_rect, scope_response) =
                        ui.allocate_exact_size(Vec2::new(104.0, 24.0), Sense::hover());
                    let painter = ui.painter().with_clip_rect(scope_rect);
                    painter.rect_filled(scope_rect, 2.0, fl::DEEP);
                    painter.rect_stroke(scope_rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
                    let middle = scope_rect.center().y;
                    if self.scope_samples.len() >= 2 {
                        let scale = scope_rect.height() * 0.44;
                        let mut previous: Option<Pos2> = None;
                        let step = (self.scope_samples.len() as f32
                            / (scope_rect.width() - 2.0).max(1.0))
                        .max(1.0) as usize;
                        let mut index = 0_usize;
                        while index < self.scope_samples.len() {
                            let x = scope_rect.left()
                                + 1.0
                                + index as f32 / self.scope_samples.len() as f32
                                    * (scope_rect.width() - 2.0);
                            let value = self.scope_samples[index].clamp(-1.0, 1.0);
                            let point = Pos2::new(x, middle - value * scale);
                            if let Some(previous) = previous {
                                painter.line_segment(
                                    [previous, point],
                                    Stroke::new(1.0_f32, fl::GREEN),
                                );
                            }
                            previous = Some(point);
                            index += step;
                        }
                    } else {
                        painter.text(
                            scope_rect.center(),
                            Align2::CENTER_CENTER,
                            "SCOPE",
                            FontId::proportional(7.0),
                            fl::MUTED,
                        );
                    }
                    let _ = scope_response.on_hover_text("Master scope");
                }
            });
        });
    }

    fn time_position_secs(&self) -> String {
        let tick = self.active_position().max(0);
        let ms = self.project.tempo().ticks_to_ms(tick).max(0.0).round() as u64;
        format!("{}:{:02}:{:03}", ms / 60_000, (ms / 1_000) % 60, ms % 1_000)
    }

    fn set_bpm(&mut self, bpm: f64) {
        let bpm = bpm.clamp(10.0, 522.0);
        let later: Vec<(Tick, f64)> = self
            .project
            .tempo()
            .points()
            .iter()
            .skip(1)
            .map(|point| (point.tick, point.bpm))
            .collect();
        if let Ok(mut map) = rustdaw_sequencer::tempo::TempoMap::new(bpm) {
            for (tick, value) in later {
                let _ = map.add(tick, value);
            }
            self.project.set_tempo_map(map);
            self.status = format!("Tempo {bpm:.3} BPM");
        }
    }

    fn new_project(&mut self) {
        let mut project = Project::new("Untitled", 120.0).expect("new project");
        for name in ["Drums", "Bass", "Audio"] {
            let _ = project.add_track(name);
        }
        self.project = project;
        self.rack = ChannelRack::new(16).expect("rack");
        let id = self
            .project
            .bank_mut()
            .create("Pattern 1", 1)
            .expect("pattern");
        self.load_rack_pattern(id);
        self.project_windows.open(self.project.clone()).ok();
        self.selected_track = 0;
        self.ensure_track_state();
        self.status = "New project".to_string();
    }

    fn new_pattern(&mut self) {
        let name = format!("Pattern {}", self.project.bank().patterns().len() + 1);
        match self.project.bank_mut().create(name, 1) {
            Ok(id) => {
                self.load_rack_pattern(id);
                self.status = format!("Created pattern {id}");
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    fn clone_current_pattern(&mut self) {
        let Some(current) = self.rack.pattern().or(self.pattern_id) else {
            return;
        };
        let Some(pattern) = self.project.bank().get(current).cloned() else {
            return;
        };
        let new_id = self
            .project
            .bank()
            .patterns()
            .iter()
            .map(|pattern| pattern.id)
            .max()
            .unwrap_or(0)
            + 1;
        let mut copy = pattern;
        copy.id = new_id;
        copy.name = format!("{} copy", copy.name);
        if self.project.bank_mut().insert(copy).is_ok() {
            self.load_rack_pattern(new_id);
            self.status = format!("Cloned pattern {current} to {new_id}");
        }
    }

    fn delete_current_pattern(&mut self) {
        let Some(current) = self.rack.pattern().or(self.pattern_id) else {
            return;
        };
        if self.project.bank().patterns().len() <= 1 {
            self.status = "A project keeps at least one pattern".to_string();
            return;
        }
        self.project.bank_mut().remove(current);
        let next = self
            .project
            .bank()
            .patterns()
            .first()
            .map(|pattern| pattern.id)
            .unwrap_or(0);
        self.load_rack_pattern(next);
        self.status = format!("Deleted pattern {current}");
    }

    fn select_pattern_step(&mut self, delta: i32) {
        let ids: Vec<u32> = self
            .project
            .bank()
            .patterns()
            .iter()
            .map(|pattern| pattern.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let current = self.rack.pattern().or(self.pattern_id).unwrap_or(ids[0]);
        let index = ids.iter().position(|id| *id == current).unwrap_or(0) as i32;
        let next = (index + delta).rem_euclid(ids.len() as i32) as usize;
        self.load_rack_pattern(ids[next]);
    }

    fn quantize_selected(&mut self) {
        let grid = self.snap.ticks().max(1);
        let Some(pattern_id) = self.pattern_id.or(self.rack.pattern()) else {
            self.status = "No pattern to quantize".to_string();
            return;
        };
        let before = self.snapshot();
        if let Some(pattern) = self.project.bank_mut().get_mut(pattern_id) {
            let mut moved = 0;
            let mut quantized: Vec<Note> = pattern.notes.iter().cloned().collect();
            for note in &mut quantized {
                let start = (note.start + grid / 2) / grid * grid;
                let length = (note.length.max(1) + grid / 2) / grid * grid;
                if start != note.start || length != note.length {
                    note.start = start.max(0);
                    note.length = length.max(1);
                    moved += 1;
                }
            }
            pattern.notes = rustdaw_sequencer::note::NoteSet::from_notes(quantized);
            self.history.commit("Quantize notes", before);
            self.load_pattern_into_editor(pattern_id);
            self.status = format!("Quantized {moved} note(s) to {}", self.snap.label());
        }
    }

    fn ensure_track_state(&mut self) {
        let count = self.project.tracks().len();
        self.track_colors.resize(count, 0);
        self.track_heights.resize(count, 30.0);
        self.track_locks.resize(count, false);
        self.mixer_stereo.resize(count, 0.0);
    }

    fn ensure_rack_state(&mut self) {
        let channels = self.rack.len();
        let steps = self.rack.step_count().max(1);
        self.rack_volume.resize(channels, 0.0);
        self.rack_pan.resize(channels, 0.0);
        self.rack_step_velocity.resize(channels, Vec::new());
        for row in &mut self.rack_step_velocity {
            row.resize(steps, 100);
        }
        if self.rack_graph_channel >= channels {
            self.rack_graph_channel = 0;
        }
    }

    fn refresh_audio_devices(&mut self) {
        self.audio_output_name = rustdaw_engine::CpalDevice::default_output_name()
            .unwrap_or_else(|error| format!("none ({error})"));
        if let Ok(devices) = rustdaw_record::input_device_names() {
            if !self.audio_input_name.is_empty()
                && !devices.iter().any(|name| name == &self.audio_input_name)
            {
                self.audio_input_name.clear();
            }
            if self.audio_input_name.is_empty() {
                if let Some(first) = devices.first() {
                    self.audio_input_name = first.clone();
                }
            }
            self.audio_input_status = if devices.is_empty() {
                "No input device found.".to_string()
            } else {
                format!("Input devices: {}", devices.join(", "))
            };
        } else {
            self.audio_input_status = "Input device list failed.".to_string();
        }
    }

    fn test_audio_input(&mut self) {
        if self.audio_input_name.is_empty() {
            self.refresh_audio_devices();
        }
        let config = match rustdaw_record::InputConfig::new(48_000, 2, 512) {
            Ok(config) => config,
            Err(error) => {
                self.audio_input_status = format!("Input capture failed: {error}");
                return;
            }
        };
        let mut buffer = match rustdaw_record::CaptureBuffer::from_config(config) {
            Ok(buffer) => buffer,
            Err(error) => {
                self.audio_input_status = format!("Input capture failed: {error}");
                return;
            }
        };
        let result = (|| -> Result<(), rustdaw_record::InputError> {
            let capture =
                rustdaw_record::InputCapture::open_named(&self.audio_input_name, config, 64)?;
            capture.start()?;
            capture.capture_for(Duration::from_millis(300), &mut buffer)?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.audio_input_peak = buffer.peak();
                self.audio_input_status = format!(
                    "Captured {} frames from {}: peak {:.3}, RMS {:.3}",
                    buffer.frames(),
                    self.audio_input_name,
                    buffer.peak(),
                    buffer.rms()
                );
                self.status = self.audio_input_status.clone();
            }
            Err(error) => {
                self.audio_input_status = format!("Input capture failed: {error}");
                self.status = self.audio_input_status.clone();
            }
        }
    }

    fn open_edison(&mut self) {
        let source = if let Some(index) = self.selected_sample {
            self.browser.get(index).map(|entry| entry.path.clone())
        } else {
            None
        };
        let loaded = source.or_else(|| {
            self.project
                .audio_clips()
                .first()
                .map(|clip| clip.path.clone())
        });
        if let Some(path) = loaded {
            match rustdaw_project::AudioClip::load(&path, 48_000) {
                Ok(clip) => {
                    let channels = clip.channels().max(1);
                    let mut data = Vec::with_capacity(channels);
                    for channel in 0..channels {
                        data.push(clip.channel(channel).to_vec());
                    }
                    match rustdaw_stock::EdisonBuffer::from_channels(48_000, data) {
                        Ok(buffer) => {
                            self.edison = Some(buffer);
                            self.edison_path = path.display().to_string();
                            self.edison_status = format!("Loaded {}", path.display());
                            self.edison_open = true;
                        }
                        Err(error) => self.status = format!("Edison: {error}"),
                    }
                }
                Err(error) => self.status = format!("Edison decode failed: {error}"),
            }
            return;
        }
        // No sample loaded: build a 1-second demo tone so the editor still opens.
        let samples: Vec<f32> = (0..48_000)
            .map(|index| (index as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin() * 0.5)
            .collect();
        match rustdaw_stock::EdisonBuffer::from_mono(48_000, samples) {
            Ok(buffer) => {
                self.edison = Some(buffer);
                self.edison_path = "Generated 440 Hz test tone".to_string();
                self.edison_status = "Generated a 440 Hz test tone".to_string();
                self.edison_open = true;
            }
            Err(error) => self.status = format!("Edison: {error}"),
        }
    }

    fn freeze_selected_track(&mut self) {
        let track = self.selected_track as u32;
        let before = self.snapshot();
        match self.render_frozen_track(track) {
            Ok(path) => {
                let start = 0;
                match self.project.add_audio_clip(track, start, &path) {
                    Ok(id) => {
                        // Replace the rendered sources with the frozen clip and
                        // flatten the strip, since its sound is already baked in.
                        while let Some(position) = self
                            .project
                            .arrangement()
                            .clips()
                            .iter()
                            .position(|clip| clip.track == track)
                        {
                            self.project.arrangement_mut().remove_clip(position);
                        }
                        let old_clips: Vec<u64> = self
                            .project
                            .audio_clips()
                            .iter()
                            .filter(|clip| clip.track == track && clip.id != id)
                            .map(|clip| clip.id)
                            .collect();
                        for clip_id in old_clips {
                            self.project.remove_audio_clip(clip_id);
                        }
                        if let Some(entry) = self.project.track_mut(track as usize) {
                            entry.gain_db = 0.0;
                            entry.pan = 0;
                        }
                        let track_id = self.project.tracks()[track as usize].id;
                        for channel in &mut self.project.mixer_mut().channels {
                            if channel.track == track_id {
                                channel.sends = [0.0; 5];
                            }
                        }
                        let plugin_ids: Vec<u64> = self
                            .project
                            .plugins()
                            .iter()
                            .filter(|plugin| plugin.track == Some(track))
                            .map(|plugin| plugin.id)
                            .collect();
                        for plugin_id in plugin_ids {
                            self.project.remove_plugin(plugin_id);
                        }
                        self.sync_frozen_track(track);
                        self.history.commit("Freeze track", before);
                        self.status = format!(
                            "Froze track {} to {} (clip {id}); Ctrl+Z restores the unfrozen track",
                            track + 1,
                            path.file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("wav")
                        );
                    }
                    Err(error) => self.status = format!("Freeze failed: {error}"),
                }
            }
            Err(error) => self.status = format!("Freeze failed: {error}"),
        }
    }

    /// Reload the live timeline after a freeze flattened one track.
    fn sync_frozen_track(&mut self, track: u32) {
        let bank = self.project.bank().clone();
        let arrangement = self.project.arrangement().clone();
        let specs = self.project.audio_clip_specs();
        let strip = self.project.tracks().get(track as usize).map(|entry| {
            rustdaw_project::TrackStripSettings {
                gain_db: entry.gain_db,
                pan: entry.pan,
                mute: entry.mute,
                solo: entry.solo,
            }
        });
        let track_id = self
            .project
            .tracks()
            .get(track as usize)
            .map(|entry| entry.id);
        let sends: [f32; 5] = self
            .project
            .mixer_mut()
            .channels
            .iter()
            .find(|channel| Some(channel.track) == track_id)
            .map(|channel| channel.sends)
            .unwrap_or([0.0; 5]);
        if let Some(window) = self.project_windows.active_mut() {
            window.set_project(self.project.clone());
            let session = window.session_mut();
            let _ = session.reload_timeline(&bank, &arrangement);
            let _ = session.replace_audio_clips(specs.clone());
            while session.remove_insert(track, 0) {}
            if let Some(strip) = strip {
                let _ = session.set_track_strip(track, strip);
            }
            for (slot, level) in sends.iter().enumerate() {
                let _ = session.set_send_level(track, slot, *level);
            }
        }
        if let Some(audio) = &self.audio {
            let _ = audio.reload_timeline(&bank, &arrangement);
            let _ = audio.replace_audio_clips(specs);
            audio.clear_inserts(track);
            if let Some(strip) = strip {
                let _ = audio.set_track_strip(track, strip);
            }
            for (slot, level) in sends.iter().enumerate() {
                let _ = audio.set_send_level(track, slot, *level);
            }
        }
    }

    fn render_frozen_track(&self, track: u32) -> Result<std::path::PathBuf, String> {
        let mut project = self.project.clone();
        for (index, entry) in project.tracks_mut().iter_mut().enumerate() {
            entry.mute = index as u32 != track;
        }
        // Freeze bakes the track strip and inserts, not the master bus, so
        // playback of the frozen clip goes through the master exactly once.
        {
            let master = &mut project.mixer_mut().master;
            master.gain_db = 0.0;
            master.limiter_enabled = false;
        }
        let options = rustdaw_project::ExportOptions {
            sample_rate: self.project.sample_rate(),
            ..rustdaw_project::ExportOptions::default()
        };
        let audio = rustdaw_project::render_project(&project, options, Vec::new())
            .map_err(|error| error.to_string())?;
        let path = std::env::temp_dir().join(format!(
            "rustdaw-freeze-track{}-{}.wav",
            track + 1,
            std::process::id()
        ));
        rustdaw_project::write_wav(&path, &audio, rustdaw_project::WavDepth::Int24)
            .map_err(|error| error.to_string())?;
        let _ = project;
        Ok(path)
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
            let width = (ui.available_width() - 34.0).max(80.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.browser_search)
                    .desired_width(width)
                    .hint_text("Search sounds, plugins, presets")
                    .font(FontId::proportional(9.0)),
            );
            if fl::mini_button(ui, "x", false)
                .on_hover_text("Clear search")
                .clicked()
            {
                self.browser_search.clear();
            }
        });
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 60.0).max(80.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.folder_input)
                    .desired_width(width)
                    .font(FontId::proportional(8.0)),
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
        let visible: Vec<(usize, rustdaw_project::browser::SampleEntry)> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                browser_entry_visible(entry, self.browser_filter, &self.browser_search)
            })
            .map(|(index, entry)| (index, entry.clone()))
            .collect();
        let starred: Vec<(usize, rustdaw_project::browser::SampleEntry)> = visible
            .iter()
            .filter(|(_, entry)| self.browser_starred.contains(&entry.name))
            .cloned()
            .collect();
        let search = self.browser_search.trim().to_ascii_lowercase();
        let show_project = matches!(self.browser_tab, BrowserTab::All | BrowserTab::Project);
        let show_sounds = matches!(self.browser_tab, BrowserTab::All | BrowserTab::Sounds);
        let show_plugins = matches!(self.browser_tab, BrowserTab::All | BrowserTab::Plugins);
        let show_presets = matches!(self.browser_tab, BrowserTab::All | BrowserTab::Presets);
        let preview_height = 168.0;
        let scroll_height = (ui.available_height() - preview_height).max(120.0);
        let mut star_request: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_source("fl-browser-tree")
            .max_height(scroll_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.browser_tab == BrowserTab::Starred {
                    egui::CollapsingHeader::new(
                        egui::RichText::new(format!("Starred ({})", starred.len()))
                            .size(9.5)
                            .color(fl::WHITE),
                    )
                    .default_open(true)
                    .show(ui, |ui| {
                        if starred.is_empty() {
                            ui.label(
                                egui::RichText::new(
                                    "No starred sounds. Select a sound and press STAR.",
                                )
                                .size(8.5)
                                .color(fl::MUTED),
                            );
                        }
                        for (index, entry) in &starred {
                            self.browser_sound_row(ui, *index, entry);
                        }
                    });
                }
                if show_project && self.browser_tab != BrowserTab::Starred {
                    let project_patterns: Vec<(u32, String)> = patterns
                        .iter()
                        .filter(|(id, name)| {
                            search.is_empty()
                                || name.to_ascii_lowercase().contains(&search)
                                || id.to_string().contains(&search)
                        })
                        .cloned()
                        .collect();
                    let project_tracks: Vec<(usize, String, String)> = tracks
                        .iter()
                        .filter(|(_, name, instrument)| {
                            search.is_empty()
                                || name.to_ascii_lowercase().contains(&search)
                                || instrument.to_ascii_lowercase().contains(&search)
                        })
                        .cloned()
                        .collect();
                    egui::CollapsingHeader::new(
                        egui::RichText::new("Project").size(9.5).color(fl::WHITE),
                    )
                    .default_open(true)
                    .show(ui, |ui| {
                        for (id, name) in &project_patterns {
                            let selected = self.rack.pattern() == Some(*id);
                            if ui
                                .selectable_label(selected, format!("PAT  {id}: {name}"))
                                .clicked()
                            {
                                self.load_rack_pattern(*id);
                            }
                        }
                        for (index, name, instrument) in &project_tracks {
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
                if show_sounds && self.browser_tab != BrowserTab::Starred {
                    egui::CollapsingHeader::new(
                        egui::RichText::new(format!(
                            "Packs / Audio clips ({}/{})",
                            visible.len(),
                            entries.len()
                        ))
                        .size(9.5)
                        .color(fl::WHITE),
                    )
                    .default_open(true)
                    .show(ui, |ui| {
                        if visible.is_empty() {
                            ui.label(
                                egui::RichText::new(if entries.is_empty() {
                                    "No WAV, FLAC or MP3 files."
                                } else {
                                    "No sound matches the search or filter."
                                })
                                .size(9.0)
                                .color(fl::MUTED),
                            );
                        }
                        // Group rows by top folder under the scanned root.
                        let root = self
                            .browser
                            .folder()
                            .map_or_else(std::path::PathBuf::new, std::path::Path::to_path_buf);
                        let mut last_folder = String::new();
                        for (index, entry) in &visible {
                            let folder = entry
                                .path
                                .parent()
                                .and_then(|parent| parent.strip_prefix(&root).ok())
                                .map_or_else(
                                    || "Sounds".to_string(),
                                    |relative| {
                                        let text = relative.display().to_string();
                                        if text.is_empty() {
                                            "Sounds".to_string()
                                        } else {
                                            text
                                        }
                                    },
                                );
                            if folder != last_folder {
                                ui.label(
                                    egui::RichText::new(format!("[{}]", folder))
                                        .size(7.5)
                                        .color(fl::ORANGE_LIGHT),
                                );
                                last_folder = folder;
                            }
                            self.browser_sound_row(ui, *index, entry);
                        }
                    });
                }
                if show_presets && self.browser_tab != BrowserTab::Starred {
                    let preset_tracks: Vec<(usize, String, String)> = tracks
                        .iter()
                        .filter(|(_, name, instrument)| {
                            search.is_empty()
                                || name.to_ascii_lowercase().contains(&search)
                                || instrument.to_ascii_lowercase().contains(&search)
                        })
                        .cloned()
                        .collect();
                    egui::CollapsingHeader::new(
                        egui::RichText::new("Presets / Instruments")
                            .size(9.5)
                            .color(fl::WHITE),
                    )
                    .default_open(true)
                    .show(ui, |ui| {
                        let stock = [
                            ("3xOsc", "three_osc"),
                            ("Sytrus", "sytrus"),
                            ("FLEX", "flex"),
                            ("DirectWave", "directwave"),
                            ("FPC", "fpc"),
                            ("Slicex", "slicex"),
                        ];
                        for (name, key) in stock {
                            if !search.is_empty() && !name.to_ascii_lowercase().contains(&search) {
                                continue;
                            }
                            if ui
                                .selectable_label(false, format!("[] {name} (stock)"))
                                .on_hover_text("Load this stock generator on the selected track")
                                .clicked()
                            {
                                self.add_stock_plugin(key, true);
                            }
                        }
                        for (index, name, instrument) in &preset_tracks {
                            if ui
                                .selectable_label(false, format!("[] {name} / {instrument}"))
                                .clicked()
                            {
                                self.selected_track = *index;
                            }
                        }
                    });
                }
                if show_plugins && self.browser_tab != BrowserTab::Starred {
                    let plugin_list: Vec<(usize, rustdaw_plugins::PluginInfo)> = plugins
                        .iter()
                        .cloned()
                        .enumerate()
                        .filter(|(_, plugin)| {
                            search.is_empty() || plugin.name.to_ascii_lowercase().contains(&search)
                        })
                        .collect();
                    egui::CollapsingHeader::new(
                        egui::RichText::new(format!("Plugins ({})", plugin_list.len()))
                            .size(9.5)
                            .color(fl::WHITE),
                    )
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if fl::chip(ui, "SCAN VST3/CLAP", false).clicked() {
                                self.scan_plugins();
                            }
                            if fl::chip(ui, "PICKER", false).clicked() {
                                self.picker_target = PickerTarget::Insert;
                                self.plugin_picker_open = true;
                            }
                            if fl::chip(ui, "OPEN", false).clicked() {
                                self.tab = EditorTab::Plugins;
                            }
                        });
                        let effects = [
                            ("Gross Beat", "gross_beat"),
                            ("Soundgoodizer", "soundgoodizer"),
                            ("Maximus", "maximus"),
                            ("Parametric EQ 2", "parametric_eq2"),
                            ("Fruity Limiter", "fruity_limiter"),
                        ];
                        if search.is_empty() || "stock effects".contains(&search) {
                            ui.label(
                                egui::RichText::new(
                                    "Stock effects (click to add to the selected insert)",
                                )
                                .size(7.5)
                                .color(fl::ORANGE_LIGHT),
                            );
                            for (name, key) in effects {
                                if ui.selectable_label(false, format!("FX  {name}")).clicked() {
                                    self.add_stock_plugin(key, false);
                                }
                            }
                        }
                        if plugin_list.is_empty() {
                            ui.label(
                                egui::RichText::new("None scanned yet.")
                                    .size(9.0)
                                    .color(fl::MUTED),
                            );
                        }
                        for (index, plugin) in plugin_list {
                            let label = format!("FX  {}  {:?}", plugin.name, plugin.kind);
                            if ui.selectable_label(false, label).clicked() {
                                self.load_plugin(index);
                            }
                        }
                    });
                }
                let _ = &mut star_request;
            });
        fl::separator(ui);
        ui.label(
            egui::RichText::new(format!("PREVIEW   {} SOUNDS", visible.len()))
                .size(8.0)
                .color(fl::MUTED),
        );
        let selected_entry = self
            .selected_sample
            .and_then(|index| entries.get(index).cloned());
        let (wave_rect, wave_response) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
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
        if wave_response.clicked() {
            if let Some(index) = self.selected_sample {
                self.audition(index);
            }
        }
        ui.horizontal(|ui| {
            let selected = self.selected_sample;
            if fl::chip(ui, "PLAY", selected.is_some())
                .on_hover_text("Preview the selected sound")
                .clicked()
            {
                if let Some(index) = selected {
                    self.refresh_browser_waveform(index);
                    self.audition(index);
                }
            }
            if fl::chip(ui, "STOP", false).clicked() {
                self.stop_preview();
            }
            if let Some(entry) = &selected_entry {
                let starred = self.browser_starred.contains(&entry.name);
                if fl::chip(ui, "STAR", starred)
                    .on_hover_text("Toggle this sound in the STARRED tab")
                    .clicked()
                {
                    if starred {
                        self.browser_starred.retain(|name| name != &entry.name);
                    } else {
                        self.browser_starred.push(entry.name.clone());
                    }
                }
            }
            if fl::chip(ui, "TO PLAYLIST", selected.is_some())
                .on_hover_text("Place the selected sound on the selected track at the playhead")
                .clicked()
            {
                if let Some(index) = selected {
                    let tick = self.active_position().max(0);
                    self.add_sample_to_timeline(index, tick);
                }
            }
        });
        ui.label(
            egui::RichText::new(&self.browser_status)
                .size(7.5)
                .color(fl::MUTED),
        );
    }

    /// One sound row in the FL browser tree: click previews, double-click places,
    /// drag starts a browser-to-playlist drop.
    fn browser_sound_row(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        entry: &rustdaw_project::browser::SampleEntry,
    ) {
        let is_starred = self.browser_starred.contains(&entry.name);
        let (row, row_response) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), 18.0),
            Sense::click_and_drag(),
        );
        let selected = self.selected_sample == Some(index);
        let dragging = self.sample_drag == Some(index);
        let painter = ui.painter();
        painter.rect_filled(
            row,
            1.0,
            if selected || dragging {
                fl::ORANGE_DARK
            } else if row_response.hovered() {
                fl::ROW
            } else {
                fl::BROWSER_BG
            },
        );
        painter.text(
            Pos2::new(row.left() + 4.0, row.center().y),
            Align2::LEFT_CENTER,
            format!("{} {}", if is_starred { "*" } else { "~" }, entry.stem()),
            FontId::proportional(8.5),
            if selected { fl::WHITE } else { fl::TEXT },
        );
        painter.text(
            Pos2::new(row.right() - 3.0, row.center().y),
            Align2::RIGHT_CENTER,
            entry.extension.to_ascii_uppercase(),
            FontId::proportional(6.5),
            fl::MUTED,
        );
        if row_response.clicked() {
            self.selected_sample = Some(index);
            self.refresh_browser_waveform(index);
            self.audition(index);
        }
        if row_response.double_clicked() {
            let tick = self.active_position().max(0);
            self.add_sample_to_timeline(index, tick);
        }
        if row_response.drag_started() {
            self.selected_sample = Some(index);
            self.sample_drag = Some(index);
            self.refresh_browser_waveform(index);
            self.browser_status = format!("Dragging {} - drop it on a playlist lane", entry.name);
        }
        let _ = row_response.on_hover_text(format!(
            "{}\nClick previews, double-click places on the playlist, drag to a lane",
            entry.path.display()
        ));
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
        let slot = (0..10_u8)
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

    /// Painted FL mixer: wide master strip, 125 insert strips, 10 slots each.
    fn mixer_view(&mut self, ui: &mut egui::Ui) {
        const INSERT_COUNT: usize = 125;
        const INSERT_SLOTS: usize = 10;
        const STRIP_WIDTH: f32 = 72.0;
        const SLOT_HEIGHT: f32 = 13.0;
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
        let current_name = tracks
            .get(self.selected_track)
            .map_or_else(|| "Master".to_string(), |row| row.2.clone());
        fl::header_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("MIXER")
                        .size(10.0)
                        .strong()
                        .color(fl::WHITE),
                );
                ui.label(egui::RichText::new("CURRENT").size(7.5).color(fl::MUTED));
                ui.label(
                    egui::RichText::new(current_name)
                        .size(8.5)
                        .color(fl::ORANGE_LIGHT),
                );
                ui.label(
                    egui::RichText::new(format!("{}/125", self.selected_track + 1))
                        .size(8.0)
                        .color(fl::MUTED),
                )
                .on_hover_text("Current insert track");
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    for (label, dock, tip) in [
                        ("x", None, "Close mixer"),
                        ("D", Some(PanelDock::Floating), "Detach mixer window"),
                        ("R", Some(PanelDock::Right), "Dock mixer right"),
                        ("L", Some(PanelDock::Left), "Dock mixer left"),
                        ("B", Some(PanelDock::Bottom), "Dock mixer bottom"),
                    ] {
                        let active =
                            dock.is_some_and(|dock| self.show_mixer && self.mixer_dock == dock);
                        if fl::mini_button(ui, label, active)
                            .on_hover_text(tip)
                            .clicked()
                        {
                            match dock {
                                Some(dock) => {
                                    self.mixer_dock = dock;
                                    self.show_mixer = true;
                                    if self.tab == EditorTab::Mixer {
                                        self.tab = EditorTab::Playlist;
                                    }
                                    self.save_settings();
                                    self.status = format!("Mixer: {tip}");
                                }
                                None => {
                                    self.show_mixer = false;
                                    if self.tab == EditorTab::Mixer {
                                        self.tab = EditorTab::Playlist;
                                    }
                                }
                            }
                        }
                    }
                    ui.label(
                        egui::RichText::new("125 INSERTS   10 SLOTS   SENDS A1-A5")
                            .size(7.0)
                            .color(fl::MUTED),
                    );
                });
            });
        });
        let free_height = ui.available_height();
        let fader_height = (free_height - 236.0).clamp(34.0, 118.0);
        let inserts_height = (free_height - fader_height - 122.0).clamp(40.0, 142.0);
        egui::ScrollArea::horizontal()
            .id_source("fl-mixer-strips")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    // Wide master strip on the left.
                    ui.vertical(|ui| {
                        ui.set_width(124.0);
                        let (header, _) =
                            ui.allocate_exact_size(Vec2::new(124.0, 17.0), Sense::hover());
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
                        ui.label(
                            egui::RichText::new("Master bus   CURRENT")
                                .size(7.0)
                                .color(fl::ORANGE_LIGHT),
                        );
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let mut gain = master.gain_db;
                            let response = fl::fader(ui, &mut gain, fader_height);
                            if response.drag_started() {
                                self.commit("Master gain");
                            }
                            if response.changed() {
                                self.set_master_gain(gain);
                            }
                            response.context_menu(|ui| {
                                if ui.button("Create automation clip").clicked() {
                                    let value = ((f64::from(gain) + 96.0) / 108.0).clamp(0.0, 1.0);
                                    self.create_automation_clip("Master Volume", 2, value);
                                    ui.close_menu();
                                }
                            });
                            fl::meter(ui, self.master_peak, self.master_rms, fader_height);
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new("LIMITER").size(6.5).color(fl::MUTED));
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
                                response.context_menu(|ui| {
                                    if ui.button("Create automation clip").clicked() {
                                        let value = (f64::from(ceiling) + 30.0) / 30.0;
                                        self.create_automation_clip(
                                            "Master Limiter Ceiling",
                                            1,
                                            value,
                                        );
                                        ui.close_menu();
                                    }
                                });
                                ui.label(
                                    egui::RichText::new(format!("{:.1} dB", master.gain_db))
                                        .size(6.5)
                                        .color(fl::TEXT),
                                );
                            });
                        });
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{} ACTIVE TRACKS", tracks.len()))
                                    .size(6.5)
                                    .color(fl::MUTED),
                            );
                            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(
                                    egui::RichText::new("A1-A5 RETURNS")
                                        .size(6.0)
                                        .color(fl::MUTED),
                                );
                            });
                        });
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for bus in 0..5 {
                                ui.label(
                                    egui::RichText::new(format!("A{}", bus + 1))
                                        .size(6.5)
                                        .color(fl::MUTED),
                                );
                            }
                        });
                    });
                    ui.separator();
                    // Insert strips 1..=125.
                    for index in 0..INSERT_COUNT {
                        let real = tracks.get(index).cloned();
                        let is_selected = self.selected_track == index;
                        let strip_color = {
                            let slot = self.track_colors.get(index).copied().unwrap_or(0) as usize;
                            fl::CLIP_COLORS[slot % fl::CLIP_COLORS.len()]
                        };
                        let Some((_, track_id, name, instrument, gain_db, pan, mute, solo)) = real
                        else {
                            // Empty insert placeholder shown to reach 125 strips.
                            ui.vertical(|ui| {
                                ui.set_width(STRIP_WIDTH);
                                let (header, _) = ui.allocate_exact_size(
                                    Vec2::new(STRIP_WIDTH, 17.0),
                                    Sense::hover(),
                                );
                                let painter = ui.painter();
                                painter.rect_filled(header, 1.0, fl::DEEP);
                                painter.rect_stroke(header, 1.0, Stroke::new(1.0_f32, fl::BORDER));
                                painter.text(
                                    Pos2::new(header.left() + 4.0, header.center().y),
                                    Align2::LEFT_CENTER,
                                    format!("{:03}", index + 1),
                                    FontId::monospace(8.0),
                                    fl::GROOVE,
                                );
                                let (body, _) = ui.allocate_exact_size(
                                    Vec2::new(STRIP_WIDTH, fader_height + inserts_height + 86.0),
                                    Sense::hover(),
                                );
                                let painter = ui.painter();
                                painter.rect_filled(body, 1.0, fl::DEEP.gamma_multiply(0.7));
                                painter.rect_stroke(body, 1.0, Stroke::new(1.0_f32, fl::BORDER));
                                for slot in 0..INSERT_SLOTS {
                                    let y = body.top() + 4.0 + slot as f32 * SLOT_HEIGHT;
                                    let box_rect = Rect::from_min_size(
                                        Pos2::new(body.left() + 4.0, y),
                                        Vec2::new(STRIP_WIDTH - 8.0, SLOT_HEIGHT - 1.5),
                                    );
                                    painter.rect_filled(box_rect, 1.0, fl::BG);
                                    painter.text(
                                        Pos2::new(box_rect.left() + 2.0, box_rect.center().y),
                                        Align2::LEFT_CENTER,
                                        format!("{}", slot + 1),
                                        FontId::monospace(6.0),
                                        fl::GROOVE,
                                    );
                                }
                            });
                            continue;
                        };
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
                        let mut slots: [Option<(String, u64)>; INSERT_SLOTS] = Default::default();
                        for plugin in self
                            .project
                            .plugins()
                            .iter()
                            .filter(|plugin| plugin.track == Some(track_id))
                        {
                            if let Some(slot) = plugin.insert {
                                if let Some(entry) = slots.get_mut(usize::from(slot)) {
                                    *entry = Some((plugin.name.clone(), plugin.id));
                                }
                            }
                        }
                        let mut stereo = self.mixer_stereo.get(index).copied().unwrap_or(0.0);
                        let mut rename_now = false;
                        let mut remove_plugin: Option<(u64, u8)> = None;
                        ui.vertical(|ui| {
                            ui.set_width(STRIP_WIDTH);
                            let (header, header_response) = ui
                                .allocate_exact_size(Vec2::new(STRIP_WIDTH, 17.0), Sense::click());
                            let painter = ui.painter();
                            painter.rect_filled(
                                header,
                                1.0,
                                if is_selected {
                                    fl::ORANGE
                                } else {
                                    Color32::from_rgb(0x26, 0x26, 0x26)
                                },
                            );
                            painter.rect_stroke(header, 1.0, Stroke::new(1.0_f32, fl::BORDER));
                            painter.rect_filled(
                                Rect::from_min_size(
                                    Pos2::new(header.left() + 3.0, header.center().y - 2.0),
                                    Vec2::new(4.0, 4.0),
                                ),
                                1.0,
                                strip_color,
                            );
                            painter.text(
                                Pos2::new(header.left() + 10.0, header.center().y),
                                Align2::LEFT_CENTER,
                                format!("{}", index + 1),
                                FontId::monospace(9.0),
                                if is_selected {
                                    Color32::BLACK
                                } else {
                                    fl::ORANGE_LIGHT
                                },
                            );
                            painter.text(
                                Pos2::new(header.right() - 3.0, header.center().y),
                                Align2::RIGHT_CENTER,
                                &instrument,
                                FontId::proportional(6.0),
                                if is_selected {
                                    Color32::BLACK
                                } else {
                                    fl::MUTED
                                },
                            );
                            if header_response.clicked() {
                                self.selected_track = index;
                            }
                            header_response.context_menu(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("Insert {}", index + 1))
                                        .size(8.5)
                                        .color(fl::ORANGE),
                                );
                                if ui.button("Rename...").clicked() {
                                    rename_now = true;
                                    ui.close_menu();
                                }
                                ui.menu_button("Color", |ui| {
                                    for (color_index, color) in
                                        fl::CLIP_COLORS.iter().enumerate().take(12)
                                    {
                                        let selected = self.track_colors.get(index).copied()
                                            == Some(color_index as u8);
                                        let label = if selected {
                                            format!("> {}", color_index + 1)
                                        } else {
                                            format!("  {}", color_index + 1)
                                        };
                                        let text = egui::RichText::new(label).color(*color);
                                        if ui.button(text).clicked() {
                                            self.commit("Mixer color");
                                            if let Some(slot) = self.track_colors.get_mut(index) {
                                                *slot = color_index as u8;
                                            }
                                            ui.close_menu();
                                        }
                                    }
                                });
                                if ui.button("Link to channel...").clicked() {
                                    self.status = format!(
                                        "Insert {} linked to {}",
                                        index + 1,
                                        self.rack
                                            .channels()
                                            .get(index)
                                            .map_or("no channel", |row| row.name.as_str())
                                    );
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.button("Move left").clicked() {
                                    if self.selected_track == index && index > 0 {
                                        self.selected_track = index - 1;
                                    }
                                    ui.close_menu();
                                }
                                if ui.button("Move right").clicked() {
                                    if self.selected_track == index && index + 1 < tracks.len() {
                                        self.selected_track = index + 1;
                                    }
                                    ui.close_menu();
                                }
                                ui.menu_button("Mixer dock", |ui| {
                                    for (label, dock) in [
                                        ("Bottom", PanelDock::Bottom),
                                        ("Left", PanelDock::Left),
                                        ("Right", PanelDock::Right),
                                        ("Detach", PanelDock::Floating),
                                    ] {
                                        if ui.button(label).clicked() {
                                            self.mixer_dock = dock;
                                            self.show_mixer = true;
                                            if self.tab == EditorTab::Mixer {
                                                self.tab = EditorTab::Playlist;
                                            }
                                            self.save_settings();
                                            ui.close_menu();
                                        }
                                    }
                                });
                            });
                            if self.mixer_rename.as_ref().is_some_and(|(i, _)| *i == index) {
                                if let Some((_, draft)) = self.mixer_rename.as_mut() {
                                    let edit = ui.add(
                                        egui::TextEdit::singleline(draft)
                                            .desired_width(STRIP_WIDTH - 4.0)
                                            .font(FontId::proportional(8.0)),
                                    );
                                    edit.request_focus();
                                    if ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                                        let new_name = draft.trim().to_string();
                                        if !new_name.is_empty() {
                                            self.commit("Rename track");
                                            if let Some(track) = self.project.track_mut(index) {
                                                track.name = new_name;
                                            }
                                        }
                                        self.mixer_rename = None;
                                    }
                                }
                            } else {
                                let response = ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&name)
                                            .size(7.0)
                                            .color(if is_selected { fl::WHITE } else { fl::TEXT }),
                                    )
                                    .sense(Sense::click()),
                                );
                                if response.clicked() {
                                    self.selected_track = index;
                                }
                                if response.double_clicked() {
                                    self.mixer_rename = Some((index, name.clone()));
                                }
                                response.on_hover_text(
                                    "Double-click to rename, right-click for the track menu",
                                );
                            }
                            // Pan knob above the fader, FL style.
                            let mut pan_value = f32::from(pan);
                            let response = ui.allocate_ui_with_layout(
                                Vec2::new(STRIP_WIDTH, 32.0),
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
                            response.context_menu(|ui| {
                                if ui.button("Create automation clip").clicked() {
                                    let value = (f64::from(pan_value) + 64.0) / 128.0;
                                    self.create_automation_clip(
                                        &format!("Insert {} Pan", index + 1),
                                        100 + index as u32,
                                        value,
                                    );
                                    ui.close_menu();
                                }
                            });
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
                                fader.context_menu(|ui| {
                                    if ui.button("Create automation clip").clicked() {
                                        let value =
                                            ((f64::from(gain) + 96.0) / 108.0).clamp(0.0, 1.0);
                                        self.create_automation_clip(
                                            &format!("Insert {} Volume", index + 1),
                                            200 + index as u32,
                                            value,
                                        );
                                        ui.close_menu();
                                    }
                                });
                                fl::meter(ui, peak, rms, fader_height);
                            });
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                if fl::round_toggle(ui, "M", mute, fl::YELLOW).clicked() {
                                    self.commit("Mixer mute");
                                    self.set_track_mixer(index, gain_db, pan, !mute, solo);
                                }
                                if fl::round_toggle(ui, "S", solo, fl::GREEN).clicked() {
                                    self.commit("Mixer solo");
                                    self.set_track_mixer(index, gain_db, pan, mute, !solo);
                                }
                                if fl::round_toggle(ui, "R", false, fl::RED)
                                    .on_hover_text("Arm input recording on this track")
                                    .clicked()
                                {
                                    self.selected_track = index;
                                    self.audio_dialog_arm = true;
                                    self.refresh_audio_devices();
                                    self.audio_settings_open = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                let response = rack_knob(
                                    ui,
                                    Rect::from_min_size(Pos2::ZERO, Vec2::new(26.0, 28.0)),
                                    &mut stereo,
                                    -64.0,
                                    64.0,
                                    0.0,
                                    "SEP",
                                );
                                if response.changed() {
                                    if let Some(slot) = self.mixer_stereo.get_mut(index) {
                                        *slot = stereo;
                                    }
                                    self.status = format!(
                                        "Insert {} stereo separation {:.0}",
                                        index + 1,
                                        stereo
                                    );
                                }
                                ui.menu_button(
                                    egui::RichText::new("SND").size(6.5).color(fl::ORANGE),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "SEND BUSES - INSERT {}",
                                                index + 1
                                            ))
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
                                        ui.separator();
                                        if ui.button("Route to master").clicked() {
                                            for bus in 0..5 {
                                                self.set_send(index, bus, 0.0);
                                            }
                                            self.status =
                                                format!("Insert {} routed to master", index + 1);
                                            ui.close_menu();
                                        }
                                    },
                                );
                            });
                            ui.add_space(1.0);
                            // Ten insert slots, FL style: loaded names or numbered empty slots.
                            egui::ScrollArea::vertical()
                                .id_source(("mixer-inserts", index))
                                .max_height(inserts_height)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    for (slot, loaded_slot) in slots.iter().enumerate() {
                                        let (slot_rect, slot_response) = ui.allocate_exact_size(
                                            Vec2::new(STRIP_WIDTH, SLOT_HEIGHT - 1.0),
                                            Sense::click(),
                                        );
                                        let loaded = loaded_slot.clone();
                                        let painter = ui.painter();
                                        painter.rect_filled(
                                            slot_rect,
                                            1.0,
                                            if loaded.is_some() {
                                                if slot_response.hovered() {
                                                    fl::PANEL_LIGHT
                                                } else {
                                                    fl::GROOVE
                                                }
                                            } else if slot_response.hovered() {
                                                fl::ROW
                                            } else {
                                                fl::DEEP
                                            },
                                        );
                                        painter.rect_stroke(
                                            slot_rect,
                                            1.0,
                                            Stroke::new(1.0_f32, fl::BORDER),
                                        );
                                        if let Some((plugin_name, _)) = &loaded {
                                            let short: String =
                                                plugin_name.chars().take(10).collect();
                                            painter.text(
                                                Pos2::new(
                                                    slot_rect.left() + 2.0,
                                                    slot_rect.center().y,
                                                ),
                                                Align2::LEFT_CENTER,
                                                short,
                                                FontId::proportional(6.5),
                                                fl::ORANGE_LIGHT,
                                            );
                                        } else {
                                            painter.text(
                                                Pos2::new(
                                                    slot_rect.left() + 2.0,
                                                    slot_rect.center().y,
                                                ),
                                                Align2::LEFT_CENTER,
                                                format!("{}", slot + 1),
                                                FontId::monospace(6.0),
                                                fl::GROOVE,
                                            );
                                        }
                                        if slot_response.clicked() {
                                            self.selected_track = index;
                                            if let Some((plugin_name, plugin_id)) = &loaded {
                                                let name_copy = plugin_name.clone();
                                                let slot_copy = slot as u8;
                                                let id_copy = *plugin_id;
                                                let _ = id_copy;
                                                self.open_plugin_editor(
                                                    &name_copy,
                                                    index as u32,
                                                    Some(slot_copy),
                                                );
                                            } else {
                                                self.picker_target = PickerTarget::Insert;
                                                self.plugin_picker_open = true;
                                                self.status = format!(
                                                    "Insert {} slot {}: choose an effect",
                                                    index + 1,
                                                    slot + 1
                                                );
                                            }
                                        }
                                        slot_response.context_menu(|ui| {
                                            if let Some((plugin_name, plugin_id)) = &loaded {
                                                if ui
                                                    .button(format!("Open {plugin_name}"))
                                                    .clicked()
                                                {
                                                    let name_copy = plugin_name.clone();
                                                    self.open_plugin_editor(
                                                        &name_copy,
                                                        index as u32,
                                                        Some(slot as u8),
                                                    );
                                                    ui.close_menu();
                                                }
                                                if ui.button("Remove insert").clicked() {
                                                    remove_plugin = Some((*plugin_id, slot as u8));
                                                    ui.close_menu();
                                                }
                                            } else {
                                                if ui.button("Add effect...").clicked() {
                                                    self.selected_track = index;
                                                    self.picker_target = PickerTarget::Insert;
                                                    self.plugin_picker_open = true;
                                                    ui.close_menu();
                                                }
                                            }
                                            if ui.button("Replace...").clicked() {
                                                self.selected_track = index;
                                                self.picker_target = PickerTarget::Insert;
                                                self.plugin_picker_open = true;
                                                ui.close_menu();
                                            }
                                        });
                                        let _ = slot_response.on_hover_text(format!(
                                            "Insert {} slot {}: {}",
                                            index + 1,
                                            slot + 1,
                                            loaded.as_ref().map_or(
                                                "empty - click to add an effect".to_string(),
                                                |(name, _)| name.clone()
                                            )
                                        ));
                                    }
                                });
                            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(
                                    egui::RichText::new(format!("IN {}", index + 1))
                                        .size(6.0)
                                        .color(fl::MUTED),
                                );
                            });
                        });
                        if rename_now {
                            self.mixer_rename = Some((index, name.clone()));
                        }
                        if let Some((plugin_id, insert_slot)) = remove_plugin {
                            self.commit("Remove insert");
                            self.project.remove_plugin(plugin_id);
                            if let Some(window) = self.project_windows.active_mut() {
                                window.set_project(self.project.clone());
                                window
                                    .session_mut()
                                    .remove_insert(index as u32, usize::from(insert_slot));
                            }
                            if let Some(audio) = &self.audio {
                                audio.remove_insert(index as u32, usize::from(insert_slot));
                            }
                            self.status =
                                format!("Removed insert {} slot {}", index + 1, insert_slot + 1);
                        }
                        // Signal flow arrow to the next insert.
                        ui.vertical(|ui| {
                            ui.add_space(fader_height * 0.45);
                            ui.label(egui::RichText::new(">").size(11.0).color(fl::ORANGE))
                                .on_hover_text("Signal flows to the next insert and master");
                        });
                    }
                });
            });
        self.mixer_rename_window(ui.ctx().clone());
    }

    /// Floating rename dialog used by the mixer and track headers.
    fn mixer_rename_window(&mut self, ctx: egui::Context) {
        let Some((index, mut draft)) = self.mixer_rename.clone() else {
            return;
        };
        let mut open = true;
        let mut apply = false;
        egui::Window::new("Rename track")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(&ctx, |ui| {
                ui.label(
                    egui::RichText::new(format!("Insert {}", index + 1))
                        .size(9.0)
                        .color(fl::ORANGE_LIGHT),
                );
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut draft)
                        .desired_width(190.0)
                        .hint_text("Track name"),
                );
                edit.request_focus();
                if ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    apply = true;
                }
                ui.horizontal(|ui| {
                    if ui.button("Rename").clicked() {
                        apply = true;
                    }
                    if ui.button("Cancel").clicked() {
                        self.mixer_rename = None;
                    }
                });
            });
        if apply {
            let name = draft.trim().to_string();
            if !name.is_empty() {
                self.commit("Rename track");
                if let Some(track) = self.project.track_mut(index) {
                    track.name = name.clone();
                }
                self.status = format!("Insert {} renamed to {name}", index + 1);
            }
            self.mixer_rename = None;
        } else if !open {
            self.mixer_rename = None;
        } else if self.mixer_rename.is_some() {
            self.mixer_rename = Some((index, draft));
        }
    }

    /// Draw the whole editor for one frame.
    fn show(&mut self, ctx: &egui::Context) {
        // Remember outer window bounds so the editor reopens on the same
        // monitor, including a second monitor with negative coordinates.
        let outer_rect = ctx.input(|input| input.viewport().outer_rect);
        if let Some(rect) = outer_rect {
            let position = [rect.min.x, rect.min.y];
            let size = [rect.width(), rect.height()];
            if self.settings.window_pos != Some(position) || self.settings.window_size != Some(size)
            {
                self.settings.window_pos = Some(position);
                self.settings.window_size = Some(size);
                self.window_dirty = true;
            }
        }
        let frame_start = std::time::Instant::now();
        self.apply_theme(ctx);
        self.autosave_tick();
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
        if self.tab != EditorTab::Mixer && self.show_mixer {
            let mixer_frame = egui::Frame::none()
                .fill(fl::BG)
                .inner_margin(egui::Margin::same(2.0));
            match self.mixer_dock {
                PanelDock::Bottom => {
                    egui::TopBottomPanel::bottom("fl-mixer")
                        .resizable(true)
                        .default_height(302.0)
                        .height_range(238.0..=460.0)
                        .frame(mixer_frame)
                        .show(ctx, |ui| self.mixer_view(ui));
                }
                PanelDock::Left => {
                    egui::SidePanel::left("fl-mixer-left")
                        .resizable(true)
                        .default_width(430.0)
                        .width_range(260.0..=760.0)
                        .frame(mixer_frame)
                        .show(ctx, |ui| self.mixer_view(ui));
                }
                PanelDock::Right => {
                    egui::SidePanel::right("fl-mixer-right")
                        .resizable(true)
                        .default_width(430.0)
                        .width_range(260.0..=760.0)
                        .frame(mixer_frame)
                        .show(ctx, |ui| self.mixer_view(ui));
                }
                PanelDock::Floating => {
                    egui::Window::new("Mixer")
                        .default_size([760.0, 380.0])
                        .frame(mixer_frame)
                        .show(ctx, |ui| self.mixer_view(ui));
                }
            }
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
                    self.piano_roll_lane(ui);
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
        self.project_settings_dialog(ctx);
        self.audio_settings_dialog(ctx);
        self.plugin_picker_dialog(ctx);
        self.automation_editor_dialog(ctx);
        self.edison_dialog(ctx);
        self.event_editor_dialog(ctx);
        self.stock_editor_dialog(ctx);
        self.shortcuts_dialog(ctx);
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
                    if fl::chip(ui, "EVENT EDITOR", false).clicked() {
                        self.event_editor_open = true;
                    }
                    if fl::chip(ui, "QUANTIZE", false).clicked() {
                        self.quantize_selected();
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for tool in PianoTool::ALL {
                    if fl::chip(ui, tool.label(), self.piano_tool == tool)
                        .on_hover_text(match tool {
                            PianoTool::Draw => "Draw notes: click adds, drag moves or resizes",
                            PianoTool::Paint => "Paint notes along the drag path",
                            PianoTool::Delete => "Delete notes under the pointer",
                            PianoTool::Mute => "Toggle the muted flag of notes",
                            PianoTool::Slide => "Toggle the slide flag of notes",
                            PianoTool::Select => "Select notes only",
                            PianoTool::Chord => "Stamp a major chord on click",
                        })
                        .clicked()
                    {
                        self.piano_tool = tool;
                        self.status = format!("Piano roll tool: {}", tool.label());
                    }
                }
                ui.separator();
                let snap_label = self.snap.label();
                egui::ComboBox::from_id_source("piano-snap")
                    .width(78.0)
                    .selected_text(snap_label)
                    .show_ui(ui, |ui| {
                        for snap in SnapGrid::ALL {
                            if ui
                                .selectable_label(self.snap == snap, snap.label())
                                .clicked()
                            {
                                self.snap = snap;
                            }
                        }
                    });
                ui.separator();
                if fl::chip(ui, "SCALE", self.show_scale)
                    .on_hover_text("Highlight the active scale in the grid")
                    .clicked()
                {
                    self.show_scale = !self.show_scale;
                }
                let note_names = [
                    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
                ];
                egui::ComboBox::from_id_source("scale-root")
                    .width(48.0)
                    .selected_text(note_names[usize::from(self.scale_root % 12)])
                    .show_ui(ui, |ui| {
                        for (index, name) in note_names.iter().enumerate() {
                            if ui
                                .selectable_label(self.scale_root == index as u8, *name)
                                .clicked()
                            {
                                self.scale_root = index as u8;
                            }
                        }
                    });
                if fl::chip(
                    ui,
                    if self.scale_minor { "MINOR" } else { "MAJOR" },
                    self.scale_minor,
                )
                .clicked()
                {
                    self.scale_minor = !self.scale_minor;
                }
                if fl::chip(ui, "GHOST NOTES", self.ghost_notes)
                    .on_hover_text("Show notes from the other patterns")
                    .clicked()
                {
                    self.ghost_notes = !self.ghost_notes;
                }
            });
        });
        let keyboard_width = 44.0;
        let width = ui.available_width().max(320.0);
        let height = (ui.available_height() - 118.0).clamp(120.0, 520.0);
        self.view.width = (width - keyboard_width).max(120.0);
        self.view.height = height;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let origin = Pos2::new(rect.left() + keyboard_width, rect.top());
        let grid_rect =
            Rect::from_min_size(origin, Vec2::new((width - keyboard_width).max(1.0), height));
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, fl::DEEP);

        let scroll = ui.input(|input| input.raw_scroll_delta);
        if response.hovered() && scroll != Vec2::ZERO {
            self.view
                .scroll_by((scroll.x / self.view.tick_width) as Tick, -scroll.y);
        }

        let scale_intervals: [u8; 7] = if self.scale_minor {
            [0, 2, 3, 5, 7, 8, 10]
        } else {
            [0, 2, 4, 5, 7, 9, 11]
        };
        let in_scale = |key: u8| -> bool {
            let pitch = (key + 12 - (self.scale_root % 12)) % 12;
            scale_intervals.contains(&pitch)
        };
        let row = self.view.row_height.max(1.0);
        for key in 0..KEY_ROWS {
            let y = origin.y + self.view.key_y(key as u8);
            if y + row < rect.top() || y > rect.bottom() {
                continue;
            }
            let black = rustdaw_sequencer::note::is_black_key(key as u8);
            let mut background = if black { fl::ROW } else { fl::PANEL };
            let highlight = self.show_scale && in_scale(key as u8);
            if self.show_scale {
                background = if highlight {
                    Color32::from_rgb(0x35, 0x4d, 0x42)
                } else {
                    background.gamma_multiply(0.78)
                };
            }
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(origin.x, y),
                    Vec2::new(grid_rect.width(), row - 1.0),
                ),
                0.0,
                background,
            );
            if key % 12 == 0 {
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(origin.x, y), Vec2::new(grid_rect.width(), 1.0)),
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
                    Color32::from_rgb(0x1b, 0x25, 0x2b)
                } else {
                    Color32::from_rgb(0xd6, 0xe0, 0xe4)
                },
            );
            if self.show_scale && highlight {
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(rect.left(), y), Vec2::new(4.0, row - 1.0)),
                    0.0,
                    fl::LED_GREEN,
                );
            }
            painter.rect_stroke(key_rect, 0.0, Stroke::new(1.0_f32, fl::BORDER));
            if key % 12 == 0 {
                painter.text(
                    Pos2::new(rect.left() + 6.0, y + 1.0),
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
        // Row name highlight for the row under the pointer.
        let first_tick = self.view.tick_at(0.0);
        let last_tick = self.view.tick_at(self.view.width);
        let grid = self.snap.ticks().max(1);
        let mut tick = first_tick.div_euclid(TICKS_PER_STEP) * TICKS_PER_STEP;
        while tick <= last_tick {
            if tick >= 0 {
                let x = origin.x + self.view.tick_x(tick);
                let strong = tick % (TICKS_PER_STEP * 4) == 0;
                let bar = tick % rustdaw_sequencer::BAR_TICKS == 0;
                painter.line_segment(
                    [Pos2::new(x, origin.y), Pos2::new(x, origin.y + height)],
                    Stroke::new(
                        if bar {
                            1.4_f32
                        } else if strong {
                            1.0_f32
                        } else {
                            0.5_f32
                        },
                        if strong { fl::GRID_STRONG } else { fl::GRID },
                    ),
                );
                if bar {
                    painter.text(
                        Pos2::new(x + 3.0, rect.top() + 2.0),
                        Align2::LEFT_TOP,
                        format!("{}", tick / rustdaw_sequencer::BAR_TICKS + 1),
                        FontId::monospace(8.0),
                        fl::TEXT,
                    );
                }
            }
            tick += TICKS_PER_STEP;
        }

        // Ghost notes from the other patterns.
        if self.ghost_notes {
            let current = self.pattern_id.or(self.rack.pattern());
            let ghost_color = Color32::from_rgba_unmultiplied(0xbe, 0xcd, 0xd4, 52);
            for pattern in self.project.bank().patterns() {
                if Some(pattern.id) == current {
                    continue;
                }
                for note in pattern.notes.iter() {
                    let note_rect = self.view.note_rect(note);
                    let screen = Rect::from_min_size(
                        Pos2::new(origin.x + note_rect.x, origin.y + note_rect.y),
                        Vec2::new(note_rect.width.max(2.0), note_rect.height),
                    );
                    if screen.intersects(grid_rect) {
                        painter.rect_filled(screen, 2.0, ghost_color);
                        painter.rect_stroke(screen, 2.0, Stroke::new(1.0_f32, ghost_color));
                    }
                }
            }
        }

        let selection = self.editor.selection().clone();
        let notes: Vec<Note> = self.editor.notes().iter().cloned().collect();
        let mut screens: Vec<(usize, Rect, Note)> = Vec::with_capacity(notes.len());
        for (index, note) in notes.iter().enumerate() {
            let note_rect = self.view.note_rect(note);
            let screen = Rect::from_min_size(
                Pos2::new(origin.x + note_rect.x, origin.y + note_rect.y),
                Vec2::new(note_rect.width.max(3.0), note_rect.height),
            );
            if !screen.intersects(grid_rect) {
                continue;
            }
            let selected = selection.contains(&index);
            let channel = note
                .track
                .map_or(self.selected_track, |track| track as usize);
            let base = fl::CLIP_COLORS[channel % fl::CLIP_COLORS.len()];
            let brightness = 0.55 + 0.45 * f32::from(note.velocity) / 127.0;
            let mut fill = base.gamma_multiply(brightness);
            if note.muted {
                fill = Color32::from_rgb(0x55, 0x5e, 0x63);
            }
            if selected {
                fill = fl::ORANGE_LIGHT;
            }
            painter.rect_filled(screen, 2.0, fill);
            painter.rect_stroke(
                screen,
                2.0,
                Stroke::new(
                    if selected { 1.6_f32 } else { 1.0_f32 },
                    if selected { fl::WHITE } else { fl::DEEP },
                ),
            );
            if note.slide {
                painter.line_segment(
                    [
                        Pos2::new(screen.right() - 2.0, screen.center().y),
                        Pos2::new(screen.right() + 8.0, screen.center().y),
                    ],
                    Stroke::new(1.6_f32, fl::ORANGE),
                );
            }
            if note.muted {
                painter.line_segment(
                    [screen.left_bottom(), screen.right_top()],
                    Stroke::new(1.0_f32, fl::RED),
                );
            } else if screen.width() > 30.0 {
                painter.text(
                    Pos2::new(screen.left() + 3.0, screen.center().y),
                    Align2::LEFT_CENTER,
                    rustdaw_sequencer::note::note_name(note.key),
                    FontId::monospace(7.5),
                    Color32::from_rgba_unmultiplied(0, 0, 0, 150),
                );
            }
            screens.push((index, screen, note.clone()));
        }
        let _ = grid;

        // Right click: note properties dialog (FL note properties).
        if response.secondary_clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                let local = pointer - origin;
                if local.x >= 0.0 {
                    if let Some(index) = self.editor.hit_test(&self.view, local.x, local.y) {
                        self.select_note(index);
                        self.note_props = Some(index);
                        self.status = format!("Note properties for note {}", index + 1);
                    }
                }
            }
        }
        let delete_hit = |this: &mut Self, pointer: Pos2| {
            let local = pointer - origin;
            if local.x < 0.0 {
                return;
            }
            if let Some(index) = this.editor.hit_test(&this.view, local.x, local.y) {
                this.select_note(index);
                this.commit("Delete note");
                let removed = this.editor.delete_selected();
                this.sync_editor_to_pattern();
                this.refresh_velocity();
                this.status = format!("Deleted {removed} note(s)");
            }
        };
        match self.piano_tool {
            PianoTool::Delete => {
                if response.clicked() || response.dragged() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        delete_hit(self, pointer);
                    }
                }
            }
            PianoTool::Mute => {
                if response.clicked() || response.dragged() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        let local = pointer - origin;
                        if local.x >= 0.0 {
                            if let Some(index) = self.editor.hit_test(&self.view, local.x, local.y)
                            {
                                self.commit("Mute note");
                                if let Some(note) = self.editor.notes_mut().get_mut(index) {
                                    note.muted = !note.muted;
                                    let muted = note.muted;
                                    self.status = format!(
                                        "Note {} {}",
                                        index + 1,
                                        if muted { "muted" } else { "unmuted" }
                                    );
                                }
                                self.sync_editor_to_pattern();
                                self.refresh_velocity();
                            }
                        }
                    }
                }
            }
            PianoTool::Slide => {
                if response.clicked() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        let local = pointer - origin;
                        if local.x >= 0.0 {
                            if let Some(index) = self.editor.hit_test(&self.view, local.x, local.y)
                            {
                                self.commit("Slide note");
                                if let Some(note) = self.editor.notes_mut().get_mut(index) {
                                    note.slide = !note.slide;
                                    let slide = note.slide;
                                    self.status = format!(
                                        "Note {} slide {}",
                                        index + 1,
                                        if slide { "on" } else { "off" }
                                    );
                                }
                                self.sync_editor_to_pattern();
                            }
                        }
                    }
                }
            }
            PianoTool::Select => {
                if response.clicked() || response.dragged() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        let local = pointer - origin;
                        if local.x >= 0.0 {
                            if let Some(index) = self.editor.hit_test(&self.view, local.x, local.y)
                            {
                                self.select_note(index);
                                self.status = format!("Selected note {}", index + 1);
                            } else {
                                self.editor.clear_selection();
                            }
                        }
                    }
                }
            }
            PianoTool::Paint => {
                if response.clicked() || response.dragged() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        let local = pointer - origin;
                        if local.x >= 0.0
                            && self.editor.hit_test(&self.view, local.x, local.y).is_none()
                        {
                            if let Some(key) = self.view.key_at(local.y) {
                                let tick = self.view.tick_at(local.x);
                                self.add_note_at(tick, key);
                            }
                        }
                    }
                }
            }
            PianoTool::Chord => {
                if response.clicked() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        let local = pointer - origin;
                        if local.x >= 0.0 {
                            if let Some(key) = self.view.key_at(local.y) {
                                let tick = self.view.tick_at(local.x);
                                self.stamp_chord(tick, key);
                            }
                        }
                    }
                }
            }
            PianoTool::Draw => {
                if response.double_clicked() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        let local = pointer - origin;
                        if local.x >= 0.0 {
                            if let Some(index) = self.editor.hit_test(&self.view, local.x, local.y)
                            {
                                self.select_note(index);
                                self.note_props = Some(index);
                            }
                        }
                    }
                } else if response.drag_started() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        if pointer.x >= origin.x {
                            self.begin_drag(pointer, origin);
                        }
                    }
                } else if response.drag_stopped() {
                    let pointer = ui.input(|input| input.pointer.interact_pos());
                    if pointer.is_some_and(|pointer| pointer.x >= origin.x) {
                        self.finish_drag(pointer, origin);
                    }
                } else if response.clicked() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        let local = pointer - origin;
                        if local.x >= 0.0 {
                            if let Some(index) = self.editor.hit_test(&self.view, local.x, local.y)
                            {
                                self.select_note(index);
                                self.status = format!("Selected note {}", index + 1);
                            } else if let Some(key) = self.view.key_at(local.y) {
                                let tick = self.view.tick_at(local.x);
                                self.add_note_at(tick, key);
                            }
                        }
                    }
                }
            }
        }
        let _ = screens;
        self.note_properties_dialog(ui.ctx().clone());
    }

    /// Add a major triad at a snapped tick starting on `key`.
    fn stamp_chord(&mut self, tick: Tick, key: u8) {
        let grid = self.snap.ticks().max(1);
        let tick = (tick.max(0) / grid) * grid;
        let before = self.snapshot();
        let mut added = 0;
        for interval in [0_u8, 4, 7] {
            let Some(chord_key) = key.checked_add(interval) else {
                continue;
            };
            if chord_key > 127 {
                continue;
            }
            if let Ok(note) = Note::new(chord_key, tick, grid) {
                if self.editor.add_note(note).is_ok() {
                    added += 1;
                }
            }
        }
        if added > 0 {
            self.history.commit("Stamp chord", before);
            self.sync_editor_to_pattern();
            self.refresh_velocity();
            self.status = format!(
                "Stamped {added}-note chord on {} at tick {tick}",
                rustdaw_sequencer::note::note_name(key)
            );
        }
    }

    /// Edit every field of one note from the properties dialog.
    fn note_properties_dialog(&mut self, ctx: egui::Context) {
        let Some(index) = self.note_props else {
            return;
        };
        let Some(original) = self.editor.notes().get(index).cloned() else {
            self.note_props = None;
            return;
        };
        let mut edit = original.clone();
        let mut open = true;
        let mut changed = false;
        let mut close_requested = false;
        egui::Window::new("Note properties")
            .collapsible(false)
            .resizable(false)
            .default_width(300.0)
            .open(&mut open)
            .show(&ctx, |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "NOTE {}   {}",
                        index + 1,
                        rustdaw_sequencer::note::note_name(edit.key)
                    ))
                    .size(9.0)
                    .color(fl::ORANGE_LIGHT),
                );
                let mut key = i32::from(edit.key);
                if ui
                    .add(egui::Slider::new(&mut key, 0..=127).text("Key"))
                    .changed()
                {
                    edit.key = key.clamp(0, 127) as u8;
                    changed = true;
                }
                if ui
                    .add(
                        egui::DragValue::new(&mut edit.start)
                            .speed(1.0)
                            .prefix("Start tick "),
                    )
                    .changed()
                {
                    edit.start = edit.start.max(0);
                    changed = true;
                }
                if ui
                    .add(
                        egui::DragValue::new(&mut edit.length)
                            .speed(1.0)
                            .prefix("Length ticks "),
                    )
                    .changed()
                {
                    edit.length = edit.length.max(1);
                    changed = true;
                }
                let mut velocity = i32::from(edit.velocity);
                if ui
                    .add(egui::Slider::new(&mut velocity, 1..=127).text("Velocity"))
                    .changed()
                {
                    edit.velocity = velocity.clamp(1, 127) as u8;
                    changed = true;
                }
                let mut pan = i32::from(edit.pan);
                if ui
                    .add(egui::Slider::new(&mut pan, -64..=64).text("Pan"))
                    .changed()
                {
                    edit.pan = pan.clamp(-64, 64) as i8;
                    changed = true;
                }
                if ui
                    .add(egui::Slider::new(&mut edit.pitch, -100.0..=100.0).text("Pitch (cents)"))
                    .changed()
                {
                    changed = true;
                }
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut edit.slide, "Slide").changed() {
                        changed = true;
                    }
                    if ui.checkbox(&mut edit.porta, "Portamento").changed() {
                        changed = true;
                    }
                    if ui.checkbox(&mut edit.muted, "Mute").changed() {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    for color in 0..8_u8 {
                        if fl::chip(ui, &format!("{}", color + 1), edit.color == color).clicked() {
                            edit.color = color;
                            changed = true;
                        }
                    }
                });
                if changed {
                    self.commit("Note properties");
                    let next = edit.clone();
                    if let Some(note) = self.editor.notes_mut().get_mut(index) {
                        *note = next;
                    }
                    self.sync_editor_to_pattern();
                    self.refresh_velocity();
                }
                ui.horizontal(|ui| {
                    if ui.button("Delete note").clicked() {
                        self.commit("Delete note");
                        self.select_note(index);
                        self.editor.delete_selected();
                        self.sync_editor_to_pattern();
                        self.refresh_velocity();
                        self.note_props = None;
                        close_requested = true;
                    }
                    if ui.button("Close").clicked() {
                        close_requested = true;
                    }
                });
            });
        if changed {
            self.sync_editor_to_pattern();
        }
        if close_requested || !open {
            self.note_props = None;
        }
    }

    /// FL piano roll event editor: every note as an editable row.
    fn event_editor_dialog(&mut self, ctx: &egui::Context) {
        if !self.event_editor_open {
            return;
        }
        let mut open = true;
        let mut rows: Vec<Note> = self.editor.notes().iter().cloned().collect();
        let mut changed = false;
        let mut remove: Option<usize> = None;
        egui::Window::new("Piano roll - event editor")
            .collapsible(false)
            .resizable(true)
            .default_size([520.0, 320.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("EVENTS").size(8.5).color(fl::ORANGE));
                    ui.label(
                        egui::RichText::new(format!("{} notes", rows.len()))
                            .size(8.0)
                            .color(fl::MUTED),
                    );
                });
                egui::ScrollArea::vertical()
                    .id_source("event-editor-scroll")
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for (index, note) in rows.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("{:02}", index + 1))
                                        .size(8.0)
                                        .monospace()
                                        .color(fl::MUTED),
                                );
                                ui.label(
                                    egui::RichText::new(rustdaw_sequencer::note::note_name(
                                        note.key,
                                    ))
                                    .size(8.5)
                                    .monospace()
                                    .color(fl::WHITE),
                                );
                                let mut start = note.start;
                                if ui
                                    .add(egui::DragValue::new(&mut start).speed(1.0).prefix("t"))
                                    .changed()
                                {
                                    note.start = start.max(0);
                                    changed = true;
                                }
                                let mut length = note.length;
                                if ui
                                    .add(egui::DragValue::new(&mut length).speed(1.0).prefix("l"))
                                    .changed()
                                {
                                    note.length = length.max(1);
                                    changed = true;
                                }
                                let mut velocity = i32::from(note.velocity);
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut velocity)
                                            .range(1..=127)
                                            .prefix("v"),
                                    )
                                    .changed()
                                {
                                    note.velocity = velocity.clamp(1, 127) as u8;
                                    changed = true;
                                }
                                if ui
                                    .checkbox(&mut note.slide, "S")
                                    .on_hover_text("Slide")
                                    .changed()
                                {
                                    changed = true;
                                }
                                if ui
                                    .checkbox(&mut note.muted, "M")
                                    .on_hover_text("Mute")
                                    .changed()
                                {
                                    changed = true;
                                }
                                if fl::mini_button(ui, "x", true).clicked() {
                                    remove = Some(index);
                                }
                            });
                        }
                    });
            });
        if changed {
            let before = self.snapshot();
            let mut editor = NoteEditor::new();
            for note in &rows {
                let _ = editor.add_note(note.clone());
            }
            self.editor = editor;
            self.sync_editor_to_pattern();
            self.refresh_velocity();
            self.history.commit("Event editor", before);
        }
        if let Some(index) = remove {
            self.select_note(index);
            self.commit("Event editor delete");
            self.editor.delete_selected();
            self.sync_editor_to_pattern();
            self.refresh_velocity();
        }
        if !open {
            self.event_editor_open = false;
        }
    }

    /// Bottom lane selected by the lane chips.
    fn piano_roll_lane(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for lane in LaneKind::ALL {
                if fl::chip(ui, lane.label(), self.lane_kind == lane).clicked() {
                    self.lane_kind = lane;
                }
            }
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new("LANE: CLICK/DRAG TO EDIT")
                        .size(7.0)
                        .color(fl::MUTED),
                );
            });
        });
        match self.lane_kind {
            LaneKind::Velocity => self.velocity_lane(ui),
            LaneKind::Cc => self.cc_lane(ui),
            LaneKind::Pan => self.note_lane(ui, LaneKind::Pan),
            LaneKind::Pitch => self.note_lane(ui, LaneKind::Pitch),
        }
    }

    /// Per-note pan or fine pitch lane with drag editing.
    fn note_lane(&mut self, ui: &mut egui::Ui, kind: LaneKind) {
        let width = ui.available_width().max(320.0);
        let height = 68.0;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let keyboard_width = 44.0;
        let origin = Pos2::new(rect.left() + keyboard_width, rect.top());
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, fl::DEEP);
        painter.text(
            Pos2::new(rect.left() + 4.0, rect.top() + 3.0),
            Align2::LEFT_TOP,
            kind.label(),
            FontId::monospace(8.0),
            fl::TEXT,
        );
        let center_y = rect.top() + height * 0.58;
        painter.line_segment(
            [
                Pos2::new(origin.x, center_y),
                Pos2::new(rect.right(), center_y),
            ],
            Stroke::new(1.0_f32, fl::GRID),
        );
        let half = height * 0.34;
        let notes: Vec<Note> = self.editor.notes().iter().cloned().collect();
        for note in &notes {
            let x = origin.x + self.view.tick_x(note.start);
            if x < origin.x || x > rect.right() {
                continue;
            }
            match kind {
                LaneKind::Pan => {
                    let y = center_y - f32::from(note.pan) / 64.0 * half;
                    painter.line_segment(
                        [Pos2::new(x, center_y), Pos2::new(x, y)],
                        Stroke::new(1.5_f32, fl::BLUE),
                    );
                    painter.circle_filled(Pos2::new(x, y), 2.5, fl::ORANGE_LIGHT);
                }
                LaneKind::Pitch => {
                    let y = center_y - (note.pitch / 100.0).clamp(-1.0, 1.0) * half;
                    painter.line_segment(
                        [Pos2::new(x, center_y), Pos2::new(x, y)],
                        Stroke::new(1.5_f32, fl::GREEN),
                    );
                    painter.circle_filled(Pos2::new(x, y), 2.5, fl::ORANGE_LIGHT);
                }
                _ => {}
            }
        }
        if response.drag_started() || response.clicked() {
            self.commit("Edit note lane");
        }
        if response.clicked() || response.dragged() {
            if let Some(pointer) = response.interact_pointer_pos() {
                let local = pointer - origin;
                let notes = self.editor.notes().iter().cloned().collect::<Vec<_>>();
                let mut best: Option<(usize, f32)> = None;
                for (index, note) in notes.iter().enumerate() {
                    let x = self.view.tick_x(note.start);
                    let distance = (x - local.x).abs();
                    if best.is_none_or(|(_, known)| distance < known) {
                        best = Some((index, distance));
                    }
                }
                if let Some((index, distance)) = best {
                    if distance <= 14.0 {
                        let ratio = ((center_y - pointer.y) / half).clamp(-1.0, 1.0);
                        let note = self.editor.notes().get(index).cloned();
                        if note.is_some() {
                            if kind == LaneKind::Pan {
                                let pan = (ratio * 64.0).round() as i8;
                                if let Some(target) = self.editor.notes_mut().get_mut(index) {
                                    target.pan = pan;
                                }
                                self.status = format!("Note {} pan {pan}", index + 1);
                            } else {
                                let pitch = (ratio * 100.0).round();
                                if let Some(target) = self.editor.notes_mut().get_mut(index) {
                                    target.pitch = pitch;
                                }
                                self.status = format!("Note {} pitch {pitch:.0} cents", index + 1);
                            }
                            self.sync_editor_to_pattern();
                        }
                    }
                }
            }
        }
    }

    fn velocity_lane(&mut self, ui: &mut egui::Ui) {
        self.refresh_velocity();
        let width = ui.available_width().max(320.0);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, 68.0), Sense::click_and_drag());
        let keyboard_width = 44.0;
        let origin = Pos2::new(rect.left() + keyboard_width, rect.top());
        let local_width = (width - keyboard_width).max(1.0);
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, fl::DEEP);
        let values = self.velocity.values().to_vec();
        for (index, note) in self.editor.notes().iter().enumerate() {
            let x = origin.x + self.view.tick_x(note.start);
            if x < origin.x || x > rect.right() {
                continue;
            }
            let value = values.get(index).copied().unwrap_or(note.velocity);
            let bar = 60.0 * f32::from(value) / 127.0;
            painter.rect_filled(
                Rect::from_min_max(
                    Pos2::new(x - 1.0, rect.bottom() - bar),
                    Pos2::new(x + 5.0, rect.bottom() - 1.0),
                ),
                1.0,
                fl::GREEN,
            );
        }
        painter.text(
            Pos2::new(rect.left() + 4.0, rect.top() + 3.0),
            Align2::LEFT_TOP,
            "VELOCITY",
            FontId::monospace(8.0),
            fl::TEXT,
        );
        if response.drag_started() || response.clicked() {
            self.commit("Change velocity");
        }
        if response.clicked() || response.dragged() {
            if let Some(pointer) = response.interact_pointer_pos() {
                let local = pointer - origin;
                let _ = local_width;
                self.velocity_input(Vec2::new(local.x, pointer.y - rect.top()), width, 68.0);
            }
        }
    }

    fn cc_lane(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width().max(320.0);
        let height = 72.0;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter().with_clip_rect(rect);
        let origin = Pos2::new(rect.left() + 44.0, rect.top());
        painter.rect_filled(rect, 2.0, fl::DEEP);
        let mut previous: Option<Pos2> = None;
        for (tick, value) in self.cc.points() {
            let x = origin.x + self.view.tick_x(*tick);
            let y = rect.bottom() - 8.0 - (height - 16.0) * f32::from(*value) / 127.0;
            let point = Pos2::new(x, y);
            if let Some(previous) = previous {
                painter.line_segment([previous, point], Stroke::new(1.0_f32, fl::ORANGE));
            }
            painter.circle_filled(point, 2.5, fl::ORANGE_LIGHT);
            previous = Some(point);
        }
        painter.text(
            Pos2::new(rect.left() + 4.0, rect.top() + 3.0),
            Align2::LEFT_TOP,
            format!("CC {}", self.cc.controller()),
            FontId::monospace(8.0),
            fl::TEXT,
        );
        if response.drag_started() || response.clicked() {
            self.commit("Add CC point");
        }
        if response.clicked() || response.dragged() {
            if let Some(pointer) = response.interact_pointer_pos() {
                self.cc_input(
                    Vec2::new(pointer.x - origin.x, pointer.y - rect.top()),
                    width,
                    height,
                );
            }
        }
    }

    fn load_rack_pattern(&mut self, pattern: u32) {
        let Some(loaded) = self.project.bank().get(pattern).cloned() else {
            self.status = format!("Pattern {pattern} is missing");
            return;
        };
        let steps = (loaded.length / TICKS_PER_STEP).max(1) as usize;
        self.rack.load_pattern(&loaded);
        self.rack_step_velocity = vec![vec![100; steps.clamp(1, 64)]; self.rack.len()];
        for (channel, row) in self.rack.channels().iter().enumerate() {
            for note in loaded.notes.iter() {
                if note.track == Some(row.track) {
                    let step = (note.start / TICKS_PER_STEP as Tick).max(0) as usize;
                    if let Some(slot) = self
                        .rack_step_velocity
                        .get_mut(channel)
                        .and_then(|values| values.get_mut(step))
                    {
                        *slot = note.velocity.max(1);
                    }
                }
            }
        }
        self.ensure_rack_state();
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
                    // Keep the per-step velocity graph when writing the grid.
                    let velocities = self.rack_step_velocity.clone();
                    let tracks = self
                        .rack
                        .channels()
                        .iter()
                        .map(|row| row.track)
                        .collect::<Vec<_>>();
                    if let Some(pattern) = self.project.bank_mut().get_mut(id) {
                        let mut notes: Vec<Note> = pattern.notes.iter().cloned().collect();
                        for note in &mut notes {
                            let step = (note.start / TICKS_PER_STEP as Tick).max(0) as usize;
                            if let Some(track) = note.track {
                                for (channel, row_track) in tracks.iter().enumerate() {
                                    if *row_track == track {
                                        if let Some(value) =
                                            velocities.get(channel).and_then(|row| row.get(step))
                                        {
                                            note.velocity = *value;
                                        }
                                    }
                                }
                            }
                        }
                        pattern.notes = rustdaw_sequencer::note::NoteSet::from_notes(notes);
                    }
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
        self.ensure_rack_state();
        fl::panel_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(ui.available_height());
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Channel rack")
                        .size(11.0)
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
                    if fl::mini_button(ui, ">", false)
                        .on_hover_text("Dock the rack")
                        .clicked()
                    {
                        self.status = "Channel rack docked to the playlist".to_string();
                    }
                    ui.label(
                        egui::RichText::new("All")
                            .size(8.5)
                            .color(fl::MUTED),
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
                let response = fl::knob(ui, &mut swing, 0.0..=1.0, "SWING", 24.0, 0.0);
                if response.drag_started() {
                    self.commit("Rack swing");
                }
                if response.changed() {
                    self.rack_swing = swing;
                    let _ = self.steps.set_shuffle(swing);
                }
                let mut length = self.rack_step_length;
                let response = fl::knob(ui, &mut length, 8.0..=200.0, "LENGTH", 24.0, 50.0);
                if response.changed() {
                    self.rack_step_length = length;
                    let gate = length.clamp(1.0, 200.0).round() as u8;
                    for row in 0..self.steps.rows.len() {
                        let _ = self.steps.set_gate(row, gate);
                    }
                }
                if fl::chip(ui, "WRITE", false)
                    .on_hover_text("Write the rack steps into the selected pattern")
                    .clicked()
                {
                    self.write_rack();
                }
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!("{} CH", self.rack.len()))
                            .size(7.5)
                            .color(fl::MUTED),
                    );
                });
            });
            ui.add_space(2.0);
            let rows = self.rack.channels().to_vec();
            if rows.is_empty() {
                ui.label(
                    egui::RichText::new("No channel. Add one with + or burn a pattern.")
                        .size(9.0)
                        .color(fl::MUTED),
                );
            }
            let mut actions: Vec<RackAction> = Vec::new();
            let step_count = self.rack.step_count().max(1);
            for (channel, row) in rows.iter().enumerate() {
                let color = fl::CLIP_COLORS[channel % fl::CLIP_COLORS.len()];
                let (row_rect, row_response) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
                let painter = ui.painter();
                painter.rect_filled(
                    row_rect,
                    1.0,
                    if channel % 2 == 0 { fl::ROW } else { fl::LANE_B },
                );
                painter.rect_stroke(row_rect, 1.0, Stroke::new(1.0_f32, fl::BORDER));
                let led_center = Pos2::new(row_rect.left() + 10.0, row_rect.center().y);
                fl::led(painter, led_center, color, !row.muted);
                painter.text(
                    Pos2::new(row_rect.left() + 19.0, row_rect.top() + 4.0),
                    Align2::LEFT_TOP,
                    format!("{}", channel + 1),
                    FontId::monospace(7.5),
                    fl::MUTED,
                );
                painter.text(
                    Pos2::new(row_rect.left() + 30.0, row_rect.top() + 5.0),
                    Align2::LEFT_TOP,
                    &row.name,
                    FontId::proportional(9.5),
                    if row.muted { fl::MUTED } else { fl::WHITE },
                );
                painter.text(
                    Pos2::new(row_rect.left() + 30.0, row_rect.top() + 19.0),
                    Align2::LEFT_TOP,
                    &row.instrument,
                    FontId::proportional(7.0),
                    fl::MUTED,
                );
                let keyboard = Rect::from_min_size(
                    Pos2::new(row_rect.left() + 86.0, row_rect.center().y - 8.0),
                    Vec2::new(28.0, 16.0),
                );
                let keyboard_response = ui.interact(
                    keyboard,
                    ui.id().with(("rack-keys", channel)),
                    Sense::click(),
                );
                fl::piano_icon(painter, keyboard);
                if keyboard_response
                    .on_hover_text("Open this channel in the piano roll")
                    .clicked()
                {
                    actions.push(RackAction::OpenPiano(channel));
                }
                // Per-channel volume and pan knobs.
                let mut volume = self.rack_volume.get(channel).copied().unwrap_or(0.0);
                let volume_rect = Rect::from_min_size(
                    Pos2::new(row_rect.left() + 118.0, row_rect.top() + 2.0),
                    Vec2::new(22.0, 34.0),
                );
                let rack_volume_response =
                    rack_knob(ui, volume_rect, &mut volume, -60.0, 6.0, 0.0, "VOL");
                if rack_volume_response.changed() {
                    if let Some(slot) = self.rack_volume.get_mut(channel) {
                        *slot = volume;
                    }
                    if let Some(track) = self.project.track_mut(channel) {
                        track.gain_db = volume;
                    }
                    let settings = self
                        .project
                        .tracks()
                        .get(channel)
                        .map(|track| rustdaw_project::TrackStripSettings {
                            gain_db: track.gain_db,
                            pan: track.pan,
                            mute: track.mute,
                            solo: track.solo,
                        });
                    if let Some(settings) = settings {
                        self.set_track_mixer(
                            channel,
                            settings.gain_db,
                            settings.pan,
                            settings.mute,
                            settings.solo,
                        );
                    }
                }
                rack_volume_response.context_menu(|ui| {
                    if ui.button("Create automation clip").clicked() {
                        let value = ((f64::from(volume) + 60.0) / 66.0).clamp(0.0, 1.0);
                        let label = format!("{} Volume", row.name);
                        self.create_automation_clip(&label, 300 + channel as u32, value);
                        ui.close_menu();
                    }
                });
                let mut pan_value = self.rack_pan.get(channel).copied().unwrap_or(0.0);
                let pan_rect = Rect::from_min_size(
                    Pos2::new(row_rect.left() + 140.0, row_rect.top() + 2.0),
                    Vec2::new(22.0, 34.0),
                );
                let rack_pan_response = rack_knob(ui, pan_rect, &mut pan_value, -64.0, 64.0, 0.0, "PAN");
                if rack_pan_response.changed() {
                    if let Some(slot) = self.rack_pan.get_mut(channel) {
                        *slot = pan_value;
                    }
                    let settings = self
                        .project
                        .tracks()
                        .get(channel)
                        .map(|track| rustdaw_project::TrackStripSettings {
                            gain_db: track.gain_db,
                            pan: pan_value.round() as i8,
                            mute: track.mute,
                            solo: track.solo,
                        });
                    if let Some(settings) = settings {
                        self.set_track_mixer(
                            channel,
                            settings.gain_db,
                            settings.pan,
                            settings.mute,
                            settings.solo,
                        );
                    }
                }
                rack_pan_response.context_menu(|ui| {
                    if ui.button("Create automation clip").clicked() {
                        let value = (f64::from(pan_value) + 64.0) / 128.0;
                        let label = format!("{} Pan", row.name);
                        self.create_automation_clip(&label, 400 + channel as u32, value);
                        ui.close_menu();
                    }
                });
                let steps_left = row_rect.left() + 168.0;
                let step_gap = 2.0;
                let step_span = (row_rect.right() - 24.0 - steps_left).max(40.0);
                let step_width = ((step_span - step_gap * (step_count as f32 - 1.0))
                    / step_count as f32)
                    .clamp(6.0, 30.0);
                let mut x = steps_left;
                for step in 0..step_count.min(row.steps.len()) {
                    let cell = Rect::from_min_size(
                        Pos2::new(x, row_rect.center().y - 8.0),
                        Vec2::new(step_width, 16.0),
                    );
                    if cell.right() <= row_rect.right() - 20.0 {
                        let id = ui.id().with(("rack-step", channel, step));
                        let response = ui.interact(cell, id, Sense::click());
                        let on = row.steps.get(step).copied().unwrap_or(false);
                        let current = step == self.steps.current % step_count;
                        let painter = ui.painter();
                        let velocity = self
                            .rack_step_velocity
                            .get(channel)
                            .and_then(|row| row.get(step))
                            .copied()
                            .unwrap_or(100);
                        let fill = if on {
                            if velocity >= 90 {
                                color
                            } else if velocity >= 60 {
                                color.gamma_multiply(0.78)
                            } else {
                                color.gamma_multiply(0.55)
                            }
                        } else if response.hovered() {
                            fl::GROOVE
                        } else {
                            fl::STEP_OFF
                        };
                        painter.rect_filled(cell, 3.0, fill);
                        painter.rect_stroke(
                            cell,
                            3.0,
                            Stroke::new(
                                1.0_f32,
                                if current { fl::WHITE } else { fl::BORDER },
                            ),
                        );
                        if response.clicked() {
                            actions.push(RackAction::Toggle(channel, step));
                        }
                        if response.secondary_clicked() {
                            actions.push(RackAction::EditStep(channel, step));
                        }
                        let _ = response.on_hover_text(format!(
                            "{} step {} - click toggles, right-click edits velocity/release/pitch",
                            row.name,
                            step + 1
                        ));
                    }
                    x += step_width + step_gap;
                }
                let mute_rect = Rect::from_min_size(
                    Pos2::new(row_rect.right() - 18.0, row_rect.center().y - 7.0),
                    Vec2::splat(14.0),
                );
                if ui
                    .interact(mute_rect, ui.id().with(("rack-mute", channel)), Sense::click())
                    .on_hover_text("Mute channel")
                    .clicked()
                {
                    actions.push(RackAction::Mute(channel));
                }
                let painter = ui.painter();
                painter.rect_filled(mute_rect, 2.0, fl::DEEP);
                painter.rect_stroke(mute_rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
                painter.text(
                    mute_rect.center(),
                    Align2::CENTER_CENTER,
                    if row.muted { "M" } else { "o" },
                    FontId::proportional(8.0),
                    if row.muted { fl::YELLOW } else { fl::MUTED },
                );
                row_response.context_menu(|ui| {
                    ui.label(egui::RichText::new(&row.name).size(9.0).color(fl::ORANGE));
                    if ui.button("Insert channel").clicked() {
                        actions.push(RackAction::Add);
                        ui.close_menu();
                    }
                    if ui.button("Clone channel").clicked() {
                        actions.push(RackAction::Clone(channel));
                        ui.close_menu();
                    }
                    if ui.button("Delete channel").clicked() {
                        actions.push(RackAction::Delete(channel));
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Move up").clicked() {
                        actions.push(RackAction::MoveUp(channel));
                        ui.close_menu();
                    }
                    if ui.button("Move down").clicked() {
                        actions.push(RackAction::MoveDown(channel));
                        ui.close_menu();
                    }
                    ui.separator();
                    ui.menu_button("Assign to mixer track", |ui| {
                        for target in 0..self.project.tracks().len().min(16) {
                            if ui
                                .button(format!("Insert {}", target + 1))
                                .clicked()
                            {
                                actions.push(RackAction::Assign(channel, target as u32));
                                ui.close_menu();
                            }
                        }
                    });
                    if ui.button("Open in piano roll").clicked() {
                        actions.push(RackAction::OpenPiano(channel));
                        ui.close_menu();
                    }
                    if ui.button("Open instrument editor").clicked() {
                        self.open_instrument_editor(&row.instrument, &row.name, channel as u32);
                        ui.close_menu();
                    }
                    if ui.button("Edit velocity graph").clicked() {
                        actions.push(RackAction::Graph(channel));
                        ui.close_menu();
                    }
                });
            }
            for action in actions {
                match action {
                    RackAction::Toggle(channel, step) => {
                        self.commit("Toggle rack step");
                        match self.rack.toggle(channel, step) {
                            Ok(value) => {
                                self.status = format!(
                                    "{} step {} is {}",
                                    self.rack
                                        .channel(channel)
                                        .map_or("Channel", |row| row.name.as_str()),
                                    step + 1,
                                    if value { "on" } else { "off" }
                                );
                            }
                            Err(error) => self.status = error.to_string(),
                        }
                    }
                    RackAction::Mute(channel) => {
                        self.commit("Mute rack channel");
                        if let Some(row) = self.rack.channel_mut(channel) {
                            row.muted = !row.muted;
                        }
                    }
                    RackAction::Add => {
                        self.commit("Add rack channel");
                        let track = self.rack.len() as u32;
                        let name = format!("Channel {}", self.rack.len() + 1);
                        match self.rack.add_channel(track, name, "sine", 60) {
                            Ok(_) => {
                                self.ensure_rack_state();
                                self.status = format!("Added channel {}", self.rack.len());
                            }
                            Err(error) => self.status = error.to_string(),
                        }
                    }
                    RackAction::Clone(channel) => {
                        self.commit("Clone rack channel");
                        if let Some(position) = self.rack.clone_channel(channel) {
                            if let Some(row) = self.rack.channel_mut(position) {
                                row.name = format!("{} copy", row.name);
                            }
                            self.ensure_rack_state();
                            self.status = format!("Cloned channel to row {}", position + 1);
                        }
                    }
                    RackAction::Delete(channel) => {
                        self.commit("Delete rack channel");
                        if let Some(removed) = self.rack.remove_channel(channel) {
                            self.ensure_rack_state();
                            self.status = format!("Deleted channel {}", removed.name);
                        }
                    }
                    RackAction::MoveUp(channel) => {
                        self.commit("Move rack channel");
                        if self.rack.move_channel(channel, channel.saturating_sub(1)) {
                            self.ensure_rack_state();
                        }
                    }
                    RackAction::MoveDown(channel) => {
                        self.commit("Move rack channel");
                        if self.rack.move_channel(channel, channel + 1) {
                            self.ensure_rack_state();
                        }
                    }
                    RackAction::Assign(channel, target) => {
                        self.commit("Assign rack channel");
                        if let Some(row) = self.rack.channel_mut(channel) {
                            row.track = target;
                            self.status =
                                format!("{} -> Insert {}", row.name, target + 1);
                        }
                    }
                    RackAction::EditStep(channel, step) => {
                        let velocity = self
                            .rack_step_velocity
                            .get(channel)
                            .and_then(|row| row.get(step))
                            .copied()
                            .unwrap_or(100);
                        self.step_edit = Some(StepEdit {
                            channel,
                            step,
                            velocity,
                            release: 100,
                            pitch: 0,
                        });
                    }
                    RackAction::OpenPiano(channel) => {
                        if let Some(row) = self.rack.channel(channel) {
                            self.selected_track = channel;
                            self.status = format!("Piano roll: {}", row.name);
                        }
                        self.tab = EditorTab::PianoRoll;
                        self.piano_tool = PianoTool::Draw;
                    }
                    RackAction::Graph(channel) => {
                        self.rack_graph_channel = channel;
                    }
                    RackAction::StepVelocity(channel, step, value) => {
                        if let Some(row) = self.rack_step_velocity.get_mut(channel) {
                            if let Some(slot) = row.get_mut(step) {
                                *slot = value.clamp(1, 127);
                            }
                        }
                        self.apply_step_velocity(channel, step);
                    }
                }
            }
            // Per-step velocity graph below the steps.
            ui.add_space(3.0);
            let graph_channel = self.rack_graph_channel.min(rows.len().saturating_sub(1));
            let graph_name = rows
                .get(graph_channel)
                .map_or("Channel".to_string(), |row| row.name.clone());
            let (graph_rect, graph_response) = ui.allocate_exact_size(
                Vec2::new(ui.available_width(), 54.0),
                Sense::click_and_drag(),
            );
            let painter = ui.painter().with_clip_rect(graph_rect);
            painter.rect_filled(graph_rect, 2.0, fl::DEEP);
            painter.rect_stroke(graph_rect, 2.0, Stroke::new(1.0_f32, fl::BORDER));
            painter.text(
                Pos2::new(graph_rect.left() + 4.0, graph_rect.top() + 2.0),
                Align2::LEFT_TOP,
                format!("VELOCITY - {graph_name}"),
                FontId::proportional(7.5),
                fl::MUTED,
            );
            let bar_top = graph_rect.top() + 13.0;
            let bar_height = graph_rect.height() - 16.0;
            let stated_steps = self
                .rack_step_velocity
                .get(graph_channel)
                .map_or(step_count, Vec::len)
                .max(1);
            let bar_width = (graph_rect.width() - 8.0) / stated_steps as f32;
            for step in 0..stated_steps {
                let value = self
                    .rack_step_velocity
                    .get(graph_channel)
                    .and_then(|row| row.get(step))
                    .copied()
                    .unwrap_or(100);
                let on = rows
                    .get(graph_channel)
                    .and_then(|row| row.steps.get(step))
                    .copied()
                    .unwrap_or(false);
                let height = bar_height * f32::from(value) / 127.0;
                let x = graph_rect.left() + 4.0 + step as f32 * bar_width;
                let bar = Rect::from_min_max(
                    Pos2::new(x + 1.0, bar_top + bar_height - height),
                    Pos2::new(x + bar_width - 1.5, bar_top + bar_height),
                );
                painter.rect_filled(
                    bar,
                    1.0,
                    if on {
                        fl::ORANGE
                    } else {
                        fl::GROOVE
                    },
                );
            }
            let graph_drag = if graph_response.drag_started() {
                self.commit("Step velocity");
                true
            } else {
                graph_response.clicked() || graph_response.dragged()
            };
            if graph_drag {
                if let Some(pointer) = graph_response.interact_pointer_pos() {
                    let step = (((pointer.x - graph_rect.left() - 4.0) / bar_width.max(1.0))
                        .floor() as isize)
                        .clamp(0, stated_steps as isize - 1) as usize;
                    let ratio = ((bar_top + bar_height - pointer.y) / bar_height).clamp(0.0, 1.0);
                    let value = (ratio * 127.0).round().clamp(1.0, 127.0) as u8;
                    if let Some(row) = self.rack_step_velocity.get_mut(graph_channel) {
                        if let Some(slot) = row.get_mut(step) {
                            *slot = value;
                        }
                    }
                    self.apply_step_velocity(graph_channel, step);
                    self.status = format!("Step {} velocity {value}", step + 1);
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
                    let name = format!("Channel {}", self.rack.len() + 1);
                    match self.rack.add_channel(track, name, "sine", 60) {
                        Ok(_) => {
                            self.ensure_rack_state();
                            self.status = format!("Added channel {}", self.rack.len());
                        }
                        Err(error) => self.status = error.to_string(),
                    }
                }
                if self.sample_drag.is_some()
                    && fl::chip(ui, "DROP SOUND TO PLAYLIST", true).clicked()
                {
                    if let Some(index) = self.sample_drag.take() {
                        let tick = self.active_position().max(0);
                        self.add_sample_to_timeline(index, tick);
                    }
                }
                ui.label(
                    egui::RichText::new(
                        "Click steps to build the pattern. Right-click a step for velocity/release/pitch. WRITE stores it.",
                    )
                    .size(7.5)
                    .color(fl::MUTED),
                );
            });
        });
        self.step_edit_window(ui.ctx().clone());
    }

    /// Paint and apply the right-click step properties popup.
    fn step_edit_window(&mut self, ctx: egui::Context) {
        let Some(mut edit) = self.step_edit else {
            return;
        };
        let mut open = true;
        let mut close = false;
        egui::Window::new("Step properties")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(&ctx, |ui| {
                let name = self
                    .rack
                    .channel(edit.channel)
                    .map_or("Channel".to_string(), |row| row.name.clone());
                ui.label(
                    egui::RichText::new(format!("{} - step {}", name, edit.step + 1))
                        .size(9.5)
                        .color(fl::ORANGE_LIGHT),
                );
                let mut velocity = f32::from(edit.velocity);
                if ui
                    .add(egui::Slider::new(&mut velocity, 1.0..=127.0).text("Velocity"))
                    .changed()
                {
                    edit.velocity = velocity.round().clamp(1.0, 127.0) as u8;
                }
                let mut release = f32::from(edit.release);
                if ui
                    .add(egui::Slider::new(&mut release, 5.0..=200.0).text("Release %"))
                    .changed()
                {
                    edit.release = release.round().clamp(5.0, 200.0) as u8;
                }
                let mut pitch = f32::from(edit.pitch);
                if ui
                    .add(egui::Slider::new(&mut pitch, -100.0..=100.0).text("Fine pitch (cents)"))
                    .changed()
                {
                    edit.pitch = pitch.round().clamp(-100.0, 100.0) as i8;
                }
                ui.horizontal(|ui| {
                    if ui.button("Apply").clicked() {
                        close = true;
                    }
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                });
            });
        self.step_edit = if open && !close { Some(edit) } else { None };
        if close {
            if let Some(row) = self.rack_step_velocity.get_mut(edit.channel) {
                if let Some(slot) = row.get_mut(edit.step) {
                    *slot = edit.velocity;
                }
            }
            self.apply_step_edit(edit);
        }
    }

    fn apply_step_velocity(&mut self, channel: usize, step: usize) {
        let Some(pattern_id) = self.pattern_id.or(self.rack.pattern()) else {
            return;
        };
        let Some(key) = self.rack.channel(channel).map(|row| row.key) else {
            return;
        };
        let velocity = self
            .rack_step_velocity
            .get(channel)
            .and_then(|row| row.get(step))
            .copied()
            .unwrap_or(100);
        let start = step as Tick * TICKS_PER_STEP as Tick;
        if let Some(pattern) = self.project.bank_mut().get_mut(pattern_id) {
            let mut notes: Vec<Note> = pattern.notes.iter().cloned().collect();
            for note in &mut notes {
                if note.key == key && note.track == Some(channel as u32) && note.start == start {
                    note.velocity = velocity;
                }
            }
            pattern.notes = rustdaw_sequencer::note::NoteSet::from_notes(notes);
            self.load_pattern_into_editor(pattern_id);
        }
    }

    fn apply_step_edit(&mut self, edit: StepEdit) {
        let Some(pattern_id) = self.pattern_id.or(self.rack.pattern()) else {
            return;
        };
        let Some(key) = self.rack.channel(edit.channel).map(|row| row.key) else {
            return;
        };
        let start = edit.step as Tick * TICKS_PER_STEP as Tick;
        let length = (TICKS_PER_STEP * i64::from(edit.release) / 100).max(1);
        let before = self.snapshot();
        if let Some(pattern) = self.project.bank_mut().get_mut(pattern_id) {
            let mut notes: Vec<Note> = pattern.notes.iter().cloned().collect();
            let mut changed = 0;
            for note in &mut notes {
                if note.key == key && note.track == Some(edit.channel as u32) && note.start == start
                {
                    note.velocity = edit.velocity;
                    note.length = length;
                    note.pitch = f32::from(edit.pitch);
                    changed += 1;
                }
            }
            if changed > 0 {
                pattern.notes = rustdaw_sequencer::note::NoteSet::from_notes(notes);
                self.history.commit("Step properties", before);
                self.load_pattern_into_editor(pattern_id);
                self.status = format!(
                    "Step {}: velocity {}, release {}%, pitch {} cents",
                    edit.step + 1,
                    edit.velocity,
                    edit.release,
                    edit.pitch
                );
            } else {
                self.status = "Step is off; turn it on before editing it".to_string();
            }
        }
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
        fl::panel_frame().show(ui, |ui| {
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
                if fl::chip(ui, "ADD MARKER", false)
                    .on_hover_text("Drop a song marker at the playhead")
                    .clicked()
                {
                    let tick = self.active_position().max(0);
                    let before = self.snapshot();
                    let name = format!("Marker {}", self.project.markers().len() + 1);
                    let marker = rustdaw_playlist::Marker::new(tick, name, 1);
                    if let Ok(marker) = marker {
                        self.project.add_marker(marker);
                        self.history.commit("Add marker", before);
                        self.status = format!("Marker at bar {}", tick / rustdaw_sequencer::BAR_TICKS + 1);
                    }
                }
                if fl::chip(ui, "ADD REGION", false)
                    .on_hover_text("Mark a four-bar song region at the playhead")
                    .clicked()
                {
                    let tick = self.active_position().max(0);
                    let before = self.snapshot();
                    let name = format!("Region {}", self.project.regions().len() + 1);
                    if let Ok(region) =
                        rustdaw_playlist::Region::new(tick, tick + 4 * rustdaw_sequencer::BAR_TICKS, name, 2)
                    {
                        self.project.add_region(region);
                        self.history.commit("Add region", before);
                        self.status = format!(
                            "Region from bar {} to bar {}",
                            tick / rustdaw_sequencer::BAR_TICKS + 1,
                            tick / rustdaw_sequencer::BAR_TICKS + 5
                        );
                    }
                }
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if fl::mini_button(ui, "-", false).clicked() && self.playlist_zoom > 1.0 {
                        self.playlist_zoom = (self.playlist_zoom / 1.5).max(1.0);
                    }
                    if fl::mini_button(ui, "+", false).clicked() && self.playlist_zoom < 8.0 {
                        self.playlist_zoom = (self.playlist_zoom * 1.5).min(8.0);
                    }
                    ui.label(
                        egui::RichText::new(format!("ZOOM {:.2}x", self.playlist_zoom))
                            .size(8.0)
                            .color(fl::MUTED),
                    );
                    ui.separator();
                    let snap_label = format!("SNAP {}", self.snap.label());
                    egui::ComboBox::from_id_source("playlist-snap")
                        .width(96.0)
                        .selected_text(snap_label)
                        .show_ui(ui, |ui| {
                            for snap in SnapGrid::ALL {
                                if ui
                                    .selectable_label(self.snap == snap, snap.label())
                                    .clicked()
                                {
                                    self.snap = snap;
                                }
                            }
                        });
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
                    let picker_width = 122.0;
                    let label_width = 112.0;
                    let ruler_height = 22.0;
                    let scroll_height = 8.0;
                    let heights: Vec<f32> = (0..tracks)
                        .map(|index| {
                            let base = self.track_heights.get(index).copied().unwrap_or(30.0);
                            let hidden = self.track_groups.iter().any(|group| {
                                group.collapsed && index > group.first && index < group.first + group.count
                            });
                            if hidden {
                                0.0
                            } else {
                                base
                            }
                        })
                        .collect();
                    let mut tops: Vec<f32> = Vec::with_capacity(tracks);
                    let mut cursor = 0.0_f32;
                    for height in &heights {
                        tops.push(cursor);
                        cursor += *height;
                    }
                    let total_tracks_height = cursor;
                    let canvas_height = (total_tracks_height + ruler_height + scroll_height + 34.0)
                        .max(page_height - 44.0);
                    let width = available.x.max(360.0);
                    let (rect, response) = ui.allocate_exact_size(
                        Vec2::new(width, canvas_height),
                        Sense::click_and_drag(),
                    );
                    let painter = ui.painter().with_clip_rect(rect);
                    painter.rect_filled(rect, 2.0, fl::DEEP);
                    let picker_left = rect.left();
                    let tracks_left = rect.left() + picker_width;
                    let lane_left = tracks_left + label_width;
                    let lane_width = (rect.width() - picker_width - label_width).max(1.0);
                    let lines_at = rect.top() + ruler_height;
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
                        .chain(
                            self.project
                                .automation_clips()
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
                    let x_of = |tick: f32| -> f32 {
                        lane_left + (tick - first_tick) / visible_ticks * lane_width
                    };
                    // ---- Picker panel on the left ----
                    let picker_rect = Rect::from_min_max(
                        Pos2::new(picker_left, rect.top()),
                        Pos2::new(tracks_left - 1.0, rect.bottom()),
                    );
                    painter.rect_filled(picker_rect, 0.0, fl::BROWSER_BG);
                    painter.line_segment(
                        [
                            Pos2::new(tracks_left, rect.top()),
                            Pos2::new(tracks_left, rect.bottom()),
                        ],
                        Stroke::new(1.0_f32, fl::BORDER),
                    );
                    painter.text(
                        Pos2::new(picker_rect.left() + 6.0, rect.top() + 5.0),
                        Align2::LEFT_TOP,
                        "PATTERNS",
                        FontId::proportional(8.0),
                        fl::ORANGE,
                    );
                    let patterns: Vec<(u32, String)> = self
                        .project
                        .bank()
                        .patterns()
                        .iter()
                        .map(|pattern| (pattern.id, pattern.name.clone()))
                        .collect();
                    let pattern_top = rect.top() + 20.0;
                    let mut picker_actions: Vec<u32> = Vec::new();
                    for (index, (id, name)) in patterns.iter().enumerate() {
                        let row = Rect::from_min_size(
                            Pos2::new(picker_rect.left() + 2.0, pattern_top + index as f32 * 20.0),
                            Vec2::new(picker_rect.width() - 4.0, 19.0),
                        );
                        let row_response =
                            ui.interact(row, ui.id().with(("pl-picker", *id)), Sense::click_and_drag());
                        let picked = self.picker_drag == Some(*id);
                        let color = fl::CLIP_COLORS[*id as usize % fl::CLIP_COLORS.len()];
                        let painter = ui.painter();
                        painter.rect_filled(
                            row,
                            2.0,
                            if picked {
                                fl::ORANGE_DARK
                            } else if row_response.hovered() {
                                fl::ROW
                            } else {
                                fl::BROWSER_BG
                            },
                        );
                        painter.rect_filled(
                            Rect::from_min_size(row.min + Vec2::new(3.0, 4.0), Vec2::new(4.0, 11.0)),
                            1.0,
                            color,
                        );
                        painter.text(
                            Pos2::new(row.left() + 11.0, row.center().y),
                            Align2::LEFT_CENTER,
                            format!("{id} {name}"),
                            FontId::proportional(8.0),
                            if picked { fl::WHITE } else { fl::TEXT },
                        );
                        if row_response.clicked() || row_response.drag_started() {
                            picker_actions.push(*id);
                        }
                        let _ = row_response.on_hover_text(
                            "Click to pick this pattern, then click or drag on a lane to place it",
                        );
                    }
                    for id in picker_actions {
                        self.picker_drag = if self.picker_drag == Some(id) {
                            None
                        } else {
                            Some(id)
                        };
                        self.status = if self.picker_drag.is_some() {
                            format!("Pattern {id} picked - click a lane to place the clip")
                        } else {
                            "Pattern picker cleared".to_string()
                        };
                    }
                    if patterns.len() > ((rect.height() - 40.0) / 20.0) as usize {
                        painter.text(
                            Pos2::new(picker_rect.left() + 6.0, rect.bottom() - 18.0),
                            Align2::LEFT_TOP,
                            "SCROLL: USE 1-9 KEYS",
                            FontId::proportional(6.5),
                            fl::MUTED,
                        );
                    }
                    let _ = x_of;
                    // ---- Ruler, regions and markers ----
                    painter.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(tracks_left, rect.top()),
                            Vec2::new(rect.width() - picker_width, ruler_height),
                        ),
                        0.0,
                        fl::HEADER,
                    );
                    painter.text(
                        Pos2::new(tracks_left + 6.0, rect.top() + 5.0),
                        Align2::LEFT_TOP,
                        "TRACKS",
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
                                if strong { fl::GRID } else { fl::GRID.gamma_multiply(0.55) },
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
                    for region in self.project.regions() {
                        let left = x_of(region.start as f32);
                        let right = x_of(region.end as f32);
                        if right < lane_left || left > rect.right() {
                            continue;
                        }
                        let color = fl::CLIP_COLORS[region.color as usize % fl::CLIP_COLORS.len()];
                        let band = Rect::from_min_max(
                            Pos2::new(left.max(lane_left), rect.top()),
                            Pos2::new(right.max(left + 2.0), rect.bottom() - scroll_height),
                        );
                        painter.rect_filled(
                            band,
                            0.0,
                            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 16),
                        );
                        painter.line_segment(
                            [
                                Pos2::new(left.max(lane_left), rect.top()),
                                Pos2::new(left.max(lane_left), rect.top() + ruler_height),
                            ],
                            Stroke::new(2.0_f32, color),
                        );
                        if right > lane_left {
                            painter.text(
                                Pos2::new(left.max(lane_left) + 3.0, rect.top() + 12.0),
                                Align2::LEFT_TOP,
                                &region.name,
                                FontId::proportional(7.0),
                                color,
                            );
                        }
                    }
                    for marker in self.project.markers() {
                        let x = x_of(marker.tick as f32);
                        if x < lane_left || x > rect.right() {
                            continue;
                        }
                        let color = fl::CLIP_COLORS[marker.color as usize % fl::CLIP_COLORS.len()];
                        painter.line_segment(
                            [
                                Pos2::new(x, rect.top() + ruler_height),
                                Pos2::new(x, rect.bottom() - scroll_height),
                            ],
                            Stroke::new(1.0_f32, color),
                        );
                        let flag = Rect::from_min_size(
                            Pos2::new(x + 1.0, rect.top() + 1.0),
                            Vec2::new(58.0, 11.0),
                        );
                        painter.rect_filled(flag, 1.0, color);
                        painter.text(
                            flag.center(),
                            Align2::CENTER_CENTER,
                            &marker.name,
                            FontId::proportional(6.5),
                            Color32::BLACK,
                        );
                    }
                    // ---- Track lanes and headers ----
                    let mut header_actions: Vec<(usize, &'static str)> = Vec::new();
                    let mut toggle_group: Option<usize> = None;
                    for (index, track) in self.project.tracks().iter().enumerate() {
                        let top = lines_at + tops[index];
                        let height = heights[index];
                        if height <= 0.0 {
                            continue;
                        }
                        let color = {
                            let slot = self.track_colors.get(index).copied().unwrap_or(0) as usize;
                            fl::CLIP_COLORS[slot % fl::CLIP_COLORS.len()]
                        };
                        let locked = self.track_locks.get(index).copied().unwrap_or(false);
                        let header = Rect::from_min_max(
                            Pos2::new(tracks_left, top),
                            Pos2::new(lane_left, top + height),
                        );
                        let header_response = ui.interact(
                            header,
                            ui.id().with(("pl-track-head", index)),
                            Sense::click(),
                        );
                        let painter = ui.painter();
                        painter.rect_filled(
                            header,
                            0.0,
                            if self.selected_track == index {
                                fl::HEADER
                            } else if index % 2 == 0 {
                                fl::PANEL
                            } else {
                                fl::BG
                            },
                        );
                        painter.rect_filled(
                            Rect::from_min_size(header.min, Vec2::new(3.0, height)),
                            0.0,
                            color,
                        );
                        let led = Pos2::new(header.left() + 11.0, header.top() + 9.0);
                        fl::led(painter, led, if locked { fl::RED } else { color }, !track.mute);
                        painter.text(
                            Pos2::new(header.left() + 18.0, top + 3.0),
                            Align2::LEFT_TOP,
                            format!("TRACK {}", index + 1),
                            FontId::proportional(6.5),
                            fl::MUTED,
                        );
                        painter.text(
                            Pos2::new(header.left() + 8.0, top + 13.0),
                            Align2::LEFT_TOP,
                            &track.name,
                            FontId::proportional(8.5),
                            if self.selected_track == index {
                                fl::WHITE
                            } else {
                                fl::TEXT
                            },
                        );
                        if locked {
                            painter.text(
                                Pos2::new(header.right() - 12.0, top + 3.0),
                                Align2::RIGHT_TOP,
                                "L",
                                FontId::proportional(7.0),
                                fl::RED,
                            );
                        }
                        let group = self
                            .track_groups
                            .iter()
                            .find(|group| group.first == index && group.count > 1);
                        if let Some(group) = group {
                            let arrow = if group.collapsed { ">" } else { "v" };
                            painter.text(
                                Pos2::new(header.right() - 5.0, top + 3.0),
                                Align2::RIGHT_TOP,
                                format!("{arrow} {}", group.name),
                                FontId::proportional(6.5),
                                fl::ORANGE_LIGHT,
                            );
                            let toggle = Rect::from_min_size(
                                Pos2::new(header.right() - 16.0, top + 1.0),
                                Vec2::new(14.0, 12.0),
                            );
                            if ui
                                .interact(
                                    toggle,
                                    ui.id().with(("pl-group-toggle", index)),
                                    Sense::click(),
                                )
                                .on_hover_text("Collapse or expand the track group")
                                .clicked()
                            {
                                toggle_group = Some(index);
                            }
                        }
                        if header_response.clicked() {
                            self.selected_track = index;
                        }
                        if header_response.double_clicked() {
                            self.mixer_rename = Some((index, track.name.clone()));
                        }
                        header_response.context_menu(|ui| {
                            ui.label(
                                egui::RichText::new(format!("Track {}", index + 1))
                                    .size(8.5)
                                    .color(fl::ORANGE),
                            );
                            if ui.button("Rename...").clicked() {
                                header_actions.push((index, "rename"));
                                ui.close_menu();
                            }
                            ui.menu_button("Color", |ui| {
                                for color_index in 0..fl::CLIP_COLORS.len() {
                                    let selected =
                                        self.track_colors.get(index).copied() == Some(color_index as u8);
                                    let label = format!(
                                        "{} {}",
                                        if selected { ">" } else { " " },
                                        color_index + 1
                                    );
                                    let text = egui::RichText::new(label)
                                        .color(fl::CLIP_COLORS[color_index]);
                                    if ui.button(text).clicked() {
                                        header_actions.push((index, match color_index {
                                            0 => "color0",
                                            1 => "color1",
                                            2 => "color2",
                                            3 => "color3",
                                            4 => "color4",
                                            5 => "color5",
                                            6 => "color6",
                                            _ => "color7",
                                        }));
                                        ui.close_menu();
                                    }
                                }
                            });
                            if ui
                                .button(if locked { "Unlock track" } else { "Lock track" })
                                .clicked()
                            {
                                header_actions.push((index, "lock"));
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui.button("Group with next track").clicked() {
                                header_actions.push((index, "group"));
                                ui.close_menu();
                            }
                            if ui.button("Ungroup").clicked() {
                                header_actions.push((index, "ungroup"));
                                ui.close_menu();
                            }
                            if fl::chip(ui, "Sizing: Small", false).clicked() {
                                header_actions.push((index, "small"));
                                ui.close_menu();
                            }
                            if fl::chip(ui, "Sizing: Normal", false).clicked() {
                                header_actions.push((index, "normal"));
                                ui.close_menu();
                            }
                            if fl::chip(ui, "Sizing: Large", false).clicked() {
                                header_actions.push((index, "large"));
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui.button("Mute track").clicked() {
                                header_actions.push((index, "mute"));
                                ui.close_menu();
                            }
                        });
                        let lane = Rect::from_min_max(
                            Pos2::new(lane_left, top),
                            Pos2::new(rect.right(), top + height),
                        );
                        painter.rect_filled(
                            lane,
                            0.0,
                            if index % 2 == 0 { fl::ROW } else { fl::LANE_B },
                        );
                        painter.line_segment(
                            [
                                Pos2::new(tracks_left, top + height),
                                Pos2::new(rect.right(), top + height),
                            ],
                            Stroke::new(1.0_f32, fl::BORDER),
                        );
                    }
                    for (index, action) in header_actions {
                        match action {
                            "rename" => {
                                if let Some(track) = self.project.tracks().get(index) {
                                    self.mixer_rename = Some((index, track.name.clone()));
                                }
                            }
                            "lock" => {
                                if let Some(lock) = self.track_locks.get_mut(index) {
                                    *lock = !*lock;
                                    self.status = format!(
                                        "Track {} {}",
                                        index + 1,
                                        if *lock { "locked" } else { "unlocked" }
                                    );
                                }
                            }
                            "group" => {
                                if let Some(group) = self
                                    .track_groups
                                    .iter_mut()
                                    .find(|group| index >= group.first && index < group.first + group.count)
                                {
                                    if group.first + group.count < tracks {
                                        group.count += 1;
                                        group.collapsed = false;
                                    }
                                } else if index + 1 < tracks {
                                    self.track_groups.push(TrackGroup {
                                        name: format!("Group {}", self.track_groups.len() + 1),
                                        first: index,
                                        count: 2,
                                        collapsed: false,
                                    });
                                }
                                self.status = format!("Track {} grouped", index + 1);
                            }
                            "ungroup" => {
                                self.track_groups
                                    .retain(|group| index < group.first || index >= group.first + group.count);
                            }
                            "small" => {
                                if let Some(height) = self.track_heights.get_mut(index) {
                                    *height = 22.0;
                                }
                            }
                            "normal" => {
                                if let Some(height) = self.track_heights.get_mut(index) {
                                    *height = 30.0;
                                }
                            }
                            "large" => {
                                if let Some(height) = self.track_heights.get_mut(index) {
                                    *height = 46.0;
                                }
                            }
                            "mute" => {
                                let gain = self.project.tracks().get(index).map_or(0.0, |t| t.gain_db);
                                let pan = self.project.tracks().get(index).map_or(0, |t| t.pan);
                                let mute = self.project.tracks().get(index).is_some_and(|t| t.mute);
                                let solo = self.project.tracks().get(index).is_some_and(|t| t.solo);
                                self.set_track_mixer(index, gain, pan, !mute, solo);
                            }
                            color_action => {
                                if let Some(color) = color_action.strip_prefix("color") {
                                    if let Ok(color) = color.parse::<u8>() {
                                        if let Some(slot) = self.track_colors.get_mut(index) {
                                            *slot = color;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if let Some(index) = toggle_group {
                        if let Some(group) = self
                            .track_groups
                            .iter_mut()
                            .find(|group| group.first == index)
                        {
                            group.collapsed = !group.collapsed;
                            self.status = format!(
                                "{} {}",
                                group.name,
                                if group.collapsed { "collapsed" } else { "expanded" }
                            );
                        }
                    }
                    let clips = self.project.arrangement().clips().to_vec();
                    // ---- Pattern clips with note previews ----
                    for clip in &clips {
                        let Some(track_index) = (clip.track as usize).checked_sub(0) else {
                            continue;
                        };
                        if track_index >= tracks || heights.get(track_index).copied().unwrap_or(0.0) <= 0.0 {
                            continue;
                        }
                        let top = lines_at + tops[track_index] + 3.0;
                        let lane_bottom = (top + heights[track_index] - 5.0).min(rect.bottom() - scroll_height);
                        let left = x_of(clip.start as f32);
                        let right = x_of(clip.end() as f32);
                        if right < lane_left || left > rect.right() {
                            continue;
                        }
                        let bar = Rect::from_min_max(
                            Pos2::new(left.max(lane_left), top),
                            Pos2::new(right.max(left + 6.0), lane_bottom),
                        );
                        let color = fl::CLIP_COLORS[clip.pattern as usize % fl::CLIP_COLORS.len()];
                        painter.rect_filled(bar, 2.0, color);
                        let editing = self.rack.pattern() == Some(clip.pattern);
                        painter.rect_stroke(
                            bar,
                            2.0,
                            Stroke::new(
                                if editing { 1.8_f32 } else { 1.0_f32 },
                                if editing { fl::ORANGE_LIGHT } else { fl::BORDER },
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
                            if preview.height() > 3.0 {
                                for note in pattern.notes.iter() {
                                    if note.muted {
                                        continue;
                                    }
                                    let relative = note.start - clip.offset;
                                    if relative < 0 || relative >= clip.length {
                                        continue;
                                    }
                                    let x = preview.left() + relative as f32 / length * preview.width();
                                    let key = (note.key.max(24) as f32 - 24.0) / 72.0;
                                    let y = preview.bottom() - key.clamp(0.0, 1.0) * preview.height();
                                    let width = (note.length as f32 / length * preview.width()).max(2.0);
                                    painter.line_segment(
                                        [
                                            Pos2::new(x, y),
                                            Pos2::new((x + width).min(preview.right()), y),
                                        ],
                                        Stroke::new(1.4_f32, fl::WHITE.gamma_multiply(0.75)),
                                    );
                                }
                            }
                        }
                        // Resize grip at the right edge.
                        painter.rect_filled(
                            Rect::from_min_size(
                                Pos2::new(bar.right() - 3.0, bar.top() + 11.0),
                                Vec2::new(3.0, (bar.height() - 12.0).max(2.0)),
                            ),
                            0.0,
                            fl::WHITE.gamma_multiply(0.55),
                        );
                    }
                    // ---- Audio clips with waveforms ----
                    for clip in self.project.audio_clips() {
                        let track_index = clip.track as usize;
                        if track_index >= tracks || heights.get(track_index).copied().unwrap_or(0.0) <= 0.0 {
                            continue;
                        }
                        let left = x_of(clip.start as f32);
                        let right = x_of(clip.end() as f32);
                        if right < lane_left || left > rect.right() {
                            continue;
                        }
                        let top = lines_at + tops[track_index] + 3.0;
                        let bar = Rect::from_min_max(
                            Pos2::new(left.max(lane_left), top),
                            Pos2::new(
                                right.max(left + 4.0),
                                (top + heights[track_index] - 5.0).min(rect.bottom() - scroll_height),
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
                        if preview.height() > 3.0 {
                            let middle = preview.center().y;
                            let columns = (preview.width() / 3.0).clamp(4.0, 64.0) as usize;
                            for column in 0..columns {
                                let frame = clip.offset_frames
                                    + column
                                        * clip
                                            .source
                                            .frames()
                                            .saturating_sub(clip.offset_frames)
                                            .max(1)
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
                    }
                    // ---- Automation clips with curves ----
                    let automations = self.project.automation_clips().to_vec();
                    for auto in &automations {
                        let track_index = self
                            .project
                            .tracks()
                            .iter()
                            .position(|track| track.id == auto.track)
                            .unwrap_or(0);
                        if track_index >= tracks || heights.get(track_index).copied().unwrap_or(0.0) <= 0.0 {
                            continue;
                        }
                        let left = x_of(auto.start as f32);
                        let right = x_of(auto.end() as f32);
                        if right < lane_left || left > rect.right() {
                            continue;
                        }
                        let top = lines_at + tops[track_index] + 3.0;
                        let bar = Rect::from_min_max(
                            Pos2::new(left.max(lane_left), top),
                            Pos2::new(
                                right.max(left + 5.0),
                                (top + heights[track_index] - 5.0).min(rect.bottom() - scroll_height),
                            ),
                        );
                        let selected = self.playlist_selected_auto == Some(auto.id);
                        painter.rect_filled(bar, 2.0, Color32::from_rgb(0x2f, 0x4d, 0x3c));
                        painter.rect_stroke(
                            bar,
                            2.0,
                            Stroke::new(
                                if selected { 1.8_f32 } else { 1.0_f32 },
                                if selected { fl::ORANGE_LIGHT } else { fl::BORDER },
                            ),
                        );
                        painter.rect_filled(
                            Rect::from_min_size(bar.min, Vec2::new(bar.width(), 10.0)),
                            2.0,
                            Color32::from_rgb(0x25, 0x3c, 0x30),
                        );
                        painter.text(
                            Pos2::new(bar.left() + 3.0, bar.top()),
                            Align2::LEFT_TOP,
                            format!("AUTO: {}", auto.target.label),
                            FontId::proportional(7.0),
                            fl::WHITE,
                        );
                        let plot = Rect::from_min_max(
                            Pos2::new(bar.left() + 1.0, bar.top() + 11.0),
                            Pos2::new(bar.right() - 1.0, bar.bottom() - 1.0),
                        );
                        if plot.height() > 3.0 && auto.length > 0 {
                            let steps = 48;
                            let mut previous: Option<Pos2> = None;
                            for step in 0..=steps {
                                let tick = auto.start + auto.length * step / steps;
                                let value = auto.value_at(tick).clamp(0.0, 1.0);
                                let x = plot.left() + plot.width() * step as f32 / steps as f32;
                                let y = plot.bottom() - value as f32 * plot.height();
                                let point = Pos2::new(x, y);
                                if let Some(previous) = previous {
                                    painter.line_segment(
                                        [previous, point],
                                        Stroke::new(1.3_f32, fl::GREEN),
                                    );
                                }
                                previous = Some(point);
                            }
                        }
                    }
                    // ---- Playhead ----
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
                    let scroll_base = self.playlist_scroll;
                    let pointer_tick = |local_x: f32| -> Tick {
                        ((local_x / lane_width) * visible_ticks) as Tick + scroll_base
                    };
                    let track_at = |y: f32| -> Option<usize> {
                        let local = y - lines_at;
                        if local < 0.0 {
                            return None;
                        }
                        tops.iter()
                            .enumerate()
                            .find(|(index, top)| {
                                heights[*index] > 0.0
                                    && local >= **top
                                    && local < **top + heights[*index]
                            })
                            .map(|(index, _)| index)
                    };
                    let snap_tick = |tick: Tick| -> Tick {
                        let grid = self.snap.ticks().max(1);
                        if self.snap == SnapGrid::Off {
                            tick.max(0)
                        } else {
                            tick.max(0) / grid * grid
                        }
                    };
                    let _ = snap_tick;
                    // Drag start: clip hit or edge for resize.
                    if response.drag_started() {
                        if let Some(pointer) = response.interact_pointer_pos() {
                            if pointer.x >= lane_left && pointer.y >= lines_at {
                                let tick = pointer_tick(pointer.x - lane_left);
                                if let Some(track) = track_at(pointer.y) {
                                    if !self.track_locks.get(track).copied().unwrap_or(false) {
                                        let edge = 6.0;
                                        let pattern_hit = clips.iter().enumerate().find(|(_, clip)| {
                                            clip.track as usize == track
                                                && tick >= clip.start
                                                && tick < clip.end()
                                        });
                                        let audio_hit = self
                                            .project
                                            .audio_clips()
                                            .iter()
                                            .find(|clip| {
                                                clip.track as usize == track
                                                    && tick >= clip.start
                                                    && tick < clip.end()
                                            })
                                            .map(|clip| clip.id);
                                        self.playlist_drag = match pattern_hit {
                                            Some((index, clip)) => {
                                                let right = x_of(clip.end() as f32);
                                                if (pointer.x - right).abs() <= edge {
                                                    Some(PlaylistDrag::ResizePattern(index))
                                                } else {
                                                    Some(PlaylistDrag::Pattern(index))
                                                }
                                            }
                                            None => audio_hit.map(PlaylistDrag::Audio),
                                        };
                                    }
                                }
                            }
                        }
                    }
                    if response.drag_stopped() {
                        let pointer = response
                            .interact_pointer_pos()
                            .or_else(|| ui.input(|input| input.pointer.interact_pos()));
                        // Browser-to-playlist drop.
                        if let (Some(sample), Some(pointer)) = (self.sample_drag, pointer) {
                            if pointer.x >= lane_left && pointer.y >= lines_at {
                                if let Some(track) = track_at(pointer.y) {
                                    self.sample_drag = None;
                                    self.selected_track = track;
                                    let tick = pointer_tick(pointer.x - lane_left);
                                    let grid = self.snap.ticks().max(1);
                                    let snapped = if self.snap == SnapGrid::Off {
                                        tick.max(0)
                                    } else {
                                        tick.max(0) / grid * grid
                                    };
                                    self.add_sample_to_timeline(sample, snapped);
                                }
                            }
                        }
                        if let (Some(drag), Some(pointer)) = (self.playlist_drag.take(), pointer) {
                            if pointer.x >= lane_left && pointer.y >= lines_at {
                                let tick = pointer_tick(pointer.x - lane_left);
                                let grid = self.snap.ticks().max(1);
                                let snapped = if self.snap == SnapGrid::Off {
                                    tick.max(0)
                                } else {
                                    tick.max(0) / grid * grid
                                };
                                match drag {
                                    PlaylistDrag::Pattern(index) => {
                                        if let Some(track) = track_at(pointer.y) {
                                            if !self.track_locks.get(track).copied().unwrap_or(false) {
                                                self.move_playlist_clip(index, track as u32, snapped);
                                            }
                                        }
                                    }
                                    PlaylistDrag::ResizePattern(index) => {
                                        if let Some(clip) = clips.get(index) {
                                            let length = (snapped - clip.start).max(grid);
                                            let before = self.snapshot();
                                            match self.project.resize_clip(index, length) {
                                                Ok(()) => {
                                                    self.history.commit("Resize clip", before);
                                                    self.sync_editor_project();
                                                    self.status = format!(
                                                        "Resized clip {index} to {length} ticks"
                                                    );
                                                }
                                                Err(error) => self.status = error.to_string(),
                                            }
                                        }
                                    }
                                    PlaylistDrag::Audio(id) => {
                                        if let Some(track) = track_at(pointer.y) {
                                            if !self.track_locks.get(track).copied().unwrap_or(false) {
                                                self.move_playlist_audio_clip(id, track as u32, snapped);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else if response.clicked() {
                        if let Some(pointer) = response.interact_pointer_pos() {
                            if pointer.x >= lane_left && pointer.y >= lines_at {
                                if let Some(track) = track_at(pointer.y) {
                                    self.selected_track = track;
                                    let tick = pointer_tick(pointer.x - lane_left);
                                    // Drop a dragged browser sound.
                                    if let Some(sample) = self.sample_drag.take() {
                                        let grid = self.snap.ticks().max(1);
                                        let snapped = if self.snap == SnapGrid::Off {
                                            tick.max(0)
                                        } else {
                                            tick.max(0) / grid * grid
                                        };
                                        self.add_sample_to_timeline(sample, snapped);
                                        return;
                                    }
                                    // Drop a picked pattern from the picker.
                                    if let Some(pattern_id) = self.picker_drag.take() {
                                        let snapped = {
                                            let grid = self.snap.ticks().max(1);
                                            if self.snap == SnapGrid::Off {
                                                tick.max(0)
                                            } else {
                                                tick.max(0) / grid * grid
                                            }
                                        };
                                        let pattern_length = self
                                            .project
                                            .bank()
                                            .get(pattern_id)
                                            .map_or(4 * rustdaw_sequencer::BAR_TICKS, |pattern| {
                                                pattern.length.max(1)
                                            });
                                        let before = self.snapshot();
                                        match rustdaw_sequencer::pattern::Clip::new(
                                            pattern_id,
                                            track as u32,
                                            snapped,
                                            pattern_length,
                                            0,
                                        ) {
                                            Ok(clip) => match self.project.arrangement_mut().add_clip(clip) {
                                                Ok(_) => {
                                                    self.history.commit("Place pattern clip", before);
                                                    self.sync_editor_project();
                                                    self.status = format!(
                                                        "Placed pattern {pattern_id} on track {} at tick {snapped}",
                                                        track + 1
                                                    );
                                                }
                                                Err(error) => self.status = error.to_string(),
                                            },
                                            Err(error) => self.status = error.to_string(),
                                        }
                                        return;
                                    }
                                    let auto_hit = automations.iter().find(|auto| {
                                        let auto_track = self
                                            .project
                                            .tracks()
                                            .iter()
                                            .position(|known| known.id == auto.track)
                                            .unwrap_or(0);
                                        auto_track == track && tick >= auto.start && tick < auto.end()
                                    });
                                    if let Some(auto) = auto_hit {
                                        self.playlist_selected_auto = Some(auto.id);
                                        self.status = format!(
                                            "Selected automation clip: {}",
                                            auto.target.label
                                        );
                                        if response.double_clicked() {
                                            self.automation = AutomationEditor::new(auto.clone());
                                            self.automation_editor_open = true;
                                        }
                                        return;
                                    }
                                    if let Some(clip) = clips.iter().find(|clip| {
                                        clip.track as usize == track
                                            && tick >= clip.start
                                            && tick < clip.end()
                                    }) {
                                        self.load_rack_pattern(clip.pattern);
                                        self.status = format!(
                                            "Editing pattern {} from the playlist",
                                            clip.pattern
                                        );
                                        if response.double_clicked() {
                                            self.tab = EditorTab::PianoRoll;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // Right click: delete the clip under the pointer.
                    if response.secondary_clicked() {
                        if let Some(pointer) = response.interact_pointer_pos() {
                            if pointer.x >= lane_left && pointer.y >= lines_at {
                                if let Some(track) = track_at(pointer.y) {
                                    let tick = pointer_tick(pointer.x - lane_left);
                                    if let Some((index, _)) = clips.iter().enumerate().find(|(_, clip)| {
                                        clip.track as usize == track
                                            && tick >= clip.start
                                            && tick < clip.end()
                                    }) {
                                        if self.track_locks.get(track).copied().unwrap_or(false) {
                                            self.status = format!("Track {} is locked", track + 1);
                                        } else {
                                            let before = self.snapshot();
                                            self.project.arrangement_mut().remove_clip(index);
                                            self.history.commit("Delete clip", before);
                                            self.sync_editor_project();
                                            self.status = format!("Deleted clip {index}");
                                        }
                                    } else if let Some(id) = self
                                        .project
                                        .audio_clips()
                                        .iter()
                                        .find(|clip| {
                                            clip.track as usize == track
                                                && tick >= clip.start
                                                && tick < clip.end()
                                        })
                                        .map(|clip| clip.id)
                                    {
                                        if !self.track_locks.get(track).copied().unwrap_or(false) {
                                            let before = self.snapshot();
                                            self.project.remove_audio_clip(id);
                                            self.history.commit("Delete audio clip", before);
                                            self.sync_editor_project();
                                            self.sync_audio_clips();
                                            self.status = format!("Deleted audio clip {id}");
                                        }
                                    }
                                }
                            }
                        }
                    }
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new(
                            "Pick a pattern on the left, then click or drag a lane to place it. Drag clips to move, drag the right edge to resize, right-click to delete. Double-click a track name to rename.",
                        )
                        .size(7.5)
                        .color(fl::MUTED),
                    );
                });
        });
        self.mixer_rename_window(ui.ctx().clone());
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
        let track = self
            .selected_track
            .min(self.project.tracks().len().saturating_sub(1)) as u32;
        match self.project.add_audio_clip(track, tick, &path) {
            Ok(id) => {
                self.history.commit("Add audio clip", before);
                self.sync_editor_project();
                self.sync_audio_clips();
                self.browser_status = format!(
                    "Added {name} to track {} at tick {tick} (clip {id})",
                    track + 1
                );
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

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.window_dirty || self.settings.window_pos.is_some() {
            self.save_settings();
        }
    }
}

/// Run the editor window.
pub fn run() -> eframe::Result {
    let saved = UiSettings::load();
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(saved.window_size.unwrap_or([1280.0, 720.0]))
        .with_min_inner_size([1024.0, 620.0]);
    if let Some(position) = saved.window_pos {
        viewport = viewport.with_position(position);
    }
    let options = eframe::NativeOptions {
        viewport,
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
            state.recent_projects = state.settings.recent_projects.clone();
            state.autosave_enabled = state.settings.autosave_enabled;
            state.autosave_minutes = state.settings.autosave_minutes;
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
            format.write(&path, &audio, 192).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            assert!(!bytes.is_empty(), "{} wrote an empty file", format.label());
            if format == ExportFormat::Mp3 {
                assert_eq!(bytes[0], 0xff);
            } else if format == ExportFormat::Flac {
                assert_eq!(&bytes[..4], b"fLaC");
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
        assert_eq!(state.snap, SnapGrid::Step);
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
