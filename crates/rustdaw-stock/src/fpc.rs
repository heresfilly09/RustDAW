//! FPC drum pad controller.
//!
//! The model covers the FPC workflow: four banks of sixteen pads, two or more
//! stacked sample layers per pad, per-pad and per-layer gain, pan, tune and
//! decay, choke groups, mute groups, a MIDI note per pad and a pad grid state
//! for the UI. Notes 36..51 map to the pads of the active bank by default.
//!
//! `trigger`, `render_pad`, `note`, `render` and `reset` do not allocate.
//! Loading samples and editing pads happen on the UI thread.

use rustdaw_engine::{AudioBlock, EngineError, Instrument, NoteEvent, NoteEventKind};
use rustdaw_instruments::{pan_gains, sample_rate_for, Sample};

use crate::StockError;

/// Pads in one bank.
pub const PADS: usize = 16;
/// Banks A, B, C and D.
pub const BANKS: usize = 4;
/// Layers in one pad.
pub const MAX_LAYERS_PER_PAD: usize = 4;
/// Voices that can sound at once.
pub const MAX_VOICES: usize = 64;
/// Pending note events in one block.
pub const MAX_PENDING: usize = 64;
/// Loaded samples in one instance.
pub const MAX_SAMPLES: usize = 256;
/// First MIDI note of the default 4x4 pad map.
pub const FIRST_NOTE: u8 = 36;

/// One sample layer on a pad.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PadLayer {
    /// Index of the sample in the FPC sample pool.
    pub sample: usize,
    /// Layer gain, `0.0..=2.0`.
    pub gain: f32,
    /// Layer pan, `-64..=64`.
    pub pan: i8,
    /// Layer tune in cents, `-2400..=2400`.
    pub tune_cents: f32,
    /// Linear decay in seconds. Zero plays the whole sample.
    pub decay: f32,
    /// Lowest velocity that triggers this layer, `1..=127`.
    pub vel_low: u8,
    /// Highest velocity that triggers this layer, `1..=127`.
    pub vel_high: u8,
    /// Play the layer backwards.
    pub reverse: bool,
}

impl PadLayer {
    /// A full-range layer with unity settings.
    pub const fn new(sample: usize) -> Self {
        Self {
            sample,
            gain: 1.0,
            pan: 0,
            tune_cents: 0.0,
            decay: 0.0,
            vel_low: 1,
            vel_high: 127,
            reverse: false,
        }
    }

    /// True when the layer accepts the velocity.
    pub const fn matches(&self, velocity: u8) -> bool {
        velocity >= self.vel_low && velocity <= self.vel_high
    }

    fn validate(&self, sample_count: usize) -> Result<(), StockError> {
        if self.sample >= sample_count {
            return Err(StockError::InvalidIndex(self.sample));
        }
        check_range("layer gain", self.gain, 0.0, 2.0)?;
        if !(-64..=64).contains(&self.pan) {
            return Err(StockError::InvalidValue {
                field: "layer pan",
                value: f32::from(self.pan),
            });
        }
        check_range("layer tune", self.tune_cents, -2_400.0, 2_400.0)?;
        check_range("layer decay", self.decay, 0.0, 60.0)?;
        if self.vel_low == 0 || self.vel_low > self.vel_high {
            return Err(StockError::InvalidValue {
                field: "layer velocity range",
                value: f32::from(self.vel_low),
            });
        }
        Ok(())
    }
}

/// One drum pad.
#[derive(Clone, Debug, PartialEq)]
pub struct FpcPad {
    /// Pad name.
    pub name: String,
    /// MIDI note that triggers the pad.
    pub note: u8,
    /// Pad gain, `0.0..=2.0`.
    pub gain: f32,
    /// Pad pan, `-64..=64`.
    pub pan: i8,
    /// Pad tune in cents, `-2400..=2400`.
    pub tune_cents: f32,
    /// Pad decay in seconds. Zero keeps each layer's own decay.
    pub decay: f32,
    /// Choke group, `0..=8`. A trigger cuts every voice in the group.
    pub choke: u8,
    /// Mute group, `0..=8`. A trigger cuts older voices in the group.
    pub mute_group: u8,
    /// Sample layers, at most [`MAX_LAYERS_PER_PAD`].
    pub layers: Vec<PadLayer>,
}

impl FpcPad {
    /// A pad with the given name and note and no layers.
    pub fn new(name: impl Into<String>, note: u8) -> Self {
        Self {
            name: name.into(),
            note,
            gain: 1.0,
            pan: 0,
            tune_cents: 0.0,
            decay: 0.0,
            choke: 0,
            mute_group: 0,
            layers: Vec::new(),
        }
    }

    fn validate(&self, sample_count: usize) -> Result<(), StockError> {
        if self.name.trim().is_empty() {
            return Err(StockError::InvalidValue {
                field: "pad name",
                value: 0.0,
            });
        }
        check_range("pad gain", self.gain, 0.0, 2.0)?;
        if !(-64..=64).contains(&self.pan) {
            return Err(StockError::InvalidValue {
                field: "pad pan",
                value: f32::from(self.pan),
            });
        }
        check_range("pad tune", self.tune_cents, -2_400.0, 2_400.0)?;
        check_range("pad decay", self.decay, 0.0, 60.0)?;
        if self.choke > 8 {
            return Err(StockError::InvalidValue {
                field: "choke group",
                value: f32::from(self.choke),
            });
        }
        if self.mute_group > 8 {
            return Err(StockError::InvalidValue {
                field: "mute group",
                value: f32::from(self.mute_group),
            });
        }
        if self.layers.len() > MAX_LAYERS_PER_PAD {
            return Err(StockError::TooLong {
                len: self.layers.len(),
                limit: MAX_LAYERS_PER_PAD,
            });
        }
        for layer in &self.layers {
            layer.validate(sample_count)?;
        }
        Ok(())
    }
}

/// A snapshot of one pad for the 4x4 pad grid.
#[derive(Clone, Debug, PartialEq)]
pub struct PadState {
    /// Pad index, 0..15.
    pub index: usize,
    /// Pad name.
    pub name: String,
    /// MIDI note.
    pub note: u8,
    /// Number of layers.
    pub layers: usize,
    /// True when at least one layer points at a sample.
    pub has_sample: bool,
    /// Pad gain.
    pub gain: f32,
    /// Pad pan.
    pub pan: i8,
    /// Choke group.
    pub choke: u8,
    /// Mute group.
    pub mute_group: u8,
    /// Voices currently sounding for this pad.
    pub active_voices: usize,
    /// Last velocity that triggered the pad.
    pub last_velocity: u8,
}

fn check_range(field: &'static str, value: f32, low: f32, high: f32) -> Result<(), StockError> {
    if !value.is_finite() || !(low..=high).contains(&value) {
        return Err(StockError::InvalidValue { field, value });
    }
    Ok(())
}

struct FpcVoice {
    flat_pad: usize,
    sample: usize,
    note_id: u64,
    key: u8,
    position: f64,
    rate: f64,
    direction: f64,
    level: f32,
    decay_step: f32,
    gain: f32,
    pan: i8,
    choke: u8,
    mute_group: u8,
    age: u64,
}

/// Four banks of sixteen multi-layer drum pads.
pub struct Fpc {
    engine_rate: u32,
    gain: f32,
    bank: usize,
    pads: Vec<FpcPad>,
    samples: Vec<Sample>,
    voices: [Option<FpcVoice>; MAX_VOICES],
    pending: [Option<(usize, NoteEvent)>; MAX_PENDING],
    pending_len: usize,
    age: u64,
    last_velocity: [u8; BANKS * PADS],
}

impl Fpc {
    /// Build four banks with default names and notes 36..=51 on every bank.
    pub fn new(sample_rate: u32) -> Result<Self, StockError> {
        crate::check_rate(sample_rate)?;
        let mut pads = Vec::with_capacity(BANKS * PADS);
        for _bank in 0..BANKS {
            for pad in 0..PADS {
                pads.push(FpcPad::new(
                    format!("Pad {}", pad + 1),
                    FIRST_NOTE + pad as u8,
                ));
            }
        }
        Ok(Self {
            engine_rate: sample_rate,
            gain: 1.0,
            bank: 0,
            pads,
            samples: Vec::new(),
            voices: [const { None }; MAX_VOICES],
            pending: [None; MAX_PENDING],
            pending_len: 0,
            age: 0,
            last_velocity: [0; BANKS * PADS],
        })
    }

    /// Output gain.
    pub const fn gain(&self) -> f32 {
        self.gain
    }

    /// Set the output gain, `0.0..=1.0`.
    pub fn set_gain(&mut self, gain: f32) -> Result<(), StockError> {
        check_range("gain", gain, 0.0, 1.0)?;
        self.gain = gain;
        Ok(())
    }

    /// Active bank index, 0..3.
    pub const fn bank(&self) -> usize {
        self.bank
    }

    /// Active bank letter.
    pub const fn bank_name(&self) -> &'static str {
        match self.bank {
            0 => "A",
            1 => "B",
            2 => "C",
            _ => "D",
        }
    }

    /// Switch the active bank. A bank outside `0..4` is refused.
    pub fn set_bank(&mut self, bank: usize) -> Result<(), StockError> {
        if bank >= BANKS {
            return Err(StockError::InvalidIndex(bank));
        }
        self.bank = bank;
        Ok(())
    }

    /// Add a sample to the pool and return its index.
    pub fn add_sample(&mut self, sample: Sample) -> Result<usize, StockError> {
        if self.samples.len() >= MAX_SAMPLES {
            return Err(StockError::TooLong {
                len: self.samples.len() + 1,
                limit: MAX_SAMPLES,
            });
        }
        let index = self.samples.len();
        self.samples.push(sample);
        Ok(index)
    }

    /// One sample from the pool.
    pub fn sample(&self, index: usize) -> Option<&Sample> {
        self.samples.get(index)
    }

    /// Pads of the active bank.
    pub fn pads(&self) -> &[FpcPad] {
        let start = self.bank * PADS;
        &self.pads[start..start + PADS]
    }

    /// One pad of the active bank.
    pub fn pad(&self, pad: usize) -> Option<&FpcPad> {
        if pad >= PADS {
            return None;
        }
        self.pads.get(self.bank * PADS + pad)
    }

    /// One pad of the active bank for editing.
    pub fn pad_mut(&mut self, pad: usize) -> Option<&mut FpcPad> {
        if pad >= PADS {
            return None;
        }
        let index = self.bank * PADS + pad;
        self.pads.get_mut(index)
    }

    /// Validate and store a whole pad of the active bank.
    pub fn set_pad(&mut self, pad: usize, value: FpcPad) -> Result<(), StockError> {
        if pad >= PADS {
            return Err(StockError::InvalidIndex(pad));
        }
        value.validate(self.samples.len())?;
        self.pads[self.bank * PADS + pad] = value;
        Ok(())
    }

    /// Add one layer to a pad of the active bank.
    pub fn add_layer(&mut self, pad: usize, layer: PadLayer) -> Result<(), StockError> {
        if pad >= PADS {
            return Err(StockError::InvalidIndex(pad));
        }
        layer.validate(self.samples.len())?;
        let target = &mut self.pads[self.bank * PADS + pad];
        if target.layers.len() >= MAX_LAYERS_PER_PAD {
            return Err(StockError::TooLong {
                len: target.layers.len() + 1,
                limit: MAX_LAYERS_PER_PAD,
            });
        }
        target.layers.push(layer);
        Ok(())
    }

    /// Remove one layer from a pad of the active bank.
    pub fn remove_layer(&mut self, pad: usize, layer: usize) -> Result<PadLayer, StockError> {
        if pad >= PADS {
            return Err(StockError::InvalidIndex(pad));
        }
        let target = &mut self.pads[self.bank * PADS + pad];
        if layer >= target.layers.len() {
            return Err(StockError::InvalidIndex(layer));
        }
        Ok(target.layers.remove(layer))
    }

    /// Pad of the active bank that maps to a MIDI note.
    pub fn pad_for_note(&self, note: u8) -> Option<usize> {
        self.pads()
            .iter()
            .position(|pad| pad.note == note && pad.note <= 127)
    }

    /// Voices currently sounding for a pad of the active bank.
    pub fn pad_voices(&self, pad: usize) -> usize {
        if pad >= PADS {
            return 0;
        }
        let flat = self.bank * PADS + pad;
        self.voices
            .iter()
            .flatten()
            .filter(|voice| voice.flat_pad == flat)
            .count()
    }

    /// One snapshot per pad of the active bank, for the 4x4 pad grid.
    pub fn pad_state(&self) -> Vec<PadState> {
        let base = self.bank * PADS;
        self.pads[base..base + PADS]
            .iter()
            .enumerate()
            .map(|(index, pad)| PadState {
                index,
                name: pad.name.clone(),
                note: pad.note,
                layers: pad.layers.len(),
                has_sample: pad
                    .layers
                    .iter()
                    .any(|layer| layer.sample < self.samples.len()),
                gain: pad.gain,
                pan: pad.pan,
                choke: pad.choke,
                mute_group: pad.mute_group,
                active_voices: self.pad_voices(index),
                last_velocity: self.last_velocity[base + index],
            })
            .collect()
    }

    /// Number of sounding voices across all banks.
    pub fn active_voices(&self) -> usize {
        self.voices.iter().flatten().count()
    }

    fn trigger_voice(&mut self, flat_pad: usize, velocity: u8, note_id: u64, key: u8) {
        let pad = &self.pads[flat_pad];
        let pad_gain = pad.gain;
        let pad_pan = pad.pan;
        let pad_tune = pad.tune_cents;
        let pad_decay = pad.decay;
        let choke = pad.choke;
        let mute_group = pad.mute_group;
        let mut layers = [None; MAX_LAYERS_PER_PAD];
        let mut layer_count = 0_usize;
        for layer in pad.layers.iter().take(MAX_LAYERS_PER_PAD) {
            layers[layer_count] = Some(*layer);
            layer_count += 1;
        }
        if choke != 0 {
            for slot in self.voices.iter_mut() {
                if slot.as_ref().is_some_and(|voice| voice.choke == choke) {
                    *slot = None;
                }
            }
        }
        if mute_group != 0 {
            for slot in self.voices.iter_mut() {
                if slot
                    .as_ref()
                    .is_some_and(|voice| voice.mute_group == mute_group)
                {
                    *slot = None;
                }
            }
        }
        let rate_f32 = self.engine_rate as f32;
        let release_step = 1.0 / (0.005 * rate_f32);
        for layer in layers[..layer_count].iter().flatten() {
            if !layer.matches(velocity) {
                continue;
            }
            let Some(sample) = self.samples.get(layer.sample) else {
                continue;
            };
            let rate = sample_rate_for(
                self.engine_rate,
                sample.sample_rate(),
                60,
                60,
                pad_tune + layer.tune_cents,
            );
            let decay_seconds = if pad_decay > 0.0 {
                pad_decay
            } else {
                layer.decay
            };
            let decay_step = if decay_seconds > 0.0 {
                (1.0 / (decay_seconds * rate_f32)).max(release_step)
            } else {
                0.0
            };
            let frames = sample.data().len();
            let position = if layer.reverse {
                (frames.saturating_sub(1)) as f64
            } else {
                0.0
            };
            let age = self.age;
            self.age = self.age.wrapping_add(1);
            let voice = FpcVoice {
                flat_pad,
                sample: layer.sample,
                note_id,
                key,
                position,
                rate,
                direction: if layer.reverse { -1.0 } else { 1.0 },
                level: 1.0,
                decay_step,
                gain: pad_gain * layer.gain * f32::from(velocity.min(127)) / 127.0,
                pan: (i16::from(pad_pan) + i16::from(layer.pan)).clamp(-64, 64) as i8,
                choke,
                mute_group,
                age,
            };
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
    }

    /// Trigger one pad of the active bank, as the step sequencer does.
    pub fn render_pad(&mut self, pad: usize, velocity: u8) -> Result<(), StockError> {
        if pad >= PADS {
            return Err(StockError::InvalidIndex(pad));
        }
        if velocity == 0 || velocity > 127 {
            return Err(StockError::InvalidValue {
                field: "velocity",
                value: f32::from(velocity),
            });
        }
        let flat = self.bank * PADS + pad;
        let key = self.pads[flat].note;
        self.last_velocity[flat] = velocity;
        self.trigger_voice(flat, velocity, 0, key);
        Ok(())
    }

    fn release(&mut self, key: u8, note_id: u64) {
        let release_step = 1.0 / (0.005 * self.engine_rate as f32);
        for voice in self.voices.iter_mut().flatten() {
            let matches = if note_id != 0 {
                voice.note_id == note_id
            } else {
                voice.note_id == 0 && voice.key == key
            };
            if matches {
                voice.decay_step = voice.decay_step.max(release_step);
            }
        }
    }

    fn render_frame(&mut self, output: &mut AudioBlock, frame: usize) {
        let out_channels = output.channels();
        let global_gain = self.gain;
        let Self {
            samples, voices, ..
        } = self;
        for slot in voices.iter_mut() {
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
                voice.position += voice.rate * voice.direction;
                if voice.position < 0.0 || voice.position >= length as f64 || voice.level <= 0.0 {
                    dead = true;
                }
                let amplitude = voice.level * voice.gain * global_gain;
                if amplitude != 0.0 {
                    let (pan_l, pan_r) = pan_gains(voice.pan);
                    if out_channels == 1 {
                        output.channel_mut(0)[frame] += value * amplitude;
                    } else {
                        output.channel_mut(0)[frame] += value * amplitude * pan_l;
                        output.channel_mut(1)[frame] += value * amplitude * pan_r;
                        for channel in 2..out_channels {
                            output.channel_mut(channel)[frame] += value * amplitude * pan_r;
                        }
                    }
                }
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

    fn apply_event(&mut self, event: &NoteEvent) {
        match event.kind {
            NoteEventKind::On => {
                if event.velocity == 0 {
                    return;
                }
                if let Some(pad) = self.pad_for_note(event.key) {
                    let flat = self.bank * PADS + pad;
                    self.last_velocity[flat] = event.velocity;
                    self.trigger_voice(flat, event.velocity, event.note_id, event.key);
                }
            }
            NoteEventKind::Off => self.release(event.key, event.note_id),
        }
    }
}

impl Instrument for Fpc {
    fn reset(&mut self) {
        self.voices = [const { None }; MAX_VOICES];
        self.pending = [None; MAX_PENDING];
        self.pending_len = 0;
        self.age = 0;
        self.last_velocity = [0; BANKS * PADS];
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
        let mut index = 0_usize;
        for frame in 0..frames {
            while index < self.pending_len {
                let Some((offset, event)) = self.pending[index] else {
                    break;
                };
                if offset > frame {
                    break;
                }
                self.apply_event(&event);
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

    fn sound(value: f32, frames: usize) -> Sample {
        Sample::new(vec![value; frames], 48_000, 60).unwrap()
    }

    fn ramp() -> Sample {
        let data: Vec<f32> = (0..480).map(|index| index as f32 / 480.0).collect();
        Sample::new(data, 48_000, 60).unwrap()
    }

    fn peak(block: &AudioBlock) -> f32 {
        let mut peak = 0.0_f32;
        for channel in 0..block.channels() {
            for &sample in block.channel(channel) {
                assert!(sample.is_finite(), "non-finite sample {sample}");
                peak = peak.max(sample.abs());
            }
        }
        peak
    }

    #[test]
    fn notes_map_to_active_bank_pads() {
        let mut fpc = Fpc::new(48_000).unwrap();
        let loud = fpc.add_sample(sound(0.5, 480)).unwrap();
        let soft = fpc.add_sample(sound(0.25, 480)).unwrap();
        fpc.add_layer(0, PadLayer::new(loud)).unwrap();
        assert_eq!(fpc.pad_for_note(36), Some(0));
        assert_eq!(fpc.pad_for_note(51), Some(15));
        assert_eq!(fpc.pad_for_note(60), None);

        let mut block = AudioBlock::new(1, 8).unwrap();
        fpc.note(&note(NoteEventKind::On, 36, 127), 0);
        fpc.render(&mut block).unwrap();
        assert!((peak(&block) - 0.5).abs() < 1e-4);
        assert_eq!(fpc.pad_voices(0), 1);
        assert_eq!(fpc.active_voices(), 1);

        fpc.reset();
        fpc.set_bank(1).unwrap();
        assert_eq!(fpc.bank_name(), "B");
        fpc.add_layer(0, PadLayer::new(soft)).unwrap();
        block.clear();
        fpc.note(&note(NoteEventKind::On, 36, 127), 0);
        fpc.render(&mut block).unwrap();
        assert!(
            (peak(&block) - 0.25).abs() < 1e-4,
            "bank B did not use its own pad"
        );
        assert_eq!(fpc.pad_for_note(51), Some(15));

        let states = fpc.pad_state();
        assert_eq!(states.len(), 16);
        assert_eq!(states[0].name, "Pad 1");
        assert_eq!(states[0].note, 36);
        assert_eq!(states[0].layers, 1);
        assert!(states[0].has_sample);
        assert!(states[0].active_voices >= 1);
        assert_eq!(states[0].last_velocity, 127);
    }

    #[test]
    fn layers_stack_and_velocity_zones_select_them() {
        let mut fpc = Fpc::new(48_000).unwrap();
        let body = fpc.add_sample(sound(0.2, 480)).unwrap();
        let top = fpc.add_sample(sound(0.1, 480)).unwrap();
        fpc.add_layer(0, PadLayer::new(body)).unwrap();
        let mut loud = PadLayer::new(top);
        loud.vel_low = 100;
        loud.vel_high = 127;
        fpc.add_layer(0, loud).unwrap();

        let mut block = AudioBlock::new(1, 4).unwrap();
        fpc.note(&note(NoteEventKind::On, 36, 127), 0);
        fpc.render(&mut block).unwrap();
        assert!((peak(&block) - 0.3).abs() < 1e-4, "layers did not sum");

        fpc.reset();
        block.clear();
        fpc.note(&note(NoteEventKind::On, 36, 80), 0);
        fpc.render(&mut block).unwrap();
        let expected = 0.2 * 80.0 / 127.0;
        assert!(
            (peak(&block) - expected).abs() < 1e-4,
            "a layer outside its velocity range played: {}",
            peak(&block)
        );
    }

    #[test]
    fn choke_and_mute_groups_cut_older_voices() {
        let mut fpc = Fpc::new(48_000).unwrap();
        let long = fpc.add_sample(sound(0.5, 48_000)).unwrap();
        for pad in 0..3 {
            fpc.add_layer(pad, PadLayer::new(long)).unwrap();
        }
        // Choke group 1 on pads 0 and 1.
        fpc.pad_mut(0).unwrap().choke = 1;
        fpc.pad_mut(1).unwrap().choke = 1;
        fpc.render_pad(0, 127).unwrap();
        assert_eq!(fpc.active_voices(), 1);
        fpc.render_pad(1, 127).unwrap();
        assert_eq!(fpc.active_voices(), 1, "choke group left the old pad on");
        assert_eq!(fpc.pad_voices(0), 0);
        assert_eq!(fpc.pad_voices(1), 1);

        // Mute group 2 on pads 0 and 2.
        fpc.reset();
        fpc.pad_mut(0).unwrap().choke = 0;
        fpc.pad_mut(1).unwrap().choke = 0;
        fpc.pad_mut(0).unwrap().mute_group = 2;
        fpc.pad_mut(2).unwrap().mute_group = 2;
        fpc.render_pad(0, 127).unwrap();
        fpc.render_pad(2, 127).unwrap();
        assert_eq!(fpc.active_voices(), 1, "mute group did not cut the old pad");
        fpc.render_pad(2, 100).unwrap();
        assert_eq!(fpc.active_voices(), 1, "mute group did not cut itself");
    }

    #[test]
    fn gain_pan_tune_decay_and_reverse_shape_the_pad() {
        let mut fpc = Fpc::new(48_000).unwrap();
        let ramp_sample = fpc.add_sample(ramp()).unwrap();
        fpc.add_layer(0, PadLayer::new(ramp_sample)).unwrap();
        let mut block = AudioBlock::new(2, 2).unwrap();
        fpc.note(&note(NoteEventKind::On, 36, 127), 0);
        fpc.render(&mut block).unwrap();
        assert!(block.channel(0)[1] > 0.0);
        assert!((block.channel(0)[1] - block.channel(1)[1]).abs() < 1e-6);

        // Hard left, half gain.
        fpc.reset();
        {
            let pad = fpc.pad_mut(0).unwrap();
            pad.pan = -64;
            pad.gain = 0.5;
        }
        block.clear();
        fpc.note(&note(NoteEventKind::On, 36, 127), 0);
        fpc.render(&mut block).unwrap();
        assert!(block.channel(1)[1].abs() < 1e-6);
        let left = block.channel(0)[1];
        assert!((left - 0.5 / 480.0).abs() < 1e-5);

        // One octave up doubles the rate: second frame is index 2.
        fpc.reset();
        {
            let pad = fpc.pad_mut(0).unwrap();
            pad.pan = 0;
            pad.gain = 1.0;
            pad.tune_cents = 1_200.0;
        }
        block.clear();
        fpc.note(&note(NoteEventKind::On, 36, 127), 0);
        fpc.render(&mut block).unwrap();
        let tuned = 2.0 / 480.0 * pan_gains(0).0;
        assert!((block.channel(0)[1] - tuned).abs() < 1e-5);

        // Very short decay ends the voice.
        fpc.reset();
        {
            let pad = fpc.pad_mut(0).unwrap();
            pad.tune_cents = 0.0;
            pad.decay = 0.00001;
        }
        let mut long = AudioBlock::new(1, 64).unwrap();
        fpc.note(&note(NoteEventKind::On, 36, 127), 0);
        fpc.render(&mut long).unwrap();
        assert_eq!(fpc.active_voices(), 0);

        // Reverse plays the ramp from the top.
        let mut reverse = Fpc::new(48_000).unwrap();
        let four = reverse
            .add_sample(Sample::new(vec![0.1, 0.2, 0.3, 0.4], 48_000, 60).unwrap())
            .unwrap();
        let mut layer = PadLayer::new(four);
        layer.reverse = true;
        reverse.add_layer(0, layer).unwrap();
        let mut block = AudioBlock::new(1, 4).unwrap();
        reverse.note(&note(NoteEventKind::On, 36, 127), 0);
        reverse.render(&mut block).unwrap();
        let expected = [0.4, 0.3, 0.2, 0.1];
        for (heard, want) in block.channel(0).iter().zip(expected) {
            assert!((heard - want).abs() < 1e-4, "reverse: {heard} != {want}");
        }
    }

    #[test]
    fn note_off_releases_and_reset_clears() {
        let mut fpc = Fpc::new(48_000).unwrap();
        let long = fpc.add_sample(sound(0.5, 48_000)).unwrap();
        fpc.add_layer(0, PadLayer::new(long)).unwrap();
        let mut on = note(NoteEventKind::On, 36, 127);
        on.note_id = 9;
        let mut off = note(NoteEventKind::Off, 36, 0);
        off.note_id = 9;
        let mut block = AudioBlock::new(1, 8).unwrap();
        fpc.note(&on, 0);
        fpc.render(&mut block).unwrap();
        assert!(peak(&block) > 0.4);
        assert_eq!(fpc.active_voices(), 1);
        let mut tail = AudioBlock::new(1, 1_000).unwrap();
        fpc.note(&off, 0);
        fpc.render(&mut tail).unwrap();
        assert_eq!(fpc.active_voices(), 0, "note-off did not release the pad");
        let mut after = AudioBlock::new(1, 8).unwrap();
        fpc.render(&mut after).unwrap();
        assert_eq!(peak(&after), 0.0);

        fpc.note(&on, 0);
        block.clear();
        fpc.render(&mut block).unwrap();
        assert_eq!(fpc.active_voices(), 1);
        fpc.reset();
        assert_eq!(fpc.active_voices(), 0);
        let mut silent = AudioBlock::new(1, 8).unwrap();
        fpc.render(&mut silent).unwrap();
        assert_eq!(peak(&silent), 0.0);
    }

    #[test]
    fn empty_pads_and_invalid_edits_are_refused() {
        let mut fpc = Fpc::new(48_000).unwrap();
        let mut block = AudioBlock::new(1, 8).unwrap();
        fpc.note(&note(NoteEventKind::On, 36, 127), 0);
        fpc.render(&mut block).unwrap();
        assert_eq!(peak(&block), 0.0);
        assert!(Fpc::new(1_000).is_err());
        assert!(fpc.add_layer(16, PadLayer::new(0)).is_err());
        assert!(fpc.render_pad(16, 127).is_err());
        assert!(fpc.set_bank(BANKS).is_err());

        let sample = fpc.add_sample(sound(0.5, 480)).unwrap();
        assert!(fpc.add_layer(0, PadLayer::new(99)).is_err());
        let mut layer = PadLayer::new(sample);
        layer.gain = 5.0;
        assert!(fpc.add_layer(0, layer).is_err());
        let mut layer = PadLayer::new(sample);
        layer.pan = 90;
        assert!(fpc.add_layer(0, layer).is_err());
        let mut layer = PadLayer::new(sample);
        layer.tune_cents = 9_000.0;
        assert!(fpc.add_layer(0, layer).is_err());
        let mut layer = PadLayer::new(sample);
        layer.vel_low = 0;
        assert!(fpc.add_layer(0, layer).is_err());
        for _ in 0..MAX_LAYERS_PER_PAD {
            fpc.add_layer(0, PadLayer::new(sample)).unwrap();
        }
        assert!(fpc.add_layer(0, PadLayer::new(sample)).is_err());
        assert!(fpc.render_pad(0, 0).is_err());

        let mut bad_pad = FpcPad::new("Bad", 36);
        bad_pad.choke = 9;
        assert!(fpc.set_pad(1, bad_pad).is_err());
        let mut bad_pad = FpcPad::new("Bad", 36);
        bad_pad.mute_group = 9;
        assert!(fpc.set_pad(1, bad_pad).is_err());
        let mut bad_pad = FpcPad::new("", 36);
        bad_pad.layers = vec![PadLayer::new(sample)];
        assert!(fpc.set_pad(1, bad_pad).is_err());
    }
}
