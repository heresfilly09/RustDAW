//! Slicex beat slicer.
//!
//! The model loads one sample, detects transient onsets from short-time
//! energy, turns the sample into slices and maps each slice to a MIDI key
//! starting at the root key (C5 by default). Slices can be created by
//! transient detection, divided into equal beat slices, added and removed
//! manually, and edited for gain, tune and reverse. A per-instrument time
//! stretch ratio plays slices slower or faster through resampling.
//!
//! `note`, `render` and `reset` do not allocate. Slicing and editing are
//! editor calls.

use std::sync::Arc;

use rustdaw_engine::{AudioBlock, EngineError, Instrument, NoteEvent, NoteEventKind};
use rustdaw_instruments::{pan_gains, sample_rate_for, Adsr, AdsrState};

use crate::StockError;

/// Maximum slices in one instance.
pub const MAX_SLICES: usize = 128;
/// Default first slice key, C5.
pub const DEFAULT_ROOT_KEY: u8 = 60;
/// Lowest time-stretch ratio.
pub const MIN_STRETCH: f32 = 0.25;
/// Highest time-stretch ratio.
pub const MAX_STRETCH: f32 = 4.0;
/// Maximum voices that can sound at once.
pub const MAX_VOICES: usize = 32;
/// Maximum pending note events in one block.
pub const MAX_PENDING: usize = 64;
/// Default declick fade in seconds.
pub const DEFAULT_DECLICK: f32 = 0.001;

/// One loaded sample: interleaved mono or stereo f32 frames.
#[derive(Clone, Debug, PartialEq)]
pub struct SliceSample {
    name: String,
    sample_rate: u32,
    channels: usize,
    samples: Arc<Vec<f32>>,
}

impl SliceSample {
    /// Build slice sample data. The buffer must hold whole frames of finite
    /// values and have one or two channels.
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

    /// Sample rate in Hz.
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

/// One slice of the loaded sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slice {
    /// First frame in the source sample.
    pub start: usize,
    /// Exclusive last frame in the source sample.
    pub end: usize,
    /// MIDI key that triggers the slice.
    pub root_key: u8,
    /// Linear slice gain.
    pub gain: f32,
    /// Tune in cents.
    pub tune_cents: f32,
    /// Play from the end to the start.
    pub reverse: bool,
}

impl Slice {
    /// Build a slice. The range must hold at least two frames.
    pub fn new(start: usize, end: usize, root_key: u8) -> Result<Self, StockError> {
        if end <= start || end - start < 2 {
            return Err(StockError::InvalidValue {
                field: "slice range",
                value: end as f32,
            });
        }
        Ok(Self {
            start,
            end,
            root_key,
            gain: 1.0,
            tune_cents: 0.0,
            reverse: false,
        })
    }

    /// Length in frames.
    pub const fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// True when the slice holds no frames.
    pub const fn is_empty(&self) -> bool {
        self.end <= self.start
    }
}

struct SliceVoice {
    note_id: u64,
    key: u8,
    position: f64,
    rate: f64,
    direction: f64,
    start: usize,
    end: usize,
    adsr: AdsrState,
    envelope: Adsr,
    releasing: bool,
    gain: f32,
    pan: i8,
    age: u64,
}

/// Beat slicer with transient detection, beat slicing and key mapping.
pub struct Slicex {
    engine_rate: u32,
    gain: f32,
    sample: Option<SliceSample>,
    slices: Vec<Slice>,
    root_key: u8,
    sensitivity: f32,
    time_stretch: f32,
    declick: f32,
    voices: [Option<SliceVoice>; MAX_VOICES],
    pending: [Option<(usize, NoteEvent)>; MAX_PENDING],
    pending_len: usize,
    age: u64,
}

impl Slicex {
    /// Build an empty slicer for the engine sample rate.
    pub fn new(sample_rate: u32) -> Result<Self, StockError> {
        crate::check_rate(sample_rate)?;
        Ok(Self {
            engine_rate: sample_rate,
            gain: 1.0,
            sample: None,
            slices: Vec::new(),
            root_key: DEFAULT_ROOT_KEY,
            sensitivity: 0.5,
            time_stretch: 1.0,
            declick: DEFAULT_DECLICK,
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

    /// First slice key.
    pub const fn root_key(&self) -> u8 {
        self.root_key
    }

    /// Set the root key and remap every slice. The slice stack must fit below
    /// MIDI key 127.
    pub fn set_root_key(&mut self, key: u8) -> Result<(), StockError> {
        if key > 127 || key as usize + self.slices.len() > 128 {
            return Err(StockError::TooLong {
                len: key as usize + self.slices.len(),
                limit: 128,
            });
        }
        self.root_key = key;
        self.assign_roots();
        Ok(())
    }

    /// Onset detection sensitivity, `0.0..=1.0`.
    pub const fn sensitivity(&self) -> f32 {
        self.sensitivity
    }

    /// Set the onset detection sensitivity, `0.0..=1.0`.
    pub fn set_sensitivity(&mut self, sensitivity: f32) -> Result<(), StockError> {
        check_range("sensitivity", sensitivity, 0.0, 1.0)?;
        self.sensitivity = sensitivity;
        Ok(())
    }

    /// Time stretch ratio, `0.25..=4.0`. One plays the slice at its own rate.
    pub const fn time_stretch(&self) -> f32 {
        self.time_stretch
    }

    /// Set the time stretch ratio, `0.25..=4.0`.
    pub fn set_time_stretch(&mut self, ratio: f32) -> Result<(), StockError> {
        check_range("time stretch", ratio, MIN_STRETCH, MAX_STRETCH)?;
        self.time_stretch = ratio;
        Ok(())
    }

    /// Declick fade time in seconds, `0.0..=0.05`.
    pub const fn declick(&self) -> f32 {
        self.declick
    }

    /// Set the declick fade time in seconds, `0.0..=0.05`.
    pub fn set_declick(&mut self, seconds: f32) -> Result<(), StockError> {
        check_range("declick", seconds, 0.0, 0.05)?;
        self.declick = seconds;
        Ok(())
    }

    /// True when a sample is loaded.
    pub const fn is_loaded(&self) -> bool {
        self.sample.is_some()
    }

    /// The loaded sample.
    pub fn sample(&self) -> Option<&SliceSample> {
        self.sample.as_ref()
    }

    /// Load a sample, clear old voices and run transient detection.
    pub fn load_sample(&mut self, sample: SliceSample) -> Result<(), StockError> {
        if sample.frames() < 2 {
            return Err(StockError::InvalidValue {
                field: "sample frames",
                value: sample.frames() as f32,
            });
        }
        self.sample = Some(sample);
        self.voices = [const { None }; MAX_VOICES];
        self.pending = [None; MAX_PENDING];
        self.pending_len = 0;
        self.detect_transients();
        Ok(())
    }

    /// Remove the loaded sample and all slices.
    pub fn unload(&mut self) {
        self.sample = None;
        self.slices.clear();
        self.voices = [const { None }; MAX_VOICES];
        self.pending = [None; MAX_PENDING];
        self.pending_len = 0;
    }

    /// All slices in key order.
    pub fn slices(&self) -> &[Slice] {
        &self.slices
    }

    /// Number of slices.
    pub fn slice_count(&self) -> usize {
        self.slices.len()
    }

    /// One slice.
    pub fn slice(&self, index: usize) -> Option<&Slice> {
        self.slices.get(index)
    }

    /// Slice index for a MIDI key.
    pub fn slice_for_key(&self, key: u8) -> Option<usize> {
        self.slices.iter().position(|slice| slice.root_key == key)
    }

    /// Voices currently sounding.
    pub fn active_voices(&self) -> usize {
        self.voices.iter().flatten().count()
    }

    fn max_slices(&self) -> usize {
        MAX_SLICES.min(128usize.saturating_sub(self.root_key as usize))
    }

    fn assign_roots(&mut self) {
        for (index, slice) in self.slices.iter_mut().enumerate() {
            slice.root_key = (usize::from(self.root_key) + index).min(127) as u8;
        }
    }

    /// Run transient detection on the loaded sample and replace the slices.
    /// Returns the new slice count, or zero when no sample is loaded.
    pub fn detect_transients(&mut self) -> usize {
        let Some(sample) = self.sample.as_ref() else {
            return 0;
        };
        let frames = sample.frames();
        let channels = sample.channels();
        let hop = (sample.sample_rate() as usize / 200).max(32);
        let windows = frames.div_ceil(hop);
        let mut energy = vec![0.0_f32; windows];
        for (window, slot) in energy.iter_mut().enumerate() {
            let start = window * hop;
            let end = (start + hop).min(frames);
            let mut sum = 0.0_f64;
            let mut count = 0_usize;
            for frame in start..end {
                for channel in 0..channels {
                    let value = f64::from(sample.value(frame, channel));
                    sum += value * value;
                    count += 1;
                }
            }
            *slot = if count == 0 {
                0.0
            } else {
                (sum / count as f64) as f32
            };
        }
        let sensitivity = self.sensitivity;
        let threshold = 1.8 - sensitivity;
        let rise = 1.6 - 0.6 * sensitivity;
        let floor = 1e-4 * (1.0 - sensitivity) + 1e-6;
        let min_gap = hop * 2;
        let mut starts = vec![0_usize];
        let mut last_start = 0_usize;
        for window in 1..windows {
            let value = energy[window];
            if value <= floor {
                continue;
            }
            let from = window.saturating_sub(4);
            let average = energy[from..window].iter().sum::<f32>() / (window - from) as f32;
            let previous = energy[window - 1];
            if value > average * threshold && value > previous * rise {
                let frame = window * hop;
                if frame >= last_start + min_gap && frame < frames {
                    starts.push(frame);
                    last_start = frame;
                }
            }
        }
        let limit = self.max_slices().max(1);
        if starts.len() > limit {
            starts.truncate(limit);
        }
        let mut slices = Vec::with_capacity(starts.len());
        for (index, &start) in starts.iter().enumerate() {
            let end = starts.get(index + 1).copied().unwrap_or(frames);
            if end.saturating_sub(start) < 2 {
                continue;
            }
            let root_key = (usize::from(self.root_key) + slices.len()).min(127) as u8;
            slices.push(Slice {
                start,
                end,
                root_key,
                gain: 1.0,
                tune_cents: 0.0,
                reverse: false,
            });
        }
        if slices.is_empty() {
            slices.push(Slice {
                start: 0,
                end: frames,
                root_key: self.root_key,
                gain: 1.0,
                tune_cents: 0.0,
                reverse: false,
            });
        }
        self.slices = slices;
        // Drop voices that referred to the old slice layout.
        self.voices = [const { None }; MAX_VOICES];
        self.pending = [None; MAX_PENDING];
        self.pending_len = 0;
        self.slices.len()
    }

    /// Divide the sample into `count` equal slices, one per MIDI key.
    pub fn set_beat_slices(&mut self, count: usize) -> Result<(), StockError> {
        let Some(sample) = self.sample.as_ref() else {
            return Err(StockError::Empty);
        };
        if count == 0 || count > MAX_SLICES {
            return Err(StockError::InvalidValue {
                field: "slice count",
                value: count as f32,
            });
        }
        if count > self.max_slices() {
            return Err(StockError::TooLong {
                len: usize::from(self.root_key) + count,
                limit: 128,
            });
        }
        let frames = sample.frames();
        let mut slices = Vec::with_capacity(count);
        for index in 0..count {
            let start = index * frames / count;
            let end = (index + 1) * frames / count;
            if end.saturating_sub(start) < 2 {
                return Err(StockError::InvalidValue {
                    field: "slice length",
                    value: (end.saturating_sub(start)) as f32,
                });
            }
            let mut slice = Slice::new(start, end, (usize::from(self.root_key) + index) as u8)?;
            slice.gain = 1.0;
            slices.push(slice);
        }
        self.slices = slices;
        self.voices = [const { None }; MAX_VOICES];
        self.pending = [None; MAX_PENDING];
        self.pending_len = 0;
        Ok(())
    }

    /// Add a manual slice and keep the stack sorted by start frame. Root keys
    /// are reassigned in order.
    pub fn add_slice(&mut self, start: usize, end: usize) -> Result<usize, StockError> {
        let Some(sample) = self.sample.as_ref() else {
            return Err(StockError::Empty);
        };
        if end <= start || end - start < 2 || end > sample.frames() {
            return Err(StockError::InvalidValue {
                field: "slice range",
                value: end as f32,
            });
        }
        if self.slices.len() + 1 > self.max_slices() {
            return Err(StockError::TooLong {
                len: self.slices.len() + 1,
                limit: self.max_slices(),
            });
        }
        let slice = Slice::new(start, end, 0)?;
        let position = self
            .slices
            .iter()
            .position(|existing| existing.start > start)
            .unwrap_or(self.slices.len());
        self.slices.insert(position, slice);
        self.assign_roots();
        Ok(position)
    }

    /// Change the bounds of one slice.
    pub fn set_slice_bounds(
        &mut self,
        index: usize,
        start: usize,
        end: usize,
    ) -> Result<(), StockError> {
        let Some(sample) = self.sample.as_ref() else {
            return Err(StockError::Empty);
        };
        if end <= start || end - start < 2 || end > sample.frames() {
            return Err(StockError::InvalidValue {
                field: "slice range",
                value: end as f32,
            });
        }
        let Some(slice) = self.slices.get_mut(index) else {
            return Err(StockError::InvalidIndex(index));
        };
        slice.start = start;
        slice.end = end;
        Ok(())
    }

    /// Set the playback settings of one slice.
    pub fn set_slice_playback(
        &mut self,
        index: usize,
        gain: f32,
        tune_cents: f32,
        reverse: bool,
    ) -> Result<(), StockError> {
        check_range("slice gain", gain, 0.0, 2.0)?;
        check_range("slice tune", tune_cents, -2_400.0, 2_400.0)?;
        let Some(slice) = self.slices.get_mut(index) else {
            return Err(StockError::InvalidIndex(index));
        };
        slice.gain = gain;
        slice.tune_cents = tune_cents;
        slice.reverse = reverse;
        Ok(())
    }

    /// Remove one slice and reassign root keys.
    pub fn remove_slice(&mut self, index: usize) -> Result<Slice, StockError> {
        if index >= self.slices.len() {
            return Err(StockError::InvalidIndex(index));
        }
        let slice = self.slices.remove(index);
        self.assign_roots();
        Ok(slice)
    }

    /// Remove every slice.
    pub fn clear_slices(&mut self) {
        self.slices.clear();
        self.voices = [const { None }; MAX_VOICES];
        self.pending = [None; MAX_PENDING];
        self.pending_len = 0;
    }

    /// Trigger one slice, as the editor preview or a step does.
    pub fn trigger_slice(&mut self, index: usize, velocity: u8) -> Result<(), StockError> {
        if index >= self.slices.len() {
            return Err(StockError::InvalidIndex(index));
        }
        if velocity == 0 || velocity > 127 {
            return Err(StockError::InvalidValue {
                field: "velocity",
                value: f32::from(velocity),
            });
        }
        let key = self.slices[index].root_key;
        self.start_voice(index, key, velocity, 0, 0.0);
        Ok(())
    }

    fn start_voice(&mut self, index: usize, key: u8, velocity: u8, note_id: u64, pitch_cents: f32) {
        let Some(sample) = self.sample.as_ref() else {
            return;
        };
        let slice = self.slices[index];
        if slice.is_empty() || slice.end > sample.frames() {
            return;
        }
        let base = sample_rate_for(
            self.engine_rate,
            sample.sample_rate(),
            key,
            slice.root_key,
            slice.tune_cents + pitch_cents,
        );
        let rate = (base / f64::from(self.time_stretch)).clamp(0.001, 16.0);
        let gain = slice.gain * f32::from(velocity.min(127)) / 127.0;
        let reverse = slice.reverse;
        let envelope = Adsr {
            attack: self.declick,
            decay: 0.0,
            sustain: 1.0,
            release: self.declick.max(0.005),
        };
        let mut adsr = AdsrState::new();
        adsr.trigger();
        // A retriggered slice replaces its older voice.
        for slot in self.voices.iter_mut() {
            if slot
                .as_ref()
                .is_some_and(|voice| voice.start == slice.start && voice.end == slice.end)
            {
                *slot = None;
            }
        }
        let age = self.age;
        self.age = self.age.wrapping_add(1);
        let voice = SliceVoice {
            note_id,
            key,
            position: if reverse {
                (slice.end - 1) as f64
            } else {
                slice.start as f64
            },
            rate,
            direction: if reverse { -1.0 } else { 1.0 },
            start: slice.start,
            end: slice.end,
            adsr,
            envelope,
            releasing: false,
            gain,
            pan: 0,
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

    fn release(&mut self, key: u8, note_id: u64) {
        let rate = self.engine_rate as f32;
        for voice in self.voices.iter_mut().flatten() {
            let matches = if note_id != 0 {
                voice.note_id == note_id
            } else {
                voice.note_id == 0 && voice.key == key
            };
            if matches && !voice.releasing {
                voice.releasing = true;
                voice.adsr.release(&voice.envelope, rate);
            }
        }
    }

    fn apply_event(&mut self, event: &NoteEvent) {
        match event.kind {
            NoteEventKind::On => {
                if event.velocity == 0 {
                    return;
                }
                if let Some(index) = self.slice_for_key(event.key) {
                    self.start_voice(index, event.key, event.velocity, event.note_id, event.pitch);
                }
            }
            NoteEventKind::Off => self.release(event.key, event.note_id),
        }
    }

    fn render_frame(&mut self, output: &mut AudioBlock, frame: usize) {
        let out_channels = output.channels();
        let engine_rate = self.engine_rate as f32;
        let global_gain = self.gain;
        let Self { sample, voices, .. } = self;
        let Some(sample) = sample.as_ref() else {
            return;
        };
        let frames = sample.frames();
        for slot in voices.iter_mut() {
            let Some(voice) = slot.as_mut() else {
                continue;
            };
            let position = voice.position;
            let last = voice.end.saturating_sub(1);
            let base = (position.floor() as usize).clamp(voice.start, last);
            let next = (base + 1).min(last);
            let fraction = (position - base as f64) as f32;
            let (left, right) = if sample.channels() == 1 {
                let a = sample.value(base, 0);
                let b = sample.value(next, 0);
                let value = a + (b - a) * fraction;
                (value, value)
            } else {
                let l0 = sample.value(base, 0);
                let l1 = sample.value(next, 0);
                let r0 = sample.value(base, 1);
                let r1 = sample.value(next, 1);
                (l0 + (l1 - l0) * fraction, r0 + (r1 - r0) * fraction)
            };
            let level = voice.adsr.next(&voice.envelope, engine_rate);
            if voice.releasing && !voice.adsr.is_active() {
                *slot = None;
                continue;
            }
            voice.position += voice.rate * voice.direction;
            let mut dead = false;
            if voice.direction > 0.0 {
                if voice.position >= voice.end as f64 || voice.position >= frames as f64 {
                    dead = true;
                }
            } else if voice.position < voice.start as f64 {
                dead = true;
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

impl Instrument for Slicex {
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

fn check_range(field: &'static str, value: f32, low: f32, high: f32) -> Result<(), StockError> {
    if !value.is_finite() || !(low..=high).contains(&value) {
        return Err(StockError::InvalidValue { field, value });
    }
    Ok(())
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

    /// Four bursts of constant level, each 2400 frames, with 2400 frames of
    /// silence between them.
    fn bursts() -> SliceSample {
        let levels = [0.6_f32, 0.3, 0.2, 0.1];
        let mut data = Vec::with_capacity(19_200);
        for level in levels {
            data.extend(std::iter::repeat_n(level, 2_400));
            data.extend(std::iter::repeat_n(0.0, 2_400));
        }
        SliceSample::new("bursts", 48_000, 1, data).unwrap()
    }

    fn constant(frames: usize, value: f32) -> SliceSample {
        SliceSample::new("const", 48_000, 1, vec![value; frames]).unwrap()
    }

    fn ramp(frames: usize) -> SliceSample {
        let data: Vec<f32> = (0..frames)
            .map(|index| index as f32 / frames as f32)
            .collect();
        SliceSample::new("ramp", 48_000, 1, data).unwrap()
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
            SliceSample::new("empty", 48_000, 1, Vec::new()),
            Err(StockError::Empty)
        ));
        assert!(matches!(
            SliceSample::new("rate", 10, 1, vec![0.0; 4]),
            Err(StockError::InvalidSampleRate(10))
        ));
        assert!(SliceSample::new("ch", 48_000, 0, vec![0.0; 4]).is_err());
        assert!(SliceSample::new("ch", 48_000, 3, vec![0.0; 6]).is_err());
        assert!(SliceSample::new("odd", 48_000, 2, vec![0.0; 5]).is_err());
        assert!(SliceSample::new("nan", 48_000, 1, vec![f32::INFINITY]).is_err());
        let sample = SliceSample::new("ok", 48_000, 2, vec![0.5, 0.25, 0.1, 0.2]).unwrap();
        assert_eq!(sample.frames(), 2);
        assert_eq!(sample.channels(), 2);
        assert!((sample.value(1, 1) - 0.2).abs() < 1e-6);
        assert!((sample.duration_seconds() - 2.0 / 48_000.0).abs() < 1e-9);
    }

    #[test]
    fn transient_detection_finds_bursts_and_maps_keys() {
        let mut sx = Slicex::new(48_000).unwrap();
        assert!(!sx.is_loaded());
        sx.load_sample(bursts()).unwrap();
        let slices: Vec<(usize, usize)> = sx
            .slices()
            .iter()
            .map(|slice| (slice.start, slice.end))
            .collect();
        assert_eq!(slices.len(), 4, "expected four bursts, got {slices:?}");
        assert_eq!(slices[0], (0, 4_800));
        assert_eq!(slices[1], (4_800, 9_600));
        assert_eq!(slices[2], (9_600, 14_400));
        assert_eq!(slices[3], (14_400, 19_200));
        let keys: Vec<u8> = sx.slices().iter().map(|slice| slice.root_key).collect();
        assert_eq!(keys, vec![60, 61, 62, 63]);
        assert_eq!(sx.slice_for_key(61), Some(1));
        assert_eq!(sx.slice_for_key(70), None);
        assert_eq!(sx.slice_count(), 4);

        sx.set_declick(0.0).unwrap();
        let mut block = AudioBlock::new(1, 120).unwrap();
        sx.note(&note(NoteEventKind::On, 61, 127), 0);
        sx.render(&mut block).unwrap();
        assert!((block.channel(0)[100] - 0.3).abs() < 1e-4);
        sx.reset();
        block.clear();
        sx.note(&note(NoteEventKind::On, 60, 127), 0);
        sx.render(&mut block).unwrap();
        assert!((block.channel(0)[100] - 0.6).abs() < 1e-4);
        sx.reset();
        block.clear();
        sx.note(&note(NoteEventKind::On, 70, 127), 0);
        sx.render(&mut block).unwrap();
        assert_eq!(peak(&block), 0.0, "an unmapped key played a slice");

        // A constant tone is one slice, not many.
        sx.load_sample(constant(9_600, 0.4)).unwrap();
        assert_eq!(sx.slice_count(), 1);
        assert_eq!(sx.slices()[0].start, 0);
        assert_eq!(sx.slices()[0].end, 9_600);
    }

    #[test]
    fn beat_slices_divide_evenly_and_roots_follow() {
        let mut sx = Slicex::new(48_000).unwrap();
        sx.load_sample(ramp(1_920)).unwrap();
        sx.set_beat_slices(4).unwrap();
        let slices: Vec<(usize, usize, u8)> = sx
            .slices()
            .iter()
            .map(|slice| (slice.start, slice.end, slice.root_key))
            .collect();
        assert_eq!(
            slices,
            vec![
                (0, 480, 60),
                (480, 960, 61),
                (960, 1_440, 62),
                (1_440, 1_920, 63)
            ]
        );
        sx.set_root_key(72).unwrap();
        let keys: Vec<u8> = sx.slices().iter().map(|slice| slice.root_key).collect();
        assert_eq!(keys, vec![72, 73, 74, 75]);
        sx.set_root_key(127).unwrap_err();
        sx.set_root_key(DEFAULT_ROOT_KEY).unwrap();

        sx.set_declick(0.0).unwrap();
        let mut block = AudioBlock::new(1, 64).unwrap();
        sx.note(&note(NoteEventKind::On, 60, 127), 0);
        sx.render(&mut block).unwrap();
        assert_eq!(block.channel(0)[0], 0.0, "first frame of the ramp is zero");
        assert!(peak(&block) < 0.05);
        sx.reset();
        block.clear();
        sx.note(&note(NoteEventKind::On, 61, 127), 0);
        sx.render(&mut block).unwrap();
        assert!(
            (block.channel(0)[0] - 0.25).abs() < 1e-4,
            "second slice did not start at frame 480"
        );
    }

    #[test]
    fn manual_slice_edits_and_invalid_requests() {
        let mut empty = Slicex::new(48_000).unwrap();
        assert!(empty.set_beat_slices(4).is_err());
        assert!(empty.add_slice(0, 4).is_err());
        assert!(empty.trigger_slice(0, 127).is_err());
        let mut block = AudioBlock::new(1, 8).unwrap();
        empty.note(&note(NoteEventKind::On, 60, 127), 0);
        empty.render(&mut block).unwrap();
        assert_eq!(peak(&block), 0.0);
        assert!(Slicex::new(500).is_err());

        let mut sx = Slicex::new(48_000).unwrap();
        sx.load_sample(constant(1_920, 0.5)).unwrap();
        assert!(sx.set_beat_slices(0).is_err());
        assert!(sx.set_beat_slices(MAX_SLICES + 1).is_err());
        assert!(sx.set_beat_slices(1_000).is_err());
        assert!(sx.add_slice(0, 5_000).is_err());
        assert!(sx.add_slice(10, 10).is_err());
        assert!(sx.add_slice(10, 11).is_err());
        assert!(sx.set_slice_bounds(9, 0, 10).is_err());
        assert!(sx.remove_slice(9).is_err());

        sx.clear_slices();
        assert!(sx.slice_count() == 0);
        let added = sx.add_slice(0, 480).unwrap();
        assert_eq!(added, 0);
        let added = sx.add_slice(960, 1_440).unwrap();
        assert_eq!(added, 1);
        let added = sx.add_slice(480, 960).unwrap();
        assert_eq!(added, 1, "the new slice sorted into the middle");
        let roots: Vec<u8> = sx.slices().iter().map(|slice| slice.root_key).collect();
        assert_eq!(roots, vec![60, 61, 62]);
        sx.set_slice_bounds(1, 500, 900).unwrap();
        assert_eq!(sx.slices()[1].start, 500);
        assert!(sx.set_slice_bounds(1, 900, 500).is_err());
        let removed = sx.remove_slice(1).unwrap();
        assert_eq!(removed.start, 500);
        assert_eq!(sx.slice_count(), 2);
        assert_eq!(sx.slices()[1].root_key, 61);

        // A full key stack refuses one more slice.
        let mut packed = Slicex::new(48_000).unwrap();
        packed.set_root_key(126).unwrap();
        packed.load_sample(constant(1_920, 0.5)).unwrap();
        packed.set_beat_slices(2).unwrap();
        assert!(packed.set_beat_slices(3).is_err());
        assert!(packed.add_slice(0, 100).is_err());

        assert!(sx.set_sensitivity(1.5).is_err());
        assert!(sx.set_time_stretch(0.1).is_err());
        assert!(sx.set_time_stretch(4.5).is_err());
        assert!(sx.set_declick(-0.1).is_err());
        assert!(sx.set_gain(-0.1).is_err());
        assert!(sx.trigger_slice(0, 0).is_err());
        assert!(sx.trigger_slice(99, 127).is_err());
    }

    #[test]
    fn slice_gain_tune_reverse_and_declick_shape_playback() {
        let mut sx = Slicex::new(48_000).unwrap();
        sx.set_declick(0.0).unwrap();
        sx.load_sample(SliceSample::new("ramp", 48_000, 1, vec![0.1, 0.2, 0.3, 0.4]).unwrap())
            .unwrap();
        assert_eq!(sx.slice_count(), 1);

        let mut block = AudioBlock::new(1, 4).unwrap();
        sx.note(&note(NoteEventKind::On, 60, 127), 0);
        sx.render(&mut block).unwrap();
        let expected = [0.1, 0.2, 0.3, 0.4];
        for (heard, want) in block.channel(0).iter().zip(expected) {
            assert!((heard - want).abs() < 1e-4, "forward: {heard} != {want}");
        }

        // Reverse plays the ramp from the top.
        let mut reverse = Slicex::new(48_000).unwrap();
        reverse.set_declick(0.0).unwrap();
        reverse
            .load_sample(SliceSample::new("ramp", 48_000, 1, vec![0.1, 0.2, 0.3, 0.4]).unwrap())
            .unwrap();
        reverse.set_slice_playback(0, 1.0, 0.0, true).unwrap();
        let mut block = AudioBlock::new(1, 4).unwrap();
        reverse.note(&note(NoteEventKind::On, 60, 127), 0);
        reverse.render(&mut block).unwrap();
        let expected = [0.4, 0.3, 0.2, 0.1];
        for (heard, want) in block.channel(0).iter().zip(expected) {
            assert!((heard - want).abs() < 1e-4, "reverse: {heard} != {want}");
        }

        // Gain scales the slice.
        let mut gained = Slicex::new(48_000).unwrap();
        gained.set_declick(0.0).unwrap();
        gained.load_sample(constant(480, 0.5)).unwrap();
        gained.set_beat_slices(1).unwrap();
        gained.set_slice_playback(0, 0.5, 0.0, false).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        gained.note(&note(NoteEventKind::On, 60, 127), 0);
        gained.render(&mut block).unwrap();
        assert!((block.channel(0)[1] - 0.25).abs() < 1e-4);

        // One octave up doubles the rate: second frame is source frame 2.
        let mut tuned = Slicex::new(48_000).unwrap();
        tuned.set_declick(0.0).unwrap();
        tuned.load_sample(ramp(480)).unwrap();
        tuned.set_beat_slices(1).unwrap();
        tuned.set_slice_playback(0, 1.0, 1_200.0, false).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        tuned.note(&note(NoteEventKind::On, 60, 127), 0);
        tuned.render(&mut block).unwrap();
        assert!((block.channel(0)[1] - 2.0 / 480.0).abs() < 1e-5);
    }

    #[test]
    fn time_stretch_slows_the_slice_and_note_off_releases() {
        let mut sx = Slicex::new(48_000).unwrap();
        sx.set_declick(0.0).unwrap();
        sx.load_sample(constant(480, 0.5)).unwrap();
        assert_eq!(sx.slice_count(), 1);
        sx.set_time_stretch(2.0).unwrap();
        sx.note(&note(NoteEventKind::On, 60, 127), 0);
        let mut block = AudioBlock::new(1, 400).unwrap();
        sx.render(&mut block).unwrap();
        assert_eq!(sx.active_voices(), 1, "stretched slice ended early");
        let mut rest = AudioBlock::new(1, 600).unwrap();
        sx.render(&mut rest).unwrap();
        assert_eq!(sx.active_voices(), 0, "stretched slice did not end");
        sx.reset();
        let mut silent = AudioBlock::new(1, 8).unwrap();
        sx.render(&mut silent).unwrap();
        assert_eq!(peak(&silent), 0.0);

        let mut released = Slicex::new(48_000).unwrap();
        released.load_sample(constant(48_000, 0.5)).unwrap();
        let mut on = note(NoteEventKind::On, 60, 127);
        on.note_id = 5;
        let mut off = note(NoteEventKind::Off, 60, 0);
        off.note_id = 5;
        let mut block = AudioBlock::new(1, 16).unwrap();
        released.note(&on, 0);
        released.render(&mut block).unwrap();
        assert!(peak(&block) > 0.1);
        assert_eq!(released.active_voices(), 1);
        let mut tail = AudioBlock::new(1, 1_500).unwrap();
        released.note(&off, 0);
        released.render(&mut tail).unwrap();
        assert_eq!(released.active_voices(), 0, "note-off did not release");
        // Retriggering the same slice replaces the older voice.
        released.note(&on, 0);
        block.clear();
        released.render(&mut block).unwrap();
        released.note(&on, 0);
        block.clear();
        released.render(&mut block).unwrap();
        assert_eq!(released.active_voices(), 1);
    }
}
