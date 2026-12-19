//! Versioned project save and load.
//!
//! The reference project format is FLP: unit `FlpLoad` exposes
//! `TFlpChannel` (32 B), the engine has `TFLProjectIntf` (40 B, 38 slots), and
//! `TLoadFlpAction` is the load action. The exact FLP chunk layout is not in
//! the recovered evidence, so this crate writes a documented JSON document
//! instead. The musical model is the same: tempo map, time signatures, loop,
//! metronome, tracks, patterns, clips, markers and regions.
//!
//! `format` and `version` guard the file. A loader reads only the current
//! version and refuses a newer one. Every value is validated before it reaches
//! the runtime model.
//!
//! See `docs/re-notes/11-transport-project.md` section 5.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use rustdaw_playlist::automation::{
    AutomationClip, AutomationMode, AutomationPoint, AutomationTarget, CurveMode,
};
use rustdaw_playlist::{Marker, Region, TimeSigMap, TimeSignature};
use rustdaw_sequencer::note::{Note, NoteSet};
use rustdaw_sequencer::pattern::{Arrangement, Clip, Pattern, PatternBank};
use rustdaw_sequencer::Tick;

use crate::audio_clip::AudioClip;
use crate::loop_points::LoopPoints;
use crate::metronome::Metronome;
use crate::sample_kit::SampleKit;
use crate::transport::Transport;
use crate::ProjectError;

/// Document marker in every project file.
pub const PROJECT_FORMAT: &str = "rustdaw-project";

/// Current document version. Version 1 documents load through the serde
/// defaults for the mixer and plugin fields.
pub const PROJECT_VERSION: u32 = 3;

/// One track in a project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectTrack {
    /// Stable track id.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// Post-fader gain in dB.
    pub gain_db: f32,
    /// Pan, -64..=64.
    pub pan: i8,
    /// Mute flag.
    #[serde(default)]
    pub mute: bool,
    /// Solo flag.
    #[serde(default)]
    pub solo: bool,
    /// Record-arm flag.
    #[serde(default)]
    pub armed: bool,
    /// Instrument name used by playback.
    pub instrument: String,
    /// Optional sample-backed drum machine. When present, it wins over the
    /// built-in instrument name.
    #[serde(default)]
    pub sample_kit: Option<SampleKit>,
}

impl ProjectTrack {
    /// Build a track with unity gain, center pan and a sine instrument.
    pub fn new(id: u32, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            gain_db: 0.0,
            pan: 0,
            mute: false,
            solo: false,
            armed: false,
            instrument: "sine".to_string(),
            sample_kit: None,
        }
    }

    fn validate(&self) -> Result<(), ProjectError> {
        if self.id == 0 {
            return Err(invalid("track id must be at least 1"));
        }
        if self.name.trim().is_empty() {
            return Err(invalid("track name must not be empty"));
        }
        if !self.gain_db.is_finite() || !(-96.0..=24.0).contains(&self.gain_db) {
            return Err(invalid(format!("track {} gain is invalid", self.id)));
        }
        if !(-64..=64).contains(&self.pan) {
            return Err(invalid(format!("track {} pan is invalid", self.id)));
        }
        if self.instrument.trim().is_empty() {
            return Err(invalid(format!("track {} instrument is empty", self.id)));
        }
        if let Some(kit) = &self.sample_kit {
            kit.validate()?;
        }
        Ok(())
    }
}

/// One note in a saved pattern.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NoteData {
    /// MIDI key.
    pub key: u8,
    /// Start tick.
    pub start: Tick,
    /// Length in ticks.
    pub length: Tick,
    /// Engine instrument channel. `None` follows the arrangement clip track.
    #[serde(default)]
    pub track: Option<u32>,
    /// Velocity 0..=127.
    pub velocity: u8,
    /// Pan -64..=64.
    #[serde(default)]
    pub pan: i8,
    /// Pitch in cents.
    #[serde(default)]
    pub pitch: f32,
    /// Color index.
    #[serde(default)]
    pub color: u8,
    /// Slide flag.
    #[serde(default)]
    pub slide: bool,
    /// Portamento flag.
    #[serde(default)]
    pub porta: bool,
    /// Muted flag.
    #[serde(default)]
    pub muted: bool,
}

impl From<&Note> for NoteData {
    fn from(note: &Note) -> Self {
        Self {
            key: note.key,
            start: note.start,
            length: note.length,
            track: note.track,
            velocity: note.velocity,
            pan: note.pan,
            pitch: note.pitch,
            color: note.color,
            slide: note.slide,
            porta: note.porta,
            muted: note.muted,
        }
    }
}

impl NoteData {
    fn to_note(self) -> Result<Note, ProjectError> {
        if self.velocity > 127 {
            return Err(invalid(format!("note velocity {}", self.velocity)));
        }
        if !self.pitch.is_finite() {
            return Err(invalid("note pitch is not finite"));
        }
        if !(-64..=64).contains(&self.pan) {
            return Err(invalid(format!("note pan {}", self.pan)));
        }
        let mut note = Note::new(self.key, self.start, self.length)
            .map_err(|error| invalid(error.to_string()))?;
        note.track = self.track;
        note.velocity = self.velocity;
        note.pan = self.pan;
        note.pitch = self.pitch;
        note.color = self.color;
        note.slide = self.slide;
        note.porta = self.porta;
        note.muted = self.muted;
        Ok(note)
    }
}

/// One saved controller lane.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneData {
    /// MIDI controller number.
    pub controller: u8,
    /// Points in tick order.
    #[serde(default)]
    pub points: Vec<(Tick, u8)>,
}

/// One saved pattern.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatternData {
    /// Stable pattern id.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// Color index.
    #[serde(default)]
    pub color: u8,
    /// Length in ticks.
    pub length: Tick,
    /// Notes in start order.
    #[serde(default)]
    pub notes: Vec<NoteData>,
    /// Controller lanes.
    #[serde(default)]
    pub lanes: Vec<LaneData>,
}

/// One saved clip placement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipData {
    /// Pattern id.
    pub pattern: u32,
    /// Track index.
    pub track: u32,
    /// Start tick.
    pub start: Tick,
    /// Length in ticks.
    pub length: Tick,
    /// First pattern tick shown.
    pub offset: Tick,
}

/// One decoded audio clip on the project timeline.
#[derive(Clone, Debug)]
pub struct ProjectAudioClip {
    /// Stable clip id, at least 1.
    pub id: u64,
    /// Arrangement track index.
    pub track: u32,
    /// First timeline tick.
    pub start: Tick,
    /// Clip length on the timeline.
    pub length: Tick,
    /// First source frame shown.
    pub offset_frames: usize,
    /// Linear clip gain.
    pub gain: f32,
    /// Source file path.
    pub path: PathBuf,
    /// Decoded samples at the project sample rate.
    pub source: Arc<AudioClip>,
}

impl ProjectAudioClip {
    /// Exclusive end tick.
    pub fn end(&self) -> Tick {
        self.start.saturating_add(self.length)
    }
}

/// One saved audio clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioClipData {
    /// Stable clip id.
    pub id: u64,
    /// Source file path.
    pub path: String,
    /// Arrangement track index.
    pub track: u32,
    /// First timeline tick.
    pub start: Tick,
    /// Clip length on the timeline.
    pub length: Tick,
    /// First source frame shown.
    #[serde(default)]
    pub offset_frames: usize,
    /// Linear clip gain.
    #[serde(default = "unity_gain")]
    pub gain: f32,
}

const fn unity_gain() -> f32 {
    1.0
}

/// One saved automation point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AutomationPointData {
    /// Clip-local tick.
    pub tick: Tick,
    /// Point value.
    pub value: f64,
    /// Curve tension.
    #[serde(default)]
    pub tension: f64,
    /// `linear`, `hold` or `curve`.
    #[serde(default = "linear_curve")]
    pub curve: String,
}

fn linear_curve() -> String {
    "linear".to_string()
}

/// One saved automation clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AutomationClipData {
    /// Stable clip id.
    pub id: u64,
    /// Arrangement track index.
    pub track: u32,
    /// Linked parameter id.
    pub parameter: u32,
    /// Display label.
    pub label: String,
    /// First timeline tick.
    pub start: Tick,
    /// Clip length.
    pub length: Tick,
    /// First source tick shown.
    #[serde(default)]
    pub offset: Tick,
    /// `envelope` or `lfo`.
    #[serde(default = "envelope_mode")]
    pub mode: String,
    /// Muted flag.
    #[serde(default)]
    pub muted: bool,
    /// Points in clip-local tick order.
    #[serde(default)]
    pub points: Vec<AutomationPointData>,
}

fn envelope_mode() -> String {
    "envelope".to_string()
}

/// One saved marker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerData {
    /// Timeline tick.
    pub tick: Tick,
    /// Display name.
    pub name: String,
    /// Color index.
    #[serde(default)]
    pub color: u8,
}

/// One saved region.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionData {
    /// First tick.
    pub start: Tick,
    /// Exclusive end tick.
    pub end: Tick,
    /// Display name.
    pub name: String,
    /// Color index.
    #[serde(default)]
    pub color: u8,
}

/// One saved tempo point.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TempoData {
    /// Start tick.
    pub tick: Tick,
    /// Beats per minute.
    pub bpm: f64,
}

/// One saved time-signature change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeSignatureData {
    /// Start tick.
    pub tick: Tick,
    /// Beats per bar.
    pub numerator: u8,
    /// Beat note value.
    pub denominator: u8,
}

/// Saved loop range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopData {
    /// Enabled flag.
    pub enabled: bool,
    /// First tick.
    pub start: Tick,
    /// Exclusive end tick.
    pub end: Tick,
}

impl From<&LoopPoints> for LoopData {
    fn from(loop_points: &LoopPoints) -> Self {
        Self {
            enabled: loop_points.is_enabled(),
            start: loop_points.start(),
            end: loop_points.end(),
        }
    }
}

/// Saved metronome settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MetronomeData {
    /// Enabled flag.
    pub enabled: bool,
    /// Normal level in dB.
    pub level_db: f32,
    /// Accent level in dB.
    pub accent_level_db: f32,
    /// Count-in bars.
    pub count_in_bars: u32,
}

impl From<&Metronome> for MetronomeData {
    fn from(metronome: &Metronome) -> Self {
        Self {
            enabled: metronome.is_enabled(),
            level_db: metronome.level_db(),
            accent_level_db: metronome.accent_level_db(),
            count_in_bars: metronome.count_in_bars(),
        }
    }
}

/// Mixer settings for one track. Fader, pan, mute and solo live on
/// [`ProjectTrack`], so this record only adds the send levels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MixerChannelData {
    /// Track id this strip feeds.
    pub track: u32,
    /// Five send levels, 0.0..=1.0.
    pub sends: [f32; 5],
}

impl Default for MixerChannelData {
    fn default() -> Self {
        Self {
            track: 1,
            sends: [0.0; 5],
        }
    }
}

/// Master-bus settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MasterData {
    /// Output gain in dB, -96..=12.
    pub gain_db: f32,
    /// True when the limiter is in the path.
    pub limiter_enabled: bool,
    /// Limiter ceiling in dB, -30..=0.
    pub limiter_ceiling_db: f32,
}

impl Default for MasterData {
    fn default() -> Self {
        Self {
            gain_db: 0.0,
            limiter_enabled: true,
            limiter_ceiling_db: -0.2,
        }
    }
}

/// The mixer part of a project file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MixerData {
    /// One strip per saved track.
    pub channels: Vec<MixerChannelData>,
    /// Master bus settings.
    pub master: MasterData,
}

/// One hosted plugin reference in the project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PluginReferenceData {
    /// Stable instance id, at least 1.
    pub id: u64,
    /// Display name.
    pub name: String,
    /// Module format: `vst3`, `vst2`, `clap` or `generic`.
    pub kind: String,
    /// Module or bundle path.
    pub path: String,
    /// Track that owns the insert, when it is inserted.
    #[serde(default)]
    pub track: Option<u32>,
    /// Insert slot 0..=7, when it is inserted.
    #[serde(default)]
    pub insert: Option<u8>,
    /// Saved plugin chunk.
    #[serde(default)]
    pub state: Vec<u8>,
}

/// One complete project file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectDocument {
    /// Always `rustdaw-project`.
    pub format: String,
    /// Document version.
    pub version: u32,
    /// Project name.
    pub name: String,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Playhead tick.
    #[serde(default)]
    pub position_tick: Tick,
    /// Tempo map, first point at tick zero.
    pub tempo: Vec<TempoData>,
    /// Time-signature changes, first change at tick zero.
    pub time_signatures: Vec<TimeSignatureData>,
    /// Loop range.
    pub loop_points: LoopData,
    /// Metronome settings.
    pub metronome: MetronomeData,
    /// Track list. The index in this list is the arrangement track.
    pub tracks: Vec<ProjectTrack>,
    /// Patterns.
    #[serde(default)]
    pub patterns: Vec<PatternData>,
    /// Clip placements.
    #[serde(default)]
    pub clips: Vec<ClipData>,
    /// Timeline audio clips.
    #[serde(default)]
    pub audio_clips: Vec<AudioClipData>,
    /// Automation clips.
    #[serde(default)]
    pub automation: Vec<AutomationClipData>,
    /// Point markers.
    #[serde(default)]
    pub markers: Vec<MarkerData>,
    /// Time regions.
    #[serde(default)]
    pub regions: Vec<RegionData>,
    /// Mixer strips and master settings.
    #[serde(default)]
    pub mixer: MixerData,
    /// Hosted plugin references and their saved state.
    #[serde(default)]
    pub plugins: Vec<PluginReferenceData>,
}

/// A live project: the musical model plus its save format.
#[derive(Clone, Debug)]
pub struct Project {
    name: String,
    sample_rate: u32,
    position_tick: Tick,
    tempo: rustdaw_sequencer::tempo::TempoMap,
    time_sig: TimeSigMap,
    loop_points: LoopPoints,
    metronome: Metronome,
    tracks: Vec<ProjectTrack>,
    bank: PatternBank,
    arrangement: Arrangement,
    markers: Vec<Marker>,
    regions: Vec<Region>,
    mixer: MixerData,
    plugins: Vec<PluginReferenceData>,
    audio_clips: Vec<ProjectAudioClip>,
    automations: Vec<AutomationClip>,
    next_audio_clip_id: u64,
    next_automation_id: u64,
}

impl Project {
    /// Build an empty project with one sine track at 48 kHz.
    pub fn new(name: impl Into<String>, bpm: f64) -> Result<Self, ProjectError> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(invalid("project name must not be empty"));
        }
        let tempo = rustdaw_sequencer::tempo::TempoMap::new(bpm)
            .map_err(|error| invalid(error.to_string()))?;
        let tracks = vec![ProjectTrack::new(1, "Track 1")];
        let arrangement = Arrangement::new(1).map_err(|error| invalid(error.to_string()))?;
        let mixer = MixerData {
            channels: vec![MixerChannelData::default()],
            master: MasterData::default(),
        };
        Ok(Self {
            name,
            sample_rate: 48_000,
            position_tick: 0,
            tempo,
            time_sig: TimeSigMap::default(),
            loop_points: LoopPoints::default(),
            metronome: Metronome::new(),
            tracks,
            bank: PatternBank::new(),
            arrangement,
            markers: Vec::new(),
            regions: Vec::new(),
            mixer,
            plugins: Vec::new(),
            audio_clips: Vec::new(),
            automations: Vec::new(),
            next_audio_clip_id: 1,
            next_automation_id: 1,
        })
    }

    /// Project name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Rename the project.
    pub fn set_name(&mut self, name: impl Into<String>) -> Result<(), ProjectError> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(invalid("project name must not be empty"));
        }
        self.name = name;
        Ok(())
    }

    /// Sample rate in Hz.
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Set the sample rate. A rate outside 8 kHz..384 kHz is refused.
    pub fn set_sample_rate(&mut self, rate: u32) -> Result<(), ProjectError> {
        if !(8_000..=384_000).contains(&rate) {
            return Err(ProjectError::InvalidSampleRate(rate));
        }
        self.sample_rate = rate;
        Ok(())
    }

    /// Playhead tick.
    pub const fn position_tick(&self) -> Tick {
        self.position_tick
    }

    /// Move the playhead. A negative tick is refused.
    pub fn set_position_tick(&mut self, tick: Tick) -> Result<(), ProjectError> {
        if tick < 0 {
            return Err(invalid(format!("position {tick} is negative")));
        }
        self.position_tick = tick;
        Ok(())
    }

    /// Tempo map.
    pub const fn tempo(&self) -> &rustdaw_sequencer::tempo::TempoMap {
        &self.tempo
    }

    /// Replace the tempo map.
    pub fn set_tempo_map(&mut self, tempo: rustdaw_sequencer::tempo::TempoMap) {
        self.tempo = tempo;
    }

    /// Time-signature map.
    pub const fn time_signature(&self) -> &TimeSigMap {
        &self.time_sig
    }

    /// Replace the time-signature map.
    pub fn set_time_signature_map(&mut self, time_sig: TimeSigMap) {
        self.time_sig = time_sig;
    }

    /// Add or replace a time signature at a tick.
    pub fn set_time_signature(
        &mut self,
        tick: Tick,
        numerator: u8,
        denominator: u8,
    ) -> Result<(), ProjectError> {
        let signature = TimeSignature::new(numerator, denominator)
            .map_err(|error| invalid(error.to_string()))?;
        self.time_sig
            .set(tick, signature)
            .map_err(|error| invalid(error.to_string()))
    }

    /// Loop range.
    pub const fn loop_points(&self) -> &LoopPoints {
        &self.loop_points
    }

    /// Loop range, for editing.
    pub fn loop_points_mut(&mut self) -> &mut LoopPoints {
        &mut self.loop_points
    }

    /// Metronome settings.
    pub const fn metronome(&self) -> &Metronome {
        &self.metronome
    }

    /// Metronome settings, for editing.
    pub fn metronome_mut(&mut self) -> &mut Metronome {
        &mut self.metronome
    }

    /// Tracks in arrangement order.
    pub fn tracks(&self) -> &[ProjectTrack] {
        &self.tracks
    }

    /// One track, for editing.
    pub fn track_mut(&mut self, index: usize) -> Option<&mut ProjectTrack> {
        self.tracks.get_mut(index)
    }

    /// Every track, for bulk edits such as muting all but one stem.
    pub fn tracks_mut(&mut self) -> &mut [ProjectTrack] {
        &mut self.tracks
    }

    /// Add a track. The arrangement grows with it.
    pub fn add_track(&mut self, name: impl Into<String>) -> Result<usize, ProjectError> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(invalid("track name must not be empty"));
        }
        let id = self.tracks.iter().map(|track| track.id).max().unwrap_or(0) + 1;
        self.tracks.push(ProjectTrack::new(id, name));
        self.arrangement.track_count = self.tracks.len() as u32;
        Ok(self.tracks.len() - 1)
    }

    /// Move one pattern clip by arrangement index.
    pub fn move_clip(&mut self, index: usize, track: u32, start: Tick) -> Result<(), ProjectError> {
        self.arrangement
            .move_clip(index, track, start)
            .map_err(|error| invalid(error.to_string()))
    }

    /// Change one pattern clip's length in ticks.
    pub fn resize_clip(&mut self, index: usize, length: Tick) -> Result<(), ProjectError> {
        self.arrangement
            .resize_clip(index, length)
            .map_err(|error| invalid(error.to_string()))
    }

    /// Split one pattern clip at an internal tick. Returns the right index.
    pub fn split_clip(&mut self, index: usize, at: Tick) -> Result<usize, ProjectError> {
        self.arrangement
            .split_clip(index, at)
            .map_err(|error| invalid(error.to_string()))
    }

    /// Duplicate one pattern clip. Returns the new index.
    pub fn duplicate_clip(
        &mut self,
        index: usize,
        track: u32,
        start: Tick,
    ) -> Result<usize, ProjectError> {
        self.arrangement
            .duplicate_clip(index, track, start)
            .map_err(|error| invalid(error.to_string()))
    }

    /// Merge two adjacent pattern clips.
    pub fn merge_clips(&mut self, left: usize, right: usize) -> Result<(), ProjectError> {
        self.arrangement
            .merge_clips(left, right)
            .map_err(|error| invalid(error.to_string()))
    }

    /// Patterns.
    pub const fn bank(&self) -> &PatternBank {
        &self.bank
    }

    /// Patterns, for editing.
    pub fn bank_mut(&mut self) -> &mut PatternBank {
        &mut self.bank
    }

    /// Clip arrangement.
    pub const fn arrangement(&self) -> &Arrangement {
        &self.arrangement
    }

    /// Clip arrangement, for editing.
    pub fn arrangement_mut(&mut self) -> &mut Arrangement {
        &mut self.arrangement
    }

    /// Point markers.
    pub fn markers(&self) -> &[Marker] {
        &self.markers
    }

    /// Time regions.
    pub fn regions(&self) -> &[Region] {
        &self.regions
    }

    /// Add a marker.
    pub fn add_marker(&mut self, marker: Marker) {
        self.markers.push(marker);
    }

    /// Add a region.
    pub fn add_region(&mut self, region: Region) {
        self.regions.push(region);
    }

    /// Mixer strips and master settings.
    pub const fn mixer(&self) -> &MixerData {
        &self.mixer
    }

    /// Mixer strips and master settings, for editing.
    pub fn mixer_mut(&mut self) -> &mut MixerData {
        &mut self.mixer
    }

    /// Plugin references.
    pub fn plugins(&self) -> &[PluginReferenceData] {
        &self.plugins
    }

    /// Plugin references, for saving live host state.
    pub fn plugins_mut(&mut self) -> &mut [PluginReferenceData] {
        &mut self.plugins
    }

    /// Remove and return one plugin reference. The insert slot is not
    /// cleared by this call; the caller owns the live host.
    pub fn remove_plugin(&mut self, id: u64) -> Option<PluginReferenceData> {
        let index = self.plugins.iter().position(|plugin| plugin.id == id)?;
        Some(self.plugins.remove(index))
    }

    /// Add one plugin reference. The whole project state is checked first, so
    /// an invalid reference is not left behind.
    pub fn add_plugin(&mut self, plugin: PluginReferenceData) -> Result<(), ProjectError> {
        self.plugins.push(plugin);
        if let Err(error) = self.validate() {
            self.plugins.pop();
            return Err(error);
        }
        Ok(())
    }

    /// Decode an audio file at the project sample rate and place it on a
    /// track. The clip length follows the tempo at its start tick.
    pub fn add_audio_clip(
        &mut self,
        track: u32,
        start: Tick,
        path: impl AsRef<Path>,
    ) -> Result<u64, ProjectError> {
        let path = path.as_ref();
        if start < 0 {
            return Err(invalid("audio clip start is negative"));
        }
        if track as usize >= self.tracks.len() {
            return Err(invalid(format!("audio clip uses unknown track {track}")));
        }
        let source = Arc::new(AudioClip::load(path, self.sample_rate)?);
        let seconds_per_tick = self.tempo.ms_per_tick_at(start) / 1_000.0;
        if seconds_per_tick <= 0.0 || !seconds_per_tick.is_finite() {
            return Err(invalid("audio clip has no valid tempo"));
        }
        let length = (source.seconds() / seconds_per_tick).ceil().max(1.0) as Tick;
        let id = self.next_audio_clip_id;
        self.next_audio_clip_id = self.next_audio_clip_id.saturating_add(1);
        self.audio_clips.push(ProjectAudioClip {
            id,
            track,
            start,
            length,
            offset_frames: 0,
            gain: 1.0,
            path: path.to_path_buf(),
            source,
        });
        Ok(id)
    }

    /// Timeline audio clips, in placement order.
    pub fn audio_clips(&self) -> &[ProjectAudioClip] {
        &self.audio_clips
    }

    /// One audio clip, for gain or trim changes.
    pub fn audio_clip_mut(&mut self, id: u64) -> Option<&mut ProjectAudioClip> {
        self.audio_clips.iter_mut().find(|clip| clip.id == id)
    }

    /// Remove one audio clip.
    pub fn remove_audio_clip(&mut self, id: u64) -> Option<ProjectAudioClip> {
        let index = self.audio_clips.iter().position(|clip| clip.id == id)?;
        Some(self.audio_clips.remove(index))
    }

    /// Add an automation clip. Its track is a project track id and gets a new
    /// clip id from the project.
    pub fn add_automation(&mut self, mut clip: AutomationClip) -> Result<u64, ProjectError> {
        if !self.tracks.iter().any(|track| track.id == clip.track) {
            return Err(invalid(format!(
                "automation clip uses unknown track {}",
                clip.track
            )));
        }
        clip.id = self.next_automation_id;
        self.next_automation_id = self.next_automation_id.saturating_add(1);
        let id = clip.id;
        self.automations.push(clip);
        Ok(id)
    }

    /// Automation clips, in insertion order.
    pub fn automation_clips(&self) -> &[AutomationClip] {
        &self.automations
    }

    /// One automation clip, for point editing.
    pub fn automation_mut(&mut self, id: u64) -> Option<&mut AutomationClip> {
        self.automations.iter_mut().find(|clip| clip.id == id)
    }

    /// Automation value for a parameter and project track id at a tick. The
    /// last clip that covers the tick wins. Zero means no active clip.
    pub fn automation_value(&self, track: u32, parameter: u32, tick: Tick) -> f64 {
        self.automations
            .iter()
            .rfind(|clip| {
                clip.track == track
                    && clip.target.parameter == parameter
                    && tick >= clip.start
                    && tick < clip.end()
            })
            .map_or(0.0, |clip| clip.value_at(tick))
    }

    /// Serialize the full project document to bincode.
    pub fn to_binary(&self) -> Result<Vec<u8>, ProjectError> {
        let document = self.document()?;
        bincode::serde::encode_to_vec(&document, bincode::config::standard())
            .map_err(|error| ProjectError::InvalidProject(format!("bincode encode: {error}")))
    }

    /// Load the full project document from bincode.
    pub fn from_binary(bytes: &[u8]) -> Result<Self, ProjectError> {
        let (document, read): (ProjectDocument, usize) =
            bincode::serde::decode_from_slice(bytes, bincode::config::standard()).map_err(
                |error| ProjectError::InvalidProject(format!("bincode decode: {error}")),
            )?;
        if read != bytes.len() {
            return Err(invalid(format!(
                "bincode left {} trailing byte(s)",
                bytes.len() - read
            )));
        }
        Self::from_document(document)
    }

    /// Save the full project as bincode.
    pub fn save_binary(&self, path: impl AsRef<std::path::Path>) -> Result<(), ProjectError> {
        let bytes = self.to_binary()?;
        std::fs::write(path, bytes).map_err(|error| ProjectError::Io(error.to_string()))
    }

    /// Load a full project from a bincode file.
    pub fn load_binary(path: impl AsRef<std::path::Path>) -> Result<Self, ProjectError> {
        let bytes = std::fs::read(path).map_err(|error| ProjectError::Io(error.to_string()))?;
        Self::from_binary(&bytes)
    }

    /// Build a transport that carries this project's tempo, signatures, loop,
    /// metronome and playhead.
    pub fn transport(&self) -> Result<Transport, ProjectError> {
        let bpm = self
            .tempo
            .points()
            .first()
            .map(|point| point.bpm)
            .unwrap_or(120.0);
        let mut transport = Transport::new(self.sample_rate, bpm)?;
        transport.set_tempo_map(self.tempo.clone());
        transport.set_time_signature_map(self.time_sig.clone());
        *transport.loop_points_mut() = self.loop_points;
        transport.set_metronome(self.metronome);
        transport.set_position(self.position_tick)?;
        Ok(transport)
    }

    /// Every timeline audio clip as a session spec, for a live reload.
    pub fn audio_clip_specs(&self) -> Vec<(u32, Tick, crate::TimelineClipSpec)> {
        self.audio_clips
            .iter()
            .map(|clip| {
                (
                    clip.track,
                    clip.start,
                    crate::TimelineClipSpec {
                        path: clip.path.clone(),
                        source: Arc::clone(&clip.source),
                        length_tick: clip.length,
                        offset_frames: clip.offset_frames,
                        gain: clip.gain,
                    },
                )
            })
            .collect()
    }

    /// Apply the project clock, loop, metronome and track strips to a live
    /// session. Call this before the first render.
    pub fn apply_to_session(
        &self,
        session: &mut crate::PlaybackSession,
    ) -> Result<(), ProjectError> {
        session.set_time_signature_map(self.time_sig.clone())?;
        if self.loop_points.is_enabled() {
            session.set_loop(self.loop_points.start(), self.loop_points.end())?;
        } else {
            session.set_loop_enabled(false)?;
        }
        *session.metronome_mut() = self.metronome;
        session.reload_timeline(&self.bank, &self.arrangement)?;
        session.set_navigation(self.markers.clone(), self.regions.clone());
        session.set_automation(
            self.tracks.iter().map(|track| track.id).collect(),
            self.automations.clone(),
        )?;
        for (index, track) in self.tracks.iter().enumerate() {
            session.set_track_strip(
                index as u32,
                crate::TrackStripSettings {
                    gain_db: track.gain_db,
                    pan: track.pan,
                    mute: track.mute,
                    solo: track.solo,
                },
            )?;
        }
        session.set_master_gain_db(self.mixer.master.gain_db)?;
        session.set_master_limiter(
            self.mixer.master.limiter_enabled,
            self.mixer.master.limiter_ceiling_db,
        )?;
        for channel in &self.mixer.channels {
            let Some(index) = self
                .tracks
                .iter()
                .position(|track| track.id == channel.track)
            else {
                continue;
            };
            for (slot, level) in channel.sends.iter().enumerate() {
                session.set_send_level(index as u32, slot, *level)?;
            }
        }
        for clip in &self.audio_clips {
            session.add_audio_clip_source(
                clip.track,
                clip.start,
                crate::session::TimelineClipSpec {
                    path: clip.path.clone(),
                    source: Arc::clone(&clip.source),
                    length_tick: clip.length,
                    offset_frames: clip.offset_frames,
                    gain: clip.gain,
                },
            )?;
        }
        Ok(())
    }

    /// Save the project as pretty JSON.
    pub fn save(&self, path: impl AsRef<std::path::Path>) -> Result<(), ProjectError> {
        let json = self.to_json()?;
        std::fs::write(path, json).map_err(|error| ProjectError::Io(error.to_string()))
    }

    /// Load a project from a JSON file.
    pub fn load(path: impl AsRef<std::path::Path>) -> Result<Self, ProjectError> {
        let json =
            std::fs::read_to_string(path).map_err(|error| ProjectError::Io(error.to_string()))?;
        Self::from_json(&json)
    }

    /// Serialize the project to JSON.
    pub fn to_json(&self) -> Result<String, ProjectError> {
        let document = self.document()?;
        serde_json::to_string_pretty(&document)
            .map_err(|error| ProjectError::InvalidProject(error.to_string()))
    }

    /// Parse a project from JSON and validate every value.
    pub fn from_json(json: &str) -> Result<Self, ProjectError> {
        let document: ProjectDocument = serde_json::from_str(json)
            .map_err(|error| ProjectError::InvalidProject(error.to_string()))?;
        Self::from_document(document)
    }

    /// Snapshot the project into the save format.
    pub fn document(&self) -> Result<ProjectDocument, ProjectError> {
        self.validate()?;
        let tempo = self
            .tempo
            .points()
            .iter()
            .map(|point| TempoData {
                tick: point.tick,
                bpm: point.bpm,
            })
            .collect();
        let time_signatures = self
            .time_sig
            .changes()
            .iter()
            .map(|change| TimeSignatureData {
                tick: change.tick,
                numerator: change.signature.numerator(),
                denominator: change.signature.denominator(),
            })
            .collect();
        let patterns = self
            .bank
            .patterns()
            .iter()
            .map(|pattern| PatternData {
                id: pattern.id,
                name: pattern.name.clone(),
                color: pattern.color,
                length: pattern.length,
                notes: pattern.notes.iter().map(NoteData::from).collect(),
                lanes: pattern
                    .lanes
                    .iter()
                    .map(|lane| LaneData {
                        controller: lane.controller(),
                        points: lane.points().to_vec(),
                    })
                    .collect(),
            })
            .collect();
        let clips = self
            .arrangement
            .clips()
            .iter()
            .map(|clip| ClipData {
                pattern: clip.pattern,
                track: clip.track,
                start: clip.start,
                length: clip.length,
                offset: clip.offset,
            })
            .collect();
        Ok(ProjectDocument {
            format: PROJECT_FORMAT.to_string(),
            version: PROJECT_VERSION,
            name: self.name.clone(),
            sample_rate: self.sample_rate,
            position_tick: self.position_tick,
            tempo,
            time_signatures,
            loop_points: LoopData::from(&self.loop_points),
            metronome: MetronomeData::from(&self.metronome),
            tracks: self.tracks.clone(),
            patterns,
            clips,
            audio_clips: self
                .audio_clips
                .iter()
                .map(|clip| AudioClipData {
                    id: clip.id,
                    path: clip.path.to_string_lossy().into_owned(),
                    track: clip.track,
                    start: clip.start,
                    length: clip.length,
                    offset_frames: clip.offset_frames,
                    gain: clip.gain,
                })
                .collect(),
            automation: self
                .automations
                .iter()
                .map(|clip| AutomationClipData {
                    id: clip.id,
                    track: clip.track,
                    parameter: clip.target.parameter,
                    label: clip.target.label.clone(),
                    start: clip.start,
                    length: clip.length,
                    offset: clip.offset,
                    mode: match clip.mode {
                        AutomationMode::Envelope => "envelope",
                        AutomationMode::Lfo => "lfo",
                    }
                    .to_string(),
                    muted: clip.muted,
                    points: clip
                        .points
                        .iter()
                        .map(|point| AutomationPointData {
                            tick: point.tick,
                            value: point.value,
                            tension: point.tension,
                            curve: point.curve.name().to_string(),
                        })
                        .collect(),
                })
                .collect(),
            markers: self
                .markers
                .iter()
                .map(|marker| MarkerData {
                    tick: marker.tick,
                    name: marker.name.clone(),
                    color: marker.color,
                })
                .collect(),
            regions: self
                .regions
                .iter()
                .map(|region| RegionData {
                    start: region.start,
                    end: region.end,
                    name: region.name.clone(),
                    color: region.color,
                })
                .collect(),
            mixer: self.mixer.clone(),
            plugins: self.plugins.clone(),
        })
    }

    /// Rebuild a project from the save format.
    pub fn from_document(document: ProjectDocument) -> Result<Self, ProjectError> {
        if document.format != PROJECT_FORMAT {
            return Err(invalid(format!("unknown format {:?}", document.format)));
        }
        if document.version == 0 || document.version > PROJECT_VERSION {
            return Err(invalid(format!(
                "version {} is not supported (current {PROJECT_VERSION})",
                document.version
            )));
        }
        if document.name.trim().is_empty() {
            return Err(invalid("project name must not be empty"));
        }
        if !(8_000..=384_000).contains(&document.sample_rate) {
            return Err(ProjectError::InvalidSampleRate(document.sample_rate));
        }
        if document.tracks.is_empty() {
            return Err(invalid("project has no tracks"));
        }
        let mut tempo = None;
        for point in &document.tempo {
            let map = match tempo.take() {
                Some(map) => map,
                None => rustdaw_sequencer::tempo::TempoMap::new(point.bpm)
                    .map_err(|error| invalid(error.to_string()))?,
            };
            let mut map = map;
            map.add(point.tick, point.bpm)
                .map_err(|error| invalid(error.to_string()))?;
            tempo = Some(map);
        }
        let tempo = tempo.ok_or_else(|| invalid("tempo map is empty"))?;

        let mut time_sig = TimeSigMap::default();
        for change in &document.time_signatures {
            let signature = TimeSignature::new(change.numerator, change.denominator)
                .map_err(|error| invalid(error.to_string()))?;
            time_sig
                .set(change.tick, signature)
                .map_err(|error| invalid(error.to_string()))?;
        }

        let mut loop_points =
            LoopPoints::new(document.loop_points.start, document.loop_points.end)?;
        loop_points.set_enabled(document.loop_points.enabled)?;

        let mut metronome = Metronome::new();
        metronome.set_enabled(document.metronome.enabled);
        metronome.set_levels(
            document.metronome.level_db,
            document.metronome.accent_level_db,
        )?;
        metronome.set_count_in_bars(document.metronome.count_in_bars)?;

        let mut ids = std::collections::BTreeSet::new();
        for track in &document.tracks {
            track.validate()?;
            if !ids.insert(track.id) {
                return Err(invalid(format!("duplicate track id {}", track.id)));
            }
        }
        let mut arrangement = Arrangement::new(document.tracks.len() as u32)
            .map_err(|error| invalid(error.to_string()))?;

        let mut bank = PatternBank::new();
        for data in &document.patterns {
            if data.id == 0 {
                return Err(invalid("pattern id must be at least 1"));
            }
            if data.length < 1 {
                return Err(invalid(format!(
                    "pattern {} length is {}",
                    data.id, data.length
                )));
            }
            if data.name.trim().is_empty() {
                return Err(invalid(format!("pattern {} has an empty name", data.id)));
            }
            let mut notes = NoteSet::new();
            for note in &data.notes {
                notes
                    .add(note.to_note()?)
                    .map_err(|error| invalid(error.to_string()))?;
            }
            let mut lanes = Vec::new();
            for lane in &data.lanes {
                let mut controller = rustdaw_sequencer::ControllerLane::new(lane.controller)
                    .map_err(|error| invalid(error.to_string()))?;
                for (tick, value) in &lane.points {
                    controller
                        .add(*tick, *value)
                        .map_err(|error| invalid(error.to_string()))?;
                }
                lanes.push(controller);
            }
            let pattern = Pattern {
                id: data.id,
                name: data.name.clone(),
                color: data.color,
                length: data.length,
                notes,
                lanes,
            };
            bank.insert(pattern)
                .map_err(|error| invalid(error.to_string()))?;
        }

        for data in &document.clips {
            if !bank.contains(data.pattern) {
                return Err(invalid(format!(
                    "clip uses unknown pattern {}",
                    data.pattern
                )));
            }
            let clip = Clip::new(
                data.pattern,
                data.track,
                data.start,
                data.length,
                data.offset,
            )
            .map_err(|error| invalid(error.to_string()))?;
            arrangement
                .add_clip(clip)
                .map_err(|error| invalid(error.to_string()))?;
        }

        let mut audio_clips = Vec::new();
        let mut audio_ids = std::collections::BTreeSet::new();
        for data in &document.audio_clips {
            if data.id == 0 || !audio_ids.insert(data.id) {
                return Err(invalid(format!("audio clip id {} is invalid", data.id)));
            }
            if data.track as usize >= document.tracks.len() {
                return Err(invalid(format!(
                    "audio clip {} uses unknown track {}",
                    data.id, data.track
                )));
            }
            if data.start < 0 || data.length < 1 {
                return Err(invalid(format!(
                    "audio clip {} has an invalid range",
                    data.id
                )));
            }
            if !data.gain.is_finite() || !(0.0..=4.0).contains(&data.gain) {
                return Err(invalid(format!(
                    "audio clip {} has an invalid gain",
                    data.id
                )));
            }
            if data.path.trim().is_empty() {
                return Err(invalid(format!("audio clip {} has an empty path", data.id)));
            }
            let source = Arc::new(AudioClip::load(&data.path, document.sample_rate)?);
            if data.offset_frames >= source.frames() {
                return Err(invalid(format!(
                    "audio clip {} offset is outside its source",
                    data.id
                )));
            }
            audio_clips.push(ProjectAudioClip {
                id: data.id,
                track: data.track,
                start: data.start,
                length: data.length,
                offset_frames: data.offset_frames,
                gain: data.gain,
                path: PathBuf::from(&data.path),
                source,
            });
        }

        let track_ids: std::collections::BTreeSet<u32> =
            document.tracks.iter().map(|track| track.id).collect();
        let mut automations = Vec::new();
        let mut automation_ids = std::collections::BTreeSet::new();
        for data in &document.automation {
            if data.id == 0 || !automation_ids.insert(data.id) {
                return Err(invalid(format!(
                    "automation clip id {} is invalid",
                    data.id
                )));
            }
            if !track_ids.contains(&data.track) {
                return Err(invalid(format!(
                    "automation clip {} uses unknown track {}",
                    data.id, data.track
                )));
            }
            let mode = match data.mode.as_str() {
                "envelope" => AutomationMode::Envelope,
                "lfo" => AutomationMode::Lfo,
                other => {
                    return Err(invalid(format!(
                        "automation clip {} has mode {other:?}",
                        data.id
                    )))
                }
            };
            let target = AutomationTarget::new(data.parameter, &data.label)
                .map_err(|error| invalid(error.to_string()))?;
            let mut clip = AutomationClip::new(
                data.track,
                target,
                data.start,
                data.length,
                data.offset,
                mode,
            )
            .map_err(|error| invalid(error.to_string()))?;
            clip.id = data.id;
            clip.muted = data.muted;
            for point in &data.points {
                let mut automation_point = AutomationPoint::new(point.tick, point.value)
                    .map_err(|error| invalid(error.to_string()))?;
                automation_point.tension = point.tension;
                automation_point.curve = match point.curve.as_str() {
                    "linear" => CurveMode::Linear,
                    "hold" => CurveMode::Hold,
                    "curve" => CurveMode::Curve,
                    other => {
                        return Err(invalid(format!(
                            "automation clip {} has curve {other:?}",
                            data.id
                        )))
                    }
                };
                clip.add_point(automation_point)
                    .map_err(|error| invalid(error.to_string()))?;
            }
            automations.push(clip);
        }

        let mut markers = Vec::new();
        for data in &document.markers {
            markers.push(
                Marker::new(data.tick, &data.name, data.color)
                    .map_err(|error| invalid(error.to_string()))?,
            );
        }
        let mut regions = Vec::new();
        for data in &document.regions {
            regions.push(
                Region::new(data.start, data.end, &data.name, data.color)
                    .map_err(|error| invalid(error.to_string()))?,
            );
        }
        if document.position_tick < 0 {
            return Err(invalid("position is negative"));
        }
        validate_mixer(&document.mixer, &document.tracks)?;
        validate_plugins(&document.plugins, &document.tracks)?;
        Ok(Self {
            name: document.name,
            sample_rate: document.sample_rate,
            position_tick: document.position_tick,
            tempo,
            time_sig,
            loop_points,
            metronome,
            tracks: document.tracks,
            bank,
            arrangement,
            markers,
            regions,
            mixer: document.mixer,
            plugins: document.plugins,
            next_audio_clip_id: audio_ids.iter().copied().max().unwrap_or(0) + 1,
            next_automation_id: automation_ids.iter().copied().max().unwrap_or(0) + 1,
            audio_clips,
            automations,
        })
    }

    /// Check the model against the save rules.
    pub fn validate(&self) -> Result<(), ProjectError> {
        if self.name.trim().is_empty() {
            return Err(invalid("project name must not be empty"));
        }
        if self.tracks.is_empty() {
            return Err(invalid("project has no tracks"));
        }
        let mut ids = std::collections::BTreeSet::new();
        for track in &self.tracks {
            track.validate()?;
            if !ids.insert(track.id) {
                return Err(invalid(format!("duplicate track id {}", track.id)));
            }
        }
        if self.arrangement.track_count != self.tracks.len() as u32 {
            return Err(invalid("arrangement track count does not match the tracks"));
        }
        for pattern in self.bank.patterns() {
            if pattern.length < 1 {
                return Err(invalid(format!(
                    "pattern {} length is {}",
                    pattern.id, pattern.length
                )));
            }
            for note in pattern.notes.iter() {
                if !note.is_valid() {
                    return Err(invalid(format!(
                        "pattern {} has an invalid note",
                        pattern.id
                    )));
                }
            }
        }
        for clip in self.arrangement.clips() {
            if !self.bank.contains(clip.pattern) {
                return Err(invalid(format!(
                    "clip uses unknown pattern {}",
                    clip.pattern
                )));
            }
            if clip.track >= self.arrangement.track_count {
                return Err(invalid(format!("clip uses unknown track {}", clip.track)));
            }
        }
        let mut audio_ids = std::collections::BTreeSet::new();
        for clip in &self.audio_clips {
            if clip.id == 0 || !audio_ids.insert(clip.id) {
                return Err(invalid(format!("audio clip id {} is invalid", clip.id)));
            }
            if clip.track as usize >= self.tracks.len() {
                return Err(invalid(format!(
                    "audio clip {} uses unknown track {}",
                    clip.id, clip.track
                )));
            }
            if clip.start < 0 || clip.length < 1 {
                return Err(invalid(format!(
                    "audio clip {} has an invalid range",
                    clip.id
                )));
            }
            if !clip.gain.is_finite() || !(0.0..=4.0).contains(&clip.gain) {
                return Err(invalid(format!(
                    "audio clip {} has an invalid gain",
                    clip.id
                )));
            }
            if clip.offset_frames >= clip.source.frames() {
                return Err(invalid(format!(
                    "audio clip {} offset is outside its source",
                    clip.id
                )));
            }
        }
        let track_ids: std::collections::BTreeSet<u32> =
            self.tracks.iter().map(|track| track.id).collect();
        let mut automation_ids = std::collections::BTreeSet::new();
        for clip in &self.automations {
            if clip.id == 0 || !automation_ids.insert(clip.id) {
                return Err(invalid(format!(
                    "automation clip id {} is invalid",
                    clip.id
                )));
            }
            if !track_ids.contains(&clip.track) {
                return Err(invalid(format!(
                    "automation clip {} uses unknown track {}",
                    clip.id, clip.track
                )));
            }
            if clip.start < 0 || clip.length < 1 {
                return Err(invalid(format!(
                    "automation clip {} has an invalid range",
                    clip.id
                )));
            }
            if clip.points.len() < clip.mode.minimum_points() {
                return Err(invalid(format!(
                    "automation clip {} has too few points",
                    clip.id
                )));
            }
            for point in &clip.points {
                if point.tick < 0 || point.tick >= clip.length || !point.value.is_finite() {
                    return Err(invalid(format!(
                        "automation clip {} has an invalid point",
                        clip.id
                    )));
                }
            }
        }
        for marker in &self.markers {
            Marker::new(marker.tick, &marker.name, marker.color)
                .map_err(|error| invalid(error.to_string()))?;
        }
        for region in &self.regions {
            Region::new(region.start, region.end, &region.name, region.color)
                .map_err(|error| invalid(error.to_string()))?;
        }
        if self.position_tick < 0 {
            return Err(invalid("position is negative"));
        }
        validate_mixer(&self.mixer, &self.tracks)?;
        validate_plugins(&self.plugins, &self.tracks)?;
        Ok(())
    }
}

fn validate_mixer(mixer: &MixerData, tracks: &[ProjectTrack]) -> Result<(), ProjectError> {
    let track_ids: std::collections::BTreeSet<u32> = tracks.iter().map(|track| track.id).collect();
    let mut seen = std::collections::BTreeSet::new();
    for channel in &mixer.channels {
        if !track_ids.contains(&channel.track) {
            return Err(invalid(format!(
                "mixer strip uses unknown track {}",
                channel.track
            )));
        }
        if !seen.insert(channel.track) {
            return Err(invalid(format!(
                "duplicate mixer strip for track {}",
                channel.track
            )));
        }
        if channel
            .sends
            .iter()
            .any(|send| !send.is_finite() || !(0.0..=1.0).contains(send))
        {
            return Err(invalid(format!(
                "mixer strip {} has an invalid send",
                channel.track
            )));
        }
    }
    if !mixer.master.gain_db.is_finite() || !(-96.0..=12.0).contains(&mixer.master.gain_db) {
        return Err(invalid("master gain is invalid"));
    }
    if !mixer.master.limiter_ceiling_db.is_finite()
        || !(-30.0..=0.0).contains(&mixer.master.limiter_ceiling_db)
    {
        return Err(invalid("limiter ceiling is invalid"));
    }
    Ok(())
}

fn validate_plugins(
    plugins: &[PluginReferenceData],
    tracks: &[ProjectTrack],
) -> Result<(), ProjectError> {
    const MAX_STATE_BYTES: usize = 16 * 1024 * 1024;
    let track_ids: std::collections::BTreeSet<u32> = tracks.iter().map(|track| track.id).collect();
    let mut ids = std::collections::BTreeSet::new();
    for plugin in plugins {
        if plugin.id == 0 || !ids.insert(plugin.id) {
            return Err(invalid(format!("plugin id {} is invalid", plugin.id)));
        }
        if plugin.name.trim().is_empty() || plugin.path.trim().is_empty() {
            return Err(invalid(format!(
                "plugin {} has an empty name or path",
                plugin.id
            )));
        }
        if !matches!(plugin.kind.as_str(), "vst3" | "vst2" | "clap" | "generic") {
            return Err(invalid(format!(
                "plugin {} has unknown kind {:?}",
                plugin.id, plugin.kind
            )));
        }
        if let Some(track) = plugin.track {
            if !track_ids.contains(&track) {
                return Err(invalid(format!(
                    "plugin {} uses unknown track {track}",
                    plugin.id
                )));
            }
        }
        if let Some(insert) = plugin.insert {
            if insert > 7 {
                return Err(invalid(format!(
                    "plugin {} insert slot {insert} is outside 0..=7",
                    plugin.id
                )));
            }
        }
        if plugin.state.len() > MAX_STATE_BYTES {
            return Err(invalid(format!(
                "plugin {} state is larger than {MAX_STATE_BYTES} bytes",
                plugin.id
            )));
        }
    }
    Ok(())
}

fn invalid(message: impl Into<String>) -> ProjectError {
    ProjectError::InvalidProject(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustdaw_sequencer::note::Note;
    use rustdaw_sequencer::BAR_TICKS;

    fn project() -> Project {
        let mut project = Project::new("demo", 120.0).unwrap();
        project.add_track("Bass").unwrap();
        project.bank_mut().create("clip", 1).unwrap();
        let pattern = project.bank_mut().get_mut(1).unwrap();
        pattern.notes.add(Note::new(60, 0, 24).unwrap()).unwrap();
        pattern.notes.add(Note::new(64, 48, 24).unwrap()).unwrap();
        project
            .arrangement_mut()
            .add_clip(Clip::new(1, 0, 0, BAR_TICKS, 0).unwrap())
            .unwrap();
        project.add_marker(Marker::new(0, "Intro", 1).unwrap());
        project.add_region(Region::new(0, 384, "Verse", 2).unwrap());
        project.set_position_tick(96).unwrap();
        project
    }

    #[test]
    fn a_project_round_trips_through_json() {
        let mut project = project();
        project.metronome_mut().set_enabled(true);
        project.metronome_mut().set_levels(-8.0, -4.0).unwrap();
        project.metronome_mut().set_count_in_bars(1).unwrap();
        project.loop_points_mut().set(48, 336).unwrap();
        project.loop_points_mut().set_enabled(true).unwrap();
        project
            .bank_mut()
            .get_mut(1)
            .unwrap()
            .lane_mut(1)
            .unwrap()
            .add(12, 64)
            .unwrap();
        let json = project.to_json().unwrap();
        assert!(json.contains("\"format\": \"rustdaw-project\""));
        assert!(json.contains("\"version\": 3"));
        let loaded = Project::from_json(&json).unwrap();

        assert_eq!(loaded.name(), "demo");
        assert_eq!(loaded.sample_rate(), 48_000);
        assert_eq!(loaded.position_tick(), 96);
        assert_eq!(loaded.tracks(), project.tracks());
        assert_eq!(loaded.bank().len(), 1);
        assert_eq!(loaded.bank().get(1).unwrap().notes.len(), 2);
        assert_eq!(
            loaded.bank().get(1).unwrap().lane(1).unwrap().value_at(12),
            Some(64)
        );
        assert_eq!(loaded.arrangement().clips().len(), 1);
        assert_eq!(loaded.markers(), project.markers());
        assert_eq!(loaded.regions(), project.regions());
        assert!(loaded.loop_points().is_enabled());
        assert_eq!(loaded.loop_points(), project.loop_points());
        assert!(loaded.metronome().is_enabled());
        assert_eq!(loaded.metronome().count_in_bars(), 1);
        assert_eq!(loaded.tempo().points(), project.tempo().points());
    }

    #[test]
    fn a_project_round_trips_through_bincode_with_mixer_and_plugins() {
        let mut project = project();
        project.tracks[0].gain_db = -6.0;
        project.tracks[0].pan = -12;
        project.tracks[1].pan = 20;
        project.tracks[1].solo = true;
        project.mixer_mut().channels.push(MixerChannelData {
            track: 2,
            sends: [0.1, 0.2, 0.0, 0.0, 0.0],
        });
        project.mixer_mut().master.gain_db = -2.0;
        project.mixer_mut().master.limiter_ceiling_db = -0.2;
        project
            .add_plugin(PluginReferenceData {
                id: 7,
                name: "Test Gain".to_string(),
                kind: "vst3".to_string(),
                path: "C:/plugins/Test Gain.vst3".to_string(),
                track: Some(1),
                insert: Some(0),
                state: vec![1, 2, 3, 4],
            })
            .unwrap();

        let bytes = project.to_binary().unwrap();
        assert!(!bytes.is_empty());
        let loaded = Project::from_binary(&bytes).unwrap();
        assert_eq!(loaded.document().unwrap(), project.document().unwrap());
        assert_eq!(loaded.mixer(), project.mixer());
        assert_eq!(loaded.plugins(), project.plugins());

        let path = std::env::temp_dir().join(format!(
            "rustdaw-project-{}-{}.bin",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        project.save_binary(&path).unwrap();
        let from_file = Project::load_binary(&path).unwrap();
        assert_eq!(from_file.document().unwrap(), project.document().unwrap());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn audio_clips_and_automation_round_trip_with_the_project() {
        let path = std::env::temp_dir().join(format!(
            "rustdaw-project-clip-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let audio = crate::RenderedAudio {
            sample_rate: 48_000,
            channels: 1,
            frames: 4_800,
            samples: vec![0.5; 4_800],
        };
        crate::write_wav(&path, &audio, crate::WavDepth::Float32).unwrap();

        let mut project = project();
        let id = project.add_audio_clip(1, 0, &path).unwrap();
        assert_eq!(project.audio_clips().len(), 1);
        assert_eq!(project.audio_clips()[0].id, id);

        let mut automation = AutomationClip::new(
            1,
            AutomationTarget::new(3, "Gain").unwrap(),
            0,
            48,
            0,
            AutomationMode::Envelope,
        )
        .unwrap();
        automation
            .add_point(AutomationPoint::new(0, 0.25).unwrap())
            .unwrap();
        automation
            .add_point(AutomationPoint::new(24, 1.0).unwrap())
            .unwrap();
        project.add_automation(automation).unwrap();

        let loaded = Project::from_binary(&project.to_binary().unwrap()).unwrap();
        assert_eq!(loaded.audio_clips().len(), 1);
        assert_eq!(loaded.audio_clips()[0].source.frames(), 4_800);
        assert_eq!(loaded.audio_clips()[0].path, path);
        assert_eq!(loaded.automation_clips().len(), 1);
        assert!((loaded.automation_value(1, 3, 12) - 0.625).abs() < 1e-9);
        assert_eq!(loaded.document().unwrap(), project.document().unwrap());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn invalid_mixer_and_plugin_state_is_refused() {
        let mut project = project();
        project.mixer_mut().channels[0].sends[0] = 1.5;
        assert!(project.validate().is_err());
        project.mixer_mut().channels[0].sends[0] = 0.0;

        let before = project.plugins().len();
        assert!(project
            .add_plugin(PluginReferenceData {
                id: 1,
                name: "Bad".to_string(),
                kind: "au".to_string(),
                path: "x".to_string(),
                track: None,
                insert: None,
                state: Vec::new(),
            })
            .is_err());
        assert_eq!(project.plugins().len(), before);

        project.mixer_mut().channels[0].track = 99;
        assert!(project.validate().is_err());
    }

    #[test]
    fn a_project_saves_and_loads_from_a_file() {
        let project = project();
        let path = std::env::temp_dir().join(format!(
            "rustdaw-project-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        project.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.len() > 100);
        let loaded = Project::load(&path).unwrap();
        assert_eq!(loaded.name(), "demo");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_wrong_format_version_or_pattern_is_refused() {
        let document = project().document().unwrap();
        let mut wrong_format = document.clone();
        wrong_format.format = "other".into();
        assert!(Project::from_document(wrong_format).is_err());
        let mut older = document.clone();
        older.version = 1;
        assert!(Project::from_document(older).is_ok());
        let mut newer = document.clone();
        newer.version = 4;
        assert!(Project::from_document(newer).is_err());
        let mut missing_pattern = document.clone();
        missing_pattern.clips[0].pattern = 99;
        assert!(Project::from_document(missing_pattern).is_err());
        let mut bad_loop = document.clone();
        bad_loop.loop_points.start = 400;
        bad_loop.loop_points.end = 400;
        assert!(Project::from_document(bad_loop).is_err());
        let mut duplicate_track = document;
        duplicate_track.tracks[1].id = 1;
        assert!(Project::from_document(duplicate_track).is_err());
    }

    #[test]
    fn bad_track_values_and_bad_notes_are_refused() {
        let mut pan_project = project();
        pan_project.tracks[0].pan = 100;
        assert!(pan_project.validate().is_err());
        let mut gain_project = project();
        gain_project.tracks[0].gain_db = f32::NAN;
        assert!(gain_project.validate().is_err());
        let mut note_project = project();
        note_project
            .bank_mut()
            .get_mut(1)
            .unwrap()
            .notes
            .get_mut(0)
            .unwrap()
            .length = 0;
        assert!(note_project.validate().is_err());
    }

    #[test]
    fn the_transport_carries_the_saved_clock() {
        let project = project();
        let transport = project.transport().unwrap();
        assert_eq!(transport.sample_rate(), 48_000);
        assert_eq!(transport.position_tick(), 96);
        assert_eq!(transport.tempo().points(), project.tempo().points());
        assert_eq!(
            transport.time_signature().changes(),
            project.time_signature().changes()
        );
    }

    #[test]
    fn a_clip_needs_a_known_track_and_pattern() {
        let mut project = project();
        project.arrangement_mut().track_count = 1;
        assert!(project.validate().is_err());
        assert!(project
            .arrangement_mut()
            .add_clip(Clip::new(1, 1, 0, 96, 0).unwrap())
            .is_err());
    }
}
