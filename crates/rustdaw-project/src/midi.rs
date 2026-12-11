//! Standard MIDI File import and export.
//!
//! The reference MIDI parser is the `MIDIFileParser` unit: `TMIDList` (48 B,
//! 6 slots), `TMIDNextPrevList`, `TMidTempoList`, `TMidTimeSigList` and
//! `TMarkerEvent` (48 B, 2 slots) are its RTTI classes. `TMarkerEvent` keeps a
//! MIDI event with a marker payload; the two typed lists keep tempo and time
//! signature events. `TMIDIForm` (4872 B, 110 slots) is the import/export UI.
//!
//! This module reads and writes the Standard MIDI File subset that the
//! sequencer uses: format 0 and 1, PPQ division, note on/off, control change,
//! program change, track names, tempo and time signature. SMPTE division and
//! format 2 are refused.
//!
//! Import makes one pattern and one clip per MIDI track. Notes keep their
//! absolute ticks, and the project tempo and signature maps take the meta
//! events. Export writes a conductor track plus one track per project track.
//!
//! See `docs/re-notes/11-transport-project.md` section 8.

use std::collections::BTreeMap;
use std::path::Path;

use rustdaw_playlist::{TimeSigMap, TimeSignature};
use rustdaw_sequencer::note::Note;
use rustdaw_sequencer::pattern::{Arrangement, Clip, PatternBank};
use rustdaw_sequencer::tempo::TempoMap;
use rustdaw_sequencer::{Tick, PPQ};

use crate::export::project_end_tick;
use crate::project::Project;
use crate::ProjectError;

/// Header chunk.
const HEADER: &[u8; 4] = b"MThd";
/// Track chunk.
const TRACK: &[u8; 4] = b"MTrk";
/// End-of-track meta type.
const META_END: u8 = 0x2f;
/// Tempo meta type.
const META_TEMPO: u8 = 0x51;
/// Time-signature meta type.
const META_TIME_SIG: u8 = 0x58;
/// Track-name meta type.
const META_TRACK_NAME: u8 = 0x03;

/// One MIDI event with an absolute tick.
#[derive(Clone, Debug, PartialEq)]
pub struct MidiEvent {
    /// Absolute tick at the file PPQ.
    pub tick: u64,
    /// Event payload.
    pub kind: MidiEventKind,
}

/// The event kinds that round-trip through this model.
#[derive(Clone, Debug, PartialEq)]
pub enum MidiEventKind {
    /// Note-on with velocity 1..=127.
    NoteOn {
        /// MIDI channel.
        channel: u8,
        /// MIDI key.
        key: u8,
        /// Attack velocity.
        velocity: u8,
    },
    /// Note-off.
    NoteOff {
        /// MIDI channel.
        channel: u8,
        /// MIDI key.
        key: u8,
        /// Release velocity.
        velocity: u8,
    },
    /// Controller change.
    Control {
        /// MIDI channel.
        channel: u8,
        /// Controller number.
        controller: u8,
        /// Controller value.
        value: u8,
    },
    /// Program change.
    ProgramChange {
        /// MIDI channel.
        channel: u8,
        /// Program number.
        program: u8,
    },
    /// Tempo in microseconds per quarter note.
    Tempo {
        /// Microseconds per quarter note.
        microseconds: u32,
    },
    /// Time signature.
    TimeSignature {
        /// Beats per bar.
        numerator: u8,
        /// Beat note value.
        denominator: u8,
    },
    /// Track or sequence name.
    TrackName(String),
    /// End of track.
    EndOfTrack,
    /// A channel message that this model keeps but does not interpret.
    Other {
        /// Status byte including the channel.
        status: u8,
        /// First data byte.
        data1: u8,
        /// Second data byte, or zero for one-data messages.
        data2: u8,
    },
}

/// One MIDI track.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MidiTrack {
    /// Track name from the meta event, or empty.
    pub name: String,
    /// Events in file order.
    pub events: Vec<MidiEvent>,
}

/// A Standard MIDI File.
#[derive(Clone, Debug, PartialEq)]
pub struct MidiFile {
    /// Format 0 or 1.
    pub format: u16,
    /// Ticks per quarter note.
    pub ppq: u16,
    /// Tracks in file order.
    pub tracks: Vec<MidiTrack>,
}

impl MidiFile {
    /// Build an empty format-1 file at the sequencer PPQ.
    pub fn new(ppq: u16) -> Self {
        Self {
            format: 1,
            ppq,
            tracks: Vec::new(),
        }
    }

    /// Read a file from disk.
    pub fn read(path: impl AsRef<Path>) -> Result<Self, ProjectError> {
        let bytes = std::fs::read(path).map_err(|error| ProjectError::Io(error.to_string()))?;
        Self::from_bytes(&bytes)
    }

    /// Write a file to disk.
    pub fn write(&self, path: impl AsRef<Path>) -> Result<(), ProjectError> {
        let bytes = self.to_bytes()?;
        std::fs::write(path, bytes).map_err(|error| ProjectError::Io(error.to_string()))
    }

    /// Parse a Standard MIDI File.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ProjectError> {
        let mut reader = Reader::new(bytes);
        let id = reader.take(4)?;
        if id != HEADER {
            return Err(midi_error("missing MThd header"));
        }
        let header_len = reader.u32()?;
        if header_len < 6 {
            return Err(midi_error("MThd is shorter than 6 bytes"));
        }
        let format = reader.u16()?;
        if format > 1 {
            return Err(midi_error(format!("unsupported format {format}")));
        }
        let count = reader.u16()? as usize;
        let division = reader.u16()?;
        if division == 0 || division & 0x8000 != 0 {
            return Err(midi_error("SMPTE or zero division is not supported"));
        }
        reader.skip(header_len as usize - 6)?;
        let mut tracks = Vec::with_capacity(count);
        for _ in 0..count {
            let id = reader.take(4)?;
            if id != TRACK {
                return Err(midi_error("missing MTrk chunk"));
            }
            let length = reader.u32()? as usize;
            let data = reader.take(length)?;
            tracks.push(parse_track(data)?);
        }
        Ok(Self {
            format,
            ppq: division,
            tracks,
        })
    }

    /// Serialize to Standard MIDI File bytes.
    pub fn to_bytes(&self) -> Result<Vec<u8>, ProjectError> {
        if self.format > 1 {
            return Err(midi_error(format!("unsupported format {}", self.format)));
        }
        if self.ppq == 0 || self.ppq & 0x8000 != 0 {
            return Err(midi_error("PPQ division is invalid"));
        }
        let track_count =
            u16::try_from(self.tracks.len()).map_err(|_| midi_error("too many tracks"))?;
        let mut out = Vec::new();
        out.extend_from_slice(HEADER);
        out.extend_from_slice(&6u32.to_be_bytes());
        out.extend_from_slice(&self.format.to_be_bytes());
        out.extend_from_slice(&track_count.to_be_bytes());
        out.extend_from_slice(&self.ppq.to_be_bytes());
        for track in &self.tracks {
            let body = write_track(track)?;
            out.extend_from_slice(TRACK);
            out.extend_from_slice(
                &u32::try_from(body.len())
                    .map_err(|_| midi_error("track is too long"))?
                    .to_be_bytes(),
            );
            out.extend_from_slice(&body);
        }
        Ok(out)
    }

    /// Every tempo event in tick order.
    pub fn tempos(&self) -> Vec<(u64, u32)> {
        let mut tempos: Vec<(u64, u32)> = self
            .tracks
            .iter()
            .flat_map(|track| track.events.iter())
            .filter_map(|event| match event.kind {
                MidiEventKind::Tempo { microseconds } => Some((event.tick, microseconds)),
                _ => None,
            })
            .collect();
        tempos.sort_by_key(|(tick, _)| *tick);
        tempos
    }

    /// Every time-signature event in tick order.
    pub fn time_signatures(&self) -> Vec<(u64, u8, u8)> {
        let mut signatures: Vec<(u64, u8, u8)> = self
            .tracks
            .iter()
            .flat_map(|track| track.events.iter())
            .filter_map(|event| match event.kind {
                MidiEventKind::TimeSignature {
                    numerator,
                    denominator,
                } => Some((event.tick, numerator, denominator)),
                _ => None,
            })
            .collect();
        signatures.sort_by_key(|(tick, _, _)| *tick);
        signatures
    }
}

fn parse_track(data: &[u8]) -> Result<MidiTrack, ProjectError> {
    let mut reader = Reader::new(data);
    let mut track = MidiTrack::default();
    let mut tick = 0_u64;
    let mut running: Option<u8> = None;
    while !reader.is_empty() {
        tick = tick.saturating_add(u64::from(reader.vlq()?));
        let first = reader.u8()?;
        let kind = if first == 0xff {
            let meta = reader.u8()?;
            let length = reader.vlq()? as usize;
            let payload = reader.take(length)?;
            match meta {
                META_END => MidiEventKind::EndOfTrack,
                META_TEMPO => {
                    if payload.len() != 3 {
                        return Err(midi_error("tempo meta needs 3 bytes"));
                    }
                    let microseconds = (u32::from(payload[0]) << 16)
                        | (u32::from(payload[1]) << 8)
                        | u32::from(payload[2]);
                    MidiEventKind::Tempo { microseconds }
                }
                META_TIME_SIG => {
                    if payload.len() < 2 {
                        return Err(midi_error("time signature meta is short"));
                    }
                    let denominator = 1_u8
                        .checked_shl(u32::from(payload[1]))
                        .ok_or_else(|| midi_error("time signature denominator is too large"))?;
                    MidiEventKind::TimeSignature {
                        numerator: payload[0],
                        denominator,
                    }
                }
                META_TRACK_NAME => {
                    let name = String::from_utf8_lossy(payload).trim().to_string();
                    track.name = name.clone();
                    MidiEventKind::TrackName(name)
                }
                _ => continue,
            }
        } else if first == 0xf0 || first == 0xf7 {
            let length = reader.vlq()? as usize;
            reader.skip(length)?;
            running = None;
            continue;
        } else if first & 0x80 != 0 {
            running = Some(first);
            parse_channel(first, &mut reader)?
        } else {
            let status = running.ok_or_else(|| midi_error("data byte before any status"))?;
            parse_channel_with_data(status, first, &mut reader)?
        };
        track.events.push(MidiEvent { tick, kind });
        if track
            .events
            .last()
            .is_some_and(|event| matches!(event.kind, MidiEventKind::EndOfTrack))
        {
            break;
        }
    }
    Ok(track)
}

fn parse_channel(status: u8, reader: &mut Reader<'_>) -> Result<MidiEventKind, ProjectError> {
    let data = reader.u8()?;
    parse_channel_with_data(status, data, reader)
}

fn parse_channel_with_data(
    status: u8,
    data1: u8,
    reader: &mut Reader<'_>,
) -> Result<MidiEventKind, ProjectError> {
    let channel = status & 0x0f;
    match status & 0xf0 {
        0x80 => Ok(MidiEventKind::NoteOff {
            channel,
            key: data1 & 0x7f,
            velocity: reader.u8()? & 0x7f,
        }),
        0x90 => {
            let velocity = reader.u8()? & 0x7f;
            if velocity == 0 {
                Ok(MidiEventKind::NoteOff {
                    channel,
                    key: data1 & 0x7f,
                    velocity: 0,
                })
            } else {
                Ok(MidiEventKind::NoteOn {
                    channel,
                    key: data1 & 0x7f,
                    velocity,
                })
            }
        }
        0xa0 => Ok(MidiEventKind::Other {
            status,
            data1: data1 & 0x7f,
            data2: reader.u8()? & 0x7f,
        }),
        0xb0 => Ok(MidiEventKind::Control {
            channel,
            controller: data1 & 0x7f,
            value: reader.u8()? & 0x7f,
        }),
        0xc0 => Ok(MidiEventKind::ProgramChange {
            channel,
            program: data1 & 0x7f,
        }),
        0xd0 => Ok(MidiEventKind::Other {
            status,
            data1: data1 & 0x7f,
            data2: 0,
        }),
        0xe0 => Ok(MidiEventKind::Other {
            status,
            data1: data1 & 0x7f,
            data2: reader.u8()? & 0x7f,
        }),
        _ => Err(midi_error(format!("unsupported status 0x{status:02x}"))),
    }
}

fn write_track(track: &MidiTrack) -> Result<Vec<u8>, ProjectError> {
    let mut events = track.events.clone();
    if !events
        .iter()
        .any(|event| matches!(event.kind, MidiEventKind::EndOfTrack))
    {
        let last = events.last().map(|event| event.tick).unwrap_or(0);
        events.push(MidiEvent {
            tick: last,
            kind: MidiEventKind::EndOfTrack,
        });
    }
    // A note-off at a tick comes before a note-on at the same tick, so a
    // repeated key is released before it starts again.
    events.sort_by_key(|event| {
        (
            event.tick,
            u8::from(matches!(event.kind, MidiEventKind::NoteOn { .. })),
        )
    });
    let mut out = Vec::new();
    let mut last_tick = 0_u64;
    for event in events {
        let delta = event.tick.saturating_sub(last_tick);
        let delta = u32::try_from(delta).map_err(|_| midi_error("delta is too large"))?;
        write_vlq(&mut out, delta)?;
        last_tick = event.tick;
        match event.kind {
            MidiEventKind::NoteOn {
                channel,
                key,
                velocity,
            } => {
                out.push(0x90 | channel.min(15));
                out.push(key.min(127));
                out.push(velocity.clamp(1, 127));
            }
            MidiEventKind::NoteOff {
                channel,
                key,
                velocity,
            } => {
                out.push(0x80 | channel.min(15));
                out.push(key.min(127));
                out.push(velocity.min(127));
            }
            MidiEventKind::Control {
                channel,
                controller,
                value,
            } => {
                out.push(0xb0 | channel.min(15));
                out.push(controller.min(127));
                out.push(value.min(127));
            }
            MidiEventKind::ProgramChange { channel, program } => {
                out.push(0xc0 | channel.min(15));
                out.push(program.min(127));
            }
            MidiEventKind::Tempo { microseconds } => {
                let value = microseconds.min(0xff_ffff);
                out.extend_from_slice(&[0xff, META_TEMPO, 3]);
                out.extend_from_slice(&[(value >> 16) as u8, (value >> 8) as u8, value as u8]);
            }
            MidiEventKind::TimeSignature {
                numerator,
                denominator,
            } => {
                let shift = denominator.max(1).trailing_zeros().min(7) as u8;
                out.extend_from_slice(&[0xff, META_TIME_SIG, 4]);
                out.extend_from_slice(&[numerator, shift, 24, 8]);
            }
            MidiEventKind::TrackName(name) => {
                let bytes = name.as_bytes();
                let length = u32::try_from(bytes.len()).map_err(|_| midi_error("name too long"))?;
                out.extend_from_slice(&[0xff, META_TRACK_NAME]);
                write_vlq(&mut out, length)?;
                out.extend_from_slice(bytes);
            }
            MidiEventKind::EndOfTrack => {
                out.extend_from_slice(&[0xff, META_END, 0]);
            }
            MidiEventKind::Other {
                status,
                data1,
                data2,
            } => {
                out.push(status.min(0xef));
                out.push(data1 & 0x7f);
                if status & 0xf0 != 0xd0 {
                    out.push(data2 & 0x7f);
                }
            }
        }
    }
    Ok(out)
}

fn write_vlq(out: &mut Vec<u8>, value: u32) -> Result<(), ProjectError> {
    if value > 0x0fff_ffff {
        return Err(midi_error(
            "variable-length quantity is larger than 28 bits",
        ));
    }
    let mut buffer = [0_u8; 4];
    let mut index = 3;
    buffer[3] = (value & 0x7f) as u8;
    let mut rest = value >> 7;
    while rest > 0 {
        index -= 1;
        buffer[index] = ((rest & 0x7f) as u8) | 0x80;
        rest >>= 7;
    }
    out.extend_from_slice(&buffer[index..]);
    Ok(())
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.data.len()
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], ProjectError> {
        let end = self
            .pos
            .checked_add(count)
            .ok_or_else(|| midi_error("offset overflow"))?;
        if end > self.data.len() {
            return Err(midi_error("file ends inside a chunk"));
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn skip(&mut self, count: usize) -> Result<(), ProjectError> {
        self.take(count).map(|_| ())
    }

    fn u8(&mut self) -> Result<u8, ProjectError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, ProjectError> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Result<u32, ProjectError> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn vlq(&mut self) -> Result<u32, ProjectError> {
        let mut value = 0_u32;
        for _ in 0..4 {
            let byte = self.u8()?;
            value = (value << 7) | u32::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(midi_error(
            "variable-length quantity is longer than 4 bytes",
        ))
    }
}

fn midi_error(message: impl Into<String>) -> ProjectError {
    ProjectError::Midi(message.into())
}

/// One imported note: start, length, key and velocity.
type ImportedNote = (Tick, Tick, u8, u8);

/// One imported track name and its notes.
type ImportedTrack = (String, Vec<ImportedNote>);

/// Result of a MIDI import.
#[derive(Clone, Debug)]
pub struct MidiImport {
    /// Imported patterns.
    pub patterns: PatternBank,
    /// One clip per imported track, at tick zero.
    pub arrangement: Arrangement,
    /// Tempo map from the tempo meta events.
    pub tempo: TempoMap,
    /// Time-signature map from the signature meta events.
    pub time_sig: TimeSigMap,
    /// Track names in order.
    pub track_names: Vec<String>,
    /// Last note end.
    pub end_tick: Tick,
}

/// Import a MIDI file into patterns, clips and maps.
pub fn import_midi(file: &MidiFile) -> Result<MidiImport, ProjectError> {
    let scale =
        |tick: u64| -> Tick { ((tick as f64 * PPQ as f64 / f64::from(file.ppq)).round()) as Tick };
    let mut tempo = TempoMap::new(120.0).map_err(|error| midi_error(error.to_string()))?;
    for (tick, microseconds) in file.tempos() {
        if microseconds == 0 {
            return Err(midi_error("tempo is zero"));
        }
        let bpm = 60_000_000.0 / f64::from(microseconds);
        tempo
            .add(scale(tick), bpm)
            .map_err(|error| midi_error(error.to_string()))?;
    }
    let mut time_sig = TimeSigMap::default();
    for (tick, numerator, denominator) in file.time_signatures() {
        let signature = TimeSignature::new(numerator, denominator)
            .map_err(|error| midi_error(error.to_string()))?;
        time_sig
            .set(scale(tick), signature)
            .map_err(|error| midi_error(error.to_string()))?;
    }

    let mut patterns = PatternBank::new();
    let mut note_tracks: Vec<ImportedTrack> = Vec::new();
    let mut end_tick = 0;
    for (index, track) in file.tracks.iter().enumerate() {
        let mut active: BTreeMap<(u8, u8), Vec<(Tick, u8)>> = BTreeMap::new();
        let mut notes = Vec::new();
        let mut controls = Vec::new();
        for event in &track.events {
            match event.kind {
                MidiEventKind::NoteOn {
                    channel,
                    key,
                    velocity,
                } => {
                    let tick = scale(event.tick);
                    active
                        .entry((channel, key))
                        .or_default()
                        .push((tick, velocity));
                }
                MidiEventKind::NoteOff { channel, key, .. } => {
                    let tick = scale(event.tick);
                    if let Some((start, velocity)) = active
                        .get_mut(&(channel, key))
                        .and_then(|starts| starts.first().copied())
                    {
                        if let Some(starts) = active.get_mut(&(channel, key)) {
                            starts.remove(0);
                        }
                        notes.push((start, (tick - start).max(1), key, velocity));
                        end_tick = end_tick.max(tick);
                    }
                }
                MidiEventKind::Control {
                    controller, value, ..
                } => {
                    let tick = scale(event.tick);
                    controls.push((tick, controller, value));
                    end_tick = end_tick.max(tick + 1);
                }
                _ => {}
            }
        }
        for ((_, key), starts) in active {
            for (start, velocity) in starts {
                notes.push((start, 1, key, velocity));
                end_tick = end_tick.max(start + 1);
            }
        }
        if notes.is_empty() && controls.is_empty() {
            continue;
        }
        notes.sort_by_key(|(tick, _, key, _)| (*tick, *key));
        let name = if track.name.trim().is_empty() {
            format!("MIDI {}", index + 1)
        } else {
            track.name.clone()
        };
        let id = patterns
            .create(&name, 1)
            .map_err(|error| midi_error(error.to_string()))?;
        let pattern = patterns
            .get_mut(id)
            .ok_or_else(|| midi_error("imported pattern is missing"))?;
        let last = notes
            .iter()
            .map(|(tick, length, _, _)| tick + length)
            .chain(controls.iter().map(|(tick, _, _)| tick + 1))
            .max()
            .unwrap_or(0);
        for (start, length, key, velocity) in &notes {
            let mut note =
                Note::new(*key, *start, *length).map_err(|error| midi_error(error.to_string()))?;
            note.velocity = *velocity;
            pattern
                .notes
                .add(note)
                .map_err(|error| midi_error(error.to_string()))?;
        }
        for (tick, controller, value) in &controls {
            pattern
                .lane_mut(*controller)
                .map_err(|error| midi_error(error.to_string()))?
                .add(*tick, *value)
                .map_err(|error| midi_error(error.to_string()))?;
        }
        pattern.length = last.max(1);
        note_tracks.push((name, notes));
    }

    let count = note_tracks.len().max(1);
    let mut arrangement =
        Arrangement::new(count as u32).map_err(|error| midi_error(error.to_string()))?;
    let mut track_names = Vec::new();
    for (index, (name, _)) in note_tracks.iter().enumerate() {
        track_names.push(name.clone());
        let length = patterns
            .patterns()
            .get(index)
            .map(|pattern| pattern.length)
            .unwrap_or(1);
        arrangement
            .add_clip(
                Clip::new(index as u32 + 1, index as u32, 0, length, 0)
                    .map_err(|error| midi_error(error.to_string()))?,
            )
            .map_err(|error| midi_error(error.to_string()))?;
    }
    Ok(MidiImport {
        patterns,
        arrangement,
        tempo,
        time_sig,
        track_names,
        end_tick: end_tick.max(1),
    })
}

/// Import a MIDI file into a new project.
pub fn import_project(file: &MidiFile, name: impl Into<String>) -> Result<Project, ProjectError> {
    let imported = import_midi(file)?;
    let bpm = imported
        .tempo
        .points()
        .first()
        .map(|point| point.bpm)
        .unwrap_or(120.0);
    let mut project = Project::new(name, bpm)?;
    project.set_tempo_map(imported.tempo.clone());
    project.set_time_signature_map(imported.time_sig.clone());
    for (index, name) in imported.track_names.iter().enumerate() {
        if index == 0 {
            if let Some(track) = project.track_mut(0) {
                track.name = name.clone();
            }
        } else {
            project.add_track(name.clone())?;
        }
    }
    project.arrangement_mut().track_count = imported.arrangement.track_count;
    for pattern in imported.patterns.patterns() {
        project
            .bank_mut()
            .insert(pattern.clone())
            .map_err(|error| midi_error(error.to_string()))?;
    }
    for clip in imported.arrangement.clips() {
        project
            .arrangement_mut()
            .add_clip(*clip)
            .map_err(|error| midi_error(error.to_string()))?;
    }
    Ok(project)
}

/// Build a MIDI file from a project.
pub fn export_project_midi(project: &Project) -> Result<MidiFile, ProjectError> {
    let ppq = u16::try_from(PPQ).map_err(|_| midi_error("PPQ does not fit"))?;
    let end_tick = project_end_tick(project);
    let to_file_tick = |tick: Tick| -> u64 {
        if tick <= 0 {
            0
        } else {
            (tick as f64 * f64::from(ppq) / PPQ as f64).round() as u64
        }
    };

    let mut conductor = MidiTrack {
        name: project.name().to_string(),
        events: vec![MidiEvent {
            tick: 0,
            kind: MidiEventKind::TrackName(project.name().to_string()),
        }],
    };
    for point in project.tempo().points() {
        let microseconds = (60_000_000.0 / point.bpm)
            .round()
            .clamp(1.0, 0xff_ffff as f64) as u32;
        conductor.events.push(MidiEvent {
            tick: to_file_tick(point.tick),
            kind: MidiEventKind::Tempo { microseconds },
        });
    }
    for change in project.time_signature().changes() {
        conductor.events.push(MidiEvent {
            tick: to_file_tick(change.tick),
            kind: MidiEventKind::TimeSignature {
                numerator: change.signature.numerator(),
                denominator: change.signature.denominator(),
            },
        });
    }
    conductor.events.sort_by_key(|event| event.tick);

    let mut tracks = vec![conductor];
    for (index, track) in project.tracks().iter().enumerate() {
        let mut events = vec![MidiEvent {
            tick: 0,
            kind: MidiEventKind::TrackName(track.name.clone()),
        }];
        for event in project
            .arrangement()
            .events(project.bank(), 0, end_tick)
            .map_err(|error| midi_error(error.to_string()))?
        {
            if event.track as usize != index {
                continue;
            }
            let on = to_file_tick(event.tick);
            let off = to_file_tick(event.tick.saturating_add(event.length.max(1)));
            events.push(MidiEvent {
                tick: on,
                kind: MidiEventKind::NoteOn {
                    channel: (index % 16) as u8,
                    key: event.key,
                    velocity: event.velocity.clamp(1, 127),
                },
            });
            events.push(MidiEvent {
                tick: off.max(on + 1),
                kind: MidiEventKind::NoteOff {
                    channel: (index % 16) as u8,
                    key: event.key,
                    velocity: 0,
                },
            });
        }
        for clip in project
            .arrangement()
            .clips()
            .iter()
            .filter(|clip| clip.track as usize == index)
        {
            let Some(pattern) = project.bank().get(clip.pattern) else {
                continue;
            };
            for lane in &pattern.lanes {
                for (tick, value) in lane.points() {
                    let timeline = clip.start - clip.offset + *tick;
                    if timeline < clip.start || timeline >= clip.end() {
                        continue;
                    }
                    events.push(MidiEvent {
                        tick: to_file_tick(timeline),
                        kind: MidiEventKind::Control {
                            channel: (index % 16) as u8,
                            controller: lane.controller(),
                            value: *value,
                        },
                    });
                }
            }
        }
        events.sort_by_key(|event| {
            (
                event.tick,
                u8::from(matches!(event.kind, MidiEventKind::NoteOn { .. })),
            )
        });
        tracks.push(MidiTrack {
            name: track.name.clone(),
            events,
        });
    }
    Ok(MidiFile {
        format: 1,
        ppq,
        tracks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustdaw_sequencer::note::Note;
    use rustdaw_sequencer::pattern::Clip;
    use rustdaw_sequencer::BAR_TICKS;

    fn simple_file() -> MidiFile {
        MidiFile {
            format: 0,
            ppq: 96,
            tracks: vec![MidiTrack {
                name: "one".into(),
                events: vec![
                    MidiEvent {
                        tick: 0,
                        kind: MidiEventKind::TrackName("one".into()),
                    },
                    MidiEvent {
                        tick: 0,
                        kind: MidiEventKind::Tempo {
                            microseconds: 500_000,
                        },
                    },
                    MidiEvent {
                        tick: 0,
                        kind: MidiEventKind::TimeSignature {
                            numerator: 4,
                            denominator: 4,
                        },
                    },
                    MidiEvent {
                        tick: 0,
                        kind: MidiEventKind::NoteOn {
                            channel: 0,
                            key: 60,
                            velocity: 100,
                        },
                    },
                    MidiEvent {
                        tick: 96,
                        kind: MidiEventKind::NoteOff {
                            channel: 0,
                            key: 60,
                            velocity: 0,
                        },
                    },
                    MidiEvent {
                        tick: 96,
                        kind: MidiEventKind::EndOfTrack,
                    },
                ],
            }],
        }
    }

    #[test]
    fn a_midi_file_round_trips_through_bytes() {
        let file = simple_file();
        let bytes = file.to_bytes().unwrap();
        assert_eq!(&bytes[..4], b"MThd");
        assert_eq!(u16::from_be_bytes([bytes[8], bytes[9]]), 0);
        let parsed = MidiFile::from_bytes(&bytes).unwrap();
        assert_eq!(parsed.format, 0);
        assert_eq!(parsed.ppq, 96);
        assert_eq!(parsed.tracks[0].name, "one");
        assert_eq!(parsed.tracks[0].events.len(), 6);
        assert_eq!(parsed.tempos(), [(0, 500_000)]);
        assert_eq!(parsed.time_signatures(), [(0, 4, 4)]);
    }

    #[test]
    fn running_status_and_zero_velocity_are_read() {
        let mut body = Vec::new();
        body.extend_from_slice(&[0x00, 0x90, 60, 100]);
        body.extend_from_slice(&[0x00, 64, 100]);
        body.extend_from_slice(&[0x60, 60, 0]);
        body.extend_from_slice(&[0x00, 0xff, 0x2f, 0x00]);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"MThd");
        bytes.extend_from_slice(&6u32.to_be_bytes());
        bytes.extend_from_slice(&0u16.to_be_bytes());
        bytes.extend_from_slice(&1u16.to_be_bytes());
        bytes.extend_from_slice(&96u16.to_be_bytes());
        bytes.extend_from_slice(b"MTrk");
        bytes.extend_from_slice(&(body.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&body);
        let file = MidiFile::from_bytes(&bytes).unwrap();
        assert_eq!(file.tracks[0].events.len(), 4);
        assert!(matches!(
            file.tracks[0].events[1].kind,
            MidiEventKind::NoteOn { key: 64, .. }
        ));
        assert!(matches!(
            file.tracks[0].events[2].kind,
            MidiEventKind::NoteOff { key: 60, .. }
        ));
    }

    #[test]
    fn a_midi_import_makes_patterns_and_maps() {
        let imported = import_midi(&simple_file()).unwrap();
        assert_eq!(imported.patterns.len(), 1);
        let pattern = imported.patterns.get(1).unwrap();
        assert_eq!(pattern.notes.len(), 1);
        assert_eq!(pattern.notes.notes()[0].key, 60);
        assert_eq!(pattern.notes.notes()[0].length, 96);
        assert_eq!(imported.tempo.bpm_at(0), 120.0);
        assert_eq!(imported.time_sig.signature_at(0).name(), "4/4");
        assert_eq!(imported.arrangement.clips().len(), 1);
        assert_eq!(imported.end_tick, 96);
    }

    #[test]
    fn a_project_exports_to_midi_and_imports_back() {
        let mut project = Project::new("midi", 120.0).unwrap();
        project.bank_mut().create("clip", 1).unwrap();
        project
            .bank_mut()
            .get_mut(1)
            .unwrap()
            .notes
            .add(Note::new(60, 24, 48).unwrap())
            .unwrap();
        project.set_time_signature(384, 3, 4).unwrap();
        project
            .bank_mut()
            .get_mut(1)
            .unwrap()
            .lane_mut(1)
            .unwrap()
            .add(24, 64)
            .unwrap();
        project
            .arrangement_mut()
            .add_clip(Clip::new(1, 0, 0, BAR_TICKS, 0).unwrap())
            .unwrap();
        let file = export_project_midi(&project).unwrap();
        assert_eq!(file.format, 1);
        assert_eq!(file.tracks.len(), 2);
        assert_eq!(file.tracks[1].events.len(), 4);
        assert!(file.tracks[1].events.iter().any(|event| matches!(
            event.kind,
            MidiEventKind::Control {
                controller: 1,
                value: 64,
                ..
            }
        )));
        let bytes = file.to_bytes().unwrap();
        let parsed = MidiFile::from_bytes(&bytes).unwrap();
        assert_eq!(parsed.tempos()[0].1, 500_000);
        assert_eq!(parsed.time_signatures().len(), 2);

        let imported = import_midi(&parsed).unwrap();
        assert_eq!(imported.patterns.len(), 1);
        let note = &imported.patterns.get(1).unwrap().notes.notes()[0];
        assert_eq!(note.key, 60);
        assert_eq!(note.start, 24);
        assert_eq!(note.length, 48);
        assert_eq!(
            imported
                .patterns
                .get(1)
                .unwrap()
                .lane(1)
                .unwrap()
                .value_at(24),
            Some(64)
        );
    }

    #[test]
    fn a_control_change_imports_into_a_lane() {
        let mut file = simple_file();
        file.tracks[0].events.insert(
            3,
            MidiEvent {
                tick: 48,
                kind: MidiEventKind::Control {
                    channel: 0,
                    controller: 1,
                    value: 96,
                },
            },
        );
        let imported = import_midi(&file).unwrap();
        let lane = imported.patterns.get(1).unwrap().lane(1).unwrap();
        assert_eq!(lane.value_at(47), None);
        assert_eq!(lane.value_at(48), Some(96));
    }

    #[test]
    fn a_variable_length_quantity_beyond_28_bits_is_refused() {
        assert!(write_vlq(&mut Vec::new(), 0x0fff_ffff).is_ok());
        assert!(write_vlq(&mut Vec::new(), 0x1000_0000).is_err());
    }

    #[test]
    fn a_midi_file_imports_into_a_project() {
        let project = import_project(&simple_file(), "imported").unwrap();
        assert_eq!(project.name(), "imported");
        assert_eq!(project.tracks().len(), 1);
        assert_eq!(project.tracks()[0].name, "one");
        assert_eq!(project.bank().len(), 1);
        assert_eq!(project.arrangement().clips().len(), 1);
        assert_eq!(project.tempo().bpm_at(0), 120.0);
        let json = project.to_json().unwrap();
        assert!(Project::from_json(&json).is_ok());
    }

    #[test]
    fn a_truncated_or_wrong_file_is_refused() {
        assert!(MidiFile::from_bytes(b"not a midi file").is_err());
        let mut bytes = simple_file().to_bytes().unwrap();
        bytes.truncate(bytes.len() - 3);
        assert!(MidiFile::from_bytes(&bytes).is_err());
        let mut smpte = simple_file().to_bytes().unwrap();
        smpte[12] = 0xe7;
        smpte[13] = 0x28;
        assert!(MidiFile::from_bytes(&smpte).is_err());
    }
}
