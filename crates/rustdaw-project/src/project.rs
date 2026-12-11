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

use serde::{Deserialize, Serialize};

use rustdaw_playlist::{Marker, Region, TimeSigMap, TimeSignature};
use rustdaw_sequencer::note::{Note, NoteSet};
use rustdaw_sequencer::pattern::{Arrangement, Clip, Pattern, PatternBank};
use rustdaw_sequencer::Tick;

use crate::loop_points::LoopPoints;
use crate::metronome::Metronome;
use crate::transport::Transport;
use crate::ProjectError;

/// Document marker in every project file.
pub const PROJECT_FORMAT: &str = "rustdaw-project";

/// Current document version.
pub const PROJECT_VERSION: u32 = 1;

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
}

impl From<&Note> for NoteData {
    fn from(note: &Note) -> Self {
        Self {
            key: note.key,
            start: note.start,
            length: note.length,
            velocity: note.velocity,
            pan: note.pan,
            pitch: note.pitch,
            color: note.color,
            slide: note.slide,
            porta: note.porta,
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
        note.velocity = self.velocity;
        note.pan = self.pan;
        note.pitch = self.pitch;
        note.color = self.color;
        note.slide = self.slide;
        note.porta = self.porta;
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
    /// Point markers.
    #[serde(default)]
    pub markers: Vec<MarkerData>,
    /// Time regions.
    #[serde(default)]
    pub regions: Vec<RegionData>,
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
        })
    }

    /// Rebuild a project from the save format.
    pub fn from_document(document: ProjectDocument) -> Result<Self, ProjectError> {
        if document.format != PROJECT_FORMAT {
            return Err(invalid(format!("unknown format {:?}", document.format)));
        }
        if document.version != PROJECT_VERSION {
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
        Ok(())
    }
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
        assert!(json.contains("\"version\": 1"));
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
        let mut newer = document.clone();
        newer.version = 2;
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
