//! Shared DSP: decibels, biquads, delay storage, peak lookahead and input
//! checking.
//!
//! The lookahead peak detector copies `TPeakLookahead` (`DSP_Lookahead`,
//! 88 B / 4 slots): a power-of-two ring of samples, one peak per block and a
//! held peak over the block ring. The delay storage copies the `TDelayLine`
//! pointer/length buffer (`DSP_Reverb`, 40 B). See
//! `docs/re-notes/09-built-in-effects.md` sections 2.1 and 2.2.

use core::f64::consts::TAU;

use rustdaw_engine::graph::Inputs;
use rustdaw_engine::{AudioBlock, EngineError};

use crate::EffectError;

/// Convert decibels to a linear gain.
pub fn db_to_gain(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

/// Convert a linear gain to decibels. A zero or negative gain returns
/// `-120.0`, so a log call site never sees minus infinity.
pub fn gain_to_db(gain: f32) -> f32 {
    if gain <= 0.0 {
        -120.0
    } else {
        20.0 * gain.log10()
    }
}

/// Check a sample rate.
pub(crate) fn check_rate(rate: u32) -> Result<(), EffectError> {
    if (crate::MIN_SAMPLE_RATE..=crate::MAX_SAMPLE_RATE).contains(&rate) {
        Ok(())
    } else {
        Err(EffectError::InvalidSampleRate(rate))
    }
}

/// Check a finite value inside an inclusive range.
pub(crate) fn check_value(
    field: &'static str,
    value: f32,
    low: f32,
    high: f32,
) -> Result<(), EffectError> {
    if !value.is_finite() || !(low..=high).contains(&value) {
        return Err(EffectError::InvalidValue { field, value });
    }
    Ok(())
}

/// Copy the single input into the output, or report the input count.
pub(crate) fn copy_input(inputs: Inputs<'_>, output: &mut AudioBlock) -> Result<(), EngineError> {
    if inputs.len() != 1 {
        return Err(EngineError::InputCount {
            expected: 1,
            actual: inputs.len(),
        });
    }
    output.copy_from(&inputs[0])
}

/// One-pole smoothing coefficient for a time in milliseconds.
pub(crate) fn one_pole(ms: f32, rate: f32) -> f32 {
    if ms <= 0.0 {
        0.0
    } else {
        (-1.0 / (f64::from(ms) * 0.001 * f64::from(rate))).exp() as f32
    }
}

/// A direct-form-II transposed biquad with `f64` state.
#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Default for Biquad {
    fn default() -> Self {
        Self::identity()
    }
}

impl Biquad {
    /// A filter that returns its input unchanged.
    pub const fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// A peaking EQ band from the RBJ cookbook.
    pub fn peaking(sample_rate: u32, frequency: f32, gain_db: f32, q: f32) -> Self {
        let rate = f64::from(sample_rate);
        let frequency = f64::from(frequency).clamp(10.0, rate * 0.45);
        let q = f64::from(q.max(0.05));
        let a = 10.0_f64.powf(f64::from(gain_db) / 40.0);
        let w0 = TAU * frequency / rate;
        let alpha = w0.sin() / (2.0 * q);
        let cos = w0.cos();
        Self::normalized(
            1.0 + alpha * a,
            -2.0 * cos,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos,
            1.0 - alpha / a,
        )
    }

    fn normalized(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Process one sample.
    pub fn process(&mut self, input: f32) -> f32 {
        let x = f64::from(input);
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y as f32
    }

    /// Clear the filter state, keeping the coefficients.
    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    /// Magnitude response at one frequency. Test and analysis helper.
    pub fn magnitude(self, sample_rate: u32, frequency: f32) -> f32 {
        let rate = f64::from(sample_rate);
        let w = TAU * f64::from(frequency) / rate;
        let (sin, cos) = w.sin_cos();
        let zr = cos;
        let zi = -sin;
        let numerator = (self.b0, self.b1, self.b2);
        let denominator = (1.0, self.a1, self.a2);
        let eval = |(c0, c1, c2): (f64, f64, f64)| {
            let re = c0 + c1 * zr + c2 * (zr * zr - zi * zi);
            let im = c1 * zi + c2 * 2.0 * zr * zi;
            (re * re + im * im).sqrt()
        };
        (eval(numerator) / eval(denominator)) as f32
    }
}

/// A power-of-two ring buffer of samples with fractional read.
#[derive(Clone, Debug)]
pub struct DelayLine {
    buffer: Vec<f32>,
    write: usize,
    mask: usize,
}

impl DelayLine {
    /// Create a line that holds `max_frames` samples.
    pub fn new(max_frames: usize) -> Self {
        let capacity = max_frames.max(1).next_power_of_two();
        Self {
            buffer: vec![0.0; capacity],
            write: 0,
            mask: capacity - 1,
        }
    }

    /// Clear every stored sample.
    pub fn reset(&mut self) {
        self.buffer.fill(0.0);
        self.write = 0;
    }

    /// Largest delay in samples.
    pub const fn capacity(&self) -> usize {
        self.buffer.len()
    }

    /// Write one sample and advance.
    pub fn write(&mut self, sample: f32) {
        self.buffer[self.write] = sample;
        self.write = (self.write + 1) & self.mask;
    }

    /// Read a fractional delay. Zero returns the last written sample.
    pub fn read(&self, delay: f32) -> f32 {
        let limit = (self.buffer.len() - 1) as f32;
        let delay = delay.clamp(0.0, limit);
        let position = self.write as f32 - 1.0 - delay;
        let base = position.floor();
        let fraction = position - base;
        let first = (base as isize).rem_euclid(self.buffer.len() as isize) as usize;
        let second = (first + 1) & self.mask;
        self.buffer[first] * (1.0 - fraction) + self.buffer[second] * fraction
    }
}

/// A rolling absolute peak with block peaks and a held maximum.
///
/// The shape follows `TPeakLookahead`: one ring of samples, one ring of block
/// peaks and a held peak. The held value is never below the peak of the
/// current block, so a window shorter than one block still detects a peak.
#[derive(Clone, Debug)]
pub struct LookaheadPeak {
    samples: Vec<f32>,
    peaks: Vec<f32>,
    write: usize,
    peak_write: usize,
    block_peak: f32,
    held: f32,
    mask: usize,
}

impl LookaheadPeak {
    /// Create a detector for a window in samples.
    pub fn new(window: usize) -> Self {
        let window = window.max(1);
        let block = window.next_power_of_two();
        let peak_count = window.div_ceil(block).max(1);
        Self {
            samples: vec![0.0; block],
            peaks: vec![0.0; peak_count],
            write: 0,
            peak_write: 0,
            block_peak: 0.0,
            held: 0.0,
            mask: block - 1,
        }
    }

    /// Clear every stored peak.
    pub fn reset(&mut self) {
        self.samples.fill(0.0);
        self.peaks.fill(0.0);
        self.write = 0;
        self.peak_write = 0;
        self.block_peak = 0.0;
        self.held = 0.0;
    }

    /// Push one sample and return the held peak.
    pub fn push(&mut self, sample: f32) -> f32 {
        let magnitude = sample.abs();
        self.samples[self.write] = magnitude;
        self.write = (self.write + 1) & self.mask;
        self.block_peak = self.block_peak.max(magnitude);
        if self.write == 0 {
            self.peaks[self.peak_write] = self.block_peak;
            self.peak_write = (self.peak_write + 1) % self.peaks.len();
            self.block_peak = 0.0;
            self.held = self
                .peaks
                .iter()
                .copied()
                .fold(0.0_f32, f32::max)
                .max(self.block_peak);
        }
        self.held.max(self.block_peak)
    }
}

/// Largest absolute sample of one frame across the block.
pub(crate) fn frame_peak(block: &AudioBlock, frame: usize, channels: usize) -> f32 {
    (0..channels)
        .map(|channel| block.channel(channel)[frame].abs())
        .fold(0.0_f32, f32::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decibel_round_trip() {
        assert!((db_to_gain(0.0) - 1.0).abs() < 1e-6);
        assert!((db_to_gain(6.020_6) - 2.0).abs() < 1e-3);
        assert!((gain_to_db(db_to_gain(-12.0)) + 12.0).abs() < 1e-4);
        assert_eq!(gain_to_db(0.0), -120.0);
    }

    #[test]
    fn delay_line_reads_whole_and_fractional_delays() {
        let mut line = DelayLine::new(8);
        for sample in 1..=4 {
            line.write(sample as f32);
        }
        assert_eq!(line.read(0.0), 4.0);
        assert_eq!(line.read(1.0), 3.0);
        assert!((line.read(0.5) - 3.5).abs() < 1e-6);
        assert_eq!(line.read(4.0), 0.0);
    }

    #[test]
    fn delay_line_wraps_and_reports_capacity() {
        let mut line = DelayLine::new(3);
        assert_eq!(line.capacity(), 4);
        for sample in 1..=6 {
            line.write(sample as f32);
        }
        assert_eq!(line.read(0.0), 6.0);
        assert_eq!(line.read(2.0), 4.0);
    }

    #[test]
    fn lookahead_holds_the_block_peak() {
        let mut detector = LookaheadPeak::new(8);
        let mut peak = 0.0_f32;
        for sample in [0.0, 1.0, -2.0, 0.5, 0.0, 0.0, 0.0, 0.0] {
            peak = detector.push(sample);
        }
        assert!((peak - 2.0).abs() < 1e-6);
        for _ in 0..8 {
            detector.push(0.0);
        }
        assert!(detector.push(0.0) < 1e-6);
    }

    #[test]
    fn biquad_identity_and_peak() {
        let mut flat = Biquad::identity();
        assert_eq!(flat.process(0.25), 0.25);
        let peak = Biquad::peaking(48_000, 1_000.0, 6.0, 1.0);
        assert!((peak.magnitude(48_000, 1_000.0) - db_to_gain(6.0)).abs() < 0.05);
        assert!((peak.magnitude(48_000, 20.0) - 1.0).abs() < 0.1);
    }
}
