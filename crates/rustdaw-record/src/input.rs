//! Live audio input capture through CPAL.
//!
//! The capture opens a real input stream with `cpal`, converts each callback
//! buffer to normalized `f32` interleaved samples and sends it through a
//! bounded `crossbeam_channel` queue. The audio callback never blocks: when
//! the queue is full it drops the chunk and counts it. [`CaptureBuffer`]
//! accumulates chunks into channel planes and can write a WAV file or hand
//! the take to `rustdaw-record::Recorder`.
//!
//! This module is self-contained. The crate `lib.rs` must declare
//! `pub mod input;` and the crate `Cargo.toml` needs `cpal` (0.15) and
//! `crossbeam-channel` (0.5) to build it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::{bounded, Receiver, RecvTimeoutError, Sender, TrySendError};

use crate::recorder::{BitDepth, RecordFormat, RecordOptions, Recorder};
use crate::RecordError;

/// Lowest accepted input sample rate.
pub const MIN_INPUT_RATE: u32 = 8_000;
/// Highest accepted input sample rate.
pub const MAX_INPUT_RATE: u32 = 384_000;
/// Largest accepted input buffer size in frames.
pub const MAX_INPUT_BUFFER: usize = 16_384;
/// Largest supported input channel count (mono or stereo).
pub const MAX_INPUT_CHANNELS: usize = 2;
/// Default queue depth between the CPAL callback and the consumer.
pub const DEFAULT_QUEUE_CHUNKS: usize = 256;

/// An audio input capture error. It names the rejected value or stage.
#[derive(Clone, Debug, PartialEq)]
pub enum InputError {
    /// The host has no default input device.
    NoInputDevice,
    /// No input device has the requested name.
    DeviceNotFound(String),
    /// The device could not list, build, or run the input stream.
    Device(String),
    /// No supported device format matches the requested rate and channels.
    UnsupportedConfig {
        /// Requested sample rate.
        sample_rate: u32,
        /// Requested channel count.
        channels: usize,
    },
    /// The sample rate is outside `8000..=384000`.
    InvalidSampleRate(u32),
    /// The channel count is outside `1..=2`.
    InvalidChannels(usize),
    /// The buffer size is zero or above `16384`.
    InvalidBuffer(usize),
    /// The queue capacity is zero.
    InvalidQueue(usize),
    /// A chunk or buffer shape does not match the capture.
    ShapeMismatch {
        /// Expected channel count.
        expected_channels: usize,
        /// Actual channel count.
        actual_channels: usize,
        /// Expected sample rate.
        expected_rate: u32,
        /// Actual sample rate.
        actual_rate: u32,
    },
    /// An interleaved sample slice is not a whole number of frames.
    PartialFrame {
        /// Sample count.
        samples: usize,
        /// Channel count.
        channels: usize,
    },
    /// The capture never produced a chunk before the deadline.
    TimedOut,
    /// A recording operation failed.
    Record(RecordError),
}

impl core::fmt::Display for InputError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoInputDevice => f.write_str("no default audio input device"),
            Self::DeviceNotFound(name) => write!(f, "no audio input device named {name}"),
            Self::Device(message) => write!(f, "audio input device error: {message}"),
            Self::UnsupportedConfig {
                sample_rate,
                channels,
            } => write!(
                f,
                "no input format with {sample_rate} Hz and {channels} channel(s)"
            ),
            Self::InvalidSampleRate(rate) => write!(f, "invalid input sample rate {rate}"),
            Self::InvalidChannels(channels) => write!(f, "invalid input channel count {channels}"),
            Self::InvalidBuffer(frames) => write!(f, "invalid input buffer size {frames}"),
            Self::InvalidQueue(chunks) => write!(f, "invalid input queue size {chunks}"),
            Self::ShapeMismatch {
                expected_channels,
                actual_channels,
                expected_rate,
                actual_rate,
            } => write!(
                f,
                "input shape {actual_rate} Hz/{actual_channels} ch does not match {expected_rate} Hz/{expected_channels} ch"
            ),
            Self::PartialFrame { samples, channels } => {
                write!(f, "{samples} samples is not a whole number of {channels}-channel frames")
            }
            Self::TimedOut => f.write_str("audio input timed out"),
            Self::Record(error) => write!(f, "recording error: {error}"),
        }
    }
}

impl std::error::Error for InputError {}

impl From<RecordError> for InputError {
    fn from(error: RecordError) -> Self {
        Self::Record(error)
    }
}

/// Input stream shape requested from a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputConfig {
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Input channels, 1 or 2.
    pub channels: usize,
    /// Requested device buffer size in frames.
    pub buffer_frames: usize,
}

impl InputConfig {
    /// Validate and build an input configuration.
    pub fn new(
        sample_rate: u32,
        channels: usize,
        buffer_frames: usize,
    ) -> Result<Self, InputError> {
        if !(MIN_INPUT_RATE..=MAX_INPUT_RATE).contains(&sample_rate) {
            return Err(InputError::InvalidSampleRate(sample_rate));
        }
        if !(1..=MAX_INPUT_CHANNELS).contains(&channels) {
            return Err(InputError::InvalidChannels(channels));
        }
        if buffer_frames == 0 || buffer_frames > MAX_INPUT_BUFFER {
            return Err(InputError::InvalidBuffer(buffer_frames));
        }
        Ok(Self {
            sample_rate,
            channels,
            buffer_frames,
        })
    }
}

/// Names of every input device on the default host.
pub fn input_device_names() -> Result<Vec<String>, InputError> {
    let host = cpal::default_host();
    let devices = host
        .input_devices()
        .map_err(|error| InputError::Device(error.to_string()))?;
    Ok(devices
        .map(|device| device.name().unwrap_or_else(|_| "<unnamed>".to_string()))
        .collect())
}

/// True when the default host has a default input device.
pub fn has_default_input() -> bool {
    cpal::default_host().default_input_device().is_some()
}

/// One callback buffer of normalized interleaved `f32` samples.
#[derive(Clone, Debug, PartialEq)]
pub struct InputChunk {
    sample_rate: u32,
    channels: usize,
    samples: Vec<f32>,
}

impl InputChunk {
    /// Build a chunk from interleaved samples. Samples clamp to `-1..=1`
    /// and non-finite values become zero.
    pub fn new(sample_rate: u32, channels: usize, samples: Vec<f32>) -> Result<Self, InputError> {
        if channels == 0 || channels > MAX_INPUT_CHANNELS {
            return Err(InputError::InvalidChannels(channels));
        }
        if !samples.len().is_multiple_of(channels) {
            return Err(InputError::PartialFrame {
                samples: samples.len(),
                channels,
            });
        }
        let samples = samples.into_iter().map(sanitize).collect();
        Ok(Self {
            sample_rate,
            channels,
            samples,
        })
    }

    /// Sample rate of this chunk.
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Channel count.
    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// Whole frames in the chunk.
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels.max(1)
    }

    /// Interleaved samples.
    pub fn interleaved(&self) -> &[f32] {
        &self.samples
    }

    /// Consume the chunk into interleaved samples.
    pub fn into_interleaved(self) -> Vec<f32> {
        self.samples
    }
}

fn sanitize(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Captured input samples as channel planes.
#[derive(Clone, Debug, PartialEq)]
pub struct CaptureBuffer {
    sample_rate: u32,
    planes: Vec<Vec<f32>>,
}

impl CaptureBuffer {
    /// Build an empty buffer for a sample rate and channel count.
    pub fn new(sample_rate: u32, channels: usize) -> Result<Self, InputError> {
        if !(MIN_INPUT_RATE..=MAX_INPUT_RATE).contains(&sample_rate) {
            return Err(InputError::InvalidSampleRate(sample_rate));
        }
        if !(1..=MAX_INPUT_CHANNELS).contains(&channels) {
            return Err(InputError::InvalidChannels(channels));
        }
        Ok(Self {
            sample_rate,
            planes: vec![Vec::new(); channels],
        })
    }

    /// Build an empty buffer for an input configuration.
    pub fn from_config(config: InputConfig) -> Result<Self, InputError> {
        Self::new(config.sample_rate, config.channels)
    }

    /// Sample rate of the captured audio.
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Channel count.
    pub fn channels(&self) -> usize {
        self.planes.len()
    }

    /// Whole captured frames per channel.
    pub fn frames(&self) -> usize {
        self.planes.first().map_or(0, Vec::len)
    }

    /// True when nothing has been captured.
    pub fn is_empty(&self) -> bool {
        self.frames() == 0
    }

    /// One channel plane, or an empty slice when the channel is out of range.
    pub fn plane(&self, channel: usize) -> &[f32] {
        self.planes.get(channel).map_or(&[], Vec::as_slice)
    }

    /// Append interleaved samples and return the number of frames added.
    pub fn push_interleaved(&mut self, samples: &[f32]) -> Result<usize, InputError> {
        let channels = self.channels().max(1);
        if !samples.len().is_multiple_of(channels) {
            return Err(InputError::PartialFrame {
                samples: samples.len(),
                channels,
            });
        }
        let frames = samples.len() / channels;
        for frame in 0..frames {
            for (channel, plane) in self.planes.iter_mut().enumerate() {
                plane.push(sanitize(samples[frame * channels + channel]));
            }
        }
        Ok(frames)
    }

    /// Append one captured chunk.
    pub fn push_chunk(&mut self, chunk: &InputChunk) -> Result<usize, InputError> {
        if chunk.channels() != self.channels() || chunk.sample_rate() != self.sample_rate() {
            return Err(InputError::ShapeMismatch {
                expected_channels: self.channels(),
                actual_channels: chunk.channels(),
                expected_rate: self.sample_rate(),
                actual_rate: chunk.sample_rate(),
            });
        }
        self.push_interleaved(chunk.interleaved())
    }

    /// Append one planar audio block.
    pub fn push_block(&mut self, block: &rustdaw_engine::AudioBlock) -> Result<usize, InputError> {
        if block.channels() != self.channels() {
            return Err(InputError::ShapeMismatch {
                expected_channels: self.channels(),
                actual_channels: block.channels(),
                expected_rate: self.sample_rate(),
                actual_rate: self.sample_rate(),
            });
        }
        for (channel, plane) in self.planes.iter_mut().enumerate() {
            plane.extend(block.channel(channel).iter().copied().map(sanitize));
        }
        Ok(block.frames())
    }

    /// Remove every captured frame.
    pub fn clear(&mut self) {
        for plane in &mut self.planes {
            plane.clear();
        }
    }

    /// Highest absolute sample.
    pub fn peak(&self) -> f32 {
        self.planes
            .iter()
            .flat_map(|plane| plane.iter())
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    }

    /// Root-mean-square level across every channel.
    pub fn rms(&self) -> f32 {
        let mut sum = 0.0_f64;
        let mut count = 0_usize;
        for plane in &self.planes {
            for &sample in plane {
                sum += f64::from(sample) * f64::from(sample);
                count += 1;
            }
        }
        if count == 0 {
            0.0
        } else {
            (sum / count as f64).sqrt() as f32
        }
    }

    /// Average every channel into one mono signal.
    pub fn mixed_mono(&self) -> Vec<f32> {
        let channels = self.channels();
        if channels == 0 {
            return Vec::new();
        }
        let frames = self.frames();
        let scale = 1.0 / channels as f32;
        (0..frames)
            .map(|frame| self.planes.iter().map(|plane| plane[frame]).sum::<f32>() * scale)
            .collect()
    }

    /// All frames as interleaved samples.
    pub fn interleaved(&self) -> Vec<f32> {
        let channels = self.channels();
        let frames = self.frames();
        let mut out = Vec::with_capacity(frames * channels);
        for frame in 0..frames {
            for plane in &self.planes {
                out.push(plane[frame]);
            }
        }
        out
    }

    /// Split the capture into planar audio blocks of at most `block_frames`
    /// frames each.
    pub fn to_audio_blocks(
        &self,
        block_frames: usize,
    ) -> Result<Vec<rustdaw_engine::AudioBlock>, InputError> {
        let block_frames = block_frames.max(1);
        let channels = self.channels();
        let mut blocks = Vec::new();
        let mut start = 0;
        while start < self.frames() {
            let frames = block_frames.min(self.frames() - start);
            let mut block = rustdaw_engine::AudioBlock::new(channels, frames)
                .map_err(|error| InputError::Device(error.to_string()))?;
            for (channel, plane) in self.planes.iter().enumerate() {
                block
                    .channel_mut(channel)
                    .copy_from_slice(&plane[start..start + frames]);
            }
            blocks.push(block);
            start += frames;
        }
        Ok(blocks)
    }

    /// Write the capture as a WAV file at the given sample depth.
    pub fn write_wav(
        &self,
        path: impl AsRef<std::path::Path>,
        depth: BitDepth,
    ) -> Result<(), RecordError> {
        let spec = match depth {
            BitDepth::I16 => hound::WavSpec {
                channels: self.channels() as u16,
                sample_rate: self.sample_rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
            BitDepth::I24 => hound::WavSpec {
                channels: self.channels() as u16,
                sample_rate: self.sample_rate,
                bits_per_sample: 24,
                sample_format: hound::SampleFormat::Int,
            },
            BitDepth::I32 => hound::WavSpec {
                channels: self.channels() as u16,
                sample_rate: self.sample_rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Int,
            },
            BitDepth::F32 => hound::WavSpec {
                channels: self.channels() as u16,
                sample_rate: self.sample_rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        };
        let mut writer = hound::WavWriter::create(path, spec)
            .map_err(|error| RecordError::Wav(error.to_string()))?;
        for frame in 0..self.frames() {
            for plane in &self.planes {
                let sample = plane[frame];
                match depth {
                    BitDepth::I16 => writer
                        .write_sample((sample.clamp(-1.0, 1.0) * 32_767.0).round() as i16)
                        .map_err(|error| RecordError::Wav(error.to_string()))?,
                    BitDepth::I24 => writer
                        .write_sample((sample.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32)
                        .map_err(|error| RecordError::Wav(error.to_string()))?,
                    BitDepth::I32 => writer
                        .write_sample(
                            (f64::from(sample.clamp(-1.0, 1.0)) * 2_147_483_647.0).round() as i32,
                        )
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

    /// Record this capture into a real `Recorder` take on one track.
    ///
    /// The returned recorder owns the closed take, so the caller can read
    /// `take(1)`, write it to disk, or hand it to the session.
    pub fn record_into_take(&self, track: u32, name: &str) -> Result<Recorder, RecordError> {
        let format = RecordFormat::new(self.channels(), self.sample_rate, BitDepth::F32)?;
        let options = RecordOptions {
            bit_depth: BitDepth::F32,
            ..RecordOptions::default()
        };
        let mut recorder = Recorder::new(format, options);
        recorder.arm(track, name)?;
        recorder.start(0)?;
        let blocks = self
            .to_audio_blocks(512)
            .map_err(|error| RecordError::Wav(error.to_string()))?;
        for block in &blocks {
            recorder.process(&[(track, block)])?;
        }
        recorder.stop(self.frames() as i64)?;
        Ok(recorder)
    }
}

/// Atomic capture state shared with the audio callback.
struct CaptureShared {
    capturing: AtomicBool,
    dropped: AtomicU64,
    callbacks: AtomicU64,
    errors: AtomicU64,
    last_error: Mutex<Option<String>>,
}

impl CaptureShared {
    fn new() -> Self {
        Self {
            capturing: AtomicBool::new(false),
            dropped: AtomicU64::new(0),
            callbacks: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            last_error: Mutex::new(None),
        }
    }
}

/// One open CPAL input stream and its bounded capture queue.
pub struct InputCapture {
    stream: cpal::Stream,
    receiver: Receiver<InputChunk>,
    config: InputConfig,
    device_name: String,
    sample_format: String,
    shared: Arc<CaptureShared>,
}

impl InputCapture {
    /// Open the default input device with a requested format.
    pub fn open_default(config: InputConfig, queue_chunks: usize) -> Result<Self, InputError> {
        validate_queue(queue_chunks)?;
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or(InputError::NoInputDevice)?;
        Self::open_device(&device, config, queue_chunks)
    }

    /// Open the default input device with its own default rate and channels.
    /// The buffer size is 512 frames (or the requested one when valid).
    pub fn open_default_auto(
        buffer_frames: usize,
        queue_chunks: usize,
    ) -> Result<Self, InputError> {
        validate_queue(queue_chunks)?;
        if buffer_frames == 0 || buffer_frames > MAX_INPUT_BUFFER {
            return Err(InputError::InvalidBuffer(buffer_frames));
        }
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or(InputError::NoInputDevice)?;
        let default = device
            .default_input_config()
            .map_err(|error| InputError::Device(error.to_string()))?;
        let channels = usize::from(default.channels()).clamp(1, MAX_INPUT_CHANNELS);
        let config = InputConfig {
            sample_rate: default.sample_rate().0,
            channels,
            buffer_frames,
        };
        Self::open_device(&device, config, queue_chunks)
    }

    /// Open one input device by name.
    pub fn open_named(
        name: &str,
        config: InputConfig,
        queue_chunks: usize,
    ) -> Result<Self, InputError> {
        validate_queue(queue_chunks)?;
        let host = cpal::default_host();
        let devices = host
            .input_devices()
            .map_err(|error| InputError::Device(error.to_string()))?;
        let device = devices
            .into_iter()
            .find(|device| device.name().map(|found| found == name).unwrap_or(false))
            .ok_or_else(|| InputError::DeviceNotFound(name.to_string()))?;
        Self::open_device(&device, config, queue_chunks)
    }

    fn open_device(
        device: &cpal::Device,
        requested: InputConfig,
        queue_chunks: usize,
    ) -> Result<Self, InputError> {
        validate_config(requested)?;
        let device_name = device.name().unwrap_or_else(|_| "<unnamed>".to_string());
        let (stream_config, sample_format, actual) = select_config(device, requested)?;
        let (sender, receiver) = bounded::<InputChunk>(queue_chunks);
        let shared = Arc::new(CaptureShared::new());
        let stream = build_stream(
            device,
            &stream_config,
            sample_format,
            sender,
            &shared,
            actual,
        )?;
        // Start the device muted. `start` flips the flag the callback reads.
        stream
            .play()
            .map_err(|error| InputError::Device(error.to_string()))?;
        Ok(Self {
            stream,
            receiver,
            config: actual,
            device_name,
            sample_format: format!("{sample_format:?}"),
            shared,
        })
    }

    /// Name of the opened input device.
    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    /// Negotiated sample rate, channel count and buffer size.
    pub const fn config(&self) -> InputConfig {
        self.config
    }

    /// Device sample format, for logs and the audio settings dialog.
    pub fn sample_format(&self) -> &str {
        &self.sample_format
    }

    /// True while the capture flag is set.
    pub fn is_capturing(&self) -> bool {
        self.shared.capturing.load(Ordering::Acquire)
    }

    /// Begin sending callback buffers to the queue.
    pub fn start(&self) -> Result<(), InputError> {
        self.stream
            .play()
            .map_err(|error| InputError::Device(error.to_string()))?;
        self.shared.callbacks.store(0, Ordering::Relaxed);
        self.shared.capturing.store(true, Ordering::Release);
        Ok(())
    }

    /// Stop sending callback buffers. The stream pauses so the device is
    /// released between takes.
    pub fn stop(&self) -> Result<(), InputError> {
        self.shared.capturing.store(false, Ordering::Release);
        self.stream
            .pause()
            .map_err(|error| InputError::Device(error.to_string()))
    }

    /// One chunk if the queue has one.
    pub fn try_recv(&self) -> Option<InputChunk> {
        self.receiver.try_recv().ok()
    }

    /// Wait up to `timeout` for one chunk.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<InputChunk> {
        self.receiver.recv_timeout(timeout).ok()
    }

    /// Append every queued chunk to `buffer`.
    pub fn drain_into(&self, buffer: &mut CaptureBuffer) -> Result<usize, InputError> {
        let mut frames = 0;
        while let Ok(chunk) = self.receiver.try_recv() {
            frames += buffer.push_chunk(&chunk)?;
        }
        Ok(frames)
    }

    /// Capture for `duration` into `buffer` and return the frames added.
    ///
    /// This blocks the calling thread and waits for device chunks, so call it
    /// from a worker thread, not from the UI or audio callback.
    pub fn capture_for(
        &self,
        duration: Duration,
        buffer: &mut CaptureBuffer,
    ) -> Result<usize, InputError> {
        let target = (duration.as_secs_f64() * f64::from(self.config.sample_rate)).ceil() as usize;
        let start = buffer.frames();
        let deadline = Instant::now() + duration + Duration::from_millis(250);
        while buffer.frames() - start < target {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match self.receiver.recv_timeout(remaining) {
                Ok(chunk) => {
                    buffer.push_chunk(&chunk)?;
                }
                Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(buffer.frames() - start)
    }

    /// Chunks dropped because the queue was full.
    pub fn dropped_chunks(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }

    /// Callbacks received since the last `start`.
    pub fn callback_count(&self) -> u64 {
        self.shared.callbacks.load(Ordering::Relaxed)
    }

    /// Stream errors reported by CPAL.
    pub fn error_count(&self) -> u64 {
        self.shared.errors.load(Ordering::Relaxed)
    }

    /// Last stream error message, when one exists.
    pub fn last_error(&self) -> Option<String> {
        self.shared
            .last_error
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
    }
}

impl Drop for InputCapture {
    fn drop(&mut self) {
        self.shared.capturing.store(false, Ordering::Release);
        let _ = self.stream.pause();
    }
}

fn validate_queue(queue_chunks: usize) -> Result<(), InputError> {
    if queue_chunks == 0 {
        return Err(InputError::InvalidQueue(queue_chunks));
    }
    Ok(())
}

fn validate_config(config: InputConfig) -> Result<(), InputError> {
    InputConfig::new(config.sample_rate, config.channels, config.buffer_frames).map(|_| ())
}

fn select_config(
    device: &cpal::Device,
    requested: InputConfig,
) -> Result<(cpal::StreamConfig, cpal::SampleFormat, InputConfig), InputError> {
    if let Ok(ranges) = device.supported_input_configs() {
        for range in ranges {
            if usize::from(range.channels()) != requested.channels {
                continue;
            }
            if range.min_sample_rate().0 > requested.sample_rate
                || range.max_sample_rate().0 < requested.sample_rate
            {
                continue;
            }
            if let Some(supported) =
                range.try_with_sample_rate(cpal::SampleRate(requested.sample_rate))
            {
                let mut stream_config = supported.config();
                stream_config.buffer_size = cpal::BufferSize::Fixed(requested.buffer_frames as u32);
                return Ok((stream_config, supported.sample_format(), requested));
            }
        }
    }
    // Some hosts expose only a default configuration. Use it when its
    // channel count matches, so a device with one format still opens.
    if let Ok(default) = device.default_input_config() {
        if usize::from(default.channels()) == requested.channels {
            let actual = InputConfig {
                sample_rate: default.sample_rate().0,
                channels: requested.channels,
                buffer_frames: requested.buffer_frames,
            };
            validate_config(actual)?;
            let mut stream_config = default.config();
            stream_config.buffer_size = cpal::BufferSize::Fixed(actual.buffer_frames as u32);
            return Ok((stream_config, default.sample_format(), actual));
        }
    }
    Err(InputError::UnsupportedConfig {
        sample_rate: requested.sample_rate,
        channels: requested.channels,
    })
}

fn build_stream(
    device: &cpal::Device,
    stream_config: &cpal::StreamConfig,
    sample_format: cpal::SampleFormat,
    sender: Sender<InputChunk>,
    shared: &Arc<CaptureShared>,
    actual: InputConfig,
) -> Result<cpal::Stream, InputError> {
    let channels = actual.channels;
    let sample_rate = actual.sample_rate;
    let error_shared = Arc::clone(shared);
    let error_callback = move |error: cpal::StreamError| {
        error_shared.errors.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut slot) = error_shared.last_error.lock() {
            *slot = Some(error.to_string());
        }
    };
    match sample_format {
        cpal::SampleFormat::F32 => device.build_input_stream(
            stream_config,
            data_callback::<f32>(sender, Arc::clone(shared), channels, sample_rate),
            error_callback,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            stream_config,
            data_callback::<i16>(sender, Arc::clone(shared), channels, sample_rate),
            error_callback,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_input_stream(
            stream_config,
            data_callback::<u16>(sender, Arc::clone(shared), channels, sample_rate),
            error_callback,
            None,
        ),
        cpal::SampleFormat::I32 => device.build_input_stream(
            stream_config,
            data_callback::<i32>(sender, Arc::clone(shared), channels, sample_rate),
            error_callback,
            None,
        ),
        cpal::SampleFormat::I8 => device.build_input_stream(
            stream_config,
            data_callback::<i8>(sender, Arc::clone(shared), channels, sample_rate),
            error_callback,
            None,
        ),
        cpal::SampleFormat::U8 => device.build_input_stream(
            stream_config,
            data_callback::<u8>(sender, Arc::clone(shared), channels, sample_rate),
            error_callback,
            None,
        ),
        other => {
            return Err(InputError::Device(format!(
                "unsupported input sample format {other:?}"
            )))
        }
    }
    .map_err(|error| InputError::Device(error.to_string()))
}

/// Build the audio callback for one CPAL sample type.
fn data_callback<T>(
    sender: Sender<InputChunk>,
    shared: Arc<CaptureShared>,
    channels: usize,
    sample_rate: u32,
) -> impl FnMut(&[T], &cpal::InputCallbackInfo) + Send + 'static
where
    T: cpal::SizedSample + cpal::Sample + Send + 'static,
    f32: cpal::FromSample<T>,
{
    move |data: &[T], _info: &cpal::InputCallbackInfo| {
        if !shared.capturing.load(Ordering::Acquire) {
            return;
        }
        shared.callbacks.fetch_add(1, Ordering::Relaxed);
        let frames = data.len() / channels.max(1);
        if frames == 0 {
            return;
        }
        let mut samples = Vec::with_capacity(frames * channels);
        for &sample in &data[..frames * channels] {
            let value = <f32 as cpal::Sample>::from_sample(sample);
            samples.push(sanitize(value));
        }
        let Ok(chunk) = InputChunk::new(sample_rate, channels, samples) else {
            return;
        };
        match sender.try_send(chunk) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                shared.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stereo_chunk(frames: usize) -> InputChunk {
        let mut samples = Vec::with_capacity(frames * 2);
        for frame in 0..frames {
            samples.push(0.25 + frame as f32 * 0.01);
            samples.push(-0.5);
        }
        InputChunk::new(48_000, 2, samples).unwrap()
    }

    #[test]
    fn config_and_chunk_validation_names_bad_values() {
        assert_eq!(
            InputConfig::new(0, 1, 512).unwrap_err(),
            InputError::InvalidSampleRate(0)
        );
        assert_eq!(
            InputConfig::new(48_000, 0, 512).unwrap_err(),
            InputError::InvalidChannels(0)
        );
        assert_eq!(
            InputConfig::new(48_000, 3, 512).unwrap_err(),
            InputError::InvalidChannels(3)
        );
        assert_eq!(
            InputConfig::new(48_000, 1, 0).unwrap_err(),
            InputError::InvalidBuffer(0)
        );
        assert_eq!(
            InputConfig::new(48_000, 1, MAX_INPUT_BUFFER + 1).unwrap_err(),
            InputError::InvalidBuffer(MAX_INPUT_BUFFER + 1)
        );
        assert!(InputConfig::new(44_100, 2, 256).is_ok());
        assert_eq!(
            InputChunk::new(48_000, 2, vec![0.0; 3]).unwrap_err(),
            InputError::PartialFrame {
                samples: 3,
                channels: 2
            }
        );
        assert!(InputChunk::new(48_000, 3, vec![0.0; 6]).is_err());
    }

    #[test]
    fn chunk_sanitizes_samples_and_counts_frames() {
        let chunk = InputChunk::new(
            48_000,
            2,
            vec![2.0, -2.0, f32::NAN, 0.5, f32::INFINITY, -0.25],
        )
        .unwrap();
        assert_eq!(chunk.frames(), 3);
        assert_eq!(chunk.channels(), 2);
        assert_eq!(chunk.sample_rate(), 48_000);
        assert_eq!(chunk.interleaved(), &[1.0, -1.0, 0.0, 0.5, 0.0, -0.25]);
    }

    #[test]
    fn capture_buffer_accumulates_interleaved_chunks() {
        let mut buffer = CaptureBuffer::new(48_000, 2).unwrap();
        assert!(buffer.is_empty());
        let chunk = stereo_chunk(4);
        assert_eq!(buffer.push_chunk(&chunk).unwrap(), 4);
        assert_eq!(buffer.frames(), 4);
        assert_eq!(buffer.channels(), 2);
        assert_eq!(buffer.plane(0)[0], 0.25);
        assert!((buffer.plane(0)[1] - 0.26).abs() < 1e-6);
        assert_eq!(buffer.plane(0)[3], 0.28);
        assert_eq!(buffer.plane(1), &[-0.5; 4]);
        assert_eq!(buffer.mixed_mono().len(), 4);
        assert_eq!(buffer.interleaved().len(), 8);
        assert!(buffer.peak() >= 0.5);
        assert!(buffer.rms() > 0.3);
        buffer.clear();
        assert!(buffer.is_empty());
        assert_eq!(buffer.plane(9), &[] as &[f32]);
    }

    #[test]
    fn capture_buffer_refuses_a_mismatched_chunk() {
        let mut buffer = CaptureBuffer::new(48_000, 2).unwrap();
        let mono = InputChunk::new(48_000, 1, vec![0.1, 0.2]).unwrap();
        assert_eq!(
            buffer.push_chunk(&mono).unwrap_err(),
            InputError::ShapeMismatch {
                expected_channels: 2,
                actual_channels: 1,
                expected_rate: 48_000,
                actual_rate: 48_000
            }
        );
        let other_rate = InputChunk::new(44_100, 2, vec![0.0; 4]).unwrap();
        assert!(matches!(
            buffer.push_chunk(&other_rate).unwrap_err(),
            InputError::ShapeMismatch { .. }
        ));
        assert_eq!(
            buffer.push_interleaved(&[0.0; 3]).unwrap_err(),
            InputError::PartialFrame {
                samples: 3,
                channels: 2
            }
        );
    }

    #[test]
    fn a_planar_block_is_copied_into_the_capture() {
        let mut buffer = CaptureBuffer::new(48_000, 2).unwrap();
        let mut block = rustdaw_engine::AudioBlock::new(2, 3).unwrap();
        for channel in 0..2 {
            for (frame, sample) in block.channel_mut(channel).iter_mut().enumerate() {
                *sample = if channel == 0 {
                    0.1 * frame as f32
                } else {
                    -0.2
                };
            }
        }
        assert_eq!(buffer.push_block(&block).unwrap(), 3);
        assert_eq!(buffer.plane(0), &[0.0, 0.1, 0.2]);
        assert_eq!(buffer.plane(1), &[-0.2, -0.2, -0.2]);
        let blocks = buffer.to_audio_blocks(2).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].frames(), 2);
        assert_eq!(blocks[1].frames(), 1);
        assert_eq!(blocks[1].channel(0)[0], 0.2);
        assert_eq!(blocks[1].channel(1)[0], -0.2);
    }

    #[test]
    fn capture_buffer_writes_a_wav_file() {
        let mut buffer = CaptureBuffer::new(48_000, 2).unwrap();
        let chunk = stereo_chunk(10);
        buffer.push_chunk(&chunk).unwrap();
        let path = std::env::temp_dir().join(format!(
            "rustdaw-input-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        buffer.write_wav(&path, BitDepth::I16).unwrap();
        let reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.spec().channels, 2);
        assert_eq!(reader.spec().sample_rate, 48_000);
        assert_eq!(reader.spec().bits_per_sample, 16);
        assert_eq!(reader.len(), 20);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn capture_buffer_records_a_real_take() {
        let mut buffer = CaptureBuffer::new(48_000, 2).unwrap();
        buffer.push_chunk(&stereo_chunk(600)).unwrap();
        let recorder = buffer.record_into_take(3, "Input").unwrap();
        let take = recorder.take(1).unwrap();
        assert_eq!(take.track(), 3);
        assert!(take.name().starts_with("Input"), "{}", take.name());
        assert_eq!(take.frames(), 600);
        assert_eq!(take.channels(), 2);
        assert_eq!(take.channel(0)[0], 0.25);
        assert_eq!(take.channel(1)[599], -0.5);
        assert_eq!(take.start_sample(), 0);
        assert_eq!(take.end_sample(), Some(600));
        assert!(!take.is_silent());
    }

    #[test]
    fn recording_into_a_take_handles_an_empty_capture() {
        let buffer = CaptureBuffer::new(48_000, 1).unwrap();
        let recorder = buffer.record_into_take(0, "Empty").unwrap();
        let take = recorder.take(1).unwrap();
        assert_eq!(take.frames(), 0);
        assert_eq!(take.end_sample(), Some(0));
        assert!(take.is_silent());
    }

    #[test]
    fn input_device_names_never_panic() {
        match input_device_names() {
            Ok(names) => {
                for name in names {
                    assert!(!name.is_empty());
                }
            }
            Err(error) => eprintln!("input device listing failed: {error}"),
        }
        let _ = has_default_input();
    }

    /// Hardware check for issue #5. Opens the default input, captures about
    /// 200 ms and prints the device name and RMS. Skips when no input exists.
    #[test]
    #[ignore = "opens a real audio input device and records for 200 ms"]
    fn the_default_input_captures_audio() {
        let names = input_device_names().unwrap_or_default();
        eprintln!("input devices: {names:?}");
        if !has_default_input() {
            eprintln!("no default input device; skipping the hardware capture test");
            return;
        }
        let capture = match InputCapture::open_default_auto(512, DEFAULT_QUEUE_CHUNKS) {
            Ok(capture) => capture,
            Err(error) => panic!("input device exists but did not open: {error}"),
        };
        let config = capture.config();
        let mut buffer = CaptureBuffer::new(config.sample_rate, config.channels).unwrap();
        let device = capture.device_name().to_string();
        let format = capture.sample_format().to_string();
        capture.start().unwrap();
        let frames = capture
            .capture_for(Duration::from_millis(200), &mut buffer)
            .unwrap();
        capture.stop().unwrap();
        let rms = buffer.rms();
        eprintln!(
            "input device: {device} ({format}), {} Hz, {} ch, block {} frames: captured {frames} frames, callbacks {}, dropped {}, errors {}, peak {:.4}, rms {:.4}",
            config.sample_rate,
            config.channels,
            config.buffer_frames,
            capture.callback_count(),
            capture.dropped_chunks(),
            capture.error_count(),
            buffer.peak(),
            rms
        );
        assert!(frames > 0, "the input device returned no frames");
        assert!(buffer.peak().is_finite() && rms.is_finite());
        assert!(rms <= 1.0, "captured samples are normalized: {rms}");
    }
}
