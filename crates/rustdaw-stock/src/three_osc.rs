//! 3x Osc: three-oscillator subtractive generator.
//!
//! The installed FL Studio 2026 generator exposes three oscillators, each with
//! a waveform, phase offset, coarse and fine tuning, pan and volume, followed
//! by an amplitude envelope, a filter and an LFO. This module models that
//! layout with a fixed sixteen-voice pool and a state-variable low-pass
//! filter. Saw and square waves use polyBLEP correction to keep aliasing low.
//! See `docs/re-notes/21-fl-stock-plugins-re.md`.

use core::f32::consts::TAU;

use rustdaw_engine::{AudioBlock, EngineError, Instrument, NoteEvent, NoteEventKind};
use rustdaw_instruments::{Adsr, AdsrState};

use crate::{check_rate, StockError};

/// Oscillators in one 3x Osc voice.
pub const OSCILLATORS: usize = 3;

/// Voices that can sound at once.
pub const MAX_VOICES: usize = 16;

/// Note events one block can hold.
pub const MAX_PENDING: usize = 64;

/// Waveform of one oscillator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OscWave {
    /// Sine wave.
    #[default]
    Sine,
    /// Triangle wave.
    Triangle,
    /// Falling saw wave with polyBLEP correction.
    Saw,
    /// Square wave with polyBLEP correction.
    Square,
    /// White noise from a per-voice xorshift source.
    Noise,
}

/// Settings of one oscillator.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OscSettings {
    /// Waveform.
    pub waveform: OscWave,
    /// Start phase, `0.0..=1.0`.
    pub phase: f32,
    /// Coarse tune in semitones, `-24..=24`.
    pub coarse: i8,
    /// Fine tune in cents, `-100..=100`.
    pub fine: f32,
    /// Stereo position, `-64..=64`.
    pub pan: i8,
    /// Oscillator volume, `0.0..=1.0`.
    pub volume: f32,
}

impl Default for OscSettings {
    fn default() -> Self {
        Self {
            waveform: OscWave::Sine,
            phase: 0.0,
            coarse: 0,
            fine: 0.0,
            pan: 0,
            volume: 1.0,
        }
    }
}

impl OscSettings {
    /// Check every range.
    pub fn validate(&self) -> Result<(), StockError> {
        if !self.phase.is_finite() || !(0.0..=1.0).contains(&self.phase) {
            return Err(StockError::InvalidValue {
                field: "phase",
                value: self.phase,
            });
        }
        if !(-24..=24).contains(&self.coarse) {
            return Err(StockError::InvalidValue {
                field: "coarse",
                value: f32::from(self.coarse),
            });
        }
        if !self.fine.is_finite() || !(-100.0..=100.0).contains(&self.fine) {
            return Err(StockError::InvalidValue {
                field: "fine",
                value: self.fine,
            });
        }
        if !(-64..=64).contains(&self.pan) {
            return Err(StockError::InvalidValue {
                field: "osc pan",
                value: f32::from(self.pan),
            });
        }
        if !self.volume.is_finite() || !(0.0..=1.0).contains(&self.volume) {
            return Err(StockError::InvalidValue {
                field: "osc volume",
                value: self.volume,
            });
        }
        Ok(())
    }
}

/// Amplitude envelope in seconds and a sustain level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnvParams {
    /// Attack time in seconds, `0.0..=30.0`.
    pub attack: f32,
    /// Decay time in seconds, `0.0..=30.0`.
    pub decay: f32,
    /// Sustain level, `0.0..=1.0`.
    pub sustain: f32,
    /// Release time in seconds, `0.0..=30.0`.
    pub release: f32,
}

impl Default for EnvParams {
    fn default() -> Self {
        Self {
            attack: 0.004,
            decay: 0.15,
            sustain: 0.8,
            release: 0.12,
        }
    }
}

impl EnvParams {
    /// Check every range.
    pub fn validate(&self) -> Result<(), StockError> {
        for (field, value) in [
            ("attack", self.attack),
            ("decay", self.decay),
            ("release", self.release),
        ] {
            if !value.is_finite() || !(0.0..=30.0).contains(&value) {
                return Err(StockError::InvalidValue { field, value });
            }
        }
        if !self.sustain.is_finite() || !(0.0..=1.0).contains(&self.sustain) {
            return Err(StockError::InvalidValue {
                field: "sustain",
                value: self.sustain,
            });
        }
        Ok(())
    }

    fn to_adsr(self) -> Adsr {
        Adsr {
            attack: self.attack,
            decay: self.decay,
            sustain: self.sustain,
            release: self.release,
        }
    }
}

/// Low-pass filter settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilterSettings {
    /// Base cutoff in Hz, `20.0..=20000.0`.
    pub cutoff_hz: f32,
    /// Resonance, `0.0..=1.0`.
    pub resonance: f32,
    /// Envelope amount in octaves at the envelope peak, `0.0..=1.0` maps to
    /// `0..=4` octaves above the base cutoff.
    pub env_amount: f32,
}

impl Default for FilterSettings {
    fn default() -> Self {
        Self {
            cutoff_hz: 12_000.0,
            resonance: 0.1,
            env_amount: 0.0,
        }
    }
}

impl FilterSettings {
    /// Check every range.
    pub fn validate(&self) -> Result<(), StockError> {
        if !self.cutoff_hz.is_finite() || !(20.0..=20_000.0).contains(&self.cutoff_hz) {
            return Err(StockError::InvalidValue {
                field: "cutoff_hz",
                value: self.cutoff_hz,
            });
        }
        if !self.resonance.is_finite() || !(0.0..=1.0).contains(&self.resonance) {
            return Err(StockError::InvalidValue {
                field: "resonance",
                value: self.resonance,
            });
        }
        if !self.env_amount.is_finite() || !(0.0..=1.0).contains(&self.env_amount) {
            return Err(StockError::InvalidValue {
                field: "env_amount",
                value: self.env_amount,
            });
        }
        Ok(())
    }
}

/// What the LFO changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LfoTarget {
    /// Cutoff, up to three octaves.
    #[default]
    Filter,
    /// Pitch, up to one semitone.
    Pitch,
    /// Volume, up to sixty percent amplitude modulation.
    Volume,
}

/// LFO settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LfoSettings {
    /// LFO waveform.
    pub waveform: OscWave,
    /// Rate in Hz, `0.01..=20.0`.
    pub rate_hz: f32,
    /// Amount, `0.0..=1.0`.
    pub amount: f32,
    /// Target parameter.
    pub target: LfoTarget,
}

impl Default for LfoSettings {
    fn default() -> Self {
        Self {
            waveform: OscWave::Sine,
            rate_hz: 5.0,
            amount: 0.0,
            target: LfoTarget::Filter,
        }
    }
}

impl LfoSettings {
    /// Check every range.
    pub fn validate(&self) -> Result<(), StockError> {
        if self.waveform == OscWave::Noise {
            return Err(StockError::InvalidValue {
                field: "lfo waveform",
                value: f32::NAN,
            });
        }
        if !self.rate_hz.is_finite() || !(0.01..=20.0).contains(&self.rate_hz) {
            return Err(StockError::InvalidValue {
                field: "lfo rate_hz",
                value: self.rate_hz,
            });
        }
        if !self.amount.is_finite() || !(0.0..=1.0).contains(&self.amount) {
            return Err(StockError::InvalidValue {
                field: "lfo amount",
                value: self.amount,
            });
        }
        Ok(())
    }
}

/// One sample of a waveform with a polyBLEP-corrected edge.
fn waveform_sample(wave: OscWave, phase: f32, dt: f32, noise: &mut u32) -> f32 {
    match wave {
        OscWave::Sine => (TAU * phase).sin(),
        OscWave::Triangle => 1.0 - 4.0 * (phase - 0.5).abs(),
        OscWave::Saw => 2.0 * phase - 1.0 - poly_blep(phase, dt),
        OscWave::Square => {
            let raw = if phase < 0.5 { 1.0 } else { -1.0 };
            raw - poly_blep(phase, dt) + poly_blep((phase + 0.5).fract(), dt)
        }
        OscWave::Noise => {
            let mut value = *noise;
            value ^= value << 13;
            value ^= value >> 17;
            value ^= value << 5;
            *noise = value;
            value as f32 / u32::MAX as f32 * 2.0 - 1.0
        }
    }
}

fn poly_blep(phase: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        return 0.0;
    }
    if phase < dt {
        let t = phase / dt;
        t + t - t * t - 1.0
    } else if phase > 1.0 - dt {
        let t = (phase - 1.0) / dt;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

fn pan_gains(pan: i8) -> (f32, f32) {
    let angle = (f32::from(pan.clamp(-64, 64)) + 64.0) / 128.0 * core::f32::consts::FRAC_PI_2;
    (angle.cos(), angle.sin())
}

fn add_stereo(output: &mut AudioBlock, frame: usize, left: f32, right: f32) {
    let channels = output.channels();
    if channels == 1 {
        output.channel_mut(0)[frame] += (left + right) * 0.5;
        return;
    }
    output.channel_mut(0)[frame] += left;
    output.channel_mut(1)[frame] += right;
    for channel in 2..channels {
        output.channel_mut(channel)[frame] += right;
    }
}

#[derive(Clone, Copy, Default)]
struct Svf {
    ic1: f32,
    ic2: f32,
}

impl Svf {
    fn lowpass(&mut self, input: f32, g: f32, k: f32) -> f32 {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = input - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        if !self.ic1.is_finite() {
            self.ic1 = 0.0;
        }
        if !self.ic2.is_finite() {
            self.ic2 = 0.0;
        }
        v2
    }
}

#[derive(Clone, Copy)]
struct OscVoice {
    key: u8,
    note_id: u64,
    velocity: f32,
    frequency: f32,
    pitch_cents: f32,
    phases: [f32; OSCILLATORS],
    noise: u32,
    amp: AdsrState,
    released: bool,
    filter: [Svf; 2],
    lfo_phase: f32,
    age: u64,
}

/// The 3x Osc generator.
pub struct ThreeOsc {
    sample_rate: f32,
    gain: f32,
    oscillators: [OscSettings; OSCILLATORS],
    envelope: EnvParams,
    filter: FilterSettings,
    lfo: LfoSettings,
    pitch_bend_cents: f32,
    voices: [Option<OscVoice>; MAX_VOICES],
    pending: [Option<(usize, NoteEvent)>; MAX_PENDING],
    pending_len: usize,
    age: u64,
}

impl ThreeOsc {
    /// Build a 3x Osc with a sine main oscillator and two silent helpers.
    pub fn new(sample_rate: u32) -> Result<Self, StockError> {
        check_rate(sample_rate)?;
        let mut oscillators = [OscSettings::default(); OSCILLATORS];
        oscillators[1] = OscSettings {
            waveform: OscWave::Saw,
            fine: 7.0,
            volume: 0.0,
            ..OscSettings::default()
        };
        oscillators[2] = OscSettings {
            waveform: OscWave::Square,
            fine: -7.0,
            coarse: -12,
            volume: 0.0,
            ..OscSettings::default()
        };
        Ok(Self {
            sample_rate: sample_rate as f32,
            gain: 0.5,
            oscillators,
            envelope: EnvParams::default(),
            filter: FilterSettings::default(),
            lfo: LfoSettings::default(),
            pitch_bend_cents: 0.0,
            voices: [const { None }; MAX_VOICES],
            pending: [None; MAX_PENDING],
            pending_len: 0,
            age: 0,
        })
    }

    /// Output gain.
    pub const fn gain(&self) -> f32 {
        self.gain
    }

    /// Set the output gain, `0.0..=1.0`.
    pub fn set_gain(&mut self, gain: f32) -> Result<(), StockError> {
        if !gain.is_finite() || !(0.0..=1.0).contains(&gain) {
            return Err(StockError::InvalidValue {
                field: "gain",
                value: gain,
            });
        }
        self.gain = gain;
        Ok(())
    }

    /// One oscillator.
    pub fn oscillator(&self, index: usize) -> Option<&OscSettings> {
        self.oscillators.get(index)
    }

    /// All three oscillators.
    pub fn oscillators(&self) -> &[OscSettings; OSCILLATORS] {
        &self.oscillators
    }

    /// Replace one oscillator.
    pub fn set_oscillator(
        &mut self,
        index: usize,
        settings: OscSettings,
    ) -> Result<(), StockError> {
        if index >= OSCILLATORS {
            return Err(StockError::InvalidIndex(index));
        }
        settings.validate()?;
        self.oscillators[index] = settings;
        Ok(())
    }

    /// Change one oscillator's waveform.
    pub fn set_waveform(&mut self, index: usize, waveform: OscWave) -> Result<(), StockError> {
        let mut settings = *self
            .oscillators
            .get(index)
            .ok_or(StockError::InvalidIndex(index))?;
        settings.waveform = waveform;
        self.set_oscillator(index, settings)
    }

    /// Change one oscillator's start phase in `0.0..=1.0`.
    pub fn set_osc_phase(&mut self, index: usize, phase: f32) -> Result<(), StockError> {
        let mut settings = *self
            .oscillators
            .get(index)
            .ok_or(StockError::InvalidIndex(index))?;
        settings.phase = phase;
        self.set_oscillator(index, settings)
    }

    /// Change one oscillator's coarse tune in `-24..=24` semitones.
    pub fn set_coarse(&mut self, index: usize, semitones: i8) -> Result<(), StockError> {
        let mut settings = *self
            .oscillators
            .get(index)
            .ok_or(StockError::InvalidIndex(index))?;
        settings.coarse = semitones;
        self.set_oscillator(index, settings)
    }

    /// Change one oscillator's fine tune in `-100..=100` cents.
    pub fn set_fine(&mut self, index: usize, cents: f32) -> Result<(), StockError> {
        let mut settings = *self
            .oscillators
            .get(index)
            .ok_or(StockError::InvalidIndex(index))?;
        settings.fine = cents;
        self.set_oscillator(index, settings)
    }

    /// Change one oscillator's pan in `-64..=64`.
    pub fn set_pan(&mut self, index: usize, pan: i8) -> Result<(), StockError> {
        let mut settings = *self
            .oscillators
            .get(index)
            .ok_or(StockError::InvalidIndex(index))?;
        settings.pan = pan;
        self.set_oscillator(index, settings)
    }

    /// Change one oscillator's volume in `0.0..=1.0`.
    pub fn set_volume(&mut self, index: usize, volume: f32) -> Result<(), StockError> {
        let mut settings = *self
            .oscillators
            .get(index)
            .ok_or(StockError::InvalidIndex(index))?;
        settings.volume = volume;
        self.set_oscillator(index, settings)
    }

    /// Amplitude envelope.
    pub const fn envelope(&self) -> EnvParams {
        self.envelope
    }

    /// Replace the amplitude envelope.
    pub fn set_envelope(&mut self, envelope: EnvParams) -> Result<(), StockError> {
        envelope.validate()?;
        self.envelope = envelope;
        Ok(())
    }

    /// Filter settings.
    pub const fn filter(&self) -> FilterSettings {
        self.filter
    }

    /// Replace the filter settings.
    pub fn set_filter(&mut self, filter: FilterSettings) -> Result<(), StockError> {
        filter.validate()?;
        self.filter = filter;
        Ok(())
    }

    /// LFO settings.
    pub const fn lfo(&self) -> LfoSettings {
        self.lfo
    }

    /// Replace the LFO settings.
    pub fn set_lfo(&mut self, lfo: LfoSettings) -> Result<(), StockError> {
        lfo.validate()?;
        self.lfo = lfo;
        Ok(())
    }

    /// Global pitch bend in cents, `-1200.0..=1200.0`.
    pub fn set_pitch_bend(&mut self, cents: f32) -> Result<(), StockError> {
        if !cents.is_finite() || !(-1_200.0..=1_200.0).contains(&cents) {
            return Err(StockError::InvalidValue {
                field: "pitch bend",
                value: cents,
            });
        }
        self.pitch_bend_cents = cents;
        Ok(())
    }

    /// Global pitch bend in cents.
    pub const fn pitch_bend(&self) -> f32 {
        self.pitch_bend_cents
    }

    /// Number of sounding voices.
    pub fn active_voices(&self) -> usize {
        self.voices.iter().flatten().count()
    }

    fn start_voice(&mut self, event: &NoteEvent) {
        if event.velocity == 0 || event.key > 127 {
            return;
        }
        let mut phases = [0.0_f32; OSCILLATORS];
        for (phase, settings) in phases.iter_mut().zip(self.oscillators.iter()) {
            *phase = settings.phase.fract();
        }
        let voice = OscVoice {
            key: event.key,
            note_id: event.note_id,
            velocity: f32::from(event.velocity.min(127)) / 127.0,
            frequency: midi_hz(event.key),
            pitch_cents: event.pitch,
            phases,
            noise: (event.note_id as u32)
                .wrapping_mul(0x9E37_79B9)
                .wrapping_add(u32::from(event.key) + 1)
                | 1,
            amp: AdsrState::new(),
            released: false,
            filter: [Svf::default(); 2],
            lfo_phase: 0.0,
            age: self.age,
        };
        self.age = self.age.wrapping_add(1);
        let slot = self.voices.iter().position(Option::is_none).or_else(|| {
            self.voices
                .iter()
                .enumerate()
                .filter_map(|(index, voice)| voice.as_ref().map(|voice| (index, voice.age)))
                .min_by_key(|(_, age)| *age)
                .map(|(index, _)| index)
        });
        if let Some(index) = slot {
            let mut voice = voice;
            voice.amp.trigger();
            self.voices[index] = Some(voice);
        }
    }

    fn stop_voice(&mut self, event: &NoteEvent) {
        let envelope = self.envelope.to_adsr();
        let sample_rate = self.sample_rate;
        for voice in self.voices.iter_mut().flatten() {
            let matches = if event.note_id != 0 {
                voice.note_id == event.note_id
            } else {
                voice.key == event.key
            };
            if matches && !voice.released {
                voice.amp.release(&envelope, sample_rate);
                voice.released = true;
            }
        }
    }

    fn render_frame(&mut self, output: &mut AudioBlock, frame: usize) {
        let sample_rate = self.sample_rate;
        let gain = self.gain;
        let envelope = self.envelope.to_adsr();
        let filter = self.filter;
        let lfo = self.lfo;
        let oscillators = self.oscillators;
        let bend = self.pitch_bend_cents;
        let nyquist = sample_rate * 0.45;
        let k = 1.0 / (0.5 + filter.resonance * 9.5);
        let lfo_step = lfo.rate_hz / sample_rate;
        for slot in self.voices.iter_mut() {
            let mut dead = false;
            if let Some(voice) = slot.as_mut() {
                let env_level = voice.amp.next(&envelope, sample_rate);
                let lfo_value = if lfo.amount > 0.0 {
                    let mut noise = 0;
                    waveform_sample(lfo.waveform, voice.lfo_phase, lfo_step, &mut noise)
                } else {
                    0.0
                };
                voice.lfo_phase = (voice.lfo_phase + lfo_step).fract();
                let pitch_cents = voice.pitch_cents
                    + bend
                    + if lfo.target == LfoTarget::Pitch {
                        lfo_value * lfo.amount * 100.0
                    } else {
                        0.0
                    };
                let base = voice.frequency * 2.0_f32.powf(pitch_cents / 1_200.0);
                let mut left = 0.0_f32;
                let mut right = 0.0_f32;
                for (index, settings) in oscillators.iter().enumerate() {
                    let settings = *settings;
                    if settings.volume <= 0.0 {
                        continue;
                    }
                    let ratio =
                        2.0_f32.powf((f32::from(settings.coarse) + settings.fine / 100.0) / 12.0);
                    let dt = (base * ratio / sample_rate).clamp(0.0, 0.49);
                    let phase = voice.phases[index];
                    let sample = waveform_sample(settings.waveform, phase, dt, &mut voice.noise)
                        * settings.volume;
                    voice.phases[index] = (phase + dt).fract();
                    let (l, r) = pan_gains(settings.pan);
                    left += sample * l;
                    right += sample * r;
                }
                let cutoff = if lfo.target == LfoTarget::Filter {
                    filter.cutoff_hz
                        * 2.0_f32.powf(
                            filter.env_amount * env_level * 4.0 + lfo_value * lfo.amount * 3.0,
                        )
                } else {
                    filter.cutoff_hz * 2.0_f32.powf(filter.env_amount * env_level * 4.0)
                }
                .clamp(20.0, nyquist.max(20.0));
                let g = (core::f32::consts::PI * cutoff / sample_rate).tan();
                let left = voice.filter[0].lowpass(left, g, k);
                let right = voice.filter[1].lowpass(right, g, k);
                let mut amp = env_level
                    * voice.velocity
                    * if lfo.target == LfoTarget::Volume {
                        (1.0 + lfo_value * lfo.amount * 0.6).max(0.0)
                    } else {
                        1.0
                    };
                amp *= gain;
                let sample_left = (left * amp).clamp(-1.0, 1.0);
                let sample_right = (right * amp).clamp(-1.0, 1.0);
                add_stereo(output, frame, sample_left, sample_right);
                if voice.released && !voice.amp.is_active() {
                    dead = true;
                }
            }
            if dead {
                *slot = None;
            }
        }
    }
}

impl Instrument for ThreeOsc {
    fn reset(&mut self) {
        for slot in &mut self.voices {
            *slot = None;
        }
        self.pending = [None; MAX_PENDING];
        self.pending_len = 0;
        self.age = 0;
    }

    fn note(&mut self, event: &NoteEvent, offset: usize) {
        if self.pending_len == MAX_PENDING {
            return;
        }
        self.pending[self.pending_len] = Some((offset, *event));
        self.pending_len += 1;
    }

    fn render(&mut self, output: &mut AudioBlock) -> Result<(), EngineError> {
        let frames = output.frames();
        let mut index = 0;
        for frame in 0..frames {
            while index < self.pending_len {
                let Some((offset, event)) = self.pending[index] else {
                    break;
                };
                if offset != frame {
                    break;
                }
                match event.kind {
                    NoteEventKind::On if event.velocity > 0 => self.start_voice(&event),
                    NoteEventKind::Off => self.stop_voice(&event),
                    _ => {}
                }
                index += 1;
            }
            self.render_frame(output, frame);
        }
        self.pending = [None; MAX_PENDING];
        self.pending_len = 0;
        Ok(())
    }
}

fn midi_hz(key: u8) -> f32 {
    440.0 * 2.0_f32.powf((f32::from(key) - 69.0) / 12.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(kind: NoteEventKind, key: u8, note_id: u64) -> NoteEvent {
        NoteEvent {
            kind,
            tick: 0,
            track: 0,
            pattern: 1,
            key,
            velocity: 127,
            pan: 0,
            pitch: 0.0,
            slide: false,
            porta: false,
            note_id,
        }
    }

    fn render_frames(instrument: &mut ThreeOsc, frames: usize) -> AudioBlock {
        let mut block = AudioBlock::new(2, frames).unwrap();
        instrument.render(&mut block).unwrap();
        block
    }

    fn flat_envelope() -> EnvParams {
        EnvParams {
            attack: 0.0,
            decay: 0.0,
            sustain: 1.0,
            release: 0.02,
        }
    }

    fn sine_only() -> ThreeOsc {
        let mut synth = ThreeOsc::new(48_000).unwrap();
        synth.set_gain(1.0).unwrap();
        synth.set_envelope(flat_envelope()).unwrap();
        synth
    }

    fn rising_crossings(samples: &[f32]) -> usize {
        samples
            .windows(2)
            .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
            .count()
    }

    fn peak(block: &AudioBlock) -> f32 {
        block
            .channel(0)
            .iter()
            .chain(block.channel(1).iter())
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    }

    #[test]
    fn invalid_rates_and_parameters_are_rejected() {
        assert_eq!(
            ThreeOsc::new(0).err(),
            Some(StockError::InvalidSampleRate(0))
        );
        assert!(ThreeOsc::new(384_001).is_err());
        let mut synth = ThreeOsc::new(48_000).unwrap();
        assert_eq!(
            synth.set_oscillator(3, OscSettings::default()),
            Err(StockError::InvalidIndex(3))
        );
        assert!(matches!(
            synth.set_volume(0, 1.5),
            Err(StockError::InvalidValue {
                field: "osc volume",
                ..
            })
        ));
        assert!(matches!(
            synth.set_fine(0, 101.0),
            Err(StockError::InvalidValue { field: "fine", .. })
        ));
        assert!(synth.set_osc_phase(0, 1.5).is_err());
        assert!(synth.set_coarse(0, 25).is_err());
        assert!(synth.set_pan(0, 65).is_err());
        assert!(synth.set_gain(f32::NAN).is_err());
        assert!(synth
            .set_envelope(EnvParams {
                attack: -1.0,
                ..EnvParams::default()
            })
            .is_err());
        assert!(synth
            .set_filter(FilterSettings {
                resonance: 2.0,
                ..FilterSettings::default()
            })
            .is_err());
        assert!(synth
            .set_filter(FilterSettings {
                cutoff_hz: 10.0,
                ..FilterSettings::default()
            })
            .is_err());
        assert!(synth
            .set_lfo(LfoSettings {
                rate_hz: 0.0,
                ..LfoSettings::default()
            })
            .is_err());
        assert!(synth.set_pitch_bend(2_000.0).is_err());
    }

    #[test]
    fn a_note_produces_finite_audible_audio_and_release_decays() {
        let mut synth = ThreeOsc::new(48_000).unwrap();
        synth.note(&note(NoteEventKind::On, 69, 1), 0);
        let block = render_frames(&mut synth, 512);
        assert!(block.channel(0).iter().all(|sample| sample.is_finite()));
        assert!(peak(&block) > 0.01, "the default sine was silent");
        assert_eq!(synth.active_voices(), 1);

        synth.note(&note(NoteEventKind::Off, 69, 1), 0);
        let tail = render_frames(&mut synth, 12_000);
        assert!(
            tail.channel(0).iter().all(|sample| sample.is_finite()),
            "release left non-finite samples"
        );
        assert!(tail.channel(0)[0].abs() > 0.0, "release dropped instantly");
        let last = tail.channel(0)[tail.channel(0).len() - 1];
        assert!(last.abs() < 1e-6, "release did not fade out: {last}");
        assert_eq!(synth.active_voices(), 0);
    }

    #[test]
    fn two_notes_render_together_and_pan_works() {
        let mut synth = sine_only();
        synth.note(&note(NoteEventKind::On, 60, 1), 0);
        synth.note(&note(NoteEventKind::On, 67, 2), 0);
        let block = render_frames(&mut synth, 256);
        assert_eq!(synth.active_voices(), 2);
        assert!(peak(&block) > 0.05);

        let mut panned = sine_only();
        panned.set_pan(0, -64).unwrap();
        panned.note(&note(NoteEventKind::On, 60, 1), 0);
        let block = render_frames(&mut panned, 256);
        let left = block
            .channel(0)
            .iter()
            .fold(0.0_f32, |peak, s| peak.max(s.abs()));
        let right = block
            .channel(1)
            .iter()
            .fold(0.0_f32, |peak, s| peak.max(s.abs()));
        assert!(left > 0.1, "left peak {left}");
        assert!(right < 1e-3, "right peak {right} leaked");
    }

    #[test]
    fn changing_the_waveform_changes_the_audio() {
        let mut sine = sine_only();
        sine.note(&note(NoteEventKind::On, 60, 1), 0);
        let sine_block = render_frames(&mut sine, 512);

        let mut saw = sine_only();
        saw.set_waveform(0, OscWave::Saw).unwrap();
        saw.note(&note(NoteEventKind::On, 60, 1), 0);
        let saw_block = render_frames(&mut saw, 512);

        let mut square = sine_only();
        square.set_waveform(0, OscWave::Square).unwrap();
        square.note(&note(NoteEventKind::On, 60, 1), 0);
        let square_block = render_frames(&mut square, 512);

        let mut noise = sine_only();
        noise.set_waveform(0, OscWave::Noise).unwrap();
        noise.note(&note(NoteEventKind::On, 60, 1), 0);
        let noise_block = render_frames(&mut noise, 512);

        assert_ne!(sine_block.channel(0), saw_block.channel(0));
        assert_ne!(saw_block.channel(0), square_block.channel(0));
        assert_ne!(sine_block.channel(0), noise_block.channel(0));
        for block in [&saw_block, &square_block, &noise_block] {
            assert!(block.channel(0).iter().all(|s| s.is_finite()));
        }
    }

    #[test]
    fn coarse_tune_and_pitch_bend_shift_the_pitch() {
        let mut base = sine_only();
        base.set_filter(FilterSettings {
            cutoff_hz: 20_000.0,
            resonance: 0.0,
            env_amount: 0.0,
        })
        .unwrap();
        base.note(&note(NoteEventKind::On, 69, 1), 0);
        let block = render_frames(&mut base, 48_000);
        let base_crossings = rising_crossings(block.channel(0));
        assert!(
            (base_crossings as i32 - 440).abs() <= 4,
            "base crossings {base_crossings}"
        );

        let mut octave = sine_only();
        octave.set_filter(base.filter()).unwrap();
        octave.set_coarse(0, 12).unwrap();
        octave.note(&note(NoteEventKind::On, 69, 1), 0);
        let block = render_frames(&mut octave, 48_000);
        let octave_crossings = rising_crossings(block.channel(0));
        assert!(
            (octave_crossings as i32 - 880).abs() <= 4,
            "octave crossings {octave_crossings}"
        );

        let mut bent = sine_only();
        bent.set_filter(base.filter()).unwrap();
        bent.set_pitch_bend(1_200.0).unwrap();
        bent.note(&note(NoteEventKind::On, 69, 1), 0);
        let block = render_frames(&mut bent, 48_000);
        let bent_crossings = rising_crossings(block.channel(0));
        assert!(
            (bent_crossings as i32 - 880).abs() <= 4,
            "bent crossings {bent_crossings}"
        );

        let mut event_pitch = sine_only();
        event_pitch.set_filter(base.filter()).unwrap();
        let mut on = note(NoteEventKind::On, 69, 1);
        on.pitch = 1_200.0;
        event_pitch.note(&on, 0);
        let block = render_frames(&mut event_pitch, 48_000);
        let event_crossings = rising_crossings(block.channel(0));
        assert!(
            (event_crossings as i32 - 880).abs() <= 4,
            "event pitch crossings {event_crossings}"
        );
    }

    #[test]
    fn three_oscillators_stack_and_filter_removes_high_end() {
        let mut synth = sine_only();
        synth.set_waveform(0, OscWave::Saw).unwrap();
        synth.set_volume(1, 0.6).unwrap();
        synth.set_waveform(1, OscWave::Saw).unwrap();
        synth.set_volume(2, 0.4).unwrap();
        synth.set_waveform(2, OscWave::Square).unwrap();
        synth
            .set_filter(FilterSettings {
                cutoff_hz: 150.0,
                resonance: 0.0,
                env_amount: 0.0,
            })
            .unwrap();
        synth.note(&note(NoteEventKind::On, 48, 1), 0);
        let block = render_frames(&mut synth, 2_048);
        assert!(peak(&block) > 0.05);
        assert!(block.channel(0).iter().all(|s| s.is_finite()));

        let mut open = sine_only();
        open.set_waveform(0, OscWave::Saw).unwrap();
        open.set_volume(1, 0.6).unwrap();
        open.set_waveform(1, OscWave::Saw).unwrap();
        open.set_volume(2, 0.4).unwrap();
        open.set_waveform(2, OscWave::Square).unwrap();
        open.set_filter(FilterSettings {
            cutoff_hz: 20_000.0,
            resonance: 0.0,
            env_amount: 0.0,
        })
        .unwrap();
        open.note(&note(NoteEventKind::On, 48, 1), 0);
        let open_block = render_frames(&mut open, 2_048);
        let rms = |block: &AudioBlock| {
            (block.channel(0).iter().map(|s| s * s).sum::<f32>() / block.channel(0).len() as f32)
                .sqrt()
        };
        assert!(
            rms(&block) < rms(&open_block) * 0.8,
            "closed filter rms {} vs open {}",
            rms(&block),
            rms(&open_block)
        );
    }

    #[test]
    fn lfo_targets_filter_pitch_and_volume() {
        for target in [LfoTarget::Filter, LfoTarget::Pitch, LfoTarget::Volume] {
            let mut plain = sine_only();
            plain.note(&note(NoteEventKind::On, 60, 1), 0);
            let plain_block = render_frames(&mut plain, 2_048);

            let mut modulated = sine_only();
            modulated
                .set_lfo(LfoSettings {
                    waveform: OscWave::Sine,
                    rate_hz: 20.0,
                    amount: 0.8,
                    target,
                })
                .unwrap();
            modulated.note(&note(NoteEventKind::On, 60, 1), 0);
            let modulated_block = render_frames(&mut modulated, 2_048);
            assert_ne!(
                plain_block.channel(0),
                modulated_block.channel(0),
                "{target:?} LFO changed nothing"
            );
            assert!(modulated_block.channel(0).iter().all(|s| s.is_finite()));
        }
        let mut synth = sine_only();
        assert!(synth
            .set_lfo(LfoSettings {
                waveform: OscWave::Noise,
                ..LfoSettings::default()
            })
            .is_err());
    }

    #[test]
    fn reset_silences_voices_and_rendering_is_deterministic() {
        let mut synth = sine_only();
        synth.note(&note(NoteEventKind::On, 60, 1), 0);
        let first = render_frames(&mut synth, 512);
        synth.reset();
        assert_eq!(synth.active_voices(), 0);
        let silent = render_frames(&mut synth, 512);
        assert_eq!(peak(&silent), 0.0);

        let mut a = sine_only();
        let mut b = sine_only();
        a.note(&note(NoteEventKind::On, 64, 7), 0);
        b.note(&note(NoteEventKind::On, 64, 7), 0);
        assert_eq!(
            render_frames(&mut a, 512).channel(0),
            render_frames(&mut b, 512).channel(0)
        );
        assert!(peak(&first) > 0.0);
    }

    #[test]
    fn velocity_scales_the_output() {
        let mut loud = sine_only();
        let mut on = note(NoteEventKind::On, 60, 1);
        loud.note(&on, 0);
        let loud_block = render_frames(&mut loud, 1_024);

        let mut soft = sine_only();
        on.velocity = 64;
        soft.note(&on, 0);
        let soft_block = render_frames(&mut soft, 1_024);

        assert!(peak(&soft_block) < peak(&loud_block) * 0.6);
    }
}
