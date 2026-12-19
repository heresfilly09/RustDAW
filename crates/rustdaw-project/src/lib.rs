#![forbid(unsafe_code)]
//! Transport and project services for RustDAW.
//!
//! The reference keeps tempo in `TTempoMap` (`LiveRecDefines`), time
//! signatures in the playlist, and offline rendering in `gui.RenderWindow`
//! (`TMixDownWorker`). The FLP loader exposes `FlpLoad.TFlpChannel`. This crate
//! keeps the same boundaries in safe Rust:
//!
//! - `transport`: play, stop, record, position and sample-accurate advance.
//! - `loop_points`: song loop range and wrap.
//! - `metronome`: click grid and click voice.
//! - `project`: a versioned project document with JSON save and load.
//! - `export`: offline arrangement render to WAV, FLAC and MP3.
//! - `midi`: Standard MIDI File import and export.
//!
//! See `docs/re-notes/11-transport-project.md`.

pub mod audio_clip;
pub mod browser;
pub mod builtin;
pub mod export;
pub mod flac_encode;
pub mod flp;
pub mod history;
pub mod loop_points;
pub mod metronome;
pub mod midi;
pub mod midi_input;
pub mod project;
pub mod sample_kit;
pub mod session;
pub mod transport;
pub mod windows;

pub use audio_clip::AudioClip;
pub use builtin::builtin_instrument;
pub use export::{
    render_project, render_project_with_progress, render_stems, render_stems_with_progress,
    write_flac, write_mp3, write_wav, ExportOptions, RenderedAudio, RenderedStem, WavDepth,
};
pub use flp::{import_flp, import_flp_bytes, FlpImport};
pub use loop_points::LoopPoints;
pub use metronome::{Click, ClickVoice, Metronome};
pub use midi::{
    export_project_midi, import_midi, import_project, MidiEvent, MidiEventKind, MidiFile,
    MidiImport, MidiTrack,
};
pub use midi_input::{parse_midi, LiveMidiEvent, LiveMidiKind, MidiInputDevice, MidiPortInfo};
pub use project::{
    AudioClipData, AutomationClipData, AutomationPointData, MasterData, MixerChannelData,
    MixerData, PluginReferenceData, Project, ProjectAudioClip, ProjectDocument, ProjectTrack,
};
pub use rustdaw_sequencer::{Tick, PPQ};
pub use sample_kit::{SampleKit, SamplePad};
pub use session::{LiveMidiTake, RecordedMidiEvent};
pub use session::{
    PlaybackMode, PlaybackSession, SessionHandle, TimelineAudioClip, TimelineClipSpec,
    TrackStripSettings,
};
pub use transport::{LoopWrap, Transport, TransportBlock, TransportState};
pub use windows::{build_project_session, ProjectWindow, ProjectWindowInfo, ProjectWindows};

use core::fmt;

/// A transport or project error. It names the rejected value or stage.
#[derive(Debug, Clone, PartialEq)]
pub enum ProjectError {
    /// The sample rate is outside `8_000..=384_000`.
    InvalidSampleRate(u32),
    /// A transport command or position is invalid.
    Transport(String),
    /// A project document is invalid or has an unsupported version.
    InvalidProject(String),
    /// A file could not be read or written.
    Io(String),
    /// An audio encoder failed.
    Encode(String),
    /// A MIDI file is malformed or outside the supported subset.
    Midi(String),
    /// An audio or MIDI recording operation failed.
    Record(String),
    /// An audio file could not be decoded or resampled.
    Audio(String),
    /// An FL Studio project file is malformed or uses an unsupported chunk.
    Flp(String),
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSampleRate(rate) => {
                write!(f, "sample rate {rate} is outside 8000..=384000")
            }
            Self::Transport(message) => write!(f, "transport error: {message}"),
            Self::InvalidProject(message) => write!(f, "invalid project: {message}"),
            Self::Io(message) => write!(f, "project I/O error: {message}"),
            Self::Encode(message) => write!(f, "audio encode error: {message}"),
            Self::Midi(message) => write!(f, "MIDI error: {message}"),
            Self::Record(message) => write!(f, "recording error: {message}"),
            Self::Audio(message) => write!(f, "audio clip error: {message}"),
            Self::Flp(message) => write!(f, "FLP error: {message}"),
        }
    }
}

impl std::error::Error for ProjectError {}
