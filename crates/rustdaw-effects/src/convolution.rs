//! Uniform partitioned convolution reverb.
//!
//! The reference spectral layer is `DSP_FFT`: `TFFT` 64 B / 1 slot,
//! `TFFTBank` 32 B, `TFFTBankFFT` 96 B / 1 and `TFFTFilter` 96 B / 0. The
//! insert string is `Convolution reverb` (`0x01069E36`). The partition
//! geometry is candidate; see `docs/re-notes/09-built-in-effects.md`
//! section 10.

use core::f32::consts::TAU;
use core::ops::{AddAssign, Mul};

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::common::{check_rate, check_value, copy_input, db_to_gain, DelayLine};
use crate::{EffectError, MAX_CHANNELS};

/// Convolution block size and processing latency in samples.
pub const BLOCK: usize = 1_024;

/// FFT size. It is twice the block size, so the linear convolution of one
/// block with one IR partition fits without wrapping.
pub const FFT_SIZE: usize = BLOCK * 2;

/// Longest impulse response in seconds.
pub const MAX_IR_SECONDS: f32 = 4.0;

#[derive(Clone, Copy, Debug, Default)]
struct Complex {
    re: f32,
    im: f32,
}

impl Complex {
    fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }
}

impl AddAssign for Complex {
    fn add_assign(&mut self, other: Self) {
        self.re += other.re;
        self.im += other.im;
    }
}

impl Mul for Complex {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        Self {
            re: self.re * other.re - self.im * other.im,
            im: self.re * other.im + self.im * other.re,
        }
    }
}

/// Radix-2 FFT with precomputed reversal and twiddles.
struct Fft {
    size: usize,
    reverse: Vec<usize>,
    cos: Vec<f32>,
    sin: Vec<f32>,
}

impl Fft {
    fn new(size: usize) -> Self {
        debug_assert!(size.is_power_of_two());
        let bits = size.trailing_zeros();
        let reverse = (0..size)
            .map(|index| index.reverse_bits() >> (usize::BITS - bits))
            .collect();
        let cos = (0..size / 2)
            .map(|index| (TAU * index as f32 / size as f32).cos())
            .collect();
        let sin = (0..size / 2)
            .map(|index| (TAU * index as f32 / size as f32).sin())
            .collect();
        Self {
            size,
            reverse,
            cos,
            sin,
        }
    }

    const fn size(&self) -> usize {
        self.size
    }

    fn transform(&self, data: &mut [Complex], inverse: bool) {
        debug_assert_eq!(data.len(), self.size);
        for index in 0..self.size {
            let target = self.reverse[index];
            if target > index {
                data.swap(index, target);
            }
        }
        let mut length = 2;
        while length <= self.size {
            let half = length / 2;
            let step = self.size / length;
            for start in (0..self.size).step_by(length) {
                for offset in 0..half {
                    let table = offset * step;
                    let angle = if inverse {
                        self.sin[table]
                    } else {
                        -self.sin[table]
                    };
                    let twiddle = Complex::new(self.cos[table], angle);
                    let even = data[start + offset];
                    let odd = data[start + offset + half] * twiddle;
                    data[start + offset] = Complex::new(even.re + odd.re, even.im + odd.im);
                    data[start + offset + half] = Complex::new(even.re - odd.re, even.im - odd.im);
                }
            }
            length *= 2;
        }
        if inverse {
            let scale = 1.0 / self.size as f32;
            for value in data {
                value.re *= scale;
                value.im *= scale;
            }
        }
    }
}

/// One IR channel: its partition spectra, the input history ring and the
/// overlap-add buffers.
struct Convolver {
    spectra: Vec<Vec<Complex>>,
    history: Vec<Vec<Complex>>,
    history_pos: usize,
    overlap: Vec<f32>,
    input: Vec<f32>,
    current: Vec<f32>,
    next: Vec<f32>,
    scratch: Vec<Complex>,
}

impl Convolver {
    fn new(impulse: &[f32], fft: &Fft) -> Self {
        let partitions = impulse.len().div_ceil(BLOCK).max(1);
        let mut spectra = Vec::with_capacity(partitions);
        for partition in 0..partitions {
            let mut block = vec![Complex::default(); fft.size()];
            for (index, value) in block.iter_mut().enumerate().take(BLOCK) {
                if let Some(sample) = impulse.get(partition * BLOCK + index) {
                    value.re = *sample;
                }
            }
            fft.transform(&mut block, false);
            spectra.push(block);
        }
        Self {
            history: vec![vec![Complex::default(); fft.size()]; partitions],
            spectra,
            history_pos: 0,
            overlap: vec![0.0; fft.size() - BLOCK],
            input: vec![0.0; BLOCK],
            current: vec![0.0; BLOCK],
            next: vec![0.0; BLOCK],
            scratch: vec![Complex::default(); fft.size()],
        }
    }

    fn advance(&mut self) {
        core::mem::swap(&mut self.current, &mut self.next);
    }

    fn compute(&mut self, fft: &Fft) {
        for (index, value) in self.scratch.iter_mut().enumerate() {
            *value = Complex::new(
                if index < BLOCK {
                    self.input[index]
                } else {
                    0.0
                },
                0.0,
            );
        }
        fft.transform(&mut self.scratch, false);
        let position = self.history_pos;
        self.history[position].copy_from_slice(&self.scratch);
        self.history_pos = (position + 1) % self.spectra.len();
        self.scratch.fill(Complex::default());
        let partitions = self.spectra.len();
        for partition in 0..partitions {
            let history = (position + partitions - partition) % partitions;
            for index in 0..fft.size() {
                let product = self.spectra[partition][index] * self.history[history][index];
                self.scratch[index] += product;
            }
        }
        fft.transform(&mut self.scratch, true);
        for index in 0..BLOCK {
            self.next[index] = self.scratch[index].re + self.overlap[index];
        }
        for index in 0..self.overlap.len() {
            self.overlap[index] = self.scratch[BLOCK + index].re;
        }
        self.input.fill(0.0);
    }
}

/// A uniform partitioned convolution reverb.
pub struct ConvolutionReverb {
    sample_rate: u32,
    mix: f32,
    gain_db: f32,
    predelay_ms: f32,
    fft: Fft,
    convolvers: Vec<Convolver>,
    ir_frames: usize,
    dry: [DelayLine; MAX_CHANNELS],
    predelay: [DelayLine; MAX_CHANNELS],
    block_fill: usize,
    started: bool,
}

impl ConvolutionReverb {
    /// Build a convolution reverb with a one-sample impulse.
    pub fn new(sample_rate: u32) -> Result<Self, EffectError> {
        check_rate(sample_rate)?;
        let fft = Fft::new(FFT_SIZE);
        Ok(Self {
            sample_rate,
            mix: 0.3,
            gain_db: 0.0,
            predelay_ms: 0.0,
            convolvers: vec![Convolver::new(&[1.0], &fft)],
            ir_frames: 1,
            fft,
            dry: core::array::from_fn(|_| DelayLine::new(BLOCK + 1)),
            predelay: core::array::from_fn(|_| DelayLine::new(sample_rate as usize / 3)),
            block_fill: 0,
            started: false,
        })
    }

    /// Load a mono impulse response. The wet signal is the same on both
    /// channels.
    pub fn set_ir(&mut self, impulse: &[f32]) -> Result<(), EffectError> {
        self.validate_ir(impulse)?;
        self.convolvers = vec![Convolver::new(impulse, &self.fft)];
        self.ir_frames = impulse.len();
        self.reset_timing();
        Ok(())
    }

    /// Load a stereo impulse response pair.
    pub fn set_stereo_ir(&mut self, left: &[f32], right: &[f32]) -> Result<(), EffectError> {
        self.validate_ir(left)?;
        self.validate_ir(right)?;
        self.convolvers = vec![
            Convolver::new(left, &self.fft),
            Convolver::new(right, &self.fft),
        ];
        self.ir_frames = left.len().min(right.len());
        self.reset_timing();
        Ok(())
    }

    /// Dry/wet mix, `0.0..=1.0`.
    pub fn set_mix(&mut self, mix: f32) -> Result<(), EffectError> {
        check_value("mix", mix, 0.0, 1.0)?;
        self.mix = mix;
        Ok(())
    }

    /// Wet gain in dB, `-24..=24`.
    pub fn set_gain_db(&mut self, gain_db: f32) -> Result<(), EffectError> {
        check_value("gain_db", gain_db, -24.0, 24.0)?;
        self.gain_db = gain_db;
        Ok(())
    }

    /// Pre-delay in milliseconds, `0..=250`.
    pub fn set_predelay_ms(&mut self, predelay_ms: f32) -> Result<(), EffectError> {
        check_value("predelay_ms", predelay_ms, 0.0, 250.0)?;
        self.predelay_ms = predelay_ms;
        Ok(())
    }

    /// Current impulse length in frames.
    pub const fn impulse_frames(&self) -> usize {
        self.ir_frames
    }

    /// Clear the convolution history and the dry/predelay lines.
    pub fn reset(&mut self) {
        for convolver in &mut self.convolvers {
            for history in &mut convolver.history {
                history.fill(Complex::default());
            }
            convolver.overlap.fill(0.0);
            convolver.input.fill(0.0);
            convolver.current.fill(0.0);
            convolver.next.fill(0.0);
            convolver.history_pos = 0;
        }
        for line in &mut self.dry {
            line.reset();
        }
        for line in &mut self.predelay {
            line.reset();
        }
        self.reset_timing();
    }

    fn reset_timing(&mut self) {
        self.block_fill = 0;
        self.started = false;
        for line in &mut self.dry {
            line.reset();
        }
        for line in &mut self.predelay {
            line.reset();
        }
    }

    fn validate_ir(&self, impulse: &[f32]) -> Result<(), EffectError> {
        if impulse.is_empty() {
            return Err(EffectError::EmptyImpulse);
        }
        let limit = (self.sample_rate as f32 * MAX_IR_SECONDS) as usize;
        if impulse.len() > limit {
            return Err(EffectError::ImpulseTooLong {
                frames: impulse.len(),
                limit,
            });
        }
        for sample in impulse {
            if !sample.is_finite() {
                return Err(EffectError::InvalidValue {
                    field: "impulse",
                    value: *sample,
                });
            }
        }
        Ok(())
    }

    fn predelay_samples(&self) -> f32 {
        self.predelay_ms * 0.001 * self.sample_rate as f32
    }
}

impl Processor for ConvolutionReverb {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        copy_input(inputs, output)?;
        let channels = output.channels().min(MAX_CHANNELS);
        let predelay = self.predelay_samples();
        let wet_gain = db_to_gain(self.gain_db);
        for frame in 0..output.frames() {
            if self.block_fill == 0 {
                if self.started {
                    for convolver in &mut self.convolvers {
                        convolver.advance();
                    }
                } else {
                    self.started = true;
                }
            }
            let mut dry = [0.0_f32; MAX_CHANNELS];
            let mut wet_input = [0.0_f32; MAX_CHANNELS];
            for channel in 0..channels {
                let sample = output.channel(channel)[frame];
                self.dry[channel].write(sample);
                dry[channel] = self.dry[channel].read(BLOCK as f32);
                self.predelay[channel].write(sample);
                wet_input[channel] = self.predelay[channel].read(predelay);
            }
            if self.convolvers.len() == 1 {
                let mono = if channels >= 2 {
                    (wet_input[0] + wet_input[1]) * 0.5
                } else {
                    wet_input[0]
                };
                self.convolvers[0].input[self.block_fill] = mono;
            } else {
                self.convolvers[0].input[self.block_fill] = wet_input[0];
                if channels >= 2 {
                    self.convolvers[1].input[self.block_fill] = wet_input[1];
                }
            }
            let wet_left = self.convolvers[0].current[self.block_fill] * wet_gain;
            let wet_right = self.convolvers.get(1).map_or(wet_left, |convolver| {
                convolver.current[self.block_fill] * wet_gain
            });
            for (channel, dry) in dry.iter().enumerate().take(channels) {
                let wet = if channel == 1 { wet_right } else { wet_left };
                output.channel_mut(channel)[frame] = dry * (1.0 - self.mix) + wet * self.mix;
            }
            self.block_fill += 1;
            if self.block_fill == BLOCK {
                let fft = &self.fft;
                for convolver in &mut self.convolvers {
                    convolver.compute(fft);
                }
                self.block_fill = 0;
            }
        }
        Ok(())
    }

    fn latency(&self) -> u32 {
        BLOCK as u32
    }

    fn name(&self) -> &str {
        "convolution-reverb"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(reverb: &mut ConvolutionReverb, input: &mut AudioBlock) -> AudioBlock {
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

    fn impulse_block(channels: usize, frames: usize) -> AudioBlock {
        let mut block = AudioBlock::new(channels, frames).unwrap();
        for channel in 0..channels {
            block.channel_mut(channel)[0] = 1.0;
        }
        block
    }

    #[test]
    fn fft_round_trip_returns_the_input() {
        let fft = Fft::new(64);
        let mut data: Vec<Complex> = (0..64)
            .map(|index| Complex::new((index as f32 * 0.37).sin(), 0.0))
            .collect();
        let original = data.clone();
        fft.transform(&mut data, false);
        fft.transform(&mut data, true);
        for (value, expected) in data.iter().zip(original) {
            assert!((value.re - expected.re).abs() < 1e-4);
            assert!(value.im.abs() < 1e-4);
        }
    }

    #[test]
    fn a_delta_impulse_delays_by_one_block() {
        let mut reverb = ConvolutionReverb::new(48_000).unwrap();
        reverb.set_mix(1.0).unwrap();
        let mut input = impulse_block(1, BLOCK * 2);
        let output = render(&mut reverb, &mut input);
        assert!(output.channel(0)[..BLOCK]
            .iter()
            .all(|sample| *sample == 0.0));
        assert!((output.channel(0)[BLOCK] - 1.0).abs() < 1e-4);
        assert_eq!(reverb.latency(), BLOCK as u32);
    }

    #[test]
    fn a_two_tap_impulse_places_both_taps() {
        let mut reverb = ConvolutionReverb::new(48_000).unwrap();
        reverb.set_ir(&[1.0, 0.5]).unwrap();
        reverb.set_mix(1.0).unwrap();
        let mut input = impulse_block(1, BLOCK * 2);
        let output = render(&mut reverb, &mut input);
        assert!((output.channel(0)[BLOCK] - 1.0).abs() < 1e-4);
        assert!((output.channel(0)[BLOCK + 1] - 0.5).abs() < 1e-4);
    }

    #[test]
    fn a_dry_mix_returns_the_delayed_input() {
        let mut reverb = ConvolutionReverb::new(48_000).unwrap();
        reverb.set_mix(0.0).unwrap();
        let mut input = AudioBlock::new(1, BLOCK * 2).unwrap();
        input.channel_mut(0).fill(0.25);
        let output = render(&mut reverb, &mut input);
        assert_eq!(output.channel(0)[BLOCK], 0.25);
    }

    #[test]
    fn a_stereo_impulse_keeps_the_channels_apart() {
        let mut reverb = ConvolutionReverb::new(48_000).unwrap();
        reverb.set_stereo_ir(&[1.0], &[2.0]).unwrap();
        reverb.set_mix(1.0).unwrap();
        let mut input = impulse_block(2, BLOCK * 2);
        let output = render(&mut reverb, &mut input);
        assert!((output.channel(0)[BLOCK] - 1.0).abs() < 1e-4);
        assert!((output.channel(1)[BLOCK] - 2.0).abs() < 1e-4);
    }

    #[test]
    fn predelay_moves_the_wet_onset() {
        let mut reverb = ConvolutionReverb::new(48_000).unwrap();
        reverb.set_ir(&[1.0]).unwrap();
        reverb.set_mix(1.0).unwrap();
        reverb.set_predelay_ms(10.0).unwrap();
        let mut input = impulse_block(1, BLOCK * 3);
        let output = render(&mut reverb, &mut input);
        let onset = BLOCK + 480;
        assert!(output.channel(0)[..onset]
            .iter()
            .all(|sample| sample.abs() < 1e-6));
        assert!((output.channel(0)[onset] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn bad_impulses_and_settings_are_rejected() {
        let mut reverb = ConvolutionReverb::new(48_000).unwrap();
        assert!(reverb.set_ir(&[]).is_err());
        assert!(reverb.set_ir(&[1.0, f32::NAN]).is_err());
        let too_long = vec![1.0; (48_000.0 * MAX_IR_SECONDS) as usize + 1];
        assert!(reverb.set_ir(&too_long).is_err());
        assert!(reverb.set_mix(1.5).is_err());
        assert!(reverb.set_predelay_ms(300.0).is_err());
    }
}
