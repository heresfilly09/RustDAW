//! Real audio output for the editor.
//!
//! The window keeps its own in-memory sessions for editing and playhead
//! drawing. This module owns a second session behind a mutex and renders it on
//! the CPAL callback, so Play reaches the speakers. Mixer changes lock the
//! session for one short update; the audio callback locks it for one block.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use rustdaw_engine::{CpalDevice, DeviceConfig, StreamHandle};
use rustdaw_playlist::automation::AutomationClip;
use rustdaw_project::{
    build_project_session, PlaybackSession, PluginReferenceData, Project, SessionHandle, Tick,
    TimelineClipSpec, TrackStripSettings,
};
use rustdaw_sequencer::pattern::{Arrangement, PatternBank};

/// One open output stream and the session it renders.
pub struct LiveAudio {
    stream: StreamHandle,
    session: Arc<Mutex<PlaybackSession>>,
    handle: SessionHandle,
    #[allow(dead_code)]
    device_peak: Arc<AtomicU32>,
}

impl LiveAudio {
    /// Open the default output device and build a stopped session from the
    /// visible project.
    pub fn open(project: &Project) -> Result<Self, String> {
        let config = CpalDevice::default_config().map_err(|error| error.to_string())?;
        let session = build_project_session(project, config).map_err(|error| error.to_string())?;
        let handle = session.handle();
        let shared = Arc::new(Mutex::new(session));
        let render_session = Arc::clone(&shared);
        let device_peak = Arc::new(AtomicU32::new(0));
        let render_peak = Arc::clone(&device_peak);
        let stream = CpalDevice::open_default(config, move |block| {
            block.clear();
            match render_session.lock() {
                Ok(mut session) => {
                    if session.render(block).is_err() {
                        block.clear();
                    }
                }
                Err(_) => block.clear(),
            }
            let peak = (0..block.channels()).fold(0.0_f32, |peak, channel| {
                block
                    .channel(channel)
                    .iter()
                    .fold(peak, |peak, sample| peak.max(sample.abs()))
            });
            render_peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
        })
        .map_err(|error| error.to_string())?;
        Ok(Self {
            stream,
            session: shared,
            handle,
            device_peak,
        })
    }

    /// Negotiated output shape.
    pub const fn config(&self) -> DeviceConfig {
        self.stream.config()
    }

    /// Start playback.
    pub fn play(&self) {
        self.handle.play();
    }

    /// Hold the playhead.
    pub fn pause(&self) {
        self.handle.pause();
    }

    /// Stop and return to the launch tick.
    pub fn stop(&self) {
        self.handle.stop();
    }

    /// Start recording.
    pub fn record(&self) {
        self.handle.record();
    }

    /// Current musical position.
    pub fn position_tick(&self) -> Tick {
        self.read(|session| session.transport().position_tick())
            .unwrap_or(0)
    }

    /// Master peak and RMS of the last rendered block.
    pub fn master_meter(&self) -> (f32, f32) {
        self.read(PlaybackSession::master_meter)
            .unwrap_or((0.0, 0.0))
    }

    /// Highest sample the audio callback wrote to the device buffer.
    #[allow(dead_code)]
    pub fn device_peak(&self) -> f32 {
        f32::from_bits(self.device_peak.load(Ordering::Relaxed))
    }

    /// Mono scope of the last rendered block.
    pub fn scope(&self) -> Vec<f32> {
        self.read(|session| session.scope_samples().to_vec())
            .unwrap_or_default()
    }

    /// Change one track strip while the engine runs.
    pub fn set_track_strip(&self, track: u32, settings: TrackStripSettings) -> Result<(), String> {
        self.update(|session| session.set_track_strip(track, settings))
    }

    /// Change one send level while the engine runs.
    pub fn set_send_level(&self, track: u32, bus: usize, value: f32) -> Result<(), String> {
        self.update(|session| session.set_send_level(track, bus, value))
    }

    /// Change the master gain.
    pub fn set_master_gain(&self, gain_db: f32) -> Result<(), String> {
        self.update(|session| session.set_master_gain_db(gain_db))
    }

    /// Change the master limiter.
    pub fn set_master_limiter(&self, enabled: bool, ceiling_db: f32) -> Result<(), String> {
        self.update(|session| session.set_master_limiter(enabled, ceiling_db))
    }

    /// Replace the scheduled notes from the edited pattern bank.
    pub fn reload_timeline(
        &self,
        bank: &PatternBank,
        arrangement: &Arrangement,
    ) -> Result<(), String> {
        self.update(|session| session.reload_timeline(bank, arrangement))
    }

    /// Replace the timeline audio clips.
    pub fn replace_audio_clips(
        &self,
        clips: Vec<(u32, Tick, TimelineClipSpec)>,
    ) -> Result<(), String> {
        self.update(|session| session.replace_audio_clips(clips))
    }

    /// Replace the automation clips.
    pub fn set_automation(
        &self,
        track_ids: Vec<u32>,
        automations: Vec<AutomationClip>,
    ) -> Result<(), String> {
        self.update(|session| session.set_automation(track_ids, automations))
    }

    /// Open the vendor editor on the live, audible insert instance.
    pub fn open_insert_editor(&self, track: u32, slot: usize, title: &str) -> Result<(), String> {
        self.update(|session| session.open_insert_editor(track, slot, title))
    }

    /// True while the live insert has an open vendor editor.
    pub fn has_insert_editor(&self) -> bool {
        self.read(PlaybackSession::insert_editor_open)
            .unwrap_or(false)
    }

    /// Pump the live vendor editor. Returns true when it just closed.
    pub fn pump_insert_editor(&self) -> bool {
        self.session
            .lock()
            .map(|mut session| session.pump_insert_editor())
            .unwrap_or(false)
    }

    /// Saved state of one live VST3 insert.
    pub fn plugin_state(&self, track: u32, slot: usize) -> Option<Vec<u8>> {
        self.read(|session| session.plugin_state(track, slot))
            .flatten()
    }

    /// Add one plugin to a live strip chain.
    pub fn add_plugin(&self, track: u32, reference: &PluginReferenceData) -> Result<(), String> {
        self.update(|session| session.add_project_plugin(track, reference).map(|_| ()))
    }

    /// Edit a typed stock effect in a live insert slot.
    pub fn with_insert_effect_mut<T: rustdaw_engine::Processor + 'static>(
        &self,
        track: u32,
        slot: usize,
        update: impl FnOnce(&mut T),
    ) -> bool {
        self.session
            .lock()
            .ok()
            .and_then(|mut session| session.with_insert_effect_mut(track, slot, update))
            .is_some()
    }

    /// Remove one insert from a live strip chain.
    pub fn remove_insert(&self, track: u32, slot: usize) -> bool {
        self.session
            .lock()
            .map(|mut session| session.remove_insert(track, slot))
            .unwrap_or(false)
    }

    /// Remove every hosted insert from one live strip chain.
    pub fn clear_inserts(&self, track: u32) -> usize {
        self.session
            .lock()
            .map(|mut session| {
                let mut removed = 0;
                while session.remove_insert(track, 0) {
                    removed += 1;
                }
                removed
            })
            .unwrap_or(0)
    }

    fn read<T>(&self, read: impl FnOnce(&PlaybackSession) -> T) -> Option<T> {
        self.session.lock().ok().map(|session| read(&session))
    }

    fn update(
        &self,
        update: impl FnOnce(&mut PlaybackSession) -> Result<(), rustdaw_project::ProjectError>,
    ) -> Result<(), String> {
        let mut session = self
            .session
            .lock()
            .map_err(|_| "audio session lock failed".to_string())?;
        update(&mut session).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustdaw_sequencer::note::Note;
    use rustdaw_sequencer::pattern::Clip;
    use rustdaw_sequencer::BAR_TICKS;
    use std::time::Duration;

    fn project() -> Project {
        let mut project = Project::new("Audio smoke", 120.0).unwrap();
        let pattern = project.bank_mut().create("Tone", 1).unwrap();
        project
            .bank_mut()
            .get_mut(pattern)
            .unwrap()
            .notes
            .add(Note::new(60, 0, 192).unwrap())
            .unwrap();
        project
            .arrangement_mut()
            .add_clip(Clip::new(pattern, 0, 0, BAR_TICKS, 0).unwrap())
            .unwrap();
        project
    }

    #[test]
    fn a_played_project_reaches_the_output_device() {
        let project = project();
        let audio = match LiveAudio::open(&project) {
            Ok(audio) => audio,
            Err(error) => {
                eprintln!("skipping the real device test: {error}");
                return;
            }
        };
        let device =
            CpalDevice::default_output_name().unwrap_or_else(|error| format!("<unknown: {error}>"));
        let config = audio.config();
        audio.play();
        std::thread::sleep(Duration::from_millis(350));
        let peak = audio.device_peak();
        audio.stop();
        eprintln!(
            "real device: {device}, {} Hz, {} ch, block {} frames, device peak {peak:.4}",
            config.sample_rate, config.channels, config.block_frames
        );
        assert!(
            peak > 1e-4,
            "the live editor session reached the device silent: {peak}"
        );
    }

    /// Full-chain verification on the real default output (issue #6).
    ///
    /// Plays pattern notes, a hosted VST3 insert, an aux send, a volume
    /// automation clip and a timeline audio clip at the same time, and reads
    /// the samples the CPAL callback wrote to the device buffer.
    #[test]
    #[ignore = "opens the real output device and plays for one second"]
    fn the_full_chain_reaches_the_real_output_device() {
        let mut project = project();
        project
            .bank_mut()
            .get_mut(1)
            .unwrap()
            .notes
            .add(Note::new(64, 24, 48).unwrap())
            .unwrap();
        // A quiet but non-silent timeline clip on track 1.
        let path = std::env::temp_dir().join(format!(
            "rustdaw-real-chain-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let rendered = rustdaw_project::RenderedAudio {
            sample_rate: 48_000,
            channels: 1,
            frames: 24_000,
            samples: vec![0.05; 24_000],
        };
        rustdaw_project::write_wav(&path, &rendered, rustdaw_project::WavDepth::Float32).unwrap();
        project.add_audio_clip(0, 0, &path).unwrap();
        // A volume curve on track 1 and a send to aux 1.
        let mut automation = AutomationClip::new(
            1,
            rustdaw_playlist::automation::AutomationTarget::new(0, "Volume").unwrap(),
            0,
            BAR_TICKS,
            0,
            rustdaw_playlist::automation::AutomationMode::Envelope,
        )
        .unwrap();
        automation
            .add_point(rustdaw_playlist::automation::AutomationPoint::new(0, 1.0).unwrap())
            .unwrap();
        automation
            .add_point(
                rustdaw_playlist::automation::AutomationPoint::new(BAR_TICKS - 1, 0.8).unwrap(),
            )
            .unwrap();
        project.add_automation(automation).unwrap();
        project.mixer_mut().channels[0].sends[0] = 0.5;
        // A hosted VST3 insert when Surge XT is installed.
        let surge = std::path::PathBuf::from(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
        );
        let mut expected_plugins = 0;
        if surge.is_dir() {
            let id = project
                .plugins()
                .iter()
                .map(|plugin| plugin.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            project
                .add_plugin(PluginReferenceData {
                    id,
                    name: "Surge XT Effects".to_string(),
                    kind: "vst3".to_string(),
                    path: surge.display().to_string(),
                    track: Some(1),
                    insert: Some(0),
                    state: Vec::new(),
                })
                .unwrap();
            expected_plugins = 1;
        }
        let audio = match LiveAudio::open(&project) {
            Ok(audio) => audio,
            Err(error) => {
                eprintln!("skipping the real device test: {error}");
                return;
            }
        };
        let device =
            CpalDevice::default_output_name().unwrap_or_else(|error| format!("<unknown: {error}>"));
        let config = audio.config();
        let loaded = audio
            .read(PlaybackSession::loaded_plugin_count)
            .unwrap_or(0);
        assert_eq!(loaded, expected_plugins, "one plugin instance per insert");
        audio.play();
        let mut device_peak = 0.0_f32;
        let mut master_peak = 0.0_f32;
        let mut aux_peak = 0.0_f32;
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(100));
            device_peak = device_peak.max(audio.device_peak());
            master_peak = master_peak.max(audio.master_meter().0);
            aux_peak = aux_peak.max(
                audio
                    .read(|session| session.aux_return_meter(0).unwrap_or((0.0, 0.0)).0)
                    .unwrap_or(0.0),
            );
        }
        audio.stop();
        std::fs::remove_file(&path).ok();
        eprintln!(
            "full chain on {device}: {} Hz, {} ch, block {} frames, device peak {device_peak:.4}, master peak {master_peak:.4}, aux peak {aux_peak:.4}, plugins {loaded}",
            config.sample_rate, config.channels, config.block_frames
        );
        assert!(device_peak > 1e-3, "the device buffer stayed silent");
        assert!(master_peak > 1e-3, "the master bus stayed silent");
        assert!(aux_peak > 1e-5, "the aux send stayed silent");
    }
}
