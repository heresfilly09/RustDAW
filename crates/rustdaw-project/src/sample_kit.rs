//! Sample-backed drum kits on project tracks.
//!
//! A track can store a [`SampleKit`] instead of a built-in preset name. The
//! kit loads each WAV, mixes it to mono at the project rate and installs it on
//! a [`DrumMachine`] pad. The project file keeps the paths, so a saved beat
//! reloads the same samples. The audio files stay outside the repository.

use std::path::Path;

use rustdaw_engine::Instrument;
use rustdaw_instruments::{DrumMachine, DrumPad, Sample};
use serde::{Deserialize, Serialize};

use crate::{audio_clip::AudioClip, ProjectError};

/// One pad in a sample kit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SamplePad {
    /// WAV path on this machine.
    pub path: String,
    /// MIDI key that triggers the pad.
    pub note: u8,
    /// Pad gain, `0.0..=1.0`.
    #[serde(default = "unity")]
    pub gain: f32,
    /// Pan, `-64..=64`.
    #[serde(default)]
    pub pan: i8,
    /// Tune in cents.
    #[serde(default)]
    pub tune_cents: f32,
    /// Linear decay in seconds. Zero plays the whole sample.
    #[serde(default)]
    pub decay: f32,
    /// Choke group, `0..=8`.
    #[serde(default)]
    pub choke: u8,
}

/// A DrumMachine built from local WAV files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SampleKit {
    /// Display name.
    pub name: String,
    /// Machine output gain, `0.0..=1.0`.
    #[serde(default = "unity")]
    pub gain: f32,
    /// Pads in machine order. At most 16.
    pub pads: Vec<SamplePad>,
}

const fn unity() -> f32 {
    1.0
}

impl SampleKit {
    /// Build a DrumMachine from the pad files.
    pub fn build(&self, sample_rate: u32) -> Result<Box<dyn Instrument>, ProjectError> {
        if self.pads.is_empty() {
            return Err(invalid("sample kit has no pads"));
        }
        if self.pads.len() > 16 {
            return Err(invalid("sample kit has more than 16 pads"));
        }
        let mut machine = DrumMachine::new(sample_rate)
            .map_err(|error| invalid(format!("drum machine: {error}")))?;
        // Clear the default 36..=51 note map first. The custom pad notes then
        // cannot collide with a default pad.
        for index in 0..16 {
            let pad = DrumPad::new(index as u8);
            machine
                .set_pad(index, pad)
                .map_err(|error| invalid(format!("clear pad {index}: {error}")))?;
        }
        for (index, pad) in self.pads.iter().enumerate() {
            let clip = AudioClip::load(Path::new(&pad.path), sample_rate)?;
            if clip.frames() == 0 {
                return Err(invalid(format!("sample {} is empty", pad.path)));
            }
            let mut data = Vec::with_capacity(clip.frames());
            for frame in 0..clip.frames() {
                data.push(clip.channel_sample(0, 1, frame));
            }
            let sample = machine
                .add_sample(
                    Sample::new(data, sample_rate, 60)
                        .map_err(|error| invalid(format!("{}: {error}", pad.path)))?,
                )
                .map_err(|error| invalid(format!("{}: {error}", pad.path)))?;
            let mut drum = DrumPad::new(pad.note);
            drum.sample = Some(sample);
            drum.gain = pad.gain;
            drum.pan = pad.pan;
            drum.tune_cents = pad.tune_cents;
            drum.decay = pad.decay;
            drum.choke = pad.choke;
            machine
                .set_pad(index, drum)
                .map_err(|error| invalid(format!("pad {index}: {error}")))?;
        }
        machine
            .set_gain(self.gain)
            .map_err(|error| invalid(format!("sample kit gain: {error}")))?;
        Ok(Box::new(machine))
    }

    /// Check the saved values before a project is written.
    pub fn validate(&self) -> Result<(), ProjectError> {
        if self.name.trim().is_empty() {
            return Err(invalid("sample kit name must not be empty"));
        }
        if self.pads.is_empty() {
            return Err(invalid("sample kit has no pads"));
        }
        if self.pads.len() > 16 {
            return Err(invalid("sample kit has more than 16 pads"));
        }
        if !self.gain.is_finite() || !(0.0..=1.0).contains(&self.gain) {
            return Err(invalid("sample kit gain is outside 0..=1"));
        }
        let mut notes = std::collections::HashSet::new();
        for pad in &self.pads {
            if !notes.insert(pad.note) {
                return Err(invalid(format!(
                    "sample pad note {} is used twice",
                    pad.note
                )));
            }
            if pad.path.trim().is_empty() {
                return Err(invalid("sample pad path is empty"));
            }
            if pad.note > 127 {
                return Err(invalid(format!("sample pad note {} is invalid", pad.note)));
            }
            if !pad.gain.is_finite() || !(0.0..=1.0).contains(&pad.gain) {
                return Err(invalid(format!("sample pad {} gain is invalid", pad.note)));
            }
            if !(-64..=64).contains(&pad.pan) {
                return Err(invalid(format!("sample pad {} pan is invalid", pad.note)));
            }
            if !pad.tune_cents.is_finite() || !(-2_400.0..=2_400.0).contains(&pad.tune_cents) {
                return Err(invalid(format!("sample pad {} tune is invalid", pad.note)));
            }
            if !pad.decay.is_finite() || !(0.0..=60.0).contains(&pad.decay) {
                return Err(invalid(format!("sample pad {} decay is invalid", pad.note)));
            }
            if pad.choke > 8 {
                return Err(invalid(format!("sample pad {} choke is invalid", pad.note)));
            }
        }
        Ok(())
    }
}

fn invalid(message: impl Into<String>) -> ProjectError {
    ProjectError::InvalidProject(format!("sample kit: {}", message.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{write_wav, RenderedAudio, WavDepth};
    use rustdaw_engine::{AudioBlock, NoteEvent, NoteEventKind};

    fn temp_path(extension: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "rustdaw-sample-kit-{}-{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            extension
        ))
    }

    fn hit(note: u8) -> NoteEvent {
        NoteEvent {
            kind: NoteEventKind::On,
            tick: 0,
            track: 0,
            pattern: 1,
            key: note,
            velocity: 120,
            pan: 0,
            pitch: 0.0,
            slide: false,
            porta: false,
            note_id: 1,
        }
    }

    #[test]
    fn a_kit_loads_a_wav_and_plays_it() {
        let path = temp_path("wav");
        let frames = 4_800;
        let samples = (0..frames)
            .map(|frame| (std::f32::consts::TAU * 220.0 * frame as f32 / 48_000.0).sin() * 0.5)
            .collect();
        write_wav(
            &path,
            &RenderedAudio {
                sample_rate: 48_000,
                channels: 1,
                frames,
                samples,
            },
            WavDepth::Int16,
        )
        .unwrap();
        let kit = SampleKit {
            name: "test".to_string(),
            gain: 1.0,
            pads: vec![SamplePad {
                path: path.to_string_lossy().into_owned(),
                note: 36,
                gain: 1.0,
                pan: 0,
                tune_cents: 0.0,
                decay: 0.0,
                choke: 0,
            }],
        };
        let mut instrument = kit.build(48_000).unwrap();
        instrument.note(&hit(36), 0);
        let mut block = AudioBlock::new(1, 512).unwrap();
        instrument.render(&mut block).unwrap();
        assert!(block.channel(0).iter().any(|sample| sample.abs() > 1e-3));
        std::fs::remove_file(path).unwrap();
    }
}
