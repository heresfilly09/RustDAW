//! The master bus: sum every input, apply output gain, then limit.
//!
//! The reference mixer is `TAudioMixer` (64 B, 7 slots, class ref `0x155978`)
//! behind `TMixerIntf` and `TMixerImplementation`. The master path ends in the
//! lookahead limiter: the `DSP_Lookahead` class and the `0.2 dB limiter safety`
//! literal (`0x01063581`) are documented in `09-built-in-effects.md` section 7.
//! This module wraps the existing [`Limiter`] and does not duplicate it.
//!
//! `render` clears the master output, adds every input with the output gain,
//! then runs the limiter when it is enabled. The master owns one fixed block
//! and one limiter delay line set, so the render path does not allocate.

use rustdaw_effects::{Limiter, MAX_CHANNELS};
use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

/// A master-bus error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MasterError {
    /// The output gain is not finite or outside `0.0..=4.0`.
    InvalidGain(u32),
    /// No input block was supplied.
    NoInput,
    /// A block shape does not match the master.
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
    /// The master has more channels than the limiter processes.
    TooManyChannels(usize),
    /// The limiter could not be built for this sample rate.
    Limiter(String),
    /// A block operation failed.
    Block(EngineError),
}

impl core::fmt::Display for MasterError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidGain(bits) => write!(f, "invalid master gain {}", f32::from_bits(*bits)),
            Self::NoInput => write!(f, "master needs at least one input"),
            Self::Shape {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            } => write!(
                f,
                "master shape {actual_channels}x{actual_frames} does not match {expected_channels}x{expected_frames}"
            ),
            Self::TooManyChannels(channels) => {
                write!(f, "master has {channels} channels; the limiter handles {MAX_CHANNELS}")
            }
            Self::Limiter(error) => write!(f, "master limiter error: {error}"),
            Self::Block(error) => write!(f, "master block error: {error}"),
        }
    }
}

impl std::error::Error for MasterError {}

impl From<EngineError> for MasterError {
    fn from(error: EngineError) -> Self {
        Self::Block(error)
    }
}

/// The master output bus.
pub struct MasterBus {
    channels: usize,
    frames: usize,
    gain: f32,
    limiter_enabled: bool,
    limiter: Limiter,
    stage: AudioBlock,
}

impl MasterBus {
    /// Build a master bus with unity output gain and the limiter enabled.
    pub fn new(sample_rate: u32, channels: usize, frames: usize) -> Result<Self, MasterError> {
        if channels == 0 || channels > MAX_CHANNELS {
            return Err(MasterError::TooManyChannels(channels));
        }
        let limiter =
            Limiter::new(sample_rate).map_err(|error| MasterError::Limiter(error.to_string()))?;
        Ok(Self {
            channels,
            frames,
            gain: 1.0,
            limiter_enabled: true,
            limiter,
            stage: AudioBlock::new(channels, frames)?,
        })
    }

    /// Block shape.
    pub const fn shape(&self) -> (usize, usize) {
        (self.channels, self.frames)
    }

    /// Linear output gain.
    pub const fn gain(&self) -> f32 {
        self.gain
    }

    /// Output gain in dB.
    pub fn gain_db(&self) -> f32 {
        if self.gain <= 0.0 {
            -96.0
        } else {
            20.0 * self.gain.log10()
        }
    }

    /// Set the output gain, `0.0..=4.0`.
    pub fn set_gain(&mut self, gain: f32) -> Result<(), MasterError> {
        if !gain.is_finite() || !(0.0..=4.0).contains(&gain) {
            return Err(MasterError::InvalidGain(gain.to_bits()));
        }
        self.gain = gain;
        Ok(())
    }

    /// True when the limiter is enabled.
    pub const fn limiter_enabled(&self) -> bool {
        self.limiter_enabled
    }

    /// Enable or bypass the limiter. Bypass removes its latency.
    pub fn set_limiter_enabled(&mut self, enabled: bool) {
        self.limiter_enabled = enabled;
    }

    /// The limiter, for threshold and release changes.
    pub const fn limiter(&self) -> &Limiter {
        &self.limiter
    }

    /// The limiter, for parameter changes.
    pub fn limiter_mut(&mut self) -> &mut Limiter {
        &mut self.limiter
    }

    /// Gain reduction in dB, a negative number.
    pub fn limiter_gain_reduction_db(&self) -> f32 {
        self.limiter.gain_reduction_db()
    }

    /// Clear the limiter detector and delay lines.
    pub fn reset(&mut self) {
        self.limiter.reset();
    }

    /// Delay the master path adds.
    pub fn latency(&self) -> u32 {
        if self.limiter_enabled {
            self.limiter.latency()
        } else {
            0
        }
    }

    /// Sum every input into the master output.
    ///
    /// The output is cleared only after every shape check passes.
    pub fn render(
        &mut self,
        context: &BlockContext,
        inputs: &[&AudioBlock],
        output: &mut AudioBlock,
    ) -> Result<(), MasterError> {
        if inputs.is_empty() {
            return Err(MasterError::NoInput);
        }
        if context.frames != self.frames {
            return Err(MasterError::Shape {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: self.channels,
                actual_frames: context.frames,
            });
        }
        if output.channels() != self.channels || output.frames() != self.frames {
            return Err(MasterError::Shape {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: output.channels(),
                actual_frames: output.frames(),
            });
        }
        for input in inputs {
            if input.channels() != self.channels || input.frames() != self.frames {
                return Err(MasterError::Shape {
                    expected_channels: self.channels,
                    expected_frames: self.frames,
                    actual_channels: input.channels(),
                    actual_frames: input.frames(),
                });
            }
        }
        self.stage.clear();
        for input in inputs {
            self.stage.add_scaled(input, self.gain)?;
        }
        if self.limiter_enabled {
            let source = [&self.stage];
            self.limiter
                .process(context, Inputs::direct(&source), output)?;
        } else {
            output.copy_from(&self.stage)?;
        }
        Ok(())
    }
}

impl Processor for MasterBus {
    fn process(
        &mut self,
        context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        if inputs.len() != 1 {
            return Err(EngineError::InputCount {
                expected: 1,
                actual: inputs.len(),
            });
        }
        let source = &inputs[0];
        let references = [source];
        self.render(context, &references, output)
            .map_err(|error| match error {
                MasterError::Block(error) => error,
                other => EngineError::Worker(other.to_string()),
            })
    }

    fn latency(&self) -> u32 {
        MasterBus::latency(self)
    }

    fn name(&self) -> &str {
        "master bus"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustdaw_effects::{EffectError, LimiterParams};

    const RATE: u32 = 48_000;
    const FRAMES: usize = 256;

    fn context() -> BlockContext {
        BlockContext::new(RATE, FRAMES, 0)
    }

    fn block(value: f32) -> AudioBlock {
        AudioBlock::filled(2, FRAMES, value).unwrap()
    }

    #[test]
    fn every_input_sums_before_the_output_gain() {
        let mut master = MasterBus::new(RATE, 2, FRAMES).unwrap();
        master.set_limiter_enabled(false);
        master.set_gain(0.5).unwrap();
        let left = block(1.0);
        let right = block(0.25);
        let mut output = AudioBlock::new(2, FRAMES).unwrap();
        master
            .render(&context(), &[&left, &right], &mut output)
            .unwrap();
        assert_eq!(output.channel(0), &[0.625; FRAMES]);
        assert_eq!(master.latency(), 0);
        assert_eq!(master.gain_db(), 20.0 * 0.5f32.log10());
    }

    #[test]
    fn the_enabled_limiter_caps_a_loud_sum() {
        let mut master = MasterBus::new(RATE, 2, FRAMES).unwrap();
        let loud = block(2.0);
        let params = LimiterParams {
            threshold_db: -1.0,
            ceiling_db: -1.0,
            release_ms: 50.0,
            lookahead_ms: 2.0,
        };
        master.limiter_mut().set_params(params).unwrap();
        let mut output = AudioBlock::new(2, FRAMES).unwrap();
        master.render(&context(), &[&loud], &mut output).unwrap();
        let ceiling = 10.0_f32.powf(-1.0 / 20.0);
        assert_eq!(master.latency(), 96);
        assert!(output
            .channel(0)
            .iter()
            .all(|sample| sample.abs() <= ceiling + 1e-4));
    }

    #[test]
    fn bypass_and_reset_restore_the_master() {
        let mut master = MasterBus::new(RATE, 2, FRAMES).unwrap();
        let source = block(0.5);
        let mut output = AudioBlock::new(2, FRAMES).unwrap();
        master.render(&context(), &[&source], &mut output).unwrap();
        master.reset();
        master.set_limiter_enabled(false);
        master.render(&context(), &[&source], &mut output).unwrap();
        assert_eq!(output.channel(0), &[0.5; FRAMES]);
        assert!(matches!(
            master.render(&context(), &[], &mut output),
            Err(MasterError::NoInput)
        ));
        assert_eq!(master.limiter().params().ceiling_db, -0.2);
        let bad = LimiterParams {
            ceiling_db: 3.0,
            ..LimiterParams::default()
        };
        assert_eq!(
            master.limiter_mut().set_params(bad),
            Err(EffectError::InvalidValue {
                field: "ceiling_db",
                value: 3.0
            })
        );
    }

    #[test]
    fn shapes_are_checked_before_the_output_is_cleared() {
        let mut master = MasterBus::new(RATE, 2, FRAMES).unwrap();
        let mut output = AudioBlock::filled(2, FRAMES, 7.0).unwrap();
        let wrong = AudioBlock::new(1, FRAMES).unwrap();
        assert!(matches!(
            master.render(&context(), &[&wrong], &mut output),
            Err(MasterError::Shape { .. })
        ));
        assert_eq!(output.channel(0)[0], 7.0);
        assert!(master.set_gain(-1.0).is_err());
        assert!(master.set_gain(f32::NAN).is_err());
        assert_eq!(
            MasterBus::new(RATE, MAX_CHANNELS + 1, FRAMES).err(),
            Some(MasterError::TooManyChannels(MAX_CHANNELS + 1))
        );
        assert!(MasterBus::new(RATE, 0, FRAMES).is_err());
    }
}
