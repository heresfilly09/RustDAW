//! Soundgoodizer: a simple loudness enhancer with four modes.
//!
//! The chain is input gain, a low shelf for bass weight, a soft-knee
//! compressor, makeup gain and a brickwall output limiter. The single `amount`
//! knob scales every stage, so zero is a clean bypass and one is the full
//! mode curve. The four modes (A, B, C, D) use different bass, threshold,
//! ratio, timing and makeup values.

use rustdaw_effects::{db_to_gain, gain_to_db, MAX_CHANNELS};
use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::{check_rate, StockError};

/// Number of Soundgoodizer modes.
pub const MODE_COUNT: usize = 4;

/// One Soundgoodizer character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundgoodizerMode {
    /// Mode A: gentle warmth.
    A,
    /// Mode B: punch.
    B,
    /// Mode C: louder and denser.
    C,
    /// Mode D: maximum loudness.
    D,
}

impl SoundgoodizerMode {
    /// Every mode in knob order.
    pub const ALL: [Self; MODE_COUNT] = [Self::A, Self::B, Self::C, Self::D];

    /// Display name.
    pub const fn label(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
        }
    }

    /// Knob position, `0..=3`.
    pub const fn index(self) -> usize {
        match self {
            Self::A => 0,
            Self::B => 1,
            Self::C => 2,
            Self::D => 3,
        }
    }

    const fn profile(self) -> Profile {
        match self {
            Self::A => Profile {
                input_db: 0.0,
                bass_db: 3.0,
                threshold_db: -16.0,
                ratio: 3.0,
                attack_ms: 15.0,
                release_ms: 150.0,
                makeup_db: 1.0,
                ceiling_db: -0.3,
            },
            Self::B => Profile {
                input_db: 2.0,
                bass_db: 1.5,
                threshold_db: -18.0,
                ratio: 4.0,
                attack_ms: 8.0,
                release_ms: 100.0,
                makeup_db: 2.0,
                ceiling_db: -0.3,
            },
            Self::C => Profile {
                input_db: 4.0,
                bass_db: 4.0,
                threshold_db: -22.0,
                ratio: 6.0,
                attack_ms: 5.0,
                release_ms: 60.0,
                makeup_db: 3.0,
                ceiling_db: -0.2,
            },
            Self::D => Profile {
                input_db: 6.0,
                bass_db: 6.0,
                threshold_db: -26.0,
                ratio: 8.0,
                attack_ms: 25.0,
                release_ms: 250.0,
                makeup_db: 4.5,
                ceiling_db: -0.1,
            },
        }
    }
}

#[derive(Clone, Copy)]
struct Profile {
    input_db: f32,
    bass_db: f32,
    threshold_db: f32,
    ratio: f32,
    attack_ms: f32,
    release_ms: f32,
    makeup_db: f32,
    ceiling_db: f32,
}

/// Soundgoodizer settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoundgoodizerParams {
    /// One of the four mode curves.
    pub mode: SoundgoodizerMode,
    /// Enhancement amount, `0..=1`.
    pub amount: f32,
}

impl Default for SoundgoodizerParams {
    fn default() -> Self {
        Self {
            mode: SoundgoodizerMode::A,
            amount: 0.5,
        }
    }
}

impl SoundgoodizerParams {
    /// Check the amount.
    pub fn validate(&self) -> Result<(), StockError> {
        if !self.amount.is_finite() || !(0.0..=1.0).contains(&self.amount) {
            return Err(StockError::InvalidValue {
                field: "amount",
                value: self.amount,
            });
        }
        Ok(())
    }
}

/// A low shelf biquad from the RBJ cookbook with slope 1.
#[derive(Clone, Copy, Debug)]
struct LowShelf {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl LowShelf {
    fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn design(sample_rate: u32, frequency: f32, gain_db: f32) -> Self {
        let mut shelf = Self::identity();
        if gain_db.abs() < 1e-6 {
            return shelf;
        }
        let rate = f64::from(sample_rate);
        let frequency = f64::from(frequency).clamp(10.0, rate * 0.45);
        let a = 10.0_f64.powf(f64::from(gain_db) / 40.0);
        let w0 = core::f64::consts::TAU * frequency / rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / 2.0 * 2.0_f64.sqrt();
        let sqrt_a = a.sqrt();
        let two_sqrt_a_alpha = 2.0 * sqrt_a * alpha;
        let a0 = (a + 1.0) + (a - 1.0) * cos + two_sqrt_a_alpha;
        shelf.b0 = a * ((a + 1.0) - (a - 1.0) * cos + two_sqrt_a_alpha) / a0;
        shelf.b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos) / a0;
        shelf.b2 = a * ((a + 1.0) - (a - 1.0) * cos - two_sqrt_a_alpha) / a0;
        shelf.a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos) / a0;
        shelf.a2 = ((a + 1.0) + (a - 1.0) * cos - two_sqrt_a_alpha) / a0;
        shelf
    }

    fn process(&mut self, input: f32) -> f32 {
        let x = f64::from(input);
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y as f32
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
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

/// The Soundgoodizer loudness enhancer.
pub struct Soundgoodizer {
    sample_rate: u32,
    params: SoundgoodizerParams,
    input_gain_db: f32,
    threshold_db: f32,
    ratio: f32,
    makeup_db: f32,
    ceiling_db: f32,
    attack: f32,
    release: f32,
    shelves: [LowShelf; MAX_CHANNELS],
    envelope_db: f32,
    limiter_gain: f32,
}

impl Soundgoodizer {
    /// Build a Soundgoodizer with mode A at half amount.
    pub fn new(sample_rate: u32) -> Result<Self, StockError> {
        check_rate(sample_rate)?;
        let mut good = Self {
            sample_rate,
            params: SoundgoodizerParams::default(),
            input_gain_db: 0.0,
            threshold_db: 0.0,
            ratio: 1.0,
            makeup_db: 0.0,
            ceiling_db: -0.3,
            attack: 0.0,
            release: 0.0,
            shelves: [LowShelf::identity(); MAX_CHANNELS],
            envelope_db: 0.0,
            limiter_gain: 1.0,
        };
        good.refresh();
        Ok(good)
    }

    /// Current settings.
    pub const fn params(&self) -> SoundgoodizerParams {
        self.params
    }

    /// Replace mode and amount after validation.
    pub fn set_params(&mut self, params: SoundgoodizerParams) -> Result<(), StockError> {
        params.validate()?;
        self.params = params;
        self.refresh();
        Ok(())
    }

    /// Select one mode, keeping the amount.
    pub fn set_mode(&mut self, mode: SoundgoodizerMode) {
        self.params.mode = mode;
        self.refresh();
    }

    /// Set the amount, `0..=1`.
    pub fn set_amount(&mut self, amount: f32) -> Result<(), StockError> {
        self.set_params(SoundgoodizerParams {
            mode: self.params.mode,
            amount,
        })
    }

    /// Clear the shelf, compressor and limiter state.
    pub fn reset(&mut self) {
        for shelf in &mut self.shelves {
            shelf.reset();
        }
        self.envelope_db = 0.0;
        self.limiter_gain = 1.0;
    }

    /// Compressor gain reduction in dB, a negative number.
    pub fn compressor_reduction_db(&self) -> f32 {
        self.envelope_db
    }

    /// Limiter gain reduction in dB, a negative number.
    pub fn limiter_reduction_db(&self) -> f32 {
        gain_to_db(self.limiter_gain)
    }

    /// Total gain reduction in dB, compressor plus limiter.
    pub fn gain_reduction_db(&self) -> f32 {
        self.envelope_db + self.limiter_reduction_db()
    }

    /// Output ceiling in dB.
    pub const fn ceiling_db(&self) -> f32 {
        self.ceiling_db
    }

    fn refresh(&mut self) {
        let profile = self.params.mode.profile();
        let amount = self.params.amount;
        self.input_gain_db = amount * profile.input_db;
        self.threshold_db = amount * profile.threshold_db;
        self.ratio = profile.ratio;
        self.makeup_db = amount * profile.makeup_db;
        self.ceiling_db = profile.ceiling_db;
        self.attack = one_pole(profile.attack_ms, self.sample_rate as f32);
        self.release = one_pole(profile.release_ms, self.sample_rate as f32);
        let bass_db = amount * profile.bass_db;
        for shelf in &mut self.shelves {
            *shelf = LowShelf::design(self.sample_rate, 120.0, bass_db);
        }
    }
}

impl Processor for Soundgoodizer {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        if inputs.len() != 1 {
            return Err(EngineError::InputCount {
                expected: 1,
                actual: inputs.len(),
            });
        }
        output.copy_from(&inputs[0])?;
        let channels = output.channels().min(MAX_CHANNELS);
        let frames = output.frames();
        let input_gain = db_to_gain(self.input_gain_db);
        let ceiling = db_to_gain(self.ceiling_db);
        let limiter_release = one_pole(80.0, self.sample_rate as f32);
        let mut frame_values = [0.0_f32; MAX_CHANNELS];
        for frame in 0..frames {
            let mut peak = 0.0_f32;
            for (channel, value) in frame_values.iter_mut().enumerate().take(channels) {
                let sample = output.channel(channel)[frame] * input_gain;
                let shaded = self.shelves[channel].process(sample);
                *value = shaded;
                peak = peak.max(shaded.abs());
            }
            let target = soft_knee_reduction(gain_to_db(peak), self.threshold_db, self.ratio, 6.0);
            let coefficient = if target < self.envelope_db {
                self.attack
            } else {
                self.release
            };
            self.envelope_db = coefficient * self.envelope_db + (1.0 - coefficient) * target;
            let comp_gain = db_to_gain(self.envelope_db + self.makeup_db);
            let mut peak_after = 0.0_f32;
            for value in frame_values.iter().take(channels) {
                peak_after = peak_after.max((*value * comp_gain).abs());
            }
            if peak_after > ceiling {
                self.limiter_gain = (ceiling / peak_after).min(self.limiter_gain);
            } else {
                self.limiter_gain = limiter_release * self.limiter_gain + (1.0 - limiter_release);
            }
            self.limiter_gain = self.limiter_gain.clamp(0.0, 1.0);
            let gain = comp_gain * self.limiter_gain;
            for (channel, value) in frame_values.iter().enumerate().take(channels) {
                let limited = (*value * gain).clamp(-ceiling, ceiling);
                output.channel_mut(channel)[frame] = limited;
            }
        }
        Ok(())
    }

    fn name(&self) -> &str {
        "soundgoodizer"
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

    fn run(effect: &mut Soundgoodizer, blocks: &[AudioBlock]) -> Vec<f32> {
        let mut out = Vec::new();
        for block in blocks {
            let mut output = AudioBlock::new(block.channels(), block.frames()).unwrap();
            effect
                .process(
                    &BlockContext::new(48_000, block.frames(), 0),
                    Inputs::direct(&[block]),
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

    fn repeating(block: &AudioBlock, count: usize) -> Vec<AudioBlock> {
        (0..count).map(|_| block.clone()).collect()
    }

    fn copies(block: &AudioBlock, count: usize) -> Vec<AudioBlock> {
        repeating(block, count)
    }

    #[test]
    fn invalid_parameters_are_rejected() {
        let mut good = Soundgoodizer::new(48_000).unwrap();
        assert!(good.set_amount(1.5).is_err());
        assert!(good.set_amount(f32::NAN).is_err());
        assert!(Soundgoodizer::new(1_000).is_err());
    }

    #[test]
    fn silence_stays_silent() {
        let mut good = Soundgoodizer::new(48_000).unwrap();
        good.set_params(SoundgoodizerParams {
            mode: SoundgoodizerMode::D,
            amount: 1.0,
        })
        .unwrap();
        let silence = AudioBlock::new(2, 512).unwrap();
        let out = run(&mut good, &copies(&silence, 4));
        assert!(out.iter().all(|sample| *sample == 0.0));
        assert_eq!(good.compressor_reduction_db(), 0.0);
    }

    #[test]
    fn zero_amount_passes_a_quiet_signal_unchanged() {
        let mut good = Soundgoodizer::new(48_000).unwrap();
        good.set_params(SoundgoodizerParams {
            mode: SoundgoodizerMode::D,
            amount: 0.0,
        })
        .unwrap();
        let input = sine(440.0, 0.3, 4_096);
        let out = run(&mut good, &copies(&input, 4));
        for (out, source) in out.iter().zip(input.channel(0).iter().cycle()) {
            assert!((out - source).abs() < 1e-4, "{out} vs {source}");
        }
        assert_eq!(good.gain_reduction_db(), 0.0);
    }

    #[test]
    fn loud_input_is_compressed_and_limited_to_the_ceiling() {
        let mut good = Soundgoodizer::new(48_000).unwrap();
        good.set_params(SoundgoodizerParams {
            mode: SoundgoodizerMode::D,
            amount: 1.0,
        })
        .unwrap();
        let input = sine(440.0, 0.7, 1_024);
        let out = run(&mut good, &repeating(&input, 40));
        let ceiling = db_to_gain(good.ceiling_db());
        let peak = out
            .iter()
            .fold(0.0_f32, |max, sample| max.max(sample.abs()));
        assert!(peak <= ceiling + 1e-4, "peak {peak} above {ceiling}");
        assert!(peak > 0.01, "the enhancer silenced the signal");
        assert!(
            good.compressor_reduction_db() < -5.0,
            "compressor did not work: {}",
            good.compressor_reduction_db()
        );
        assert!(good.gain_reduction_db() < 0.0);
    }

    #[test]
    fn modes_change_the_loudness() {
        let input = sine(220.0, 0.5, 1_024);
        let mut levels = Vec::new();
        for mode in SoundgoodizerMode::ALL {
            let mut good = Soundgoodizer::new(48_000).unwrap();
            good.set_params(SoundgoodizerParams { mode, amount: 1.0 })
                .unwrap();
            let out = run(&mut good, &repeating(&input, 40));
            levels.push(rms(&out[out.len() / 2..]));
        }
        for first in 0..levels.len() {
            for second in 0..first {
                assert!(
                    (levels[first] - levels[second]).abs() > 0.005,
                    "modes {first} and {second} matched: {levels:?}"
                );
            }
        }
        assert!(levels.iter().all(|level| level.is_finite()));
    }

    #[test]
    fn bass_gets_more_weight_than_treble() {
        let low_input = sine(60.0, 0.005, 4_096);
        let high_input = sine(8_000.0, 0.005, 4_096);
        let mut low = Soundgoodizer::new(48_000).unwrap();
        low.set_params(SoundgoodizerParams {
            mode: SoundgoodizerMode::D,
            amount: 1.0,
        })
        .unwrap();
        let mut high = Soundgoodizer::new(48_000).unwrap();
        high.set_params(SoundgoodizerParams {
            mode: SoundgoodizerMode::D,
            amount: 1.0,
        })
        .unwrap();
        let low_out = run(&mut low, &repeating(&low_input, 6));
        let high_out = run(&mut high, &repeating(&high_input, 6));
        let low_rms = rms(&low_out[low_out.len() / 2..]);
        let high_rms = rms(&high_out[high_out.len() / 2..]);
        assert!(
            low_rms > high_rms * 1.5,
            "bass {low_rms} was not stronger than treble {high_rms}"
        );
    }
}
