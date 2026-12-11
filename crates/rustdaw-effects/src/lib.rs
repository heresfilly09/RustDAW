#![forbid(unsafe_code)]
//! Built-in effects from `reference-engine.dll`.
//!
//! The reference keeps the mixer strip EQ (`MEEQTool`, three level/frequency/
//! bandwidth bands), the shared delay and reverb lines (`DSP_Delay`,
//! `DSP_Reverb`), the lookahead peak detector (`DSP_Lookahead`) and the FFT
//! banks (`DSP_FFT`) in the engine. The effect plugin bodies are separate
//! modules that are not part of the reference tree.
//!
//! This crate keeps each effect behind the engine `Processor` boundary, so an
//! effect can sit in a lane chain or a graph:
//!
//! - `eq`: three-band parametric strip EQ.
//! - `compressor`: feed-forward soft-knee compressor.
//! - `reverb`: damped comb/allpass algorithmic reverb.
//! - `delay`: stereo delay with tempo sync and ping-pong.
//! - `limiter`: lookahead brickwall limiter.
//! - `modulation`: chorus, flanger and phaser.
//! - `distortion`: soft, hard, fold and tube saturation.
//! - `convolution`: uniform partitioned convolution reverb.
//!
//! The crate is safe: it has no FFI and no raw pointer. The render calls do
//! not allocate; buffers are sized at construction and on parameter changes.
//! See `docs/re-notes/09-built-in-effects.md`.

pub mod common;
pub mod compressor;
pub mod convolution;
pub mod delay;
pub mod distortion;
pub mod eq;
pub mod limiter;
pub mod modulation;
pub mod reverb;

pub use common::{db_to_gain, gain_to_db, Biquad, DelayLine, LookaheadPeak};
pub use compressor::{Compressor, CompressorParams};
pub use convolution::ConvolutionReverb;
pub use delay::{Delay, DelayDivision};
pub use distortion::{Distortion, Shape};
pub use eq::{EqBand, ParametricEq, EQ_BANDS};
pub use limiter::{Limiter, LimiterParams};
pub use modulation::{Chorus, Flanger, Phaser};
pub use reverb::Reverb;

use core::fmt;

/// Channel count that every effect keeps fixed state for. Extra channels pass
/// through unchanged, so a multichannel bus never loses a sample.
pub const MAX_CHANNELS: usize = 8;

/// Lowest accepted sample rate.
pub const MIN_SAMPLE_RATE: u32 = 8_000;

/// Highest accepted sample rate.
pub const MAX_SAMPLE_RATE: u32 = 384_000;

/// An effect error. It names the rejected value.
#[derive(Clone, Debug, PartialEq)]
pub enum EffectError {
    /// A sample rate is outside `8000..=384000`.
    InvalidSampleRate(u32),
    /// A parameter is outside its range or is not finite.
    InvalidValue {
        /// Parameter name.
        field: &'static str,
        /// Rejected value.
        value: f32,
    },
    /// A band or stage index is outside its array.
    InvalidIndex(usize),
    /// An impulse response has no frames.
    EmptyImpulse,
    /// An impulse response is longer than the effect accepts.
    ImpulseTooLong {
        /// Requested frames.
        frames: usize,
        /// Largest accepted frame count.
        limit: usize,
    },
    /// A stereo impulse response is missing a channel.
    ImpulseChannels(usize),
}

impl fmt::Display for EffectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSampleRate(rate) => write!(f, "invalid sample rate {rate}"),
            Self::InvalidValue { field, value } => write!(f, "invalid {field} value {value}"),
            Self::InvalidIndex(index) => write!(f, "invalid effect index {index}"),
            Self::EmptyImpulse => f.write_str("impulse response has no frames"),
            Self::ImpulseTooLong { frames, limit } => {
                write!(f, "impulse response has {frames} frames, limit {limit}")
            }
            Self::ImpulseChannels(channels) => {
                write!(f, "stereo impulse response has {channels} channels")
            }
        }
    }
}

impl std::error::Error for EffectError {}

#[cfg(test)]
mod tests {
    use super::*;
    use rustdaw_engine::graph::{BlockContext, Constant};
    use rustdaw_engine::{AudioBlock, Lane};

    #[test]
    fn effects_run_in_a_lane_chain() {
        let mut lane = Lane::new("fx", 2, 64).unwrap();
        lane.add(Constant::new(2.0)).unwrap();
        lane.add(ParametricEq::new(48_000).unwrap()).unwrap();
        let limiter = Limiter::new(48_000).unwrap();
        lane.add(limiter).unwrap();
        let mut output = AudioBlock::new(2, 64).unwrap();
        for block in 0..200 {
            lane.render(&BlockContext::new(48_000, 64, block * 64), &mut output)
                .unwrap();
        }
        let ceiling = db_to_gain(-0.2);
        for channel in 0..2 {
            assert!(output
                .channel(channel)
                .iter()
                .all(|sample| sample.abs() <= ceiling + 1e-4));
            assert!(output
                .channel(channel)
                .iter()
                .all(|sample| sample.is_finite()));
        }
    }
}
