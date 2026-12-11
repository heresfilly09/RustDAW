//! Algorithmic reverb with damped comb filters and allpasses.
//!
//! `DSP_Reverb` holds `TDelayLine` (40 B) and `TFilterLine` (48 B). The extra
//! filter field fits a damping low-pass in the feedback path. The insert rack
//! strings are `FX REVERB`, `REVERB MIX`, `PREDELAY`, `PREDELAY FB`,
//! `HI DAMP` and `HIGH DAMPING`. The exact delay lengths are not read; see
//! `docs/re-notes/09-built-in-effects.md` section 5.

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::common::{check_rate, check_value, copy_input, DelayLine};
use crate::{EffectError, MAX_CHANNELS};

/// Comb filters per channel.
const COMBS: usize = 4;

/// Allpass filters per channel.
const ALLPASSES: usize = 2;

/// Freeverb comb delays at 44.1 kHz, scaled to the engine rate.
const COMB_TUNING: [f32; COMBS] = [1_557.0, 1_617.0, 1_491.0, 1_422.0];

/// Freeverb allpass delays at 44.1 kHz.
const ALLPASS_TUNING: [f32; ALLPASSES] = [225.0, 556.0];

/// Right-channel delay offset in samples at 44.1 kHz.
const STEREO_SPREAD: f32 = 23.0;

struct Comb {
    line: DelayLine,
    delay: f32,
    feedback: f32,
    damping: f32,
    state: f32,
}

struct Allpass {
    line: DelayLine,
    delay: f32,
}

impl Comb {
    fn process(&mut self, input: f32) -> f32 {
        let delayed = self.line.read(self.delay);
        self.state = delayed * (1.0 - self.damping) + self.state * self.damping;
        self.line.write(input + self.state * self.feedback);
        delayed
    }
}

impl Allpass {
    fn process(&mut self, input: f32) -> f32 {
        let buffered = self.line.read(self.delay);
        let output = buffered - input;
        self.line.write(input + buffered * 0.5);
        output
    }
}

/// An algorithmic reverb.
pub struct Reverb {
    sample_rate: u32,
    room_size: f32,
    decay: f32,
    damping: f32,
    predelay_ms: f32,
    width: f32,
    mix: f32,
    combs: [[Comb; COMBS]; MAX_CHANNELS],
    allpasses: [[Allpass; ALLPASSES]; MAX_CHANNELS],
    predelay: [DelayLine; MAX_CHANNELS],
}

impl Reverb {
    /// Build a medium room.
    pub fn new(sample_rate: u32) -> Result<Self, EffectError> {
        check_rate(sample_rate)?;
        let scale = sample_rate as f32 / 44_100.0;
        let comb_max = (1_700.0 * scale * 1.6) as usize + 2;
        let allpass_max = (600.0 * scale * 1.6) as usize + 2;
        let combs = core::array::from_fn(|channel| {
            core::array::from_fn(|index| Comb {
                line: DelayLine::new(comb_max),
                delay: (COMB_TUNING[index] + channel as f32 * STEREO_SPREAD) * scale,
                feedback: 0.7,
                damping: 0.2,
                state: 0.0,
            })
        });
        let allpasses = core::array::from_fn(|channel| {
            core::array::from_fn(|index| Allpass {
                line: DelayLine::new(allpass_max),
                delay: (ALLPASS_TUNING[index] + channel as f32 * STEREO_SPREAD) * scale,
            })
        });
        let predelay = core::array::from_fn(|_| DelayLine::new(sample_rate as usize / 3));
        let mut reverb = Self {
            sample_rate,
            room_size: 0.5,
            decay: 0.5,
            damping: 0.2,
            predelay_ms: 0.0,
            width: 1.0,
            mix: 0.3,
            combs,
            allpasses,
            predelay,
        };
        reverb.apply();
        Ok(reverb)
    }

    /// Room size, `0.0..=1.0`.
    pub fn set_room_size(&mut self, room_size: f32) -> Result<(), EffectError> {
        check_value("room_size", room_size, 0.0, 1.0)?;
        self.room_size = room_size;
        self.apply();
        Ok(())
    }

    /// Decay, `0.0..=1.0`. Longer decay gives a longer tail.
    pub fn set_decay(&mut self, decay: f32) -> Result<(), EffectError> {
        check_value("decay", decay, 0.0, 1.0)?;
        self.decay = decay;
        self.apply();
        Ok(())
    }

    /// Damping, `0.0..=1.0`. One is a dark tail.
    pub fn set_damping(&mut self, damping: f32) -> Result<(), EffectError> {
        check_value("damping", damping, 0.0, 1.0)?;
        self.damping = damping;
        self.apply();
        Ok(())
    }

    /// Pre-delay in milliseconds, `0..=250`.
    pub fn set_predelay_ms(&mut self, predelay_ms: f32) -> Result<(), EffectError> {
        check_value("predelay_ms", predelay_ms, 0.0, 250.0)?;
        self.predelay_ms = predelay_ms;
        Ok(())
    }

    /// Stereo width, `0.0..=1.0`.
    pub fn set_width(&mut self, width: f32) -> Result<(), EffectError> {
        check_value("width", width, 0.0, 1.0)?;
        self.width = width;
        Ok(())
    }

    /// Dry/wet mix, `0.0..=1.0`.
    pub fn set_mix(&mut self, mix: f32) -> Result<(), EffectError> {
        check_value("mix", mix, 0.0, 1.0)?;
        self.mix = mix;
        Ok(())
    }

    /// Clear every line.
    pub fn reset(&mut self) {
        for channel in &mut self.combs {
            for comb in channel {
                comb.line.reset();
                comb.state = 0.0;
            }
        }
        for channel in &mut self.allpasses {
            for allpass in channel {
                allpass.line.reset();
            }
        }
        for line in &mut self.predelay {
            line.reset();
        }
    }

    fn apply(&mut self) {
        let scale = self.sample_rate as f32 / 44_100.0;
        let room = 0.5 + 0.5 * self.room_size;
        let feedback = (0.7 + 0.28 * self.decay).min(0.98);
        for (channel, combs) in self.combs.iter_mut().enumerate() {
            for (index, comb) in combs.iter_mut().enumerate() {
                let spread = channel as f32 * STEREO_SPREAD;
                comb.delay = (COMB_TUNING[index] * room + spread) * scale;
                comb.feedback = feedback;
                comb.damping = self.damping * 0.8;
            }
        }
    }

    fn predelay_samples(&self) -> f32 {
        self.predelay_ms * 0.001 * self.sample_rate as f32
    }
}

impl Processor for Reverb {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        copy_input(inputs, output)?;
        let channels = output.channels().min(MAX_CHANNELS);
        let predelay = self.predelay_samples();
        let wet_gain = 0.35;
        for frame in 0..output.frames() {
            let mut wet = [0.0_f32; MAX_CHANNELS];
            for (channel, wet) in wet.iter_mut().enumerate().take(channels) {
                let dry = output.channel(channel)[frame];
                self.predelay[channel].write(dry);
                let input = self.predelay[channel].read(predelay);
                let mut sum = 0.0;
                for comb in &mut self.combs[channel] {
                    sum += comb.process(input);
                }
                let mut tail = sum * 0.25;
                for allpass in &mut self.allpasses[channel] {
                    tail = allpass.process(tail);
                }
                *wet = tail * wet_gain;
            }
            if channels >= 2 {
                let mid = (wet[0] + wet[1]) * 0.5;
                let side = (wet[0] - wet[1]) * 0.5 * self.width;
                wet[0] = mid + side;
                wet[1] = mid - side;
            }
            for (channel, wet) in wet.iter().enumerate().take(channels) {
                let dry = output.channel(channel)[frame];
                output.channel_mut(channel)[frame] = dry * (1.0 - self.mix) + wet * self.mix;
            }
        }
        Ok(())
    }

    fn name(&self) -> &str {
        "reverb"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(reverb: &mut Reverb, input: &mut AudioBlock) -> AudioBlock {
        let mut output = AudioBlock::new(input.channels(), input.frames()).unwrap();
        let inputs = [&*input];
        reverb
            .process(
                &BlockContext::new(48_000, input.frames(), 0),
                Inputs::direct(&inputs),
                &mut output,
            )
            .unwrap();
        output
    }

    fn impulse(frames: usize) -> AudioBlock {
        let mut block = AudioBlock::new(2, frames).unwrap();
        block.channel_mut(0)[0] = 1.0;
        block.channel_mut(1)[0] = 1.0;
        block
    }

    fn energy(samples: &[f32]) -> f32 {
        samples.iter().map(|sample| sample * sample).sum()
    }

    #[test]
    fn a_dry_mix_passes_the_input() {
        let mut reverb = Reverb::new(48_000).unwrap();
        reverb.set_mix(0.0).unwrap();
        let mut input = AudioBlock::new(2, 64).unwrap();
        input.channel_mut(0).fill(0.25);
        input.channel_mut(1).fill(-0.25);
        let output = render(&mut reverb, &mut input);
        assert_eq!(output.channel(0), &[0.25; 64]);
        assert_eq!(output.channel(1), &[-0.25; 64]);
    }

    #[test]
    fn an_impulse_leaves_a_decaying_tail() {
        let mut reverb = Reverb::new(48_000).unwrap();
        reverb.set_mix(1.0).unwrap();
        reverb.set_decay(0.7).unwrap();
        let mut input = impulse(96_000);
        let output = render(&mut reverb, &mut input);
        assert!(energy(&output.channel(0)[1_000..24_000]) > 1e-6);
        assert!(
            energy(&output.channel(0)[1_000..24_000])
                > energy(&output.channel(0)[72_000..96_000]) * 10.0
        );
    }

    #[test]
    fn a_longer_decay_keeps_more_late_energy() {
        let mut short = Reverb::new(48_000).unwrap();
        short.set_mix(1.0).unwrap();
        short.set_decay(0.1).unwrap();
        short.set_room_size(0.5).unwrap();
        let mut long = Reverb::new(48_000).unwrap();
        long.set_mix(1.0).unwrap();
        long.set_decay(0.95).unwrap();
        long.set_room_size(0.5).unwrap();
        let mut input = impulse(96_000);
        let short_tail = render(&mut short, &mut input);
        let long_tail = render(&mut long, &mut input);
        let short_energy = energy(&short_tail.channel(0)[48_000..72_000]);
        let long_energy = energy(&long_tail.channel(0)[48_000..72_000]);
        assert!(long_energy > short_energy * 4.0);
    }

    #[test]
    fn predelay_moves_the_wet_onset() {
        let mut reverb = Reverb::new(48_000).unwrap();
        reverb.set_mix(1.0).unwrap();
        reverb.set_predelay_ms(100.0).unwrap();
        let mut input = impulse(48_000);
        let output = render(&mut reverb, &mut input);
        assert!(output.channel(0)[..4_800]
            .iter()
            .all(|sample| *sample == 0.0));
        assert!(output.channel(0)[4_800..]
            .iter()
            .any(|sample| *sample != 0.0));
    }

    #[test]
    fn damping_darkens_the_tail() {
        let mut bright = Reverb::new(48_000).unwrap();
        bright.set_mix(1.0).unwrap();
        bright.set_decay(0.8).unwrap();
        bright.set_damping(0.0).unwrap();
        let mut dark = Reverb::new(48_000).unwrap();
        dark.set_mix(1.0).unwrap();
        dark.set_decay(0.8).unwrap();
        dark.set_damping(0.9).unwrap();
        let mut input = impulse(48_000);
        let bright_tail = render(&mut bright, &mut input);
        let dark_tail = render(&mut dark, &mut input);
        let roughness = |samples: &[f32]| {
            samples
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).abs())
                .sum::<f32>()
        };
        assert!(
            roughness(&dark_tail.channel(0)[1_000..24_000])
                < roughness(&bright_tail.channel(0)[1_000..24_000])
        );
    }

    #[test]
    fn bad_values_are_rejected() {
        let mut reverb = Reverb::new(48_000).unwrap();
        assert!(reverb.set_mix(1.5).is_err());
        assert!(reverb.set_predelay_ms(300.0).is_err());
        assert!(reverb.set_decay(-0.1).is_err());
    }
}
