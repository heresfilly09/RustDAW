//! Stereo delay with damping, ping-pong and tempo sync.
//!
//! The reference delay storage is `TBaseDelayLine` 56 B / 1 slot at
//! `0x527DD0` and `TBasicDelay_32FS` 88 B / 1 slot. The voice controls are
//! `DelayTimeWheel`, `DelayFeedWheel`, `DelayPanWheel`, `DelayFCutWheel`,
//! `DelayFResWheel`, `DelayPitchWheel`, `PingPongDelayBox` and
//! `FatDelayBox`. See `docs/re-notes/09-built-in-effects.md` section 6.

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::common::{check_rate, check_value, copy_input, DelayLine};
use crate::{EffectError, MAX_CHANNELS};

/// Longest delay time in milliseconds.
pub const MAX_TIME_MS: f32 = 2_000.0;

/// A note division for tempo-synced delay time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelayDivision {
    /// One whole note (four beats).
    Whole,
    /// One half note.
    Half,
    /// One quarter note.
    Quarter,
    /// One eighth note.
    Eighth,
    /// One sixteenth note.
    Sixteenth,
    /// A dotted quarter note.
    DottedQuarter,
    /// A dotted eighth note.
    DottedEighth,
    /// A quarter-note triplet.
    TripletQuarter,
    /// An eighth-note triplet.
    TripletEighth,
}

impl DelayDivision {
    /// Length in quarter-note beats.
    pub fn beats(self) -> f32 {
        match self {
            Self::Whole => 4.0,
            Self::Half => 2.0,
            Self::Quarter => 1.0,
            Self::Eighth => 0.5,
            Self::Sixteenth => 0.25,
            Self::DottedQuarter => 1.5,
            Self::DottedEighth => 0.75,
            Self::TripletQuarter => 2.0 / 3.0,
            Self::TripletEighth => 1.0 / 3.0,
        }
    }

    /// Time in milliseconds at one tempo.
    pub fn milliseconds(self, bpm: f32) -> f32 {
        60_000.0 / bpm * self.beats()
    }
}

/// A stereo delay.
pub struct Delay {
    sample_rate: u32,
    time_ms: f32,
    feedback: f32,
    damping: f32,
    mix: f32,
    ping_pong: bool,
    stereo_offset: f32,
    lines: [DelayLine; MAX_CHANNELS],
    damp_state: [f32; MAX_CHANNELS],
    damp_coefficient: f32,
}

impl Delay {
    /// Build a delay with a 250 ms quarter-note echo at 120 BPM.
    pub fn new(sample_rate: u32) -> Result<Self, EffectError> {
        check_rate(sample_rate)?;
        let damping = 0.2;
        Ok(Self {
            sample_rate,
            time_ms: 250.0,
            feedback: 0.3,
            damping,
            mix: 0.35,
            ping_pong: false,
            stereo_offset: 0.0,
            lines: core::array::from_fn(|_| DelayLine::new(sample_rate as usize * 3)),
            damp_state: [0.0; MAX_CHANNELS],
            damp_coefficient: damping_coefficient(damping, sample_rate),
        })
    }

    /// Delay time in milliseconds.
    pub const fn time_ms(&self) -> f32 {
        self.time_ms
    }

    /// Set the time directly. The range is 1..2000 ms.
    pub fn set_time_ms(&mut self, time_ms: f32) -> Result<(), EffectError> {
        check_value("time_ms", time_ms, 1.0, MAX_TIME_MS)?;
        self.time_ms = time_ms;
        Ok(())
    }

    /// Set the time from a note division and a tempo.
    pub fn set_sync(&mut self, division: DelayDivision, bpm: f32) -> Result<(), EffectError> {
        check_value("bpm", bpm, 20.0, 999.0)?;
        self.set_time_ms(division.milliseconds(bpm))
    }

    /// Feedback amount, `0.0..=0.95`.
    pub fn set_feedback(&mut self, feedback: f32) -> Result<(), EffectError> {
        check_value("feedback", feedback, 0.0, 0.95)?;
        self.feedback = feedback;
        Ok(())
    }

    /// Damping, `0.0..=1.0`. One is a dark repeat.
    pub fn set_damping(&mut self, damping: f32) -> Result<(), EffectError> {
        check_value("damping", damping, 0.0, 1.0)?;
        self.damping = damping;
        self.damp_coefficient = damping_coefficient(damping, self.sample_rate);
        Ok(())
    }

    /// Dry/wet mix, `0.0..=1.0`.
    pub fn set_mix(&mut self, mix: f32) -> Result<(), EffectError> {
        check_value("mix", mix, 0.0, 1.0)?;
        self.mix = mix;
        Ok(())
    }

    /// Turn ping-pong cross-feedback on or off.
    pub fn set_ping_pong(&mut self, ping_pong: bool) {
        self.ping_pong = ping_pong;
    }

    /// Extra delay on the right channel, as a fraction of the left time.
    pub fn set_stereo_offset(&mut self, offset: f32) -> Result<(), EffectError> {
        check_value("stereo_offset", offset, 0.0, 1.0)?;
        self.stereo_offset = offset;
        Ok(())
    }

    /// Clear every delay line.
    pub fn reset(&mut self) {
        for line in &mut self.lines {
            line.reset();
        }
        self.damp_state = [0.0; MAX_CHANNELS];
    }

    fn left_samples(&self) -> f32 {
        (self.time_ms * 0.001 * self.sample_rate as f32).round()
    }
}

/// Blend amount for the feedback low-pass. Zero damping passes the echo
/// without filtering.
fn damping_coefficient(damping: f32, sample_rate: u32) -> f32 {
    if damping <= 0.0 {
        return 1.0;
    }
    let cutoff = 20_000.0 * 0.025_f32.powf(damping.clamp(0.0, 1.0));
    let cutoff = cutoff.min(sample_rate as f32 * 0.45);
    1.0 - (-core::f32::consts::TAU * cutoff / sample_rate as f32).exp()
}

impl Processor for Delay {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        copy_input(inputs, output)?;
        let channels = output.channels().min(MAX_CHANNELS);
        // Read before the write, so one sample of the requested delay is
        // still the current sample. Subtract it to keep the echo on time.
        let left = (self.left_samples() - 1.0).max(0.0);
        let right = left * (1.0 + 0.5 * self.stereo_offset);
        let wet = self.mix;
        let dry = 1.0 - wet;
        for frame in 0..output.frames() {
            let mut delayed = [0.0_f32; MAX_CHANNELS];
            let mut dry_sample = [0.0_f32; MAX_CHANNELS];
            for channel in 0..channels {
                dry_sample[channel] = output.channel(channel)[frame];
                let delay = if channel == 1 { right } else { left };
                delayed[channel] = self.lines[channel].read(delay);
                self.damp_state[channel] +=
                    (delayed[channel] - self.damp_state[channel]) * self.damp_coefficient;
            }
            if self.ping_pong && channels >= 2 {
                self.lines[0].write(dry_sample[0] + self.damp_state[1] * self.feedback);
                self.lines[1].write(self.damp_state[0] * self.feedback);
                for (channel, dry) in dry_sample.iter().enumerate().take(channels).skip(2) {
                    self.lines[channel].write(*dry + self.damp_state[channel] * self.feedback);
                }
            } else {
                for (channel, dry) in dry_sample.iter().enumerate().take(channels) {
                    self.lines[channel].write(*dry + self.damp_state[channel] * self.feedback);
                }
            }
            for channel in 0..channels {
                output.channel_mut(channel)[frame] =
                    dry_sample[channel] * dry + delayed[channel] * wet;
            }
        }
        Ok(())
    }

    fn name(&self) -> &str {
        "delay"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(delay: &mut Delay, input: &mut AudioBlock) -> AudioBlock {
        let mut output = AudioBlock::new(input.channels(), input.frames()).unwrap();
        let inputs = [&*input];
        delay
            .process(
                &BlockContext::new(48_000, input.frames(), 0),
                Inputs::direct(&inputs),
                &mut output,
            )
            .unwrap();
        output
    }

    fn impulse_block(channels: usize, frames: usize, channel: usize) -> AudioBlock {
        let mut block = AudioBlock::new(channels, frames).unwrap();
        block.channel_mut(channel)[0] = 1.0;
        block
    }

    #[test]
    fn one_echo_arrives_at_the_time() {
        let mut delay = Delay::new(48_000).unwrap();
        delay.set_time_ms(10.0).unwrap();
        delay.set_feedback(0.0).unwrap();
        delay.set_mix(1.0).unwrap();
        let mut input = impulse_block(1, 2_000, 0);
        let output = render(&mut delay, &mut input);
        assert!((output.channel(0)[480] - 1.0).abs() < 1e-5);
        assert!(output.channel(0)[..480].iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn feedback_repeats_decay() {
        let mut delay = Delay::new(48_000).unwrap();
        delay.set_time_ms(20.0).unwrap();
        delay.set_feedback(0.5).unwrap();
        delay.set_mix(1.0).unwrap();
        delay.set_damping(0.0).unwrap();
        let mut input = impulse_block(1, 4_000, 0);
        let output = render(&mut delay, &mut input);
        assert!((output.channel(0)[960] - 1.0).abs() < 0.01);
        assert!((output.channel(0)[1_920] - 0.5).abs() < 0.02);
        assert!((output.channel(0)[2_880] - 0.25).abs() < 0.03);
    }

    #[test]
    fn ping_pong_alternates_the_channels() {
        let mut delay = Delay::new(48_000).unwrap();
        delay.set_time_ms(10.0).unwrap();
        delay.set_feedback(0.5).unwrap();
        delay.set_mix(1.0).unwrap();
        delay.set_damping(0.0).unwrap();
        delay.set_ping_pong(true);
        let mut input = impulse_block(2, 2_000, 0);
        let output = render(&mut delay, &mut input);
        assert!((output.channel(0)[480] - 1.0).abs() < 1e-4);
        assert!((output.channel(1)[960] - 0.5).abs() < 1e-3);
        assert!((output.channel(0)[1_440] - 0.25).abs() < 1e-3);
    }

    #[test]
    fn tempo_sync_maps_a_quarter_note() {
        let mut delay = Delay::new(48_000).unwrap();
        delay.set_sync(DelayDivision::Quarter, 120.0).unwrap();
        assert!((delay.time_ms() - 500.0).abs() < 1e-4);
        delay.set_sync(DelayDivision::DottedEighth, 120.0).unwrap();
        assert!((delay.time_ms() - 375.0).abs() < 1e-4);
    }

    #[test]
    fn a_dry_mix_returns_the_input() {
        let mut delay = Delay::new(48_000).unwrap();
        delay.set_mix(0.0).unwrap();
        let mut input = AudioBlock::new(1, 64).unwrap();
        input.channel_mut(0).fill(0.25);
        let output = render(&mut delay, &mut input);
        assert_eq!(output.channel(0), &[0.25; 64]);
    }

    #[test]
    fn bad_values_are_rejected() {
        let mut delay = Delay::new(48_000).unwrap();
        assert!(delay.set_time_ms(0.0).is_err());
        assert!(delay.set_time_ms(3_000.0).is_err());
        assert!(delay.set_feedback(1.5).is_err());
        assert!(delay.set_sync(DelayDivision::Quarter, 0.0).is_err());
    }
}
