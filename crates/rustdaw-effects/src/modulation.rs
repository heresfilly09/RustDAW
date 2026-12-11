//! Chorus, flanger and phaser.
//!
//! The reference names the controls `Chorus speed`, `Chorus depth`,
//! `Chorus delay`, `Chorus feedback`, `Chorus blur` and `Chorus color`, and
//! `Phaser Freq`, `Phaser Mix`, `Phaser mask`, `Phaser offset`,
//! `Phaser shape` and `Phaser width`. The plugin bodies are not in the engine
//! module; the DSP here is candidate. See
//! `docs/re-notes/09-built-in-effects.md` section 8.

use core::f32::consts::TAU;

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::common::{check_rate, check_value, copy_input, DelayLine};
use crate::{EffectError, MAX_CHANNELS};

/// Highest modulation rate in Hz.
pub const MAX_RATE_HZ: f32 = 10.0;

/// Lowest modulation rate in Hz.
pub const MIN_RATE_HZ: f32 = 0.05;

/// A stereo chorus.
pub struct Chorus {
    sample_rate: u32,
    rate_hz: f32,
    depth: f32,
    delay_ms: f32,
    feedback: f32,
    mix: f32,
    tone_hz: f32,
    phases: [f32; MAX_CHANNELS],
    lines: [DelayLine; MAX_CHANNELS],
    tone_state: [f32; MAX_CHANNELS],
    tone_coefficient: f32,
}

impl Chorus {
    /// Build a light chorus.
    pub fn new(sample_rate: u32) -> Result<Self, EffectError> {
        check_rate(sample_rate)?;
        Ok(Self {
            sample_rate,
            rate_hz: 0.8,
            depth: 0.5,
            delay_ms: 20.0,
            feedback: 0.0,
            mix: 0.4,
            tone_hz: 12_000.0,
            phases: [0.0; MAX_CHANNELS],
            lines: core::array::from_fn(|_| DelayLine::new(sample_rate as usize / 10)),
            tone_state: [0.0; MAX_CHANNELS],
            tone_coefficient: tone_coefficient(12_000.0, sample_rate),
        })
    }

    /// LFO rate in Hz, `0.05..=10`.
    pub fn set_rate(&mut self, rate_hz: f32) -> Result<(), EffectError> {
        check_value("rate_hz", rate_hz, MIN_RATE_HZ, MAX_RATE_HZ)?;
        self.rate_hz = rate_hz;
        Ok(())
    }

    /// Modulation depth, `0.0..=1.0`.
    pub fn set_depth(&mut self, depth: f32) -> Result<(), EffectError> {
        check_value("depth", depth, 0.0, 1.0)?;
        self.depth = depth;
        Ok(())
    }

    /// Base delay in milliseconds, `5..=40`.
    pub fn set_delay_ms(&mut self, delay_ms: f32) -> Result<(), EffectError> {
        check_value("delay_ms", delay_ms, 5.0, 40.0)?;
        self.delay_ms = delay_ms;
        Ok(())
    }

    /// Feedback, `0.0..=0.9`.
    pub fn set_feedback(&mut self, feedback: f32) -> Result<(), EffectError> {
        check_value("feedback", feedback, 0.0, 0.9)?;
        self.feedback = feedback;
        Ok(())
    }

    /// Dry/wet mix, `0.0..=1.0`.
    pub fn set_mix(&mut self, mix: f32) -> Result<(), EffectError> {
        check_value("mix", mix, 0.0, 1.0)?;
        self.mix = mix;
        Ok(())
    }

    /// Tone control in Hz, `200..=20000`. The recovered "color" control.
    pub fn set_tone_hz(&mut self, tone_hz: f32) -> Result<(), EffectError> {
        check_value("tone_hz", tone_hz, 200.0, 20_000.0)?;
        self.tone_hz = tone_hz;
        self.tone_coefficient = tone_coefficient(tone_hz, self.sample_rate);
        Ok(())
    }

    /// Clear the delay lines, phases and tone states.
    pub fn reset(&mut self) {
        for line in &mut self.lines {
            line.reset();
        }
        self.phases = [0.0; MAX_CHANNELS];
        self.tone_state = [0.0; MAX_CHANNELS];
    }
}

fn tone_coefficient(tone_hz: f32, sample_rate: u32) -> f32 {
    1.0 - (-TAU * tone_hz.min(sample_rate as f32 * 0.45) / sample_rate as f32).exp()
}

impl Processor for Chorus {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        copy_input(inputs, output)?;
        let channels = output.channels().min(MAX_CHANNELS);
        let base = self.delay_ms * 0.001 * self.sample_rate as f32;
        for frame in 0..output.frames() {
            for channel in 0..channels {
                let dry = output.channel(channel)[frame];
                let phase = self.phases[channel] + channel as f32 * 0.25;
                let lfo = (TAU * phase).sin();
                let delay = (base * (1.0 + self.depth * 0.5 * lfo) - 1.0).max(0.0);
                let delayed = self.lines[channel].read(delay);
                self.lines[channel].write(dry + delayed * self.feedback);
                self.tone_state[channel] +=
                    (delayed - self.tone_state[channel]) * self.tone_coefficient;
                self.phases[channel] =
                    (self.phases[channel] + self.rate_hz / self.sample_rate as f32).fract();
                output.channel_mut(channel)[frame] =
                    dry * (1.0 - self.mix) + self.tone_state[channel] * self.mix;
            }
        }
        Ok(())
    }

    fn name(&self) -> &str {
        "chorus"
    }
}

/// A stereo flanger.
pub struct Flanger {
    sample_rate: u32,
    rate_hz: f32,
    depth: f32,
    delay_ms: f32,
    feedback: f32,
    mix: f32,
    phases: [f32; MAX_CHANNELS],
    lines: [DelayLine; MAX_CHANNELS],
}

impl Flanger {
    /// Build a light flanger.
    pub fn new(sample_rate: u32) -> Result<Self, EffectError> {
        check_rate(sample_rate)?;
        Ok(Self {
            sample_rate,
            rate_hz: 0.25,
            depth: 0.7,
            delay_ms: 2.0,
            feedback: 0.5,
            mix: 0.5,
            phases: [0.0; MAX_CHANNELS],
            lines: core::array::from_fn(|_| DelayLine::new(sample_rate as usize / 50)),
        })
    }

    /// LFO rate in Hz, `0.05..=10`.
    pub fn set_rate(&mut self, rate_hz: f32) -> Result<(), EffectError> {
        check_value("rate_hz", rate_hz, MIN_RATE_HZ, MAX_RATE_HZ)?;
        self.rate_hz = rate_hz;
        Ok(())
    }

    /// Modulation depth, `0.0..=1.0`.
    pub fn set_depth(&mut self, depth: f32) -> Result<(), EffectError> {
        check_value("depth", depth, 0.0, 1.0)?;
        self.depth = depth;
        Ok(())
    }

    /// Base delay in milliseconds, `0.5..=10`.
    pub fn set_delay_ms(&mut self, delay_ms: f32) -> Result<(), EffectError> {
        check_value("delay_ms", delay_ms, 0.5, 10.0)?;
        self.delay_ms = delay_ms;
        Ok(())
    }

    /// Feedback, `-0.95..=0.95`.
    pub fn set_feedback(&mut self, feedback: f32) -> Result<(), EffectError> {
        check_value("feedback", feedback, -0.95, 0.95)?;
        self.feedback = feedback;
        Ok(())
    }

    /// Dry/wet mix, `0.0..=1.0`.
    pub fn set_mix(&mut self, mix: f32) -> Result<(), EffectError> {
        check_value("mix", mix, 0.0, 1.0)?;
        self.mix = mix;
        Ok(())
    }

    /// Clear the delay lines and phases.
    pub fn reset(&mut self) {
        for line in &mut self.lines {
            line.reset();
        }
        self.phases = [0.0; MAX_CHANNELS];
    }
}

impl Processor for Flanger {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        copy_input(inputs, output)?;
        let channels = output.channels().min(MAX_CHANNELS);
        let base = self.delay_ms * 0.001 * self.sample_rate as f32;
        for frame in 0..output.frames() {
            for channel in 0..channels {
                let dry = output.channel(channel)[frame];
                let phase = self.phases[channel] + channel as f32 * 0.25;
                let lfo = (TAU * phase).sin();
                let delay = (base * (1.0 + self.depth * 0.9 * lfo) - 1.0).max(0.0);
                let delayed = self.lines[channel].read(delay);
                self.lines[channel].write(dry + delayed * self.feedback);
                self.phases[channel] =
                    (self.phases[channel] + self.rate_hz / self.sample_rate as f32).fract();
                output.channel_mut(channel)[frame] = dry * (1.0 - self.mix) + delayed * self.mix;
            }
        }
        Ok(())
    }

    fn name(&self) -> &str {
        "flanger"
    }
}

/// First-order allpass used by the phaser.
#[derive(Clone, Copy, Default)]
struct AllpassStage {
    state: f32,
}

impl AllpassStage {
    fn process(&mut self, input: f32, coefficient: f32) -> f32 {
        let output = -coefficient * input + self.state;
        self.state = input + coefficient * output;
        output
    }
}

/// Longest phaser allpass chain.
pub const MAX_PHASER_STAGES: usize = 12;

/// A phaser with up to twelve allpass stages.
pub struct Phaser {
    sample_rate: u32,
    rate_hz: f32,
    depth: f32,
    feedback: f32,
    centre_hz: f32,
    stages: usize,
    mix: f32,
    phase: f32,
    allpasses: [[AllpassStage; MAX_PHASER_STAGES]; MAX_CHANNELS],
    feedback_state: [f32; MAX_CHANNELS],
}

impl Phaser {
    /// Build a six-stage phaser.
    pub fn new(sample_rate: u32) -> Result<Self, EffectError> {
        check_rate(sample_rate)?;
        Ok(Self {
            sample_rate,
            rate_hz: 0.4,
            depth: 0.7,
            feedback: 0.3,
            centre_hz: 1_000.0,
            stages: 6,
            mix: 0.5,
            phase: 0.0,
            allpasses: [[AllpassStage::default(); MAX_PHASER_STAGES]; MAX_CHANNELS],
            feedback_state: [0.0; MAX_CHANNELS],
        })
    }

    /// LFO rate in Hz, `0.05..=10`.
    pub fn set_rate(&mut self, rate_hz: f32) -> Result<(), EffectError> {
        check_value("rate_hz", rate_hz, MIN_RATE_HZ, MAX_RATE_HZ)?;
        self.rate_hz = rate_hz;
        Ok(())
    }

    /// Modulation depth, `0.0..=1.0`.
    pub fn set_depth(&mut self, depth: f32) -> Result<(), EffectError> {
        check_value("depth", depth, 0.0, 1.0)?;
        self.depth = depth;
        Ok(())
    }

    /// Feedback, `-0.95..=0.95`.
    pub fn set_feedback(&mut self, feedback: f32) -> Result<(), EffectError> {
        check_value("feedback", feedback, -0.95, 0.95)?;
        self.feedback = feedback;
        Ok(())
    }

    /// Centre frequency in Hz, `100..=8000`.
    pub fn set_centre_hz(&mut self, centre_hz: f32) -> Result<(), EffectError> {
        check_value("centre_hz", centre_hz, 100.0, 8_000.0)?;
        self.centre_hz = centre_hz;
        Ok(())
    }

    /// Allpass stage count, even, `2..=12`.
    pub fn set_stages(&mut self, stages: usize) -> Result<(), EffectError> {
        if !(2..=MAX_PHASER_STAGES).contains(&stages) || !stages.is_multiple_of(2) {
            return Err(EffectError::InvalidIndex(stages));
        }
        self.stages = stages;
        Ok(())
    }

    /// Dry/wet mix, `0.0..=1.0`.
    pub fn set_mix(&mut self, mix: f32) -> Result<(), EffectError> {
        check_value("mix", mix, 0.0, 1.0)?;
        self.mix = mix;
        Ok(())
    }

    /// Clear the allpass states and the LFO.
    pub fn reset(&mut self) {
        self.allpasses = [[AllpassStage::default(); MAX_PHASER_STAGES]; MAX_CHANNELS];
        self.feedback_state = [0.0; MAX_CHANNELS];
        self.phase = 0.0;
    }
}

impl Processor for Phaser {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        copy_input(inputs, output)?;
        let channels = output.channels().min(MAX_CHANNELS);
        for frame in 0..output.frames() {
            let lfo = (TAU * self.phase).sin();
            let sweep = 2.0_f32.powf(self.depth * 2.0 * lfo);
            let frequency = (self.centre_hz * sweep).clamp(20.0, self.sample_rate as f32 * 0.45);
            let tangent = (core::f32::consts::PI * frequency / self.sample_rate as f32).tan();
            let coefficient = (tangent - 1.0) / (tangent + 1.0);
            for channel in 0..channels {
                let dry = output.channel(channel)[frame];
                let mut value = dry + self.feedback_state[channel] * self.feedback;
                for stage in self.allpasses[channel][..self.stages].iter_mut() {
                    value = stage.process(value, coefficient);
                }
                self.feedback_state[channel] = value;
                output.channel_mut(channel)[frame] = dry * (1.0 - self.mix) + value * self.mix;
            }
            self.phase = (self.phase + self.rate_hz / self.sample_rate as f32).fract();
        }
        Ok(())
    }

    fn name(&self) -> &str {
        "phaser"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run<P: Processor>(effect: &mut P, input: &mut AudioBlock) -> AudioBlock {
        let mut output = AudioBlock::new(input.channels(), input.frames()).unwrap();
        let inputs = [&*input];
        effect
            .process(
                &BlockContext::new(48_000, input.frames(), 0),
                Inputs::direct(&inputs),
                &mut output,
            )
            .unwrap();
        output
    }

    fn tone(frequency: f32, frames: usize) -> AudioBlock {
        let mut block = AudioBlock::new(2, frames).unwrap();
        for (index, sample) in block.channel_mut(0).iter_mut().enumerate() {
            *sample = (core::f32::consts::TAU * frequency * index as f32 / 48_000.0).sin() * 0.25;
        }
        let left = block.channel(0).to_vec();
        block.channel_mut(1).copy_from_slice(&left);
        block
    }

    #[test]
    fn a_dry_chorus_returns_the_input() {
        let mut chorus = Chorus::new(48_000).unwrap();
        chorus.set_mix(0.0).unwrap();
        let mut input = tone(440.0, 512);
        let output = run(&mut chorus, &mut input);
        assert_eq!(output.channel(0), input.channel(0));
    }

    #[test]
    fn a_wet_chorus_modulates_and_stays_finite() {
        let mut chorus = Chorus::new(48_000).unwrap();
        chorus.set_mix(1.0).unwrap();
        chorus.set_depth(0.8).unwrap();
        chorus.set_rate(2.0).unwrap();
        let mut input = tone(1_000.0, 24_000);
        let output = run(&mut chorus, &mut input);
        assert!(output.channel(0).iter().all(|sample| sample.is_finite()));
        let difference: f32 = output
            .channel(0)
            .iter()
            .zip(input.channel(0))
            .map(|(wet, dry)| (wet - dry).abs())
            .sum();
        assert!(difference > 10.0);
    }

    #[test]
    fn a_flanger_comb_has_a_delayed_component() {
        let mut flanger = Flanger::new(48_000).unwrap();
        flanger.set_mix(1.0).unwrap();
        flanger.set_feedback(0.0).unwrap();
        flanger.set_depth(0.0).unwrap();
        flanger.set_delay_ms(2.0).unwrap();
        let mut input = AudioBlock::new(1, 512).unwrap();
        input.channel_mut(0)[0] = 1.0;
        let output = run(&mut flanger, &mut input);
        assert!(output.channel(0)[96] > 0.5);
        assert_eq!(output.channel(0)[0], 0.0);
    }

    #[test]
    fn a_phaser_changes_the_mix_and_stays_finite() {
        let mut phaser = Phaser::new(48_000).unwrap();
        phaser.set_mix(1.0).unwrap();
        phaser.set_stages(12).unwrap();
        phaser.set_feedback(0.5).unwrap();
        let mut input = tone(800.0, 24_000);
        let output = run(&mut phaser, &mut input);
        assert!(output.channel(0).iter().all(|sample| sample.is_finite()));
        assert!(output.channel(0).iter().any(|sample| sample.abs() > 1e-4));
    }

    #[test]
    fn bad_values_are_rejected() {
        let mut chorus = Chorus::new(48_000).unwrap();
        assert!(chorus.set_rate(0.0).is_err());
        assert!(chorus.set_delay_ms(2.0).is_err());
        let mut phaser = Phaser::new(48_000).unwrap();
        assert!(phaser.set_stages(3).is_err());
        assert!(phaser.set_stages(14).is_err());
        let mut flanger = Flanger::new(48_000).unwrap();
        assert!(flanger.set_feedback(1.5).is_err());
    }
}
