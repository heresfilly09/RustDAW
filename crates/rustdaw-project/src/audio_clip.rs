//! Audio clip import and resampling.
//!
//! A playlist audio clip names a source outside the pattern bank. This module
//! turns a WAV, FLAC or MP3 file into planar f32 samples at the device rate so
//! the session can play it on the timeline.

use std::path::Path;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::ProjectError;

/// Decoded audio at the target sample rate.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioClip {
    name: String,
    sample_rate: u32,
    source_sample_rate: u32,
    frames: usize,
    planes: Vec<Vec<f32>>,
}

impl AudioClip {
    /// Decode a file and resample it to `target_rate`.
    ///
    /// Symphonia decodes WAV and MP3; claxon decodes FLAC because symphonia
    /// 0.5 cannot probe the short FLAC streams that the project encoder writes.
    pub fn load(path: impl AsRef<Path>, target_rate: u32) -> Result<Self, ProjectError> {
        let path = path.as_ref();
        if !(8_000..=384_000).contains(&target_rate) {
            return Err(ProjectError::InvalidSampleRate(target_rate));
        }
        if path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("flac"))
        {
            return Self::load_flac(path, target_rate);
        }
        let file =
            std::fs::File::open(path).map_err(|error| ProjectError::Io(error.to_string()))?;
        let source = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(extension) = path.extension().and_then(|value| value.to_str()) {
            hint.with_extension(extension);
        }
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                source,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .map_err(|error| ProjectError::Audio(format!("probe: {error}")))?;
        let mut format = probed.format;
        let track = format
            .default_track()
            .ok_or_else(|| ProjectError::Audio("file has no audio track".into()))?;
        let track_id = track.id;
        let source_sample_rate = track
            .codec_params
            .sample_rate
            .ok_or_else(|| ProjectError::Audio("track has no sample rate".into()))?;
        let mut decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .map_err(|error| ProjectError::Audio(format!("decoder: {error}")))?;

        let mut channels = 0usize;
        let mut planes: Vec<Vec<f32>> = Vec::new();
        loop {
            let packet = match format.next_packet() {
                Ok(packet) => packet,
                Err(SymphoniaError::IoError(error))
                    if error.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    break;
                }
                Err(error) => return Err(ProjectError::Audio(format!("read: {error}"))),
            };
            if packet.track_id() != track_id {
                continue;
            }
            let decoded = match decoder.decode(&packet) {
                Ok(decoded) => decoded,
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(error) => return Err(ProjectError::Audio(format!("decode: {error}"))),
            };
            let spec = *decoded.spec();
            if planes.is_empty() {
                channels = spec.channels.count();
                if channels == 0 {
                    return Err(ProjectError::Audio("track has no channels".into()));
                }
                planes = vec![Vec::new(); channels];
            }
            let decoded_frames = decoded.frames();
            let mut buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
            buffer.copy_interleaved_ref(decoded);
            let samples = buffer.samples();
            for frame in 0..decoded_frames {
                for (channel, plane) in planes.iter_mut().enumerate() {
                    plane.push(samples[frame * channels + channel]);
                }
            }
        }
        Self::finish(path, target_rate, source_sample_rate, planes)
    }

    /// Decode FLAC with claxon. Symphonia 0.5 cannot probe some FLAC streams
    /// that claxon reads, including short files from the project encoder.
    fn load_flac(path: &Path, target_rate: u32) -> Result<Self, ProjectError> {
        let mut reader = claxon::FlacReader::open(path)
            .map_err(|error| ProjectError::Audio(format!("FLAC: {error}")))?;
        let source_sample_rate = reader.streaminfo().sample_rate;
        let channels = reader.streaminfo().channels as usize;
        if channels == 0 {
            return Err(ProjectError::Audio("FLAC has no channels".into()));
        }
        let scale = 1.0 / (1_u32 << (reader.streaminfo().bits_per_sample - 1)) as f32;
        let mut planes = vec![Vec::new(); channels];
        for (index, sample) in reader.samples().enumerate() {
            let sample = sample.map_err(|error| ProjectError::Audio(format!("FLAC: {error}")))?;
            planes[index % channels].push(sample as f32 * scale);
        }
        Self::finish(path, target_rate, source_sample_rate, planes)
    }

    fn finish(
        path: &Path,
        target_rate: u32,
        source_sample_rate: u32,
        mut planes: Vec<Vec<f32>>,
    ) -> Result<Self, ProjectError> {
        if planes.is_empty() || planes[0].is_empty() {
            return Err(ProjectError::Audio("file has no audio samples".into()));
        }
        if source_sample_rate != target_rate {
            planes = resample(&planes, source_sample_rate, target_rate);
        }
        let frames = planes[0].len();
        let name = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("audio")
            .to_string();
        Ok(Self {
            name,
            sample_rate: target_rate,
            source_sample_rate,
            frames,
            planes,
        })
    }

    /// Display name from the file stem.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Sample rate after resampling.
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Sample rate stored in the file.
    pub const fn source_sample_rate(&self) -> u32 {
        self.source_sample_rate
    }

    /// Frames per channel after resampling.
    pub const fn frames(&self) -> usize {
        self.frames
    }

    /// Channel count.
    pub fn channels(&self) -> usize {
        self.planes.len()
    }

    /// One channel plane.
    pub fn channel(&self, channel: usize) -> &[f32] {
        &self.planes[channel]
    }

    /// One sample for an output channel at a source frame. Mono sources feed
    /// every output; a mono output averages stereo sources.
    pub fn channel_sample(&self, channel: usize, output_channels: usize, frame: usize) -> f32 {
        if self.planes.len() == 1 {
            return self.planes[0][frame];
        }
        if output_channels == 1 {
            return self.planes.iter().map(|plane| plane[frame]).sum::<f32>()
                / self.planes.len() as f32;
        }
        self.planes[channel.min(self.planes.len() - 1)][frame]
    }

    /// Highest absolute sample.
    pub fn peak(&self) -> f32 {
        self.planes
            .iter()
            .flat_map(|plane| plane.iter())
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    }

    /// Duration in seconds.
    pub fn seconds(&self) -> f64 {
        self.frames as f64 / f64::from(self.sample_rate)
    }
}

fn resample(planes: &[Vec<f32>], source_rate: u32, target_rate: u32) -> Vec<Vec<f32>> {
    let source_frames = planes[0].len();
    let target_frames =
        (source_frames as f64 * f64::from(target_rate) / f64::from(source_rate)).round() as usize;
    let ratio = f64::from(source_rate) / f64::from(target_rate);
    let mut output = vec![Vec::with_capacity(target_frames); planes.len()];
    for frame in 0..target_frames {
        let position = frame as f64 * ratio;
        let index = position.floor() as usize;
        let fraction = (position - index as f64) as f32;
        for (channel, plane) in planes.iter().enumerate() {
            let first = plane[index.min(source_frames - 1)];
            let second = plane[(index + 1).min(source_frames - 1)];
            output[channel].push(first + (second - first) * fraction);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{write_flac, write_mp3, RenderedAudio};

    fn temp_path(extension: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "rustdaw-audio-clip-{}-{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            extension
        ))
    }

    fn sine(sample_rate: u32, frames: usize) -> RenderedAudio {
        let samples = (0..frames)
            .map(|frame| {
                (std::f32::consts::TAU * 440.0 * frame as f32 / sample_rate as f32).sin() * 0.5
            })
            .collect();
        RenderedAudio {
            sample_rate,
            channels: 1,
            frames,
            samples,
        }
    }

    #[test]
    fn a_wav_is_resampled_to_the_device_rate() {
        let source_rate = 24_000;
        let audio = sine(source_rate, 12_000);
        let path = temp_path("wav");
        crate::export::write_wav(&path, &audio, crate::export::WavDepth::Int16).unwrap();
        let clip = AudioClip::load(&path, 48_000).unwrap();
        assert_eq!(clip.source_sample_rate(), 24_000);
        assert_eq!(clip.sample_rate(), 48_000);
        assert_eq!(clip.channels(), 1);
        assert!((clip.frames() as i64 - 24_000).abs() <= 1);
        assert!(clip.peak() > 0.4);
        assert!((clip.seconds() - 0.5).abs() < 0.01);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn flac_and_mp3_decode_through_the_same_path() {
        let audio = sine(48_000, 4_800);
        let flac = temp_path("flac");
        write_flac(&flac, &audio).unwrap();
        let decoded = AudioClip::load(&flac, 48_000).unwrap();
        assert_eq!(decoded.frames(), 4_800);
        assert!(decoded.peak() > 0.2);
        std::fs::remove_file(flac).unwrap();

        let mp3 = temp_path("mp3");
        write_mp3(&mp3, &audio, 128).unwrap();
        let decoded = AudioClip::load(&mp3, 48_000).unwrap();
        assert!(decoded.frames() > 4_000);
        assert!(decoded.peak() > 0.1);
        std::fs::remove_file(mp3).unwrap();
    }
}
