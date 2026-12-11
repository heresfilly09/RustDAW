//! Distortion and saturation.
//!
//! The recovered names are `DISTORTION`, `FEEDBACK DISTORTION`, `SATURATION`,
//! `Saturation curve`, `Saturation mix`, `saturation mode A/B` and
//! `Harmonic clipping threshold`. The plugin bodies are not in the engine
//! module. See `docs/re-notes/09-built-in-effects.md` section 9.

use core::f32::consts::TAU;

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::common::{check_rate, check_value, copy_input, db_to_gain};
use crate::{EffectError, MAX_CHANNELS};

/// Highest drive in dB.
pub const MAX_DRIVE_DB: f32 = 48.0;

/// A waveshaping curve.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    /// Smooth hyperbolic tangent.
    #[default]
    Soft,
    /// Hard clip at full scale.
    Hard,
    /// Triangle fold.
    Fold,
    /// Asymmetric tube curve.
    Tube,
}

/// A distortion with drive, tone, feedback and four shapes.
pub struct Distortion {
    sample_rate: u32,
    drive_db: f32,
    tone_hz: f32,
    mix: f32,
    output_db: f32,
    feedback: f32,
    shape: Shape,
    tone_coefficient: f32,
    tone_state: [f32; MAX_CHANNELS],
    feedback_state: [f32; MAX_CHANNELS],
}

impl Distortion {
    /// Build a light soft-clip distortion.
    pub fn new(sample_rate: u32) -> Result<Self, EffectError> {
        check_rate(sample_rate)?;
        let tone_hz = 8_000.0;
        Ok(Self {
            sample_rate,
            drive_db: 12.0,
            tone_hz,
            mix: 1.0,
            output_db: -6.0,
            feedback: 0.0,
            shape: Shape::Soft,
            tone_coefficient: tone_coefficient(tone_hz, sample_rate),
            tone_state: [0.0; MAX_CHANNELS],
            feedback_state: [0.0; MAX_CHANNELS],
        })
    }

    /// Drive in dB, `0..=48`.
    pub fn set_drive_db(&mut self, drive_db: f32) -> Result<(), EffectError> {
        check_value("drive_db", drive_db, 0.0, MAX_DRIVE_DB)?;
        self.drive_db = drive_db;
        Ok(())
    }

    /// Tone low-pass in Hz, `500..=20000`.
    pub fn set_tone_hz(&mut self, tone_hz: f32) -> Result<(), EffectError> {
        check_value("tone_hz", tone_hz, 500.0, 20_000.0)?;
        self.tone_hz = tone_hz;
        self.tone_coefficient = tone_coefficient(tone_hz, self.sample_rate);
        Ok(())
    }

    /// Dry/wet mix, `0.0..=1.0`.
    pub fn set_mix(&mut self, mix: f32) -> Result<(), EffectError> {
        check_value("mix", mix, 0.0, 1.0)?;
        self.mix = mix;
        Ok(())
    }

    /// Output gain in dB, `-24..=24`.
    pub fn set_output_db(&mut self, output_db: f32) -> Result<(), EffectError> {
        check_value("output_db", output_db, -24.0, 24.0)?;
        self.output_db = output_db;
        Ok(())
    }

    /// Feedback, `0.0..=0.9`.
    pub fn set_feedback(&mut self, feedback: f32) -> Result<(), EffectError> {
        check_value("feedback", feedback, 0.0, 0.9)?;
        self.feedback = feedback;
        Ok(())
    }

    /// Waveshaping curve.
    pub fn set_shape(&mut self, shape: Shape) {
        self.shape = shape;
    }

    /// Current curve.
    pub const fn shape(&self) -> Shape {
        self.shape
    }

    /// Current drive in dB.
    pub const fn drive_db(&self) -> f32 {
        self.drive_db
    }

    /// Clear the tone and feedback state.
    pub fn reset(&mut self) {
        self.tone_state = [0.0; MAX_CHANNELS];
        self.feedback_state = [0.0; MAX_CHANNELS];
    }
}

fn tone_coefficient(tone_hz: f32, sample_rate: u32) -> f32 {
    1.0 - (-TAU * tone_hz.min(sample_rate as f32 * 0.45) / sample_rate as f32).exp()
}

/// Shape one sample. Every curve returns `-1..=1`.
pub fn shape_sample(shape: Shape, input: f32) -> f32 {
    match shape {
        Shape::Soft => input.tanh(),
        Shape::Hard => input.clamp(-1.0, 1.0),
        Shape::Fold => {
            let folded = (input * 0.25 + 0.25).rem_euclid(1.0) - 0.5;
            1.0 - 4.0 * folded.abs()
        }
        Shape::Tube => {
            if input >= 0.0 {
                input / (1.0 + input)
            } else {
                input / (1.0 - input)
            }
        }
    }
}

impl Processor for Distortion {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        copy_input(inputs, output)?;
        let channels = output.channels().min(MAX_CHANNELS);
        let drive = db_to_gain(self.drive_db);
        let output_gain = db_to_gain(self.output_db);
        for frame in 0..output.frames() {
            for channel in 0..channels {
                let dry = output.channel(channel)[frame];
                let driven = (dry + self.feedback_state[channel] * self.feedback) * drive;
                let shaped = shape_sample(self.shape, driven);
                self.tone_state[channel] +=
                    (shaped - self.tone_state[channel]) * self.tone_coefficient;
                self.feedback_state[channel] = self.tone_state[channel];
                let wet = self.tone_state[channel] * output_gain;
                output.channel_mut(channel)[frame] = dry * (1.0 - self.mix) + wet * self.mix;
            }
        }
        Ok(())
    }

    fn name(&self) -> &str {
        "distortion"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(distortion: &mut Distortion, input: &mut AudioBlock) -> AudioBlock {
        let mut output = AudioBlock::new(input.channels(), input.frames()).unwrap();
        let inputs = [&*input];
        distortion
            .process(
                &BlockContext::new(48_000, input.frames(), 0),
                Inputs::direct(&inputs),
                &mut output,
            )
            .unwrap();
        output
    }

    #[test]
    fn every_shape_is_bounded_and_odd_symmetric() {
        for shape in [Shape::Soft, Shape::Hard, Shape::Fold, Shape::Tube] {
            for value in [-4.0, -1.0, -0.25, 0.0, 0.25, 1.0, 4.0] {
                let output = shape_sample(shape, value);
                assert!(output.is_finite());
                assert!((-1.0..=1.0).contains(&output));
            }
            if shape != Shape::Tube {
                assert!((shape_sample(shape, 0.0)).abs() < 1e-6);
                assert!((shape_sample(shape, -0.5) + shape_sample(shape, 0.5)).abs() < 1e-5);
            }
        }
        assert!(shape_sample(Shape::Tube, 0.5) > 0.0);
        assert!(shape_sample(Shape::Tube, -0.5) < 0.0);
    }

    #[test]
    fn a_dry_mix_returns_the_input() {
        let mut distortion = Distortion::new(48_000).unwrap();
        distortion.set_mix(0.0).unwrap();
        let mut input = AudioBlock::new(2, 64).unwrap();
        input.channel_mut(0).fill(0.25);
        input.channel_mut(1).fill(-0.25);
        let output = run(&mut distortion, &mut input);
        assert_eq!(output.channel(0), &[0.25; 64]);
        assert_eq!(output.channel(1), &[-0.25; 64]);
    }

    #[test]
    fn hard_clip_never_crosses_the_output_gain() {
        let mut distortion = Distortion::new(48_000).unwrap();
        distortion.set_shape(Shape::Hard);
        distortion.set_drive_db(48.0).unwrap();
        distortion.set_output_db(0.0).unwrap();
        distortion.set_tone_hz(20_000.0).unwrap();
        let mut input = AudioBlock::new(1, 1_000).unwrap();
        for (index, sample) in input.channel_mut(0).iter_mut().enumerate() {
            *sample = (index as f32 / 20.0).sin() * 8.0;
        }
        let output = run(&mut distortion, &mut input);
        assert!(output
            .channel(0)
            .iter()
            .all(|sample| sample.abs() <= 1.0 + 1e-5));
    }

    #[test]
    fn more_drive_raises_the_output_energy() {
        let mut input = AudioBlock::new(1, 24_000).unwrap();
        for (index, sample) in input.channel_mut(0).iter_mut().enumerate() {
            *sample = (TAU * 220.0 * index as f32 / 48_000.0).sin() * 0.1;
        }
        let mut low = Distortion::new(48_000).unwrap();
        low.set_drive_db(0.0).unwrap();
        low.set_output_db(0.0).unwrap();
        let mut high = Distortion::new(48_000).unwrap();
        high.set_drive_db(36.0).unwrap();
        high.set_output_db(0.0).unwrap();
        let low_output = run(&mut low, &mut input.clone());
        let high_output = run(&mut high, &mut input);
        let energy = |samples: &[f32]| samples.iter().map(|sample| sample * sample).sum::<f32>();
        assert!(energy(high_output.channel(0)) > energy(low_output.channel(0)) * 4.0);
    }

    #[test]
    fn bad_values_are_rejected() {
        let mut distortion = Distortion::new(48_000).unwrap();
        assert!(distortion.set_drive_db(60.0).is_err());
        assert!(distortion.set_feedback(1.0).is_err());
        assert!(distortion.set_tone_hz(100.0).is_err());
    }
}
