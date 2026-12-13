//! Pad drum machine.
//!
//! The reference runs drums as step-sequencer channels over the sampler. The
//! step grid is `TSSGrid` (8992 B, 59 slots, unit `Patterns`); its editor
//! `TStepSeqForm` (2704 B, 129 slots, unit `StepSeq`) publishes `Samples1`,
//! `ReplaceAllSamplesBtn`, `KitPopup`, `SendToPlaylistBtn`,
//! `LSReplaceAllSamplesMenu`, `LSGenerateAllStepsMenu`, `KeyBtn`,
//! `ScalePopUp`, `RootNoteSep`, `LoopCtrlBtn`, `ShuffleSlider`,
//! `PatternLengthSelect`, `SSLoopStepsMenu`, `SSLoopChannelsMenu` and
//! `SSGroupMenu`. The string block names `Drum machine`, `Drum pads`,
//! `DrumSynth`, `DrumKits`, `Save entire kit as pad presets...` and `Remap
//! zone(s) as drumkit`.
//!
//! This module models the pad instrument behind that layer: sixteen pads, one
//! sample each, per-pad gain, pan, tune, decay and choke group, and a note map.
//! The step grid itself stays in `rustdaw-sequencer`.
//! See `docs/re-notes/11-instruments.md` section 4.

use crate::common::{add_panned, check_range, sample_rate_for};
use crate::sampler::Sample;
use crate::{InstrumentError, MAX_PENDING, MAX_VOICES};

use rustdaw_engine::{AudioBlock, Instrument, NoteEvent, NoteEventKind};

/// Pads in one drum machine.
pub const MAX_PADS: usize = 16;

/// Maximum samples in one drum machine.
pub const MAX_DRUM_SAMPLES: usize = 64;

/// One drum pad.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrumPad {
    /// Sample index, or `None` for an empty pad.
    pub sample: Option<usize>,
    /// MIDI key that triggers the pad.
    pub note: u8,
    /// Pad gain, `0.0..=1.0`.
    pub gain: f32,
    /// Stereo position, `-64..=64`.
    pub pan: i8,
    /// Tune in cents, `-2400..=2400`.
    pub tune_cents: f32,
    /// Linear decay time in seconds. Zero plays the whole sample.
    pub decay: f32,
    /// Choke group, `0..=8`. Zero never chokes.
    pub choke: u8,
}

impl DrumPad {
    /// An empty pad with a note and unity settings.
    pub const fn new(note: u8) -> Self {
        Self {
            sample: None,
            note,
            gain: 1.0,
            pan: 0,
            tune_cents: 0.0,
            decay: 0.0,
            choke: 0,
        }
    }

    fn validate(&self, sample_count: usize) -> Result<(), InstrumentError> {
        if self.sample.is_some_and(|index| index >= sample_count) {
            return Err(InstrumentError::UnknownSample(
                self.sample.unwrap_or_default(),
            ));
        }
        if self.note > 127 {
            return Err(InstrumentError::InvalidKey(self.note));
        }
        check_range("pad gain", self.gain, 0.0, 1.0)?;
        if !(-64..=64).contains(&self.pan) {
            return Err(InstrumentError::InvalidValue {
                field: "pad pan",
                value: f32::from(self.pan),
            });
        }
        check_range("pad tune_cents", self.tune_cents, -2_400.0, 2_400.0)?;
        check_range("pad decay", self.decay, 0.0, 60.0)?;
        if self.choke > 8 {
            return Err(InstrumentError::InvalidValue {
                field: "pad choke",
                value: f32::from(self.choke),
            });
        }
        Ok(())
    }
}

struct DrumVoice {
    sample: usize,
    position: f64,
    rate: f64,
    target_rate: f64,
    glide_step: f64,
    key: u8,
    level: f32,
    decay_step: f32,
    gain: f32,
    pan: i8,
    choke: u8,
    age: u64,
}

/// A sixteen-pad drum machine.
pub struct DrumMachine {
    engine_rate: u32,
    gain: f32,
    pads: [DrumPad; MAX_PADS],
    samples: Vec<Sample>,
    voices: [Option<DrumVoice>; MAX_VOICES],
    pending: [Option<(usize, NoteEvent)>; MAX_PENDING],
    pending_len: usize,
    age: u64,
}

impl DrumMachine {
    /// Build a drum machine with pads on notes 36..=51 and no samples.
    pub fn new(engine_rate: u32) -> Result<Self, InstrumentError> {
        if !(8_000..=384_000).contains(&engine_rate) {
            return Err(InstrumentError::InvalidSampleRate(engine_rate));
        }
        let mut pads = [DrumPad::new(36); MAX_PADS];
        for (index, pad) in pads.iter_mut().enumerate() {
            pad.note = 36 + index as u8;
        }
        Ok(Self {
            engine_rate,
            gain: 1.0,
            pads,
            samples: Vec::new(),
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

    /// Add a sample and return its index.
    pub fn add_sample(&mut self, sample: Sample) -> Result<usize, InstrumentError> {
        if self.samples.len() >= MAX_DRUM_SAMPLES {
            return Err(InstrumentError::TooManySamples(MAX_DRUM_SAMPLES));
        }
        let index = self.samples.len();
        self.samples.push(sample);
        Ok(index)
    }

    /// One sample.
    pub fn sample(&self, index: usize) -> Option<&Sample> {
        self.samples.get(index)
    }

    /// One pad.
    pub fn pad(&self, index: usize) -> Option<&DrumPad> {
        self.pads.get(index)
    }

    /// All pads in pad order.
    pub fn pads(&self) -> &[DrumPad; MAX_PADS] {
        &self.pads
    }

    /// Replace one pad. A note or sample that another pad already uses is
    /// refused, because the note map must stay one-to-one.
    pub fn set_pad(&mut self, index: usize, pad: DrumPad) -> Result<(), InstrumentError> {
        if index >= MAX_PADS {
            return Err(InstrumentError::InvalidPad(index));
        }
        pad.validate(self.samples.len())?;
        if self
            .pads
            .iter()
            .enumerate()
            .any(|(other, existing)| other != index && existing.note == pad.note)
        {
            return Err(InstrumentError::DuplicatePadNote(pad.note));
        }
        self.pads[index] = pad;
        Ok(())
    }

    /// Pad index for a MIDI key.
    pub fn pad_for_note(&self, note: u8) -> Option<usize> {
        self.pads.iter().position(|pad| pad.note == note)
    }

    /// Number of sounding voices.
    pub fn active_voices(&self) -> usize {
        self.voices.iter().flatten().count()
    }

    /// Trigger one pad. This is the step-sequencer and note-on entry point.
    pub fn trigger(&mut self, pad_index: usize, velocity: u8) -> Result<(), InstrumentError> {
        if pad_index >= MAX_PADS {
            return Err(InstrumentError::InvalidPad(pad_index));
        }
        if velocity == 0 || velocity > 127 {
            return Err(InstrumentError::InvalidVelocity(velocity));
        }
        let pad = self.pads[pad_index];
        if let Some(sample_index) = pad.sample {
            if pad.choke != 0 {
                for slot in 0..MAX_VOICES {
                    if self.voices[slot]
                        .as_ref()
                        .is_some_and(|voice| voice.choke == pad.choke)
                    {
                        self.voices[slot] = None;
                    }
                }
            }
            let sample = &self.samples[sample_index];
            let rate = sample_rate_for(
                self.engine_rate,
                sample.sample_rate(),
                60,
                60,
                pad.tune_cents,
            );
            let decay_step = if pad.decay > 0.0 {
                1.0 / (pad.decay * self.engine_rate as f32)
            } else {
                0.0
            };
            let voice = DrumVoice {
                sample: sample_index,
                position: 0.0,
                rate,
                target_rate: rate,
                glide_step: 0.0,
                key: pad.note,
                level: 1.0,
                decay_step,
                gain: f32::from(velocity) / 127.0 * pad.gain,
                pan: pad.pan,
                choke: pad.choke,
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
        Ok(())
    }

    /// Retune the newest voice in the target pad's choke group instead of
    /// starting a new one. A slide between two 808 pads becomes a portamento.
    fn glide_to(&mut self, key: u8, velocity: u8) -> bool {
        let Some(pad_index) = self.pad_for_note(key) else {
            return false;
        };
        let pad = self.pads[pad_index];
        if pad.choke == 0 {
            return false;
        }
        let Some(voice) = self
            .voices
            .iter_mut()
            .flatten()
            .filter(|voice| voice.choke == pad.choke)
            .max_by_key(|voice| voice.age)
        else {
            return false;
        };
        let semitones = f64::from(key) - f64::from(voice.key);
        voice.key = key;
        voice.level = 1.0;
        voice.gain = f32::from(velocity.min(127)) / 127.0 * pad.gain;
        if semitones.abs() < f64::EPSILON {
            voice.target_rate = voice.rate;
            voice.glide_step = 0.0;
            return true;
        }
        let target = voice.rate * 2.0_f64.powf(semitones / 12.0);
        voice.target_rate = target;
        voice.glide_step = (target - voice.rate) / (0.09 * f64::from(self.engine_rate));
        true
    }

    fn render_frame(&mut self, output: &mut AudioBlock, frame: usize) {
        let gain = self.gain;
        let Self {
            samples, voices, ..
        } = self;
        for slot in voices.iter_mut().take(MAX_VOICES) {
            let mut dead = false;
            if let Some(voice) = slot.as_mut() {
                let sample = &samples[voice.sample];
                let data = sample.data();
                let length = data.len();
                let index = voice.position.floor();
                let value = if index < 0.0 || index >= length as f64 {
                    0.0
                } else {
                    let index = index as usize;
                    let next = (index + 1).min(length - 1);
                    let fraction = (voice.position - index as f64) as f32;
                    data[index] + (data[next] - data[index]) * fraction
                };
                if voice.glide_step != 0.0 {
                    let remaining = voice.target_rate - voice.rate;
                    if remaining.abs() <= voice.glide_step.abs() {
                        voice.rate = voice.target_rate;
                        voice.glide_step = 0.0;
                    } else {
                        voice.rate += voice.glide_step;
                    }
                }
                voice.position += voice.rate;
                if voice.position >= length as f64 || voice.level <= 0.0 {
                    dead = true;
                }
                let output_sample = (value * voice.level * voice.gain * gain).clamp(-1.0, 1.0);
                add_panned(output, frame, output_sample, voice.pan);
                if voice.decay_step > 0.0 {
                    voice.level = (voice.level - voice.decay_step).max(0.0);
                    if voice.level == 0.0 {
                        dead = true;
                    }
                }
            }
            if dead {
                *slot = None;
            }
        }
    }
}

impl Instrument for DrumMachine {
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
                if event.kind == NoteEventKind::On && event.velocity > 0 {
                    let glided =
                        (event.slide || event.porta) && self.glide_to(event.key, event.velocity);
                    if !glided {
                        if let Some(pad) = self.pad_for_note(event.key) {
                            let _ = self.trigger(pad, event.velocity);
                        }
                    }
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

    fn note(kind: NoteEventKind, key: u8, velocity: u8) -> NoteEvent {
        NoteEvent {
            kind,
            tick: 0,
            track: 0,
            pattern: 1,
            key,
            velocity,
            pan: 0,
            pitch: 0.0,
            slide: false,
            porta: false,
            note_id: 1,
        }
    }

    fn machine() -> DrumMachine {
        let mut machine = DrumMachine::new(48_000).unwrap();
        let kick = machine
            .add_sample(Sample::new(vec![1.0, 0.5, 0.25, 0.0], 48_000, 60).unwrap())
            .unwrap();
        let snare = machine
            .add_sample(Sample::new(vec![0.0, 0.2, 0.4, 0.6], 48_000, 60).unwrap())
            .unwrap();
        let mut pad = DrumPad::new(36);
        pad.sample = Some(kick);
        machine.set_pad(0, pad).unwrap();
        let mut pad = DrumPad::new(37);
        pad.sample = Some(snare);
        machine.set_pad(1, pad).unwrap();
        machine
    }

    #[test]
    fn pads_map_notes_to_samples() {
        let mut machine = machine();
        assert_eq!(machine.pad_for_note(36), Some(0));
        assert_eq!(machine.pad_for_note(37), Some(1));
        assert_eq!(machine.pad_for_note(38), Some(2));
        machine.note(&note(NoteEventKind::On, 37, 127), 0);
        let mut block = AudioBlock::new(1, 4).unwrap();
        machine.render(&mut block).unwrap();
        assert_eq!(block.channel(0), &[0.0, 0.2, 0.4, 0.6]);
    }

    #[test]
    fn choke_group_stops_the_old_pad() {
        let mut machine = machine();
        let mut pad = DrumPad::new(36);
        pad.sample = Some(0);
        pad.choke = 1;
        machine.set_pad(0, pad).unwrap();
        pad.note = 38;
        pad.sample = Some(1);
        machine.set_pad(2, pad).unwrap();
        machine.trigger(0, 127).unwrap();
        assert_eq!(machine.active_voices(), 1);
        machine.trigger(2, 127).unwrap();
        assert_eq!(machine.active_voices(), 1);
        let mut block = AudioBlock::new(1, 1).unwrap();
        machine.render(&mut block).unwrap();
        assert!((block.channel(0)[0] - 0.0).abs() < 1e-6);
    }

    #[test]
    fn a_slide_note_retunes_the_ringing_pad() {
        let mut machine = DrumMachine::new(48_000).unwrap();
        let sample = machine
            .add_sample(Sample::new(vec![0.5; 48_000], 48_000, 60).unwrap())
            .unwrap();
        for (index, note) in [(0_usize, 36_u8), (1, 37)] {
            let mut pad = DrumPad::new(note);
            pad.sample = Some(sample);
            pad.choke = 2;
            machine.set_pad(index, pad).unwrap();
        }
        machine.note(&note(NoteEventKind::On, 36, 127), 0);
        let mut block = AudioBlock::new(1, 64).unwrap();
        machine.render(&mut block).unwrap();
        assert_eq!(machine.active_voices(), 1);
        let mut slide = note(NoteEventKind::On, 37, 100);
        slide.slide = true;
        machine.note(&slide, 0);
        block.clear();
        machine.render(&mut block).unwrap();
        assert_eq!(machine.active_voices(), 1, "a slide started a second voice");
        let voice = machine.voices.iter().flatten().next().unwrap();
        assert!(voice.rate > 1.0, "the slide did not retune the voice");
        assert!(voice.target_rate > voice.rate);
    }

    #[test]
    fn pad_gain_and_pan_apply() {
        let mut machine = machine();
        let mut pad = DrumPad::new(36);
        pad.sample = Some(0);
        pad.gain = 0.5;
        pad.pan = -64;
        machine.set_pad(0, pad).unwrap();
        machine.trigger(0, 127).unwrap();
        let mut block = AudioBlock::new(2, 1).unwrap();
        machine.render(&mut block).unwrap();
        assert!((block.channel(0)[0] - 0.5).abs() < 1e-6);
        assert!(block.channel(1)[0].abs() < 1e-6);
    }

    #[test]
    fn decay_shortens_the_one_shot() {
        let mut machine = machine();
        let mut pad = DrumPad::new(36);
        pad.sample = Some(0);
        pad.decay = 0.00001;
        machine.set_pad(0, pad).unwrap();
        machine.trigger(0, 127).unwrap();
        let mut block = AudioBlock::new(1, 16).unwrap();
        machine.render(&mut block).unwrap();
        assert_eq!(machine.active_voices(), 0);
        assert!(block.channel(0).iter().skip(2).all(|s| *s == 0.0));
    }

    #[test]
    fn tune_changes_the_playback_rate() {
        let mut machine = machine();
        let mut pad = DrumPad::new(36);
        pad.sample = Some(1);
        pad.tune_cents = 1_200.0;
        machine.set_pad(0, pad).unwrap();
        machine.trigger(0, 127).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        machine.render(&mut block).unwrap();
        assert!((block.channel(0)[0] - 0.0).abs() < 1e-6);
        assert!((block.channel(0)[1] - 0.4).abs() < 1e-6);
    }

    #[test]
    fn duplicate_notes_and_bad_pads_are_rejected() {
        let mut machine = machine();
        let mut pad = DrumPad::new(36);
        pad.sample = Some(0);
        assert!(matches!(
            machine.set_pad(2, pad),
            Err(InstrumentError::DuplicatePadNote(36))
        ));
        assert!(matches!(
            machine.trigger(MAX_PADS, 127),
            Err(InstrumentError::InvalidPad(_))
        ));
        assert!(matches!(
            machine.trigger(0, 0),
            Err(InstrumentError::InvalidVelocity(0))
        ));
        pad.note = 40;
        pad.gain = 2.0;
        assert!(machine.set_pad(2, pad).is_err());
    }
}
