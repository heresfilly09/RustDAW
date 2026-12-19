//! DirectWave multi-layer sampler.
//!
//! The model covers the DirectWave workflow: a pool of samples, key and
//! velocity zones, stacked layers and round-robin groups, loop modes
//! (off, forward, ping-pong), coarse/fine tuning, per-layer gain and pan,
//! an ADSR amplifier envelope, a two-pole resonant low-pass filter and
//! monophonic glide for slide/portamento notes.
//!
//! All DSP state lives in fixed arrays. `note`, `render` and `reset` do not
//! allocate. Sample loading and layer editing are separate editor calls and
//! may allocate.

use std::sync::Arc;

use rustdaw_engine::{AudioBlock, EngineError, Instrument, NoteEvent, NoteEventKind};
use rustdaw_instruments::{pan_gains, Adsr, AdsrState};

use crate::StockError;

/// Maximum samples in one DirectWave instance.
pub const MAX_SAMPLES: usize = 64;
/// Maximum layers in one DirectWave instance.
pub const MAX_LAYERS: usize = 64;
/// Maximum voices that can sound at once.
pub const MAX_VOICES: usize = 32;
/// Maximum pending note events in one block.
pub const MAX_PENDING: usize = 64;
/// Round-robin groups, including group 0 (stacked layers).
pub const MAX_GROUPS: usize = 16;

/// One loaded sample: interleaved mono or stereo f32 frames.
#[derive(Clone, Debug, PartialEq)]
pub struct SampleData {
    name: String,
    sample_rate: u32,
    channels: usize,
    samples: Arc<Vec<f32>>,
}

impl SampleData {
    /// Build sample data. The buffer must hold whole frames of finite values
    /// and the channel count must be one or two.
    pub fn new(
        name: impl Into<String>,
        sample_rate: u32,
        channels: usize,
        samples: Vec<f32>,
    ) -> Result<Self, StockError> {
        if !(8_000..=384_000).contains(&sample_rate) {
            return Err(StockError::InvalidSampleRate(sample_rate));
        }
        if !(1..=2).contains(&channels) {
            return Err(StockError::InvalidValue {
                field: "channels",
                value: channels as f32,
            });
        }
        if samples.is_empty() {
            return Err(StockError::Empty);
        }
        if !samples.len().is_multiple_of(channels) {
            return Err(StockError::InvalidValue {
                field: "sample frame count",
                value: samples.len() as f32,
            });
        }
        if samples.iter().any(|sample| !sample.is_finite()) {
            return Err(StockError::InvalidValue {
                field: "sample data",
                value: f32::NAN,
            });
        }
        Ok(Self {
            name: name.into(),
            sample_rate,
            channels,
            samples: Arc::new(samples),
        })
    }

    /// Sample name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Sample rate of the data in Hz.
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Channel count, one or two.
    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// Number of frames.
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels
    }

    /// Interleaved sample data.
    pub fn data(&self) -> &[f32] {
        &self.samples
    }

    /// Duration in seconds.
    pub fn duration_seconds(&self) -> f32 {
        self.frames() as f32 / self.sample_rate as f32
    }

    /// One sample value, clamped to the last channel.
    pub fn value(&self, frame: usize, channel: usize) -> f32 {
        if frame >= self.frames() {
            return 0.0;
        }
        let channel = channel.min(self.channels - 1);
        self.samples[frame * self.channels + channel]
    }
}

/// How a layer loops its sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoopMode {
    /// Play once and stop at the end.
    #[default]
    Off,
    /// Jump from the loop end back to the loop start.
    Forward,
    /// Reflect between the loop start and the last loop frame.
    PingPong,
}

/// Resonant low-pass filter settings for one layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilterSettings {
    /// True when the filter is in the signal path.
    pub enabled: bool,
    /// Cutoff in Hz, `20..=20000`.
    pub cutoff_hz: f32,
    /// Resonance, `0.0..=0.95`.
    pub resonance: f32,
}

impl Default for FilterSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            cutoff_hz: 12_000.0,
            resonance: 0.0,
        }
    }
}

/// One key and velocity zone that points at a sample.
///
/// Layers with `group == 0` always stack. Layers in the same non-zero group
/// are round-robin variants: each matching note-on picks the next one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerZone {
    /// Index of the sample in the sampler.
    pub sample: usize,
    /// Lowest MIDI key.
    pub key_low: u8,
    /// Highest MIDI key.
    pub key_high: u8,
    /// Lowest velocity, `1..=127`.
    pub vel_low: u8,
    /// Highest velocity, `1..=127`.
    pub vel_high: u8,
    /// MIDI key at which the sample plays at its recorded pitch.
    pub root_key: u8,
    /// Coarse tune in semitones, `-24..=24`.
    pub coarse_tune: i8,
    /// Fine tune in cents, `-100..=100`.
    pub fine_tune: f32,
    /// Linear layer gain, `0.0..=2.0`.
    pub gain: f32,
    /// Pan, `-64..=64`.
    pub pan: i8,
    /// Round-robin group, `0..15`. Zero stacks with every other layer.
    pub group: u8,
    /// Loop mode.
    pub loop_mode: LoopMode,
    /// First loop frame.
    pub loop_start: usize,
    /// Exclusive loop end frame.
    pub loop_end: usize,
    /// Amplifier envelope.
    pub envelope: Adsr,
    /// Low-pass filter.
    pub filter: FilterSettings,
}

impl LayerZone {
    /// A layer with a key and velocity range and unity settings.
    pub fn new(sample: usize, key_low: u8, key_high: u8, vel_low: u8, vel_high: u8) -> Self {
        Self {
            sample,
            key_low,
            key_high,
            vel_low,
            vel_high,
            root_key: 60,
            coarse_tune: 0,
            fine_tune: 0.0,
            gain: 1.0,
            pan: 0,
            group: 0,
            loop_mode: LoopMode::Off,
            loop_start: 0,
            loop_end: 0,
            envelope: Adsr::default(),
            filter: FilterSettings::default(),
        }
    }

    /// A layer that covers every key and velocity.
    pub fn full(sample: usize) -> Self {
        Self::new(sample, 0, 127, 1, 127)
    }

    /// True when the layer accepts a key and velocity.
    pub const fn matches(&self, key: u8, velocity: u8) -> bool {
        key >= self.key_low
            && key <= self.key_high
            && velocity >= self.vel_low
            && velocity <= self.vel_high
    }

    fn validate(&self, samples: &[SampleData]) -> Result<(), StockError> {
        let Some(sample) = samples.get(self.sample) else {
            return Err(StockError::InvalidIndex(self.sample));
        };
        if self.key_low > self.key_high {
            return Err(StockError::InvalidValue {
                field: "key range",
                value: f32::from(self.key_high),
            });
        }
        if self.vel_low == 0 || self.vel_low > self.vel_high {
            return Err(StockError::InvalidValue {
                field: "velocity range",
                value: f32::from(self.vel_low),
            });
        }
        if self.group as usize >= MAX_GROUPS {
            return Err(StockError::InvalidValue {
                field: "round-robin group",
                value: f32::from(self.group),
            });
        }
        if !(-24..=24).contains(&self.coarse_tune) {
            return Err(StockError::InvalidValue {
                field: "coarse tune",
                value: f32::from(self.coarse_tune),
            });
        }
        check_range("fine tune", self.fine_tune, -100.0, 100.0)?;
        check_range("layer gain", self.gain, 0.0, 2.0)?;
        if !(-64..=64).contains(&self.pan) {
            return Err(StockError::InvalidValue {
                field: "layer pan",
                value: f32::from(self.pan),
            });
        }
        check_range("envelope attack", self.envelope.attack, 0.0, 60.0)?;
        check_range("envelope decay", self.envelope.decay, 0.0, 60.0)?;
        check_range("envelope sustain", self.envelope.sustain, 0.0, 1.0)?;
        check_range("envelope release", self.envelope.release, 0.0, 60.0)?;
        check_range("filter cutoff", self.filter.cutoff_hz, 20.0, 20_000.0)?;
        check_range("filter resonance", self.filter.resonance, 0.0, 0.95)?;
        if self.loop_mode != LoopMode::Off {
            let frames = sample.frames();
            if self.loop_start >= self.loop_end
                || self.loop_end > frames
                || self.loop_end - self.loop_start < 2
            {
                return Err(StockError::InvalidValue {
                    field: "loop range",
                    value: self.loop_end as f32,
                });
            }
        }
        Ok(())
    }
}

fn check_range(field: &'static str, value: f32, low: f32, high: f32) -> Result<(), StockError> {
    if !value.is_finite() || !(low..=high).contains(&value) {
        return Err(StockError::InvalidValue { field, value });
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
struct Svf {
    ic1: f32,
    ic2: f32,
}

impl Svf {
    fn process(&mut self, input: f32, g: f32, k: f32) -> f32 {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = input - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        v2
    }
}

struct DwVoice {
    layer: usize,
    note_id: u64,
    key: u8,
    position: f64,
    rate: f64,
    target_rate: f64,
    glide_step: f64,
    direction: f64,
    adsr: AdsrState,
    releasing: bool,
    gain: f32,
    pan: i8,
    age: u64,
    filter_l: Svf,
    filter_r: Svf,
}

/// Multi-layer sampler with key/velocity zones and round-robin groups.
pub struct DirectWave {
    engine_rate: u32,
    gain: f32,
    glide_seconds: f32,
    samples: Vec<SampleData>,
    layers: Vec<LayerZone>,
    round_robin: [u32; MAX_GROUPS],
    voices: [Option<DwVoice>; MAX_VOICES],
    pending: [Option<(usize, NoteEvent)>; MAX_PENDING],
    pending_len: usize,
    age: u64,
}

impl DirectWave {
    /// Build an empty DirectWave for the engine sample rate.
    pub fn new(sample_rate: u32) -> Result<Self, StockError> {
        crate::check_rate(sample_rate)?;
        Ok(Self {
            engine_rate: sample_rate,
            gain: 1.0,
            glide_seconds: 0.0,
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
    pub fn set_gain(&mut self, gain: f32) -> Result<(), StockError> {
        check_range("gain", gain, 0.0, 1.0)?;
        self.gain = gain;
        Ok(())
    }

    /// Glide time in seconds, `0.0..=2.0`. Zero disables glide.
    pub const fn glide_seconds(&self) -> f32 {
        self.glide_seconds
    }

    /// Set the glide time in seconds, `0.0..=2.0`.
    pub fn set_glide(&mut self, seconds: f32) -> Result<(), StockError> {
        check_range("glide", seconds, 0.0, 2.0)?;
        self.glide_seconds = seconds;
        Ok(())
    }

    /// Add a sample and return its index.
    pub fn add_sample(&mut self, sample: SampleData) -> Result<usize, StockError> {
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

    /// One loaded sample.
    pub fn sample(&self, index: usize) -> Option<&SampleData> {
        self.samples.get(index)
    }

    /// Number of loaded samples.
    pub fn sample_count(&self) -> usize {
        self.samples.len()
    }

    /// Add a layer. The zone and its sample index are validated first.
    pub fn add_layer(&mut self, layer: LayerZone) -> Result<(), StockError> {
        if self.layers.len() >= MAX_LAYERS {
            return Err(StockError::TooLong {
                len: self.layers.len() + 1,
                limit: MAX_LAYERS,
            });
        }
        layer.validate(&self.samples)?;
        self.layers.push(layer);
        Ok(())
    }

    /// Remove one layer. Removing a layer clears sounding voices, so the
    /// voice list never points at a moved zone.
    pub fn remove_layer(&mut self, index: usize) -> Result<LayerZone, StockError> {
        if index >= self.layers.len() {
            return Err(StockError::InvalidIndex(index));
        }
        self.voices = [const { None }; MAX_VOICES];
        self.pending = [None; MAX_PENDING];
        self.pending_len = 0;
        Ok(self.layers.remove(index))
    }

    /// All layers in trigger order.
    pub fn layers(&self) -> &[LayerZone] {
        &self.layers
    }

    /// Number of layers.
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Change the loop of one layer. `Off` keeps the stored bounds.
    pub fn set_loop(
        &mut self,
        layer: usize,
        mode: LoopMode,
        start: usize,
        end: usize,
    ) -> Result<(), StockError> {
        let Some(zone) = self.layers.get(layer).copied() else {
            return Err(StockError::InvalidIndex(layer));
        };
        let frames = self.samples[zone.sample].frames();
        if mode != LoopMode::Off && (start >= end || end > frames || end - start < 2) {
            return Err(StockError::InvalidValue {
                field: "loop range",
                value: end as f32,
            });
        }
        let zone = &mut self.layers[layer];
        zone.loop_mode = mode;
        if mode != LoopMode::Off {
            zone.loop_start = start;
            zone.loop_end = end;
        }
        Ok(())
    }

    /// Number of sounding voices.
    pub fn active_voices(&self) -> usize {
        self.voices.iter().flatten().count()
    }

    fn rate_for(engine_rate: u32, sample: &SampleData, zone: &LayerZone, event: &NoteEvent) -> f64 {
        let semitones = f64::from(event.key) - f64::from(zone.root_key)
            + f64::from(zone.coarse_tune)
            + (f64::from(zone.fine_tune) + f64::from(event.pitch)) / 100.0;
        let rate =
            f64::from(sample.sample_rate) / f64::from(engine_rate) * 2.0_f64.powf(semitones / 12.0);
        rate.clamp(0.001, 32.0)
    }

    fn start_voice(&mut self, layer_index: usize, event: &NoteEvent) {
        let zone = self.layers[layer_index];
        let sample = &self.samples[zone.sample];
        let rate = Self::rate_for(self.engine_rate, sample, &zone, event);
        let position = if zone.loop_mode == LoopMode::Off {
            0.0
        } else {
            zone.loop_start as f64
        };
        let mut adsr = AdsrState::new();
        adsr.trigger();
        let age = self.age;
        self.age = self.age.wrapping_add(1);
        let voice = DwVoice {
            layer: layer_index,
            note_id: event.note_id,
            key: event.key,
            position,
            rate,
            target_rate: rate,
            glide_step: 0.0,
            direction: 1.0,
            adsr,
            releasing: false,
            gain: zone.gain * f32::from(event.velocity.min(127)) / 127.0,
            pan: zone.pan,
            age,
            filter_l: Svf::default(),
            filter_r: Svf::default(),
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

    /// Retune the newest sounding voice instead of starting a new one.
    fn glide_to(&mut self, event: &NoteEvent) -> bool {
        let Some(index) = self
            .voices
            .iter()
            .enumerate()
            .filter_map(|(index, voice)| {
                voice
                    .as_ref()
                    .filter(|voice| !voice.releasing)
                    .map(|voice| (index, voice.age))
            })
            .max_by_key(|(_, age)| *age)
            .map(|(index, _)| index)
        else {
            return false;
        };
        let Some(voice) = self.voices[index].as_mut() else {
            return false;
        };
        let zone = self.layers[voice.layer];
        let sample = &self.samples[zone.sample];
        let target = Self::rate_for(self.engine_rate, sample, &zone, event);
        voice.key = event.key;
        voice.note_id = event.note_id;
        voice.gain = zone.gain * f32::from(event.velocity.min(127)) / 127.0;
        voice.target_rate = target;
        if self.glide_seconds <= 0.0 {
            voice.rate = target;
            voice.glide_step = 0.0;
        } else {
            voice.glide_step = (target - voice.rate)
                / (f64::from(self.glide_seconds) * f64::from(self.engine_rate));
        }
        true
    }

    fn note_on(&mut self, event: &NoteEvent) {
        if event.key > 127 || event.velocity == 0 {
            return;
        }
        if (event.slide || event.porta) && self.glide_to(event) {
            return;
        }
        let mut chosen = [usize::MAX; MAX_LAYERS];
        let mut chosen_len = 0_usize;
        for (index, zone) in self.layers.iter().enumerate() {
            if zone.group == 0 && zone.matches(event.key, event.velocity) && chosen_len < MAX_LAYERS
            {
                chosen[chosen_len] = index;
                chosen_len += 1;
            }
        }
        for group in 1..MAX_GROUPS {
            let matching = self
                .layers
                .iter()
                .filter(|zone| zone.group == group as u8 && zone.matches(event.key, event.velocity))
                .count();
            if matching == 0 {
                continue;
            }
            let pick = self.round_robin[group] as usize % matching;
            self.round_robin[group] = self.round_robin[group].wrapping_add(1);
            let mut seen = 0_usize;
            for (index, zone) in self.layers.iter().enumerate() {
                if zone.group == group as u8 && zone.matches(event.key, event.velocity) {
                    if seen == pick {
                        if chosen_len < MAX_LAYERS {
                            chosen[chosen_len] = index;
                            chosen_len += 1;
                        }
                        break;
                    }
                    seen += 1;
                }
            }
        }
        for &layer_index in &chosen[..chosen_len] {
            self.start_voice(layer_index, event);
        }
    }

    fn note_off(&mut self, event: &NoteEvent) {
        let rate = self.engine_rate as f32;
        for voice in self.voices.iter_mut().flatten() {
            let matches = if event.note_id != 0 {
                voice.note_id == event.note_id
            } else {
                voice.key == event.key
            };
            if matches && !voice.releasing {
                let zone = self.layers[voice.layer];
                voice.releasing = true;
                voice.adsr.release(&zone.envelope, rate);
            }
        }
    }

    fn apply_event(&mut self, event: &NoteEvent) {
        match event.kind {
            NoteEventKind::On => self.note_on(event),
            NoteEventKind::Off => self.note_off(event),
        }
    }

    fn render_frame(&mut self, output: &mut AudioBlock, frame: usize) {
        let out_channels = output.channels();
        let engine_rate = self.engine_rate as f32;
        let global_gain = self.gain;
        let Self {
            samples,
            layers,
            voices,
            ..
        } = self;
        for slot in voices.iter_mut() {
            let Some(voice) = slot.as_mut() else {
                continue;
            };
            let zone = &layers[voice.layer];
            let sample = &samples[zone.sample];
            let frames = sample.frames();
            if voice.glide_step != 0.0 {
                let remaining = voice.target_rate - voice.rate;
                if remaining.abs() <= voice.glide_step.abs() {
                    voice.rate = voice.target_rate;
                    voice.glide_step = 0.0;
                } else {
                    voice.rate += voice.glide_step;
                }
            }
            let looped = zone.loop_mode != LoopMode::Off;
            let last_frame = if looped {
                zone.loop_end - 1
            } else {
                frames.saturating_sub(1)
            };
            let position = voice.position.max(0.0);
            let base = (position.floor() as usize).min(last_frame);
            let next = (base + 1).min(last_frame);
            let fraction = (position - base as f64) as f32;
            let mut left;
            let mut right;
            if sample.channels() == 1 {
                let a = sample.value(base, 0);
                let b = sample.value(next, 0);
                let value = a + (b - a) * fraction;
                left = value;
                right = value;
            } else {
                let l0 = sample.value(base, 0);
                let l1 = sample.value(next, 0);
                let r0 = sample.value(base, 1);
                let r1 = sample.value(next, 1);
                left = l0 + (l1 - l0) * fraction;
                right = r0 + (r1 - r0) * fraction;
            }
            if zone.filter.enabled {
                let cutoff = zone.filter.cutoff_hz.min(engine_rate * 0.45).max(20.0);
                let g = (core::f32::consts::PI * cutoff / engine_rate).tan();
                let k = (2.0 - 1.9 * zone.filter.resonance).max(0.1);
                left = voice.filter_l.process(left, g, k);
                right = voice.filter_r.process(right, g, k);
            }
            let level = voice.adsr.next(&zone.envelope, engine_rate);
            if voice.releasing && !voice.adsr.is_active() {
                *slot = None;
                continue;
            }
            let mut dead = false;
            match zone.loop_mode {
                LoopMode::Off => {
                    voice.position += voice.rate;
                    if voice.position >= frames as f64 {
                        dead = true;
                    }
                }
                LoopMode::Forward => {
                    voice.position += voice.rate;
                    let first = zone.loop_start as f64;
                    let len = (zone.loop_end - zone.loop_start).max(1) as f64;
                    let wrapped = (voice.position - first).rem_euclid(len);
                    voice.position = first + wrapped;
                }
                LoopMode::PingPong => {
                    let first = zone.loop_start as f64;
                    let last = (zone.loop_end - 1) as f64;
                    voice.position += voice.rate * voice.direction;
                    if voice.position >= last {
                        voice.position = (2.0 * last - voice.position).clamp(first, last);
                        voice.direction = -1.0;
                    } else if voice.position <= first {
                        voice.position = (2.0 * first - voice.position).clamp(first, last);
                        voice.direction = 1.0;
                    }
                }
            }
            let amplitude = level * voice.gain * global_gain;
            if amplitude != 0.0 {
                let (pan_l, pan_r) = pan_gains(voice.pan);
                if out_channels == 1 {
                    output.channel_mut(0)[frame] += (left + right) * 0.5 * amplitude;
                } else {
                    output.channel_mut(0)[frame] += left * pan_l * amplitude;
                    output.channel_mut(1)[frame] += right * pan_r * amplitude;
                    for channel in 2..out_channels {
                        output.channel_mut(channel)[frame] += right * pan_r * amplitude;
                    }
                }
            }
            if dead {
                *slot = None;
            }
        }
    }
}

impl Instrument for DirectWave {
    fn reset(&mut self) {
        self.voices = [const { None }; MAX_VOICES];
        self.pending = [None; MAX_PENDING];
        self.pending_len = 0;
        self.round_robin = [0; MAX_GROUPS];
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

    fn flat_envelope() -> Adsr {
        Adsr {
            attack: 0.0,
            decay: 0.0,
            sustain: 1.0,
            release: 0.01,
        }
    }

    fn zone(sample: usize) -> LayerZone {
        let mut zone = LayerZone::full(sample);
        zone.envelope = flat_envelope();
        zone
    }

    fn constant(rate: u32, duration_frames: usize, value: f32) -> SampleData {
        SampleData::new("const", rate, 1, vec![value; duration_frames]).unwrap()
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
    fn sample_data_rejects_invalid_input() {
        assert!(matches!(
            SampleData::new("empty", 48_000, 1, Vec::new()),
            Err(StockError::Empty)
        ));
        assert!(matches!(
            SampleData::new("rate", 100, 1, vec![0.0; 4]),
            Err(StockError::InvalidSampleRate(100))
        ));
        assert!(SampleData::new("channels", 48_000, 0, vec![0.0; 4]).is_err());
        assert!(SampleData::new("channels", 48_000, 3, vec![0.0; 6]).is_err());
        assert!(SampleData::new("odd", 48_000, 2, vec![0.0; 5]).is_err());
        assert!(SampleData::new("nan", 48_000, 1, vec![0.0, f32::NAN]).is_err());
        let sample = SampleData::new("ok", 48_000, 2, vec![0.5, 0.25, 0.1, 0.2]).unwrap();
        assert_eq!(sample.frames(), 2);
        assert_eq!(sample.channels(), 2);
        assert!((sample.value(1, 1) - 0.2).abs() < 1e-6);
        assert_eq!(sample.value(9, 0), 0.0);
    }

    #[test]
    fn empty_instrument_stays_silent_and_reset_clears_voices() {
        let mut dw = DirectWave::new(48_000).unwrap();
        dw.note(&note(NoteEventKind::On, 60, 127), 0);
        let mut block = AudioBlock::new(2, 32).unwrap();
        dw.render(&mut block).unwrap();
        assert_eq!(peak(&block), 0.0);

        let sample = dw.add_sample(constant(48_000, 4_800, 0.5)).unwrap();
        dw.add_layer(zone(sample)).unwrap();
        dw.note(&note(NoteEventKind::On, 60, 127), 0);
        block.clear();
        dw.render(&mut block).unwrap();
        assert!(peak(&block) > 0.1);
        assert_eq!(dw.active_voices(), 1);
        dw.reset();
        assert_eq!(dw.active_voices(), 0);
        block.clear();
        dw.render(&mut block).unwrap();
        assert_eq!(peak(&block), 0.0);

        assert!(DirectWave::new(100).is_err());
    }

    #[test]
    fn stacked_layers_sum_and_round_robin_cycles() {
        let mut dw = DirectWave::new(48_000).unwrap();
        let a = dw.add_sample(constant(48_000, 4_800, 0.2)).unwrap();
        let b = dw.add_sample(constant(48_000, 4_800, 0.1)).unwrap();
        let mut loud = zone(a);
        loud.gain = 1.0;
        dw.add_layer(loud).unwrap();
        dw.add_layer(zone(b)).unwrap();
        dw.note(&note(NoteEventKind::On, 60, 127), 0);
        let mut one = AudioBlock::new(1, 1).unwrap();
        dw.render(&mut one).unwrap();
        assert!((one.channel(0)[0] - 0.3).abs() < 1e-4);

        let mut rr = DirectWave::new(48_000).unwrap();
        let a = rr.add_sample(constant(48_000, 4_800, 0.2)).unwrap();
        let b = rr.add_sample(constant(48_000, 4_800, 0.1)).unwrap();
        let mut first = zone(a);
        first.group = 1;
        let mut second = zone(b);
        second.group = 1;
        rr.add_layer(first).unwrap();
        rr.add_layer(second).unwrap();
        let mut on = note(NoteEventKind::On, 60, 127);
        on.note_id = 1;
        rr.note(&on, 0);
        one.clear();
        rr.render(&mut one).unwrap();
        assert!((one.channel(0)[0] - 0.2).abs() < 1e-4);
        on.note_id = 2;
        rr.note(&on, 0);
        one.clear();
        rr.render(&mut one).unwrap();
        assert!(
            (one.channel(0)[0] - 0.3).abs() < 1e-4,
            "the second round-robin layer did not play"
        );
    }

    #[test]
    fn key_and_velocity_zones_select_layers() {
        let mut dw = DirectWave::new(48_000).unwrap();
        let sample = dw.add_sample(constant(48_000, 4_800, 0.4)).unwrap();
        let mut narrow = zone(sample);
        narrow.key_low = 60;
        narrow.key_high = 60;
        narrow.vel_low = 100;
        narrow.vel_high = 127;
        dw.add_layer(narrow).unwrap();
        let mut block = AudioBlock::new(1, 8).unwrap();

        dw.note(&note(NoteEventKind::On, 62, 127), 0);
        dw.render(&mut block).unwrap();
        assert_eq!(peak(&block), 0.0, "a layer outside its key range played");

        dw.note(&note(NoteEventKind::On, 60, 80), 0);
        block.clear();
        dw.render(&mut block).unwrap();
        assert_eq!(
            peak(&block),
            0.0,
            "a layer outside its velocity range played"
        );

        dw.note(&note(NoteEventKind::On, 60, 110), 0);
        block.clear();
        dw.render(&mut block).unwrap();
        assert!((peak(&block) - 0.4 * 110.0 / 127.0).abs() < 1e-3);
    }

    #[test]
    fn forward_and_pingpong_loops_wrap() {
        let ramp = SampleData::new("ramp", 48_000, 1, vec![0.1, 0.2, 0.3, 0.4]).unwrap();

        let mut forward = DirectWave::new(48_000).unwrap();
        let sample = forward.add_sample(ramp.clone()).unwrap();
        let mut layer = zone(sample);
        layer.loop_mode = LoopMode::Forward;
        layer.loop_start = 1;
        layer.loop_end = 3;
        forward.add_layer(layer).unwrap();
        forward.note(&note(NoteEventKind::On, 60, 127), 0);
        let mut block = AudioBlock::new(1, 6).unwrap();
        forward.render(&mut block).unwrap();
        let expected = [0.2, 0.3, 0.2, 0.3, 0.2, 0.3];
        for (heard, want) in block.channel(0).iter().zip(expected) {
            assert!(
                (heard - want).abs() < 1e-4,
                "forward loop: {heard} != {want}"
            );
        }

        let mut pingpong = DirectWave::new(48_000).unwrap();
        let sample = pingpong.add_sample(ramp).unwrap();
        let mut layer = zone(sample);
        layer.loop_mode = LoopMode::PingPong;
        layer.loop_start = 1;
        layer.loop_end = 4;
        pingpong.add_layer(layer).unwrap();
        pingpong.note(&note(NoteEventKind::On, 60, 127), 0);
        let mut block = AudioBlock::new(1, 7).unwrap();
        pingpong.render(&mut block).unwrap();
        let expected = [0.2, 0.3, 0.4, 0.3, 0.2, 0.3, 0.4];
        for (heard, want) in block.channel(0).iter().zip(expected) {
            assert!(
                (heard - want).abs() < 1e-4,
                "ping-pong loop: {heard} != {want}"
            );
        }
    }

    #[test]
    fn invalid_loop_and_layer_edits_are_rejected() {
        let mut dw = DirectWave::new(48_000).unwrap();
        let sample = dw.add_sample(constant(48_000, 16, 0.5)).unwrap();
        let mut layer = zone(sample);
        layer.loop_mode = LoopMode::Forward;
        layer.loop_start = 10;
        layer.loop_end = 20;
        assert!(matches!(
            dw.add_layer(layer),
            Err(StockError::InvalidValue {
                field: "loop range",
                ..
            })
        ));
        dw.add_layer(zone(sample)).unwrap();
        assert!(dw.set_loop(0, LoopMode::Forward, 12, 12).is_err());
        assert!(dw.set_loop(0, LoopMode::Forward, 0, 99).is_err());
        assert!(dw.set_loop(0, LoopMode::Forward, 4, 12).is_ok());

        let mut bad = zone(sample);
        bad.group = MAX_GROUPS as u8;
        assert!(dw.add_layer(bad).is_err());
        let mut bad = zone(sample);
        bad.gain = 9.0;
        assert!(dw.add_layer(bad).is_err());
        let mut bad = zone(sample);
        bad.coarse_tune = 30;
        assert!(dw.add_layer(bad).is_err());
        let mut bad = zone(sample);
        bad.pan = 100;
        assert!(dw.add_layer(bad).is_err());
        let mut bad = zone(9);
        bad.envelope = flat_envelope();
        assert!(dw.add_layer(bad).is_err());
        assert!(dw.remove_layer(5).is_err());
        assert_eq!(dw.layer_count(), 1);
        assert_eq!(dw.remove_layer(0).unwrap().sample, sample);
    }

    #[test]
    fn note_off_releases_and_ends_the_voice() {
        let mut dw = DirectWave::new(48_000).unwrap();
        let sample = dw.add_sample(constant(48_000, 48_000, 0.5)).unwrap();
        let mut layer = zone(sample);
        layer.envelope = Adsr {
            attack: 0.0,
            decay: 0.0,
            sustain: 1.0,
            release: 0.01,
        };
        dw.add_layer(layer).unwrap();
        let mut on = note(NoteEventKind::On, 60, 127);
        on.note_id = 7;
        let mut off = note(NoteEventKind::Off, 60, 0);
        off.note_id = 7;
        let mut block = AudioBlock::new(1, 10).unwrap();
        dw.note(&on, 0);
        dw.render(&mut block).unwrap();
        assert!(peak(&block) > 0.4);
        assert_eq!(dw.active_voices(), 1);
        let mut tail = AudioBlock::new(1, 1_000).unwrap();
        dw.note(&off, 0);
        dw.render(&mut tail).unwrap();
        assert_eq!(dw.active_voices(), 0, "release did not end the voice");
        let mut after = AudioBlock::new(1, 16).unwrap();
        dw.render(&mut after).unwrap();
        assert_eq!(peak(&after), 0.0);
    }

    #[test]
    fn glide_retunes_a_ringing_voice() {
        let mut dw = DirectWave::new(48_000).unwrap();
        let sample = dw.add_sample(constant(48_000, 48_000, 0.4)).unwrap();
        dw.add_layer(zone(sample)).unwrap();
        dw.set_glide(0.05).unwrap();
        dw.note(&note(NoteEventKind::On, 60, 127), 0);
        let mut block = AudioBlock::new(1, 4).unwrap();
        dw.render(&mut block).unwrap();
        assert_eq!(dw.active_voices(), 1);
        let before = dw.voices.iter().flatten().next().unwrap().rate;
        let mut slide = note(NoteEventKind::On, 72, 127);
        slide.slide = true;
        dw.note(&slide, 0);
        block.clear();
        dw.render(&mut block).unwrap();
        assert_eq!(dw.active_voices(), 1, "a slide started a second voice");
        let voice = dw.voices.iter().flatten().next().unwrap();
        assert!(voice.target_rate > before * 1.9);
        let mid = voice.rate;
        for _ in 0..20 {
            block.clear();
            dw.render(&mut block).unwrap();
        }
        let voice = dw.voices.iter().flatten().next().unwrap();
        assert!(voice.rate > mid, "glide did not move the rate");
        assert!(dw.set_glide(-1.0).is_err());
    }

    #[test]
    fn stereo_pan_and_filter_shape_the_output() {
        let stereo = SampleData::new("stereo", 48_000, 2, [0.5_f32, 0.25].repeat(4_800)).unwrap();
        let mut dw = DirectWave::new(48_000).unwrap();
        let sample = dw.add_sample(stereo).unwrap();
        let mut layer = zone(sample);
        layer.pan = -64;
        dw.add_layer(layer).unwrap();
        dw.note(&note(NoteEventKind::On, 60, 127), 0);
        let mut block = AudioBlock::new(2, 2).unwrap();
        dw.render(&mut block).unwrap();
        assert!((block.channel(0)[0] - 0.5).abs() < 1e-4);
        assert!(block.channel(1)[0].abs() < 1e-4);

        let buzz = SampleData::new(
            "buzz",
            48_000,
            1,
            (0..4_800)
                .map(|i| if i % 2 == 0 { 0.8 } else { -0.8 })
                .collect(),
        )
        .unwrap();
        let mut plain = DirectWave::new(48_000).unwrap();
        let sample = plain.add_sample(buzz.clone()).unwrap();
        plain.add_layer(zone(sample)).unwrap();
        plain.note(&note(NoteEventKind::On, 60, 127), 0);
        let mut dry = AudioBlock::new(1, 2_000).unwrap();
        plain.render(&mut dry).unwrap();
        let dry_peak = dry.channel(0)[1_000..]
            .iter()
            .fold(0.0_f32, |m, s| m.max(s.abs()));

        let mut filtered = DirectWave::new(48_000).unwrap();
        let sample = filtered.add_sample(buzz).unwrap();
        let mut layer = zone(sample);
        layer.filter.enabled = true;
        layer.filter.cutoff_hz = 100.0;
        layer.filter.resonance = 0.2;
        filtered.add_layer(layer).unwrap();
        filtered.note(&note(NoteEventKind::On, 60, 127), 0);
        let mut wet = AudioBlock::new(1, 2_000).unwrap();
        filtered.render(&mut wet).unwrap();
        let wet_peak = wet.channel(0)[1_000..]
            .iter()
            .fold(0.0_f32, |m, s| m.max(s.abs()));
        assert!(
            wet_peak < dry_peak * 0.25,
            "filter did not cut the high tone: {wet_peak} vs {dry_peak}"
        );

        let mut rejected = DirectWave::new(48_000).unwrap();
        rejected.add_sample(constant(48_000, 16, 0.5)).unwrap();
        let mut quiet = zone(0);
        quiet.filter.cutoff_hz = 10.0;
        assert!(rejected.add_layer(quiet).is_err());
        let mut resonant = zone(0);
        resonant.filter.resonance = 2.0;
        assert!(rejected.add_layer(resonant).is_err());
    }
}
