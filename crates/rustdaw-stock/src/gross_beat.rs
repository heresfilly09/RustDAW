//! Gross Beat: two-bar time and volume manipulation effect.
//!
//! The effect records its input into a ring buffer of two 4/4 bars at 120 BPM
//! (four seconds). A pattern position and depth re-read that buffer:
//!
//! - `Stutter`: a slice plays live, then repeats two to four times.
//! - `Gate`: the signal is muted for part of each beat, set by `time`/`amount`.
//! - `Reverse`: every other slice plays the previous slice backward.
//! - `TapeStop`: playback speed falls to zero over the first part of the cycle,
//!   then holds the frozen sample until the cycle restarts.
//! - `Scratch`: a sine LFO moves the read head forward and backward.
//! - `Sidechain`: each beat ducks the output and recovers across the beat.
//!
//! A separate `volume` mapping shapes the wet gain at the beat rate, and
//! `smooth_ms` one-pole filters the gain so gate edges do not click.

use core::f64::consts::TAU;

use rustdaw_effects::MAX_CHANNELS;
use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::{check_rate, StockError};

/// Ring buffer length: two 4/4 bars at 120 BPM.
pub const DEFAULT_BUFFER_SECONDS: f32 = 4.0;

/// One Gross Beat time pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrossBeatPattern {
    /// Repeat the last slice several times.
    Stutter,
    /// Mute part of each beat.
    Gate,
    /// Play every other slice backward.
    Reverse,
    /// Slow playback to a stop and hold.
    TapeStop,
    /// Move the read head forward and backward.
    Scratch,
    /// Duck each beat and recover.
    Sidechain,
}

impl GrossBeatPattern {
    /// Every pattern, in menu order.
    pub const ALL: [Self; 6] = [
        Self::Stutter,
        Self::Gate,
        Self::Reverse,
        Self::TapeStop,
        Self::Scratch,
        Self::Sidechain,
    ];

    /// Display name.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Stutter => "Stutter",
            Self::Gate => "Gate",
            Self::Reverse => "Reverse",
            Self::TapeStop => "Tape stop",
            Self::Scratch => "Scratch",
            Self::Sidechain => "Sidechain",
        }
    }
}

/// Gross Beat settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GrossBeatParams {
    /// Time pattern.
    pub pattern: GrossBeatPattern,
    /// Pattern position, `0..=1`. It sets the slice count, gate width or stop point.
    pub time: f32,
    /// Effect depth, `0..=1`.
    pub amount: f32,
    /// Volume mapping depth, `0..=1`.
    pub volume: f32,
    /// Dry/wet mix, `0..=1`.
    pub mix: f32,
    /// Gain smoothing time in milliseconds, `0..=200`.
    pub smooth_ms: f32,
}

impl Default for GrossBeatParams {
    fn default() -> Self {
        Self {
            pattern: GrossBeatPattern::Stutter,
            time: 0.35,
            amount: 0.7,
            volume: 0.0,
            mix: 1.0,
            smooth_ms: 5.0,
        }
    }
}

impl GrossBeatParams {
    /// Check every range.
    pub fn validate(&self) -> Result<(), StockError> {
        check_unit("time", self.time)?;
        check_unit("amount", self.amount)?;
        check_unit("volume", self.volume)?;
        check_unit("mix", self.mix)?;
        if !self.smooth_ms.is_finite() || !(0.0..=200.0).contains(&self.smooth_ms) {
            return Err(StockError::InvalidValue {
                field: "smooth_ms",
                value: self.smooth_ms,
            });
        }
        Ok(())
    }
}

fn check_unit(field: &'static str, value: f32) -> Result<(), StockError> {
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err(StockError::InvalidValue { field, value });
    }
    Ok(())
}

/// A streaming two-bar time and volume effect.
pub struct GrossBeat {
    sample_rate: u32,
    params: GrossBeatParams,
    buffers: Vec<Vec<f32>>,
    capacity: usize,
    buffer_frames: usize,
    write_index: usize,
    frame: u64,
    tape_delay: f32,
    smoothed_gain: f32,
}

impl GrossBeat {
    /// Build a Gross Beat with the default Stutter setting.
    pub fn new(sample_rate: u32) -> Result<Self, StockError> {
        check_rate(sample_rate)?;
        let buffer_frames = (sample_rate as f32 * DEFAULT_BUFFER_SECONDS).round() as usize;
        let capacity = buffer_frames + 4;
        Ok(Self {
            sample_rate,
            params: GrossBeatParams::default(),
            buffers: vec![vec![0.0; capacity]; MAX_CHANNELS],
            capacity,
            buffer_frames,
            write_index: 0,
            frame: 0,
            tape_delay: 0.0,
            smoothed_gain: 1.0,
        })
    }

    /// Current settings.
    pub const fn params(&self) -> GrossBeatParams {
        self.params
    }

    /// Replace every setting after validation.
    pub fn set_params(&mut self, params: GrossBeatParams) -> Result<(), StockError> {
        params.validate()?;
        self.params = params;
        Ok(())
    }

    /// Set the time pattern.
    pub fn set_pattern(&mut self, pattern: GrossBeatPattern) {
        self.params.pattern = pattern;
        self.tape_delay = 0.0;
        self.smoothed_gain = 1.0;
    }

    /// Ring length in frames: two 4/4 bars at 120 BPM.
    pub const fn buffer_frames(&self) -> usize {
        self.buffer_frames
    }

    /// Stutter slice length in frames for the current `time`.
    pub fn slice_frames(&self) -> usize {
        let slices = 4 + (self.params.time.clamp(0.0, 1.0) * 12.0).round() as usize;
        (self.buffer_frames / slices.max(1)).max(2)
    }

    /// Stutter repeats for the current `amount`: 2 to 4.
    pub fn stutter_repeats(&self) -> usize {
        2 + (self.params.amount.clamp(0.0, 1.0) * 2.0).round() as usize
    }

    /// Clear the ring buffer, read position and smoothing state.
    pub fn reset(&mut self) {
        for buffer in &mut self.buffers {
            buffer.fill(0.0);
        }
        self.write_index = 0;
        self.frame = 0;
        self.tape_delay = 0.0;
        self.smoothed_gain = 1.0;
    }

    fn read_delayed(&self, channel: usize, delay: f32) -> f32 {
        let spare = (self.capacity - 4) as f32;
        let delay = delay.clamp(0.0, spare);
        let base = if self.write_index == 0 {
            self.capacity - 1
        } else {
            self.write_index - 1
        };
        let mut position = base as f64 - f64::from(delay);
        while position < 0.0 {
            position += self.capacity as f64;
        }
        let index = position.floor() as usize % self.capacity;
        let fraction = (position - position.floor()) as f32;
        let next = (index + 1) % self.capacity;
        let buffer = &self.buffers[channel];
        buffer[index] * (1.0 - fraction) + buffer[next] * fraction
    }

    /// Read delay and target gain for the current frame.
    fn frame_state(&mut self) -> (f32, f32) {
        let frames = self.buffer_frames;
        let cycle = (self.frame % frames as u64) as usize;
        let phase = self.frame as f64 / frames as f64;
        let time = f64::from(self.params.time.clamp(0.0, 1.0));
        let amount = f64::from(self.params.amount.clamp(0.0, 1.0));
        let volume = f64::from(self.params.volume.clamp(0.0, 1.0));
        let (delay, gate) = match self.params.pattern {
            GrossBeatPattern::Stutter => {
                let slice = self.slice_frames();
                let repeats = self.stutter_repeats();
                let position = cycle % ((repeats + 1) * slice);
                let delay = if position < slice {
                    0.0
                } else {
                    let repeat = (position - slice) / slice;
                    ((repeat + 1) * slice) as f32
                };
                (delay, 1.0)
            }
            GrossBeatPattern::Reverse => {
                let segment = ((frames as f64 * (0.125 + 0.25 * time)) as usize).max(2);
                let position = cycle % (2 * segment);
                let delay = if position < segment {
                    0.0
                } else {
                    (2 * (position - segment) + 1) as f32
                };
                (delay, 1.0)
            }
            GrossBeatPattern::TapeStop => {
                if cycle == 0 {
                    self.tape_delay = 0.0;
                }
                let stop_point = 0.25 + 0.75 * time;
                let cycle_phase = cycle as f64 / frames as f64;
                let speed = if cycle_phase < stop_point {
                    1.0 - amount * (cycle_phase / stop_point)
                } else {
                    1.0 - amount
                };
                let limit = (self.capacity - 5) as f32;
                self.tape_delay = (self.tape_delay + (1.0 - speed) as f32).min(limit);
                (self.tape_delay, 1.0)
            }
            GrossBeatPattern::Scratch => {
                let cycles = 1.0 + (time * 7.0).floor();
                let depth = frames as f64 * 0.12 * amount;
                let lfo = 0.5 - 0.5 * (TAU * cycles * phase).cos();
                ((depth + depth * lfo) as f32, 1.0)
            }
            GrossBeatPattern::Gate => {
                let period = (frames / 8).max(2);
                let in_period = (cycle % period) as f64 / period as f64;
                let closed = amount * (0.15 + 0.85 * time);
                let gate = if in_period < closed { 0.0 } else { 1.0 };
                (0.0, gate)
            }
            GrossBeatPattern::Sidechain => {
                let period = (frames / 8).max(2);
                let in_period = (cycle % period) as f64 / period as f64;
                let recovery = 1.0 - in_period;
                let duck = 1.0 - amount * recovery * recovery;
                (0.0, duck)
            }
        };
        let beat = 0.5 - 0.5 * (TAU * 8.0 * phase).cos();
        let mapped = 1.0 - volume * 0.7 * beat;
        (delay, (gate * mapped) as f32)
    }

    fn smoothing_coefficient(&self) -> f32 {
        if self.params.smooth_ms <= 0.0 {
            0.0
        } else {
            (-1.0 / (f64::from(self.params.smooth_ms) * 0.001 * f64::from(self.sample_rate))).exp()
                as f32
        }
    }
}

impl Processor for GrossBeat {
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
        let smoothing = self.smoothing_coefficient();
        let mix = self.params.mix;
        let mut dry = [0.0_f32; MAX_CHANNELS];
        for frame in 0..frames {
            let (delay, target) = self.frame_state();
            self.smoothed_gain = smoothing * self.smoothed_gain + (1.0 - smoothing) * target;
            let gain = self.smoothed_gain;
            for (channel, value) in dry.iter_mut().enumerate().take(channels) {
                let sample = output.channel(channel)[frame];
                *value = sample;
                self.buffers[channel][self.write_index] = sample;
            }
            self.write_index = (self.write_index + 1) % self.capacity;
            for (channel, value) in dry.iter().enumerate().take(channels) {
                let wet = self.read_delayed(channel, delay) * gain;
                output.channel_mut(channel)[frame] = *value * (1.0 - mix) + wet * mix;
            }
            self.frame = self.frame.wrapping_add(1);
        }
        Ok(())
    }

    fn name(&self) -> &str {
        "gross-beat"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(effect: &mut GrossBeat, input: &AudioBlock, blocks: usize) -> Vec<f32> {
        let mut out = Vec::new();
        let mut output = AudioBlock::new(input.channels(), input.frames()).unwrap();
        for _ in 0..blocks {
            effect
                .process(
                    &BlockContext::new(48_000, input.frames(), 0),
                    Inputs::direct(&[input]),
                    &mut output,
                )
                .unwrap();
            out.extend_from_slice(output.channel(0));
        }
        out
    }

    fn sine(frequency: f32, amplitude: f32, frames: usize) -> AudioBlock {
        let mut block = AudioBlock::new(1, frames).unwrap();
        for (index, sample) in block.channel_mut(0).iter_mut().enumerate() {
            *sample = (TAU as f32 * frequency * index as f32 / 48_000.0).sin() * amplitude;
        }
        block
    }

    fn ramp(frames: usize) -> AudioBlock {
        let mut block = AudioBlock::new(1, frames).unwrap();
        for (index, sample) in block.channel_mut(0).iter_mut().enumerate() {
            *sample = index as f32;
        }
        block
    }

    #[test]
    fn silence_stays_silent() {
        let mut effect = GrossBeat::new(48_000).unwrap();
        let input = AudioBlock::new(2, 512).unwrap();
        let out = run(&mut effect, &input, 4);
        assert!(out.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn invalid_parameters_are_rejected() {
        let mut effect = GrossBeat::new(48_000).unwrap();
        assert!(effect
            .set_params(GrossBeatParams {
                time: 1.5,
                ..GrossBeatParams::default()
            })
            .is_err());
        assert!(effect
            .set_params(GrossBeatParams {
                mix: -0.1,
                ..GrossBeatParams::default()
            })
            .is_err());
        assert!(effect
            .set_params(GrossBeatParams {
                smooth_ms: f32::NAN,
                ..GrossBeatParams::default()
            })
            .is_err());
        assert!(GrossBeat::new(100).is_err());
    }

    #[test]
    fn stutter_repeats_the_first_slice() {
        let mut effect = GrossBeat::new(48_000).unwrap();
        effect
            .set_params(GrossBeatParams {
                pattern: GrossBeatPattern::Stutter,
                time: 0.0,
                amount: 0.0,
                smooth_ms: 0.0,
                ..GrossBeatParams::default()
            })
            .unwrap();
        let slice = effect.slice_frames();
        let repeats = effect.stutter_repeats();
        assert_eq!(repeats, 2);
        let frames = slice * (repeats + 1);
        let input = ramp(frames);
        let out = run(&mut effect, &input, 1);
        let input_samples = input.channel(0);
        for (offset, live) in out.iter().copied().enumerate().take(slice) {
            assert!((live - input_samples[offset]).abs() < 1e-3);
            for repeat in 1..=repeats {
                let start = repeat * slice;
                let repeated = out[start + offset];
                assert!(
                    (repeated - live).abs() < 1e-2,
                    "repeat {repeat} at {offset}: {repeated} vs {live}"
                );
            }
        }
    }

    #[test]
    fn reverse_plays_the_previous_slice_backward() {
        let mut effect = GrossBeat::new(48_000).unwrap();
        effect
            .set_params(GrossBeatParams {
                pattern: GrossBeatPattern::Reverse,
                time: 0.0,
                smooth_ms: 0.0,
                ..GrossBeatParams::default()
            })
            .unwrap();
        let segment = (effect.buffer_frames() as f32 * 0.125) as usize;
        let frames = segment * 2;
        let input = ramp(frames);
        let out = run(&mut effect, &input, 1);
        // Live slice passes through.
        for (index, value) in out.iter().copied().enumerate().take(segment) {
            assert!((value - index as f32).abs() < 1e-3);
        }
        // Replay starts at the last live sample and falls by one per frame.
        let first = out[segment];
        let second = out[segment + 1];
        assert!(
            (first - (segment - 1) as f32).abs() < 1e-2 && second < first,
            "reverse head: {first}, {second}"
        );
    }

    #[test]
    fn tape_stop_lowers_the_frequency_then_holds() {
        let mut effect = GrossBeat::new(48_000).unwrap();
        effect
            .set_params(GrossBeatParams {
                pattern: GrossBeatPattern::TapeStop,
                time: 0.0,
                amount: 1.0,
                smooth_ms: 0.0,
                ..GrossBeatParams::default()
            })
            .unwrap();
        let input = sine(600.0, 0.5, 512);
        let out = run(&mut effect, &input, 140);
        let early = out[4_000..8_000]
            .windows(2)
            .filter(|pair| pair[0].signum() != pair[1].signum())
            .count();
        let late = out[out.len() - 4_000..]
            .windows(2)
            .filter(|pair| pair[0].signum() != pair[1].signum())
            .count();
        assert!(early > 30, "early crossings {early}");
        assert!(
            late * 4 < early,
            "tape stop did not slow down: {early} vs {late}"
        );
        let tail = &out[out.len() - 512..];
        assert!(tail.windows(2).all(|pair| (pair[0] - pair[1]).abs() < 1e-4));
    }

    #[test]
    fn gate_closes_part_of_the_beat() {
        let mut effect = GrossBeat::new(48_000).unwrap();
        effect
            .set_params(GrossBeatParams {
                pattern: GrossBeatPattern::Gate,
                amount: 1.0,
                time: 0.5,
                smooth_ms: 0.0,
                ..GrossBeatParams::default()
            })
            .unwrap();
        let input = AudioBlock::filled(1, 512, 0.5).unwrap();
        let out = run(&mut effect, &input, 100);
        let silent = out.iter().filter(|sample| **sample == 0.0).count();
        let open = out.iter().filter(|sample| **sample > 0.4).count();
        assert!(silent > out.len() / 4, "gate never closed: {silent}");
        assert!(open > out.len() / 4, "gate never opened: {open}");
    }

    #[test]
    fn sidechain_and_scratch_change_the_signal() {
        let input = sine(440.0, 0.4, 512);
        let mut sidechain = GrossBeat::new(48_000).unwrap();
        sidechain
            .set_params(GrossBeatParams {
                pattern: GrossBeatPattern::Sidechain,
                amount: 1.0,
                smooth_ms: 0.0,
                ..GrossBeatParams::default()
            })
            .unwrap();
        let ducked = run(&mut sidechain, &input, 100);
        assert!(ducked.iter().any(|sample| sample.abs() < 1e-3));
        assert!(ducked.iter().any(|sample| sample.abs() > 0.3));

        let mut scratch = GrossBeat::new(48_000).unwrap();
        scratch
            .set_params(GrossBeatParams {
                pattern: GrossBeatPattern::Scratch,
                amount: 1.0,
                smooth_ms: 0.0,
                ..GrossBeatParams::default()
            })
            .unwrap();
        let out = run(&mut scratch, &input, 8);
        assert!(out.iter().all(|sample| sample.is_finite()));
        let differs = out
            .iter()
            .zip(input.channel(0).iter().cycle())
            .filter(|(a, b)| (*a - *b).abs() > 0.05)
            .count();
        assert!(differs > 100, "scratch did not move the read head");
    }

    #[test]
    fn mix_and_volume_change_the_output() {
        let input = sine(330.0, 0.3, 512);
        let mut dry = GrossBeat::new(48_000).unwrap();
        dry.set_params(GrossBeatParams {
            mix: 0.0,
            ..GrossBeatParams::default()
        })
        .unwrap();
        let flat = run(&mut dry, &input, 16);
        for (out, source) in flat.iter().zip(input.channel(0).iter().cycle()) {
            assert!((out - source).abs() < 1e-6);
        }

        let mut quiet = GrossBeat::new(48_000).unwrap();
        quiet
            .set_params(GrossBeatParams {
                pattern: GrossBeatPattern::TapeStop,
                amount: 0.0,
                volume: 1.0,
                ..GrossBeatParams::default()
            })
            .unwrap();
        let shaped = run(&mut quiet, &input, 16);
        assert!(shaped.iter().map(|s| s.abs()).fold(0.0, f32::max) > 0.05);
        assert!(shaped
            .iter()
            .zip(flat.iter())
            .any(|(a, b)| (*a - *b).abs() > 0.02));
    }
}
