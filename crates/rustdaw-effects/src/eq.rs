//! Three-band parametric EQ.
//!
//! The reference mixer strip exposes three bands, each with a level slider, a
//! frequency wheel and a bandwidth wheel (`FXSettings` DFM:
//! `MixEQLevel{1,2,3}Slider`, `MixEQFreq{1,2,3}Wheel`,
//! `MixEQBW{1,2,3}Wheel`). `TMEQMap` (304 B / 17 slots) is the curve map.
//! See `docs/re-notes/09-built-in-effects.md` section 3.

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::common::{check_rate, check_value, copy_input, Biquad};
use crate::{EffectError, MAX_CHANNELS};

/// Bands in the strip EQ.
pub const EQ_BANDS: usize = 3;

/// One peaking band.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqBand {
    /// Centre frequency in Hz.
    pub frequency: f32,
    /// Gain in dB.
    pub gain_db: f32,
    /// Bandwidth in octaves.
    pub bandwidth: f32,
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            frequency: 1_000.0,
            gain_db: 0.0,
            bandwidth: 1.0,
        }
    }
}

impl EqBand {
    /// Bandwidth in octaves to filter Q.
    ///
    /// `Q = sqrt(2^BW) / (2^BW - 1)`. A wider bandwidth gives a lower Q.
    pub fn q(&self) -> f32 {
        let ratio = 2.0_f32.powf(self.bandwidth.clamp(0.1, 4.0));
        ratio.sqrt() / (ratio - 1.0)
    }

    /// Check the band ranges.
    pub fn validate(&self) -> Result<(), EffectError> {
        check_value("frequency", self.frequency, 20.0, 20_000.0)?;
        check_value("gain_db", self.gain_db, -24.0, 24.0)?;
        check_value("bandwidth", self.bandwidth, 0.1, 4.0)
    }
}

/// Default strip bands: low, mid and high, all at 0 dB.
pub const DEFAULT_BANDS: [EqBand; EQ_BANDS] = [
    EqBand {
        frequency: 100.0,
        gain_db: 0.0,
        bandwidth: 1.0,
    },
    EqBand {
        frequency: 1_000.0,
        gain_db: 0.0,
        bandwidth: 1.0,
    },
    EqBand {
        frequency: 8_000.0,
        gain_db: 0.0,
        bandwidth: 1.0,
    },
];

/// A three-band parametric EQ.
pub struct ParametricEq {
    sample_rate: u32,
    bands: [EqBand; EQ_BANDS],
    filters: [[Biquad; EQ_BANDS]; MAX_CHANNELS],
}

impl ParametricEq {
    /// Build a flat three-band EQ.
    pub fn new(sample_rate: u32) -> Result<Self, EffectError> {
        check_rate(sample_rate)?;
        let mut eq = Self {
            sample_rate,
            bands: DEFAULT_BANDS,
            filters: [[Biquad::identity(); EQ_BANDS]; MAX_CHANNELS],
        };
        for index in 0..EQ_BANDS {
            eq.design(index);
        }
        Ok(eq)
    }

    /// Current bands.
    pub const fn bands(&self) -> &[EqBand; EQ_BANDS] {
        &self.bands
    }

    /// One band.
    pub fn band(&self, index: usize) -> Option<EqBand> {
        self.bands.get(index).copied()
    }

    /// Replace one band. The filter is redesigned for every channel and the
    /// band state is cleared.
    pub fn set_band(&mut self, index: usize, band: EqBand) -> Result<(), EffectError> {
        if index >= EQ_BANDS {
            return Err(EffectError::InvalidIndex(index));
        }
        band.validate()?;
        self.bands[index] = band;
        self.design(index);
        for channel in 0..MAX_CHANNELS {
            self.filters[channel][index].reset();
        }
        Ok(())
    }

    /// Set a single band gain, keeping its frequency and bandwidth.
    pub fn set_gain(&mut self, index: usize, gain_db: f32) -> Result<(), EffectError> {
        let mut band = self
            .bands
            .get(index)
            .copied()
            .ok_or(EffectError::InvalidIndex(index))?;
        band.gain_db = gain_db;
        self.set_band(index, band)
    }

    /// Clear every filter state.
    pub fn reset(&mut self) {
        for filters in &mut self.filters {
            for filter in filters {
                filter.reset();
            }
        }
    }

    /// Magnitude response of one band at one frequency. Analysis helper.
    pub fn magnitude(&self, index: usize, frequency: f32) -> Option<f32> {
        self.filters
            .first()
            .and_then(|filters| filters.get(index).copied())
            .map(|filter| filter.magnitude(self.sample_rate, frequency))
    }

    fn design(&mut self, index: usize) {
        let band = self.bands[index];
        let q = band.q();
        for channel in 0..MAX_CHANNELS {
            self.filters[channel][index] =
                Biquad::peaking(self.sample_rate, band.frequency, band.gain_db, q);
        }
    }
}

impl Processor for ParametricEq {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        copy_input(inputs, output)?;
        let channels = output.channels().min(MAX_CHANNELS);
        for channel in 0..channels {
            let filters = &mut self.filters[channel];
            for sample in output.channel_mut(channel) {
                let mut value = *sample;
                for filter in filters.iter_mut() {
                    value = filter.process(value);
                }
                *sample = value;
            }
        }
        Ok(())
    }

    fn name(&self) -> &str {
        "parametric-eq"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EffectError;
    use rustdaw_engine::graph::BlockContext;

    fn run(effect: &mut ParametricEq, input: &AudioBlock) -> AudioBlock {
        let mut output = AudioBlock::new(input.channels(), input.frames()).unwrap();
        let inputs = [input];
        effect
            .process(
                &BlockContext::new(48_000, input.frames(), 0),
                Inputs::direct(&inputs),
                &mut output,
            )
            .unwrap();
        output
    }

    fn sine(frequency: f32, amplitude: f32, frames: usize) -> AudioBlock {
        let mut block = AudioBlock::new(1, frames).unwrap();
        for (index, sample) in block.channel_mut(0).iter_mut().enumerate() {
            *sample =
                (core::f32::consts::TAU * frequency * index as f32 / 48_000.0).sin() * amplitude;
        }
        block
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn flat_bands_pass_the_signal_unchanged() {
        let mut eq = ParametricEq::new(48_000).unwrap();
        let mut input = AudioBlock::new(1, 64).unwrap();
        input.channel_mut(0).copy_from_slice(&[0.25; 64]);
        let output = run(&mut eq, &input);
        assert!(output.channel(0).iter().all(|sample| *sample == 0.25));
    }

    #[test]
    fn a_band_boost_raises_the_centre_frequency() {
        let mut eq = ParametricEq::new(48_000).unwrap();
        eq.set_band(
            1,
            EqBand {
                frequency: 1_000.0,
                gain_db: 6.0,
                bandwidth: 1.0,
            },
        )
        .unwrap();
        let input = sine(1_000.0, 0.1, 48_000);
        let output = run(&mut eq, &input);
        let gain = rms(&output.channel(0)[8_000..]) / rms(&input.channel(0)[8_000..]);
        assert!((gain - 1.995).abs() < 0.1, "gain {gain}");
    }

    #[test]
    fn a_narrow_band_does_not_raise_a_distant_frequency() {
        let mut eq = ParametricEq::new(48_000).unwrap();
        eq.set_band(
            0,
            EqBand {
                frequency: 1_000.0,
                gain_db: 12.0,
                bandwidth: 0.25,
            },
        )
        .unwrap();
        let near = run(&mut eq, &sine(1_000.0, 0.1, 24_000));
        let far = run(&mut eq, &sine(100.0, 0.1, 24_000));
        let near_gain = rms(&near.channel(0)[4_000..]) / 0.070_71;
        let far_gain = rms(&far.channel(0)[4_000..]) / 0.070_71;
        assert!(near_gain > far_gain + 0.5);
        assert!((far_gain - 1.0).abs() < 0.05, "far gain {far_gain}");
    }

    #[test]
    fn bad_values_are_rejected() {
        let mut eq = ParametricEq::new(48_000).unwrap();
        assert!(eq
            .set_band(
                0,
                EqBand {
                    frequency: 0.0,
                    ..EqBand::default()
                }
            )
            .is_err());
        assert!(eq.set_gain(3, 0.0).is_err());
        assert!(matches!(
            ParametricEq::new(7_000),
            Err(EffectError::InvalidSampleRate(7_000))
        ));
    }

    #[test]
    fn stereo_channels_are_independent() {
        let mut eq = ParametricEq::new(48_000).unwrap();
        eq.set_gain(1, 6.0).unwrap();
        let mut input = AudioBlock::new(2, 128).unwrap();
        input.channel_mut(0).fill(0.1);
        input.channel_mut(1).fill(0.1);
        let output = run(&mut eq, &input);
        assert_eq!(output.channel(0), output.channel(1));
    }
}
