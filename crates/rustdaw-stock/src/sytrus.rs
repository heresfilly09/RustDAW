//! Sytrus: six-operator FM/RM synthesizer with a modulation matrix.
//!
//! FL Studio's Sytrus exposes six operators, a six-by-six modulation matrix
//! with FM and RM routing, per-operator envelopes and pan, filters and named
//! presets. This module models that layout with a fixed voice pool, a one
//! sample delay on every matrix edge so arbitrary routings stay stable, and
//! multi-stage envelopes. See `docs/re-notes/21-fl-stock-plugins-re.md`.

use core::f32::consts::TAU;

use rustdaw_engine::{AudioBlock, EngineError, Instrument, NoteEvent, NoteEventKind};

use crate::{check_rate, StockError};

/// Operators in one voice.
pub const OPERATORS: usize = 6;

/// Stages an operator envelope can hold.
pub const MAX_ENV_STAGES: usize = 8;

/// Voices that can sound at once.
pub const MAX_VOICES: usize = 12;

/// Note events one block can hold.
pub const MAX_PENDING: usize = 64;

/// Phase-modulation index for a full matrix edge.
const FM_INDEX: f32 = 4.0;

/// Names of the built-in routing presets, in index order.
pub const PRESET_NAMES: [&str; 8] = [
    "Epic Saw",
    "Bell",
    "Solid Bass",
    "Pluck",
    "Warm Pad",
    "Brass",
    "Glass",
    "FX Sweep",
];

/// One segment of a multi-stage envelope.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnvStage {
    /// Level reached at the end of the stage, `0.0..=1.0`.
    pub target: f32,
    /// Stage length in seconds, `0.0..=30.0`.
    pub seconds: f32,
}

/// A multi-stage envelope with one held stage and a release path.
///
/// Stages run in order from `0` to `sustain` and the sustain stage is held
/// while the key is down. On note-off the envelope starts at `release` from
/// its current level and runs to the last stage. `sustain < release < count`
/// must hold.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MultiEnv {
    /// Stage definitions.
    pub stages: [EnvStage; MAX_ENV_STAGES],
    /// Number of active stages, `2..=8`.
    pub count: u8,
    /// Stage held while the key is down.
    pub sustain: u8,
    /// First stage after note-off.
    pub release: u8,
}

impl Default for MultiEnv {
    fn default() -> Self {
        Self::adsr(0.005, 0.2, 0.7, 0.2)
    }
}

impl MultiEnv {
    /// Build a four-stage attack, decay, sustain, release envelope.
    pub fn adsr(attack: f32, decay: f32, sustain: f32, release: f32) -> Self {
        let mut stages = [EnvStage {
            target: 0.0,
            seconds: 0.0,
        }; MAX_ENV_STAGES];
        stages[0] = EnvStage {
            target: 1.0,
            seconds: attack,
        };
        stages[1] = EnvStage {
            target: sustain,
            seconds: decay,
        };
        stages[2] = EnvStage {
            target: sustain,
            seconds: 0.0,
        };
        stages[3] = EnvStage {
            target: 0.0,
            seconds: release,
        };
        Self {
            stages,
            count: 4,
            sustain: 2,
            release: 3,
        }
    }

    /// Check every stage and the index ordering.
    pub fn validate(&self) -> Result<(), StockError> {
        let count = usize::from(self.count);
        if !(2..=MAX_ENV_STAGES).contains(&count) {
            return Err(StockError::InvalidValue {
                field: "envelope count",
                value: f32::from(self.count),
            });
        }
        if usize::from(self.sustain) >= count
            || usize::from(self.release) >= count
            || self.release <= self.sustain
        {
            return Err(StockError::InvalidValue {
                field: "envelope sustain/release",
                value: f32::from(self.release),
            });
        }
        for (index, stage) in self.stages.iter().take(count).enumerate() {
            if !stage.target.is_finite() || !(0.0..=1.0).contains(&stage.target) {
                let _ = index;
                return Err(StockError::InvalidValue {
                    field: "stage target",
                    value: stage.target,
                });
            }
            if !stage.seconds.is_finite() || !(0.0..=30.0).contains(&stage.seconds) {
                return Err(StockError::InvalidValue {
                    field: "stage seconds",
                    value: stage.seconds,
                });
            }
        }
        Ok(())
    }
}

/// Per-voice multi-stage envelope position.
#[derive(Clone, Copy, Debug)]
pub struct MultiEnvState {
    level: f32,
    from: f32,
    stage: usize,
    time: f32,
    active: bool,
    held: bool,
    released: bool,
    done: bool,
}

impl Default for MultiEnvState {
    fn default() -> Self {
        Self::new()
    }
}

impl MultiEnvState {
    /// A silent, idle envelope.
    pub const fn new() -> Self {
        Self {
            level: 0.0,
            from: 0.0,
            stage: 0,
            time: 0.0,
            active: false,
            held: false,
            released: false,
            done: false,
        }
    }

    /// Start from silence at stage zero.
    pub fn trigger(&mut self, env: &MultiEnv) {
        self.level = 0.0;
        self.from = 0.0;
        self.stage = 0;
        self.time = 0.0;
        self.active = env.count > 0;
        self.held = false;
        self.released = false;
        self.done = env.count == 0;
    }

    /// Begin the release path from the current level.
    pub fn release(&mut self, env: &MultiEnv) {
        if !self.active || self.released || self.done {
            return;
        }
        let count = usize::from(env.count).min(MAX_ENV_STAGES);
        if count == 0 {
            self.done = true;
            return;
        }
        self.released = true;
        self.held = false;
        self.stage = usize::from(env.release).min(count - 1);
        self.from = self.level;
        self.time = 0.0;
    }

    /// True while the envelope can still change.
    pub const fn is_active(&self) -> bool {
        self.active && !self.done
    }

    /// True once the release path has finished.
    pub const fn is_done(&self) -> bool {
        self.done
    }

    /// Current level without advancing.
    pub const fn level(&self) -> f32 {
        self.level
    }

    /// Advance one sample and return the level.
    pub fn next(&mut self, env: &MultiEnv, sample_rate: f32) -> f32 {
        if !self.active || self.done {
            return self.level;
        }
        let count = usize::from(env.count).min(MAX_ENV_STAGES);
        let sustain = usize::from(env.sustain).min(count.saturating_sub(1));
        for _ in 0..MAX_ENV_STAGES {
            if self.held {
                return self.level;
            }
            if self.stage >= count {
                self.done = true;
                self.held = false;
                return self.level;
            }
            let stage = env.stages[self.stage];
            let duration = stage.seconds.max(0.0);
            if duration <= 0.0 {
                self.level = stage.target.clamp(0.0, 1.0);
                self.from = self.level;
                self.time = 0.0;
                if !self.released && self.stage == sustain {
                    self.held = true;
                    return self.level;
                }
                self.stage += 1;
                if self.released && self.stage >= count {
                    self.done = true;
                    return self.level;
                }
                continue;
            }
            self.time += 1.0 / sample_rate;
            let t = (self.time / duration).clamp(0.0, 1.0);
            let target = stage.target.clamp(0.0, 1.0);
            self.level = self.from + (target - self.from) * t;
            if t >= 1.0 {
                self.level = target;
                self.from = target;
                self.time = 0.0;
                if !self.released && self.stage == sustain {
                    self.held = true;
                    return self.level;
                }
                self.stage += 1;
                if self.released && self.stage >= count {
                    self.done = true;
                    return self.level;
                }
            }
            return self.level;
        }
        self.level
    }
}

/// How one modulation edge acts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModMode {
    /// Frequency modulation: the source adds phase to the destination.
    #[default]
    Fm,
    /// Ring modulation: the source scales the destination output.
    Rm,
    /// The edge is off even when its matrix amount is not zero.
    Off,
}

impl ModMode {
    /// Short label for the UI.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fm => "FM",
            Self::Rm => "RM",
            Self::Off => "OFF",
        }
    }
}

/// One Sytrus operator.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SytrusOperator {
    /// Frequency ratio to the note, `0.05..=24.0`.
    pub ratio: f32,
    /// Operator output level, `0.0..=1.0`.
    pub level: f32,
    /// Stereo position, `-64..=64`.
    pub pan: i8,
    /// Start phase, `0.0..=1.0`.
    pub phase: f32,
    /// Self-feedback, `0.0..=1.0`.
    pub feedback: f32,
    /// Multi-stage envelope.
    pub envelope: MultiEnv,
}

impl Default for SytrusOperator {
    fn default() -> Self {
        Self {
            ratio: 1.0,
            level: 0.0,
            pan: 0,
            phase: 0.0,
            feedback: 0.0,
            envelope: MultiEnv::default(),
        }
    }
}

impl SytrusOperator {
    /// Check every value.
    pub fn validate(&self) -> Result<(), StockError> {
        if !self.ratio.is_finite() || !(0.05..=24.0).contains(&self.ratio) {
            return Err(StockError::InvalidValue {
                field: "operator ratio",
                value: self.ratio,
            });
        }
        if !self.level.is_finite() || !(0.0..=1.0).contains(&self.level) {
            return Err(StockError::InvalidValue {
                field: "operator level",
                value: self.level,
            });
        }
        if !(-64..=64).contains(&self.pan) {
            return Err(StockError::InvalidValue {
                field: "operator pan",
                value: f32::from(self.pan),
            });
        }
        if !self.phase.is_finite() || !(0.0..=1.0).contains(&self.phase) {
            return Err(StockError::InvalidValue {
                field: "operator phase",
                value: self.phase,
            });
        }
        if !self.feedback.is_finite() || !(0.0..=1.0).contains(&self.feedback) {
            return Err(StockError::InvalidValue {
                field: "operator feedback",
                value: self.feedback,
            });
        }
        self.envelope.validate()
    }
}

/// Filter settings for a Sytrus instance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SytrusFilter {
    /// Base cutoff in Hz, `20.0..=20000.0`.
    pub cutoff_hz: f32,
    /// Resonance, `0.0..=1.0`.
    pub resonance: f32,
    /// Filter envelope amount from operator 0, `0.0..=1.0` maps to `0..=4`
    /// octaves.
    pub env_amount: f32,
}

impl Default for SytrusFilter {
    fn default() -> Self {
        Self {
            cutoff_hz: 8_000.0,
            resonance: 0.15,
            env_amount: 0.0,
        }
    }
}

impl SytrusFilter {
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
                field: "filter env_amount",
                value: self.env_amount,
            });
        }
        Ok(())
    }
}

/// A complete routing and sound preset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SytrusPreset {
    /// Preset name.
    pub name: &'static str,
    /// Six operators.
    pub operators: [SytrusOperator; OPERATORS],
    /// Modulation amounts from `[source][destination]`.
    pub matrix: [[f32; OPERATORS]; OPERATORS],
    /// Modulation mode for each edge.
    pub modes: [[ModMode; OPERATORS]; OPERATORS],
    /// Output level of each operator.
    pub output: [f32; OPERATORS],
    /// Filter settings.
    pub filter: SytrusFilter,
    /// Output gain.
    pub gain: f32,
}

fn op(ratio: f32, level: f32, pan: i8, feedback: f32, envelope: MultiEnv) -> SytrusOperator {
    SytrusOperator {
        ratio,
        level,
        pan,
        phase: 0.0,
        feedback,
        envelope,
    }
}

fn env(a: f32, d: f32, s: f32, r: f32) -> MultiEnv {
    MultiEnv::adsr(a, d, s, r)
}

fn fm() -> [[ModMode; OPERATORS]; OPERATORS] {
    [[ModMode::Fm; OPERATORS]; OPERATORS]
}

/// Build one built-in preset by index, or `None` when the index is out of
/// range.
pub fn preset(index: usize) -> Option<SytrusPreset> {
    let mut operators = [SytrusOperator::default(); OPERATORS];
    let mut matrix = [[0.0_f32; OPERATORS]; OPERATORS];
    let mut modes = fm();
    let mut output = [0.0_f32; OPERATORS];
    let filter: SytrusFilter;
    let gain: f32;
    let name = *PRESET_NAMES.get(index)?;
    match index {
        0 => {
            // Epic Saw: two detuned-style carriers, two modulators.
            operators[0] = op(1.0, 1.0, -8, 0.1, env(0.02, 0.6, 0.75, 0.5));
            operators[1] = op(1.0, 0.8, 8, 0.05, env(0.025, 0.6, 0.75, 0.5));
            operators[2] = op(2.0, 0.55, 0, 0.0, env(0.01, 0.4, 0.5, 0.4));
            operators[3] = op(3.0, 0.4, 0, 0.0, env(0.01, 0.3, 0.4, 0.3));
            matrix[1][0] = 0.2;
            matrix[2][0] = 0.5;
            matrix[3][1] = 0.35;
            output[0] = 0.75;
            output[1] = 0.65;
            filter = SytrusFilter {
                cutoff_hz: 5_200.0,
                resonance: 0.2,
                env_amount: 0.35,
            };
            gain = 0.34;
        }
        1 => {
            // Bell: high modulation index with a decaying envelope.
            operators[0] = op(1.0, 1.0, 0, 0.2, env(0.001, 1.2, 0.0, 0.6));
            operators[1] = op(3.5, 0.8, 0, 0.0, env(0.001, 0.5, 0.0, 0.4));
            operators[2] = op(7.0, 0.5, 12, 0.0, env(0.001, 0.3, 0.0, 0.3));
            matrix[1][0] = 0.85;
            matrix[2][0] = 0.35;
            matrix[2][1] = 0.25;
            modes[2][1] = ModMode::Rm;
            output[0] = 1.0;
            filter = SytrusFilter {
                cutoff_hz: 14_000.0,
                resonance: 0.05,
                env_amount: 0.2,
            };
            gain = 0.32;
        }
        2 => {
            // Solid Bass: sine sub plus a short FM bite.
            operators[0] = op(1.0, 1.0, 0, 0.05, env(0.001, 0.25, 0.7, 0.15));
            operators[1] = op(0.5, 0.6, 0, 0.0, env(0.001, 0.25, 0.75, 0.15));
            operators[2] = op(2.0, 0.35, 0, 0.0, env(0.001, 0.08, 0.0, 0.1));
            matrix[2][0] = 0.3;
            output[0] = 0.9;
            output[1] = 0.7;
            filter = SytrusFilter {
                cutoff_hz: 900.0,
                resonance: 0.25,
                env_amount: 0.4,
            };
            gain = 0.36;
        }
        3 => {
            // Pluck: bright attack that decays to silence.
            operators[0] = op(1.0, 1.0, 0, 0.1, env(0.002, 0.25, 0.0, 0.15));
            operators[1] = op(2.0, 0.7, 0, 0.0, env(0.001, 0.12, 0.0, 0.1));
            operators[2] = op(4.0, 0.4, 10, 0.0, env(0.001, 0.06, 0.0, 0.08));
            matrix[1][0] = 0.6;
            matrix[2][0] = 0.25;
            matrix[1][2] = 0.2;
            output[0] = 1.0;
            filter = SytrusFilter {
                cutoff_hz: 3_500.0,
                resonance: 0.3,
                env_amount: 0.5,
            };
            gain = 0.34;
        }
        4 => {
            // Warm Pad: slow envelope, soft RM shimmer.
            operators[0] = op(1.0, 0.8, -15, 0.0, env(0.8, 1.5, 0.85, 1.8));
            operators[1] = op(1.0, 0.7, 15, 0.0, env(0.9, 1.5, 0.8, 1.8));
            operators[2] = op(2.0, 0.3, 0, 0.0, env(0.5, 1.0, 0.5, 1.2));
            operators[3] = op(1.01, 0.35, 0, 0.0, env(0.7, 1.4, 0.8, 1.6));
            matrix[2][0] = 0.2;
            matrix[3][0] = 0.55;
            modes[3][0] = ModMode::Rm;
            matrix[3][1] = 0.45;
            modes[3][1] = ModMode::Rm;
            output[0] = 0.55;
            output[1] = 0.55;
            filter = SytrusFilter {
                cutoff_hz: 1_800.0,
                resonance: 0.1,
                env_amount: 0.25,
            };
            gain = 0.34;
        }
        5 => {
            // Brass: stacked carriers with moderate modulation.
            operators[0] = op(1.0, 1.0, -6, 0.05, env(0.06, 0.5, 0.85, 0.3));
            operators[1] = op(1.0, 0.75, 6, 0.0, env(0.07, 0.5, 0.85, 0.3));
            operators[2] = op(1.0, 0.4, 0, 0.0, env(0.05, 0.4, 0.7, 0.25));
            operators[3] = op(2.0, 0.3, 0, 0.0, env(0.05, 0.3, 0.6, 0.2));
            matrix[2][0] = 0.4;
            matrix[3][1] = 0.3;
            output[0] = 0.75;
            output[1] = 0.55;
            filter = SytrusFilter {
                cutoff_hz: 4_000.0,
                resonance: 0.15,
                env_amount: 0.5,
            };
            gain = 0.32;
        }
        6 => {
            // Glass: ring-modulated carrier with a long tail.
            operators[0] = op(1.0, 0.9, -4, 0.0, env(0.003, 0.9, 0.15, 1.1));
            operators[1] = op(5.0, 0.7, 10, 0.0, env(0.002, 0.7, 0.1, 0.9));
            operators[2] = op(2.0, 0.5, 0, 0.0, env(0.002, 0.5, 0.1, 0.6));
            matrix[1][0] = 0.8;
            modes[1][0] = ModMode::Rm;
            matrix[2][0] = 0.3;
            output[0] = 0.85;
            output[1] = 0.55;
            filter = SytrusFilter {
                cutoff_hz: 9_000.0,
                resonance: 0.1,
                env_amount: 0.15,
            };
            gain = 0.3;
        }
        _ => {
            // FX Sweep: five-operator FM chain with a resonant filter.
            operators[0] = op(1.0, 0.9, 0, 0.05, env(0.05, 2.0, 0.5, 1.5));
            operators[1] = op(2.0, 0.7, 0, 0.0, env(0.05, 1.5, 0.4, 1.2));
            operators[2] = op(5.0, 0.5, 0, 0.0, env(0.04, 1.2, 0.3, 1.0));
            operators[3] = op(9.0, 0.35, 0, 0.0, env(0.04, 0.9, 0.2, 0.8));
            operators[4] = op(0.5, 0.45, 0, 0.0, env(0.06, 1.8, 0.5, 1.4));
            matrix[1][0] = 0.6;
            matrix[2][1] = 0.5;
            matrix[3][2] = 0.4;
            matrix[4][0] = 0.3;
            output[0] = 0.9;
            filter = SytrusFilter {
                cutoff_hz: 700.0,
                resonance: 0.6,
                env_amount: 0.9,
            };
            gain = 0.28;
        }
    }
    Some(SytrusPreset {
        name,
        operators,
        matrix,
        modes,
        output,
        filter,
        gain,
    })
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
struct SytrusVoice {
    key: u8,
    note_id: u64,
    velocity: f32,
    frequency: f32,
    pitch_cents: f32,
    phases: [f32; OPERATORS],
    last: [f32; OPERATORS],
    envelopes: [MultiEnvState; OPERATORS],
    released: bool,
    filter: [Svf; 2],
    age: u64,
}

/// The six-operator Sytrus generator.
pub struct Sytrus {
    sample_rate: f32,
    gain: f32,
    operators: [SytrusOperator; OPERATORS],
    matrix: [[f32; OPERATORS]; OPERATORS],
    modes: [[ModMode; OPERATORS]; OPERATORS],
    output: [f32; OPERATORS],
    filter: SytrusFilter,
    preset_index: Option<usize>,
    voices: [Option<SytrusVoice>; MAX_VOICES],
    pending: [Option<(usize, NoteEvent)>; MAX_PENDING],
    pending_len: usize,
    age: u64,
}

impl Sytrus {
    /// Build a Sytrus with the first preset loaded.
    pub fn new(sample_rate: u32) -> Result<Self, StockError> {
        check_rate(sample_rate)?;
        let mut synth = Self {
            sample_rate: sample_rate as f32,
            gain: 0.3,
            operators: [SytrusOperator::default(); OPERATORS],
            matrix: [[0.0; OPERATORS]; OPERATORS],
            modes: fm(),
            output: [0.0; OPERATORS],
            filter: SytrusFilter::default(),
            preset_index: None,
            voices: [const { None }; MAX_VOICES],
            pending: [None; MAX_PENDING],
            pending_len: 0,
            age: 0,
        };
        synth.set_preset(0)?;
        Ok(synth)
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

    /// One operator.
    pub fn operator(&self, index: usize) -> Option<&SytrusOperator> {
        self.operators.get(index)
    }

    /// Replace one operator.
    pub fn set_operator(
        &mut self,
        index: usize,
        operator: SytrusOperator,
    ) -> Result<(), StockError> {
        if index >= OPERATORS {
            return Err(StockError::InvalidIndex(index));
        }
        operator.validate()?;
        self.operators[index] = operator;
        self.preset_index = None;
        Ok(())
    }

    /// Set one modulation amount from `source` to `destination`, `-1.0..=1.0`.
    pub fn set_modulation(
        &mut self,
        source: usize,
        destination: usize,
        amount: f32,
    ) -> Result<(), StockError> {
        if source >= OPERATORS {
            return Err(StockError::InvalidIndex(source));
        }
        if destination >= OPERATORS {
            return Err(StockError::InvalidIndex(destination));
        }
        if !amount.is_finite() || !(-1.0..=1.0).contains(&amount) {
            return Err(StockError::InvalidValue {
                field: "modulation",
                value: amount,
            });
        }
        self.matrix[source][destination] = amount;
        self.preset_index = None;
        Ok(())
    }

    /// Modulation amount from `source` to `destination`.
    pub fn modulation(&self, source: usize, destination: usize) -> Option<f32> {
        self.matrix
            .get(source)
            .and_then(|row| row.get(destination))
            .copied()
    }

    /// The full six-by-six modulation matrix, indexed `[source][destination]`.
    pub fn modulation_matrix(&self) -> &[[f32; OPERATORS]; OPERATORS] {
        &self.matrix
    }

    /// Set the modulation mode of one edge.
    pub fn set_modulation_mode(
        &mut self,
        source: usize,
        destination: usize,
        mode: ModMode,
    ) -> Result<(), StockError> {
        if source >= OPERATORS {
            return Err(StockError::InvalidIndex(source));
        }
        if destination >= OPERATORS {
            return Err(StockError::InvalidIndex(destination));
        }
        self.modes[source][destination] = mode;
        Ok(())
    }

    /// Modulation mode of one edge.
    pub fn modulation_mode(&self, source: usize, destination: usize) -> Option<ModMode> {
        self.modes
            .get(source)
            .and_then(|row| row.get(destination))
            .copied()
    }

    /// Output routing level of one operator.
    pub fn output_level(&self, index: usize) -> Option<f32> {
        self.output.get(index).copied()
    }

    /// Set one operator's output routing level, `0.0..=1.0`.
    pub fn set_output_level(&mut self, index: usize, level: f32) -> Result<(), StockError> {
        if index >= OPERATORS {
            return Err(StockError::InvalidIndex(index));
        }
        if !level.is_finite() || !(0.0..=1.0).contains(&level) {
            return Err(StockError::InvalidValue {
                field: "output level",
                value: level,
            });
        }
        self.output[index] = level;
        self.preset_index = None;
        Ok(())
    }

    /// Filter settings.
    pub const fn filter(&self) -> SytrusFilter {
        self.filter
    }

    /// Replace the filter settings.
    pub fn set_filter(&mut self, filter: SytrusFilter) -> Result<(), StockError> {
        filter.validate()?;
        self.filter = filter;
        Ok(())
    }

    /// Built-in preset names.
    pub const fn preset_names() -> &'static [&'static str] {
        &PRESET_NAMES
    }

    /// Index of the loaded preset, or `None` after a manual edit.
    pub const fn current_preset(&self) -> Option<usize> {
        self.preset_index
    }

    /// Name of the loaded preset, or `"Edited"`.
    pub fn preset_name(&self) -> &'static str {
        self.preset_index
            .and_then(|index| PRESET_NAMES.get(index).copied())
            .unwrap_or("Edited")
    }

    /// Load one built-in preset by index.
    pub fn set_preset(&mut self, index: usize) -> Result<(), StockError> {
        let data = preset(index).ok_or(StockError::InvalidIndex(index))?;
        self.operators = data.operators;
        self.matrix = data.matrix;
        self.modes = data.modes;
        self.output = data.output;
        self.filter = data.filter;
        self.gain = data.gain;
        self.preset_index = Some(index);
        Ok(())
    }

    /// Load one built-in preset by name, ignoring case.
    pub fn set_preset_named(&mut self, name: &str) -> Result<(), StockError> {
        let index = PRESET_NAMES
            .iter()
            .position(|preset| preset.eq_ignore_ascii_case(name.trim()))
            .ok_or(StockError::InvalidValue {
                field: "preset name",
                value: f32::NAN,
            })?;
        self.set_preset(index)
    }

    /// Number of sounding voices.
    pub fn active_voices(&self) -> usize {
        self.voices.iter().flatten().count()
    }

    fn start_voice(&mut self, event: &NoteEvent) {
        if event.velocity == 0 || event.key > 127 {
            return;
        }
        let mut phases = [0.0_f32; OPERATORS];
        let mut envelopes = [MultiEnvState::new(); OPERATORS];
        for index in 0..OPERATORS {
            phases[index] = self.operators[index].phase.fract();
            envelopes[index].trigger(&self.operators[index].envelope);
        }
        let voice = SytrusVoice {
            key: event.key,
            note_id: event.note_id,
            velocity: f32::from(event.velocity.min(127)) / 127.0,
            frequency: 440.0 * 2.0_f32.powf((f32::from(event.key) - 69.0) / 12.0),
            pitch_cents: event.pitch,
            phases,
            last: [0.0; OPERATORS],
            envelopes,
            released: false,
            filter: [Svf::default(); 2],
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
            self.voices[index] = Some(voice);
        }
    }

    fn stop_voice(&mut self, event: &NoteEvent) {
        let operators = self.operators;
        for voice in self.voices.iter_mut().flatten() {
            let matches = if event.note_id != 0 {
                voice.note_id == event.note_id
            } else {
                voice.key == event.key
            };
            if matches && !voice.released {
                for (envelope, operator) in voice.envelopes.iter_mut().zip(operators.iter()) {
                    envelope.release(&operator.envelope);
                }
                voice.released = true;
            }
        }
    }

    fn render_frame(&mut self, output: &mut AudioBlock, frame: usize) {
        let sample_rate = self.sample_rate;
        let gain = self.gain;
        let operators = self.operators;
        let matrix = self.matrix;
        let modes = self.modes;
        let output_levels = self.output;
        let filter = self.filter;
        let k = 1.0 / (0.5 + filter.resonance * 9.5);
        let nyquist = sample_rate * 0.45;
        for slot in self.voices.iter_mut() {
            let mut dead = false;
            if let Some(voice) = slot.as_mut() {
                let base =
                    voice.frequency * 2.0_f32.powf((voice.pitch_cents) / 1_200.0) / sample_rate;
                let mut env_levels = [0.0_f32; OPERATORS];
                for index in 0..OPERATORS {
                    env_levels[index] =
                        voice.envelopes[index].next(&operators[index].envelope, sample_rate);
                }
                let mut phase_in = [0.0_f32; OPERATORS];
                let mut scale = [1.0_f32; OPERATORS];
                for source in 0..OPERATORS {
                    let value = voice.last[source];
                    if value == 0.0 {
                        continue;
                    }
                    for destination in 0..OPERATORS {
                        let amount = matrix[source][destination];
                        if amount == 0.0 {
                            continue;
                        }
                        match modes[source][destination] {
                            ModMode::Fm => {
                                phase_in[destination] += value * amount * FM_INDEX;
                            }
                            ModMode::Rm => {
                                scale[destination] += value * amount;
                            }
                            ModMode::Off => {}
                        }
                    }
                }
                let mut outs = [0.0_f32; OPERATORS];
                for index in 0..OPERATORS {
                    let operator = operators[index];
                    let increment = (base * operator.ratio).clamp(0.0, 0.49);
                    let phase = voice.phases[index]
                        + phase_in[index]
                        + voice.last[index] * operator.feedback * 0.5;
                    let mut value = (TAU * phase).sin()
                        * operator.level
                        * env_levels[index]
                        * scale[index].clamp(-2.0, 2.0);
                    if !value.is_finite() {
                        value = 0.0;
                    }
                    outs[index] = value;
                    voice.phases[index] = (voice.phases[index] + increment).fract();
                }
                voice.last = outs;
                let mut left = 0.0_f32;
                let mut right = 0.0_f32;
                for index in 0..OPERATORS {
                    let level = outs[index] * output_levels[index];
                    let (l, r) = pan_gains(operators[index].pan);
                    left += level * l;
                    right += level * r;
                }
                let cutoff = (filter.cutoff_hz
                    * 2.0_f32.powf(filter.env_amount * env_levels[0].clamp(0.0, 1.0) * 4.0))
                .clamp(20.0, nyquist.max(20.0));
                let g = (core::f32::consts::PI * cutoff / sample_rate).tan();
                let left = voice.filter[0].lowpass(left, g, k);
                let right = voice.filter[1].lowpass(right, g, k);
                let amp = voice.velocity * gain;
                add_stereo(
                    output,
                    frame,
                    (left * amp).clamp(-1.0, 1.0),
                    (right * amp).clamp(-1.0, 1.0),
                );
                if voice.released && voice.envelopes.iter().all(|envelope| !envelope.is_active()) {
                    dead = true;
                }
            }
            if dead {
                *slot = None;
            }
        }
    }
}

impl Instrument for Sytrus {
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

    fn render_frames(instrument: &mut Sytrus, frames: usize) -> AudioBlock {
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

    fn rising_crossings(samples: &[f32]) -> usize {
        samples
            .windows(2)
            .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
            .count()
    }

    /// A single clean carrier on operator 0 with a flat envelope.
    fn clean_carrier(ratio: f32) -> Sytrus {
        let mut synth = Sytrus::new(48_000).unwrap();
        synth.set_gain(1.0).unwrap();
        for source in 0..OPERATORS {
            for destination in 0..OPERATORS {
                synth.set_modulation(source, destination, 0.0).unwrap();
            }
        }
        for index in 0..OPERATORS {
            synth.set_output_level(index, 0.0).unwrap();
            let mut operator = SytrusOperator {
                ratio: 1.0,
                level: 0.0,
                pan: 0,
                phase: 0.0,
                feedback: 0.0,
                envelope: MultiEnv::adsr(0.0, 0.0, 1.0, 0.02),
            };
            if index == 0 {
                operator.ratio = ratio;
                operator.level = 1.0;
            }
            synth.set_operator(index, operator).unwrap();
        }
        synth.set_output_level(0, 1.0).unwrap();
        synth
            .set_filter(SytrusFilter {
                cutoff_hz: 20_000.0,
                resonance: 0.0,
                env_amount: 0.0,
            })
            .unwrap();
        synth
    }

    #[test]
    fn invalid_rates_parameters_and_indices_are_rejected() {
        assert_eq!(
            Sytrus::new(4_000).err(),
            Some(StockError::InvalidSampleRate(4_000))
        );
        let mut synth = Sytrus::new(48_000).unwrap();
        assert_eq!(
            synth.set_operator(6, SytrusOperator::default()),
            Err(StockError::InvalidIndex(6))
        );
        let good = SytrusOperator::default();
        assert!(synth
            .set_operator(
                0,
                SytrusOperator {
                    ratio: 0.01,
                    ..good
                }
            )
            .is_err());
        assert!(synth
            .set_operator(0, SytrusOperator { level: 1.5, ..good })
            .is_err());
        assert!(synth
            .set_operator(0, SytrusOperator { pan: 100, ..good })
            .is_err());
        assert!(synth
            .set_operator(
                0,
                SytrusOperator {
                    phase: -0.1,
                    ..good
                }
            )
            .is_err());
        assert!(synth
            .set_operator(
                0,
                SytrusOperator {
                    feedback: 2.0,
                    ..good
                }
            )
            .is_err());
        let bad_env = MultiEnv {
            sustain: 3,
            ..MultiEnv::default()
        };
        assert!(synth
            .set_operator(
                0,
                SytrusOperator {
                    envelope: bad_env,
                    ..good
                }
            )
            .is_err());
        let bad_env = MultiEnv {
            count: 1,
            ..MultiEnv::default()
        };
        assert!(synth
            .set_operator(
                0,
                SytrusOperator {
                    envelope: bad_env,
                    ..good
                }
            )
            .is_err());
        let mut stages = MultiEnv::default().stages;
        stages[0].target = 1.5;
        let bad_env = MultiEnv {
            stages,
            ..MultiEnv::default()
        };
        assert!(synth
            .set_operator(
                0,
                SytrusOperator {
                    envelope: bad_env,
                    ..good
                }
            )
            .is_err());
        assert!(synth.set_operator(0, good).is_ok());

        assert_eq!(
            synth.set_modulation(6, 0, 0.5),
            Err(StockError::InvalidIndex(6))
        );
        assert_eq!(
            synth.set_modulation(0, 6, 0.5),
            Err(StockError::InvalidIndex(6))
        );
        assert!(synth.set_modulation(0, 1, 1.5).is_err());
        assert!(synth.set_modulation(0, 1, f32::NAN).is_err());
        assert_eq!(
            synth.set_modulation_mode(0, 6, ModMode::Rm),
            Err(StockError::InvalidIndex(6))
        );
        assert!(synth.set_output_level(7, 1.0).is_err());
        assert!(synth.set_output_level(0, -0.1).is_err());
        assert!(synth.set_gain(1.1).is_err());
        assert!(synth
            .set_filter(SytrusFilter {
                cutoff_hz: 5.0,
                ..SytrusFilter::default()
            })
            .is_err());
        assert!(synth
            .set_filter(SytrusFilter {
                resonance: -0.2,
                ..SytrusFilter::default()
            })
            .is_err());
        assert_eq!(
            synth.set_preset(PRESET_NAMES.len()),
            Err(StockError::InvalidIndex(8))
        );
        assert!(synth.set_preset_named("not a preset").is_err());
    }

    #[test]
    fn every_named_preset_loads_and_renders_differently() {
        let mut signatures = Vec::new();
        for (index, name) in PRESET_NAMES.iter().enumerate() {
            let mut synth = Sytrus::new(48_000).unwrap();
            synth.set_preset_named(name).unwrap();
            assert_eq!(synth.current_preset(), Some(index));
            assert_eq!(synth.preset_name(), *name);
            assert!(synth.set_preset_named(&name.to_lowercase()).is_ok());
            synth.note(&note(NoteEventKind::On, 60, 1), 0);
            let block = render_frames(&mut synth, 1_024);
            assert!(
                block.channel(0).iter().all(|sample| sample.is_finite()),
                "{name} produced non-finite samples"
            );
            assert!(peak(&block) > 1e-4, "{name} was silent");
            signatures.push((name, block.channel(0)[512].to_bits()));
            synth.reset();
            assert_eq!(synth.active_voices(), 0);
        }
        let unique: std::collections::BTreeSet<u32> =
            signatures.iter().map(|(_, bits)| *bits).collect();
        assert!(
            unique.len() >= PRESET_NAMES.len() - 1,
            "presets sound too alike: {signatures:?}"
        );
        // Manual edits clear the preset badge.
        let mut synth = Sytrus::new(48_000).unwrap();
        synth.set_gain(0.2).unwrap();
        assert_eq!(synth.gain(), 0.2);
        synth.set_preset_named("Bell").unwrap();
        synth.set_modulation(1, 0, 0.1).unwrap();
        assert_eq!(synth.current_preset(), None);
        assert_eq!(synth.preset_name(), "Edited");
    }

    #[test]
    fn a_note_renders_audible_audio_and_release_decays() {
        let mut synth = Sytrus::new(48_000).unwrap();
        synth.set_preset_named("Pluck").unwrap();
        synth
            .set_operator(
                0,
                SytrusOperator {
                    envelope: MultiEnv::adsr(0.002, 0.25, 0.0, 0.12),
                    ..*synth.operator(0).unwrap()
                },
            )
            .unwrap();
        for index in 1..OPERATORS {
            let mut operator = *synth.operator(index).unwrap();
            operator.envelope = MultiEnv::adsr(0.001, 0.12, 0.0, 0.1);
            synth.set_operator(index, operator).unwrap();
        }
        synth.note(&note(NoteEventKind::On, 60, 1), 0);
        let block = render_frames(&mut synth, 1_024);
        assert!(peak(&block) > 0.01, "the pluck was silent");
        assert_eq!(synth.active_voices(), 1);

        synth.note(&note(NoteEventKind::Off, 60, 1), 0);
        let tail = render_frames(&mut synth, 16_000);
        assert!(tail.channel(0)[0].abs() > 0.0);
        let last = tail.channel(0)[tail.channel(0).len() - 1];
        assert!(last.abs() < 1e-6, "release did not finish: {last}");
        assert_eq!(synth.active_voices(), 0);
    }

    #[test]
    fn two_notes_use_two_voices() {
        let mut synth = clean_carrier(1.0);
        synth.note(&note(NoteEventKind::On, 60, 1), 0);
        synth.note(&note(NoteEventKind::On, 67, 2), 0);
        let block = render_frames(&mut synth, 256);
        assert_eq!(synth.active_voices(), 2);
        assert!(peak(&block) > 0.05);
        synth.note(&note(NoteEventKind::Off, 60, 1), 0);
        let block = render_frames(&mut synth, 8_000);
        assert!(block.channel(0).iter().all(|s| s.is_finite()));
        assert_eq!(synth.active_voices(), 1);
    }

    #[test]
    fn matrix_edges_and_modulation_modes_change_the_audio() {
        let render = |edit: &dyn Fn(&mut Sytrus)| {
            let mut synth = Sytrus::new(48_000).unwrap();
            synth.set_preset_named("Epic Saw").unwrap();
            synth.set_modulation(1, 0, 0.0).unwrap();
            synth.set_modulation(2, 0, 0.0).unwrap();
            synth.set_modulation(3, 1, 0.0).unwrap();
            edit(&mut synth);
            synth.note(&note(NoteEventKind::On, 60, 1), 0);
            let block = render_frames(&mut synth, 512);
            assert!(block.channel(0).iter().all(|s| s.is_finite()));
            block.channel(0).to_vec()
        };
        let dry = render(&|_| {});
        let fm = render(&|synth| {
            synth.set_modulation(1, 0, 0.8).unwrap();
            synth.set_modulation_mode(1, 0, ModMode::Fm).unwrap();
        });
        let rm = render(&|synth| {
            synth.set_modulation(1, 0, 0.8).unwrap();
            synth.set_modulation_mode(1, 0, ModMode::Rm).unwrap();
        });
        let off = render(&|synth| {
            synth.set_modulation(1, 0, 0.8).unwrap();
            synth.set_modulation_mode(1, 0, ModMode::Rm).unwrap();
            synth.set_modulation_mode(1, 0, ModMode::Off).unwrap();
        });
        assert_ne!(dry, fm, "FM edge did not change the sound");
        assert_ne!(fm, rm, "FM and RM produced the same sound");
        assert_eq!(dry, off, "a disabled edge still affected the sound");

        let mut synth = Sytrus::new(48_000).unwrap();
        synth.set_modulation(2, 4, -0.5).unwrap();
        assert_eq!(synth.modulation(2, 4), Some(-0.5));
        assert_eq!(synth.modulation_matrix()[2][4], -0.5);
        synth.set_modulation_mode(2, 4, ModMode::Rm).unwrap();
        assert_eq!(synth.modulation_mode(2, 4), Some(ModMode::Rm));
        assert_eq!(ModMode::Fm.label(), "FM");
        assert_eq!(ModMode::Rm.label(), "RM");
        assert_eq!(ModMode::Off.label(), "OFF");
    }

    #[test]
    fn ratio_and_output_routing_control_pitch_and_carriers() {
        let mut synth = clean_carrier(1.0);
        synth.note(&note(NoteEventKind::On, 69, 1), 0);
        let block = render_frames(&mut synth, 48_000);
        let crossings = rising_crossings(block.channel(0));
        assert!((crossings as i32 - 440).abs() <= 4, "crossings {crossings}");

        let mut doubled = clean_carrier(2.0);
        doubled.note(&note(NoteEventKind::On, 69, 1), 0);
        let block = render_frames(&mut doubled, 48_000);
        let crossings = rising_crossings(block.channel(0));
        assert!(
            (crossings as i32 - 880).abs() <= 4,
            "doubled crossings {crossings}"
        );

        // Output routing zero silences the carrier even while it still runs.
        let mut muted = clean_carrier(1.0);
        muted.set_output_level(0, 0.0).unwrap();
        muted.note(&note(NoteEventKind::On, 69, 1), 0);
        let block = render_frames(&mut muted, 512);
        assert_eq!(peak(&block), 0.0);
    }

    #[test]
    fn feedback_stays_bounded() {
        let mut synth = clean_carrier(2.0);
        let mut operator = *synth.operator(0).unwrap();
        operator.feedback = 1.0;
        synth.set_operator(0, operator).unwrap();
        synth.note(&note(NoteEventKind::On, 60, 1), 0);
        let block = render_frames(&mut synth, 4_800);
        assert!(block.channel(0).iter().all(|s| s.is_finite()));
        assert!(block.channel(0).iter().all(|s| s.abs() <= 1.0 + 1e-6));
    }

    #[test]
    fn reset_silences_and_rendering_is_deterministic() {
        let mut synth = Sytrus::new(48_000).unwrap();
        synth.note(&note(NoteEventKind::On, 60, 1), 0);
        let block = render_frames(&mut synth, 512);
        assert!(peak(&block) > 0.0);
        synth.reset();
        assert_eq!(synth.active_voices(), 0);
        assert_eq!(peak(&render_frames(&mut synth, 512)), 0.0);

        let mut a = Sytrus::new(48_000).unwrap();
        let mut b = Sytrus::new(48_000).unwrap();
        a.note(&note(NoteEventKind::On, 64, 3), 0);
        b.note(&note(NoteEventKind::On, 64, 3), 0);
        assert_eq!(
            render_frames(&mut a, 512).channel(0),
            render_frames(&mut b, 512).channel(0)
        );
    }

    #[test]
    fn multi_stage_envelopes_hold_and_release_through_stages() {
        let mut env = MultiEnv::adsr(0.01, 0.01, 0.5, 0.02);
        env.count = 5;
        env.sustain = 3;
        env.release = 4;
        env.stages[2] = EnvStage {
            target: 0.75,
            seconds: 0.01,
        };
        env.stages[3] = EnvStage {
            target: 0.5,
            seconds: 0.02,
        };
        env.stages[4] = EnvStage {
            target: 0.0,
            seconds: 0.02,
        };
        env.validate().unwrap();
        let rate = 48_000.0;
        let mut state = MultiEnvState::new();
        state.trigger(&env);
        let mut seen_peak = 0.0_f32;
        for _ in 0..2_400 {
            seen_peak = seen_peak.max(state.next(&env, rate));
        }
        assert!(seen_peak > 0.99);
        assert!(
            (state.level() - 0.5).abs() < 0.02,
            "level {}",
            state.level()
        );
        assert!(state.is_active());
        state.release(&env);
        for _ in 0..1_200 {
            state.next(&env, rate);
        }
        assert!(!state.is_active());
        assert!(state.is_done());
        assert!(state.level() < 0.01);

        let mut invalid = env;
        invalid.sustain = 4;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn preset_structs_are_valid() {
        for (index, name) in PRESET_NAMES.iter().enumerate() {
            let data = preset(index).unwrap();
            assert_eq!(&data.name, name);
            for operator in data.operators {
                operator.validate().unwrap();
            }
            data.filter.validate().unwrap();
            for row in data.matrix {
                for amount in row {
                    assert!((0.0..=1.0).contains(&amount));
                }
            }
            for level in data.output {
                assert!((0.0..=1.0).contains(&level));
            }
            assert!((0.0..=1.0).contains(&data.gain));
        }
        assert!(preset(PRESET_NAMES.len()).is_none());
    }
}
