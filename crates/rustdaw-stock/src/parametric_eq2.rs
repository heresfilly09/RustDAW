//! Fruity Parametric EQ 2: seven-band visual parametric equalizer.
//!
//! Each band has a filter kind, frequency, gain, Q and enable flag. The kinds
//! are the six FL types: low-pass, band (peaking), high-pass, low shelf, high
//! shelf and notch. `magnitude_db` evaluates the combined filter response for
//! the frequency graph, and `BAND_COLORS` / `BAND_NAMES` drive the band handles.

use rustdaw_effects::MAX_CHANNELS;
use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::{check_rate, StockError};

/// Bands in Parametric EQ 2.
pub const EQ2_BANDS: usize = 7;

/// Default band names shown in the editor.
pub const BAND_NAMES: [&str; EQ2_BANDS] = [
    "Band 1", "Band 2", "Band 3", "Band 4", "Band 5", "Band 6", "Band 7",
];

/// Default band handle colors as `0xRRGGBB`, red through violet.
pub const BAND_COLORS: [u32; EQ2_BANDS] = [
    0xE6_5A_4B, 0xEE_9A_3A, 0xE8_D2_4A, 0x6F_C4_5C, 0x43_B8_C8, 0x5B_88_E0, 0xA9_75_D8,
];

/// Filter kind of one band.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eq2BandType {
    /// Low-pass filter. Gain is ignored.
    LowPass,
    /// Peaking band filter.
    Band,
    /// High-pass filter. Gain is ignored.
    HighPass,
    /// Low shelf.
    LowShelf,
    /// High shelf.
    HighShelf,
    /// Notch filter. Gain is ignored.
    Notch,
}

impl Eq2BandType {
    /// Every kind in selector order.
    pub const ALL: [Self; 6] = [
        Self::LowPass,
        Self::Band,
        Self::HighPass,
        Self::LowShelf,
        Self::HighShelf,
        Self::Notch,
    ];

    /// Display name.
    pub const fn label(self) -> &'static str {
        match self {
            Self::LowPass => "Low-pass",
            Self::Band => "Band",
            Self::HighPass => "High-pass",
            Self::LowShelf => "Low shelf",
            Self::HighShelf => "High shelf",
            Self::Notch => "Notch",
        }
    }
}

/// Settings of one EQ band.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eq2Band {
    /// Filter kind.
    pub kind: Eq2BandType,
    /// Centre or corner frequency in Hz, `20..=20000`.
    pub frequency: f32,
    /// Gain in dB, `-24..=24`.
    pub gain_db: f32,
    /// Quality factor, `0.1..=20`.
    pub q: f32,
    /// Band on/off.
    pub enabled: bool,
}

impl Eq2Band {
    /// A flat peaking band.
    pub const fn new(frequency: f32) -> Self {
        Self {
            kind: Eq2BandType::Band,
            frequency,
            gain_db: 0.0,
            q: 1.0,
            enabled: true,
        }
    }

    /// Check every range.
    pub fn validate(&self) -> Result<(), StockError> {
        check_range("frequency", self.frequency, 20.0, 20_000.0)?;
        check_range("gain_db", self.gain_db, -24.0, 24.0)?;
        check_range("q", self.q, 0.1, 20.0)
    }
}

/// The seven default flat bands, spaced across the audible range.
pub const DEFAULT_EQ2_BANDS: [Eq2Band; EQ2_BANDS] = [
    Eq2Band::new(40.0),
    Eq2Band::new(100.0),
    Eq2Band::new(250.0),
    Eq2Band::new(800.0),
    Eq2Band::new(2_500.0),
    Eq2Band::new(8_000.0),
    Eq2Band::new(16_000.0),
];

fn check_range(field: &'static str, value: f32, low: f32, high: f32) -> Result<(), StockError> {
    if !value.is_finite() || !(low..=high).contains(&value) {
        return Err(StockError::InvalidValue { field, value });
    }
    Ok(())
}

/// A normalized RBJ biquad with a magnitude evaluator.
#[derive(Clone, Copy, Debug)]
struct Filter {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Filter {
    const fn identity() -> Self {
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

    fn design(sample_rate: u32, band: &Eq2Band) -> Self {
        let analog_gain = matches!(
            band.kind,
            Eq2BandType::Band | Eq2BandType::LowShelf | Eq2BandType::HighShelf
        );
        if analog_gain && band.gain_db.abs() < 1e-6 {
            return Self::identity();
        }
        let rate = f64::from(sample_rate);
        let frequency = f64::from(band.frequency).clamp(5.0, rate * 0.48);
        let q = f64::from(band.q.max(0.05));
        let w0 = core::f64::consts::TAU * frequency / rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let a = 10.0_f64.powf(f64::from(band.gain_db) / 40.0);
        match band.kind {
            Eq2BandType::LowPass => Self::normalized(
                (1.0 - cos) / 2.0,
                1.0 - cos,
                (1.0 - cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            Eq2BandType::HighPass => Self::normalized(
                (1.0 + cos) / 2.0,
                -(1.0 + cos),
                (1.0 + cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            Eq2BandType::Band => Self::normalized(
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            Eq2BandType::Notch => {
                Self::normalized(1.0, -2.0 * cos, 1.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
            }
            Eq2BandType::LowShelf => {
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                Self::normalized(
                    a * ((a + 1.0) - (a - 1.0) * cos + two_sqrt_a_alpha),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - two_sqrt_a_alpha),
                    (a + 1.0) + (a - 1.0) * cos + two_sqrt_a_alpha,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - two_sqrt_a_alpha,
                )
            }
            Eq2BandType::HighShelf => {
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                Self::normalized(
                    a * ((a + 1.0) + (a - 1.0) * cos + two_sqrt_a_alpha),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - two_sqrt_a_alpha),
                    (a + 1.0) - (a - 1.0) * cos + two_sqrt_a_alpha,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - two_sqrt_a_alpha,
                )
            }
        }
    }

    fn process(&mut self, input: f32) -> f32 {
        let x = f64::from(input);
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y as f32
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    fn magnitude(self, sample_rate: u32, frequency: f32) -> f32 {
        let rate = f64::from(sample_rate);
        let omega = core::f64::consts::TAU * f64::from(frequency) / rate;
        let (sin, cos) = omega.sin_cos();
        let eval = |c0: f64, c1: f64, c2: f64| {
            let real = c0 + c1 * cos + c2 * (cos * cos - sin * sin);
            let imag = -(c1 * sin + 2.0 * c2 * cos * sin);
            (real * real + imag * imag).sqrt()
        };
        let numerator = eval(self.b0, self.b1, self.b2);
        let denominator = eval(1.0, self.a1, self.a2);
        if denominator <= f64::EPSILON {
            0.0
        } else {
            (numerator / denominator) as f32
        }
    }
}

/// The seven-band Parametric EQ 2.
pub struct ParametricEq2 {
    sample_rate: u32,
    bands: [Eq2Band; EQ2_BANDS],
    filters: [[Filter; EQ2_BANDS]; MAX_CHANNELS],
}

impl ParametricEq2 {
    /// Build a flat seven-band EQ.
    pub fn new(sample_rate: u32) -> Result<Self, StockError> {
        check_rate(sample_rate)?;
        let mut eq = Self {
            sample_rate,
            bands: DEFAULT_EQ2_BANDS,
            filters: [[Filter::identity(); EQ2_BANDS]; MAX_CHANNELS],
        };
        for index in 0..EQ2_BANDS {
            eq.design(index);
        }
        Ok(eq)
    }

    /// Current bands.
    pub const fn bands(&self) -> &[Eq2Band; EQ2_BANDS] {
        &self.bands
    }

    /// One band.
    pub fn band(&self, index: usize) -> Option<Eq2Band> {
        self.bands.get(index).copied()
    }

    /// Replace one band and clear its filter state.
    pub fn set_band(&mut self, index: usize, band: Eq2Band) -> Result<(), StockError> {
        if index >= EQ2_BANDS {
            return Err(StockError::InvalidIndex(index));
        }
        band.validate()?;
        self.bands[index] = band;
        self.design(index);
        Ok(())
    }

    /// Set one band's gain in dB.
    pub fn set_gain(&mut self, index: usize, gain_db: f32) -> Result<(), StockError> {
        let mut band = self
            .bands
            .get(index)
            .copied()
            .ok_or(StockError::InvalidIndex(index))?;
        band.gain_db = gain_db;
        self.set_band(index, band)
    }

    /// Set one band's frequency in Hz.
    pub fn set_frequency(&mut self, index: usize, frequency: f32) -> Result<(), StockError> {
        let mut band = self
            .bands
            .get(index)
            .copied()
            .ok_or(StockError::InvalidIndex(index))?;
        band.frequency = frequency;
        self.set_band(index, band)
    }

    /// Set one band's Q.
    pub fn set_q(&mut self, index: usize, q: f32) -> Result<(), StockError> {
        let mut band = self
            .bands
            .get(index)
            .copied()
            .ok_or(StockError::InvalidIndex(index))?;
        band.q = q;
        self.set_band(index, band)
    }

    /// Set one band's filter kind.
    pub fn set_kind(&mut self, index: usize, kind: Eq2BandType) -> Result<(), StockError> {
        let mut band = self
            .bands
            .get(index)
            .copied()
            .ok_or(StockError::InvalidIndex(index))?;
        band.kind = kind;
        self.set_band(index, band)
    }

    /// Enable or bypass one band.
    pub fn set_enabled(&mut self, index: usize, enabled: bool) -> Result<(), StockError> {
        let mut band = self
            .bands
            .get(index)
            .copied()
            .ok_or(StockError::InvalidIndex(index))?;
        band.enabled = enabled;
        self.set_band(index, band)
    }

    /// Clear every filter state.
    pub fn reset(&mut self) {
        for filters in &mut self.filters {
            for filter in filters {
                filter.reset();
            }
        }
    }

    /// Combined linear magnitude response at one frequency.
    pub fn magnitude(&self, frequency: f32) -> f32 {
        let top = (self.sample_rate as f32 * 0.45).min(20_000.0);
        let frequency = if frequency.is_finite() {
            frequency.clamp(1.0, top)
        } else {
            1.0
        };
        let mut magnitude = 1.0_f64;
        for (index, band) in self.bands.iter().enumerate() {
            if !band.enabled {
                continue;
            }
            let response = self.filters[0][index].magnitude(self.sample_rate, frequency);
            magnitude *= f64::from(response);
        }
        magnitude as f32
    }

    /// Combined magnitude response at one frequency in dB, for the EQ graph.
    /// Frequencies below 1 Hz and above 20 kHz are clamped to the plotted range.
    pub fn magnitude_db(&self, frequency: f32) -> f32 {
        let magnitude = self.magnitude(frequency);
        if magnitude <= 1e-9 {
            -180.0
        } else {
            (20.0 * magnitude.log10()).clamp(-180.0, 60.0)
        }
    }

    /// Fill `out` with the dB response at each frequency.
    pub fn response_db(&self, frequencies: &[f32], out: &mut [f32]) {
        for (frequency, slot) in frequencies.iter().zip(out.iter_mut()) {
            *slot = self.magnitude_db(*frequency);
        }
    }

    fn design(&mut self, index: usize) {
        let band = self.bands[index];
        for channel in 0..MAX_CHANNELS {
            self.filters[channel][index] = Filter::design(self.sample_rate, &band);
        }
    }
}

impl Processor for ParametricEq2 {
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
        let mut active = [false; EQ2_BANDS];
        for (index, band) in self.bands.iter().enumerate() {
            active[index] = band.enabled;
        }
        for channel in 0..channels {
            let filters = &mut self.filters[channel];
            for sample in output.channel_mut(channel) {
                let mut value = *sample;
                for (filter, on) in filters.iter_mut().zip(active.iter()) {
                    if *on {
                        value = filter.process(value);
                    }
                }
                *sample = value;
            }
        }
        Ok(())
    }

    fn name(&self) -> &str {
        "parametric-eq-2"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(frequency: f32, amplitude: f32, frames: usize) -> AudioBlock {
        let mut block = AudioBlock::new(1, frames).unwrap();
        for (index, sample) in block.channel_mut(0).iter_mut().enumerate() {
            *sample =
                (core::f32::consts::TAU * frequency * index as f32 / 48_000.0).sin() * amplitude;
        }
        block
    }

    fn run(eq: &mut ParametricEq2, input: &AudioBlock, blocks: usize) -> Vec<f32> {
        let mut out = Vec::new();
        let mut output = AudioBlock::new(input.channels(), input.frames()).unwrap();
        for _ in 0..blocks {
            eq.process(
                &BlockContext::new(48_000, input.frames(), 0),
                Inputs::direct(&[input]),
                &mut output,
            )
            .unwrap();
            out.extend_from_slice(output.channel(0));
        }
        out
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn band_table_has_seven_named_colored_bands() {
        assert_eq!(EQ2_BANDS, 7);
        assert_eq!(BAND_NAMES.len(), 7);
        assert_eq!(BAND_COLORS.len(), 7);
        for (index, color) in BAND_COLORS.iter().enumerate() {
            assert!(!BAND_NAMES[index].is_empty());
            for other in BAND_COLORS.iter().take(index) {
                assert_ne!(color, other);
            }
        }
        assert_eq!(Eq2BandType::ALL.len(), 6);
        for kind in Eq2BandType::ALL {
            assert!(!kind.label().is_empty());
        }
    }

    #[test]
    fn invalid_values_are_rejected() {
        let mut eq = ParametricEq2::new(48_000).unwrap();
        assert!(eq.set_frequency(0, 5.0).is_err());
        assert!(eq.set_gain(0, 30.0).is_err());
        assert!(eq.set_q(0, 0.0).is_err());
        assert!(eq.set_gain(7, 1.0).is_err());
        let mut band = Eq2Band::new(1_000.0);
        band.frequency = f32::NAN;
        assert!(eq.set_band(0, band).is_err());
        assert!(ParametricEq2::new(100).is_err());
    }

    #[test]
    fn flat_defaults_pass_the_signal_unchanged() {
        let mut eq = ParametricEq2::new(48_000).unwrap();
        let input = sine(1_000.0, 0.25, 2_048);
        let out = run(&mut eq, &input, 4);
        for (out, source) in out.iter().zip(input.channel(0).iter().cycle()) {
            assert!((out - source).abs() < 1e-5, "{out} vs {source}");
        }
        assert!((eq.magnitude_db(1_000.0)).abs() < 1e-4);
    }

    #[test]
    fn silence_stays_silent() {
        let mut eq = ParametricEq2::new(48_000).unwrap();
        eq.set_gain(4, 12.0).unwrap();
        let input = AudioBlock::new(2, 512).unwrap();
        let out = run(&mut eq, &input, 4);
        assert!(out.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn a_band_boost_raises_the_response_and_the_signal() {
        let mut eq = ParametricEq2::new(48_000).unwrap();
        eq.set_frequency(4, 1_000.0).unwrap();
        eq.set_q(4, 1.0).unwrap();
        eq.set_gain(4, 6.0).unwrap();
        let response = eq.magnitude_db(1_000.0);
        assert!((response - 6.0).abs() < 0.2, "response {response} dB");
        assert!(eq.magnitude_db(20_000.0).abs() < 0.5);
        let input = sine(1_000.0, 0.1, 48_000);
        let out = run(&mut eq, &input, 1);
        let gain = rms(&out[16_000..]) / rms(&input.channel(0)[16_000..]);
        let expected = 10.0_f32.powf(response / 20.0);
        assert!((gain - expected).abs() < 0.05, "gain {gain} vs {expected}");
        // The drawn response matches the rendered gain.
        let measured_db = 20.0 * gain.log10();
        assert!((measured_db - response).abs() < 0.5);
    }

    #[test]
    fn a_cut_lowers_the_response() {
        let mut eq = ParametricEq2::new(48_000).unwrap();
        eq.set_frequency(2, 250.0).unwrap();
        eq.set_q(2, 2.0).unwrap();
        eq.set_gain(2, -12.0).unwrap();
        let response = eq.magnitude_db(250.0);
        assert!((response + 12.0).abs() < 0.2, "response {response} dB");
    }

    #[test]
    fn low_pass_and_high_pass_shapes_the_spectrum() {
        let mut low_pass = ParametricEq2::new(48_000).unwrap();
        low_pass.set_kind(6, Eq2BandType::LowPass).unwrap();
        low_pass.set_frequency(6, 500.0).unwrap();
        low_pass.set_q(6, 0.707).unwrap();
        assert!(low_pass.magnitude_db(5_000.0) < -15.0);
        assert!(low_pass.magnitude_db(100.0).abs() < 1.0);

        let mut high_pass = ParametricEq2::new(48_000).unwrap();
        high_pass.set_kind(0, Eq2BandType::HighPass).unwrap();
        high_pass.set_frequency(0, 2_000.0).unwrap();
        high_pass.set_q(0, 0.707).unwrap();
        assert!(high_pass.magnitude_db(100.0) < -15.0);
        assert!(high_pass.magnitude_db(8_000.0).abs() < 1.0);
    }

    #[test]
    fn notch_and_shelves_match_their_response() {
        let mut notch = ParametricEq2::new(48_000).unwrap();
        notch.set_kind(3, Eq2BandType::Notch).unwrap();
        notch.set_frequency(3, 1_000.0).unwrap();
        notch.set_q(3, 4.0).unwrap();
        assert!(notch.magnitude_db(1_000.0) < -40.0);
        assert!(notch.magnitude_db(100.0).abs() < 1.0);

        let mut shelf = ParametricEq2::new(48_000).unwrap();
        shelf.set_kind(0, Eq2BandType::LowShelf).unwrap();
        shelf.set_frequency(0, 200.0).unwrap();
        shelf.set_gain(0, 6.0).unwrap();
        assert!((shelf.magnitude_db(20.0) - 6.0).abs() < 0.5);
        assert!(shelf.magnitude_db(10_000.0).abs() < 0.5);

        let mut high_shelf = ParametricEq2::new(48_000).unwrap();
        high_shelf.set_kind(6, Eq2BandType::HighShelf).unwrap();
        high_shelf.set_frequency(6, 4_000.0).unwrap();
        high_shelf.set_gain(6, -6.0).unwrap();
        assert!((high_shelf.magnitude_db(16_000.0) + 6.0).abs() < 1.0);
        assert!(high_shelf.magnitude_db(100.0).abs() < 0.5);
    }

    #[test]
    fn disable_bypasses_one_band_and_curve_fills() {
        let mut eq = ParametricEq2::new(48_000).unwrap();
        eq.set_gain(4, 12.0).unwrap();
        assert!(eq.magnitude_db(2_500.0) > 10.0);
        eq.set_enabled(4, false).unwrap();
        assert!(eq.magnitude_db(2_500.0).abs() < 1e-4);
        let frequencies = [20.0, 100.0, 1_000.0, 10_000.0, 20_000.0];
        let mut curve = [0.0_f32; 5];
        eq.response_db(&frequencies, &mut curve);
        for (frequency, value) in frequencies.iter().zip(curve.iter()) {
            assert!((eq.magnitude_db(*frequency) - value).abs() < 1e-5);
        }
        eq.reset();
        assert!(eq.band(4).unwrap().gain_db == 12.0);
    }
}
