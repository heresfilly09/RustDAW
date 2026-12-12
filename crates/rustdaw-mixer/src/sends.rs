//! Five channel sends and the aux return buses they feed.
//!
//! The reference channel sample `TChanWAVSample` owns five 0xA0-byte
//! send-level envelope records at `+0x170 + i*0xA0`; the Hybrid constructor
//! copies them into the voice as five 0x24-byte send states at `+0xA8`.
//! `05-mixer-voices.md` section 4.5.2 proves the five records but not the bus
//! names. This module uses the proven count and keeps the routing explicit.
//!
//! A send is either pre-fader or post-fader. The channel passes both blocks;
//! the send bank chooses one for each bus. A return bus accumulates its sends
//! and applies its own return gain and mute.

use rustdaw_engine::{AudioBlock, EngineError};

/// Send slots that one channel holds, from the five channel-sample records.
pub const MAX_SENDS: usize = 5;

/// A send/return routing error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendError {
    /// The channel already has five sends.
    SendLimit,
    /// A send slot or bus index is outside its range.
    InvalidIndex(usize),
    /// The bus slice does not cover the send target.
    MissingBus(usize),
    /// The send level is outside `0.0..=1.0`.
    InvalidLevel(u32),
    /// Two blocks do not have the same shape.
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
}

impl core::fmt::Display for SendError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::SendLimit => write!(f, "send limit reached: {MAX_SENDS}"),
            Self::InvalidIndex(index) => write!(f, "invalid send or bus index {index}"),
            Self::MissingBus(index) => write!(f, "send targets missing bus {index}"),
            Self::InvalidLevel(level) => {
                write!(f, "invalid send level {}", f32::from_bits(*level))
            }
            Self::Shape {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            } => write!(
                f,
                "block shape {actual_channels}x{actual_frames} does not match {expected_channels}x{expected_frames}"
            ),
        }
    }
}

impl std::error::Error for SendError {}

impl From<EngineError> for SendError {
    fn from(error: EngineError) -> Self {
        match error {
            EngineError::ShapeMismatch {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            } => Self::Shape {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            },
            _ => Self::MissingBus(usize::MAX),
        }
    }
}

/// One configured send from a channel to an aux bus.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Send {
    /// Index into the aux bus slice.
    pub bus: usize,
    /// Linear send level, `0.0..=1.0`.
    pub level: f32,
    /// True to tap before the channel fader.
    pub pre_fader: bool,
}

impl Send {
    /// Build a send and validate its level.
    pub fn new(bus: usize, level: f32, pre_fader: bool) -> Result<Self, SendError> {
        if !level.is_finite() || !(0.0..=1.0).contains(&level) {
            return Err(SendError::InvalidLevel(level.to_bits()));
        }
        Ok(Self {
            bus,
            level,
            pre_fader,
        })
    }
}

/// The five send slots of one channel.
#[derive(Debug, Clone, Copy, Default)]
pub struct SendBank {
    sends: [Option<Send>; MAX_SENDS],
}

impl SendBank {
    /// An empty send bank.
    pub const fn new() -> Self {
        Self {
            sends: [None; MAX_SENDS],
        }
    }

    /// Number of configured sends.
    pub fn len(&self) -> usize {
        self.sends.iter().flatten().count()
    }

    /// True when the bank is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The configured sends in slot order.
    pub fn iter(&self) -> impl Iterator<Item = &Send> {
        self.sends.iter().flatten()
    }

    /// One send slot.
    pub const fn get(&self, index: usize) -> Option<Send> {
        if index < MAX_SENDS {
            self.sends[index]
        } else {
            None
        }
    }

    /// Add a send to the first free slot and return the slot index.
    pub fn add(&mut self, send: Send) -> Result<usize, SendError> {
        let index = self
            .sends
            .iter()
            .position(Option::is_none)
            .ok_or(SendError::SendLimit)?;
        self.sends[index] = Some(send);
        Ok(index)
    }

    /// Replace one slot. A missing slot returns an error.
    pub fn set(&mut self, index: usize, send: Send) -> Result<(), SendError> {
        let slot = self
            .sends
            .get_mut(index)
            .ok_or(SendError::InvalidIndex(index))?;
        *slot = Some(send);
        Ok(())
    }

    /// Remove one slot.
    pub fn remove(&mut self, index: usize) -> Option<Send> {
        self.sends.get_mut(index).and_then(Option::take)
    }

    /// Apply every send to its bus.
    ///
    /// `pre_fader` and `post_fader` must have the same shape. A missing bus or
    /// a shape mismatch is refused before any bus changes.
    pub fn route(
        &self,
        pre_fader: &AudioBlock,
        post_fader: &AudioBlock,
        buses: &mut [AuxBus],
    ) -> Result<(), SendError> {
        let (channels, frames) = (pre_fader.channels(), pre_fader.frames());
        if post_fader.channels() != channels || post_fader.frames() != frames {
            return Err(SendError::Shape {
                expected_channels: channels,
                expected_frames: frames,
                actual_channels: post_fader.channels(),
                actual_frames: post_fader.frames(),
            });
        }
        for send in self.iter() {
            let bus = buses.get(send.bus).ok_or(SendError::MissingBus(send.bus))?;
            bus.check_shape(channels, frames)?;
        }
        for send in self.iter() {
            let bus = &mut buses[send.bus];
            let source = if send.pre_fader {
                pre_fader
            } else {
                post_fader
            };
            bus.input.add_scaled(source, send.level)?;
        }
        Ok(())
    }
}

/// One aux return bus.
pub struct AuxBus {
    name: String,
    channels: usize,
    frames: usize,
    return_gain: f32,
    mute: bool,
    input: AudioBlock,
}

impl AuxBus {
    /// Build a silent aux bus.
    pub fn new(name: impl Into<String>, channels: usize, frames: usize) -> Result<Self, SendError> {
        Ok(Self {
            name: name.into(),
            channels,
            frames,
            return_gain: 1.0,
            mute: false,
            input: AudioBlock::new(channels, frames)?,
        })
    }

    /// Bus name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Block shape.
    pub const fn shape(&self) -> (usize, usize) {
        (self.channels, self.frames)
    }

    /// Linear return gain.
    pub const fn return_gain(&self) -> f32 {
        self.return_gain
    }

    /// Set the linear return gain, `0.0..=4.0`.
    pub fn set_return_gain(&mut self, gain: f32) -> Result<(), SendError> {
        if !gain.is_finite() || !(0.0..=4.0).contains(&gain) {
            return Err(SendError::InvalidLevel(gain.to_bits()));
        }
        self.return_gain = gain;
        Ok(())
    }

    /// True when the return is muted.
    pub const fn is_muted(&self) -> bool {
        self.mute
    }

    /// Mute or unmute the return.
    pub fn set_muted(&mut self, mute: bool) {
        self.mute = mute;
    }

    /// The accumulated send input for this block.
    pub const fn input(&self) -> &AudioBlock {
        &self.input
    }

    /// Clear the accumulated sends before a new block.
    pub fn clear(&mut self) {
        self.input.clear();
    }

    /// Add a return to the mix. A muted bus adds nothing.
    pub fn render(&self, output: &mut AudioBlock) -> Result<(), SendError> {
        if self.mute || self.return_gain == 0.0 {
            return Ok(());
        }
        output.add_scaled(&self.input, self.return_gain)?;
        Ok(())
    }

    fn check_shape(&self, channels: usize, frames: usize) -> Result<(), SendError> {
        if self.channels != channels || self.frames != frames {
            return Err(SendError::Shape {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: channels,
                actual_frames: frames,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAMES: usize = 8;

    fn block(value: f32) -> AudioBlock {
        AudioBlock::filled(2, FRAMES, value).unwrap()
    }

    #[test]
    fn post_fader_send_uses_the_faded_block() {
        let pre = block(1.0);
        let post = block(0.5);
        let mut bank = SendBank::new();
        bank.add(Send::new(0, 0.25, false).unwrap()).unwrap();
        let mut buses = [AuxBus::new("reverb", 2, FRAMES).unwrap()];
        bank.route(&pre, &post, &mut buses).unwrap();
        let mut out = AudioBlock::new(2, FRAMES).unwrap();
        buses[0].render(&mut out).unwrap();
        assert_eq!(out.channel(0), &[0.125; FRAMES]);
    }

    #[test]
    fn pre_fader_send_ignores_the_fader() {
        let pre = block(1.0);
        let post = block(0.0);
        let mut bank = SendBank::new();
        bank.add(Send::new(0, 0.5, true).unwrap()).unwrap();
        let mut buses = [AuxBus::new("delay", 2, FRAMES).unwrap()];
        bank.route(&pre, &post, &mut buses).unwrap();
        let mut out = AudioBlock::new(2, FRAMES).unwrap();
        buses[0].render(&mut out).unwrap();
        assert_eq!(out.channel(1), &[0.5; FRAMES]);
    }

    #[test]
    fn return_gain_and_mute_change_only_the_return() {
        let pre = block(1.0);
        let mut bank = SendBank::new();
        bank.add(Send::new(0, 0.25, true).unwrap()).unwrap();
        let mut buses = [AuxBus::new("reverb", 2, FRAMES).unwrap()];
        buses[0].set_return_gain(2.0).unwrap();
        bank.route(&pre, &pre, &mut buses).unwrap();
        let mut out = AudioBlock::new(2, FRAMES).unwrap();
        buses[0].render(&mut out).unwrap();
        assert_eq!(out.channel(0), &[0.5; FRAMES]);

        let mut muted = AudioBlock::new(2, FRAMES).unwrap();
        buses[0].set_muted(true);
        buses[0].render(&mut muted).unwrap();
        assert_eq!(muted, AudioBlock::new(2, FRAMES).unwrap());
    }

    #[test]
    fn five_sends_are_the_limit() {
        let mut bank = SendBank::new();
        for index in 0..MAX_SENDS {
            bank.add(Send::new(index, 0.1, false).unwrap()).unwrap();
        }
        assert_eq!(
            bank.add(Send::new(0, 0.1, false).unwrap()),
            Err(SendError::SendLimit)
        );
        assert_eq!(bank.len(), MAX_SENDS);
        assert_eq!(bank.remove(2).unwrap().bus, 2);
        assert_eq!(bank.len(), MAX_SENDS - 1);
        assert_eq!(bank.get(MAX_SENDS), None);
    }

    #[test]
    fn invalid_levels_and_buses_are_rejected() {
        assert_eq!(
            Send::new(0, 1.1, false),
            Err(SendError::InvalidLevel(1.1f32.to_bits()))
        );
        assert_eq!(
            Send::new(0, f32::NAN, false),
            Err(SendError::InvalidLevel(f32::NAN.to_bits()))
        );
        let mut bank = SendBank::new();
        bank.add(Send::new(1, 0.5, false).unwrap()).unwrap();
        let mut buses = [AuxBus::new("only", 2, FRAMES).unwrap()];
        assert_eq!(
            bank.route(&block(1.0), &block(1.0), &mut buses),
            Err(SendError::MissingBus(1))
        );
        assert_eq!(
            bank.set(MAX_SENDS, Send::new(0, 0.5, false).unwrap()),
            Err(SendError::InvalidIndex(MAX_SENDS))
        );
    }

    #[test]
    fn a_shape_mismatch_is_refused_before_any_bus_change() {
        let mut bank = SendBank::new();
        bank.add(Send::new(0, 0.5, false).unwrap()).unwrap();
        let mut buses = [AuxBus::new("bus", 2, FRAMES).unwrap()];
        let wrong = AudioBlock::new(1, FRAMES).unwrap();
        assert!(matches!(
            bank.route(&wrong, &wrong, &mut buses),
            Err(SendError::Shape { .. })
        ));
    }

    #[test]
    fn a_late_bad_target_leaves_earlier_buses_untouched() {
        let pre = block(1.0);
        let mut bank = SendBank::new();
        bank.add(Send::new(0, 0.5, true).unwrap()).unwrap();
        bank.add(Send::new(2, 0.5, true).unwrap()).unwrap();
        let mut buses = [
            AuxBus::new("first", 2, FRAMES).unwrap(),
            AuxBus::new("second", 2, FRAMES).unwrap(),
        ];
        assert_eq!(
            bank.route(&pre, &pre, &mut buses),
            Err(SendError::MissingBus(2))
        );
        let mut out = AudioBlock::new(2, FRAMES).unwrap();
        buses[0].render(&mut out).unwrap();
        assert_eq!(out, AudioBlock::new(2, FRAMES).unwrap());
    }
}
