//! Subtractive synthesizer.
//!
//! The reference names the subtractive generator in unit `TS404`: class
//! `TTS404` is 256 bytes with no virtual slots, and `TMixVoice404` is the
//! 688-byte mixer voice. Its editor exposes two oscillators
//! (`Osc1CoarseWheel`, `Osc1FineWheel`, `Osc1PWWheel`, `Osc1ShapeSelect` and
//! the `Osc2` set), `OscMixWheel`, `FMAmountWheel`, `RMAmountWheel`,
//! `SelectOscSync`, `FilterTypeSelect`, `TSFCutWheel`, `TSFResWheel`,
//! `TSFEnvWheel`, `LFO1AmountWheel`, `LFO1FreqWheel`, `LFO1ShapeSelect`,
//! `LFO1TargetSelect` and the `TSAttackWheel` / `TSDecayWheel` /
//! `TSSusLevelWheel` / `TSReleaseWheel` envelope set.
//!
//! This module models that control set: two oscillators, oscillator mix, FM
//! and ring modulation, a state-variable filter with an envelope amount, one
//! ADSR, one LFO and note pan. The exact DSP of `TTS404` is **open**.
//! See `docs/re-notes/11-instruments.md` section 2.

use core::f32::consts::PI;
use core::f32::consts::TAU;

use rustdaw_engine::{AudioBlock, Instrument, NoteEvent, NoteEventKind};

use crate::common::{add_panned, check_range, midi_hz, Adsr, AdsrState, Waveform};
use crate::{InstrumentError, MAX_PENDING, MAX_VOICES};

/// Filter response of the subtractive voice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FilterType {
    /// Low-pass.
    #[default]
    LowPass,
    /// High-pass.
    HighPass,
    /// Band-pass.
    BandPass,
}

/// Modulation target of the LFO.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LfoTarget {
    /// Oscillator pitch, about one semitone at full amount.
    Pitch,
    /// Filter cutoff, two octaves at full amount.
    #[default]
    Filter,
    /// Output amplitude.
    Amplitude,
}

/// Subtractive synthesizer parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SynthParams {
    /// Waveform of oscillator 1.
    pub osc1_wave: Waveform,
    /// Oscillator 1 coarse tune in semitones, `-24..=24`.
    pub osc1_coarse: i8,
    /// Oscillator 1 fine tune in cents, `-100..=100`.
    pub osc1_fine: f32,
    /// Oscillator 1 pulse width, `0.05..=0.95`.
    pub osc1_pw: f32,
    /// Waveform of oscillator 2.
    pub osc2_wave: Waveform,
    /// Oscillator 2 coarse tune in semitones, `-24..=24`.
    pub osc2_coarse: i8,
    /// Oscillator 2 fine tune in cents, `-100..=100`.
    pub osc2_fine: f32,
    /// Oscillator 2 pulse width, `0.05..=0.95`.
    pub osc2_pw: f32,
    /// Oscillator mix: 0 is oscillator 1, 1 is oscillator 2.
    pub osc_mix: f32,
    /// Phase-modulation depth from oscillator 2, `0.0..=1.0`.
    pub fm_amount: f32,
    /// Ring-modulation depth, `0.0..=1.0`.
    pub rm_amount: f32,
    /// Reset oscillator 1 at every oscillator 2 cycle.
    pub osc_sync: bool,
    /// Filter response.
    pub filter: FilterType,
    /// Filter cutoff in hertz, `20..=18000`.
    pub cutoff_hz: f32,
    /// Filter resonance, `0.0..=0.95`.
    pub resonance: f32,
    /// Filter envelope amount, `0.0..=1.0`.
    pub filter_env: f32,
    /// Amplitude envelope.
    pub amp: Adsr,
    /// LFO waveform.
    pub lfo_wave: Waveform,
    /// LFO rate in hertz, `0..=20`.
    pub lfo_rate_hz: f32,
    /// LFO depth, `0.0..=1.0`.
    pub lfo_amount: f32,
    /// LFO destination.
    pub lfo_target: LfoTarget,
    /// Output gain, `0.0..=1.0`.
    pub gain: f32,
}

impl Default for SynthParams {
    fn default() -> Self {
        Self {
            osc1_wave: Waveform::Saw,
            osc1_coarse: 0,
            osc1_fine: 0.0,
            osc1_pw: 0.5,
            osc2_wave: Waveform::Square,
            osc2_coarse: -12,
            osc2_fine: 0.0,
            osc2_pw: 0.5,
            osc_mix: 0.35,
            fm_amount: 0.0,
            rm_amount: 0.0,
            osc_sync: false,
            filter: FilterType::LowPass,
            cutoff_hz: 1_800.0,
            resonance: 0.2,
            filter_env: 0.5,
            amp: Adsr::default(),
            lfo_wave: Waveform::Sine,
            lfo_rate_hz: 5.0,
            lfo_amount: 0.0,
            lfo_target: LfoTarget::Filter,
            gain: 0.25,
        }
    }
}

impl SynthParams {
    /// Check every parameter range.
    pub fn validate(&self) -> Result<(), InstrumentError> {
        check_range("osc1_fine", self.osc1_fine, -100.0, 100.0)?;
        check_range("osc2_fine", self.osc2_fine, -100.0, 100.0)?;
        check_range("osc1_pw", self.osc1_pw, 0.05, 0.95)?;
        check_range("osc2_pw", self.osc2_pw, 0.05, 0.95)?;
        check_range("osc_mix", self.osc_mix, 0.0, 1.0)?;
        check_range("fm_amount", self.fm_amount, 0.0, 1.0)?;
        check_range("rm_amount", self.rm_amount, 0.0, 1.0)?;
        check_range("cutoff_hz", self.cutoff_hz, 20.0, 18_000.0)?;
        check_range("resonance", self.resonance, 0.0, 0.95)?;
        check_range("filter_env", self.filter_env, 0.0, 1.0)?;
        check_range("lfo_rate_hz", self.lfo_rate_hz, 0.0, 20.0)?;
        check_range("lfo_amount", self.lfo_amount, 0.0, 1.0)?;
        check_range("gain", self.gain, 0.0, 1.0)?;
        self.amp.validate()?;
        for (field, value) in [
            ("osc1_coarse", self.osc1_coarse),
            ("osc2_coarse", self.osc2_coarse),
        ] {
            if !(-24..=24).contains(&value) {
                return Err(InstrumentError::InvalidTuning {
                    field,
                    semitones: value,
                });
            }
        }
        Ok(())
    }
}

struct SynthVoice {
    key: u8,
    note_id: u64,
    velocity: f32,
    pan: i8,
    phase1: f32,
    phase2: f32,
    step1: f32,
    step2: f32,
    lfo_phase: f32,
    env: AdsrState,
    ic1: f32,
    ic2: f32,
    age: u64,
}

/// A polyphonic subtractive synthesizer.
pub struct SubSynth {
    params: SynthParams,
    sample_rate: f32,
    voices: [Option<SynthVoice>; MAX_VOICES],
    pending: [Option<(usize, NoteEvent)>; MAX_PENDING],
    pending_len: usize,
    age: u64,
}

impl SubSynth {
    /// Build a synthesizer for a sample rate.
    pub fn new(sample_rate: u32, params: SynthParams) -> Result<Self, InstrumentError> {
        validate_rate(sample_rate)?;
        params.validate()?;
        Ok(Self {
            params,
            sample_rate: sample_rate as f32,
            voices: [const { None }; MAX_VOICES],
            pending: [None; MAX_PENDING],
            pending_len: 0,
            age: 0,
        })
    }

    /// Current parameters.
    pub const fn params(&self) -> &SynthParams {
        &self.params
    }

    /// Replace the parameters. An invalid set leaves the old values in place.
    pub fn set_params(&mut self, params: SynthParams) -> Result<(), InstrumentError> {
        params.validate()?;
        self.params = params;
        Ok(())
    }

    /// Output gain.
    pub const fn gain(&self) -> f32 {
        self.params.gain
    }

    /// Set the output gain, `0.0..=1.0`.
    pub fn set_gain(&mut self, gain: f32) -> Result<(), InstrumentError> {
        check_range("gain", gain, 0.0, 1.0)?;
        self.params.gain = gain;
        Ok(())
    }

    /// Number of sounding voices.
    pub fn active_voices(&self) -> usize {
        self.voices.iter().flatten().count()
    }

    fn start_voice(&mut self, event: &NoteEvent) {
        let params = self.params;
        let step1 =
            TAU * midi_hz(
                event.key,
                event.pitch + f32::from(params.osc1_coarse) * 100.0 + params.osc1_fine,
            ) / self.sample_rate;
        let step2 =
            TAU * midi_hz(
                event.key,
                event.pitch + f32::from(params.osc2_coarse) * 100.0 + params.osc2_fine,
            ) / self.sample_rate;
        let mut voice = SynthVoice {
            key: event.key,
            note_id: event.note_id,
            velocity: f32::from(event.velocity.min(127)) / 127.0,
            pan: event.pan,
            phase1: 0.0,
            phase2: 0.0,
            step1,
            step2,
            lfo_phase: 0.0,
            env: AdsrState::new(),
            ic1: 0.0,
            ic2: 0.0,
            age: self.age,
        };
        voice.env.trigger();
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
        let release = self.params.amp;
        for voice in self.voices.iter_mut().flatten() {
            let matches = if event.note_id != 0 {
                voice.note_id == event.note_id
            } else {
                voice.key == event.key
            };
            if matches {
                voice.env.release(&release, self.sample_rate);
            }
        }
    }

    fn render_frame(&mut self, output: &mut AudioBlock, frame: usize) {
        let params = self.params;
        let sample_rate = self.sample_rate;
        for slot in 0..MAX_VOICES {
            let mut dead = false;
            if let Some(voice) = self.voices[slot].as_mut() {
                let env_level = voice.env.next(&params.amp, sample_rate);
                let lfo = params.lfo_wave.sample(voice.lfo_phase, 0.5);
                voice.lfo_phase = (voice.lfo_phase + params.lfo_rate_hz / sample_rate).fract();

                let pitch_mult = if params.lfo_target == LfoTarget::Pitch {
                    1.0 + lfo * params.lfo_amount * 0.06
                } else {
                    1.0
                };
                let previous2 = voice.phase2;
                voice.phase2 = (voice.phase2 + voice.step2 * pitch_mult).rem_euclid(TAU);
                if params.osc_sync && voice.phase2 < previous2 {
                    voice.phase1 = 0.0;
                } else {
                    voice.phase1 = (voice.phase1 + voice.step1 * pitch_mult).rem_euclid(TAU);
                }

                let normalized2 = voice.phase2 / TAU;
                let phase1 = voice.phase1 / TAU + normalized2 * params.fm_amount * 0.5;
                let osc1 = params.osc1_wave.sample(phase1, params.osc1_pw);
                let osc2 = params.osc2_wave.sample(normalized2, params.osc2_pw);
                let ring = 1.0 - params.rm_amount + params.rm_amount * osc2;
                let mix = osc1 * (1.0 - params.osc_mix) + osc2 * params.osc_mix;
                let input = mix * ring;

                let lfo_filter = if params.lfo_target == LfoTarget::Filter {
                    2.0_f32.powf(lfo * params.lfo_amount * 2.0)
                } else {
                    1.0
                };
                let cutoff = (params.cutoff_hz
                    * 2.0_f32.powf(params.filter_env * env_level * 4.0)
                    * lfo_filter)
                    .clamp(20.0, sample_rate * 0.45);
                let g = (PI * cutoff / sample_rate).tan().min(8.0);
                let damping = 2.0 - 2.0 * params.resonance * 0.95;
                let a1 = 1.0 / (1.0 + g * (g + damping));
                let a2 = g * a1;
                let a3 = g * a2;
                let v3 = input - voice.ic2;
                let v1 = a1 * voice.ic1 + a2 * v3;
                let v2 = voice.ic2 + a2 * voice.ic1 + a3 * v3;
                voice.ic1 = 2.0 * v1 - voice.ic1;
                voice.ic2 = 2.0 * v2 - voice.ic2;
                if !voice.ic1.is_finite() || !voice.ic2.is_finite() {
                    voice.ic1 = 0.0;
                    voice.ic2 = 0.0;
                }
                voice.ic1 = voice.ic1.clamp(-8.0, 8.0);
                voice.ic2 = voice.ic2.clamp(-8.0, 8.0);
                let filtered = match params.filter {
                    FilterType::LowPass => v2,
                    FilterType::HighPass => input - damping * v1 - v2,
                    FilterType::BandPass => v1,
                };

                let lfo_amp = if params.lfo_target == LfoTarget::Amplitude {
                    (1.0 + lfo * params.lfo_amount).max(0.0)
                } else {
                    1.0
                };
                let sample = (filtered * env_level * voice.velocity * params.gain * lfo_amp)
                    .clamp(-1.0, 1.0);
                add_panned(output, frame, sample, voice.pan);
                dead = !voice.env.is_active();
            }
            if dead {
                self.voices[slot] = None;
            }
        }
    }
}

impl Instrument for SubSynth {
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

fn validate_rate(sample_rate: u32) -> Result<(), InstrumentError> {
    if !(8_000..=384_000).contains(&sample_rate) {
        return Err(InstrumentError::InvalidSampleRate(sample_rate));
    }
    Ok(())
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

    fn flat_params() -> SynthParams {
        SynthParams {
            osc1_wave: Waveform::Sine,
            osc_mix: 0.0,
            cutoff_hz: 18_000.0,
            resonance: 0.0,
            filter_env: 0.0,
            amp: Adsr {
                attack: 0.0,
                decay: 0.0,
                sustain: 1.0,
                release: 0.01,
            },
            lfo_amount: 0.0,
            gain: 1.0,
            ..SynthParams::default()
        }
    }

    fn rising_crossings(samples: &[f32]) -> usize {
        samples
            .windows(2)
            .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
            .count()
    }

    #[test]
    fn sine_oscillator_tracks_the_note_pitch() {
        let mut synth = SubSynth::new(48_000, flat_params()).unwrap();
        synth.note(&note(NoteEventKind::On, 69, 1), 0);
        let mut block = AudioBlock::new(1, 48_000).unwrap();
        synth.render(&mut block).unwrap();
        let crossings = rising_crossings(block.channel(0));
        assert!((crossings as i32 - 440).abs() <= 2, "crossings {crossings}");
        assert!(block.channel(0).iter().any(|sample| sample.abs() > 0.1));
    }

    #[test]
    fn coarse_tune_raises_the_pitch_one_octave() {
        let mut params = flat_params();
        params.osc1_coarse = 12;
        let mut synth = SubSynth::new(48_000, params).unwrap();
        synth.note(&note(NoteEventKind::On, 69, 1), 0);
        let mut block = AudioBlock::new(1, 24_000).unwrap();
        synth.render(&mut block).unwrap();
        let crossings = rising_crossings(block.channel(0));
        assert!((crossings as i32 - 440).abs() <= 2, "crossings {crossings}");
    }

    #[test]
    fn low_pass_filter_darkens_the_signal() {
        let mut open = flat_params();
        open.cutoff_hz = 18_000.0;
        let mut closed = flat_params();
        closed.cutoff_hz = 120.0;
        let mut open_synth = SubSynth::new(48_000, open).unwrap();
        let mut closed_synth = SubSynth::new(48_000, closed).unwrap();
        open_synth.note(&note(NoteEventKind::On, 81, 1), 0);
        closed_synth.note(&note(NoteEventKind::On, 81, 1), 0);
        let mut open_block = AudioBlock::new(1, 4_800).unwrap();
        let mut closed_block = AudioBlock::new(1, 4_800).unwrap();
        open_synth.render(&mut open_block).unwrap();
        closed_synth.render(&mut closed_block).unwrap();
        let rms = |samples: &[f32]| {
            (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
        };
        assert!(rms(closed_block.channel(0)) < rms(open_block.channel(0)) * 0.5);
    }

    #[test]
    fn note_off_runs_the_release_stage() {
        let mut synth = SubSynth::new(48_000, flat_params()).unwrap();
        synth.note(&note(NoteEventKind::On, 60, 7), 0);
        let mut first = AudioBlock::new(1, 64).unwrap();
        synth.render(&mut first).unwrap();
        assert!(first.channel(0).iter().any(|sample| sample.abs() > 0.05));

        synth.note(&note(NoteEventKind::Off, 60, 7), 0);
        let mut second = AudioBlock::new(1, 1_000).unwrap();
        synth.render(&mut second).unwrap();
        let tail = second.channel(0);
        assert!(tail[0].abs() > 0.0);
        assert_eq!(tail[999], 0.0);
        assert_eq!(synth.active_voices(), 0);
    }

    #[test]
    fn invalid_parameters_are_rejected() {
        let mut params = flat_params();
        params.cutoff_hz = 0.0;
        assert!(matches!(
            SubSynth::new(48_000, params),
            Err(InstrumentError::InvalidValue {
                field: "cutoff_hz",
                ..
            })
        ));
        params = flat_params();
        params.osc1_coarse = 40;
        assert!(matches!(
            SubSynth::new(48_000, params),
            Err(InstrumentError::InvalidTuning { .. })
        ));
        assert!(matches!(
            SubSynth::new(2_000, flat_params()),
            Err(InstrumentError::InvalidSampleRate(2_000))
        ));
    }

    #[test]
    fn oscillator_sync_resets_the_first_phase() {
        let mut free = flat_params();
        free.osc1_wave = Waveform::Saw;
        free.osc2_coarse = 12;
        let mut synced = free;
        synced.osc_sync = true;
        let mut free_synth = SubSynth::new(48_000, free).unwrap();
        let mut synced_synth = SubSynth::new(48_000, synced).unwrap();
        free_synth.note(&note(NoteEventKind::On, 48, 1), 0);
        synced_synth.note(&note(NoteEventKind::On, 48, 1), 0);
        let mut free_block = AudioBlock::new(1, 512).unwrap();
        let mut synced_block = AudioBlock::new(1, 512).unwrap();
        free_synth.render(&mut free_block).unwrap();
        synced_synth.render(&mut synced_block).unwrap();
        assert_ne!(free_block.channel(0), synced_block.channel(0));
    }

    #[test]
    fn voice_limit_steals_the_oldest_note() {
        let mut synth = SubSynth::new(48_000, flat_params()).unwrap();
        for id in 0..(MAX_VOICES as u64 + 4) {
            synth.note(&note(NoteEventKind::On, 60, id), 0);
        }
        let mut block = AudioBlock::new(1, 128).unwrap();
        synth.render(&mut block).unwrap();
        assert_eq!(synth.active_voices(), MAX_VOICES);
        assert!(block.channel(0).iter().all(|sample| sample.is_finite()));
    }
}
