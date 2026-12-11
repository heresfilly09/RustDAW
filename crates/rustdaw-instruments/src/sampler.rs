//! Sample player with key, velocity and round-robin layers.
//!
//! The reference keeps sample data in `TWAVSample` (376 B, 3 slots) and
//! `TChanWAVSample` (1176 B, 3 slots, unit `Instruments`). `TChannelSample`
//! (208 B), `TChannelSampleLoopPoints` (200 B) and `TChannelSamplePool`
//! (128 B) hold the channel-side copy, its loop points and the pool.
//!
//! The sampler editor exposes `SamplerPanel`, `MiddleNoteSel`, `LowNoteSel`,
//! `HighNoteSel`, `ResampleBox`, `FineTuneEdit`, `PitchDetectBtn` and
//! `TempoSyncBox`. `TDWPRenderForm` adds `MIDILowNoteSelect`,
//! `MIDIHighNoteSelect`, `ZoneKeySteps`, `ZoneVelocitySteps`, `ZoneOffset`,
//! `EnableLoopingBox`, `dwLoopStart`, `dwCFLength`, `dwLoopSnap`,
//! `DeclickInBox` and `DeClickOutBox`. The DW sample field `dwMultiSample`
//! names the multisample path.
//!
//! This module models that layer: one sample with a root key and loop, layers
//! with key and velocity zones, round-robin variants per group, linear
//! interpolation, declick fades and note pan. Sample decoding is outside this
//! crate. See `docs/re-notes/11-instruments.md` section 3.

use crate::common::{add_panned, check_range, sample_rate_for};
use crate::{InstrumentError, MAX_PENDING, MAX_VOICES};

use rustdaw_engine::{AudioBlock, Instrument, NoteEvent, NoteEventKind};

/// Maximum samples in one sampler.
pub const MAX_SAMPLES: usize = 64;

/// Maximum layers in one sampler.
pub const MAX_LAYERS: usize = 32;

const MAX_LAYER_MATCH: usize = 8;
const MAX_GROUPS: usize = 16;

/// One mono sample with a root key and an optional loop.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    data: Vec<f32>,
    sample_rate: u32,
    root_key: u8,
    loop_start: usize,
    loop_end: usize,
    loop_enabled: bool,
}

impl Sample {
    /// Build a sample. The data must not be empty and must be finite.
    pub fn new(data: Vec<f32>, sample_rate: u32, root_key: u8) -> Result<Self, InstrumentError> {
        if !(8_000..=384_000).contains(&sample_rate) {
            return Err(InstrumentError::InvalidSampleRate(sample_rate));
        }
        if root_key > 127 {
            return Err(InstrumentError::InvalidKey(root_key));
        }
        if data.is_empty() {
            return Err(InstrumentError::EmptySample);
        }
        if data.iter().any(|sample| !sample.is_finite()) {
            return Err(InstrumentError::InvalidValue {
                field: "sample data",
                value: f32::NAN,
            });
        }
        let end = data.len();
        Ok(Self {
            data,
            sample_rate,
            root_key,
            loop_start: 0,
            loop_end: end,
            loop_enabled: false,
        })
    }

    /// Sample frames.
    pub fn data(&self) -> &[f32] {
        &self.data
    }

    /// Sample rate of the data.
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// MIDI key at which the sample plays at its own rate.
    pub const fn root_key(&self) -> u8 {
        self.root_key
    }

    /// First loop frame.
    pub const fn loop_start(&self) -> usize {
        self.loop_start
    }

    /// Exclusive loop end frame.
    pub const fn loop_end(&self) -> usize {
        self.loop_end
    }

    /// True when the sample loops.
    pub const fn loops(&self) -> bool {
        self.loop_enabled
    }

    /// Set a loop range in frames. The range must be at least two frames and
    /// must end inside the data. Setting it enables the loop.
    pub fn set_loop(&mut self, start: usize, end: usize) -> Result<(), InstrumentError> {
        if start >= end || end > self.data.len() || end - start < 2 {
            return Err(InstrumentError::InvalidLoop {
                start,
                end,
                len: self.data.len(),
            });
        }
        self.loop_start = start;
        self.loop_end = end;
        self.loop_enabled = true;
        Ok(())
    }

    /// Disable the loop. The stored range stays.
    pub fn clear_loop(&mut self) {
        self.loop_enabled = false;
    }
}

/// One key and velocity zone that points at a sample.
///
/// Layers with the same non-zero `group` are round-robin variants. Layers in
/// different groups stack, which models a velocity or key layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SamplerLayer {
    /// Index of the sample in the sampler.
    pub sample: usize,
    /// Lowest MIDI key.
    pub key_low: u8,
    /// Highest MIDI key.
    pub key_high: u8,
    /// Lowest velocity.
    pub vel_low: u8,
    /// Highest velocity.
    pub vel_high: u8,
    /// Round-robin group, `0..15`. Zero stacks with every other layer.
    pub group: u8,
}

impl SamplerLayer {
    /// A layer that covers every key and velocity.
    pub const fn new(sample: usize) -> Self {
        Self {
            sample,
            key_low: 0,
            key_high: 127,
            vel_low: 1,
            vel_high: 127,
            group: 0,
        }
    }

    /// True when the layer accepts a key and velocity.
    pub const fn matches(&self, key: u8, velocity: u8) -> bool {
        key >= self.key_low
            && key <= self.key_high
            && velocity >= self.vel_low
            && velocity <= self.vel_high
    }

    fn validate(&self, sample_count: usize) -> Result<(), InstrumentError> {
        if self.sample >= sample_count {
            return Err(InstrumentError::UnknownSample(self.sample));
        }
        if self.key_low > self.key_high || self.key_high > 127 {
            return Err(InstrumentError::InvalidKeyRange {
                low: self.key_low,
                high: self.key_high,
            });
        }
        if self.vel_low > self.vel_high || self.vel_high > 127 {
            return Err(InstrumentError::InvalidVelocityRange {
                low: self.vel_low,
                high: self.vel_high,
            });
        }
        if self.group as usize >= MAX_GROUPS {
            return Err(InstrumentError::InvalidGroup(self.group));
        }
        Ok(())
    }
}

struct SamplerVoice {
    sample: usize,
    note_id: u64,
    key: u8,
    position: f64,
    rate: f64,
    level: f32,
    fade: f32,
    fade_step: f32,
    release_step: f32,
    gain: f32,
    pan: i8,
    releasing: bool,
    age: u64,
}

/// A layered sample player.
pub struct Sampler {
    engine_rate: u32,
    gain: f32,
    declick_in: f32,
    declick_out: f32,
    samples: Vec<Sample>,
    layers: Vec<SamplerLayer>,
    round_robin: [u32; MAX_GROUPS],
    voices: [Option<SamplerVoice>; MAX_VOICES],
    pending: [Option<(usize, NoteEvent)>; MAX_PENDING],
    pending_len: usize,
    age: u64,
}

impl Sampler {
    /// Build a sampler for the engine sample rate.
    pub fn new(engine_rate: u32) -> Result<Self, InstrumentError> {
        if !(8_000..=384_000).contains(&engine_rate) {
            return Err(InstrumentError::InvalidSampleRate(engine_rate));
        }
        Ok(Self {
            engine_rate,
            gain: 1.0,
            declick_in: 0.002,
            declick_out: 0.02,
            samples: Vec::new(),
            layers: Vec::new(),
            round_robin: [0; MAX_GROUPS],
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

    /// Declick fade-in in seconds.
    pub const fn declick_in(&self) -> f32 {
        self.declick_in
    }

    /// Declick fade-out in seconds.
    pub const fn declick_out(&self) -> f32 {
        self.declick_out
    }

    /// Set the declick fades in seconds.
    pub fn set_declick(&mut self, fade_in: f32, fade_out: f32) -> Result<(), InstrumentError> {
        check_range("declick_in", fade_in, 0.0, 1.0)?;
        check_range("declick_out", fade_out, 0.0, 1.0)?;
        self.declick_in = fade_in;
        self.declick_out = fade_out;
        Ok(())
    }

    /// Add a sample and return its index.
    pub fn add_sample(&mut self, sample: Sample) -> Result<usize, InstrumentError> {
        if self.samples.len() >= MAX_SAMPLES {
            return Err(InstrumentError::TooManySamples(MAX_SAMPLES));
        }
        let index = self.samples.len();
        self.samples.push(sample);
        Ok(index)
    }

    /// One sample.
    pub fn sample(&self, index: usize) -> Option<&Sample> {
        self.samples.get(index)
    }

    /// One sample for editing its loop.
    pub fn sample_mut(&mut self, index: usize) -> Option<&mut Sample> {
        self.samples.get_mut(index)
    }

    /// Add a layer. The sample index must exist.
    pub fn add_layer(&mut self, layer: SamplerLayer) -> Result<(), InstrumentError> {
        if self.layers.len() >= MAX_LAYERS {
            return Err(InstrumentError::TooManyLayers(MAX_LAYERS));
        }
        layer.validate(self.samples.len())?;
        self.layers.push(layer);
        Ok(())
    }

    /// All layers.
    pub fn layers(&self) -> &[SamplerLayer] {
        &self.layers
    }

    /// Number of sounding voices.
    pub fn active_voices(&self) -> usize {
        self.voices.iter().flatten().count()
    }

    fn start_voice(&mut self, layer_index: usize, event: &NoteEvent) {
        let layer = self.layers[layer_index];
        let sample = &self.samples[layer.sample];
        let rate = sample_rate_for(
            self.engine_rate,
            sample.sample_rate,
            event.key,
            sample.root_key,
            event.pitch,
        );
        let voice = SamplerVoice {
            sample: layer.sample,
            note_id: event.note_id,
            key: event.key,
            position: 0.0,
            rate,
            level: 1.0,
            fade: if self.declick_in > 0.0 { 0.0 } else { 1.0 },
            fade_step: if self.declick_in > 0.0 {
                1.0 / (self.declick_in * self.engine_rate as f32)
            } else {
                1.0
            },
            release_step: if self.declick_out > 0.0 {
                1.0 / (self.declick_out * self.engine_rate as f32)
            } else {
                1.0
            },
            gain: f32::from(event.velocity.min(127)) / 127.0,
            pan: event.pan,
            releasing: false,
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

    fn note_on(&mut self, event: &NoteEvent) {
        let velocity = event.velocity.min(127);
        let mut selected = [0usize; MAX_LAYER_MATCH];
        let mut selected_count = 0;
        {
            let layers = &self.layers;
            for (index, layer) in layers.iter().enumerate() {
                if layer.group == 0
                    && layer.matches(event.key, velocity)
                    && selected_count < MAX_LAYER_MATCH
                {
                    selected[selected_count] = index;
                    selected_count += 1;
                }
            }
            let mut groups = [0u8; MAX_LAYER_MATCH];
            let mut group_count = 0;
            for layer in layers {
                if layer.group != 0
                    && layer.matches(event.key, velocity)
                    && !groups[..group_count].contains(&layer.group)
                    && group_count < MAX_LAYER_MATCH
                {
                    groups[group_count] = layer.group;
                    group_count += 1;
                }
            }
            for group in &groups[..group_count] {
                let total = layers
                    .iter()
                    .filter(|layer| layer.group == *group && layer.matches(event.key, velocity))
                    .count();
                if total == 0 {
                    continue;
                }
                let pick = (self.round_robin[*group as usize] as usize) % total;
                self.round_robin[*group as usize] =
                    self.round_robin[*group as usize].wrapping_add(1);
                let index = layers
                    .iter()
                    .enumerate()
                    .filter(|(_, layer)| {
                        layer.group == *group && layer.matches(event.key, velocity)
                    })
                    .nth(pick)
                    .map(|(index, _)| index);
                if let Some(index) = index {
                    if selected_count < MAX_LAYER_MATCH {
                        selected[selected_count] = index;
                        selected_count += 1;
                    }
                }
            }
        }
        for index in selected[..selected_count].iter().copied() {
            self.start_voice(index, event);
        }
    }

    fn note_off(&mut self, event: &NoteEvent) {
        for voice in self.voices.iter_mut().flatten() {
            let matches = if event.note_id != 0 {
                voice.note_id == event.note_id
            } else {
                voice.key == event.key
            };
            if matches {
                voice.releasing = true;
            }
        }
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
                let length = sample.data.len();
                let index = voice.position.floor();
                let (first, second, fraction) = if index < 0.0 || index >= length as f64 {
                    (0.0, 0.0, 0.0)
                } else {
                    let index = index as usize;
                    let next = if sample.loop_enabled && index + 1 >= sample.loop_end {
                        sample.loop_start
                    } else {
                        index + 1
                    };
                    (
                        sample.data[index],
                        sample.data.get(next).copied().unwrap_or(0.0),
                        (voice.position - index as f64) as f32,
                    )
                };
                let value = first + (second - first) * fraction;
                voice.position += voice.rate;
                if sample.loop_enabled {
                    let start = sample.loop_start as f64;
                    let end = sample.loop_end as f64;
                    let loop_length = end - start;
                    if loop_length > 0.0 && voice.position >= end {
                        voice.position = start + (voice.position - start) % loop_length;
                    }
                } else if voice.position >= length as f64 {
                    dead = true;
                }

                if !voice.releasing {
                    voice.fade = (voice.fade + voice.fade_step).min(1.0);
                }
                let level = voice.level * voice.fade;
                let output_sample = (value * level * voice.gain * gain).clamp(-1.0, 1.0);
                add_panned(output, frame, output_sample, voice.pan);
                if voice.releasing {
                    voice.level = (voice.level - voice.release_step).max(0.0);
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

impl Instrument for Sampler {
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
                    NoteEventKind::On if event.velocity > 0 => self.note_on(&event),
                    NoteEventKind::Off => self.note_off(&event),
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

    fn note(kind: NoteEventKind, key: u8, velocity: u8, note_id: u64) -> NoteEvent {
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
            note_id,
        }
    }

    fn sample() -> Sample {
        Sample::new(vec![0.1, 0.2, -0.3, 0.4], 48_000, 60).unwrap()
    }

    fn sampler() -> Sampler {
        let mut sampler = Sampler::new(48_000).unwrap();
        sampler.set_declick(0.0, 0.0).unwrap();
        let index = sampler.add_sample(sample()).unwrap();
        sampler.add_layer(SamplerLayer::new(index)).unwrap();
        sampler.set_gain(1.0).unwrap();
        sampler
    }

    #[test]
    fn root_key_plays_the_sample_at_its_own_rate() {
        let mut sampler = sampler();
        sampler.note(&note(NoteEventKind::On, 60, 127, 1), 0);
        let mut block = AudioBlock::new(1, 8).unwrap();
        sampler.render(&mut block).unwrap();
        assert_eq!(&block.channel(0)[..4], &[0.1, 0.2, -0.3, 0.4]);
        assert_eq!(&block.channel(0)[4..], &[0.0; 4]);
    }

    #[test]
    fn octave_up_doubles_the_playback_rate() {
        let mut sampler = sampler();
        sampler.note(&note(NoteEventKind::On, 72, 127, 1), 0);
        let mut block = AudioBlock::new(1, 4).unwrap();
        sampler.render(&mut block).unwrap();
        assert!((block.channel(0)[0] - 0.1).abs() < 1e-6);
        assert!((block.channel(0)[1] + 0.3).abs() < 1e-6);
        assert_eq!(block.channel(0)[2], 0.0);
    }

    #[test]
    fn loop_wraps_at_the_end() {
        let mut sampler = Sampler::new(48_000).unwrap();
        sampler.set_declick(0.0, 0.0).unwrap();
        let mut source = Sample::new(vec![0.25, -0.25, 0.5, -0.5], 48_000, 60).unwrap();
        source.set_loop(0, 4).unwrap();
        let index = sampler.add_sample(source).unwrap();
        sampler.add_layer(SamplerLayer::new(index)).unwrap();
        sampler.note(&note(NoteEventKind::On, 60, 127, 1), 0);
        let mut block = AudioBlock::new(1, 8).unwrap();
        sampler.render(&mut block).unwrap();
        assert_eq!(
            block.channel(0),
            &[0.25, -0.25, 0.5, -0.5, 0.25, -0.25, 0.5, -0.5]
        );
    }

    fn layered_sampler() -> Sampler {
        let mut sampler = Sampler::new(48_000).unwrap();
        sampler.set_declick(0.0, 0.0).unwrap();
        let low = sampler
            .add_sample(Sample::new(vec![0.1; 4], 48_000, 40).unwrap())
            .unwrap();
        let high = sampler
            .add_sample(Sample::new(vec![0.2; 4], 48_000, 80).unwrap())
            .unwrap();
        let mut low_layer = SamplerLayer::new(low);
        low_layer.key_low = 0;
        low_layer.key_high = 59;
        sampler.add_layer(low_layer).unwrap();
        let mut high_layer = SamplerLayer::new(high);
        high_layer.key_low = 60;
        high_layer.key_high = 127;
        high_layer.vel_low = 100;
        sampler.add_layer(high_layer).unwrap();
        sampler
    }

    #[test]
    fn group_zero_layers_stack() {
        let mut sampler = Sampler::new(48_000).unwrap();
        sampler.set_declick(0.0, 0.0).unwrap();
        let first = sampler
            .add_sample(Sample::new(vec![0.1; 4], 48_000, 60).unwrap())
            .unwrap();
        let second = sampler
            .add_sample(Sample::new(vec![0.2; 4], 48_000, 60).unwrap())
            .unwrap();
        sampler.add_layer(SamplerLayer::new(first)).unwrap();
        sampler.add_layer(SamplerLayer::new(second)).unwrap();
        sampler.note(&note(NoteEventKind::On, 60, 127, 1), 0);
        let mut block = AudioBlock::new(1, 1).unwrap();
        sampler.render(&mut block).unwrap();
        assert!((block.channel(0)[0] - 0.3).abs() < 1e-6);
    }

    #[test]
    fn loop_start_above_zero_wraps_inside_the_range() {
        let mut sampler = Sampler::new(48_000).unwrap();
        sampler.set_declick(0.0, 0.0).unwrap();
        let mut source = Sample::new(vec![0.0, 0.0, 1.0, -1.0], 48_000, 60).unwrap();
        source.set_loop(2, 4).unwrap();
        let index = sampler.add_sample(source).unwrap();
        sampler.add_layer(SamplerLayer::new(index)).unwrap();
        sampler.note(&note(NoteEventKind::On, 60, 127, 1), 0);
        let mut block = AudioBlock::new(1, 6).unwrap();
        sampler.render(&mut block).unwrap();
        assert_eq!(block.channel(0), &[0.0, 0.0, 1.0, -1.0, 1.0, -1.0]);
    }

    #[test]
    fn layers_use_key_and_velocity_zones() {
        let mut low = layered_sampler();
        low.note(&note(NoteEventKind::On, 50, 127, 1), 0);
        let mut block = AudioBlock::new(1, 1).unwrap();
        low.render(&mut block).unwrap();
        assert!((block.channel(0)[0] - 0.1).abs() < 1e-6);

        let mut high = layered_sampler();
        high.note(&note(NoteEventKind::On, 70, 127, 1), 0);
        let mut block = AudioBlock::new(1, 1).unwrap();
        high.render(&mut block).unwrap();
        assert!((block.channel(0)[0] - 0.2).abs() < 1e-6);

        let mut quiet = layered_sampler();
        quiet.note(&note(NoteEventKind::On, 70, 50, 1), 0);
        let mut block = AudioBlock::new(1, 1).unwrap();
        quiet.render(&mut block).unwrap();
        assert_eq!(block.channel(0)[0], 0.0);
    }

    #[test]
    fn round_robin_alternates_group_variants() {
        let mut sampler = Sampler::new(48_000).unwrap();
        sampler.set_declick(0.0, 0.0).unwrap();
        let first = sampler
            .add_sample(Sample::new(vec![0.1; 2], 48_000, 60).unwrap())
            .unwrap();
        let second = sampler
            .add_sample(Sample::new(vec![0.2; 2], 48_000, 60).unwrap())
            .unwrap();
        let mut layer = SamplerLayer::new(first);
        layer.group = 1;
        sampler.add_layer(layer).unwrap();
        layer.sample = second;
        sampler.add_layer(layer).unwrap();

        sampler.note(&note(NoteEventKind::On, 60, 127, 1), 0);
        let mut block = AudioBlock::new(1, 1).unwrap();
        sampler.render(&mut block).unwrap();
        assert!((block.channel(0)[0] - 0.1).abs() < 1e-6);

        sampler.note(&note(NoteEventKind::Off, 60, 0, 1), 0);
        let mut silence = AudioBlock::new(1, 1).unwrap();
        sampler.render(&mut silence).unwrap();

        sampler.note(&note(NoteEventKind::On, 60, 127, 2), 0);
        let mut block = AudioBlock::new(1, 1).unwrap();
        sampler.render(&mut block).unwrap();
        assert!((block.channel(0)[0] - 0.2).abs() < 1e-6);
    }

    #[test]
    fn declick_fades_in_and_releases() {
        let mut sampler = Sampler::new(48_000).unwrap();
        sampler.set_declick(0.01, 0.01).unwrap();
        let index = sampler
            .add_sample(Sample::new(vec![1.0; 1_000], 48_000, 60).unwrap())
            .unwrap();
        sampler.add_layer(SamplerLayer::new(index)).unwrap();
        sampler.note(&note(NoteEventKind::On, 60, 127, 1), 0);
        let mut block = AudioBlock::new(1, 480).unwrap();
        sampler.render(&mut block).unwrap();
        assert!(block.channel(0)[0] < 0.1);
        assert!(block.channel(0)[479] > 0.9);

        sampler.note(&note(NoteEventKind::Off, 60, 0, 1), 0);
        let mut tail = AudioBlock::new(1, 600).unwrap();
        sampler.render(&mut tail).unwrap();
        assert!(tail.channel(0)[0] > 0.0);
        assert_eq!(tail.channel(0)[599], 0.0);
        assert_eq!(sampler.active_voices(), 0);
    }

    #[test]
    fn invalid_loops_and_layers_are_rejected() {
        let mut source = sample();
        assert!(matches!(
            source.set_loop(3, 2),
            Err(InstrumentError::InvalidLoop { .. })
        ));
        assert!(matches!(
            source.set_loop(0, 99),
            Err(InstrumentError::InvalidLoop { .. })
        ));
        let mut sampler = Sampler::new(48_000).unwrap();
        assert!(matches!(
            sampler.add_layer(SamplerLayer::new(0)),
            Err(InstrumentError::UnknownSample(0))
        ));
        let index = sampler.add_sample(source).unwrap();
        let mut layer = SamplerLayer::new(index);
        layer.group = 16;
        assert!(matches!(
            sampler.add_layer(layer),
            Err(InstrumentError::InvalidGroup(16))
        ));
    }
}
