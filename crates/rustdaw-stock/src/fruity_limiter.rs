//! Fruity Limiter: compressor and brickwall limiter with an envelope display.
//!
//! The plugin has two modes. `Compressor` is a soft-knee feed-forward
//! compressor with threshold, ratio, knee, attack, release and input gain.
//! `Limiter` uses the same input gain, then holds a brickwall ceiling with an
//! instant attack and the release control. A second input acts as a sidechain
//! detector. The last 256 frames of gain reduction feed the envelope display.

use rustdaw_effects::{db_to_gain, gain_to_db, MAX_CHANNELS};
use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::{check_rate, StockError};

/// Gain-reduction samples kept for the envelope display.
pub const ENVELOPE_POINTS: usize = 256;

/// Operating mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimiterMode {
    /// Soft-knee compressor with envelope shaping.
    Compressor,
    /// Brickwall limiter with instant attack.
    Limiter,
}

impl LimiterMode {
    /// Both modes.
    pub const ALL: [Self; 2] = [Self::Compressor, Self::Limiter];

    /// Display name.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Compressor => "Compressor",
            Self::Limiter => "Limiter",
        }
    }
}

/// Fruity Limiter settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FruityLimiterParams {
    /// Compressor or limiter.
    pub mode: LimiterMode,
    /// Threshold (compressor) in dB, `-60..=0`.
    pub threshold_db: f32,
    /// Ratio, `1..=40`.
    pub ratio: f32,
    /// Input gain in dB, `-24..=24`.
    pub gain_db: f32,
    /// Attack time in milliseconds, `0.1..=100`.
    pub attack_ms: f32,
    /// Release time in milliseconds, `1..=1000`.
    pub release_ms: f32,
    /// Soft knee in dB, `0..=24`.
    pub knee_db: f32,
    /// Output ceiling in dB, `-30..=0`.
    pub ceiling_db: f32,
}

impl Default for FruityLimiterParams {
    fn default() -> Self {
        Self {
            mode: LimiterMode::Compressor,
            threshold_db: -12.0,
            ratio: 4.0,
            gain_db: 0.0,
            attack_ms: 10.0,
            release_ms: 100.0,
            knee_db: 6.0,
            ceiling_db: -0.3,
        }
    }
}

impl FruityLimiterParams {
    /// Check every value.
    pub fn validate(&self) -> Result<(), StockError> {
        check_range("threshold_db", self.threshold_db, -60.0, 0.0)?;
        check_range("ratio", self.ratio, 1.0, 40.0)?;
        check_range("gain_db", self.gain_db, -24.0, 24.0)?;
        check_range("attack_ms", self.attack_ms, 0.1, 100.0)?;
        check_range("release_ms", self.release_ms, 1.0, 1_000.0)?;
        check_range("knee_db", self.knee_db, 0.0, 24.0)?;
        check_range("ceiling_db", self.ceiling_db, -30.0, 0.0)
    }
}

fn check_range(field: &'static str, value: f32, low: f32, high: f32) -> Result<(), StockError> {
    if !value.is_finite() || !(low..=high).contains(&value) {
        return Err(StockError::InvalidValue { field, value });
    }
    Ok(())
}

fn one_pole(ms: f32, rate: f32) -> f32 {
    if ms <= 0.0 {
        0.0
    } else {
        (-1.0 / (f64::from(ms) * 0.001 * f64::from(rate))).exp() as f32
    }
}

fn soft_knee_reduction(level_db: f32, threshold_db: f32, ratio: f32, knee_db: f32) -> f32 {
    let over = level_db - threshold_db;
    let slope = 1.0 / ratio.max(1.0) - 1.0;
    if knee_db <= 0.0 {
        if over > 0.0 {
            over * slope
        } else {
            0.0
        }
    } else if over <= -knee_db / 2.0 {
        0.0
    } else if over >= knee_db / 2.0 {
        over * slope
    } else {
        let t = over + knee_db / 2.0;
        slope * t * t / (2.0 * knee_db)
    }
}

/// The Fruity Limiter compressor/limiter.
pub struct FruityLimiter {
    sample_rate: u32,
    params: FruityLimiterParams,
    envelope_db: f32,
    limiter_gain: f32,
    history: [f32; ENVELOPE_POINTS],
    history_pos: usize,
    history_filled: usize,
}

impl FruityLimiter {
    /// Build a Fruity Limiter in Compressor mode.
    pub fn new(sample_rate: u32) -> Result<Self, StockError> {
        check_rate(sample_rate)?;
        Ok(Self {
            sample_rate,
            params: FruityLimiterParams::default(),
            envelope_db: 0.0,
            limiter_gain: 1.0,
            history: [0.0; ENVELOPE_POINTS],
            history_pos: 0,
            history_filled: 0,
        })
    }

    /// Current settings.
    pub const fn params(&self) -> FruityLimiterParams {
        self.params
    }

    /// Replace every value after validation.
    pub fn set_params(&mut self, params: FruityLimiterParams) -> Result<(), StockError> {
        params.validate()?;
        self.params = params;
        Ok(())
    }

    /// Select Compressor or Limiter mode.
    pub fn set_mode(&mut self, mode: LimiterMode) {
        self.params.mode = mode;
    }

    /// Clear the gain state and the envelope history.
    pub fn reset(&mut self) {
        self.envelope_db = 0.0;
        self.limiter_gain = 1.0;
        self.history = [0.0; ENVELOPE_POINTS];
        self.history_pos = 0;
        self.history_filled = 0;
    }

    /// Current gain reduction in dB, a negative number.
    pub fn current_gain_reduction_db(&self) -> f32 {
        match self.params.mode {
            LimiterMode::Compressor => self.envelope_db,
            LimiterMode::Limiter => gain_to_db(self.limiter_gain),
        }
    }

    /// Compressor envelope in dB, independent of the mode.
    pub const fn compressor_reduction_db(&self) -> f32 {
        self.envelope_db
    }

    /// Limiter gain reduction in dB, independent of the mode.
    pub fn limiter_reduction_db(&self) -> f32 {
        gain_to_db(self.limiter_gain)
    }

    /// The last `ENVELOPE_POINTS` gain-reduction values in dB, oldest first.
    pub fn envelope(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(ENVELOPE_POINTS);
        let start = if self.history_filled < ENVELOPE_POINTS {
            0
        } else {
            self.history_pos
        };
        for offset in 0..ENVELOPE_POINTS {
            let index = (start + offset) % ENVELOPE_POINTS;
            out.push(self.history[index]);
        }
        out
    }

    fn push_history(&mut self, value: f32) {
        self.history[self.history_pos] = value;
        self.history_pos = (self.history_pos + 1) % ENVELOPE_POINTS;
        self.history_filled = (self.history_filled + 1).min(ENVELOPE_POINTS);
    }
}

impl Processor for FruityLimiter {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        if inputs.is_empty() || inputs.len() > 2 {
            return Err(EngineError::InputCount {
                expected: 1,
                actual: inputs.len(),
            });
        }
        output.copy_from(&inputs[0])?;
        let sidechain = inputs.get(1);
        let channels = output.channels().min(MAX_CHANNELS);
        let frames = output.frames();
        let rate = self.sample_rate as f32;
        let attack = one_pole(self.params.attack_ms, rate);
        let release = one_pole(self.params.release_ms, rate);
        let input_gain = db_to_gain(self.params.gain_db);
        let ceiling = db_to_gain(self.params.ceiling_db);
        let mut values = [0.0_f32; MAX_CHANNELS];
        for frame in 0..frames {
            for (channel, value) in values.iter_mut().enumerate().take(channels) {
                *value = output.channel(channel)[frame] * input_gain;
            }
            let detector = match sidechain {
                Some(block) => {
                    let block_channels = block.channels().min(MAX_CHANNELS);
                    let channels = channels.min(block_channels);
                    let mut peak = 0.0_f32;
                    for channel in 0..channels {
                        peak = peak.max(block.channel(channel)[frame].abs());
                    }
                    peak * input_gain
                }
                None => {
                    let mut peak = 0.0_f32;
                    for value in values.iter().take(channels) {
                        peak = peak.max(value.abs());
                    }
                    peak
                }
            };
            let reduction = match self.params.mode {
                LimiterMode::Compressor => {
                    let target = soft_knee_reduction(
                        gain_to_db(detector),
                        self.params.threshold_db,
                        self.params.ratio,
                        self.params.knee_db,
                    );
                    let coefficient = if target < self.envelope_db {
                        attack
                    } else {
                        release
                    };
                    self.envelope_db =
                        coefficient * self.envelope_db + (1.0 - coefficient) * target;
                    let gain = db_to_gain(self.envelope_db);
                    for (channel, value) in values.iter().enumerate().take(channels) {
                        output.channel_mut(channel)[frame] = *value * gain;
                    }
                    self.envelope_db
                }
                LimiterMode::Limiter => {
                    if detector > ceiling {
                        self.limiter_gain = (ceiling / detector).min(self.limiter_gain);
                    } else {
                        self.limiter_gain = release * self.limiter_gain + (1.0 - release);
                    }
                    self.limiter_gain = self.limiter_gain.clamp(0.0, 1.0);
                    for (channel, value) in values.iter().enumerate().take(channels) {
                        output.channel_mut(channel)[frame] =
                            (*value * self.limiter_gain).clamp(-ceiling, ceiling);
                    }
                    gain_to_db(self.limiter_gain)
                }
            };
            self.push_history(reduction);
        }
        Ok(())
    }

    fn name(&self) -> &str {
        "fruity-limiter"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(frequency: f32, amplitude: f32, frames: usize) -> AudioBlock {
        let mut block = AudioBlock::new(1, frames).unwrap();
        for (index, sample) in block.channel_mut(0).iter_mut().enumerate() {
            *sample =
                (core::f32::consts::TAU * frequency * index as f32 / 48_000.0).sin() * amplitude;
        }
        block
    }

    fn run(
        effect: &mut FruityLimiter,
        blocks: &[AudioBlock],
        sidechain: Option<&AudioBlock>,
    ) -> Vec<f32> {
        let mut out = Vec::new();
        for block in blocks {
            let mut output = AudioBlock::new(block.channels(), block.frames()).unwrap();
            let inputs: Vec<&AudioBlock> = match sidechain {
                Some(side) => vec![block, side],
                None => vec![block],
            };
            effect
                .process(
                    &BlockContext::new(48_000, block.frames(), 0),
                    Inputs::direct(&inputs),
                    &mut output,
                )
                .unwrap();
            out.extend_from_slice(output.channel(0));
        }
        out
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
    }

    fn copies(block: &AudioBlock, count: usize) -> Vec<AudioBlock> {
        (0..count).map(|_| block.clone()).collect()
    }

    #[test]
    fn invalid_parameters_are_rejected() {
        let mut limiter = FruityLimiter::new(48_000).unwrap();
        for params in [
            FruityLimiterParams {
                ratio: 0.5,
                ..FruityLimiterParams::default()
            },
            FruityLimiterParams {
                threshold_db: 5.0,
                ..FruityLimiterParams::default()
            },
            FruityLimiterParams {
                ceiling_db: 2.0,
                ..FruityLimiterParams::default()
            },
            FruityLimiterParams {
                attack_ms: 0.0,
                ..FruityLimiterParams::default()
            },
            FruityLimiterParams {
                knee_db: f32::NAN,
                ..FruityLimiterParams::default()
            },
        ] {
            assert!(limiter.set_params(params).is_err());
        }
        assert!(FruityLimiter::new(0).is_err());
    }

    #[test]
    fn silence_stays_silent() {
        let mut limiter = FruityLimiter::new(48_000).unwrap();
        limiter.set_mode(LimiterMode::Limiter);
        let silence = AudioBlock::new(2, 512).unwrap();
        let out = run(&mut limiter, &copies(&silence, 4), None);
        assert!(out.iter().all(|sample| *sample == 0.0));
        assert_eq!(limiter.current_gain_reduction_db(), 0.0);
    }

    #[test]
    fn compressor_reduces_a_loud_sine_and_fills_the_envelope() {
        let mut limiter = FruityLimiter::new(48_000).unwrap();
        limiter
            .set_params(FruityLimiterParams {
                mode: LimiterMode::Compressor,
                threshold_db: -20.0,
                ratio: 8.0,
                gain_db: 0.0,
                attack_ms: 1.0,
                release_ms: 50.0,
                knee_db: 3.0,
                ceiling_db: -0.3,
            })
            .unwrap();
        let input = sine(440.0, 0.8, 1_024);
        let blocks = copies(&input, 20);
        let out = run(&mut limiter, &blocks, None);
        let input_rms = rms(input.channel(0));
        let output_rms = rms(&out[out.len() / 2..]);
        assert!(
            output_rms < input_rms * 0.6,
            "compressor left {output_rms} from {input_rms}"
        );
        assert!(limiter.current_gain_reduction_db() < -5.0);
        let envelope = limiter.envelope();
        assert_eq!(envelope.len(), ENVELOPE_POINTS);
        assert!(envelope.iter().any(|value| *value < -5.0));
        assert!(envelope
            .iter()
            .all(|value| value.is_finite() && *value <= 0.0));
    }

    #[test]
    fn limiter_clamps_input_gain_to_the_ceiling() {
        let mut limiter = FruityLimiter::new(48_000).unwrap();
        limiter
            .set_params(FruityLimiterParams {
                mode: LimiterMode::Limiter,
                threshold_db: -3.0,
                ratio: 40.0,
                gain_db: 12.0,
                attack_ms: 1.0,
                release_ms: 80.0,
                knee_db: 0.0,
                ceiling_db: -3.0,
            })
            .unwrap();
        let input = sine(300.0, 0.5, 1_024);
        let out = run(&mut limiter, &copies(&input, 12), None);
        let ceiling = db_to_gain(-3.0);
        let peak = out
            .iter()
            .fold(0.0_f32, |max, sample| max.max(sample.abs()));
        assert!(peak <= ceiling + 1e-3, "peak {peak} above {ceiling}");
        assert!(peak > ceiling * 0.8, "limiter muted the signal: {peak}");
        assert!(limiter.limiter_reduction_db() < -5.0);
        assert_eq!(
            limiter.current_gain_reduction_db(),
            limiter.limiter_reduction_db()
        );
    }

    #[test]
    fn modes_give_different_output() {
        let input = sine(220.0, 0.8, 1_024);
        let base = FruityLimiterParams {
            mode: LimiterMode::Compressor,
            threshold_db: -20.0,
            ratio: 4.0,
            gain_db: 6.0,
            attack_ms: 5.0,
            release_ms: 80.0,
            knee_db: 6.0,
            ceiling_db: -6.0,
        };
        let mut compressor = FruityLimiter::new(48_000).unwrap();
        compressor.set_params(base).unwrap();
        let compressed = run(&mut compressor, &copies(&input, 10), None);
        let mut limiter = FruityLimiter::new(48_000).unwrap();
        limiter
            .set_params(FruityLimiterParams {
                mode: LimiterMode::Limiter,
                ..base
            })
            .unwrap();
        let limited = run(&mut limiter, &copies(&input, 10), None);
        assert_ne!(compressed, limited);
        let limit_ceiling = db_to_gain(-6.0);
        assert!(limited
            .iter()
            .all(|sample| sample.abs() <= limit_ceiling + 1e-3));
    }

    #[test]
    fn sidechain_input_drives_the_detector() {
        let params = FruityLimiterParams {
            mode: LimiterMode::Compressor,
            threshold_db: -30.0,
            ratio: 8.0,
            gain_db: 0.0,
            attack_ms: 1.0,
            release_ms: 100.0,
            knee_db: 0.0,
            ceiling_db: -0.3,
        };
        let main = sine(440.0, 0.4, 1_024);
        let quiet = AudioBlock::new(1, 1_024).unwrap();
        let loud = AudioBlock::filled(1, 1_024, 0.9).unwrap();
        let mut without = FruityLimiter::new(48_000).unwrap();
        without.set_params(params).unwrap();
        let dry = run(&mut without, &copies(&main, 10), Some(&quiet));
        let mut with = FruityLimiter::new(48_000).unwrap();
        with.set_params(params).unwrap();
        let ducked = run(&mut with, &copies(&main, 10), Some(&loud));
        assert!(
            rms(&ducked) < rms(&dry) * 0.6,
            "sidechain did not reduce the main signal: {} vs {}",
            rms(&ducked),
            rms(&dry)
        );
        assert!(with.current_gain_reduction_db() < without.current_gain_reduction_db());
    }

    #[test]
    fn input_gain_changes_the_output_and_reset_clears_history() {
        let input = sine(440.0, 0.1, 512);
        let mut low = FruityLimiter::new(48_000).unwrap();
        low.set_params(FruityLimiterParams {
            mode: LimiterMode::Limiter,
            gain_db: 0.0,
            ceiling_db: 0.0,
            ..FruityLimiterParams::default()
        })
        .unwrap();
        let flat = run(&mut low, &copies(&input, 4), None);
        let mut high = FruityLimiter::new(48_000).unwrap();
        high.set_params(FruityLimiterParams {
            mode: LimiterMode::Limiter,
            gain_db: 6.0,
            ceiling_db: 0.0,
            ..FruityLimiterParams::default()
        })
        .unwrap();
        let loud = run(&mut high, &copies(&input, 4), None);
        assert!(rms(&loud) > rms(&flat) * 1.8);
        high.reset();
        assert!(high.envelope().iter().all(|value| *value == 0.0));
        assert_eq!(high.current_gain_reduction_db(), 0.0);
    }
}
