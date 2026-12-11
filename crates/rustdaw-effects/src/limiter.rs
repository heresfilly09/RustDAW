//! Lookahead brickwall limiter.
//!
//! The detector is the `TPeakLookahead` shape from `DSP_Lookahead`. The
//! reference safety value is `0.2 dB limiter safety`
//! (`0x01063581`). See `docs/re-notes/09-built-in-effects.md` section 7.

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::common::{
    check_rate, check_value, copy_input, db_to_gain, frame_peak, one_pole, DelayLine, LookaheadPeak,
};
use crate::{EffectError, MAX_CHANNELS};

/// Longest lookahead the limiter accepts, in milliseconds.
pub const MAX_LOOKAHEAD_MS: f32 = 10.0;

/// Limiter settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LimiterParams {
    /// Level where limiting starts, in dB.
    pub threshold_db: f32,
    /// Hard output ceiling, in dB.
    pub ceiling_db: f32,
    /// Release time in milliseconds.
    pub release_ms: f32,
    /// Lookahead in milliseconds.
    pub lookahead_ms: f32,
}

impl Default for LimiterParams {
    fn default() -> Self {
        Self {
            threshold_db: -1.0,
            ceiling_db: -0.2,
            release_ms: 50.0,
            lookahead_ms: 2.0,
        }
    }
}

impl LimiterParams {
    /// Check every range, and that the ceiling is not above the threshold.
    pub fn validate(&self) -> Result<(), EffectError> {
        check_value("threshold_db", self.threshold_db, -30.0, 0.0)?;
        check_value("ceiling_db", self.ceiling_db, -30.0, 0.0)?;
        check_value("release_ms", self.release_ms, 1.0, 1_000.0)?;
        check_value("lookahead_ms", self.lookahead_ms, 0.0, MAX_LOOKAHEAD_MS)?;
        if self.ceiling_db > self.threshold_db {
            return Err(EffectError::InvalidValue {
                field: "ceiling_db",
                value: self.ceiling_db,
            });
        }
        Ok(())
    }
}

/// A lookahead brickwall limiter.
pub struct Limiter {
    sample_rate: u32,
    params: LimiterParams,
    detector: LookaheadPeak,
    delays: [DelayLine; MAX_CHANNELS],
    gain: f32,
    lookahead_samples: usize,
}

impl Limiter {
    /// Build a limiter with the default settings.
    pub fn new(sample_rate: u32) -> Result<Self, EffectError> {
        check_rate(sample_rate)?;
        let params = LimiterParams::default();
        let lookahead = params.lookahead_ms * 0.001 * sample_rate as f32;
        let lookahead_samples = lookahead.round() as usize;
        Ok(Self {
            sample_rate,
            params,
            detector: LookaheadPeak::new(lookahead_samples.max(1)),
            delays: core::array::from_fn(|_| DelayLine::new((sample_rate as usize * 11) / 1_000)),
            gain: 1.0,
            lookahead_samples,
        })
    }

    /// Current settings.
    pub const fn params(&self) -> LimiterParams {
        self.params
    }

    /// Replace every setting.
    pub fn set_params(&mut self, params: LimiterParams) -> Result<(), EffectError> {
        params.validate()?;
        let lookahead = (params.lookahead_ms * 0.001 * self.sample_rate as f32).round() as usize;
        if lookahead != self.lookahead_samples {
            self.detector = LookaheadPeak::new(lookahead.max(1));
            self.delays =
                core::array::from_fn(|_| DelayLine::new((self.sample_rate as usize * 11) / 1_000));
            self.lookahead_samples = lookahead;
        }
        self.params = params;
        self.gain = 1.0;
        Ok(())
    }

    /// Clear the detector, delay lines and gain.
    pub fn reset(&mut self) {
        self.detector.reset();
        for delay in &mut self.delays {
            delay.reset();
        }
        self.gain = 1.0;
    }

    /// Current linear gain, `1.0` when the limiter is not reducing.
    pub const fn gain(&self) -> f32 {
        self.gain
    }

    /// Gain reduction in dB, as a negative number.
    pub fn gain_reduction_db(&self) -> f32 {
        crate::common::gain_to_db(self.gain)
    }
}

impl Processor for Limiter {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        copy_input(inputs, output)?;
        let channels = output.channels().min(MAX_CHANNELS);
        let ceiling = db_to_gain(self.params.ceiling_db);
        let threshold = db_to_gain(self.params.threshold_db).min(ceiling);
        let release = one_pole(self.params.release_ms, self.sample_rate as f32);
        let lookahead = self.lookahead_samples as f32;
        for frame in 0..output.frames() {
            let peak = self.detector.push(frame_peak(output, frame, channels));
            let target = if peak > threshold {
                (threshold / peak).min(1.0)
            } else {
                1.0
            };
            if target < self.gain {
                self.gain = target;
            } else {
                self.gain = release * self.gain + (1.0 - release) * target;
            }
            self.gain = self.gain.clamp(0.0, 1.0);
            for channel in 0..channels {
                let sample = output.channel(channel)[frame];
                self.delays[channel].write(sample);
                let limited = self.delays[channel].read(lookahead) * self.gain;
                output.channel_mut(channel)[frame] = limited.clamp(-ceiling, ceiling);
            }
        }
        Ok(())
    }

    fn latency(&self) -> u32 {
        self.lookahead_samples as u32
    }

    fn name(&self) -> &str {
        "limiter"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(params: LimiterParams, input: &[f32]) -> AudioBlock {
        let mut limiter = Limiter::new(48_000).unwrap();
        limiter.set_params(params).unwrap();
        let mut block = AudioBlock::new(1, input.len()).unwrap();
        block.channel_mut(0).copy_from_slice(input);
        let mut output = AudioBlock::new(1, input.len()).unwrap();
        let inputs = [&block];
        limiter
            .process(
                &BlockContext::new(48_000, input.len(), 0),
                Inputs::direct(&inputs),
                &mut output,
            )
            .unwrap();
        output
    }

    fn driven_sine(amplitude: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|index| {
                (core::f32::consts::TAU * 440.0 * index as f32 / 48_000.0).sin() * amplitude
            })
            .collect()
    }

    #[test]
    fn output_never_crosses_the_ceiling() {
        let params = LimiterParams {
            threshold_db: -1.0,
            ceiling_db: -1.0,
            release_ms: 50.0,
            lookahead_ms: 2.0,
        };
        let output = run(params, &driven_sine(2.0, 48_000));
        let ceiling = db_to_gain(-1.0);
        assert!(output
            .channel(0)
            .iter()
            .all(|sample| sample.abs() <= ceiling + 1e-4));
    }

    #[test]
    fn quiet_passes_until_the_lookahead_delay() {
        let params = LimiterParams {
            threshold_db: 0.0,
            ceiling_db: 0.0,
            release_ms: 50.0,
            lookahead_ms: 3.0,
        };
        let mut input = vec![0.0; 512];
        input[0] = 0.5;
        let output = run(params, &input);
        assert!(output.channel(0)[..144].iter().all(|sample| *sample == 0.0));
        assert!((output.channel(0)[144] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn release_recovers_after_a_burst() {
        let params = LimiterParams {
            threshold_db: -6.0,
            ceiling_db: -6.0,
            release_ms: 10.0,
            lookahead_ms: 0.0,
        };
        let mut input = vec![0.25; 9_600];
        for sample in input.iter_mut().take(2_400) {
            *sample = 1.0;
        }
        let output = run(params, &input);
        assert!(output.channel(0)[2_399] < 0.55);
        assert!(output.channel(0)[9_599] > 0.245);
    }

    #[test]
    fn lookahead_sets_latency() {
        let limiter = Limiter::new(48_000).unwrap();
        assert_eq!(limiter.latency(), 96);
    }

    #[test]
    fn a_bad_ceiling_is_rejected() {
        let mut limiter = Limiter::new(48_000).unwrap();
        let params = LimiterParams {
            ceiling_db: 3.0,
            ..LimiterParams::default()
        };
        assert!(limiter.set_params(params).is_err());
        let params = LimiterParams {
            release_ms: 0.0,
            ..LimiterParams::default()
        };
        assert!(limiter.set_params(params).is_err());
    }
}
