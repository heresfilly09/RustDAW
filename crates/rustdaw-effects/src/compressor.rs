//! Feed-forward soft-knee compressor.
//!
//! The detector copies `TPeakLookahead` from `DSP_Lookahead` (rolling absolute
//! peak, block peaks, held peak). The compressor body is a Fruity plugin
//! module that is not in the reference tree, so the gain law is candidate.
//! See `docs/re-notes/09-built-in-effects.md` section 4.

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::common::{
    check_rate, check_value, copy_input, db_to_gain, frame_peak, gain_to_db, one_pole, DelayLine,
    LookaheadPeak,
};
use crate::{EffectError, MAX_CHANNELS};

/// Longest lookahead the compressor accepts, in milliseconds.
pub const MAX_LOOKAHEAD_MS: f32 = 10.0;

/// Compressor settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompressorParams {
    /// Threshold in dB.
    pub threshold_db: f32,
    /// Compression ratio, `x:1`.
    pub ratio: f32,
    /// Soft-knee width in dB. Zero is a hard knee.
    pub knee_db: f32,
    /// Attack time in milliseconds.
    pub attack_ms: f32,
    /// Release time in milliseconds.
    pub release_ms: f32,
    /// Makeup gain in dB.
    pub makeup_db: f32,
    /// Lookahead in milliseconds.
    pub lookahead_ms: f32,
}

impl Default for CompressorParams {
    fn default() -> Self {
        Self {
            threshold_db: -12.0,
            ratio: 4.0,
            knee_db: 6.0,
            attack_ms: 10.0,
            release_ms: 100.0,
            makeup_db: 0.0,
            lookahead_ms: 0.0,
        }
    }
}

impl CompressorParams {
    /// Check every range.
    pub fn validate(&self) -> Result<(), EffectError> {
        check_value("threshold_db", self.threshold_db, -60.0, 0.0)?;
        check_value("ratio", self.ratio, 1.0, 40.0)?;
        check_value("knee_db", self.knee_db, 0.0, 24.0)?;
        check_value("attack_ms", self.attack_ms, 0.1, 100.0)?;
        check_value("release_ms", self.release_ms, 1.0, 1_000.0)?;
        check_value("makeup_db", self.makeup_db, 0.0, 24.0)?;
        check_value("lookahead_ms", self.lookahead_ms, 0.0, MAX_LOOKAHEAD_MS)
    }

    fn lookahead_samples(&self, sample_rate: u32) -> usize {
        (self.lookahead_ms * 0.001 * sample_rate as f32).round() as usize
    }

    fn attack_coefficient(&self, sample_rate: f32) -> f32 {
        one_pole(self.attack_ms, sample_rate)
    }

    fn release_coefficient(&self, sample_rate: f32) -> f32 {
        one_pole(self.release_ms, sample_rate)
    }
}

/// A soft-knee compressor with a stereo-linked peak detector.
pub struct Compressor {
    sample_rate: u32,
    params: CompressorParams,
    detector: LookaheadPeak,
    delays: [DelayLine; MAX_CHANNELS],
    envelope_db: f32,
    lookahead_samples: usize,
}

impl Compressor {
    /// Build a compressor with the default settings.
    pub fn new(sample_rate: u32) -> Result<Self, EffectError> {
        check_rate(sample_rate)?;
        let params = CompressorParams::default();
        let lookahead_samples = params.lookahead_samples(sample_rate);
        Ok(Self {
            sample_rate,
            params,
            detector: LookaheadPeak::new(lookahead_samples.max(1)),
            delays: core::array::from_fn(|_| DelayLine::new((sample_rate as usize * 11) / 1_000)),
            envelope_db: 0.0,
            lookahead_samples,
        })
    }

    /// Current settings.
    pub const fn params(&self) -> CompressorParams {
        self.params
    }

    /// Replace every setting.
    pub fn set_params(&mut self, params: CompressorParams) -> Result<(), EffectError> {
        params.validate()?;
        let lookahead = params.lookahead_samples(self.sample_rate);
        if lookahead != self.lookahead_samples {
            self.detector = LookaheadPeak::new(lookahead.max(1));
            self.delays =
                core::array::from_fn(|_| DelayLine::new((self.sample_rate as usize * 11) / 1_000));
            self.lookahead_samples = lookahead;
        }
        self.params = params;
        self.envelope_db = 0.0;
        Ok(())
    }

    /// Clear the detector, delay lines and envelope.
    pub fn reset(&mut self) {
        self.detector.reset();
        for delay in &mut self.delays {
            delay.reset();
        }
        self.envelope_db = 0.0;
    }

    /// Current gain reduction in dB, as a negative number.
    pub const fn gain_reduction_db(&self) -> f32 {
        self.envelope_db
    }
}

impl Processor for Compressor {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        copy_input(inputs, output)?;
        let channels = output.channels().min(MAX_CHANNELS);
        let attack = self.params.attack_coefficient(self.sample_rate as f32);
        let release = self.params.release_coefficient(self.sample_rate as f32);
        let makeup = self.params.makeup_db;
        let lookahead = self.lookahead_samples as f32;
        for frame in 0..output.frames() {
            let peak = self.detector.push(frame_peak(output, frame, channels));
            let target = gain_reduction_db(
                gain_to_db(peak),
                self.params.threshold_db,
                self.params.ratio,
                self.params.knee_db,
            );
            let coefficient = if target < self.envelope_db {
                attack
            } else {
                release
            };
            self.envelope_db = coefficient * self.envelope_db + (1.0 - coefficient) * target;
            let gain = db_to_gain(self.envelope_db + makeup);
            for channel in 0..channels {
                let sample = output.channel(channel)[frame];
                self.delays[channel].write(sample);
                output.channel_mut(channel)[frame] = self.delays[channel].read(lookahead) * gain;
            }
        }
        Ok(())
    }

    fn latency(&self) -> u32 {
        self.lookahead_samples as u32
    }

    fn name(&self) -> &str {
        "compressor"
    }
}

/// Gain reduction in dB for a level, threshold, ratio and knee.
///
/// Above the knee the output is `threshold + (level - threshold) / ratio`.
/// Inside the knee the reduction joins the two lines with a quadratic.
fn gain_reduction_db(level_db: f32, threshold_db: f32, ratio: f32, knee_db: f32) -> f32 {
    if !level_db.is_finite() {
        return 0.0;
    }
    let over = level_db - threshold_db;
    if knee_db <= 0.0 {
        if over > 0.0 {
            -over * (1.0 - 1.0 / ratio)
        } else {
            0.0
        }
    } else if over <= -knee_db * 0.5 {
        0.0
    } else if over >= knee_db * 0.5 {
        -over * (1.0 - 1.0 / ratio)
    } else {
        (1.0 / ratio - 1.0) * (over + knee_db * 0.5).powi(2) / (2.0 * knee_db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(params: CompressorParams, input: &[f32], channels: usize) -> AudioBlock {
        let mut compressor = Compressor::new(48_000).unwrap();
        compressor.set_params(params).unwrap();
        let mut block = AudioBlock::new(channels, input.len()).unwrap();
        for channel in 0..channels {
            block.channel_mut(channel).copy_from_slice(input);
        }
        let mut output = AudioBlock::new(channels, input.len()).unwrap();
        let inputs = [&block];
        compressor
            .process(
                &BlockContext::new(48_000, input.len(), 0),
                Inputs::direct(&inputs),
                &mut output,
            )
            .unwrap();
        output
    }

    fn constant(value: f32, frames: usize) -> Vec<f32> {
        vec![value; frames]
    }

    #[test]
    fn steady_state_gain_follows_the_ratio() {
        let params = CompressorParams {
            threshold_db: -20.0,
            ratio: 4.0,
            knee_db: 0.0,
            attack_ms: 0.5,
            release_ms: 100.0,
            makeup_db: 0.0,
            lookahead_ms: 0.0,
        };
        let output = run(params, &constant(1.0, 48_000), 1);
        let last = output.channel(0)[47_999];
        let expected = db_to_gain(-15.0);
        assert!((last - expected).abs() < 0.002, "last {last}");
    }

    #[test]
    fn makeup_gain_restores_the_level() {
        let params = CompressorParams {
            threshold_db: -20.0,
            ratio: 4.0,
            knee_db: 0.0,
            attack_ms: 0.5,
            release_ms: 100.0,
            makeup_db: 15.0,
            lookahead_ms: 0.0,
        };
        let output = run(params, &constant(1.0, 48_000), 1);
        let last = output.channel(0)[47_999];
        assert!((last - 1.0).abs() < 0.003, "last {last}");
    }

    #[test]
    fn a_level_below_the_threshold_is_unchanged() {
        let output = run(CompressorParams::default(), &constant(0.05, 4_800), 1);
        assert!((output.channel(0)[4_799] - 0.05).abs() < 1e-5);
    }

    #[test]
    fn loud_stereo_input_is_linked_and_reduced() {
        let output = run(CompressorParams::default(), &constant(1.0, 48_000), 2);
        assert_eq!(output.channel(0), output.channel(1));
        assert!(output.channel(0)[47_999] < 0.4);
    }

    #[test]
    fn lookahead_delays_the_signal_and_sets_latency() {
        let params = CompressorParams {
            threshold_db: 0.0,
            ratio: 1.0,
            knee_db: 0.0,
            attack_ms: 0.1,
            release_ms: 100.0,
            makeup_db: 0.0,
            lookahead_ms: 5.0,
        };
        let mut compressor = Compressor::new(48_000).unwrap();
        compressor.set_params(params).unwrap();
        assert_eq!(compressor.latency(), 240);
        let mut input = AudioBlock::new(1, 512).unwrap();
        input.channel_mut(0)[0] = 1.0;
        let mut output = AudioBlock::new(1, 512).unwrap();
        let inputs = [&input];
        compressor
            .process(
                &BlockContext::new(48_000, 512, 0),
                Inputs::direct(&inputs),
                &mut output,
            )
            .unwrap();
        assert!(output.channel(0)[..240].iter().all(|sample| *sample == 0.0));
        assert!((output.channel(0)[240] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn bad_settings_are_rejected() {
        let mut compressor = Compressor::new(48_000).unwrap();
        let params = CompressorParams {
            ratio: 0.5,
            ..CompressorParams::default()
        };
        assert!(compressor.set_params(params).is_err());
        let params = CompressorParams {
            lookahead_ms: 50.0,
            ..CompressorParams::default()
        };
        assert!(compressor.set_params(params).is_err());
        assert!(Compressor::new(1_000).is_err());
    }
}
