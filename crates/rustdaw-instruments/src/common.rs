//! Shared oscillator, envelope and stereo helpers.
//!
//! The reference keeps the generator envelopes in `DSP_MEnvelope`:
//! `TCustomMEnvelope` (160 B, 16 slots), `TMEnvelope` (208 B, 16 slots) and
//! `TMLFO` (240 B, 16 slots). The generator editor `TMEnvEditor` (5776 B, 92
//! slots) exposes `EnvAttWheel`, `EnvDecWheel`, `EnvSusWheel` and
//! `EnvRelWheel`, plus `LFOSpeedWheel`, `LFOTensionWheel`, `LFOSkewWheel`,
//! `LFOPWWheel`, `LFOEnableBtn` and `LFOGlobalBtn`.
//!
//! This module models that shared layer: one waveform set, one ADSR state and
//! equal-power pan. See `docs/re-notes/11-instruments.md` section 1.

use core::f32::consts::TAU;

use rustdaw_engine::AudioBlock;

use crate::InstrumentError;

/// A periodic waveform. The reference shapes are named by the generator
/// panels; the exact tables are open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Waveform {
    /// Sine wave.
    #[default]
    Sine,
    /// Triangle wave.
    Triangle,
    /// Falling saw wave.
    Saw,
    /// Square wave. The pulse width is a separate parameter.
    Square,
}

impl Waveform {
    /// One sample of the waveform at `phase` in `0.0..1.0`.
    ///
    /// `pulse_width` applies to `Square` only. It is clamped to
    /// `0.05..=0.95` so the shape never divides by zero.
    pub fn sample(self, phase: f32, pulse_width: f32) -> f32 {
        let phase = phase.rem_euclid(1.0);
        match self {
            Self::Sine => (TAU * phase).sin(),
            Self::Triangle => 1.0 - 4.0 * (phase - 0.5).abs(),
            Self::Saw => 2.0 * phase - 1.0,
            Self::Square => {
                if phase < pulse_width.clamp(0.05, 0.95) {
                    1.0
                } else {
                    -1.0
                }
            }
        }
    }
}

/// Frequency of a MIDI key, with an optional detune in cents.
pub fn midi_hz(key: u8, cents: f32) -> f32 {
    440.0 * 2.0_f32.powf((f32::from(key) - 69.0) / 12.0 + cents / 1200.0)
}

/// Playback rate for a sample at `key` from a `root` key.
///
/// The rate maps the sample rate onto the engine rate and then applies the
/// key distance in semitones plus `cents`.
pub fn sample_rate_for(engine_rate: u32, sample_rate: u32, key: u8, root: u8, cents: f32) -> f64 {
    let semitones = f64::from(key) - f64::from(root) + f64::from(cents) / 100.0;
    f64::from(sample_rate) / f64::from(engine_rate) * 2.0_f64.powf(semitones / 12.0)
}

/// Equal-power stereo gains for a pan in `-64..=64`.
///
/// The centre is -3 dB on each side, which keeps the power constant across the
/// pan range. The reference pan law is open.
pub fn pan_gains(pan: i8) -> (f32, f32) {
    let angle = (f32::from(pan.clamp(-64, 64)) + 64.0) / 128.0 * core::f32::consts::FRAC_PI_2;
    (angle.cos(), angle.sin())
}

/// Add one mono sample to a block with a pan position.
///
/// A one-channel block receives the mono sample. A block with two or more
/// channels receives equal-power left and right. Channels above two copy the
/// right signal, so the instrument never drops a sample on a multichannel bus.
pub(crate) fn add_panned(block: &mut AudioBlock, frame: usize, sample: f32, pan: i8) {
    let channels = block.channels();
    if channels == 1 {
        block.channel_mut(0)[frame] += sample;
        return;
    }
    let (left, right) = pan_gains(pan);
    block.channel_mut(0)[frame] += sample * left;
    block.channel_mut(1)[frame] += sample * right;
    for channel in 2..channels {
        block.channel_mut(channel)[frame] += sample * right;
    }
}

/// A linear ADSR envelope in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adsr {
    /// Attack time in seconds.
    pub attack: f32,
    /// Decay time in seconds.
    pub decay: f32,
    /// Sustain level in `0.0..=1.0`.
    pub sustain: f32,
    /// Release time in seconds.
    pub release: f32,
}

impl Default for Adsr {
    fn default() -> Self {
        Self {
            attack: 0.005,
            decay: 0.12,
            sustain: 0.8,
            release: 0.15,
        }
    }
}

impl Adsr {
    /// Check the time ranges and the sustain level.
    pub fn validate(&self) -> Result<(), InstrumentError> {
        for (field, value) in [
            ("attack", self.attack),
            ("decay", self.decay),
            ("release", self.release),
        ] {
            if !value.is_finite() || !(0.0..=60.0).contains(&value) {
                return Err(InstrumentError::InvalidValue { field, value });
            }
        }
        if !self.sustain.is_finite() || !(0.0..=1.0).contains(&self.sustain) {
            return Err(InstrumentError::InvalidValue {
                field: "sustain",
                value: self.sustain,
            });
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

/// Per-voice ADSR state. The transitions are linear in amplitude.
#[derive(Clone, Copy, Debug, Default)]
pub struct AdsrState {
    stage: Stage,
    level: f32,
    release_step: f32,
}

impl AdsrState {
    /// A silent, idle envelope.
    pub const fn new() -> Self {
        Self {
            stage: Stage::Idle,
            level: 0.0,
            release_step: 0.0,
        }
    }

    /// Start the attack from silence.
    pub fn trigger(&mut self) {
        self.stage = Stage::Attack;
        self.level = 0.0;
        self.release_step = 0.0;
    }

    /// Enter the release stage from the current level.
    ///
    /// A zero release time silences the envelope on the next sample.
    pub fn release(&mut self, envelope: &Adsr, sample_rate: f32) {
        if matches!(self.stage, Stage::Idle | Stage::Release) {
            return;
        }
        let seconds = envelope.release.max(1.0 / sample_rate);
        self.release_step = self.level / (seconds * sample_rate);
        self.stage = Stage::Release;
    }

    /// True while the envelope still produces sound.
    pub const fn is_active(&self) -> bool {
        !matches!(self.stage, Stage::Idle)
    }

    /// Current level without advancing.
    pub const fn level(&self) -> f32 {
        self.level
    }

    /// Advance one sample and return the new level.
    pub fn next(&mut self, envelope: &Adsr, sample_rate: f32) -> f32 {
        match self.stage {
            Stage::Idle => 0.0,
            Stage::Attack => {
                let attack = envelope.attack.max(0.0);
                if attack <= 0.0 {
                    self.level = 1.0;
                    self.stage = Stage::Decay;
                } else {
                    self.level += 1.0 / (attack * sample_rate);
                    if self.level >= 1.0 {
                        self.level = 1.0;
                        self.stage = Stage::Decay;
                    }
                }
                self.level
            }
            Stage::Decay => {
                let decay = envelope.decay.max(0.0);
                if decay <= 0.0 {
                    self.level = envelope.sustain;
                    self.stage = Stage::Sustain;
                } else {
                    self.level -= (1.0 - envelope.sustain) / (decay * sample_rate);
                    if self.level <= envelope.sustain {
                        self.level = envelope.sustain;
                        self.stage = Stage::Sustain;
                    }
                }
                self.level
            }
            Stage::Sustain => envelope.sustain,
            Stage::Release => {
                self.level -= self.release_step;
                if self.level <= 0.0 {
                    self.level = 0.0;
                    self.stage = Stage::Idle;
                }
                self.level
            }
        }
    }
}

/// Validate a finite value inside an inclusive range.
pub(crate) fn check_range(
    field: &'static str,
    value: f32,
    low: f32,
    high: f32,
) -> Result<(), InstrumentError> {
    if !value.is_finite() || !(low..=high).contains(&value) {
        return Err(InstrumentError::InvalidValue { field, value });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_basics() {
        assert!((Waveform::Sine.sample(0.25, 0.5) - 1.0).abs() < 1e-6);
        assert!((Waveform::Saw.sample(0.0, 0.5) + 1.0).abs() < 1e-6);
        assert_eq!(Waveform::Square.sample(0.1, 0.5), 1.0);
        assert_eq!(Waveform::Square.sample(0.9, 0.5), -1.0);
        assert_eq!(Waveform::Triangle.sample(0.5, 0.5), 1.0);
    }

    #[test]
    fn midi_reference_is_a440() {
        assert!((midi_hz(69, 0.0) - 440.0).abs() < 1e-3);
        assert!((midi_hz(81, 0.0) - 880.0).abs() < 1e-3);
        assert!((midi_hz(69, 1200.0) - 880.0).abs() < 1e-2);
    }

    #[test]
    fn pan_centre_is_equal_power() {
        let (left, right) = pan_gains(0);
        assert!((left - right).abs() < 1e-6);
        assert!((left * left + right * right - 1.0).abs() < 1e-6);
        assert_eq!(pan_gains(-64).0, 1.0);
        assert!(pan_gains(64).0 < 1e-6);
    }

    #[test]
    fn envelope_runs_through_all_stages() {
        let envelope = Adsr {
            attack: 0.001,
            decay: 0.001,
            sustain: 0.5,
            release: 0.001,
        };
        let rate = 48_000.0;
        let mut state = AdsrState::new();
        assert!(!state.is_active());
        state.trigger();
        let mut peak = 0.0_f32;
        for _ in 0..96 {
            peak = peak.max(state.next(&envelope, rate));
        }
        assert!(peak > 0.99);
        for _ in 0..96 {
            state.next(&envelope, rate);
        }
        assert!((state.level() - 0.5).abs() < 1e-3);
        state.release(&envelope, rate);
        for _ in 0..96 {
            state.next(&envelope, rate);
        }
        assert!(!state.is_active());
        assert_eq!(state.level(), 0.0);
    }

    #[test]
    fn zero_attack_starts_at_full_level() {
        let envelope = Adsr {
            attack: 0.0,
            decay: 0.0,
            sustain: 0.25,
            release: 0.0,
        };
        let mut state = AdsrState::new();
        state.trigger();
        assert_eq!(state.next(&envelope, 48_000.0), 1.0);
        assert_eq!(state.next(&envelope, 48_000.0), 0.25);
        state.release(&envelope, 48_000.0);
        assert_eq!(state.next(&envelope, 48_000.0), 0.0);
    }

    #[test]
    fn invalid_envelope_values_are_rejected() {
        let envelope = Adsr {
            attack: -1.0,
            ..Adsr::default()
        };
        assert!(matches!(
            envelope.validate(),
            Err(InstrumentError::InvalidValue {
                field: "attack",
                ..
            })
        ));
        let envelope = Adsr {
            sustain: 1.5,
            ..Adsr::default()
        };
        assert!(envelope.validate().is_err());
    }
}
