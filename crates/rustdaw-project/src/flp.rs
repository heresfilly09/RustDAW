//! FL Studio project import.
//!
//! An FLP file is a `FLhd` header chunk and one `FLdt` event chunk. The event
//! id byte selects the value size: byte, word, dword or a variable-length
//! block. FL Studio 2026 writes id 172 as an escape for a four-byte id. This
//! reader follows the public chunk grammar, converts the common musical
//! events, and keeps plugin names as references. It does not decode plugin
//! state or audio-clip bodies.
//!
//! Imported values:
//! - tempo (event 156, with the old 66 + 93 fallback)
//! - pattern names, lengths and 24-byte note records (193, 164, 224)
//! - channel names, volume and pan (192, 219, 72 and 73)
//! - playlist pattern clips (233, 32-byte records)
//! - plugin display names (201 and 203) on their channel
//!
//! See `docs/re-notes/11-transport-project.md` and the public FLP format
//! references for the chunk and record layouts.

use std::path::Path;

use rustdaw_sequencer::note::Note;
use rustdaw_sequencer::pattern::Clip;
use rustdaw_sequencer::{Tick, BAR_TICKS, PPQ};

use crate::{MixerChannelData, PluginReferenceData, Project, ProjectError};

/// A parsed FLP project and the parts that were skipped.
#[derive(Clone, Debug)]
pub struct FlpImport {
    /// The imported project.
    pub project: Project,
    /// Non-fatal problems, such as an unknown channel clip.
    pub warnings: Vec<String>,
}

/// Read and import one `.flp` file.
pub fn import_flp(path: impl AsRef<Path>) -> Result<FlpImport, ProjectError> {
    let path = path.as_ref();
    let bytes = std::fs::read(path)
        .map_err(|error| ProjectError::Flp(format!("{}: {error}", path.display())))?;
    import_flp_bytes(&bytes)
}

/// Import one FLP image from memory.
pub fn import_flp_bytes(bytes: &[u8]) -> Result<FlpImport, ProjectError> {
    let header = Header::parse(bytes)?;
    let events = parse_events(bytes, header.data_start, header.data_end)?;
    let mut raw = RawProject::default();
    raw.read(&events, header.ppq)?;
    raw.finish(header.channels)
}

#[derive(Clone, Copy, Debug)]
struct Header {
    channels: u16,
    ppq: u16,
    data_start: usize,
    data_end: usize,
}

impl Header {
    fn parse(bytes: &[u8]) -> Result<Self, ProjectError> {
        if bytes.len() < 22 || &bytes[..4] != b"FLhd" {
            return Err(ProjectError::Flp("missing FLhd header".into()));
        }
        let header_len = read_u32(bytes, 4)? as usize;
        if header_len != 6 || bytes.len() < 22 {
            return Err(ProjectError::Flp(format!(
                "unsupported FLhd length {header_len}"
            )));
        }
        let format = read_u16(bytes, 8)?;
        if format != 0 {
            return Err(ProjectError::Flp(format!(
                "only song projects are supported, format is {format}"
            )));
        }
        let channels = read_u16(bytes, 10)?;
        let ppq = read_u16(bytes, 12)?;
        if &bytes[14..18] != b"FLdt" {
            return Err(ProjectError::Flp("missing FLdt data chunk".into()));
        }
        let data_len = read_u32(bytes, 18)? as usize;
        let data_start: usize = 22;
        let data_end = data_start
            .checked_add(data_len)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| ProjectError::Flp("FLdt length runs past the file".into()))?;
        Ok(Self {
            channels,
            ppq: if ppq == 0 { PPQ as u16 } else { ppq },
            data_start,
            data_end,
        })
    }
}

#[derive(Clone, Debug)]
struct Event {
    id: u32,
    value: Vec<u8>,
}

fn parse_events(bytes: &[u8], mut cursor: usize, end: usize) -> Result<Vec<Event>, ProjectError> {
    let mut events = Vec::new();
    while cursor < end {
        let id = bytes[cursor];
        cursor += 1;
        let (id, class) = if id == 172 {
            if cursor + 4 > end {
                return Err(ProjectError::Flp("truncated extended event id".into()));
            }
            let id = read_u32(bytes, cursor)?;
            cursor += 4;
            (id, (id >> 28) as u8)
        } else {
            (u32::from(id), (id >> 6) & 3)
        };
        let size = match class & 3 {
            0 => 1,
            1 => 2,
            2 => 4,
            _ => read_varint(bytes, &mut cursor, end)?,
        };
        let next = cursor
            .checked_add(size)
            .filter(|next| *next <= end)
            .ok_or_else(|| ProjectError::Flp(format!("event {id} runs past the chunk")))?;
        events.push(Event {
            id,
            value: bytes[cursor..next].to_vec(),
        });
        cursor = next;
    }
    Ok(events)
}

fn read_varint(bytes: &[u8], cursor: &mut usize, end: usize) -> Result<usize, ProjectError> {
    let mut value = 0usize;
    let mut shift = 0u32;
    for _ in 0..5 {
        if *cursor >= end {
            return Err(ProjectError::Flp("truncated variable length".into()));
        }
        let byte = bytes[*cursor];
        *cursor += 1;
        value |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
    }
    Err(ProjectError::Flp("variable length is too long".into()))
}

#[derive(Clone, Debug, Default)]
struct RawChannel {
    name: String,
    volume: u32,
    pan: i32,
    plugin: String,
    wrapper_flags: u32,
    wrapper_slot: u32,
}

#[derive(Clone, Debug)]
struct RawNote {
    position: u32,
    channel: u16,
    length: u32,
    key: u16,
    velocity: u8,
    pan: u8,
    slide: bool,
}

#[derive(Clone, Debug, Default)]
struct RawPattern {
    id: u16,
    name: String,
    length: u32,
    notes: Vec<RawNote>,
}

#[derive(Clone, Copy, Debug)]
struct RawClip {
    position: u32,
    item_index: u16,
    length: u32,
    track: u16,
    flags: u16,
    offset: u32,
}

#[derive(Default)]
struct RawProject {
    title: String,
    tempo_milli: Option<u32>,
    tempo_whole: Option<u16>,
    tempo_fraction: Option<u16>,
    channels: Vec<RawChannel>,
    patterns: Vec<RawPattern>,
    clips: Vec<RawClip>,
    current_channel: Option<usize>,
    current_pattern: Option<usize>,
}

impl RawProject {
    fn read(&mut self, events: &[Event], ppq: u16) -> Result<(), ProjectError> {
        for event in events {
            match event.id {
                66 => self.tempo_whole = Some(read_u16(&event.value, 0)?),
                93 => self.tempo_fraction = Some(read_u16(&event.value, 0)?),
                64 => {
                    let index = usize::from(read_u16(&event.value, 0)?);
                    while self.channels.len() <= index {
                        self.channels.push(RawChannel::default());
                    }
                    self.current_channel = Some(index);
                }
                192 => {
                    if let Some(channel) = self.current_channel {
                        let name = decode_text(&event.value);
                        if !name.trim().is_empty() {
                            self.channels[channel].name = name;
                        }
                    }
                }
                219 => {
                    if let Some(channel) = self.current_channel {
                        if event.value.len() >= 8 {
                            let pan = read_i32(&event.value, 0)?;
                            let volume = read_u32(&event.value, 4)?;
                            self.channels[channel].pan = pan;
                            self.channels[channel].volume = volume;
                        }
                    }
                }
                72 => {
                    if let Some(channel) = self.current_channel {
                        let volume = u32::from(read_u16(&event.value, 0)?);
                        self.channels[channel].volume = volume * 10_000 / 128;
                    }
                }
                73 => {
                    if let Some(channel) = self.current_channel {
                        let pan = i32::from(read_u16(&event.value, 0)?);
                        self.channels[channel].pan = pan * 12_800 / 128 - 6_400;
                    }
                }
                201 | 203 => {
                    if let Some(channel) = self.current_channel {
                        let plugin = decode_text(&event.value);
                        if !plugin.trim().is_empty() {
                            self.channels[channel].plugin = plugin;
                        }
                    }
                }
                212 => {
                    if let Some(channel) = self.current_channel {
                        if event.value.len() >= 24 {
                            self.channels[channel].wrapper_slot = read_u32(&event.value, 4)?;
                            self.channels[channel].wrapper_flags = read_u32(&event.value, 16)?;
                        }
                    }
                }
                65 => {
                    let id = read_u16(&event.value, 0)?;
                    self.patterns.push(RawPattern {
                        id,
                        ..RawPattern::default()
                    });
                    self.current_pattern = Some(self.patterns.len() - 1);
                }
                193 => {
                    if let Some(pattern) = self.current_pattern {
                        let name = decode_text(&event.value);
                        if !name.trim().is_empty() {
                            self.patterns[pattern].name = name;
                        }
                    }
                }
                164 => {
                    if let Some(pattern) = self.current_pattern {
                        self.patterns[pattern].length = scale_tick(read_u32(&event.value, 0)?, ppq);
                    }
                }
                224 => {
                    if let Some(pattern) = self.current_pattern {
                        let notes = read_notes(&event.value, ppq)?;
                        self.patterns[pattern].notes.extend(notes);
                    }
                }
                233 => self.clips.extend(read_clips(&event.value, ppq)?),
                156 => self.tempo_milli = Some(read_u32(&event.value, 0)?),
                194 => {
                    let title = decode_text(&event.value);
                    if !title.trim().is_empty() {
                        self.title = title;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn finish(self, header_channels: u16) -> Result<FlpImport, ProjectError> {
        let bpm = self
            .tempo_milli
            .map(|milli| f64::from(milli) / 1_000.0)
            .or_else(|| {
                self.tempo_whole.map(|whole| {
                    f64::from(whole) + f64::from(self.tempo_fraction.unwrap_or(0)) / 1_000.0
                })
            })
            .unwrap_or(120.0)
            .clamp(20.0, 999.0);
        let mut project = Project::new(
            if self.title.trim().is_empty() {
                "Imported FLP"
            } else {
                self.title.trim()
            },
            bpm,
        )?;
        let channel_count = self.channels.len().max(1);
        let playlist_tracks = self
            .clips
            .iter()
            .map(|clip| usize::from(clip.track) + 1)
            .max()
            .unwrap_or(0);
        let track_count = channel_count
            .max(playlist_tracks)
            .max(usize::from(header_channels));
        for index in 1..track_count {
            project.add_track(format!("Track {}", index + 1))?;
        }
        for (index, channel) in self.channels.iter().enumerate() {
            if let Some(track) = project.track_mut(index) {
                if !channel.name.trim().is_empty() {
                    track.name = channel.name.clone();
                }
                track.gain_db = channel_gain(channel.volume);
                track.pan = channel_pan(channel.pan);
                track.instrument = if channel.plugin.is_empty() {
                    "sine".to_string()
                } else {
                    channel.plugin.clone()
                };
            }
            if let Some(channel_data) = project.mixer_mut().channels.get_mut(index) {
                channel_data.track = index as u32 + 1;
            } else {
                project.mixer_mut().channels.push(MixerChannelData {
                    track: index as u32 + 1,
                    sends: [0.0; 5],
                });
            }
        }
        let mut warnings = Vec::new();
        let mut pattern_ids = std::collections::BTreeMap::new();
        for pattern in &self.patterns {
            let bars =
                ((pattern.length as Tick + BAR_TICKS - 1) / BAR_TICKS).clamp(1, 1_024) as u32;
            let name = if pattern.name.trim().is_empty() {
                format!("Pattern {}", pattern.id)
            } else {
                pattern.name.clone()
            };
            let id = project
                .bank_mut()
                .create(name, bars)
                .map_err(|error| ProjectError::Flp(error.to_string()))?;
            pattern_ids.insert(pattern.id, id);
            let pattern_data = project.bank_mut().get_mut(id).expect("new pattern");
            for raw in &pattern.notes {
                if raw.key > 127 {
                    warnings.push(format!("pattern {} note key {}", pattern.id, raw.key));
                    continue;
                }
                let length = Tick::from(raw.length.max(1));
                let Ok(mut note) = Note::new(raw.key as u8, Tick::from(raw.position), length)
                else {
                    warnings.push(format!("pattern {} has an invalid note", pattern.id));
                    continue;
                };
                note.velocity = raw.velocity.clamp(1, 127);
                note.pan = (i16::from(raw.pan) - 64).clamp(-64, 64) as i8;
                note.slide = raw.slide;
                if usize::from(raw.channel) < track_count {
                    note.track = Some(u32::from(raw.channel));
                }
                if pattern_data.notes.add(note).is_err() {
                    warnings.push(format!(
                        "pattern {} dropped an overlapping note",
                        pattern.id
                    ));
                }
            }
        }
        for (index, clip) in self.clips.iter().enumerate() {
            if clip.flags & 0x2000 != 0 {
                continue;
            }
            if clip.item_index <= 20_480 {
                warnings.push(format!(
                    "clip {} plays channel {} and was skipped",
                    index + 1,
                    clip.item_index
                ));
                continue;
            }
            let fl_pattern = clip.item_index - 20_480;
            let Some(pattern) = pattern_ids.get(&fl_pattern).copied() else {
                warnings.push(format!(
                    "clip {} uses missing pattern {fl_pattern}",
                    index + 1
                ));
                continue;
            };
            let track = u32::from(clip.track);
            let start = Tick::from(clip.position);
            let length = Tick::from(clip.length.max(1));
            let offset = if clip.offset == u32::MAX {
                0
            } else {
                Tick::from(clip.offset)
            };
            let Ok(clip) = Clip::new(pattern, track, start, length, offset) else {
                warnings.push(format!("clip {} has an invalid range", index + 1));
                continue;
            };
            if project.arrangement_mut().add_clip(clip).is_err() {
                warnings.push(format!(
                    "clip {} overlaps another clip on track {}",
                    index + 1,
                    track
                ));
            }
        }
        let mut next_plugin = 1_u64;
        for (index, channel) in self.channels.iter().enumerate() {
            if channel.plugin.trim().is_empty() {
                continue;
            }
            let track = project
                .tracks()
                .get(index)
                .map(|saved| saved.id)
                .unwrap_or(index as u32 + 1);
            let insert = (channel.wrapper_flags & 0x10 == 0 && channel.wrapper_slot > 0)
                .then_some(channel.wrapper_slot.min(7) as u8);
            project
                .add_plugin(PluginReferenceData {
                    id: next_plugin,
                    name: channel.plugin.clone(),
                    kind: "generic".to_string(),
                    path: format!("flp:{}", channel.plugin),
                    track: Some(track),
                    insert,
                    state: Vec::new(),
                })
                .map_err(|error| ProjectError::Flp(error.to_string()))?;
            next_plugin += 1;
        }
        Ok(FlpImport { project, warnings })
    }
}

fn read_notes(bytes: &[u8], ppq: u16) -> Result<Vec<RawNote>, ProjectError> {
    let mut notes = Vec::new();
    for record in bytes.chunks_exact(24) {
        let position = scale_tick(read_u32(record, 0)?, ppq);
        let flags = read_u16(record, 4)?;
        let channel = read_u16(record, 6)?;
        let length = scale_tick(read_u32(record, 8)?, ppq);
        let key = read_u16(record, 12)?;
        let _group = read_u16(record, 14)?;
        let pan = record[20];
        let velocity = record[21];
        notes.push(RawNote {
            position,
            channel,
            length,
            key,
            velocity,
            pan,
            slide: flags & 8 != 0,
        });
    }
    Ok(notes)
}

fn read_clips(bytes: &[u8], ppq: u16) -> Result<Vec<RawClip>, ProjectError> {
    let mut clips = Vec::new();
    for record in bytes.chunks_exact(32) {
        let item_index = read_u16(record, 6)?;
        if read_u16(record, 4)? != 20_480 {
            continue;
        }
        let track = read_u16(record, 12)?;
        let offset = read_u32(record, 24)?;
        clips.push(RawClip {
            position: scale_tick(read_u32(record, 0)?, ppq),
            item_index,
            length: scale_tick(read_u32(record, 8)?, ppq),
            track: 499_u16.saturating_sub(track),
            flags: read_u16(record, 18)?,
            offset: if offset == u32::MAX {
                offset
            } else {
                scale_tick(offset, ppq)
            },
        });
    }
    Ok(clips)
}

fn scale_tick(tick: u32, ppq: u16) -> u32 {
    ((u64::from(tick) * PPQ as u64) / u64::from(ppq)).min(u32::MAX as u64) as u32
}

fn channel_gain(volume: u32) -> f32 {
    if volume == 0 {
        return -96.0;
    }
    (20.0 * (volume as f32 / 10_000.0).log10()).clamp(-96.0, 24.0)
}

fn channel_pan(pan: i32) -> i8 {
    ((pan - 6_400) as f32 / 100.0).round().clamp(-64.0, 64.0) as i8
}

fn decode_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes.len().is_multiple_of(2) {
        let utf16: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let has_nul = utf16.contains(&0);
        let ascii_wide = bytes.iter().skip(1).step_by(2).all(|byte| *byte == 0);
        let printable = utf16.iter().filter(|unit| **unit != 0).all(|unit| {
            char::from_u32(u32::from(*unit))
                .is_none_or(|value| !value.is_control() || value == '\t')
        });
        if (has_nul || ascii_wide) && printable {
            let end = utf16
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(utf16.len());
            return String::from_utf16_lossy(&utf16[..end]);
        }
    }
    String::from_utf8_lossy(bytes)
        .trim_end_matches(['\0', '\r', '\n'])
        .to_string()
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, ProjectError> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| ProjectError::Flp("truncated word".into()))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, ProjectError> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| ProjectError::Flp("truncated dword".into()))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_i32(bytes: &[u8], offset: usize) -> Result<i32, ProjectError> {
    read_u32(bytes, offset).map(|value| value as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_text(events: &mut Vec<u8>, id: u8, text: &str) {
        events.push(id);
        let encoded: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        push_varint(events, encoded.len());
        events.extend_from_slice(&encoded);
    }

    fn push_varint(out: &mut Vec<u8>, mut value: usize) {
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value > 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if value == 0 {
                return;
            }
        }
    }

    fn push_event(events: &mut Vec<u8>, id: u8, value: &[u8]) {
        events.push(id);
        events.extend_from_slice(value);
    }

    fn push_data(events: &mut Vec<u8>, id: u8, value: &[u8]) {
        events.push(id);
        push_varint(events, value.len());
        events.extend_from_slice(value);
    }

    fn fixture() -> Vec<u8> {
        let mut events = Vec::new();
        push_event(&mut events, 156, &120_000_u32.to_le_bytes());
        push_text(&mut events, 194, "FLP Test");
        push_event(&mut events, 64, &0_u16.to_le_bytes());
        push_text(&mut events, 192, "Bass");
        push_text(&mut events, 203, "Surge XT");
        let mut levels = [0_u8; 8];
        levels[..4].copy_from_slice(&6_400_i32.to_le_bytes());
        levels[4..].copy_from_slice(&10_000_u32.to_le_bytes());
        push_data(&mut events, 219, &levels);
        push_event(&mut events, 64, &1_u16.to_le_bytes());
        push_text(&mut events, 192, "Lead");
        levels[..4].copy_from_slice(&3_200_i32.to_le_bytes());
        levels[4..].copy_from_slice(&5_000_u32.to_le_bytes());
        push_data(&mut events, 219, &levels);
        push_event(&mut events, 65, &1_u16.to_le_bytes());
        push_text(&mut events, 193, "Verse");
        push_event(&mut events, 164, &384_u32.to_le_bytes());
        let mut note = [0_u8; 24];
        note[..4].copy_from_slice(&0_u32.to_le_bytes());
        note[4..6].copy_from_slice(&0x4000_u16.to_le_bytes());
        note[6..8].copy_from_slice(&0_u16.to_le_bytes());
        note[8..12].copy_from_slice(&96_u32.to_le_bytes());
        note[12..14].copy_from_slice(&60_u16.to_le_bytes());
        note[20] = 64;
        note[21] = 100;
        events.push(224);
        push_varint(&mut events, 24);
        events.extend_from_slice(&note);
        let mut clip = [0_u8; 32];
        clip[..4].copy_from_slice(&0_u32.to_le_bytes());
        clip[4..6].copy_from_slice(&20_480_u16.to_le_bytes());
        clip[6..8].copy_from_slice(&20_481_u16.to_le_bytes());
        clip[8..12].copy_from_slice(&384_u32.to_le_bytes());
        clip[12..14].copy_from_slice(&499_u16.to_le_bytes());
        clip[18..20].copy_from_slice(&0x40_u16.to_le_bytes());
        events.push(233);
        push_varint(&mut events, 32);
        events.extend_from_slice(&clip);

        let mut file = Vec::new();
        file.extend_from_slice(b"FLhd");
        file.extend_from_slice(&6_u32.to_le_bytes());
        file.extend_from_slice(&0_u16.to_le_bytes());
        file.extend_from_slice(&2_u16.to_le_bytes());
        file.extend_from_slice(&96_u16.to_le_bytes());
        file.extend_from_slice(b"FLdt");
        file.extend_from_slice(&(events.len() as u32).to_le_bytes());
        file.extend_from_slice(&events);
        file
    }

    #[test]
    fn imports_tempo_patterns_notes_mixer_and_playlist() {
        let import = import_flp_bytes(&fixture()).unwrap();
        let project = import.project;
        assert_eq!(project.name(), "FLP Test");
        assert_eq!(project.tempo().points()[0].bpm, 120.0);
        assert_eq!(project.tracks().len(), 2);
        assert_eq!(project.tracks()[0].name, "Bass");
        assert_eq!(project.tracks()[1].name, "Lead");
        assert!((project.tracks()[1].gain_db + 6.02).abs() < 0.1);
        assert_eq!(project.tracks()[1].pan, -32);
        assert_eq!(project.tracks()[0].instrument, "Surge XT");
        let pattern = &project.bank().patterns()[0];
        assert_eq!(pattern.name, "Verse");
        assert_eq!(pattern.notes.len(), 1);
        assert_eq!(pattern.notes.iter().next().unwrap().key, 60);
        assert_eq!(project.arrangement().clips().len(), 1);
        assert_eq!(project.arrangement().clips()[0].length, 384);
        assert_eq!(project.plugins().len(), 1);
        assert_eq!(project.plugins()[0].name, "Surge XT");
        assert!(import.warnings.is_empty(), "{:?}", import.warnings);
    }

    #[test]
    fn imports_an_fl_studio_demo_when_installed() {
        let path = std::path::Path::new(
            r"C:\Program Files\Image-Line\FL Studio 2026\Data\Demo projects\Demo songs\Asher Postman - Future House.flp",
        );
        if !path.is_file() {
            eprintln!("FL Studio demo projects are not installed; skipping");
            return;
        }
        let import = import_flp(path).unwrap();
        assert!(!import.project.name().trim().is_empty());
        assert!(import.project.tempo().points()[0].bpm >= 20.0);
        assert!(!import.project.tracks().is_empty());
        assert!(!import.project.bank().patterns().is_empty());
        eprintln!(
            "imported {}: {} tracks, {} patterns, {} clips, {} warnings",
            import.project.name(),
            import.project.tracks().len(),
            import.project.bank().patterns().len(),
            import.project.arrangement().clips().len(),
            import.warnings.len()
        );
    }

    #[test]
    fn rejects_a_bad_chunk_and_truncated_events() {
        assert!(import_flp_bytes(b"not an flp file").is_err());
        let mut file = fixture();
        let end = file.len();
        file.truncate(end - 4);
        assert!(import_flp_bytes(&file).is_err());
    }

    #[test]
    fn channel_gain_and_pan_follow_fl_levels() {
        assert_eq!(channel_gain(0), -96.0);
        assert!((channel_gain(10_000) - 0.0).abs() < 1e-6);
        assert_eq!(channel_pan(6_400), 0);
        assert_eq!(channel_pan(0), -64);
        assert_eq!(channel_pan(12_800), 64);
    }
}
