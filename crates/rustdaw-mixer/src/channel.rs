//! One mixer channel strip: inserts, gain, balance pan, mute and solo.
//!
//! The reference channel class is `TChannel` (1944 B, 54 slots, unit
//! `Channels`); `TPublicChannel` is 2216 B and the channel sample is at
//! `+0x330`. The strip properties are named in the recovered field literals
//! `volume`, `pan`, `mute` and `solo`. The exact field offsets are not read, so
//! this module keeps the behaviour in safe Rust and does not claim a memory
//! image. See `docs/re-notes/05-mixer-voices.md` section 8.

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::inserts::{InsertChain, InsertError};

/// Lowest accepted fader value in dB.
pub const MIN_GAIN_DB: f32 = -96.0;
/// Highest accepted fader value in dB.
pub const MAX_GAIN_DB: f32 = 12.0;

/// A channel-strip error.
#[derive(Debug, Clone, PartialEq)]
pub enum ChannelError {
    /// A gain, pan or shape value is invalid.
    InvalidValue {
        /// Name of the rejected setting.
        field: &'static str,
        /// Rejected value.
        value: f32,
    },
    /// The insert chain failed to build or process.
    Insert(InsertError),
    /// The audio block failed.
    Block(EngineError),
}

impl core::fmt::Display for ChannelError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidValue { field, value } => write!(f, "invalid {field} value {value}"),
            Self::Insert(error) => write!(f, "channel insert error: {error}"),
            Self::Block(error) => write!(f, "channel block error: {error}"),
        }
    }
}

impl std::error::Error for ChannelError {}

impl From<InsertError> for ChannelError {
    fn from(error: InsertError) -> Self {
        Self::Insert(error)
    }
}

impl From<EngineError> for ChannelError {
    fn from(error: EngineError) -> Self {
        Self::Block(error)
    }
}

/// One channel strip in the mixer.
///
/// `any_solo` belongs to the mixer, not the channel. The mixer sets it from the
/// OR of every strip's solo flag before rendering. A muted strip is silent; a
/// non-soloed strip is also silent while any other strip is soloed.
pub struct ChannelStrip {
    name: String,
    channels: usize,
    frames: usize,
    gain: f32,
    pan: f32,
    mute: bool,
    solo: bool,
    any_solo: bool,
    inserts: InsertChain,
    stage: AudioBlock,
}

impl ChannelStrip {
    /// Build a strip with unity gain, center pan and no inserts.
    pub fn new(
        name: impl Into<String>,
        channels: usize,
        frames: usize,
    ) -> Result<Self, ChannelError> {
        Ok(Self {
            name: name.into(),
            channels,
            frames,
            gain: 1.0,
            pan: 0.0,
            mute: false,
            solo: false,
            any_solo: false,
            inserts: InsertChain::new("channel inserts", channels, frames)?,
            stage: AudioBlock::new(channels, frames)?,
        })
    }

    /// Build a strip with an existing insert chain. The chain must match the
    /// strip block shape.
    pub fn new_with_inserts(
        name: impl Into<String>,
        channels: usize,
        frames: usize,
        inserts: InsertChain,
    ) -> Result<Self, ChannelError> {
        if inserts.channels() != channels || inserts.frames() != frames {
            return Err(ChannelError::InvalidValue {
                field: "insert shape",
                value: 0.0,
            });
        }
        Ok(Self {
            name: name.into(),
            channels,
            frames,
            gain: 1.0,
            pan: 0.0,
            mute: false,
            solo: false,
            any_solo: false,
            inserts,
            stage: AudioBlock::new(channels, frames)?,
        })
    }

    /// Strip name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Block shape.
    pub const fn shape(&self) -> (usize, usize) {
        (self.channels, self.frames)
    }

    /// Linear fader gain.
    pub const fn gain(&self) -> f32 {
        self.gain
    }

    /// Fader gain in dB.
    pub fn gain_db(&self) -> f32 {
        if self.gain <= 0.0 {
            MIN_GAIN_DB
        } else {
            20.0 * self.gain.log10()
        }
    }

    /// Set a linear fader gain in `0.0..=4.0`.
    pub fn set_gain(&mut self, gain: f32) -> Result<(), ChannelError> {
        if !gain.is_finite() || !(0.0..=4.0).contains(&gain) {
            return Err(ChannelError::InvalidValue {
                field: "gain",
                value: gain,
            });
        }
        self.gain = gain;
        Ok(())
    }

    /// Set a fader gain in dB, `-96..=12`.
    pub fn set_gain_db(&mut self, db: f32) -> Result<(), ChannelError> {
        if !db.is_finite() || !(MIN_GAIN_DB..=MAX_GAIN_DB).contains(&db) {
            return Err(ChannelError::InvalidValue {
                field: "gain_db",
                value: db,
            });
        }
        self.gain = if db <= MIN_GAIN_DB {
            0.0
        } else {
            10.0_f32.powf(db / 20.0)
        };
        Ok(())
    }

    /// Balance pan in `-1.0..=1.0`; `-1` is left, `1` is right.
    pub const fn pan(&self) -> f32 {
        self.pan
    }

    /// Set the balance pan. Center keeps both channels at unity.
    pub fn set_pan(&mut self, pan: f32) -> Result<(), ChannelError> {
        if !pan.is_finite() || !(-1.0..=1.0).contains(&pan) {
            return Err(ChannelError::InvalidValue {
                field: "pan",
                value: pan,
            });
        }
        self.pan = pan;
        Ok(())
    }

    /// True when the strip is muted.
    pub const fn is_muted(&self) -> bool {
        self.mute
    }

    /// True when the strip is soloed.
    pub const fn is_soloed(&self) -> bool {
        self.solo
    }

    /// Mute or unmute the strip.
    pub fn set_mute(&mut self, mute: bool) {
        self.mute = mute;
    }

    /// Solo or unsolo the strip.
    pub fn set_solo(&mut self, solo: bool) {
        self.solo = solo;
    }

    /// Tell the strip whether any strip in the mixer is soloed.
    pub fn set_any_solo(&mut self, any_solo: bool) {
        self.any_solo = any_solo;
    }

    /// True when this strip should reach the mix.
    pub const fn is_audible(&self, any_solo: bool) -> bool {
        !self.mute && (!any_solo || self.solo)
    }

    /// The insert chain.
    pub const fn inserts(&self) -> &InsertChain {
        &self.inserts
    }

    /// The insert chain, for slots and parameters.
    pub fn inserts_mut(&mut self) -> &mut InsertChain {
        &mut self.inserts
    }

    /// Clear every insert tail.
    pub fn reset(&mut self) {
        self.inserts.reset();
    }

    /// Delay of the enabled inserts.
    pub fn latency(&self) -> u32 {
        self.inserts.latency()
    }

    /// Left and right balance gains for the current pan.
    fn pan_gains(&self) -> (f32, f32) {
        if self.channels == 1 {
            return (1.0, 1.0);
        }
        let pan = self.pan;
        let left = if pan > 0.0 { 1.0 - pan } else { 1.0 };
        let right = if pan < 0.0 { 1.0 + pan } else { 1.0 };
        (left, right)
    }
}

impl Processor for ChannelStrip {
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
        let input = &inputs[0];
        if input.channels() != self.channels || input.frames() != self.frames {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: input.channels(),
                actual_frames: input.frames(),
            });
        }
        if output.channels() != self.channels || output.frames() != self.frames {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: output.channels(),
                actual_frames: output.frames(),
            });
        }
        self.inserts
            .process(context, inputs, &mut self.stage)
            .map_err(|error| EngineError::Worker(format!("channel insert: {error}")))?;
        if !self.is_audible(self.any_solo) {
            output.clear();
            return Ok(());
        }
        output.copy_from(&self.stage)?;
        let (left, right) = self.pan_gains();
        output.channel_mut(0).iter_mut().for_each(|sample| {
            *sample *= self.gain * left;
        });
        if self.channels > 1 {
            output.channel_mut(1).iter_mut().for_each(|sample| {
                *sample *= self.gain * right;
            });
            for channel in 2..self.channels {
                output.channel_mut(channel).iter_mut().for_each(|sample| {
                    *sample *= self.gain;
                });
            }
        }
        Ok(())
    }

    fn latency(&self) -> u32 {
        ChannelStrip::latency(self)
    }

    fn name(&self) -> &str {
        &self.name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustdaw_effects::Limiter;
    use rustdaw_engine::graph::Constant;

    const RATE: u32 = 48_000;
    const FRAMES: usize = 64;

    fn ctx() -> BlockContext {
        BlockContext::new(RATE, FRAMES, 0)
    }

    fn input(value: f32) -> AudioBlock {
        AudioBlock::filled(2, FRAMES, value).unwrap()
    }

    fn run(strip: &mut ChannelStrip, source: &AudioBlock) -> AudioBlock {
        let mut output = AudioBlock::new(2, FRAMES).unwrap();
        strip
            .process(&ctx(), Inputs::direct(&[source]), &mut output)
            .unwrap();
        output
    }

    #[test]
    fn center_pan_keeps_both_channels_at_unity() {
        let mut strip = ChannelStrip::new("track 1", 2, FRAMES).unwrap();
        let output = run(&mut strip, &input(1.0));
        assert_eq!(output.channel(0), &[1.0; FRAMES]);
        assert_eq!(output.channel(1), &[1.0; FRAMES]);
        assert_eq!(strip.gain_db(), 0.0);
    }

    #[test]
    fn hard_pan_and_gain_follow_the_balance_rule() {
        let mut strip = ChannelStrip::new("track 1", 2, FRAMES).unwrap();
        strip.set_pan(-1.0).unwrap();
        strip.set_gain_db(6.0).unwrap();
        let output = run(&mut strip, &input(0.5));
        let gain = 10.0_f32.powf(6.0 / 20.0);
        assert!((output.channel(0)[0] - 0.5 * gain).abs() < 1e-5);
        assert_eq!(output.channel(1)[0], 0.0);
        strip.set_pan(1.0).unwrap();
        let output = run(&mut strip, &input(0.5));
        assert_eq!(output.channel(0)[0], 0.0);
        assert!((output.channel(1)[0] - 0.5 * gain).abs() < 1e-5);
    }

    #[test]
    fn mute_silences_the_block() {
        let mut strip = ChannelStrip::new("track 1", 2, FRAMES).unwrap();
        strip.set_mute(true);
        let output = run(&mut strip, &input(1.0));
        assert_eq!(output, AudioBlock::new(2, FRAMES).unwrap());
    }

    #[test]
    fn solo_and_any_solo_gate_the_strip() {
        let mut strip = ChannelStrip::new("track 1", 2, FRAMES).unwrap();
        assert!(strip.is_audible(false));
        assert!(!strip.is_audible(true));
        strip.set_solo(true);
        assert!(strip.is_audible(true));
        strip.set_any_solo(true);
        let output = run(&mut strip, &input(1.0));
        assert_eq!(output.channel(0), &[1.0; FRAMES]);
        strip.set_mute(true);
        assert!(!strip.is_audible(true));
    }

    #[test]
    fn pan_and_gain_ranges_are_checked() {
        let mut strip = ChannelStrip::new("track 1", 2, FRAMES).unwrap();
        assert!(strip.set_pan(1.1).is_err());
        assert!(strip.set_pan(f32::NAN).is_err());
        assert!(strip.set_gain(-1.0).is_err());
        assert!(strip.set_gain_db(13.0).is_err());
        assert!(strip.set_gain_db(-100.0).is_err());
        strip.set_gain_db(MIN_GAIN_DB).unwrap();
        assert_eq!(strip.gain(), 0.0);
    }

    #[test]
    fn inserts_run_before_the_fader_and_report_latency() {
        let mut strip = ChannelStrip::new("track 1", 2, FRAMES).unwrap();
        let limiter = Limiter::new(RATE).unwrap();
        assert_eq!(limiter.latency(), 96);
        strip
            .inserts_mut()
            .add(crate::inserts::InsertEffect::limiter(limiter))
            .unwrap();
        assert_eq!(strip.latency(), 96);
        strip.set_gain(0.5).unwrap();
        let mut source = input(2.0);
        source.channel_mut(0)[0] = 2.0;
        let output = run(&mut strip, &source);
        assert!(output.channel(0).iter().all(|sample| sample.is_finite()));
    }

    #[test]
    fn a_channel_runs_inside_a_lane() {
        let mut lane = rustdaw_engine::Lane::new("lane", 2, FRAMES).unwrap();
        lane.add(Constant::new(1.0)).unwrap();
        lane.add(ChannelStrip::new("track 1", 2, FRAMES).unwrap())
            .unwrap();
        let mut output = AudioBlock::new(2, FRAMES).unwrap();
        lane.render(&ctx(), &mut output).unwrap();
        assert_eq!(output.channel(0), &[1.0; FRAMES]);
    }
}
