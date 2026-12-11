//! Multi-track audio recording.
//!
//! `TAudioRecorder` (248 bytes) owns one take at `+0x24`, a source at `+0x1C`
//! and two callbacks. `TAudioRecorderTake` (200 bytes) starts with a
//! `0x40000`-frame buffer at `+0x40`, a capacity at `+0x48`, a write position
//! at `+0x50` and two locks at `+0x58` and `+0x80`. See
//! `docs/re-notes/10-audio-recording.md` section 2.

use rustdaw_engine::AudioBlock;

use crate::RecordError;

/// Initial take capacity in frames, from `TAudioRecorderTake+0x48`.
pub const TAKE_INITIAL_CAPACITY: usize = 0x40000;

/// Slack added when a take buffer must grow, from `0xE65D80`.
pub const TAKE_GROWTH: usize = 0x40000;

/// Take path limit in characters, from the `0x104` check at `0xE65F00`.
pub const TAKE_PATH_LIMIT: usize = 0x104;

/// Peak below which a take counts as silent.
pub const SILENCE_PEAK: f32 = 1.0e-6;

/// Sample format for a take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitDepth {
    /// 16-bit integer.
    I16,
    /// 24-bit integer.
    I24,
    /// 32-bit integer.
    I32,
    /// 32-bit float.
    F32,
}

impl BitDepth {
    /// Bytes per sample.
    pub const fn bytes(self) -> usize {
        match self {
            Self::I16 => 2,
            Self::I24 => 3,
            Self::I32 | Self::F32 => 4,
        }
    }

    /// Map the reference mode at `TAudioRecorder+0x5C` to a depth.
    ///
    /// Mode 1 selects 24-bit, mode 2 selects 32-bit float, mode 3 selects
    /// 32-bit integer and every other value selects 16-bit. The branches are
    /// confirmed at `0xE6C175`; the mode numbers are **candidate** labels.
    pub const fn from_mode(mode: i32) -> Self {
        match mode {
            1 => Self::I24,
            2 => Self::F32,
            3 => Self::I32,
            _ => Self::I16,
        }
    }
}

/// Audio format for a recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordFormat {
    /// Channel count.
    pub channels: usize,
    /// Sample rate in hertz.
    pub sample_rate: u32,
    /// Sample depth.
    pub bit_depth: BitDepth,
}

impl RecordFormat {
    /// Create a format. Channels and sample rate must be non-zero.
    pub fn new(
        channels: usize,
        sample_rate: u32,
        bit_depth: BitDepth,
    ) -> Result<Self, RecordError> {
        if channels == 0 {
            return Err(RecordError::InvalidChannels(channels));
        }
        if sample_rate == 0 {
            return Err(RecordError::InvalidSampleRate(sample_rate));
        }
        Ok(Self {
            channels,
            sample_rate,
            bit_depth,
        })
    }
}

/// One recorded take.
#[derive(Clone, Debug, PartialEq)]
pub struct Take {
    id: u64,
    track: u32,
    index: u32,
    name: String,
    path: Option<String>,
    format: RecordFormat,
    start_sample: i64,
    end_sample: Option<i64>,
    capacity: usize,
    planes: Vec<Vec<f32>>,
    peak: f32,
}

impl Take {
    /// Take id.
    pub const fn id(&self) -> u64 {
        self.id
    }

    /// Playlist track.
    pub const fn track(&self) -> u32 {
        self.track
    }

    /// One-based take number on the track.
    pub const fn index(&self) -> u32 {
        self.index
    }

    /// Take name, `%s (Take %d)` in the reference.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Disk path when disk recording is on.
    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// Take format.
    pub const fn format(&self) -> RecordFormat {
        self.format
    }

    /// First sample on the timeline.
    pub const fn start_sample(&self) -> i64 {
        self.start_sample
    }

    /// Last sample on the timeline, once the take is closed.
    pub const fn end_sample(&self) -> Option<i64> {
        self.end_sample
    }

    /// Capacity in frames. It starts at `0x40000` and grows in `0x40000`
    /// steps plus the appended frame count.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Recorded frames.
    pub fn frames(&self) -> usize {
        self.planes.first().map_or(0, Vec::len)
    }

    /// Channel count.
    pub const fn channels(&self) -> usize {
        self.format.channels
    }

    /// One channel plane.
    pub fn channel(&self, channel: usize) -> &[f32] {
        &self.planes[channel]
    }

    /// Peak sample seen so far.
    pub const fn peak(&self) -> f32 {
        self.peak
    }

    /// True when every appended sample stays below `SILENCE_PEAK`.
    pub fn is_silent(&self) -> bool {
        self.peak < SILENCE_PEAK
    }

    /// Write the take to a WAV file with its recorded depth.
    ///
    /// Samples are interleaved in the file. Integer depths clamp to full
    /// scale and round; float keeps the recorded values unchanged.
    pub fn write_wav(&self, path: impl AsRef<std::path::Path>) -> Result<(), RecordError> {
        let spec = match self.format.bit_depth {
            BitDepth::I16 => hound::WavSpec {
                channels: self.format.channels as u16,
                sample_rate: self.format.sample_rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
            BitDepth::I24 => hound::WavSpec {
                channels: self.format.channels as u16,
                sample_rate: self.format.sample_rate,
                bits_per_sample: 24,
                sample_format: hound::SampleFormat::Int,
            },
            BitDepth::I32 => hound::WavSpec {
                channels: self.format.channels as u16,
                sample_rate: self.format.sample_rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Int,
            },
            BitDepth::F32 => hound::WavSpec {
                channels: self.format.channels as u16,
                sample_rate: self.format.sample_rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        };
        let mut writer = hound::WavWriter::create(path, spec)
            .map_err(|error| RecordError::Wav(error.to_string()))?;
        for frame in 0..self.frames() {
            for channel in 0..self.format.channels {
                let sample = self.planes[channel].get(frame).copied().unwrap_or(0.0);
                match self.format.bit_depth {
                    BitDepth::I16 => writer
                        .write_sample(to_i16(sample))
                        .map_err(|error| RecordError::Wav(error.to_string()))?,
                    BitDepth::I24 => writer
                        .write_sample(to_i24(sample))
                        .map_err(|error| RecordError::Wav(error.to_string()))?,
                    BitDepth::I32 => writer
                        .write_sample(to_i32(sample))
                        .map_err(|error| RecordError::Wav(error.to_string()))?,
                    BitDepth::F32 => writer
                        .write_sample(sample)
                        .map_err(|error| RecordError::Wav(error.to_string()))?,
                }
            }
        }
        writer
            .finalize()
            .map_err(|error| RecordError::Wav(error.to_string()))
    }

    fn new(
        id: u64,
        track: u32,
        index: u32,
        name: String,
        path: Option<String>,
        format: RecordFormat,
        start_sample: i64,
    ) -> Result<Self, RecordError> {
        if let Some(path) = &path {
            if path.chars().count() > TAKE_PATH_LIMIT {
                return Err(RecordError::PathTooLong(path.chars().count()));
            }
        }
        Ok(Self {
            id,
            track,
            index,
            name,
            path,
            format,
            start_sample,
            end_sample: None,
            capacity: TAKE_INITIAL_CAPACITY,
            planes: vec![Vec::new(); format.channels],
            peak: 0.0,
        })
    }

    fn append(&mut self, block: &AudioBlock, gain: f32) -> Result<(), RecordError> {
        if block.channels() != self.format.channels {
            return Err(RecordError::ChannelMismatch {
                expected: self.format.channels,
                actual: block.channels(),
            });
        }
        let needed = self.frames() + block.frames();
        if needed > self.capacity {
            self.capacity = self.capacity + block.frames() + TAKE_GROWTH;
        }
        let frames = self.frames();
        let mut peak = self.peak;
        for channel in 0..self.format.channels {
            let plane = &mut self.planes[channel];
            for sample in block.channel(channel) {
                let value = *sample * gain;
                peak = peak.max(value.abs());
                plane.push(value);
            }
        }
        debug_assert_eq!(self.frames(), frames + block.frames());
        debug_assert!(self.planes.iter().all(|plane| plane.len() == self.frames()));
        self.peak = peak;
        Ok(())
    }

    fn finish(&mut self, end_sample: i64) {
        self.end_sample = Some(end_sample);
    }
}

fn to_i16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
}

fn to_i24(sample: f32) -> i32 {
    (sample.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32
}

fn to_i32(sample: f32) -> i32 {
    (sample.clamp(-1.0, 1.0) * 2_147_483_520.0).round() as i32
}

/// One armed track.
#[derive(Clone, Debug, PartialEq)]
pub struct ArmedTrack {
    track: u32,
    name: String,
    gain: f32,
    muted: bool,
}

impl ArmedTrack {
    /// Playlist track.
    pub const fn track(&self) -> u32 {
        self.track
    }

    /// Base name for take names.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Track level applied when recording.
    pub const fn gain(&self) -> f32 {
        self.gain
    }

    /// True when the track is muted.
    pub const fn muted(&self) -> bool {
        self.muted
    }
}

/// Recorder state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecorderState {
    /// No armed track has a take.
    #[default]
    Idle,
    /// At least one track is armed.
    Armed,
    /// A take is open on every armed track.
    Recording,
}

/// Recording options. The names follow the reference menu strings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RecordOptions {
    /// Take sample depth.
    pub bit_depth: BitDepth,
    /// Write takes to disk while recording.
    pub disk_recording: bool,
    /// Apply track level and mute to the recorded signal.
    pub apply_track_level: bool,
    /// Drop takes below `SILENCE_PEAK` when recording stops.
    pub ignore_silent_takes: bool,
    /// Ask the transport to start when recording starts.
    pub recording_starts_playback: bool,
    /// Count-in bars before the first sample.
    pub precount_bars: u32,
}

impl Default for RecordOptions {
    fn default() -> Self {
        Self {
            bit_depth: BitDepth::I24,
            disk_recording: false,
            apply_track_level: false,
            ignore_silent_takes: false,
            recording_starts_playback: false,
            precount_bars: 0,
        }
    }
}

/// Multi-track recorder with one open take per armed track.
#[derive(Clone, Debug)]
pub struct Recorder {
    format: RecordFormat,
    options: RecordOptions,
    armed: Vec<ArmedTrack>,
    takes: Vec<Take>,
    next_take_id: u64,
    start_sample: i64,
    started_playback: bool,
}

impl Recorder {
    /// Create a recorder for one format.
    pub fn new(format: RecordFormat, options: RecordOptions) -> Self {
        Self {
            format,
            options,
            armed: Vec::new(),
            takes: Vec::new(),
            next_take_id: 1,
            start_sample: 0,
            started_playback: false,
        }
    }

    /// Recorder format.
    pub const fn format(&self) -> RecordFormat {
        self.format
    }

    /// Current options.
    pub const fn options(&self) -> RecordOptions {
        self.options
    }

    /// Replace the options.
    pub fn set_options(&mut self, options: RecordOptions) {
        self.options = options;
    }

    /// True while takes are open.
    pub fn recording(&self) -> bool {
        self.state() == RecorderState::Recording
    }

    /// Current state.
    pub fn state(&self) -> RecorderState {
        if self.takes.iter().any(|take| take.end_sample.is_none()) {
            RecorderState::Recording
        } else if self.armed.is_empty() {
            RecorderState::Idle
        } else {
            RecorderState::Armed
        }
    }

    /// Arm a track and give it a take base name.
    pub fn arm(&mut self, track: u32, name: &str) -> Result<(), RecordError> {
        if name.is_empty() {
            return Err(RecordError::EmptyName);
        }
        if self.armed.iter().any(|item| item.track == track) {
            return Err(RecordError::AlreadyArmed(track));
        }
        self.armed.push(ArmedTrack {
            track,
            name: name.to_string(),
            gain: 1.0,
            muted: false,
        });
        Ok(())
    }

    /// Disarm a track.
    pub fn disarm(&mut self, track: u32) {
        self.armed.retain(|item| item.track != track);
    }

    /// True when the track is armed.
    pub fn is_armed(&self, track: u32) -> bool {
        self.armed.iter().any(|item| item.track == track)
    }

    /// Armed tracks.
    pub fn armed(&self) -> &[ArmedTrack] {
        &self.armed
    }

    /// Set the track level used when `apply_track_level` is on.
    pub fn set_track_gain(&mut self, track: u32, gain: f32) -> Result<(), RecordError> {
        let item = self
            .armed
            .iter_mut()
            .find(|item| item.track == track)
            .ok_or(RecordError::NotArmed(track))?;
        if !gain.is_finite() || gain < 0.0 {
            return Err(RecordError::InvalidGain(gain));
        }
        item.gain = gain;
        Ok(())
    }

    /// Mute or unmute an armed track.
    pub fn set_track_muted(&mut self, track: u32, muted: bool) -> Result<(), RecordError> {
        let item = self
            .armed
            .iter_mut()
            .find(|item| item.track == track)
            .ok_or(RecordError::NotArmed(track))?;
        item.muted = muted;
        Ok(())
    }

    /// True when the start requested transport playback.
    pub const fn started_playback(&self) -> bool {
        self.started_playback
    }

    /// Count-in length in samples for `precount_bars` 4/4 bars at `bpm`.
    pub fn precount_samples(&self, bpm: f64) -> Result<u64, RecordError> {
        if !bpm.is_finite() || bpm <= 0.0 {
            return Err(RecordError::InvalidTempo(bpm));
        }
        let seconds = self.options.precount_bars as f64 * 4.0 * 60.0 / bpm;
        Ok((seconds * self.format.sample_rate as f64).round() as u64)
    }

    /// Start recording at a timeline sample. One take opens per armed track.
    pub fn start(&mut self, start_sample: i64) -> Result<(), RecordError> {
        if self.state() == RecorderState::Recording {
            return Err(RecordError::AlreadyRecording);
        }
        if self.armed.is_empty() {
            return Err(RecordError::NotArmed(0));
        }
        self.start_sample = start_sample;
        self.started_playback = self.options.recording_starts_playback;
        for armed in &self.armed {
            let index = self
                .takes
                .iter()
                .filter(|take| take.track == armed.track)
                .count() as u32
                + 1;
            let name = format!("{} (Take {})", armed.name, index);
            let path = if self.options.disk_recording {
                Some(format!("{name}.wav"))
            } else {
                None
            };
            let take = Take::new(
                self.next_take_id,
                armed.track,
                index,
                name,
                path,
                RecordFormat {
                    bit_depth: self.options.bit_depth,
                    ..self.format
                },
                start_sample,
            )?;
            self.next_take_id += 1;
            self.takes.push(take);
        }
        Ok(())
    }

    /// Append one block for every armed track that appears in `blocks`.
    ///
    /// A missing source is skipped, so a recorder can run while only one of
    /// several armed tracks has an input. Track level and mute are applied
    /// when `apply_track_level` is on.
    pub fn process(&mut self, blocks: &[(u32, &AudioBlock)]) -> Result<usize, RecordError> {
        let mut frames = 0;
        for armed in &self.armed {
            let Some((_, block)) = blocks.iter().find(|(track, _)| *track == armed.track) else {
                continue;
            };
            let Some(take) = self
                .takes
                .iter_mut()
                .rev()
                .find(|take| take.track == armed.track && take.end_sample.is_none())
            else {
                return Err(RecordError::NotRecording);
            };
            let gain = if self.options.apply_track_level {
                if armed.muted {
                    0.0
                } else {
                    armed.gain
                }
            } else {
                1.0
            };
            take.append(block, gain)?;
            frames = block.frames();
        }
        Ok(frames)
    }

    /// Stop recording and close every open take. Silent takes are dropped
    /// when `ignore_silent_takes` is on.
    pub fn stop(&mut self, end_sample: i64) -> Result<Vec<u64>, RecordError> {
        let open: Vec<u64> = self
            .takes
            .iter()
            .filter(|take| take.end_sample.is_none())
            .map(|take| take.id())
            .collect();
        if open.is_empty() {
            return Err(RecordError::NotRecording);
        }
        for take in &mut self.takes {
            if open.contains(&take.id()) {
                take.finish(end_sample);
            }
        }
        if self.options.ignore_silent_takes {
            self.takes
                .retain(|take| !(open.contains(&take.id()) && take.is_silent()));
        }
        Ok(open
            .into_iter()
            .filter(|id| self.takes.iter().any(|take| take.id() == *id))
            .collect())
    }

    /// All takes, oldest first.
    pub fn takes(&self) -> &[Take] {
        &self.takes
    }

    /// Takes for one track.
    pub fn takes_for(&self, track: u32) -> impl Iterator<Item = &Take> {
        self.takes.iter().filter(move |take| take.track == track)
    }

    /// One take by id.
    pub fn take(&self, id: u64) -> Option<&Take> {
        self.takes.iter().find(|take| take.id() == id)
    }

    /// Write one closed take to a WAV file.
    pub fn write_take_wav(
        &self,
        id: u64,
        path: impl AsRef<std::path::Path>,
    ) -> Result<(), RecordError> {
        self.take(id)
            .ok_or(RecordError::UnknownTake(id))?
            .write_wav(path)
    }

    /// Recording start sample.
    pub const fn start_sample(&self) -> i64 {
        self.start_sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mono_block(value: f32, frames: usize) -> AudioBlock {
        AudioBlock::filled(1, frames, value).unwrap()
    }

    #[test]
    fn a_recorded_sine_writes_a_valid_wav() {
        const RATE: u32 = 48_000;
        const FRAMES: usize = 4_800;
        let format = RecordFormat::new(1, RATE, BitDepth::F32).unwrap();
        let options = RecordOptions {
            bit_depth: BitDepth::F32,
            ..RecordOptions::default()
        };
        let mut recorder = Recorder::new(format, options);
        recorder.arm(0, "Sine").unwrap();
        recorder.start(0).unwrap();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        for (index, sample) in block.channel_mut(0).iter_mut().enumerate() {
            let time = index as f32 / RATE as f32;
            *sample = (core::f32::consts::TAU * 440.0 * time).sin() * 0.5;
        }
        recorder.process(&[(0, &block)]).unwrap();
        let ids = recorder.stop(FRAMES as i64).unwrap();
        let take = recorder.take(ids[0]).unwrap();
        assert!((take.peak() - 0.5).abs() < 0.01);

        let path = std::env::temp_dir().join(format!(
            "rustdaw-take-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        recorder.write_take_wav(ids[0], &path).unwrap();

        let mut reader = hound::WavReader::open(&path).unwrap();
        let spec = reader.spec();
        assert_eq!(spec.channels, 1);
        assert_eq!(spec.sample_rate, RATE);
        assert_eq!(spec.bits_per_sample, 32);
        assert_eq!(spec.sample_format, hound::SampleFormat::Float);
        let samples: Vec<f32> = reader.samples::<f32>().map(Result::unwrap).collect();
        assert_eq!(samples.len(), FRAMES);
        let peak = samples
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak > 0.49, "decoded peak was {peak}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn every_integer_take_depth_writes_a_valid_wav() {
        for (depth, bits, scale) in [
            (BitDepth::I16, 16_u16, f32::from(i16::MAX)),
            (BitDepth::I24, 24_u16, 8_388_607.0),
            (BitDepth::I32, 32_u16, 2_147_483_520.0),
        ] {
            let format = RecordFormat::new(1, 48_000, depth).unwrap();
            let options = RecordOptions {
                bit_depth: depth,
                ..RecordOptions::default()
            };
            let mut recorder = Recorder::new(format, options);
            recorder.arm(0, "Half").unwrap();
            recorder.start(0).unwrap();
            let block = AudioBlock::filled(1, 64, 0.5).unwrap();
            recorder.process(&[(0, &block)]).unwrap();
            let ids = recorder.stop(64).unwrap();

            let path = std::env::temp_dir().join(format!(
                "rustdaw-take-int-{}-{}-{}.wav",
                std::process::id(),
                bits,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            recorder.write_take_wav(ids[0], &path).unwrap();
            let mut reader = hound::WavReader::open(&path).unwrap();
            let spec = reader.spec();
            assert_eq!(spec.bits_per_sample, bits);
            assert_eq!(spec.sample_format, hound::SampleFormat::Int);
            let peak = match depth {
                BitDepth::I16 => reader
                    .samples::<i16>()
                    .map(Result::unwrap)
                    .map(|sample| f32::from(sample).abs() / scale)
                    .fold(0.0_f32, f32::max),
                BitDepth::I24 | BitDepth::I32 => reader
                    .samples::<i32>()
                    .map(Result::unwrap)
                    .map(|sample| (sample as f32).abs() / scale)
                    .fold(0.0_f32, f32::max),
                BitDepth::F32 => unreachable!(),
            };
            assert!((peak - 0.5).abs() < 0.001, "{bits}-bit peak {peak}");
            drop(reader);
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn records_one_take_per_armed_track() {
        let format = RecordFormat::new(1, 48_000, BitDepth::F32).unwrap();
        let mut recorder = Recorder::new(format, RecordOptions::default());
        recorder.arm(1, "Guitar").unwrap();
        recorder.arm(2, "Bass").unwrap();
        assert_eq!(recorder.state(), RecorderState::Armed);
        recorder.start(100).unwrap();
        assert_eq!(recorder.state(), RecorderState::Recording);
        let left = mono_block(0.5, 4);
        let right = mono_block(-0.25, 4);
        recorder.process(&[(1, &left), (2, &right)]).unwrap();
        let kept = recorder.stop(104).unwrap();
        assert_eq!(kept.len(), 2);
        assert_eq!(recorder.state(), RecorderState::Armed);
        let guitar = recorder.takes_for(1).next().unwrap();
        assert_eq!(guitar.name(), "Guitar (Take 1)");
        assert_eq!(guitar.frames(), 4);
        assert_eq!(guitar.start_sample(), 100);
        assert_eq!(guitar.end_sample(), Some(104));
        assert_eq!(guitar.channel(0), &[0.5, 0.5, 0.5, 0.5]);
        assert_eq!(guitar.capacity(), TAKE_INITIAL_CAPACITY);
    }

    #[test]
    fn stereo_takes_stay_planar_across_blocks() {
        let format = RecordFormat::new(2, 48_000, BitDepth::F32).unwrap();
        let mut recorder = Recorder::new(format, RecordOptions::default());
        recorder.arm(1, "Keys").unwrap();
        recorder.start(0).unwrap();
        let mut first = AudioBlock::new(2, 2).unwrap();
        first.channel_mut(0).fill(1.0);
        first.channel_mut(1).fill(2.0);
        let mut second = AudioBlock::new(2, 2).unwrap();
        second.channel_mut(0).fill(3.0);
        second.channel_mut(1).fill(4.0);
        recorder.process(&[(1, &first)]).unwrap();
        recorder.process(&[(1, &second)]).unwrap();
        recorder.stop(4).unwrap();
        let take = recorder.takes().first().unwrap();
        assert_eq!(take.frames(), 4);
        assert_eq!(take.channel(0), &[1.0, 1.0, 3.0, 3.0]);
        assert_eq!(take.channel(1), &[2.0, 2.0, 4.0, 4.0]);
    }

    #[test]
    fn precount_uses_four_four_bars() {
        let format = RecordFormat::new(1, 48_000, BitDepth::F32).unwrap();
        let options = RecordOptions {
            precount_bars: 2,
            ..RecordOptions::default()
        };
        let recorder = Recorder::new(format, options);
        assert_eq!(recorder.precount_samples(120.0).unwrap(), 192_000);
        assert!(recorder.precount_samples(0.0).is_err());
    }

    #[test]
    fn take_capacity_grows_like_the_reference() {
        let format = RecordFormat::new(1, 48_000, BitDepth::I24).unwrap();
        let mut recorder = Recorder::new(format, RecordOptions::default());
        recorder.arm(1, "Vocal").unwrap();
        recorder.start(0).unwrap();
        let big = mono_block(0.1, TAKE_INITIAL_CAPACITY);
        recorder.process(&[(1, &big)]).unwrap();
        let small = mono_block(0.1, 4);
        recorder.process(&[(1, &small)]).unwrap();
        let take = recorder.takes_for(1).next().unwrap();
        assert_eq!(take.frames(), TAKE_INITIAL_CAPACITY + 4);
        assert_eq!(take.capacity(), TAKE_INITIAL_CAPACITY + 4 + TAKE_GROWTH);
    }

    #[test]
    fn track_level_and_mute_apply_to_takes() {
        let format = RecordFormat::new(1, 44_100, BitDepth::I16).unwrap();
        let options = RecordOptions {
            apply_track_level: true,
            ..RecordOptions::default()
        };
        let mut recorder = Recorder::new(format, options);
        recorder.arm(4, "Synth").unwrap();
        recorder.arm(5, "Drums").unwrap();
        recorder.set_track_gain(4, 0.5).unwrap();
        recorder.set_track_muted(5, true).unwrap();
        recorder.start(0).unwrap();
        let block = mono_block(1.0, 3);
        recorder.process(&[(4, &block), (5, &block)]).unwrap();
        recorder.stop(3).unwrap();
        assert_eq!(recorder.takes_for(4).next().unwrap().channel(0), &[0.5; 3]);
        assert_eq!(recorder.takes_for(5).next().unwrap().channel(0), &[0.0; 3]);
    }

    #[test]
    fn silent_takes_are_dropped_when_ignored() {
        let format = RecordFormat::new(1, 48_000, BitDepth::F32).unwrap();
        let options = RecordOptions {
            ignore_silent_takes: true,
            ..RecordOptions::default()
        };
        let mut recorder = Recorder::new(format, options);
        recorder.arm(1, "Loud").unwrap();
        recorder.arm(2, "Quiet").unwrap();
        recorder.start(0).unwrap();
        let loud = mono_block(0.2, 8);
        let quiet = mono_block(0.0, 8);
        recorder.process(&[(1, &loud), (2, &quiet)]).unwrap();
        let kept = recorder.stop(8).unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(recorder.takes().len(), 1);
        assert_eq!(recorder.takes()[0].track(), 1);
    }

    #[test]
    fn start_and_stop_reject_bad_state() {
        let format = RecordFormat::new(2, 48_000, BitDepth::F32).unwrap();
        let mut recorder = Recorder::new(format, RecordOptions::default());
        assert_eq!(recorder.start(0), Err(RecordError::NotArmed(0)));
        recorder.arm(1, "Track").unwrap();
        recorder.start(0).unwrap();
        assert_eq!(recorder.start(1), Err(RecordError::AlreadyRecording));
        recorder.stop(4).unwrap();
        assert_eq!(recorder.stop(8), Err(RecordError::NotRecording));
        assert_eq!(recorder.arm(1, "Again"), Err(RecordError::AlreadyArmed(1)));
        assert_eq!(recorder.arm(2, ""), Err(RecordError::EmptyName));
    }

    #[test]
    fn take_numbers_continue_on_the_track() {
        let format = RecordFormat::new(1, 48_000, BitDepth::I32).unwrap();
        let mut recorder = Recorder::new(format, RecordOptions::default());
        recorder.arm(9, "Guitar").unwrap();
        recorder.start(0).unwrap();
        recorder.process(&[(9, &mono_block(0.1, 2))]).unwrap();
        recorder.stop(2).unwrap();
        recorder.start(2).unwrap();
        recorder.process(&[(9, &mono_block(0.1, 2))]).unwrap();
        recorder.stop(4).unwrap();
        let names: Vec<&str> = recorder.takes().iter().map(Take::name).collect();
        assert_eq!(names, ["Guitar (Take 1)", "Guitar (Take 2)"]);
    }

    #[test]
    fn disk_recording_sets_path_and_depth() {
        let format = RecordFormat::new(1, 96_000, BitDepth::I16).unwrap();
        let options = RecordOptions {
            disk_recording: true,
            bit_depth: BitDepth::F32,
            ..RecordOptions::default()
        };
        let mut recorder = Recorder::new(format, options);
        recorder.arm(3, "Piano").unwrap();
        recorder.start(0).unwrap();
        recorder.stop(1).unwrap();
        let take = recorder.takes().first().unwrap();
        assert_eq!(take.path(), Some("Piano (Take 1).wav"));
        assert_eq!(take.format().bit_depth, BitDepth::F32);
        assert_eq!(BitDepth::from_mode(3), BitDepth::I32);
        assert_eq!(BitDepth::from_mode(2).bytes(), 4);
    }
}
