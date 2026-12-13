//! Six-operator FM synthesizer.
//!
//! The reference exposes the FM generator through the plugin parameter block
//! and the mixer voices. The strings `OP 1` to `OP 6`, `OPERATOR [1..6]`,
//! `MOD MATRIX`, `FM SYNTH`, `FM IN * MOD ENV`, `RM IN * MOD ENV`,
//! `Carrier Synthesizer`, `Modulator pitch shift`, `Modulator pass-through`,
//! `Modulator noise level`, `Sine (for FM operators)`, `Factor coarse`,
//! `FEEDBACK` and `Modulator unison order` name the model.
//!
//! This module models six sine operators with eight modulation algorithms,
//! per-operator ratio, level, detune, feedback and ADSR, plus note pan. The
//! exact operator matrix of the reference is **open**.
//! See `docs/re-notes/11-instruments.md` section 5.

use core::f32::consts::TAU;

use rustdaw_engine::{AudioBlock, Instrument, NoteEvent, NoteEventKind};

use crate::common::{add_panned, check_range, midi_hz, Adsr, AdsrState};
use crate::{InstrumentError, MAX_PENDING, MAX_VOICES};

/// Operators in one FM voice.
pub const OPERATORS: usize = 6;

/// Phase-modulation index applied by one operator edge.
const MOD_INDEX: f32 = 2.0;

/// One modulation algorithm.
///
/// Every edge runs from a higher operator index to a lower one, so one
/// descending pass computes the voice without a graph walk. `carriers` lists
/// the operators that reach the output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FmAlgorithm {
    /// Short name used by tests and the UI.
    pub name: &'static str,
    /// `(source, destination)` modulation edges.
    pub edges: &'static [(u8, u8)],
    /// Operators summed to the output.
    pub carriers: &'static [u8],
}

/// Eight fixed FM algorithms. The names are Rust labels, not reference names.
pub const ALGORITHMS: [FmAlgorithm; 8] = [
    FmAlgorithm {
        name: "chain",
        edges: &[(5, 4), (4, 3), (3, 2), (2, 1), (1, 0)],
        carriers: &[0],
    },
    FmAlgorithm {
        name: "two stacks",
        edges: &[(5, 4), (4, 3), (3, 2), (1, 0)],
        carriers: &[0, 2],
    },
    FmAlgorithm {
        name: "three pairs",
        edges: &[(5, 4), (3, 2), (1, 0)],
        carriers: &[0, 2, 4],
    },
    FmAlgorithm {
        name: "five into one",
        edges: &[(1, 0), (2, 0), (3, 0), (4, 0), (5, 0)],
        carriers: &[0],
    },
    FmAlgorithm {
        name: "branch",
        edges: &[(5, 4), (4, 3), (3, 2), (2, 1), (1, 0), (5, 0)],
        carriers: &[0],
    },
    FmAlgorithm {
        name: "paired carrier",
        edges: &[(3, 2), (2, 1), (5, 4), (4, 1)],
        carriers: &[0, 1],
    },
    FmAlgorithm {
        name: "three carriers",
        edges: &[(5, 3), (4, 2), (3, 1)],
        carriers: &[0, 1, 2],
    },
    FmAlgorithm {
        name: "parallel and chain",
        edges: &[(5, 4), (4, 3), (2, 1), (1, 0)],
        carriers: &[0, 3],
    },
];

/// One FM operator.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FmOperator {
    /// Frequency ratio against the note, `0.05..=20`.
    pub ratio: f32,
    /// Output level, `0.0..=1.0`.
    pub level: f32,
    /// Detune in cents, `-2400..=2400`.
    pub detune_cents: f32,
    /// Self-feedback, `0.0..=1.0`.
    pub feedback: f32,
    /// Operator envelope.
    pub adsr: Adsr,
}

impl Default for FmOperator {
    fn default() -> Self {
        Self {
            ratio: 1.0,
            level: 0.0,
            detune_cents: 0.0,
            feedback: 0.0,
            adsr: Adsr::default(),
        }
    }
}

impl FmOperator {
    /// A full-level carrier.
    pub fn carrier(ratio: f32) -> Self {
        Self {
            ratio,
            level: 1.0,
            ..Self::default()
        }
    }

    /// A silent modulator.
    pub fn modulator(ratio: f32) -> Self {
        Self {
            ratio,
            level: 0.0,
            ..Self::default()
        }
    }

    /// Check every range.
    pub fn validate(&self) -> Result<(), InstrumentError> {
        check_range("ratio", self.ratio, 0.05, 20.0)?;
        check_range("level", self.level, 0.0, 1.0)?;
        check_range("detune_cents", self.detune_cents, -2_400.0, 2_400.0)?;
        check_range("feedback", self.feedback, 0.0, 1.0)?;
        self.adsr.validate()
    }
}

struct FmVoice {
    key: u8,
    note_id: u64,
    velocity: f32,
    frequency: f32,
    target_frequency: f32,
    glide_step: f32,
    pan: i8,
    phases: [f32; OPERATORS],
    last: [f32; OPERATORS],
    envelopes: [AdsrState; OPERATORS],
    age: u64,
}

/// A six-operator FM synthesizer.
pub struct FmSynth {
    sample_rate: f32,
    gain: f32,
    algorithm: usize,
    operators: [FmOperator; OPERATORS],
    voices: [Option<FmVoice>; MAX_VOICES],
    pending: [Option<(usize, NoteEvent)>; MAX_PENDING],
    pending_len: usize,
    age: u64,
}

impl FmSynth {
    /// Build an FM synthesizer with the first algorithm and one carrier.
    pub fn new(sample_rate: u32) -> Result<Self, InstrumentError> {
        if !(8_000..=384_000).contains(&sample_rate) {
            return Err(InstrumentError::InvalidSampleRate(sample_rate));
        }
        let mut operators = [FmOperator::default(); OPERATORS];
        operators[0] = FmOperator::carrier(1.0);
        for (index, operator) in operators.iter_mut().enumerate().skip(1) {
            operator.ratio = 1.0 + index as f32;
        }
        Ok(Self {
            sample_rate: sample_rate as f32,
            gain: 0.25,
            algorithm: 0,
            operators,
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
    pub fn set_gain(&mut self, gain: f32) -> Result<(), InstrumentError> {
        check_range("gain", gain, 0.0, 1.0)?;
        self.gain = gain;
        Ok(())
    }

    /// Current algorithm.
    pub const fn algorithm(&self) -> &'static FmAlgorithm {
        &ALGORITHMS[self.algorithm]
    }

    /// Select one of the eight algorithms.
    pub fn set_algorithm(&mut self, index: usize) -> Result<(), InstrumentError> {
        if index >= ALGORITHMS.len() {
            return Err(InstrumentError::InvalidAlgorithm(index));
        }
        self.algorithm = index;
        Ok(())
    }

    /// One operator.
    pub fn operator(&self, index: usize) -> Option<&FmOperator> {
        self.operators.get(index)
    }

    /// Replace one operator.
    pub fn set_operator(
        &mut self,
        index: usize,
        operator: FmOperator,
    ) -> Result<(), InstrumentError> {
        if index >= OPERATORS {
            return Err(InstrumentError::InvalidOperator(index));
        }
        operator.validate()?;
        self.operators[index] = operator;
        Ok(())
    }

    /// Number of sounding voices.
    pub fn active_voices(&self) -> usize {
        self.voices.iter().flatten().count()
    }

    fn start_voice(&mut self, event: &NoteEvent) {
        let target = midi_hz(event.key, event.pitch);
        let previous = if event.porta || event.slide {
            self.voices
                .iter()
                .flatten()
                .filter(|voice| voice.note_id != event.note_id)
                .max_by_key(|voice| voice.age)
                .map(|voice| voice.frequency)
        } else {
            None
        };
        let frequency = previous.unwrap_or(target);
        let glide_step = if previous.is_some() {
            (target - frequency) / (0.08 * self.sample_rate)
        } else {
            0.0
        };
        let mut voice = FmVoice {
            key: event.key,
            note_id: event.note_id,
            velocity: f32::from(event.velocity.min(127)) / 127.0,
            frequency,
            target_frequency: target,
            glide_step,
            pan: event.pan,
            phases: [0.0; OPERATORS],
            last: [0.0; OPERATORS],
            envelopes: [AdsrState::new(); OPERATORS],
            age: self.age,
        };
        for envelope in &mut voice.envelopes {
            envelope.trigger();
        }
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
            if matches {
                for (envelope, operator) in voice.envelopes.iter_mut().zip(operators.iter()) {
                    envelope.release(&operator.adsr, self.sample_rate);
                }
            }
        }
    }

    fn render_frame(&mut self, output: &mut AudioBlock, frame: usize) {
        let sample_rate = self.sample_rate;
        let gain = self.gain;
        let operators = self.operators;
        let algorithm = &ALGORITHMS[self.algorithm];
        let Self { voices, .. } = self;
        for slot in voices.iter_mut().take(MAX_VOICES) {
            let mut dead = false;
            if let Some(voice) = slot.as_mut() {
                if voice.glide_step != 0.0 {
                    let remaining = voice.target_frequency - voice.frequency;
                    if remaining.abs() <= voice.glide_step.abs() {
                        voice.frequency = voice.target_frequency;
                        voice.glide_step = 0.0;
                    } else {
                        voice.frequency += voice.glide_step;
                    }
                }
                let base = voice.frequency / sample_rate;
                let mut phase_in = [0.0_f32; OPERATORS];
                let mut operator_out = [0.0_f32; OPERATORS];
                for index in (0..OPERATORS).rev() {
                    let operator = operators[index];
                    let increment =
                        base * operator.ratio * 2.0_f32.powf(operator.detune_cents / 1200.0);
                    let envelope = voice.envelopes[index].next(&operator.adsr, sample_rate);
                    let phase = voice.phases[index]
                        + phase_in[index]
                        + voice.last[index] * operator.feedback * 0.5;
                    let sample = (TAU * phase).sin() * operator.level * envelope;
                    operator_out[index] = sample;
                    voice.last[index] = sample;
                    voice.phases[index] = (voice.phases[index] + increment).fract();
                    for (source, destination) in algorithm.edges {
                        if usize::from(*source) == index {
                            phase_in[usize::from(*destination)] += sample * MOD_INDEX;
                        }
                    }
                }
                let mut sum = 0.0;
                for carrier in algorithm.carriers {
                    sum += operator_out[usize::from(*carrier)];
                }
                let sample = (sum * voice.velocity * gain).clamp(-1.0, 1.0);
                add_panned(output, frame, sample, voice.pan);
                dead = !voice
                    .envelopes
                    .iter()
                    .zip(operators.iter())
                    .any(|(envelope, operator)| operator.level > 0.0 && envelope.is_active());
            }
            if dead {
                *slot = None;
            }
        }
    }
}

impl Instrument for FmSynth {
    fn reset(&mut self) {
        self.voices = [const { None }; MAX_VOICES];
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

    fn render(&mut self, output: &mut AudioBlock) -> Result<(), rustdaw_engine::EngineError> {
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

    fn flat_adsr() -> Adsr {
        Adsr {
            attack: 0.0,
            decay: 0.0,
            sustain: 1.0,
            release: 0.01,
        }
    }

    fn carrier_synth(ratio: f32) -> FmSynth {
        let mut synth = FmSynth::new(48_000).unwrap();
        synth.set_gain(1.0).unwrap();
        let mut operator = FmOperator::carrier(ratio);
        operator.adsr = flat_adsr();
        synth.set_operator(0, operator).unwrap();
        synth
    }

    fn rising_crossings(samples: &[f32]) -> usize {
        samples
            .windows(2)
            .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
            .count()
    }

    #[test]
    fn every_algorithm_is_a_valid_dag() {
        for algorithm in &ALGORITHMS {
            assert!(!algorithm.carriers.is_empty());
            for (source, destination) in algorithm.edges {
                assert!(source > destination, "{}", algorithm.name);
                assert!(usize::from(*source) < OPERATORS);
                assert!(usize::from(*destination) < OPERATORS);
            }
            for carrier in algorithm.carriers {
                assert!(usize::from(*carrier) < OPERATORS);
                assert!(!algorithm.edges.iter().any(|(source, _)| source == carrier));
            }
        }
    }

    #[test]
    fn carrier_plays_the_note_pitch() {
        let mut synth = carrier_synth(1.0);
        synth.note(&note(NoteEventKind::On, 69, 1), 0);
        let mut block = AudioBlock::new(1, 48_000).unwrap();
        synth.render(&mut block).unwrap();
        let crossings = rising_crossings(block.channel(0));
        assert!((crossings as i32 - 440).abs() <= 2, "crossings {crossings}");
    }

    #[test]
    fn ratio_two_doubles_the_pitch() {
        let mut synth = carrier_synth(2.0);
        synth.note(&note(NoteEventKind::On, 69, 1), 0);
        let mut block = AudioBlock::new(1, 24_000).unwrap();
        synth.render(&mut block).unwrap();
        let crossings = rising_crossings(block.channel(0));
        assert!((crossings as i32 - 440).abs() <= 2, "crossings {crossings}");
    }

    #[test]
    fn note_pitch_offsets_the_carrier() {
        let mut synth = carrier_synth(1.0);
        let mut event = note(NoteEventKind::On, 69, 1);
        event.pitch = 1_200.0;
        synth.note(&event, 0);
        let mut block = AudioBlock::new(1, 24_000).unwrap();
        synth.render(&mut block).unwrap();
        let crossings = rising_crossings(block.channel(0));
        assert!((crossings as i32 - 440).abs() <= 2, "crossings {crossings}");
    }

    #[test]
    fn a_portamento_note_glides_from_the_previous_pitch() {
        let mut synth = carrier_synth(1.0);
        synth.start_voice(&note(NoteEventKind::On, 60, 1));
        let mut block = AudioBlock::new(1, 512).unwrap();
        synth.render(&mut block).unwrap();
        let mut second = note(NoteEventKind::On, 72, 2);
        second.porta = true;
        synth.start_voice(&second);
        let target = midi_hz(72, 0.0);
        let started = synth
            .voices
            .iter()
            .flatten()
            .max_by_key(|voice| voice.age)
            .unwrap()
            .frequency;
        assert!(started < target, "the portamento note did not start low");
        for _ in 0..12 {
            block.clear();
            synth.render(&mut block).unwrap();
        }
        let ended = synth
            .voices
            .iter()
            .flatten()
            .max_by_key(|voice| voice.age)
            .unwrap()
            .frequency;
        assert!(
            (ended - target).abs() < 1.0,
            "portamento ended at {ended}, target {target}"
        );
    }

    #[test]
    fn modulation_changes_the_waveform() {
        let mut clean = carrier_synth(1.0);
        clean.note(&note(NoteEventKind::On, 60, 1), 0);
        let mut clean_block = AudioBlock::new(1, 512).unwrap();
        clean.render(&mut clean_block).unwrap();

        let mut modulated = carrier_synth(1.0);
        modulated.set_algorithm(1).unwrap();
        let mut modulator = FmOperator::modulator(2.0);
        modulator.level = 0.8;
        modulator.adsr = flat_adsr();
        modulated.set_operator(1, modulator).unwrap();
        modulated.note(&note(NoteEventKind::On, 60, 1), 0);
        let mut modulated_block = AudioBlock::new(1, 512).unwrap();
        modulated.render(&mut modulated_block).unwrap();

        assert_ne!(clean_block.channel(0), modulated_block.channel(0));
    }

    #[test]
    fn note_off_runs_the_release_stage() {
        let mut synth = carrier_synth(1.0);
        synth.note(&note(NoteEventKind::On, 60, 4), 0);
        let mut first = AudioBlock::new(1, 64).unwrap();
        synth.render(&mut first).unwrap();
        synth.note(&note(NoteEventKind::Off, 60, 4), 0);
        let mut tail = AudioBlock::new(1, 1_000).unwrap();
        synth.render(&mut tail).unwrap();
        assert!(tail.channel(0)[0].abs() > 0.0);
        assert_eq!(tail.channel(0)[999], 0.0);
        assert_eq!(synth.active_voices(), 0);
    }

    #[test]
    fn invalid_operators_and_algorithms_are_rejected() {
        let mut synth = FmSynth::new(48_000).unwrap();
        assert!(matches!(
            synth.set_algorithm(8),
            Err(InstrumentError::InvalidAlgorithm(8))
        ));
        let mut operator = FmOperator::carrier(0.0);
        assert!(matches!(
            synth.set_operator(0, operator),
            Err(InstrumentError::InvalidValue { field: "ratio", .. })
        ));
        operator.ratio = 1.0;
        operator.level = 1.5;
        assert!(synth.set_operator(0, operator).is_err());
        assert!(matches!(
            synth.set_operator(6, FmOperator::carrier(1.0)),
            Err(InstrumentError::InvalidOperator(6))
        ));
    }

    #[test]
    fn feedback_stays_bounded() {
        let mut synth = carrier_synth(1.0);
        let mut operator = FmOperator::carrier(2.0);
        operator.feedback = 1.0;
        operator.adsr = flat_adsr();
        synth.set_operator(0, operator).unwrap();
        synth.set_algorithm(3).unwrap();
        synth.note(&note(NoteEventKind::On, 60, 1), 0);
        let mut block = AudioBlock::new(1, 4_800).unwrap();
        synth.render(&mut block).unwrap();
        assert!(block.channel(0).iter().all(|sample| sample.is_finite()));
        assert!(block.channel(0).iter().all(|sample| sample.abs() <= 1.0));
    }
}
