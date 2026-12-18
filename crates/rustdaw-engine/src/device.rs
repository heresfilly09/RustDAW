//! CPAL output device and the block callback boundary.
//!
//! The reference has a `TMixerThread` (96 bytes, parent `TThread`) and the
//! `TMixerThread_ASIO` / `TMixerThread_DS` overrides in the `Output_*` units.
//! It also imports DirectSound and winmm and names an `AsioCLSID` field. The
//! Rust side uses CPAL and keeps the same boundary: one device callback fills
//! one planar block of `block_frames` frames (see `06-core-engine.md` section 1).

use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, SampleFormat, SampleRate, StreamConfig};

use crate::buffer::AudioBlock;
use crate::EngineError;

/// A validated output device configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceConfig {
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Output channels.
    pub channels: usize,
    /// Frames in one device callback.
    pub block_frames: usize,
}

impl DeviceConfig {
    /// Build and validate a configuration.
    pub fn new(
        sample_rate: u32,
        channels: usize,
        block_frames: usize,
    ) -> Result<Self, EngineError> {
        let config = Self {
            sample_rate,
            channels,
            block_frames,
        };
        config.validate()?;
        Ok(config)
    }

    /// Check the safe ranges used by this model.
    pub fn validate(&self) -> Result<(), EngineError> {
        if !(8_000..=384_000).contains(&self.sample_rate) {
            return Err(EngineError::InvalidDeviceConfig(format!(
                "sample rate {} is outside 8000..=384000",
                self.sample_rate
            )));
        }
        if !(1..=64).contains(&self.channels) {
            return Err(EngineError::InvalidDeviceConfig(format!(
                "channel count {} is outside 1..=64",
                self.channels
            )));
        }
        if !(1..=65_536).contains(&self.block_frames) {
            return Err(EngineError::InvalidDeviceConfig(format!(
                "block frames {} is outside 1..=65536",
                self.block_frames
            )));
        }
        if self.block_frames as u64 * 1_000 > u64::from(self.sample_rate) * 2_000 {
            return Err(EngineError::InvalidDeviceConfig(
                "block is longer than two seconds".to_string(),
            ));
        }
        Ok(())
    }

    /// Frames for a duration in milliseconds, rounded down with a floor of one.
    pub fn frames_for_ms(&self, milliseconds: u64) -> usize {
        let frames = u64::from(self.sample_rate) * milliseconds / 1_000;
        usize::try_from(frames.max(1)).unwrap_or(usize::MAX)
    }

    /// Callback period in milliseconds.
    pub fn block_ms(&self) -> f64 {
        self.block_frames as f64 * 1_000.0 / f64::from(self.sample_rate)
    }
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 2,
            block_frames: 512,
        }
    }
}

/// CPAL host wrapper. It never opens a device at construction time.
#[derive(Debug, Clone, Copy, Default)]
pub struct CpalDevice;

impl CpalDevice {
    /// Names of the output devices on the default host.
    pub fn device_names() -> Result<Vec<String>, EngineError> {
        let host = cpal::default_host();
        let devices = host
            .output_devices()
            .map_err(|error| EngineError::Device(error.to_string()))?;
        let mut names = Vec::new();
        for device in devices {
            names.push(device.name().unwrap_or_else(|_| "<unnamed>".to_string()));
        }
        Ok(names)
    }

    /// Name of the default output device, for logs and the audio settings.
    pub fn default_output_name() -> Result<String, EngineError> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| EngineError::Device("no default output device".to_string()))?;
        device
            .name()
            .map_err(|error| EngineError::Device(error.to_string()))
    }

    /// Configuration of the default output device. The block size defaults to 512.
    pub fn default_config() -> Result<DeviceConfig, EngineError> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| EngineError::Device("no default output device".to_string()))?;
        let supported = device
            .default_output_config()
            .map_err(|error| EngineError::Device(error.to_string()))?;
        DeviceConfig::new(
            supported.sample_rate().0,
            usize::from(supported.channels()),
            512,
        )
    }

    /// Open the default output device and start an F32 stream.
    ///
    /// The callback runs on the CPAL audio thread. It fills one planar block,
    /// then the stream adapter writes the block in interleaved order.
    pub fn open_default<F>(config: DeviceConfig, mut render: F) -> Result<StreamHandle, EngineError>
    where
        F: FnMut(&mut AudioBlock) + Send + 'static,
    {
        config.validate()?;
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| EngineError::Device("no default output device".to_string()))?;
        let stream_config = select_config(&device, config)?;
        let mut block = AudioBlock::new(config.channels, config.block_frames)?;
        let channels = config.channels;
        let frames = config.block_frames;
        // WASAPI can deliver a different frame count than the requested fixed
        // size. Render whole engine blocks here and hand the device exactly
        // the frames it asks for; the leftover starts the next callback. The
        // vector keeps its capacity, so the steady path does not allocate.
        let mut pending: Vec<f32> = Vec::with_capacity(frames * channels);
        let mut read = 0_usize;

        let error_callback = |error| eprintln!("audio stream error: {error}");
        let stream = device
            .build_output_stream(
                &stream_config,
                move |data: &mut [f32], _info| {
                    if data.is_empty() {
                        return;
                    }
                    let device_frames = data.len() / channels;
                    if device_frames * channels != data.len() {
                        data.fill(0.0);
                        return;
                    }
                    let mut written = 0_usize;
                    while written < data.len() {
                        if read >= pending.len() {
                            render(&mut block);
                            pending.clear();
                            for frame in 0..frames {
                                for channel in 0..channels {
                                    pending.push(block.channel(channel)[frame]);
                                }
                            }
                            read = 0;
                        }
                        let available = (pending.len() - read) / channels;
                        let needed = (data.len() - written) / channels;
                        let take = available.min(needed).max(1);
                        let samples = take * channels;
                        data[written..written + samples]
                            .copy_from_slice(&pending[read..read + samples]);
                        read += samples;
                        written += samples;
                    }
                },
                error_callback,
                None,
            )
            .map_err(|error| EngineError::Device(error.to_string()))?;
        stream
            .play()
            .map_err(|error| EngineError::Device(error.to_string()))?;

        Ok(StreamHandle { stream, config })
    }
}

/// A live CPAL stream. Dropping it stops the stream.
pub struct StreamHandle {
    stream: cpal::Stream,
    config: DeviceConfig,
}

impl StreamHandle {
    /// The negotiated configuration.
    pub const fn config(&self) -> DeviceConfig {
        self.config
    }

    /// Pause the stream without dropping it.
    pub fn pause(&self) -> Result<(), EngineError> {
        self.stream
            .pause()
            .map_err(|error| EngineError::Device(error.to_string()))
    }

    /// Resume a paused stream.
    pub fn play(&self) -> Result<(), EngineError> {
        self.stream
            .play()
            .map_err(|error| EngineError::Device(error.to_string()))
    }

    /// Callback period in milliseconds.
    pub fn block_ms(&self) -> f64 {
        self.config.block_ms()
    }
}

fn select_config(device: &cpal::Device, want: DeviceConfig) -> Result<StreamConfig, EngineError> {
    let ranges = device
        .supported_output_configs()
        .map_err(|error| EngineError::Device(error.to_string()))?;
    for range in ranges {
        if usize::from(range.channels()) != want.channels {
            continue;
        }
        if range.sample_format() != SampleFormat::F32 {
            continue;
        }
        if range.min_sample_rate().0 > want.sample_rate
            || range.max_sample_rate().0 < want.sample_rate
        {
            continue;
        }
        let supported = range.with_sample_rate(SampleRate(want.sample_rate));
        let mut config = supported.config();
        config.buffer_size = BufferSize::Fixed(want.block_frames as u32);
        return Ok(config);
    }
    Err(EngineError::UnsupportedConfig(format!(
        "{} Hz, {} channels, F32",
        want.sample_rate, want.channels
    )))
}

/// Default callback period for a sample rate, rounded to 10 ms.
pub fn default_block_frames(sample_rate: u32) -> usize {
    let frames = u64::from(sample_rate) * 10 / 1_000;
    usize::try_from(frames.max(1)).unwrap_or(1)
}

/// Timeout used by a device wait loop.
pub const DEVICE_WAIT: Duration = Duration::from_millis(10);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_rejects_bad_ranges() {
        assert!(DeviceConfig::new(0, 2, 512).is_err());
        assert!(DeviceConfig::new(48_000, 0, 512).is_err());
        assert!(DeviceConfig::new(48_000, 2, 0).is_err());
        assert!(DeviceConfig::new(48_000, 65, 512).is_err());
        assert!(DeviceConfig::new(48_000, 2, 70_000).is_err());
    }

    #[test]
    fn config_accepts_common_rates() {
        for rate in [44_100, 48_000, 96_000] {
            let config = DeviceConfig::new(rate, 2, 512).unwrap();
            assert!(config.block_ms() > 0.0);
        }
    }

    #[test]
    fn frames_for_ms_has_a_floor_of_one() {
        let config = DeviceConfig::new(48_000, 2, 512).unwrap();
        assert_eq!(config.frames_for_ms(10), 480);
        assert_eq!(config.frames_for_ms(0), 1);
        assert_eq!(default_block_frames(48_000), 480);
    }
}
