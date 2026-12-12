//! Sample browser and preview bus.
//!
//! The browser scans one folder for WAV, FLAC and MP3 files. A preview decodes
//! one file at the project rate and plays it through its own bus, mixed after
//! the project master. A drag from the browser creates a real [`AudioClip`] on
//! the project timeline.
//!
//! [`AudioClip`]: crate::AudioClip

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rustdaw_engine::{AudioBlock, CpalDevice, StreamHandle};

use rustdaw_sequencer::Tick;

use crate::audio_clip::AudioClip;
use crate::{Project, ProjectError};

/// File extensions that the browser lists.
pub const AUDIO_EXTENSIONS: [&str; 3] = ["wav", "flac", "mp3"];

/// Largest number of files one scan keeps.
pub const MAX_ENTRIES: usize = 4_096;

/// Deepest folder walk.
const MAX_DEPTH: usize = 32;

/// One audio file in the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SampleEntry {
    /// File path.
    pub path: PathBuf,
    /// File name, with its extension.
    pub name: String,
    /// Lowercase extension.
    pub extension: String,
}

impl SampleEntry {
    /// File name without its extension.
    pub fn stem(&self) -> String {
        self.path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or(self.name.as_str())
            .to_string()
    }
}

/// A folder of audio files.
#[derive(Clone, Debug, Default)]
pub struct SampleBrowser {
    folder: Option<PathBuf>,
    entries: Vec<SampleEntry>,
}

impl SampleBrowser {
    /// An empty browser.
    pub const fn empty() -> Self {
        Self {
            folder: None,
            entries: Vec::new(),
        }
    }

    /// Scan a folder.
    pub fn new(folder: impl AsRef<Path>) -> Result<Self, ProjectError> {
        let mut browser = Self::empty();
        browser.set_folder(folder)?;
        Ok(browser)
    }

    /// Change the folder and rescan. Returns the file count.
    pub fn set_folder(&mut self, folder: impl AsRef<Path>) -> Result<usize, ProjectError> {
        let root = folder.as_ref();
        if !root.is_dir() {
            return Err(ProjectError::Io(format!(
                "{} is not a folder",
                root.display()
            )));
        }
        let mut entries = Vec::new();
        let mut stack = vec![(root.to_path_buf(), 0usize)];
        while let Some((folder, depth)) = stack.pop() {
            if depth > MAX_DEPTH || entries.len() >= MAX_ENTRIES {
                continue;
            }
            let Ok(read) = std::fs::read_dir(&folder) else {
                continue;
            };
            for item in read.flatten() {
                let path = item.path();
                let Ok(file_type) = item.file_type() else {
                    continue;
                };
                if file_type.is_dir() {
                    stack.push((path, depth + 1));
                    continue;
                }
                if !file_type.is_file() {
                    continue;
                }
                let extension = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .map(str::to_ascii_lowercase);
                let Some(extension) = extension else {
                    continue;
                };
                if !AUDIO_EXTENSIONS.contains(&extension.as_str()) {
                    continue;
                }
                let name = path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("audio")
                    .to_string();
                entries.push(SampleEntry {
                    path,
                    name,
                    extension,
                });
            }
        }
        entries.sort_by(|left, right| {
            left.name
                .to_ascii_lowercase()
                .cmp(&right.name.to_ascii_lowercase())
                .then_with(|| left.path.cmp(&right.path))
        });
        entries.truncate(MAX_ENTRIES);
        self.folder = Some(root.to_path_buf());
        self.entries = entries;
        Ok(self.entries.len())
    }

    /// Rescan the current folder.
    pub fn refresh(&mut self) -> Result<usize, ProjectError> {
        let folder = self
            .folder
            .clone()
            .ok_or_else(|| ProjectError::Io("no sample folder is set".into()))?;
        self.set_folder(folder)
    }

    /// Current folder.
    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    /// Audio files in name order.
    pub fn entries(&self) -> &[SampleEntry] {
        &self.entries
    }

    /// One entry by index.
    pub fn get(&self, index: usize) -> Option<&SampleEntry> {
        self.entries.get(index)
    }

    /// Find an entry by file name.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.entries.iter().position(|entry| entry.name == name)
    }

    /// Decode one file into a preview bus at `sample_rate`.
    pub fn preview(&self, index: usize, sample_rate: u32) -> Result<PreviewBus, ProjectError> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| ProjectError::Io(format!("sample {index} is missing")))?;
        PreviewBus::load(&entry.path, sample_rate)
    }

    /// Place one file on the project timeline. Returns the new clip id.
    pub fn drag_to_project(
        &self,
        project: &mut Project,
        index: usize,
        track: u32,
        start: Tick,
    ) -> Result<u64, ProjectError> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| ProjectError::Io(format!("sample {index} is missing")))?;
        project.add_audio_clip(track, start, &entry.path)
    }
}

/// One decoded sample that plays on its own bus.
#[derive(Clone, Debug)]
pub struct PreviewBus {
    clip: Arc<AudioClip>,
    position: usize,
    gain: f32,
    playing: bool,
}

impl PreviewBus {
    /// Decode a file at the preview rate.
    pub fn load(path: impl AsRef<Path>, sample_rate: u32) -> Result<Self, ProjectError> {
        let clip = AudioClip::load(path, sample_rate)?;
        Ok(Self::new(Arc::new(clip)))
    }

    /// Build a stopped preview from decoded samples.
    pub fn new(clip: Arc<AudioClip>) -> Self {
        Self {
            clip,
            position: 0,
            gain: 1.0,
            playing: false,
        }
    }

    /// Start from frame zero.
    pub fn play(&mut self) {
        self.position = 0;
        self.playing = true;
    }

    /// Stop and return to frame zero.
    pub fn stop(&mut self) {
        self.position = 0;
        self.playing = false;
    }

    /// True while samples still come out.
    pub const fn is_playing(&self) -> bool {
        self.playing
    }

    /// Current source frame.
    pub const fn position(&self) -> usize {
        self.position
    }

    /// Source length in frames.
    pub fn frames(&self) -> usize {
        self.clip.frames()
    }

    /// Peak amplitude per horizontal bucket for a browser waveform.
    pub fn peaks(&self, buckets: usize) -> Vec<f32> {
        let frames = self.clip.frames();
        let buckets = buckets.max(1);
        if frames == 0 {
            return vec![0.0; buckets];
        }
        let channels = self.clip.channels().max(1);
        (0..buckets)
            .map(|bucket| {
                let start = bucket * frames / buckets;
                let end = ((bucket + 1) * frames / buckets).max(start + 1).min(frames);
                let stride = ((end - start) / 256).max(1);
                let mut peak = 0.0_f32;
                for frame in (start..end).step_by(stride) {
                    for channel in 0..channels {
                        peak = peak.max(self.clip.channel_sample(channel, channels, frame).abs());
                    }
                }
                peak
            })
            .collect()
    }

    /// Bus gain, 0..=2.
    pub const fn gain(&self) -> f32 {
        self.gain
    }

    /// Change the bus gain. A value outside 0..=2 is refused.
    pub fn set_gain(&mut self, gain: f32) -> Result<(), ProjectError> {
        if !gain.is_finite() || !(0.0..=2.0).contains(&gain) {
            return Err(ProjectError::Audio(format!("preview gain {gain}")));
        }
        self.gain = gain;
        Ok(())
    }

    /// Mix the preview into one block. The caller supplies a separate block,
    /// so this never reaches the project master.
    pub fn render_into(&mut self, output: &mut AudioBlock) -> usize {
        if !self.playing {
            return 0;
        }
        let available = self.clip.frames().saturating_sub(self.position);
        let frames = output.frames().min(available);
        if frames == 0 {
            self.playing = false;
            return 0;
        }
        let channels = output.channels();
        for frame in 0..frames {
            let source = self.position + frame;
            for channel in 0..channels {
                output.channel_mut(channel)[frame] +=
                    self.clip.channel_sample(channel, channels, source) * self.gain;
            }
        }
        self.position += frames;
        if self.position >= self.clip.frames() {
            self.playing = false;
        }
        frames
    }
}

/// A real output stream for the preview bus. It writes to the device directly,
/// after the project master, so a preview is not part of the main mix.
pub struct PreviewOutput {
    stream: StreamHandle,
    bus: Arc<Mutex<PreviewBus>>,
}

impl PreviewOutput {
    /// Open the default output and start one file. The file is decoded at the
    /// rate the device negotiated, so its pitch does not change on playback.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, ProjectError> {
        let config =
            CpalDevice::default_config().map_err(|error| ProjectError::Audio(error.to_string()))?;
        let mut bus = PreviewBus::load(path, config.sample_rate)?;
        bus.play();
        let bus = Arc::new(Mutex::new(bus));
        let render_bus = Arc::clone(&bus);

        let stream = CpalDevice::open_default(config, move |block| {
            block.clear();
            if let Ok(mut bus) = render_bus.lock() {
                bus.render_into(block);
            }
        })
        .map_err(|error| ProjectError::Audio(error.to_string()))?;
        Ok(Self { stream, bus })
    }

    /// Replace the previewed file and start it at the device rate.
    pub fn play_file(&self, path: impl AsRef<Path>) -> Result<(), ProjectError> {
        let mut next = PreviewBus::load(path, self.sample_rate())?;
        next.play();
        *self
            .bus
            .lock()
            .map_err(|_| ProjectError::Audio("preview bus lock failed".into()))? = next;
        Ok(())
    }

    /// Stop the preview.
    pub fn stop(&self) {
        if let Ok(mut bus) = self.bus.lock() {
            bus.stop();
        }
    }

    /// True while the preview plays.
    pub fn is_playing(&self) -> bool {
        self.bus.lock().map(|bus| bus.is_playing()).unwrap_or(false)
    }

    /// Set the preview gain.
    pub fn set_gain(&self, gain: f32) -> Result<(), ProjectError> {
        self.bus
            .lock()
            .map_err(|_| ProjectError::Audio("preview bus lock failed".into()))?
            .set_gain(gain)
    }

    /// Negotiated output configuration.
    pub const fn config(&self) -> rustdaw_engine::DeviceConfig {
        self.stream.config()
    }

    /// Sample rate of the open output.
    pub fn sample_rate(&self) -> u32 {
        self.stream.config().sample_rate
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{write_flac, write_mp3, RenderedAudio, WavDepth};
    use crate::{PlaybackSession, Project};
    use rustdaw_engine::graph::Constant;
    use rustdaw_engine::{DeviceConfig, Engine, Lane, LaneSet};
    use rustdaw_sequencer::pattern::{Arrangement, PatternBank};
    use rustdaw_sequencer::tempo::TempoMap;

    const RATE: u32 = 48_000;
    const FRAMES: usize = 512;

    fn temp_folder() -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "rustdaw-samples-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(folder.join("nested")).unwrap();
        folder
    }

    fn tone(frames: usize) -> RenderedAudio {
        RenderedAudio {
            sample_rate: RATE,
            channels: 1,
            frames,
            samples: (0..frames)
                .map(|frame| {
                    (std::f32::consts::TAU * 440.0 * frame as f32 / RATE as f32).sin() * 0.5
                })
                .collect(),
        }
    }

    fn peak(block: &AudioBlock) -> f32 {
        block
            .channel(0)
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    }

    fn session() -> PlaybackSession {
        let config = DeviceConfig::new(RATE, 1, FRAMES).unwrap();
        let mut lanes = LaneSet::new(1, FRAMES).unwrap();
        let mut lane = Lane::new("silent", 1, FRAMES).unwrap();
        lane.add(Constant::new(0.0)).unwrap();
        lanes.add(lane).unwrap();
        let engine = Engine::new(config, lanes, 1).unwrap();
        PlaybackSession::new(
            engine,
            PatternBank::new(),
            Arrangement::new(1).unwrap(),
            TempoMap::new(120.0).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn a_scan_lists_audio_files_and_skips_other_files() {
        let folder = temp_folder();
        let audio = tone(4_800);
        write_flac(folder.join("beep.flac"), &audio).unwrap();
        write_mp3(folder.join("hum.mp3"), &audio, 128).unwrap();
        crate::write_wav(
            folder.join("nested").join("kick.wav"),
            &audio,
            WavDepth::Int16,
        )
        .unwrap();
        std::fs::write(folder.join("notes.txt"), b"not audio").unwrap();
        std::fs::write(folder.join("cover.png"), b"not audio").unwrap();

        let browser = SampleBrowser::new(&folder).unwrap();
        assert_eq!(browser.entries().len(), 3);
        assert_eq!(browser.entries()[0].name, "beep.flac");
        assert_eq!(browser.entries()[1].name, "hum.mp3");
        assert_eq!(browser.entries()[2].name, "kick.wav");
        assert_eq!(browser.entries()[2].extension, "wav");
        assert_eq!(browser.find("kick.wav"), Some(2));
        assert_eq!(browser.find("missing.wav"), None);
        assert!(SampleBrowser::new(folder.join("missing")).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_preview_bus_renders_on_its_own_and_stops_at_the_end() {
        let folder = temp_folder();
        let path = folder.join("hit.wav");
        crate::write_wav(&path, &tone(1_000), WavDepth::Float32).unwrap();
        let browser = SampleBrowser::new(&folder).unwrap();
        let mut preview = browser.preview(0, RATE).unwrap();
        assert!(!preview.is_playing());
        preview.play();
        let mut block = AudioBlock::new(2, FRAMES).unwrap();
        block.clear();
        assert_eq!(preview.render_into(&mut block), FRAMES);
        assert!(preview.is_playing());
        assert!(peak(&block) > 0.1, "the preview was silent");
        let peaks = preview.peaks(48);
        assert_eq!(peaks.len(), 48);
        assert!(peaks.iter().any(|peak| *peak > 0.1));
        assert!(peaks.iter().all(|peak| (0.0..=1.0).contains(peak)));
        block.clear();
        preview.render_into(&mut block);
        assert!(!preview.is_playing());
        assert_eq!(preview.position(), preview.frames());
        preview.set_gain(1.5).unwrap();
        assert!((preview.gain() - 1.5).abs() < 1e-6);
        assert!(preview.set_gain(3.0).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_dragged_file_becomes_a_timeline_clip_and_plays() {
        let folder = temp_folder();
        let path = folder.join("drag.wav");
        crate::write_wav(&path, &tone(24_000), WavDepth::Float32).unwrap();
        let browser = SampleBrowser::new(&folder).unwrap();
        let mut project = Project::new("samples", 120.0).unwrap();
        let id = browser.drag_to_project(&mut project, 0, 0, 96).unwrap();
        assert_eq!(project.audio_clips().len(), 1);
        let clip = &project.audio_clips()[0];
        assert_eq!(clip.id, id);
        assert_eq!(clip.start, 96);
        assert_eq!(clip.track, 0);
        assert_eq!(clip.path, path);
        assert!(clip.length > 0);

        let mut session = session();
        project.apply_to_session(&mut session).unwrap();
        assert_eq!(session.timeline_audio_clips().len(), 1);
        assert_eq!(session.timeline_audio_clips()[0].start_tick, 96);
        session.handle().play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        let mut heard: f32 = 0.0;
        for _ in 0..80 {
            session.render(&mut block).unwrap();
            heard = heard.max(peak(&block));
        }
        assert!(heard > 0.1, "the dragged clip did not play: {heard}");

        let mut preview = browser.preview(0, RATE).unwrap();
        preview.play();
        let mut preview_block = AudioBlock::new(1, FRAMES).unwrap();
        preview_block.clear();
        preview.render_into(&mut preview_block);
        assert!(peak(&preview_block) > 0.1);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
