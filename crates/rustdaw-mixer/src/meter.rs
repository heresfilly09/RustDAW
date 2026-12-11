//! Peak, RMS and approximate ITU-R BS.1770 loudness meters.
//!
//! The reference mixer class `TAudioMixer` owns the metering path; the separate
//! `TWAVVolumeter` class is the waveform volume meter. This module keeps the
//! meter fixed-size: four channels, no allocation on the measure path.
//!
//! Peak and RMS are per block and per channel. Integrated loudness applies a
//! K-weighting pre-filter (a 1.68 kHz +4 dB high shelf and a 38 Hz high-pass)
//! to every channel, sums the channel mean squares and reports
//! `-0.691 + 10 log10(sum)`. Gating is not implemented, so the value is marked
//! approximate. The filters use RBJ coefficients for the meter sample rate.

use rustdaw_engine::{AudioBlock, EngineError};

/// Most channels a meter holds.
pub const MAX_METER_CHANNELS: usize = 4;

/// A meter error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeterError {
    /// The channel count is zero or above [`MAX_METER_CHANNELS`].
    InvalidChannels(usize),
    /// The sample rate is outside the supported range.
    InvalidRate(u32),
    /// A block has the wrong shape.
    Shape {
        /// Expected channels.
        expected_channels: usize,
        /// Expected frames.
        expected_frames: usize,
        /// Actual channels.
        actual_channels: usize,
        /// Actual frames.
        actual_frames: usize,
    },
}

impl core::fmt::Display for MeterError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidChannels(channels) => write!(f, "invalid meter channels {channels}"),
            Self::InvalidRate(rate) => write!(f, "invalid meter rate {rate}"),
            Self::Shape {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            } => write!(
                f,
                "meter shape {actual_channels}x{actual_frames} does not match {expected_channels}x{expected_frames}"
            ),
        }
    }
}

impl std::error::Error for MeterError {}

impl From<EngineError> for MeterError {
    fn from(error: EngineError) -> Self {
        match error {
            EngineError::ShapeMismatch {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            } => Self::Shape {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            },
            _ => Self::InvalidChannels(0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn process(&mut self, input: f64) -> f64 {
        let output = self.b0 * input + self.z1;
        self.z1 = self.b1 * input - self.a1 * output + self.z2;
        self.z2 = self.b2 * input - self.a2 * output;
        output
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

fn high_shelf(rate: f64, frequency: f64, gain_db: f64, slope: f64) -> Biquad {
    let a = 10.0_f64.powf(gain_db / 40.0);
    let w0 = core::f64::consts::TAU * frequency / rate;
    let cos = w0.cos();
    let sin = w0.sin();
    let alpha = sin / 2.0 * ((a + 1.0 / a) * (1.0 / slope - 1.0) + 2.0).sqrt();
    let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
    let a0 = (a + 1.0) - (a - 1.0) * cos + two_sqrt_a_alpha;
    Biquad {
        b0: (a * ((a + 1.0) + (a - 1.0) * cos + two_sqrt_a_alpha)) / a0,
        b1: (-2.0 * a * ((a - 1.0) + (a + 1.0) * cos)) / a0,
        b2: (a * ((a + 1.0) + (a - 1.0) * cos - two_sqrt_a_alpha)) / a0,
        a1: (2.0 * ((a - 1.0) - (a + 1.0) * cos)) / a0,
        a2: ((a + 1.0) - (a - 1.0) * cos - two_sqrt_a_alpha) / a0,
        ..Biquad::default()
    }
}

fn high_pass(rate: f64, frequency: f64, q: f64) -> Biquad {
    let w0 = core::f64::consts::TAU * frequency / rate;
    let cos = w0.cos();
    let alpha = w0.sin() / (2.0 * q);
    let a0 = 1.0 + alpha;
    Biquad {
        b0: (1.0 + cos) / 2.0 / a0,
        b1: -(1.0 + cos) / a0,
        b2: (1.0 + cos) / 2.0 / a0,
        a1: -2.0 * cos / a0,
        a2: (1.0 - alpha) / a0,
        ..Biquad::default()
    }
}

/// Peak, RMS and loudness measurements over one block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeterReading {
    /// Absolute peak of each channel.
    pub peak: [f32; MAX_METER_CHANNELS],
    /// RMS of each channel.
    pub rms: [f32; MAX_METER_CHANNELS],
    /// Highest peak since the last reset.
    pub peak_hold: [f32; MAX_METER_CHANNELS],
    /// Integrated K-weighted loudness in LUFS, `-inf` before audio.
    pub lufs: f32,
}

/// A fixed-channel peak, RMS and loudness meter.
#[derive(Debug)]
pub struct Meter {
    channels: usize,
    peak_hold: [f32; MAX_METER_CHANNELS],
    k_filters: [[Biquad; 2]; MAX_METER_CHANNELS],
    loudness_sum: f64,
    loudness_frames: u64,
}

impl Meter {
    /// Build a meter for one to four channels.
    pub fn new(sample_rate: u32, channels: usize) -> Result<Self, MeterError> {
        if !(1..=MAX_METER_CHANNELS).contains(&channels) {
            return Err(MeterError::InvalidChannels(channels));
        }
        if !(8_000..=384_000).contains(&sample_rate) {
            return Err(MeterError::InvalidRate(sample_rate));
        }
        let rate = f64::from(sample_rate);
        let shelf = high_shelf(rate, 1_681.0, 4.0, 1.0);
        let pass = high_pass(rate, 38.0, 0.5);
        Ok(Self {
            channels,
            peak_hold: [0.0; MAX_METER_CHANNELS],
            k_filters: [[shelf, pass]; MAX_METER_CHANNELS],
            loudness_sum: 0.0,
            loudness_frames: 0,
        })
    }

    /// Metered channel count.
    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// Clear peak hold, filter state and integrated loudness.
    pub fn reset(&mut self) {
        self.peak_hold = [0.0; MAX_METER_CHANNELS];
        for pair in &mut self.k_filters {
            pair[0].reset();
            pair[1].reset();
        }
        self.loudness_sum = 0.0;
        self.loudness_frames = 0;
    }

    /// Measure the peaks and RMS of one block without changing integrated
    /// loudness. Use this for a block preview.
    pub fn measure_block(&self, block: &AudioBlock) -> Result<MeterReading, MeterError> {
        self.check(block)?;
        let mut reading = MeterReading {
            peak: [0.0; MAX_METER_CHANNELS],
            rms: [0.0; MAX_METER_CHANNELS],
            peak_hold: self.peak_hold,
            lufs: self.integrated_lufs(),
        };
        for channel in 0..self.channels {
            let samples = block.channel(channel);
            let peak = samples
                .iter()
                .fold(0.0f32, |max, sample| max.max(sample.abs()));
            let sum: f64 = samples
                .iter()
                .map(|sample| f64::from(*sample).powi(2))
                .sum();
            reading.peak[channel] = peak;
            reading.rms[channel] = (sum / samples.len().max(1) as f64).sqrt() as f32;
        }
        Ok(reading)
    }

    /// Measure one block and add it to the integrated loudness.
    pub fn measure(&mut self, block: &AudioBlock) -> Result<MeterReading, MeterError> {
        self.check(block)?;
        let mut reading = MeterReading {
            peak: [0.0; MAX_METER_CHANNELS],
            rms: [0.0; MAX_METER_CHANNELS],
            peak_hold: [0.0; MAX_METER_CHANNELS],
            lufs: 0.0,
        };
        let mut block_loudness = 0.0_f64;
        for channel in 0..self.channels {
            let samples = block.channel(channel);
            let peak = samples
                .iter()
                .fold(0.0f32, |max, sample| max.max(sample.abs()));
            let sum: f64 = samples
                .iter()
                .map(|sample| f64::from(*sample).powi(2))
                .sum();
            reading.peak[channel] = peak;
            reading.rms[channel] = (sum / samples.len().max(1) as f64).sqrt() as f32;
            self.peak_hold[channel] = self.peak_hold[channel].max(peak);
            for sample in samples {
                let passed = self.k_filters[channel][0].process(f64::from(*sample));
                let weighted = self.k_filters[channel][1].process(passed);
                block_loudness += weighted * weighted;
            }
        }
        self.loudness_sum += block_loudness;
        self.loudness_frames += block.frames() as u64;
        reading.peak_hold = self.peak_hold;
        reading.lufs = self.integrated_lufs();
        Ok(reading)
    }

    /// Highest peak per channel since the last reset.
    pub const fn peak_hold(&self) -> &[f32; MAX_METER_CHANNELS] {
        &self.peak_hold
    }

    /// Integrated K-weighted loudness in LUFS.
    pub fn integrated_lufs(&self) -> f32 {
        if self.loudness_frames == 0 {
            return f32::NEG_INFINITY;
        }
        let mean_square = self.loudness_sum / self.loudness_frames as f64;
        if mean_square <= 0.0 {
            return f32::NEG_INFINITY;
        }
        (-0.691 + 10.0 * mean_square.log10()) as f32
    }

    fn check(&self, block: &AudioBlock) -> Result<(), MeterError> {
        if block.channels() != self.channels {
            return Err(MeterError::Shape {
                expected_channels: self.channels,
                expected_frames: block.frames(),
                actual_channels: block.channels(),
                actual_frames: block.frames(),
            });
        }
        if block.frames() == 0 {
            return Err(MeterError::Shape {
                expected_channels: self.channels,
                expected_frames: 1,
                actual_channels: block.channels(),
                actual_frames: 0,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const FRAMES: usize = 480;

    fn tone(amplitude: f32, channels: usize) -> AudioBlock {
        let mut block = AudioBlock::new(channels, FRAMES).unwrap();
        for channel in 0..channels {
            for (index, sample) in block.channel_mut(channel).iter_mut().enumerate() {
                *sample = (core::f32::consts::TAU * 1_000.0 * index as f32 / RATE as f32).sin()
                    * amplitude;
            }
        }
        block
    }

    #[test]
    fn peak_and_rms_match_a_full_scale_tone() {
        let mut meter = Meter::new(RATE, 1).unwrap();
        let reading = meter.measure(&tone(1.0, 1)).unwrap();
        assert!((reading.peak[0] - 1.0).abs() < 1e-4);
        assert!((reading.rms[0] - core::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3);
        assert_eq!(reading.peak[1], 0.0);
    }

    #[test]
    fn peak_hold_keeps_the_loudest_block() {
        let mut meter = Meter::new(RATE, 2).unwrap();
        meter.measure(&tone(1.0, 2)).unwrap();
        let quiet = meter.measure(&tone(0.25, 2)).unwrap();
        assert!((quiet.peak[0] - 0.25).abs() < 1e-3);
        assert!((quiet.peak_hold[0] - 1.0).abs() < 1e-4);
        assert!((meter.peak_hold()[1] - 1.0).abs() < 1e-4);
        meter.reset();
        assert_eq!(meter.peak_hold(), &[0.0; MAX_METER_CHANNELS]);
    }

    #[test]
    fn stereo_loudness_is_about_zero_lufs() {
        let mut meter = Meter::new(RATE, 2).unwrap();
        let mut block = tone(1.0, 2);
        for _ in 0..100 {
            meter.measure(&block).unwrap();
            block = tone(1.0, 2);
        }
        let lufs = meter.integrated_lufs();
        assert!(lufs > -1.5 && lufs < 1.5, "stereo LUFS was {lufs}");
    }

    #[test]
    fn silence_and_an_empty_meter_have_no_loudness() {
        let meter = Meter::new(RATE, 2).unwrap();
        assert_eq!(meter.integrated_lufs(), f32::NEG_INFINITY);
        let mut meter = Meter::new(RATE, 2).unwrap();
        let silent = AudioBlock::new(2, FRAMES).unwrap();
        let reading = meter.measure(&silent).unwrap();
        assert_eq!(reading.rms[0], 0.0);
        assert_eq!(reading.lufs, f32::NEG_INFINITY);
    }

    #[test]
    fn channels_rates_and_shapes_are_checked() {
        assert_eq!(
            Meter::new(RATE, 0).unwrap_err(),
            MeterError::InvalidChannels(0)
        );
        assert_eq!(
            Meter::new(RATE, MAX_METER_CHANNELS + 1).unwrap_err(),
            MeterError::InvalidChannels(MAX_METER_CHANNELS + 1)
        );
        assert_eq!(
            Meter::new(1_000, 2).unwrap_err(),
            MeterError::InvalidRate(1_000)
        );
        let meter = Meter::new(RATE, 2).unwrap();
        let mono = AudioBlock::new(1, FRAMES).unwrap();
        assert!(matches!(
            meter.measure_block(&mono),
            Err(MeterError::Shape { .. })
        ));
    }
}
