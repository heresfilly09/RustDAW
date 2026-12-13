//! Multiple project windows.
//!
//! Each window owns its own [`Project`], [`PlaybackSession`] and transport, so
//! two open projects can play, stop and record apart from each other. The
//! engine and mixer are built per window; nothing is shared.

use rustdaw_engine::graph::Constant;
use rustdaw_engine::{AudioBlock, DeviceConfig, Engine, Lane, LaneSet};

use crate::session::{PlaybackSession, SessionHandle};
use crate::{Project, ProjectError, Tick};

/// Sampling layout used by every project window built in memory.
const WINDOW_CHANNELS: usize = 2;
const WINDOW_BLOCK_FRAMES: usize = 512;

/// One row in the window menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectWindowInfo {
    /// Stable window id, starting at 1.
    pub id: u64,
    /// Project display name.
    pub name: String,
    /// True while the transport plays or records.
    pub playing: bool,
    /// True while the transport records.
    pub recording: bool,
    /// True while the transport holds its playhead.
    pub paused: bool,
    /// Current playhead tick.
    pub position_tick: Tick,
    /// Project sample rate.
    pub sample_rate: u32,
    /// Number of tracks.
    pub track_count: usize,
}

/// One open project, its engine, session and transport.
pub struct ProjectWindow {
    id: u64,
    project: Project,
    session: PlaybackSession,
    handle: SessionHandle,
}

impl ProjectWindow {
    /// Window id.
    pub const fn id(&self) -> u64 {
        self.id
    }

    /// The project document.
    pub const fn project(&self) -> &Project {
        &self.project
    }

    /// The project document, for edits. Stop the window before changing the
    /// arrangement, then call `Project::apply_to_session` on the session.
    pub const fn project_mut(&mut self) -> &mut Project {
        &mut self.project
    }

    /// Replace the visible project without rebuilding the session. The caller
    /// then reloads the session timeline so the change is heard at the next
    /// loop pass.
    pub fn set_project(&mut self, project: Project) {
        self.project = project;
    }

    /// The playback session.
    pub const fn session(&self) -> &PlaybackSession {
        &self.session
    }

    /// The playback session, for edits that do not change the arrangement.
    pub const fn session_mut(&mut self) -> &mut PlaybackSession {
        &mut self.session
    }

    /// A lock-free handle for another thread.
    pub fn handle(&self) -> SessionHandle {
        self.handle.clone()
    }

    /// Current menu row.
    pub fn info(&self) -> ProjectWindowInfo {
        ProjectWindowInfo {
            id: self.id,
            name: self.project.name().to_string(),
            playing: self.session.transport().is_running(),
            recording: self.session.transport().is_recording(),
            paused: self.handle.is_paused(),
            position_tick: self.session.transport().position_tick(),
            sample_rate: self.project.sample_rate(),
            track_count: self.project.tracks().len(),
        }
    }

    /// Start playback in this window only.
    pub fn play(&self) {
        self.handle.play();
    }

    /// Start recording in this window only.
    pub fn record(&self) {
        self.handle.record();
    }

    /// Hold this window's playhead where it is.
    pub fn pause(&self) {
        self.handle.pause();
    }

    /// True while this window holds its playhead.
    pub fn is_paused(&self) -> bool {
        self.handle.is_paused()
    }

    /// Stop this window at its launch tick.
    pub fn stop(&self) {
        self.handle.stop();
    }

    /// Render one block for this window only.
    pub fn render(&mut self, output: &mut AudioBlock) -> Result<(), ProjectError> {
        self.session.render(output)
    }
}

/// All open project windows and the active one.
pub struct ProjectWindows {
    windows: Vec<ProjectWindow>,
    active: Option<u64>,
    next_id: u64,
}

impl Default for ProjectWindows {
    fn default() -> Self {
        Self::new()
    }
}

impl ProjectWindows {
    /// Start with no window.
    pub const fn new() -> Self {
        Self {
            windows: Vec::new(),
            active: None,
            next_id: 1,
        }
    }

    /// Build an engine and session for one project and open a window on it.
    /// The new window becomes active.
    pub fn open(&mut self, project: Project) -> Result<u64, ProjectError> {
        let (session, handle) = build_session(&project)?;
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.windows.push(ProjectWindow {
            id,
            project,
            session,
            handle,
        });
        self.active = Some(id);
        Ok(id)
    }

    /// Replace one window's project and rebuild its engine and session. The
    /// editor calls this before Play so the visible project is the one heard.
    pub fn replace_project(&mut self, id: u64, project: Project) -> Result<(), ProjectError> {
        let (session, handle) = build_session(&project)?;
        let window = self.window_mut(id).ok_or_else(|| unknown(id))?;
        window.project = project;
        window.session = session;
        window.handle = handle;
        Ok(())
    }

    /// Build an empty project and open it.
    pub fn open_empty(&mut self, name: impl Into<String>, bpm: f64) -> Result<u64, ProjectError> {
        self.open(Project::new(name, bpm)?)
    }

    /// Close one window and return it. The next window becomes active.
    pub fn close(&mut self, id: u64) -> Option<ProjectWindow> {
        let index = self.windows.iter().position(|window| window.id == id)?;
        let window = self.windows.remove(index);
        if self.active == Some(id) {
            self.active = self
                .windows
                .get(index)
                .or_else(|| self.windows.last())
                .map(|window| window.id);
        }
        Some(window)
    }

    /// Make one window active.
    pub fn activate(&mut self, id: u64) -> Result<(), ProjectError> {
        if !self.windows.iter().any(|window| window.id == id) {
            return Err(unknown(id));
        }
        self.active = Some(id);
        Ok(())
    }

    /// Active window id.
    pub const fn active_id(&self) -> Option<u64> {
        self.active
    }

    /// Active window.
    pub fn active(&self) -> Option<&ProjectWindow> {
        self.active.and_then(|id| self.window(id))
    }

    /// Active window, for edits.
    pub fn active_mut(&mut self) -> Option<&mut ProjectWindow> {
        self.active.and_then(|id| self.window_mut(id))
    }

    /// Every open window in open order.
    pub fn list(&self) -> Vec<ProjectWindowInfo> {
        self.windows.iter().map(ProjectWindow::info).collect()
    }

    /// True when any open window holds a play or record request. A window in
    /// the background still needs periodic frames for its playhead.
    pub fn any_transport_active(&self) -> bool {
        self.windows.iter().any(|window| {
            let handle = window.handle();
            handle.is_playing() || handle.is_recording()
        })
    }

    /// One window.
    pub fn window(&self, id: u64) -> Option<&ProjectWindow> {
        self.windows.iter().find(|window| window.id == id)
    }

    /// One window, for edits.
    pub fn window_mut(&mut self, id: u64) -> Option<&mut ProjectWindow> {
        self.windows.iter_mut().find(|window| window.id == id)
    }

    /// Start one window.
    pub fn play(&mut self, id: u64) -> Result<(), ProjectError> {
        self.window(id).ok_or_else(|| unknown(id))?.play();
        Ok(())
    }

    /// Pause one window without moving its playhead.
    pub fn pause(&mut self, id: u64) -> Result<(), ProjectError> {
        self.window(id).ok_or_else(|| unknown(id))?.pause();
        Ok(())
    }

    /// Record one window.
    pub fn record(&mut self, id: u64) -> Result<(), ProjectError> {
        self.window(id).ok_or_else(|| unknown(id))?.record();
        Ok(())
    }

    /// Stop one window.
    pub fn stop(&mut self, id: u64) -> Result<(), ProjectError> {
        self.window(id).ok_or_else(|| unknown(id))?.stop();
        Ok(())
    }

    /// Render one window.
    pub fn render(&mut self, id: u64, output: &mut AudioBlock) -> Result<(), ProjectError> {
        self.window_mut(id)
            .ok_or_else(|| unknown(id))?
            .render(output)
    }

    /// Number of open windows.
    pub fn len(&self) -> usize {
        self.windows.len()
    }

    /// True when no window is open.
    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }
}

fn build_session(project: &Project) -> Result<(PlaybackSession, SessionHandle), ProjectError> {
    let config = DeviceConfig::new(project.sample_rate(), WINDOW_CHANNELS, WINDOW_BLOCK_FRAMES)
        .map_err(|error| ProjectError::Transport(error.to_string()))?;
    let session = build_project_session(project, config)?;
    let handle = session.handle();
    Ok((session, handle))
}

/// Build a stopped session for one project at a real device shape. The
/// editor uses this to move playback from an in-memory window to CPAL.
pub fn build_project_session(
    project: &Project,
    config: DeviceConfig,
) -> Result<PlaybackSession, ProjectError> {
    let mut lanes = LaneSet::new(config.channels, config.block_frames)
        .map_err(|error| ProjectError::Transport(error.to_string()))?;
    let mut lane = Lane::new("window", config.channels, config.block_frames)
        .map_err(|error| ProjectError::Transport(error.to_string()))?;
    lane.add(Constant::new(0.0))
        .map_err(|error| ProjectError::Transport(error.to_string()))?;
    lanes
        .add(lane)
        .map_err(|error| ProjectError::Transport(error.to_string()))?;
    let mut engine = Engine::new(config, lanes, 1)
        .map_err(|error| ProjectError::Transport(error.to_string()))?;
    for (track, instrument) in crate::session::project_instruments(
        project,
        config.sample_rate,
        config.channels,
        config.block_frames,
    )? {
        engine
            .set_channel_instrument(track as usize, instrument)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
    }
    let strip_chains = crate::session::project_plugin_chains(
        project,
        config.sample_rate,
        config.channels,
        config.block_frames,
    )?;
    let mut session = PlaybackSession::new_with_plugin_chains(
        engine,
        project.bank().clone(),
        project.arrangement().clone(),
        project.tempo().clone(),
        strip_chains,
    )?;
    project.apply_to_session(&mut session)?;
    Ok(session)
}

fn unknown(id: u64) -> ProjectError {
    ProjectError::InvalidProject(format!("window {id} is not open"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PluginReferenceData;
    use rustdaw_plugins::Vst3Instance;
    use rustdaw_sequencer::note::Note;
    use rustdaw_sequencer::pattern::Clip;
    use rustdaw_sequencer::BAR_TICKS;
    use std::path::PathBuf;

    fn project(name: &str, bpm: f64) -> Project {
        Project::new(name, bpm).unwrap()
    }

    fn played_project(name: &str) -> Project {
        let mut project = project(name, 120.0);
        let pattern = project.bank_mut().create("Notes", 1).unwrap();
        project
            .bank_mut()
            .get_mut(pattern)
            .unwrap()
            .notes
            .add(Note::new(60, 0, 96).unwrap().with_track(0))
            .unwrap();
        project
            .arrangement_mut()
            .add_clip(Clip::new(pattern, 0, 0, BAR_TICKS, 0).unwrap())
            .unwrap();
        project
    }

    #[test]
    fn a_vst3_instrument_receives_pattern_notes() {
        let path =
            PathBuf::from(r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT.vst3");
        if !path.is_dir() {
            eprintln!("Surge XT is not installed; skipping");
            return;
        }
        let probe = Vst3Instance::load_with(&path, 48_000.0, WINDOW_BLOCK_FRAMES).unwrap();
        assert!(probe.is_instrument(), "Surge XT is an instrument");
        drop(probe);
        let mut project = played_project("Instrument");
        project
            .add_plugin(PluginReferenceData {
                id: 1,
                name: "Surge XT".to_string(),
                kind: "vst3".to_string(),
                path: path.display().to_string(),
                track: Some(1),
                insert: None,
                state: Vec::new(),
            })
            .unwrap();
        project.track_mut(0).unwrap().instrument = "Surge XT".to_string();
        let mut windows = ProjectWindows::new();
        let id = windows.open(project).unwrap();
        windows.window(id).unwrap().handle().play();
        let mut block = AudioBlock::new(WINDOW_CHANNELS, WINDOW_BLOCK_FRAMES).unwrap();
        let mut peak = 0.0_f32;
        for _ in 0..24 {
            windows.render(id, &mut block).unwrap();
            peak = peak.max(block_meter(&block));
        }
        assert!(peak > 1e-4, "the VST3 instrument produced silence: {peak}");
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "opens the live Surge XT vendor editor on the project session"]
    fn the_vendor_editor_attaches_to_the_live_insert_instance() {
        let path = PathBuf::from(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
        );
        if !path.is_dir() {
            eprintln!("Surge XT Effects is not installed; skipping");
            return;
        }
        let mut project = played_project("Editor");
        project
            .add_plugin(PluginReferenceData {
                id: 1,
                name: "Surge XT Effects".to_string(),
                kind: "vst3".to_string(),
                path: path.display().to_string(),
                track: Some(1),
                insert: Some(0),
                state: Vec::new(),
            })
            .unwrap();
        let mut windows = ProjectWindows::new();
        let id = windows.open(project).unwrap();
        let session = windows.window_mut(id).unwrap().session_mut();
        session
            .open_insert_editor(0, 0, "Surge XT Effects - live")
            .expect("the live insert has a vendor view");
        assert!(session.insert_editor_open());
        assert!(!session.pump_insert_editor());
    }

    #[test]
    fn a_project_plugin_is_loaded_and_processes_pattern_audio() {
        let path = PathBuf::from(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
        );
        if !path.is_dir() {
            eprintln!("Surge XT Effects is not installed; skipping");
            return;
        }
        let mut project = played_project("Plugged");
        project
            .add_plugin(PluginReferenceData {
                id: 1,
                name: "Surge XT Effects".to_string(),
                kind: "vst3".to_string(),
                path: path.display().to_string(),
                track: Some(1),
                insert: Some(0),
                state: Vec::new(),
            })
            .unwrap();
        let mut windows = ProjectWindows::new();
        let id = windows.open(project).unwrap();
        assert_eq!(
            windows.window(id).unwrap().session().loaded_plugin_count(),
            1
        );
        windows.window(id).unwrap().handle().play();
        let mut block = AudioBlock::new(WINDOW_CHANNELS, WINDOW_BLOCK_FRAMES).unwrap();
        let mut peak = 0.0_f32;
        for _ in 0..16 {
            windows.render(id, &mut block).unwrap();
            peak = peak.max(block_meter(&block));
        }
        assert!(peak > 1e-4, "plugin chain produced silence: {peak}");
    }

    fn block_meter(block: &AudioBlock) -> f32 {
        let mut peak = 0.0_f32;
        for channel in 0..block.channels() {
            for &sample in block.channel(channel) {
                peak = peak.max(sample.abs());
            }
        }
        peak
    }

    #[test]
    fn a_saved_plugin_state_restores_its_parameter_on_load() {
        let path = PathBuf::from(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
        );
        if !path.is_dir() {
            eprintln!("Surge XT Effects is not installed; skipping");
            return;
        }
        let mut source = Vst3Instance::load_with(&path, 48_000.0, WINDOW_BLOCK_FRAMES).unwrap();
        let parameter = source
            .parameters()
            .iter()
            .find(|parameter| parameter.steps <= 0)
            .or_else(|| source.parameters().first())
            .expect("Surge XT has a parameter")
            .id;
        source.set_parameter(parameter, 0.37).unwrap();
        let state = source.save_plugin_state().unwrap();

        let mut project = played_project("Saved plugin");
        project
            .add_plugin(PluginReferenceData {
                id: 1,
                name: "Surge XT Effects".to_string(),
                kind: "vst3".to_string(),
                path: path.display().to_string(),
                track: Some(1),
                insert: Some(0),
                state,
            })
            .unwrap();
        let file = std::env::temp_dir().join(format!(
            "rustdaw-plugin-state-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        project.save(&file).unwrap();
        let loaded = Project::load(&file).unwrap();
        std::fs::remove_file(file).unwrap();

        let mut windows = ProjectWindows::new();
        let id = windows.open(loaded).unwrap();
        let session = windows.window(id).unwrap().session();
        assert_eq!(session.loaded_plugin_count(), 1);
        let restored = session
            .plugin_parameter(0, 0, parameter)
            .expect("the hosted VST3 parameter");
        assert!(
            (restored - 0.37).abs() < 0.01,
            "parameter restored as {restored}"
        );
    }

    #[test]
    fn one_plugin_instance_processes_pattern_and_clip_audio() {
        let plugin = PathBuf::from(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
        );
        if !plugin.is_dir() {
            eprintln!("Surge XT Effects is not installed; skipping");
            return;
        }
        let parameter = {
            let source = Vst3Instance::load_with(&plugin, 48_000.0, WINDOW_BLOCK_FRAMES).unwrap();
            source
                .parameters()
                .iter()
                .find(|parameter| parameter.steps <= 0)
                .or_else(|| source.parameters().first())
                .unwrap()
                .id
        };
        let audio = std::env::temp_dir().join(format!(
            "rustdaw-one-instance-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let rendered = crate::RenderedAudio {
            sample_rate: 48_000,
            channels: 1,
            frames: 4_000,
            samples: vec![0.5; 4_000],
        };
        crate::write_wav(&audio, &rendered, crate::WavDepth::Float32).unwrap();
        let mut project = played_project("One instance");
        project.add_audio_clip(0, 0, &audio).unwrap();
        project
            .add_plugin(PluginReferenceData {
                id: 1,
                name: "Surge XT Effects".to_string(),
                kind: "vst3".to_string(),
                path: plugin.display().to_string(),
                track: Some(1),
                insert: Some(0),
                state: Vec::new(),
            })
            .unwrap();
        let mut windows = ProjectWindows::new();
        let id = windows.open(project).unwrap();
        let session = windows.window_mut(id).unwrap().session_mut();
        assert_eq!(session.loaded_plugin_count(), 1);
        session.set_plugin_parameter(0, 0, parameter, 0.55).unwrap();
        let restored = session.plugin_parameter(0, 0, parameter).unwrap();
        assert!((restored - 0.55).abs() < 0.01);
        session.handle().play();
        let mut block = AudioBlock::new(WINDOW_CHANNELS, WINDOW_BLOCK_FRAMES).unwrap();
        let mut peak = 0.0_f32;
        for _ in 0..4 {
            session.render(&mut block).unwrap();
            peak = peak.max(block_meter(&block));
        }
        assert!(peak > 1e-4, "the shared plugin instance was silent");
        std::fs::remove_file(audio).unwrap();
    }

    #[test]
    fn a_timeline_clip_runs_through_a_hosted_strip_insert() {
        let plugin = PathBuf::from(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
        );
        if !plugin.is_dir() {
            eprintln!("Surge XT Effects is not installed; skipping");
            return;
        }
        let audio = std::env::temp_dir().join(format!(
            "rustdaw-strip-insert-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let rendered = crate::RenderedAudio {
            sample_rate: 48_000,
            channels: 1,
            frames: 2_000,
            samples: vec![0.5; 2_000],
        };
        crate::write_wav(&audio, &rendered, crate::WavDepth::Float32).unwrap();
        let mut project = project("Strip insert", 120.0);
        project.add_audio_clip(0, 0, &audio).unwrap();
        project
            .add_plugin(PluginReferenceData {
                id: 1,
                name: "Surge XT Effects".to_string(),
                kind: "vst3".to_string(),
                path: plugin.display().to_string(),
                track: Some(1),
                insert: Some(0),
                state: Vec::new(),
            })
            .unwrap();
        let mut windows = ProjectWindows::new();
        let id = windows.open(project).unwrap();
        assert_eq!(
            windows.window(id).unwrap().session().loaded_plugin_count(),
            1
        );
        windows.window(id).unwrap().handle().play();
        let mut block = AudioBlock::new(WINDOW_CHANNELS, WINDOW_BLOCK_FRAMES).unwrap();
        let mut peak = 0.0_f32;
        for _ in 0..4 {
            windows.render(id, &mut block).unwrap();
            peak = peak.max(block_meter(&block));
        }
        assert!(peak > 1e-4, "the strip insert output was silent: {peak}");
        std::fs::remove_file(audio).unwrap();
    }

    #[test]
    fn replacing_a_window_project_rebuilds_its_session() {
        let mut windows = ProjectWindows::new();
        let id = windows.open(project("First", 120.0)).unwrap();
        let mut edited = project("Edited", 100.0);
        edited.add_track("extra").unwrap();
        windows.replace_project(id, edited).unwrap();
        let window = windows.window(id).unwrap();
        assert_eq!(window.project().name(), "Edited");
        assert_eq!(window.info().track_count, window.project().tracks().len());
        assert_eq!(window.info().sample_rate, 48_000);
    }

    #[test]
    fn windows_open_list_activate_and_close() {
        let mut windows = ProjectWindows::new();
        assert!(windows.is_empty());
        let first = windows.open(project("First", 120.0)).unwrap();
        let second = windows.open(project("Second", 100.0)).unwrap();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows.active_id(), Some(second));
        let list = windows.list();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "First");
        assert_eq!(list[1].name, "Second");
        assert_eq!(list[0].sample_rate, 48_000);
        assert_eq!(list[0].track_count, 1);
        assert!(!list[0].playing);
        windows.activate(first).unwrap();
        assert_eq!(windows.active_id(), Some(first));
        assert_eq!(windows.active().unwrap().project().name(), "First");
        let closed = windows.close(second).unwrap();
        assert_eq!(closed.id(), second);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows.active_id(), Some(first));
        assert!(windows.close(second).is_none());
        assert!(windows.activate(second).is_err());
        assert!(windows.play(second).is_err());
        assert!(windows.stop(second).is_err());
    }

    #[test]
    fn a_background_window_keeps_the_transport_active() {
        let mut windows = ProjectWindows::new();
        let first = windows.open(project("First", 120.0)).unwrap();
        let second = windows.open(project("Second", 120.0)).unwrap();
        assert!(!windows.any_transport_active());
        windows.play(first).unwrap();
        windows.activate(second).unwrap();
        assert!(windows.any_transport_active());
        windows.pause(first).unwrap();
        assert!(!windows.any_transport_active());
        windows.record(second).unwrap();
        assert!(windows.any_transport_active());
        windows.stop(second).unwrap();
        assert!(!windows.any_transport_active());
    }

    #[test]
    fn one_window_plays_while_the_other_stays_stopped() {
        let mut windows = ProjectWindows::new();
        let first = windows.open(project("First", 120.0)).unwrap();
        let second = windows.open(project("Second", 120.0)).unwrap();
        windows.play(first).unwrap();
        let mut block = AudioBlock::new(WINDOW_CHANNELS, WINDOW_BLOCK_FRAMES).unwrap();
        windows.render(first, &mut block).unwrap();
        windows.render(first, &mut block).unwrap();
        assert!(windows
            .window(first)
            .unwrap()
            .session()
            .transport()
            .is_running());
        assert!(windows.window(first).unwrap().info().playing);
        assert!(
            windows
                .window(first)
                .unwrap()
                .session()
                .transport()
                .position_tick()
                > 0
        );
        assert!(!windows
            .window(second)
            .unwrap()
            .session()
            .transport()
            .is_running());
        assert_eq!(
            windows
                .window(second)
                .unwrap()
                .session()
                .transport()
                .position_tick(),
            0
        );
        windows.render(second, &mut block).unwrap();
        assert!(!windows.window(second).unwrap().info().playing);

        windows.play(second).unwrap();
        windows.render(second, &mut block).unwrap();
        assert!(windows.window(second).unwrap().info().playing);
        assert!(windows.window(first).unwrap().info().playing);
    }

    #[test]
    fn stopping_one_window_leaves_the_other_playing() {
        let mut windows = ProjectWindows::new();
        let first = windows.open(project("First", 120.0)).unwrap();
        let second = windows.open(project("Second", 120.0)).unwrap();
        let mut block = AudioBlock::new(WINDOW_CHANNELS, WINDOW_BLOCK_FRAMES).unwrap();
        windows.play(first).unwrap();
        windows.play(second).unwrap();
        windows.render(first, &mut block).unwrap();
        windows.render(second, &mut block).unwrap();
        windows.stop(first).unwrap();
        windows.render(first, &mut block).unwrap();
        windows.render(second, &mut block).unwrap();
        assert!(!windows.window(first).unwrap().info().playing);
        assert!(windows.window(second).unwrap().info().playing);
        assert_eq!(
            windows.window(first).unwrap().info().position_tick,
            0,
            "stop returns to the launch tick"
        );
    }

    #[test]
    fn empty_projects_open_with_their_own_rate_and_tempo() {
        let mut windows = ProjectWindows::new();
        let id = windows.open_empty("Sketch", 90.0).unwrap();
        let window = windows.window_mut(id).unwrap();
        assert_eq!(window.project().name(), "Sketch");
        assert_eq!(
            window
                .project()
                .tempo()
                .points()
                .first()
                .map(|point| point.bpm),
            Some(90.0)
        );
        assert_eq!(window.session().transport().sample_rate(), 48_000);
        assert!(!window.handle().is_playing());
    }
}
