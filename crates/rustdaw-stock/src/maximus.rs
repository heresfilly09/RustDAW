//! Maximus: three-band multiband compressor and limiter.
//!
//! The input is split by two fourth-order Linkwitz-Riley crossovers into low,
//! mid and high bands. Each band has its own threshold, ratio, knee, attack,
//! release and makeup gain. Low and high emphasis trims sit before the band
//! compressors, and a final brickwall limiter catches the summed output.

use rustdaw_effects::{db_to_gain, gain_to_db, MAX_CHANNELS};
use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::{check_rate, StockError};

/// Bands in Maximus.
pub const MAXIMUS_BANDS: usize = 3;

/// One band of the multiband processor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaximusBand {
    /// Low band, below the low crossover.
    Low,
    /// Mid band, between the two crossovers.
    Mid,
    /// High band, above the high crossover.
    High,
}

impl MaximusBand {
    /// Bands in order.
    pub const ALL: [Self; MAXIMUS_BANDS] = [Self::Low, Self::Mid, Self::High];

    /// Band index, `0..=2`.
    pub const fn index(self) -> usize {
        match self {
            Self::Low => 0,
            Self::Mid => 1,
            Self::High => 2,
        }
    }

    /// Display name.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Mid => "Mid",
            Self::High => "High",
        }
    }
}

/// Settings of one Maximus band.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaximusBandParams {
    /// Compression threshold in dB, `-60..=0`.
    pub threshold_db: f32,
    /// Compression ratio, `1..=40`.
    pub ratio: f32,
    /// Attack time in milliseconds, `0.1..=200`.
    pub attack_ms: f32,
    /// Release time in milliseconds, `1..=2000`.
    pub release_ms: f32,
    /// Makeup gain in dB, `-24..=24`.
    pub makeup_db: f32,
    /// Soft knee width in dB, `0..=24`.
    pub knee_db: f32,
    /// Band on/off. A disabled band passes through uncompressed.
    pub enabled: bool,
}

impl Default for MaximusBandParams {
    fn default() -> Self {
        Self {
            threshold_db: -8.0,
            ratio: 3.0,
            attack_ms: 10.0,
            release_ms: 120.0,
            makeup_db: 0.0,
            knee_db: 6.0,
            enabled: true,
        }
    }
}

impl MaximusBandParams {
    /// Check every range.
    pub fn validate(&self) -> Result<(), StockError> {
        check_range("threshold_db", self.threshold_db, -60.0, 0.0)?;
        check_range("ratio", self.ratio, 1.0, 40.0)?;
        check_range("attack_ms", self.attack_ms, 0.1, 200.0)?;
        check_range("release_ms", self.release_ms, 1.0, 2_000.0)?;
        check_range("makeup_db", self.makeup_db, -24.0, 24.0)?;
        check_range("knee_db", self.knee_db, 0.0, 24.0)
    }
}

/// Maximus settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaximusParams {
    /// Settings for low, mid and high bands.
    pub bands: [MaximusBandParams; MAXIMUS_BANDS],
    /// Low/mid crossover in Hz, `20..=1000`.
    pub crossover_low_hz: f32,
    /// Mid/high crossover in Hz, `2 * crossover_low_hz..=16000`.
    pub crossover_high_hz: f32,
    /// Master limiter ceiling in dB, `-30..=0`.
    pub master_ceiling_db: f32,
    /// Master limiter release in milliseconds, `1..=1000`.
    pub master_release_ms: f32,
    /// Low-band emphasis in dB, `-12..=12`.
    pub low_emphasis_db: f32,
    /// High-band emphasis in dB, `-12..=12`.
    pub high_emphasis_db: f32,
    /// Dry/wet mix, `0..=1`.
    pub mix: f32,
}

impl Default for MaximusParams {
    fn default() -> Self {
        Self {
            bands: [MaximusBandParams::default(); MAXIMUS_BANDS],
            crossover_low_hz: 120.0,
            crossover_high_hz: 3_500.0,
            master_ceiling_db: -0.2,
            master_release_ms: 60.0,
            low_emphasis_db: 0.0,
            high_emphasis_db: 0.0,
            mix: 1.0,
        }
    }
}

impl MaximusParams {
    /// Check every range and the crossover order.
    pub fn validate(&self) -> Result<(), StockError> {
        for band in &self.bands {
            band.validate()?;
        }
        check_range("crossover_low_hz", self.crossover_low_hz, 20.0, 1_000.0)?;
        check_range("crossover_high_hz", self.crossover_high_hz, 40.0, 16_000.0)?;
        if self.crossover_high_hz <= self.crossover_low_hz * 2.0 {
            return Err(StockError::InvalidValue {
                field: "crossover_high_hz",
                value: self.crossover_high_hz,
            });
        }
        check_range("master_ceiling_db", self.master_ceiling_db, -30.0, 0.0)?;
        check_range("master_release_ms", self.master_release_ms, 1.0, 1_000.0)?;
        check_range("low_emphasis_db", self.low_emphasis_db, -12.0, 12.0)?;
        check_range("high_emphasis_db", self.high_emphasis_db, -12.0, 12.0)?;
        check_range("mix", self.mix, 0.0, 1.0)
    }
}

fn check_range(field: &'static str, value: f32, low: f32, high: f32) -> Result<(), StockError> {
    if !value.is_finite() || !(low..=high).contains(&value) {
        return Err(StockError::InvalidValue { field, value });
    }
    Ok(())
}

/// A transposed direct-form II biquad for the crossovers.
#[derive(Clone, Copy, Debug)]
struct Biq {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biq {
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

    /// Butterworth low-pass section (Q = 1 / sqrt(2)).
    fn lowpass(sample_rate: u32, frequency: f32) -> Self {
        let (sin, cos) = omega(sample_rate, frequency);
        let alpha = sin / core::f64::consts::SQRT_2;
        Self::normalized(
            (1.0 - cos) / 2.0,
            1.0 - cos,
            (1.0 - cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        )
    }

    /// Butterworth high-pass section (Q = 1 / sqrt(2)).
    fn highpass(sample_rate: u32, frequency: f32) -> Self {
        let (sin, cos) = omega(sample_rate, frequency);
        let alpha = sin / core::f64::consts::SQRT_2;
        Self::normalized(
            (1.0 + cos) / 2.0,
            -(1.0 + cos),
            (1.0 + cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        )
    }

    fn process(&mut self, input: f32) -> f32 {
        let x = f64::from(input);
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y as f32
    }
}

fn omega(sample_rate: u32, frequency: f32) -> (f64, f64) {
    let rate = f64::from(sample_rate);
    let frequency = f64::from(frequency).clamp(5.0, rate * 0.45);
    (core::f64::consts::TAU * frequency / rate).sin_cos()
}

/// A fourth-order Linkwitz-Riley section: two cascaded Butterworth biquads.
#[derive(Clone, Copy, Debug)]
struct Lr4 {
    first: Biq,
    second: Biq,
}

impl Lr4 {
    fn lowpass(sample_rate: u32, frequency: f32) -> Self {
        Self {
            first: Biq::lowpass(sample_rate, frequency),
            second: Biq::lowpass(sample_rate, frequency),
        }
    }

    fn highpass(sample_rate: u32, frequency: f32) -> Self {
        Self {
            first: Biq::highpass(sample_rate, frequency),
            second: Biq::highpass(sample_rate, frequency),
        }
    }

    fn process(&mut self, input: f32) -> f32 {
        self.second.process(self.first.process(input))
    }
}

/// Crossover state of one channel.
#[derive(Clone, Copy, Debug)]
struct Split {
    low: Lr4,
    rest: Lr4,
    mid: Lr4,
    high: Lr4,
}

impl Split {
    fn new(sample_rate: u32, low_hz: f32, high_hz: f32) -> Self {
        Self {
            low: Lr4::lowpass(sample_rate, low_hz),
            rest: Lr4::highpass(sample_rate, low_hz),
            mid: Lr4::lowpass(sample_rate, high_hz),
            high: Lr4::highpass(sample_rate, high_hz),
        }
    }

    fn process(&mut self, input: f32) -> [f32; MAXIMUS_BANDS] {
        let low = self.low.process(input);
        let rest = self.rest.process(input);
        let mid = self.mid.process(rest);
        let high = self.high.process(rest);
        [low, mid, high]
    }
}

fn one_pole(ms: f32, rate: f32) -> f32 {
    if ms <= 0.0 {
        0.0
    } else {
        (-1.0 / (f64::from(ms) * 0.001 * f64::from(rate))).exp() as f32
    }
}

fn soft_knee_reduction(level_db: f32, threshold_db: f32, ratio: f32, knee_db: f32) -> f32 {
    let over = level_db - threshold_db;
    let slope = 1.0 / ratio.max(1.0) - 1.0;
    if knee_db <= 0.0 {
        if over > 0.0 {
            over * slope
        } else {
            0.0
        }
    } else if over <= -knee_db / 2.0 {
        0.0
    } else if over >= knee_db / 2.0 {
        over * slope
    } else {
        let t = over + knee_db / 2.0;
        slope * t * t / (2.0 * knee_db)
    }
}

/// The Maximus multiband compressor and limiter.
pub struct Maximus {
    sample_rate: u32,
    params: MaximusParams,
    splits: [Split; MAX_CHANNELS],
    band_attack: [f32; MAXIMUS_BANDS],
    band_release: [f32; MAXIMUS_BANDS],
    band_envelope_db: [f32; MAXIMUS_BANDS],
    master_gain: f32,
}

impl Maximus {
    /// Build Maximus with flat defaults.
    pub fn new(sample_rate: u32) -> Result<Self, StockError> {
        check_rate(sample_rate)?;
        let params = MaximusParams::default();
        let mut maximus = Self {
            sample_rate,
            params,
            splits: core::array::from_fn(|_| Split::new(sample_rate, 120.0, 3_500.0)),
            band_attack: [0.0; MAXIMUS_BANDS],
            band_release: [0.0; MAXIMUS_BANDS],
            band_envelope_db: [0.0; MAXIMUS_BANDS],
            master_gain: 1.0,
        };
        maximus.refresh();
        Ok(maximus)
    }

    /// Current settings.
    pub const fn params(&self) -> MaximusParams {
        self.params
    }

    /// Replace every setting after validation.
    pub fn set_params(&mut self, params: MaximusParams) -> Result<(), StockError> {
        params.validate()?;
        let crossovers_changed = params.crossover_low_hz != self.params.crossover_low_hz
            || params.crossover_high_hz != self.params.crossover_high_hz;
        self.params = params;
        if crossovers_changed {
            let low = self.params.crossover_low_hz;
            let high = self.params.crossover_high_hz;
            self.splits = core::array::from_fn(|_| Split::new(self.sample_rate, low, high));
        }
        self.refresh();
        Ok(())
    }

    /// Replace one band's settings.
    pub fn set_band(
        &mut self,
        band: MaximusBand,
        params: MaximusBandParams,
    ) -> Result<(), StockError> {
        params.validate()?;
        let mut all = self.params;
        all.bands[band.index()] = params;
        self.set_params(all)
    }

    /// Clear the crossover, compressor and limiter state.
    pub fn reset(&mut self) {
        let low = self.params.crossover_low_hz;
        let high = self.params.crossover_high_hz;
        self.splits = core::array::from_fn(|_| Split::new(self.sample_rate, low, high));
        self.band_envelope_db = [0.0; MAXIMUS_BANDS];
        self.master_gain = 1.0;
    }

    /// Gain reduction of one band in dB, a negative number.
    pub fn band_gain_reduction_db(&self, band: MaximusBand) -> f32 {
        self.band_envelope_db[band.index()]
    }

    /// Master limiter gain reduction in dB, a negative number.
    pub fn master_gain_reduction_db(&self) -> f32 {
        gain_to_db(self.master_gain)
    }

    /// Master limiter ceiling in dB.
    pub const fn ceiling_db(&self) -> f32 {
        self.params.master_ceiling_db
    }

    fn refresh(&mut self) {
        let rate = self.sample_rate as f32;
        for index in 0..MAXIMUS_BANDS {
            let band = self.params.bands[index];
            self.band_attack[index] = one_pole(band.attack_ms, rate);
            self.band_release[index] = one_pole(band.release_ms, rate);
        }
    }

    fn master_release(&self) -> f32 {
        one_pole(self.params.master_release_ms, self.sample_rate as f32)
    }
}

impl Processor for Maximus {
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
        let mix = self.params.mix;
        let low_gain = db_to_gain(self.params.low_emphasis_db);
        let high_gain = db_to_gain(self.params.high_emphasis_db);
        let ceiling = db_to_gain(self.params.master_ceiling_db);
        let master_release = self.master_release();
        let mut dry = [0.0_f32; MAX_CHANNELS];
        let mut bands = [[0.0_f32; MAX_CHANNELS]; MAXIMUS_BANDS];
        let mut gains = [1.0_f32; MAXIMUS_BANDS];
        for frame in 0..frames {
            for channel in 0..channels {
                let sample = output.channel(channel)[frame];
                dry[channel] = sample;
                let split = self.splits[channel].process(sample);
                bands[0][channel] = split[0] * low_gain;
                bands[1][channel] = split[1];
                bands[2][channel] = split[2] * high_gain;
            }
            let mut post = [0.0_f32; MAX_CHANNELS];
            for band in 0..MAXIMUS_BANDS {
                let settings = self.params.bands[band];
                if settings.enabled {
                    let mut peak = 0.0_f32;
                    for value in bands[band].iter().take(channels) {
                        peak = peak.max(value.abs());
                    }
                    let target = soft_knee_reduction(
                        gain_to_db(peak),
                        settings.threshold_db,
                        settings.ratio,
                        settings.knee_db,
                    );
                    let coefficient = if target < self.band_envelope_db[band] {
                        self.band_attack[band]
                    } else {
                        self.band_release[band]
                    };
                    self.band_envelope_db[band] =
                        coefficient * self.band_envelope_db[band] + (1.0 - coefficient) * target;
                } else {
                    self.band_envelope_db[band] = 0.0;
                }
                gains[band] = db_to_gain(self.band_envelope_db[band] + settings.makeup_db);
                for channel in 0..channels {
                    post[channel] += bands[band][channel] * gains[band];
                }
            }
            let mut peak = 0.0_f32;
            for (channel, slot) in post.iter_mut().enumerate().take(channels) {
                let wet = *slot * mix + dry[channel] * (1.0 - mix);
                *slot = wet;
                peak = peak.max(wet.abs());
            }
            if peak > ceiling {
                self.master_gain = (ceiling / peak).min(self.master_gain);
            } else {
                self.master_gain = master_release * self.master_gain + (1.0 - master_release);
            }
            self.master_gain = self.master_gain.clamp(0.0, 1.0);
            for (channel, value) in post.iter().enumerate().take(channels) {
                output.channel_mut(channel)[frame] =
                    (*value * self.master_gain).clamp(-ceiling, ceiling);
            }
        }
        Ok(())
    }

    fn name(&self) -> &str {
        "maximus"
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

    fn run(effect: &mut Maximus, input: &AudioBlock, blocks: usize) -> Vec<f32> {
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

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn invalid_parameters_are_rejected() {
        let mut maximus = Maximus::new(48_000).unwrap();
        let mut params = MaximusParams::default();
        params.bands[1].ratio = 0.5;
        assert!(maximus.set_params(params).is_err());
        let mut params = MaximusParams::default();
        params.crossover_high_hz = params.crossover_low_hz;
        assert!(maximus.set_params(params).is_err());
        let band = MaximusBandParams {
            threshold_db: 5.0,
            ..MaximusBandParams::default()
        };
        assert!(maximus.set_band(MaximusBand::Low, band).is_err());
        assert!(Maximus::new(1_000).is_err());
    }

    #[test]
    fn silence_stays_silent() {
        let mut maximus = Maximus::new(48_000).unwrap();
        let input = AudioBlock::new(2, 512).unwrap();
        let out = run(&mut maximus, &input, 4);
        assert!(out.iter().all(|sample| *sample == 0.0));
        assert_eq!(maximus.band_gain_reduction_db(MaximusBand::Low), 0.0);
    }

    #[test]
    fn flat_settings_pass_the_signal() {
        let mut maximus = Maximus::new(48_000).unwrap();
        let mut params = MaximusParams::default();
        for band in &mut params.bands {
            band.ratio = 1.0;
        }
        maximus.set_params(params).unwrap();
        let input = sine(1_000.0, 0.2, 2_048);
        let out = run(&mut maximus, &input, 8);
        let input_rms = rms(input.channel(0));
        let output_rms = rms(&out[out.len() / 2..]);
        assert!(
            (output_rms - input_rms).abs() < input_rms * 0.1,
            "crossover sum changed level: {input_rms} vs {output_rms}"
        );
    }

    #[test]
    fn low_band_compresses_a_bass_sine_only() {
        let mut maximus = Maximus::new(48_000).unwrap();
        let mut params = MaximusParams::default();
        params.bands[0] = MaximusBandParams {
            threshold_db: -20.0,
            ratio: 8.0,
            attack_ms: 2.0,
            release_ms: 80.0,
            makeup_db: 0.0,
            knee_db: 3.0,
            enabled: true,
        };
        for band in &mut params.bands[1..] {
            band.ratio = 1.0;
        }
        maximus.set_params(params).unwrap();
        let input = sine(100.0, 0.6, 1_024);
        let out = run(&mut maximus, &input, 30);
        assert!(
            maximus.band_gain_reduction_db(MaximusBand::Low) < -3.0,
            "low band did not compress: {}",
            maximus.band_gain_reduction_db(MaximusBand::Low)
        );
        assert_eq!(maximus.band_gain_reduction_db(MaximusBand::Mid), 0.0);
        assert_eq!(maximus.band_gain_reduction_db(MaximusBand::High), 0.0);
        assert!(rms(&out[out.len() / 2..]) < rms(input.channel(0)));
    }

    #[test]
    fn high_band_compresses_a_treble_sine_only() {
        let mut maximus = Maximus::new(48_000).unwrap();
        let mut params = MaximusParams::default();
        params.bands[2] = MaximusBandParams {
            threshold_db: -20.0,
            ratio: 8.0,
            attack_ms: 2.0,
            release_ms: 80.0,
            makeup_db: 0.0,
            knee_db: 3.0,
            enabled: true,
        };
        for band in &mut params.bands[..2] {
            band.ratio = 1.0;
        }
        maximus.set_params(params).unwrap();
        let input = sine(7_000.0, 0.6, 1_024);
        run(&mut maximus, &input, 30);
        assert!(maximus.band_gain_reduction_db(MaximusBand::High) < -3.0);
        assert_eq!(maximus.band_gain_reduction_db(MaximusBand::Low), 0.0);
        assert_eq!(maximus.band_gain_reduction_db(MaximusBand::Mid), 0.0);
    }

    #[test]
    fn master_limiter_clamps_and_reports_reduction() {
        let mut maximus = Maximus::new(48_000).unwrap();
        let mut params = MaximusParams::default();
        for band in &mut params.bands {
            band.threshold_db = -30.0;
            band.ratio = 1.0;
            band.makeup_db = 18.0;
        }
        params.master_ceiling_db = -3.0;
        maximus.set_params(params).unwrap();
        let input = sine(440.0, 0.5, 1_024);
        let out = run(&mut maximus, &input, 20);
        let ceiling = db_to_gain(-3.0);
        let peak = out
            .iter()
            .fold(0.0_f32, |max, sample| max.max(sample.abs()));
        assert!(peak <= ceiling + 1e-3, "peak {peak} above {ceiling}");
        assert!(peak > ceiling * 0.9, "limiter clamped too far: {peak}");
        assert!(maximus.master_gain_reduction_db() < 0.0);
    }

    #[test]
    fn mix_and_emphasis_change_the_output() {
        let input = sine(80.0, 0.2, 1_024);
        let mut dry = Maximus::new(48_000).unwrap();
        let mut params = MaximusParams::default();
        for band in &mut params.bands {
            band.ratio = 1.0;
        }
        params.mix = 0.0;
        dry.set_params(params).unwrap();
        let flat = run(&mut dry, &input, 8);
        for (out, source) in flat.iter().zip(input.channel(0).iter().cycle()) {
            assert!((out - source).abs() < 1e-6);
        }

        let mut boosted = Maximus::new(48_000).unwrap();
        let mut params = MaximusParams::default();
        for band in &mut params.bands {
            band.ratio = 1.0;
        }
        params.low_emphasis_db = 6.0;
        boosted.set_params(params).unwrap();
        let loud = run(&mut boosted, &input, 8);
        assert!(rms(&loud[loud.len() / 2..]) > rms(&flat[flat.len() / 2..]) * 1.3);
    }
}
