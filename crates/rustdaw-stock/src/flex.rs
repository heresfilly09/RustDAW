//! FLEX: preset-based instrument.
//!
//! FLEX plays presets grouped by category. The installed FL Studio 2026
//! generator ships packs such as Core Synths, Core 808s and Melodic Techno.
//! This module models the preset layer with two morphing wavetable layers, a
//! sub oscillator, noise, unison detune, a low-pass filter with envelope
//! modulation, an LFO, drive, a stereo delay and a small reverb. Eight macro
//! knobs reshape the loaded preset. An optional WAV sample layer mixes into
//! the voice through `set_sample`. See `docs/re-notes/21-fl-stock-plugins-re.md`.

use core::f32::consts::TAU;

use rustdaw_engine::{AudioBlock, EngineError, Instrument, NoteEvent, NoteEventKind};
use rustdaw_instruments::{Adsr, AdsrState};

use crate::{check_rate, StockError};

/// Voices that can sound at once.
pub const MAX_VOICES: usize = 8;

/// Note events one block can hold.
pub const MAX_PENDING: usize = 64;

/// Macro knobs on the main panel.
pub const MACROS: usize = 8;

/// Unison voices per layer.
pub const MAX_UNISON: usize = 7;

/// Largest sample layer in frames.
pub const MAX_SAMPLE_FRAMES: usize = 4_000_000;

/// Preset group shown in the browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexCategory {
    /// Sub and bass presets.
    Bass,
    /// Short synth plucks.
    Pluck,
    /// Slow pads.
    Pad,
    /// Monophonic-style leads.
    Lead,
    /// Keys and bells.
    Keys,
    /// Short chord and trap stabs.
    Stab,
}

impl FlexCategory {
    /// Label shown in the UI.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bass => "Bass",
            Self::Pluck => "Synth Pluck",
            Self::Pad => "Pad",
            Self::Lead => "Lead",
            Self::Keys => "Keys",
            Self::Stab => "Stab",
        }
    }
}

/// Base waveform of one layer before morphing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LayerWave {
    /// Sine wave.
    #[default]
    Sine,
    /// Triangle wave.
    Triangle,
    /// PolyBLEP saw wave.
    Saw,
    /// PolyBLEP square wave.
    Square,
}

impl LayerWave {
    /// Next waveform in the morph cycle.
    pub const fn next(self) -> Self {
        match self {
            Self::Sine => Self::Triangle,
            Self::Triangle => Self::Saw,
            Self::Saw => Self::Square,
            Self::Square => Self::Sine,
        }
    }
}

/// One oscillator layer of a FLEX preset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlexOsc {
    /// Base waveform.
    pub waveform: LayerWave,
    /// Octave shift, `-2..=2`.
    pub octave: i8,
    /// Semitone shift, `-12..=12`.
    pub semitone: i8,
    /// Fine tune in cents, `-100..=100`.
    pub fine: f32,
    /// Layer level, `0.0..=1.0`.
    pub level: f32,
    /// Stereo position, `-64..=64`.
    pub pan: i8,
    /// Morph position toward the next waveform, `0.0..=1.0`.
    pub morph: f32,
}

impl FlexOsc {
    /// Check every value.
    pub fn validate(&self) -> Result<(), StockError> {
        if !(-2..=2).contains(&self.octave) {
            return Err(StockError::InvalidValue {
                field: "layer octave",
                value: f32::from(self.octave),
            });
        }
        if !(-12..=12).contains(&self.semitone) {
            return Err(StockError::InvalidValue {
                field: "layer semitone",
                value: f32::from(self.semitone),
            });
        }
        for (field, value, low, high) in [
            ("layer fine", self.fine, -100.0, 100.0),
            ("layer level", self.level, 0.0, 1.0),
            ("layer morph", self.morph, 0.0, 1.0),
        ] {
            if !value.is_finite() || !(low..=high).contains(&value) {
                return Err(StockError::InvalidValue { field, value });
            }
        }
        if !(-64..=64).contains(&self.pan) {
            return Err(StockError::InvalidValue {
                field: "layer pan",
                value: f32::from(self.pan),
            });
        }
        Ok(())
    }
}

/// One FLEX preset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlexPreset {
    /// Preset name.
    pub name: &'static str,
    /// Preset group.
    pub category: FlexCategory,
    /// Short browser description.
    pub description: &'static str,
    /// Layer A.
    pub layer_a: FlexOsc,
    /// Layer B.
    pub layer_b: FlexOsc,
    /// Layer B mix, `0.0..=1.0`.
    pub layer_mix: f32,
    /// Unison copies per layer, `1..=7`.
    pub unison: u8,
    /// Unison detune spread in cents, `0.0..=50.0`.
    pub detune_cents: f32,
    /// Stereo spread of unison copies, `0.0..=1.0`.
    pub stereo: f32,
    /// Sub oscillator level, `0.0..=1.0`.
    pub sub_level: f32,
    /// Noise level, `0.0..=1.0`.
    pub noise_level: f32,
    /// Filter base cutoff in Hz, `20.0..=20000.0`.
    pub filter_cutoff: f32,
    /// Filter resonance, `0.0..=1.0`.
    pub filter_resonance: f32,
    /// Filter envelope amount, `0.0..=1.0` maps to `0..=4` octaves.
    pub filter_env: f32,
    /// Amplitude attack in seconds.
    pub amp_attack: f32,
    /// Amplitude decay in seconds.
    pub amp_decay: f32,
    /// Amplitude sustain level, `0.0..=1.0`.
    pub amp_sustain: f32,
    /// Amplitude release in seconds.
    pub amp_release: f32,
    /// LFO rate in Hz, `0.01..=20.0`.
    pub lfo_rate: f32,
    /// LFO depth, `0.0..=1.0`.
    pub lfo_depth: f32,
    /// Drive amount, `0.0..=1.0`.
    pub drive: f32,
    /// Reverb mix, `0.0..=1.0`.
    pub reverb: f32,
    /// Delay mix, `0.0..=1.0`.
    pub delay: f32,
    /// Output gain, `0.0..=1.0`.
    pub gain: f32,
}

impl FlexPreset {
    /// Check every value.
    pub fn validate(&self) -> Result<(), StockError> {
        self.layer_a.validate()?;
        self.layer_b.validate()?;
        for (field, value, low, high) in [
            ("layer_mix", self.layer_mix, 0.0, 1.0),
            ("detune_cents", self.detune_cents, 0.0, 50.0),
            ("stereo", self.stereo, 0.0, 1.0),
            ("sub_level", self.sub_level, 0.0, 1.0),
            ("noise_level", self.noise_level, 0.0, 1.0),
            ("filter_cutoff", self.filter_cutoff, 20.0, 20_000.0),
            ("filter_resonance", self.filter_resonance, 0.0, 1.0),
            ("filter_env", self.filter_env, 0.0, 1.0),
            ("amp_attack", self.amp_attack, 0.0, 30.0),
            ("amp_decay", self.amp_decay, 0.0, 30.0),
            ("amp_sustain", self.amp_sustain, 0.0, 1.0),
            ("amp_release", self.amp_release, 0.0, 30.0),
            ("lfo_rate", self.lfo_rate, 0.01, 20.0),
            ("lfo_depth", self.lfo_depth, 0.0, 1.0),
            ("drive", self.drive, 0.0, 1.0),
            ("reverb", self.reverb, 0.0, 1.0),
            ("delay", self.delay, 0.0, 1.0),
            ("gain", self.gain, 0.0, 1.0),
        ] {
            if !value.is_finite() || !(low..=high).contains(&value) {
                return Err(StockError::InvalidValue { field, value });
            }
        }
        if !(1..=MAX_UNISON as u8).contains(&self.unison) {
            return Err(StockError::InvalidValue {
                field: "unison",
                value: f32::from(self.unison),
            });
        }
        Ok(())
    }
}

const fn osc(
    waveform: LayerWave,
    octave: i8,
    semitone: i8,
    fine: f32,
    level: f32,
    pan: i8,
    morph: f32,
) -> FlexOsc {
    FlexOsc {
        waveform,
        octave,
        semitone,
        fine,
        level,
        pan,
        morph,
    }
}

static PRESETS: [FlexPreset; 8] = [
    FlexPreset {
        name: "808 Sub",
        category: FlexCategory::Bass,
        description: "Round sub bass with a short noise click",
        layer_a: osc(LayerWave::Sine, -1, 0, 0.0, 1.0, 0, 0.0),
        layer_b: osc(LayerWave::Triangle, 0, 0, 0.0, 0.35, 0, 0.2),
        layer_mix: 0.2,
        unison: 1,
        detune_cents: 0.0,
        stereo: 0.05,
        sub_level: 0.35,
        noise_level: 0.0,
        filter_cutoff: 1_800.0,
        filter_resonance: 0.1,
        filter_env: 0.35,
        amp_attack: 0.002,
        amp_decay: 0.35,
        amp_sustain: 0.85,
        amp_release: 0.3,
        lfo_rate: 5.0,
        lfo_depth: 0.0,
        drive: 0.25,
        reverb: 0.03,
        delay: 0.0,
        gain: 0.7,
    },
    FlexPreset {
        name: "Reese Bass",
        category: FlexCategory::Bass,
        description: "Detuned saw bass with movement",
        layer_a: osc(LayerWave::Saw, -1, 0, 0.0, 0.9, -10, 0.1),
        layer_b: osc(LayerWave::Saw, -1, 0, 9.0, 0.8, 10, 0.1),
        layer_mix: 0.7,
        unison: 3,
        detune_cents: 14.0,
        stereo: 0.4,
        sub_level: 0.3,
        noise_level: 0.0,
        filter_cutoff: 1_200.0,
        filter_resonance: 0.2,
        filter_env: 0.3,
        amp_attack: 0.005,
        amp_decay: 0.4,
        amp_sustain: 0.8,
        amp_release: 0.25,
        lfo_rate: 0.3,
        lfo_depth: 0.05,
        drive: 0.35,
        reverb: 0.05,
        delay: 0.05,
        gain: 0.6,
    },
    FlexPreset {
        name: "Neon Pluck",
        category: FlexCategory::Pluck,
        description: "Bright saw pluck with a short delay",
        layer_a: osc(LayerWave::Saw, 0, 0, 0.0, 1.0, 0, 0.4),
        layer_b: osc(LayerWave::Square, 0, 12, 0.0, 0.5, 0, 0.2),
        layer_mix: 0.25,
        unison: 2,
        detune_cents: 8.0,
        stereo: 0.3,
        sub_level: 0.1,
        noise_level: 0.02,
        filter_cutoff: 4_200.0,
        filter_resonance: 0.25,
        filter_env: 0.6,
        amp_attack: 0.002,
        amp_decay: 0.28,
        amp_sustain: 0.0,
        amp_release: 0.18,
        lfo_rate: 5.5,
        lfo_depth: 0.05,
        drive: 0.15,
        reverb: 0.18,
        delay: 0.22,
        gain: 0.55,
    },
    FlexPreset {
        name: "Warm Pad",
        category: FlexCategory::Pad,
        description: "Wide slow pad with chorus-style unison",
        layer_a: osc(LayerWave::Saw, 0, 0, 0.0, 0.8, -15, 0.3),
        layer_b: osc(LayerWave::Triangle, 0, 0, 8.0, 0.7, 15, 0.5),
        layer_mix: 0.6,
        unison: 5,
        detune_cents: 16.0,
        stereo: 0.8,
        sub_level: 0.15,
        noise_level: 0.01,
        filter_cutoff: 1_700.0,
        filter_resonance: 0.12,
        filter_env: 0.25,
        amp_attack: 0.55,
        amp_decay: 1.4,
        amp_sustain: 0.8,
        amp_release: 1.6,
        lfo_rate: 0.25,
        lfo_depth: 0.25,
        drive: 0.05,
        reverb: 0.35,
        delay: 0.15,
        gain: 0.42,
    },
    FlexPreset {
        name: "Bright Lead",
        category: FlexCategory::Lead,
        description: "Cutting square lead with light vibrato",
        layer_a: osc(LayerWave::Square, 0, 0, 0.0, 0.9, 0, 0.3),
        layer_b: osc(LayerWave::Saw, 0, 12, -5.0, 0.6, 0, 0.5),
        layer_mix: 0.35,
        unison: 3,
        detune_cents: 10.0,
        stereo: 0.35,
        sub_level: 0.08,
        noise_level: 0.0,
        filter_cutoff: 5_500.0,
        filter_resonance: 0.3,
        filter_env: 0.4,
        amp_attack: 0.008,
        amp_decay: 0.2,
        amp_sustain: 0.75,
        amp_release: 0.2,
        lfo_rate: 5.8,
        lfo_depth: 0.08,
        drive: 0.2,
        reverb: 0.12,
        delay: 0.2,
        gain: 0.5,
    },
    FlexPreset {
        name: "Electric Keys",
        category: FlexCategory::Keys,
        description: "Soft electric piano tone",
        layer_a: osc(LayerWave::Sine, 0, 0, 0.0, 0.8, 0, 0.1),
        layer_b: osc(LayerWave::Triangle, 0, 12, 0.0, 0.35, 0, 0.6),
        layer_mix: 0.3,
        unison: 2,
        detune_cents: 5.0,
        stereo: 0.2,
        sub_level: 0.05,
        noise_level: 0.0,
        filter_cutoff: 3_600.0,
        filter_resonance: 0.1,
        filter_env: 0.5,
        amp_attack: 0.004,
        amp_decay: 0.8,
        amp_sustain: 0.25,
        amp_release: 0.4,
        lfo_rate: 4.5,
        lfo_depth: 0.1,
        drive: 0.1,
        reverb: 0.2,
        delay: 0.12,
        gain: 0.55,
    },
    FlexPreset {
        name: "Glass Bells",
        category: FlexCategory::Keys,
        description: "Airy bells with a long tail",
        layer_a: osc(LayerWave::Sine, 1, 0, 0.0, 0.8, 0, 0.2),
        layer_b: osc(LayerWave::Sine, 0, 7, 0.0, 0.4, 0, 0.5),
        layer_mix: 0.35,
        unison: 2,
        detune_cents: 4.0,
        stereo: 0.5,
        sub_level: 0.0,
        noise_level: 0.01,
        filter_cutoff: 8_000.0,
        filter_resonance: 0.15,
        filter_env: 0.45,
        amp_attack: 0.002,
        amp_decay: 1.2,
        amp_sustain: 0.0,
        amp_release: 1.0,
        lfo_rate: 6.0,
        lfo_depth: 0.06,
        drive: 0.0,
        reverb: 0.35,
        delay: 0.3,
        gain: 0.48,
    },
    FlexPreset {
        name: "Trap Stab",
        category: FlexCategory::Stab,
        description: "Short stacked saw stab",
        layer_a: osc(LayerWave::Saw, 0, 0, 0.0, 1.0, 0, 0.5),
        layer_b: osc(LayerWave::Square, 0, 12, 0.0, 0.6, 0, 0.2),
        layer_mix: 0.4,
        unison: 3,
        detune_cents: 12.0,
        stereo: 0.45,
        sub_level: 0.12,
        noise_level: 0.03,
        filter_cutoff: 3_000.0,
        filter_resonance: 0.3,
        filter_env: 0.55,
        amp_attack: 0.003,
        amp_decay: 0.22,
        amp_sustain: 0.1,
        amp_release: 0.15,
        lfo_rate: 6.0,
        lfo_depth: 0.0,
        drive: 0.25,
        reverb: 0.22,
        delay: 0.2,
        gain: 0.5,
    },
];

/// All built-in FLEX presets.
pub fn presets() -> &'static [FlexPreset] {
    &PRESETS
}

#[derive(Clone, Copy)]
struct Effective {
    layer_a: FlexOsc,
    layer_b: FlexOsc,
    layer_mix: f32,
    unison: usize,
    detune_cents: f32,
    stereo: f32,
    sub_level: f32,
    noise_level: f32,
    filter_cutoff: f32,
    filter_resonance: f32,
    filter_env: f32,
    amp: Adsr,
    lfo_rate: f32,
    lfo_depth: f32,
    drive: f32,
    reverb: f32,
    delay: f32,
    gain: f32,
    sample_mix: f32,
}

fn wave_sample(wave: LayerWave, phase: f32, dt: f32) -> f32 {
    match wave {
        LayerWave::Sine => (TAU * phase).sin(),
        LayerWave::Triangle => 1.0 - 4.0 * (phase - 0.5).abs(),
        LayerWave::Saw => 2.0 * phase - 1.0 - poly_blep(phase, dt),
        LayerWave::Square => {
            let raw = if phase < 0.5 { 1.0 } else { -1.0 };
            raw - poly_blep(phase, dt) + poly_blep((phase + 0.5).fract(), dt)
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
struct FlexVoice {
    key: u8,
    note_id: u64,
    velocity: f32,
    frequency: f32,
    pitch_cents: f32,
    pan: i8,
    phases: [f32; 2 * MAX_UNISON],
    sub_phase: f32,
    noise: u32,
    amp: AdsrState,
    released: bool,
    filter: [Svf; 2],
    lfo_phase: f32,
    sample_pos: f64,
    sample_step: f64,
    sample_active: bool,
    age: u64,
}

/// The FLEX preset instrument.
pub struct Flex {
    rate: f32,
    preset: FlexPreset,
    preset_index: usize,
    macros: [f32; MACROS],
    sample: Vec<f32>,
    sample_rate: u32,
    sample_root: u8,
    sample_mix: f32,
    delay_left: Vec<f32>,
    delay_right: Vec<f32>,
    delay_index: usize,
    reverb_left: Vec<f32>,
    reverb_right: Vec<f32>,
    reverb_index: usize,
    reverb_lp_l: f32,
    reverb_lp_r: f32,
    voices: [Option<FlexVoice>; MAX_VOICES],
    pending: [Option<(usize, NoteEvent)>; MAX_PENDING],
    pending_len: usize,
    age: u64,
}

impl Flex {
    /// Build a FLEX with the first preset loaded.
    pub fn new(sample_rate: u32) -> Result<Self, StockError> {
        check_rate(sample_rate)?;
        let rate = sample_rate as f32;
        let delay_len = ((0.24 * rate) as usize).max(1);
        let reverb_len = ((0.045 * rate) as usize).max(1);
        Ok(Self {
            rate,
            preset: PRESETS[0],
            preset_index: 0,
            macros: [0.5; MACROS],
            sample: Vec::new(),
            sample_rate: 48_000,
            sample_root: 60,
            sample_mix: 0.0,
            delay_left: vec![0.0; delay_len],
            delay_right: vec![0.0; delay_len],
            delay_index: 0,
            reverb_left: vec![0.0; reverb_len],
            reverb_right: vec![0.0; reverb_len],
            reverb_index: 0,
            reverb_lp_l: 0.0,
            reverb_lp_r: 0.0,
            voices: [const { None }; MAX_VOICES],
            pending: [None; MAX_PENDING],
            pending_len: 0,
            age: 0,
        })
    }

    /// The loaded preset.
    pub const fn preset(&self) -> &FlexPreset {
        &self.preset
    }

    /// Index of the loaded built-in preset.
    pub const fn preset_index(&self) -> usize {
        self.preset_index
    }

    /// Load one built-in preset by name, ignoring case. Macros reset to centre.
    pub fn load_preset(&mut self, name: &str) -> Result<(), StockError> {
        let index = PRESETS
            .iter()
            .position(|preset| preset.name.eq_ignore_ascii_case(name.trim()))
            .ok_or(StockError::InvalidValue {
                field: "preset name",
                value: f32::NAN,
            })?;
        let preset = PRESETS[index];
        self.apply_preset_indexed(preset, index);
        Ok(())
    }

    /// Load a custom preset. Macro values stay where they are.
    pub fn apply_preset(&mut self, preset: FlexPreset) -> Result<(), StockError> {
        preset.validate()?;
        let index = PRESETS
            .iter()
            .position(|known| known.name == preset.name)
            .unwrap_or(self.preset_index);
        self.preset = preset;
        self.preset_index = index;
        Ok(())
    }

    fn apply_preset_indexed(&mut self, preset: FlexPreset, index: usize) {
        self.preset = preset;
        self.preset_index = index;
        self.macros = [0.5; MACROS];
    }

    /// Set one macro knob, `index` in `0..8`, `value` in `0.0..=1.0`.
    pub fn set_macro(&mut self, index: usize, value: f32) -> Result<(), StockError> {
        if index >= MACROS {
            return Err(StockError::InvalidIndex(index));
        }
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(StockError::InvalidValue {
                field: "macro",
                value,
            });
        }
        self.macros[index] = value;
        Ok(())
    }

    /// One macro value.
    pub fn macro_value(&self, index: usize) -> Option<f32> {
        self.macros.get(index).copied()
    }

    /// Load an optional mono WAV sample layer. Pass the sample frames, the
    /// sample rate and the MIDI root key that plays the sample at its own rate.
    pub fn set_sample(
        &mut self,
        data: Vec<f32>,
        sample_rate: u32,
        root: u8,
    ) -> Result<(), StockError> {
        check_rate(sample_rate)?;
        if data.is_empty() {
            return Err(StockError::Empty);
        }
        if data.len() > MAX_SAMPLE_FRAMES {
            return Err(StockError::TooLong {
                len: data.len(),
                limit: MAX_SAMPLE_FRAMES,
            });
        }
        if root > 127 {
            return Err(StockError::InvalidValue {
                field: "sample root",
                value: f32::from(root),
            });
        }
        self.sample = data;
        self.sample_rate = sample_rate;
        self.sample_root = root;
        Ok(())
    }

    /// Remove the sample layer.
    pub fn clear_sample(&mut self) {
        self.sample.clear();
    }

    /// Loaded sample layer length in frames.
    pub fn sample_frames(&self) -> usize {
        self.sample.len()
    }

    /// Sample layer mix, `0.0..=1.0`.
    pub fn set_sample_mix(&mut self, value: f32) -> Result<(), StockError> {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(StockError::InvalidValue {
                field: "sample_mix",
                value,
            });
        }
        self.sample_mix = value;
        Ok(())
    }

    /// Current sample layer mix.
    pub const fn sample_mix(&self) -> f32 {
        self.sample_mix
    }

    /// Number of sounding voices.
    pub fn active_voices(&self) -> usize {
        self.voices.iter().flatten().count()
    }

    fn effective(&self) -> Effective {
        let m = &self.macros;
        let time_factor = 0.25 + 1.5 * m[3];
        let space_factor = 0.4 + 1.2 * m[5];
        let movement = 0.2 + 1.6 * m[6];
        let level_factor = 0.25 + 1.5 * m[7];
        let mut layer_a = self.preset.layer_a;
        let mut layer_b = self.preset.layer_b;
        layer_a.morph = (layer_a.morph + (m[2] - 0.5) * 0.8).clamp(0.0, 1.0);
        layer_b.morph = (layer_b.morph - (m[2] - 0.5) * 0.8).clamp(0.0, 1.0);
        Effective {
            layer_a,
            layer_b,
            layer_mix: (self.preset.layer_mix + (m[1] - 0.5) * 1.2).clamp(0.0, 1.0),
            unison: usize::from(self.preset.unison.clamp(1, MAX_UNISON as u8)),
            detune_cents: self.preset.detune_cents * (0.5 + m[6]),
            stereo: self.preset.stereo,
            sub_level: self.preset.sub_level,
            noise_level: self.preset.noise_level,
            filter_cutoff: (self.preset.filter_cutoff * 2.0_f32.powf((m[0] - 0.5) * 5.0))
                .clamp(20.0, 20_000.0),
            filter_resonance: self.preset.filter_resonance,
            filter_env: self.preset.filter_env,
            amp: Adsr {
                attack: (self.preset.amp_attack * time_factor).clamp(0.0, 30.0),
                decay: (self.preset.amp_decay * time_factor).clamp(0.0, 30.0),
                sustain: self.preset.amp_sustain,
                release: (self.preset.amp_release * time_factor).clamp(0.0, 30.0),
            },
            lfo_rate: self.preset.lfo_rate,
            lfo_depth: (self.preset.lfo_depth * movement).clamp(0.0, 1.0),
            drive: (self.preset.drive + (m[4] - 0.5) * 1.2).clamp(0.0, 1.0),
            reverb: (self.preset.reverb * space_factor).clamp(0.0, 1.0),
            delay: (self.preset.delay * space_factor).clamp(0.0, 1.0),
            gain: (self.preset.gain * level_factor).clamp(0.0, 1.0),
            sample_mix: self.sample_mix,
        }
    }

    fn start_voice(&mut self, event: &NoteEvent) {
        if event.velocity == 0 || event.key > 127 {
            return;
        }
        let mut phases = [0.0_f32; 2 * MAX_UNISON];
        for (index, phase) in phases.iter_mut().enumerate() {
            *phase = (index as f32 * 0.137).fract();
        }
        let semitones =
            f64::from(event.key) - f64::from(self.sample_root) + f64::from(event.pitch) / 100.0;
        let sample_step =
            f64::from(self.sample_rate) / f64::from(self.rate) * 2.0_f64.powf(semitones / 12.0);
        let sample_active = !self.sample.is_empty() && self.sample_mix > 0.0;
        let mut voice = FlexVoice {
            key: event.key,
            note_id: event.note_id,
            velocity: f32::from(event.velocity.min(127)) / 127.0,
            frequency: 440.0 * 2.0_f32.powf((f32::from(event.key) - 69.0) / 12.0),
            pitch_cents: event.pitch,
            pan: event.pan,
            phases,
            sub_phase: 0.0,
            noise: (event.note_id as u32)
                .wrapping_mul(0x9E37_79B9)
                .wrapping_add(u32::from(event.key) + 1)
                | 1,
            amp: AdsrState::new(),
            released: false,
            filter: [Svf::default(); 2],
            lfo_phase: 0.0,
            sample_pos: 0.0,
            sample_step,
            sample_active,
            age: self.age,
        };
        voice.amp.trigger();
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
            self.voices[index] = Some(voice);
        }
    }

    fn stop_voice(&mut self, event: &NoteEvent) {
        let amp = self.effective().amp;
        let rate = self.rate;
        for voice in self.voices.iter_mut().flatten() {
            let matches = if event.note_id != 0 {
                voice.note_id == event.note_id
            } else {
                voice.key == event.key
            };
            if matches && !voice.released {
                voice.amp.release(&amp, rate);
                voice.released = true;
            }
        }
    }

    fn render_frame(&mut self, output: &mut AudioBlock, frame: usize) {
        let eff = self.effective();
        let rate = self.rate;
        let nyquist = rate * 0.45;
        let k = 1.0 / (0.5 + eff.filter_resonance * 9.5);
        let lfo_step = eff.lfo_rate / rate;
        let mut dry_l = 0.0_f32;
        let mut dry_r = 0.0_f32;
        let sample_len = self.sample.len();
        let Self {
            voices,
            sample,
            delay_left,
            delay_right,
            delay_index,
            reverb_left,
            reverb_right,
            reverb_index,
            reverb_lp_l,
            reverb_lp_r,
            ..
        } = self;
        for slot in voices.iter_mut() {
            let mut dead = false;
            if let Some(voice) = slot.as_mut() {
                let env = voice.amp.next(&eff.amp, rate);
                let lfo = (TAU * voice.lfo_phase).sin();
                voice.lfo_phase = (voice.lfo_phase + lfo_step).fract();
                let pitch_cents = voice.pitch_cents + lfo * eff.lfo_depth * 25.0;
                let base = voice.frequency * 2.0_f32.powf(pitch_cents / 1_200.0) / rate;
                let mut left = 0.0_f32;
                let mut right = 0.0_f32;
                let layers = [
                    (eff.layer_a, 1.0_f32),
                    (eff.layer_b, eff.layer_mix.clamp(0.0, 1.0)),
                ];
                for (layer_index, (layer, weight)) in layers.into_iter().enumerate() {
                    if layer.level <= 0.0 || weight <= 0.0 {
                        continue;
                    }
                    let layer_offset = layer_index * MAX_UNISON;
                    for unison_index in 0..eff.unison {
                        let spread = if eff.unison > 1 {
                            (unison_index as f32 / (eff.unison - 1) as f32) * 2.0 - 1.0
                        } else {
                            0.0
                        };
                        let cents = layer.fine + spread * eff.detune_cents;
                        let semitones = f32::from(layer.octave) * 12.0
                            + f32::from(layer.semitone)
                            + cents / 100.0;
                        let dt = (base * 2.0_f32.powf(semitones / 12.0)).clamp(0.0, 0.49);
                        let slot_index = layer_offset + unison_index;
                        let phase = voice.phases[slot_index];
                        let wave = wave_sample(layer.waveform, phase, dt) * (1.0 - layer.morph)
                            + wave_sample(layer.waveform.next(), phase, dt) * layer.morph;
                        voice.phases[slot_index] = (phase + dt).fract();
                        let pan = (i16::from(layer.pan) + (spread * eff.stereo * 64.0) as i16)
                            .clamp(-64, 64) as i8;
                        let (l, r) = pan_gains(pan);
                        let value = wave * layer.level * weight;
                        left += value * l;
                        right += value * r;
                    }
                }
                if eff.sub_level > 0.0 {
                    let sub = (TAU * voice.sub_phase).sin() * eff.sub_level;
                    voice.sub_phase = (voice.sub_phase + (base * 0.5).clamp(0.0, 0.49)).fract();
                    left += sub * 0.707_106_77;
                    right += sub * 0.707_106_77;
                }
                if eff.noise_level > 0.0 {
                    let mut value = voice.noise;
                    value ^= value << 13;
                    value ^= value >> 17;
                    value ^= value << 5;
                    voice.noise = value;
                    let noise =
                        (value as f32 / u32::MAX as f32 * 2.0 - 1.0) * eff.noise_level * 0.5;
                    left += noise * 0.707_106_77;
                    right += noise * 0.707_106_77;
                }
                let cutoff = (eff.filter_cutoff * 2.0_f32.powf(eff.filter_env * env * 4.0))
                    .clamp(20.0, nyquist.max(20.0));
                let g = (core::f32::consts::PI * cutoff / rate).tan();
                let mut left = voice.filter[0].lowpass(left, g, k);
                let mut right = voice.filter[1].lowpass(right, g, k);
                if eff.drive > 0.0 {
                    let drive = 1.0 + eff.drive * 5.0;
                    let norm = drive.tanh().max(1e-6);
                    left = (left * drive).tanh() / norm;
                    right = (right * drive).tanh() / norm;
                }
                let amp = env * voice.velocity * eff.gain;
                let (pan_l, pan_r) = pan_gains(voice.pan);
                dry_l += left * amp * pan_l;
                dry_r += right * amp * pan_r;

                if voice.sample_active && eff.sample_mix > 0.0 && sample_len > 0 {
                    let index = voice.sample_pos.floor() as usize;
                    let value = if index >= sample_len {
                        voice.sample_active = false;
                        0.0
                    } else {
                        let next = (index + 1).min(sample_len - 1);
                        let fraction = (voice.sample_pos - index as f64) as f32;
                        sample[index] + (sample[next] - sample[index]) * fraction
                    };
                    voice.sample_pos += voice.sample_step;
                    if voice.sample_pos >= sample_len as f64 {
                        voice.sample_active = false;
                    }
                    let value = value * eff.sample_mix * amp;
                    dry_l += value * 0.707_106_77 * pan_l;
                    dry_r += value * 0.707_106_77 * pan_r;
                }
                if voice.released && !voice.amp.is_active() {
                    dead = true;
                }
            }
            if dead {
                *slot = None;
            }
        }

        // Stereo delay with cross feedback.
        let mut wet_delay_l = 0.0_f32;
        let mut wet_delay_r = 0.0_f32;
        if !delay_left.is_empty() {
            let index = *delay_index;
            let dl = delay_left[index];
            let dr = delay_right[index];
            delay_left[index] = (dry_l + dr * 0.35).clamp(-4.0, 4.0);
            delay_right[index] = (dry_r + dl * 0.35).clamp(-4.0, 4.0);
            wet_delay_l = dl;
            wet_delay_r = dr;
            *delay_index = (index + 1) % delay_left.len();
        }
        let mut left = dry_l + wet_delay_l * eff.delay * 0.7;
        let mut right = dry_r + wet_delay_r * eff.delay * 0.7;

        // Small damped room.
        if !reverb_left.is_empty() {
            let index = *reverb_index;
            let rl = reverb_left[index];
            let rr = reverb_right[index];
            *reverb_lp_l = rl * 0.6 + *reverb_lp_l * 0.4;
            *reverb_lp_r = rr * 0.6 + *reverb_lp_r * 0.4;
            reverb_left[index] = (left + *reverb_lp_r * 0.78).clamp(-4.0, 4.0);
            reverb_right[index] = (right + *reverb_lp_l * 0.78).clamp(-4.0, 4.0);
            left += *reverb_lp_l * eff.reverb * 0.5;
            right += *reverb_lp_r * eff.reverb * 0.5;
            *reverb_index = (index + 1) % reverb_left.len();
        }

        let left = left.clamp(-1.0, 1.0);
        let right = right.clamp(-1.0, 1.0);
        let channels = output.channels();
        if channels == 1 {
            output.channel_mut(0)[frame] += (left + right) * 0.5;
        } else {
            output.channel_mut(0)[frame] += left;
            output.channel_mut(1)[frame] += right;
            for channel in 2..channels {
                output.channel_mut(channel)[frame] += right;
            }
        }
    }
}

impl Instrument for Flex {
    fn reset(&mut self) {
        for slot in &mut self.voices {
            *slot = None;
        }
        self.pending = [None; MAX_PENDING];
        self.pending_len = 0;
        self.age = 0;
        self.delay_left.fill(0.0);
        self.delay_right.fill(0.0);
        self.reverb_left.fill(0.0);
        self.reverb_right.fill(0.0);
        self.delay_index = 0;
        self.reverb_index = 0;
        self.reverb_lp_l = 0.0;
        self.reverb_lp_r = 0.0;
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

    fn render_frames(instrument: &mut Flex, frames: usize) -> AudioBlock {
        let mut block = AudioBlock::new(2, frames).unwrap();
        instrument.render(&mut block).unwrap();
        block
    }

    fn peak(block: &AudioBlock) -> f32 {
        block
            .channel(0)
            .iter()
            .chain(block.channel(1).iter())
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    }

    fn dry_pluck() -> Flex {
        let mut synth = Flex::new(48_000).unwrap();
        synth.load_preset("Neon Pluck").unwrap();
        synth.preset.reverb = 0.0;
        synth.preset.delay = 0.0;
        synth
    }

    #[test]
    fn invalid_rates_presets_macros_and_samples_are_rejected() {
        assert_eq!(
            Flex::new(1_000).err(),
            Some(StockError::InvalidSampleRate(1_000))
        );
        let mut synth = Flex::new(48_000).unwrap();
        assert!(synth.load_preset("no such preset").is_err());
        assert!(synth.load_preset("").is_err());
        assert_eq!(
            synth.set_macro(MACROS, 0.5),
            Err(StockError::InvalidIndex(MACROS))
        );
        assert!(synth.set_macro(0, 1.5).is_err());
        assert!(synth.set_macro(0, -0.1).is_err());
        assert!(synth.set_macro(0, f32::NAN).is_err());
        assert!(synth.set_macro(3, 0.25).is_ok());
        assert_eq!(synth.macro_value(3), Some(0.25));
        assert_eq!(synth.macro_value(MACROS), None);

        assert_eq!(
            synth.set_sample(Vec::new(), 48_000, 60).err(),
            Some(StockError::Empty)
        );
        assert!(synth.set_sample(vec![0.1; 8], 100, 60).is_err());
        assert!(synth.set_sample(vec![0.1; 8], 48_000, 200).is_err());
        assert!(synth.set_sample_mix(2.0).is_err());
        assert!(synth.set_sample_mix(f32::NAN).is_err());
        assert!(synth.set_sample(vec![0.25; 64], 48_000, 60).is_ok());
        assert_eq!(synth.sample_frames(), 64);
        assert!(synth.set_sample_mix(0.5).is_ok());
        assert_eq!(synth.sample_mix(), 0.5);
        synth.clear_sample();
        assert_eq!(synth.sample_frames(), 0);

        let mut bad = PRESETS[0];
        bad.filter_cutoff = 5.0;
        assert!(synth.apply_preset(bad).is_err());
        let mut bad = PRESETS[0];
        bad.unison = 0;
        assert!(synth.apply_preset(bad).is_err());
        let mut bad = PRESETS[0];
        bad.layer_a.octave = 5;
        assert!(synth.apply_preset(bad).is_err());
        assert!(PRESETS.iter().all(|preset| preset.validate().is_ok()));
    }

    #[test]
    fn presets_are_unique_cover_categories_and_render_differently() {
        let list = presets();
        assert!(list.len() >= 8);
        let names: std::collections::BTreeSet<&str> =
            list.iter().map(|preset| preset.name).collect();
        assert_eq!(names.len(), list.len(), "duplicate preset names");
        for category in [
            FlexCategory::Bass,
            FlexCategory::Pluck,
            FlexCategory::Pad,
            FlexCategory::Lead,
            FlexCategory::Keys,
            FlexCategory::Stab,
        ] {
            assert!(
                list.iter().any(|preset| preset.category == category),
                "missing category {}",
                category.label()
            );
        }
        let mut signatures = Vec::new();
        for info in list {
            let mut synth = Flex::new(48_000).unwrap();
            synth.load_preset(info.name).unwrap();
            assert_eq!(synth.preset().name, info.name);
            assert_eq!(
                synth.preset_index(),
                list.iter().position(|p| p.name == info.name).unwrap()
            );
            assert_eq!(synth.macro_value(0), Some(0.5));
            synth.note(&note(NoteEventKind::On, 60, 1), 0);
            let block = render_frames(&mut synth, 1_024);
            assert!(
                block.channel(0).iter().all(|sample| sample.is_finite()),
                "{} produced non-finite samples",
                info.name
            );
            assert!(peak(&block) > 1e-4, "{} was silent", info.name);
            signatures.push((info.name, block.channel(0)[400].to_bits()));
            assert_eq!(synth.active_voices(), 1);
        }
        let unique: std::collections::BTreeSet<u32> =
            signatures.iter().map(|(_, bits)| *bits).collect();
        assert!(unique.len() >= list.len() - 1, "presets sound too alike");
    }

    #[test]
    fn a_note_renders_audible_audio_and_release_decays() {
        let mut synth = dry_pluck();
        synth.note(&note(NoteEventKind::On, 60, 1), 0);
        let block = render_frames(&mut synth, 512);
        assert!(peak(&block) > 0.005, "the pluck was silent");
        assert_eq!(synth.active_voices(), 1);

        synth.note(&note(NoteEventKind::Off, 60, 1), 0);
        let tail = render_frames(&mut synth, 12_000);
        assert!(tail.channel(0)[0].abs() > 0.0, "release dropped instantly");
        let last = tail.channel(0)[tail.channel(0).len() - 1];
        assert!(last.abs() < 1e-6, "release did not finish: {last}");
        assert_eq!(synth.active_voices(), 0);
        assert!(tail.channel(0).iter().all(|s| s.is_finite()));
    }

    #[test]
    fn two_notes_use_two_voices_and_reset_silences() {
        let mut synth = dry_pluck();
        synth.note(&note(NoteEventKind::On, 60, 1), 0);
        synth.note(&note(NoteEventKind::On, 67, 2), 0);
        let block = render_frames(&mut synth, 512);
        assert_eq!(synth.active_voices(), 2);
        assert!(peak(&block) > 0.01);
        synth.reset();
        assert_eq!(synth.active_voices(), 0);
        let silent = render_frames(&mut synth, 512);
        assert_eq!(peak(&silent), 0.0);
    }

    #[test]
    fn each_macro_changes_the_sound_or_output_level() {
        let render = |macro_index: usize, value: f32| {
            let mut synth = Flex::new(48_000).unwrap();
            synth.load_preset("Neon Pluck").unwrap();
            synth.set_macro(macro_index, value).unwrap();
            synth.note(&note(NoteEventKind::On, 60, 1), 0);
            let block = render_frames(&mut synth, 14_000);
            assert!(block.channel(0).iter().all(|s| s.is_finite()));
            block.channel(0).to_vec()
        };
        for index in 0..MACROS {
            let low = render(index, 0.0);
            let high = render(index, 1.0);
            assert_ne!(low, high, "macro {index} has no effect");
        }
        let low_gain = render(7, 0.0).iter().fold(0.0_f32, |p, s| p.max(s.abs()));
        let high_gain = render(7, 1.0).iter().fold(0.0_f32, |p, s| p.max(s.abs()));
        assert!(
            high_gain > low_gain * 2.0,
            "level macro did not scale output"
        );
    }

    #[test]
    fn the_sample_layer_mixes_into_the_voice() {
        let mut plain = dry_pluck();
        plain.set_macro(7, 0.5).unwrap();
        plain.note(&note(NoteEventKind::On, 60, 1), 0);
        let plain_block = render_frames(&mut plain, 512);

        let mut sampled = dry_pluck();
        sampled.set_sample(vec![0.5; 9_600], 48_000, 60).unwrap();
        sampled.set_sample_mix(1.0).unwrap();
        sampled.note(&note(NoteEventKind::On, 60, 1), 0);
        let sampled_block = render_frames(&mut sampled, 512);
        assert_ne!(plain_block.channel(0), sampled_block.channel(0));
        assert!(sampled_block.channel(0).iter().all(|s| s.is_finite()));
        assert!(peak(&sampled_block) > peak(&plain_block));

        // A sample layer alone can drive the output.
        let mut only_sample = dry_pluck();
        only_sample.preset.layer_a.level = 0.0;
        only_sample.preset.layer_b.level = 0.0;
        only_sample.preset.sub_level = 0.0;
        only_sample.preset.noise_level = 0.0;
        only_sample.preset.drive = 0.0;
        only_sample.set_macro(1, 0.0).unwrap();
        only_sample.set_macro(2, 0.5).unwrap();
        only_sample
            .set_sample(vec![0.25; 48_000], 48_000, 60)
            .unwrap();
        only_sample.set_sample_mix(1.0).unwrap();
        only_sample.note(&note(NoteEventKind::On, 60, 1), 0);
        let block = render_frames(&mut only_sample, 1_024);
        assert!(peak(&block) > 0.001, "the sample layer was silent");
        assert!(block.channel(0).iter().all(|s| s.is_finite()));
    }

    #[test]
    fn wave_morph_and_preset_fields_reshape_the_audio() {
        let render = |preset: FlexPreset| {
            let mut synth = Flex::new(48_000).unwrap();
            let mut preset = preset;
            preset.reverb = 0.0;
            preset.delay = 0.0;
            synth.apply_preset(preset).unwrap();
            synth.note(&note(NoteEventKind::On, 60, 1), 0);
            let block = render_frames(&mut synth, 1_024);
            assert!(block.channel(0).iter().all(|s| s.is_finite()));
            block.channel(0).to_vec()
        };
        let sine = render(PRESETS[0]);
        let saw = render(FlexPreset {
            layer_a: FlexOsc {
                waveform: LayerWave::Saw,
                ..PRESETS[0].layer_a
            },
            ..PRESETS[0]
        });
        let morphed = render(FlexPreset {
            layer_a: FlexOsc {
                morph: 1.0,
                ..PRESETS[0].layer_a
            },
            ..PRESETS[0]
        });
        let detuned = render(FlexPreset {
            unison: 4,
            detune_cents: 25.0,
            ..PRESETS[0]
        });
        assert_ne!(sine, saw);
        assert_ne!(sine, morphed);
        assert_ne!(sine, detuned);
    }

    #[test]
    fn rendering_is_deterministic_and_velocity_scales_output() {
        let mut a = dry_pluck();
        let mut b = dry_pluck();
        a.note(&note(NoteEventKind::On, 62, 5), 0);
        b.note(&note(NoteEventKind::On, 62, 5), 0);
        let block_a = render_frames(&mut a, 1_024);
        let block_b = render_frames(&mut b, 1_024);
        assert_eq!(block_a.channel(0), block_b.channel(0));
        assert_eq!(block_a.channel(1), block_b.channel(1));

        let mut loud = dry_pluck();
        let mut soft = dry_pluck();
        let mut on = note(NoteEventKind::On, 62, 1);
        loud.note(&on, 0);
        on.velocity = 32;
        soft.note(&on, 0);
        let loud_block = render_frames(&mut loud, 512);
        let soft_block = render_frames(&mut soft, 512);
        assert!(peak(&soft_block) < peak(&loud_block));
    }

    #[test]
    fn note_offs_after_other_notes_keep_the_remaining_voice() {
        let mut synth = dry_pluck();
        synth.note(&note(NoteEventKind::On, 60, 1), 0);
        synth.note(&note(NoteEventKind::On, 64, 2), 0);
        let mut block = render_frames(&mut synth, 256);
        assert_eq!(synth.active_voices(), 2);
        synth.note(&note(NoteEventKind::Off, 60, 1), 0);
        block.clear();
        synth.render(&mut block).unwrap();
        let block = render_frames(&mut synth, 12_000);
        assert_eq!(synth.active_voices(), 1);
        assert!(block.channel(0).iter().all(|s| s.is_finite()));
    }
}
