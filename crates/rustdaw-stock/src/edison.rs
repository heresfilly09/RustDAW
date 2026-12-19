//! Edison audio editor model.
//!
//! The editor works on a stereo or mono float buffer at one sample rate. It
//! keeps a selection, a clipboard, and undo/redo snapshot stacks. Every edit
//! leaves a snapshot behind, so an edit can be reversed. Time stretch uses
//! WSOLA (waveform-similarity overlap-add) to keep pitch, with a plain
//! resampling mode as the alternative.
//!
//! The WAV encoder and decoder handle uncompressed 16-bit and 24-bit PCM, so a
//! round trip needs no extra dependency.

use serde::{Deserialize, Serialize};

use crate::StockError;

/// Largest buffer the editor accepts, in frames (about ten minutes at 48 kHz).
pub const MAX_FRAMES: usize = 28_800_000;

/// Largest undo stack depth.
pub const MAX_UNDO: usize = 64;

/// Fade curve shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FadeCurve {
    /// Straight line.
    Linear,
    /// Slow start, fast finish.
    Logarithmic,
    /// Fast start, slow finish.
    Exponential,
    /// Smooth S-curve.
    Smooth,
}

impl FadeCurve {
    /// Shape value at `t` in `0..=1`. Zero is silence and one is full level.
    pub fn shape(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::Logarithmic => t * t,
            Self::Exponential => t.sqrt(),
            Self::Smooth => t * t * (3.0 - 2.0 * t),
        }
    }
}

/// How `time_stretch` changes length.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeStretchMode {
    /// Pitch-preserving WSOLA overlap-add.
    Wsola,
    /// Plain linear-interpolation resampling, which changes pitch.
    Resample,
}

/// Sample depth of the built-in WAV writer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WavDepth {
    /// Signed 16-bit PCM.
    Pcm16,
    /// Signed 24-bit PCM.
    Pcm24,
}

/// One undo snapshot.
#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    channels: Vec<Vec<f32>>,
    selection: Option<(usize, usize)>,
}

/// A copied range of audio.
#[derive(Clone, Debug, PartialEq)]
pub struct EdisonClipboard {
    /// Channel count of the copied audio.
    pub channels: usize,
    /// Source sample rate.
    pub sample_rate: u32,
    /// Channel-major samples.
    pub samples: Vec<Vec<f32>>,
}

impl EdisonClipboard {
    /// Frames in the clipboard.
    pub fn frames(&self) -> usize {
        self.samples.first().map_or(0, Vec::len)
    }
}

/// Measurements of the selected range, or of the whole buffer when nothing
/// is selected.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdisonStats {
    /// Number of frames measured.
    pub frames: usize,
    /// Highest absolute sample.
    pub peak: f32,
    /// RMS level in dBFS. Silent audio reports `-120.0`.
    pub rms_db: f32,
    /// Mean sample value (DC offset).
    pub dc_offset: f32,
}

/// An editable audio buffer.
#[derive(Clone, Debug)]
pub struct EdisonBuffer {
    sample_rate: u32,
    channels: Vec<Vec<f32>>,
    selection: Option<(usize, usize)>,
    undo_stack: Vec<Snapshot>,
    redo_stack: Vec<Snapshot>,
    clipboard: Option<EdisonClipboard>,
    limit: usize,
    max_undo: usize,
}

impl EdisonBuffer {
    /// Allocate a silent buffer with `channels` (1 or 2) channels.
    pub fn new(sample_rate: u32, channels: usize) -> Result<Self, StockError> {
        crate::check_rate(sample_rate)?;
        check_channels(channels)?;
        Ok(Self {
            sample_rate,
            channels: vec![Vec::new(); channels],
            selection: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            clipboard: None,
            limit: MAX_FRAMES,
            max_undo: MAX_UNDO,
        })
    }

    /// Build a mono buffer from samples.
    pub fn from_mono(sample_rate: u32, samples: Vec<f32>) -> Result<Self, StockError> {
        Self::from_channels(sample_rate, vec![samples])
    }

    /// Build a stereo buffer from left and right samples.
    pub fn from_stereo(
        sample_rate: u32,
        left: Vec<f32>,
        right: Vec<f32>,
    ) -> Result<Self, StockError> {
        if left.len() != right.len() {
            return Err(StockError::InvalidValue {
                field: "channel_lengths",
                value: left.len().abs_diff(right.len()) as f32,
            });
        }
        Self::from_channels(sample_rate, vec![left, right])
    }

    /// Build a buffer from channel-major sample vectors.
    pub fn from_channels(sample_rate: u32, samples: Vec<Vec<f32>>) -> Result<Self, StockError> {
        let mut buffer = Self::new(sample_rate, samples.len())?;
        let frames = samples[0].len();
        if frames == 0 {
            return Err(StockError::Empty);
        }
        if frames > buffer.limit {
            return Err(StockError::TooLong {
                len: frames,
                limit: buffer.limit,
            });
        }
        for channel in &samples {
            if channel.len() != frames {
                return Err(StockError::InvalidValue {
                    field: "channel_lengths",
                    value: channel.len().abs_diff(frames) as f32,
                });
            }
        }
        buffer.channels = samples;
        Ok(buffer)
    }

    /// Sample rate in Hz.
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Channel count, one or two.
    pub fn channel_count(&self) -> usize {
        self.channels.len()
    }

    /// Frames in the buffer.
    pub fn frames(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }

    /// Duration in seconds.
    pub fn duration_seconds(&self) -> f32 {
        self.frames() as f32 / self.sample_rate as f32
    }

    /// One channel of samples.
    pub fn channel(&self, channel: usize) -> Option<&[f32]> {
        self.channels.get(channel).map(Vec::as_slice)
    }

    /// All channels of samples, channel-major.
    pub fn channels(&self) -> &[Vec<f32>] {
        &self.channels
    }

    /// The current selection as `(start, end)` with `start < end`.
    pub const fn selection(&self) -> Option<(usize, usize)> {
        self.selection
    }

    /// Select a frame range. The end is exclusive.
    pub fn set_selection(&mut self, start: usize, end: usize) -> Result<(), StockError> {
        let frames = self.frames();
        if start >= end || end > frames {
            return Err(StockError::InvalidValue {
                field: "selection",
                value: end as f32,
            });
        }
        self.selection = Some((start, end));
        Ok(())
    }

    /// Drop the selection, so edits apply to the whole buffer.
    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// Select every frame.
    pub fn select_all(&mut self) {
        let frames = self.frames();
        self.selection = if frames == 0 { None } else { Some((0, frames)) };
    }

    /// Clipboard contents.
    pub fn clipboard(&self) -> Option<&EdisonClipboard> {
        self.clipboard.as_ref()
    }

    /// Replace the clipboard, for a paste from another editor instance.
    pub fn set_clipboard(&mut self, clipboard: EdisonClipboard) -> Result<(), StockError> {
        if clipboard.channels == 0
            || clipboard.channels > 2
            || clipboard.channels != clipboard.samples.len()
        {
            return Err(StockError::InvalidIndex(clipboard.channels));
        }
        let frames = clipboard.frames();
        if frames == 0 {
            return Err(StockError::Empty);
        }
        if clipboard
            .samples
            .iter()
            .any(|channel| channel.len() != frames)
        {
            return Err(StockError::InvalidValue {
                field: "clipboard",
                value: 0.0,
            });
        }
        self.clipboard = Some(clipboard);
        Ok(())
    }

    /// Undo steps available.
    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    /// Redo steps available.
    pub fn redo_depth(&self) -> usize {
        self.redo_stack.len()
    }

    /// True when an edit can be undone.
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// True when an undone edit can be redone.
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Undo the last edit. Returns false when the stack is empty.
    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo_stack.pop() else {
            return false;
        };
        let current = self.snapshot();
        self.redo_stack.push(current);
        self.restore(snapshot);
        true
    }

    /// Redo the last undone edit. Returns false when the stack is empty.
    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo_stack.pop() else {
            return false;
        };
        let current = self.snapshot();
        self.undo_stack.push(current);
        self.restore(snapshot);
        true
    }

    /// Copy the selected range to the clipboard. Returns a clone.
    pub fn copy(&mut self) -> Result<EdisonClipboard, StockError> {
        let (start, end) = self.require_selection()?;
        let samples: Vec<Vec<f32>> = self
            .channels
            .iter()
            .map(|channel| channel[start..end].to_vec())
            .collect();
        let clipboard = EdisonClipboard {
            channels: samples.len(),
            sample_rate: self.sample_rate,
            samples,
        };
        self.clipboard = Some(clipboard.clone());
        Ok(clipboard)
    }

    /// Cut the selected range to the clipboard and remove it.
    pub fn cut(&mut self) -> Result<EdisonClipboard, StockError> {
        let clipboard = self.copy()?;
        let (start, end) = self.require_selection()?;
        self.push_undo();
        for channel in &mut self.channels {
            channel.drain(start..end);
        }
        self.selection = None;
        Ok(clipboard)
    }

    /// Delete the selected range without touching the clipboard.
    pub fn delete_selection(&mut self) -> Result<(), StockError> {
        let (start, end) = self.require_selection()?;
        self.push_undo();
        for channel in &mut self.channels {
            channel.drain(start..end);
        }
        self.selection = None;
        Ok(())
    }

    /// Keep only the selected range. The new selection is the whole buffer.
    pub fn trim(&mut self) -> Result<(), StockError> {
        let (start, end) = self.require_selection()?;
        self.push_undo();
        for channel in &mut self.channels {
            *channel = channel[start..end].to_vec();
        }
        let frames = self.frames();
        self.selection = Some((0, frames));
        Ok(())
    }

    /// Insert the clipboard at `at`, or append when `at == frames()`. The
    /// clipboard is adapted to the buffer channel count: mono copies to every
    /// channel and stereo mixes down to mono.
    pub fn paste(&mut self, at: usize) -> Result<usize, StockError> {
        let clipboard = self.clipboard.clone().ok_or(StockError::InvalidValue {
            field: "clipboard",
            value: 0.0,
        })?;
        let frames = self.frames();
        if at > frames {
            return Err(StockError::InvalidIndex(at));
        }
        let inserted = clipboard.frames();
        if frames.saturating_add(inserted) > self.limit {
            return Err(StockError::TooLong {
                len: frames.saturating_add(inserted),
                limit: self.limit,
            });
        }
        let fitted = fit_channels(&clipboard, self.channel_count());
        self.push_undo();
        for (channel, data) in self.channels.iter_mut().zip(fitted) {
            channel.splice(at..at, data);
        }
        self.selection = Some((at, at + inserted));
        Ok(inserted)
    }

    /// Paste at the start of the selection, or append when there is none.
    pub fn paste_at_selection_or_end(&mut self) -> Result<usize, StockError> {
        let at = self
            .selection
            .map_or_else(|| self.frames(), |(start, _)| start);
        self.paste(at)
    }

    /// Scale the selected range (or all audio) so its peak reaches
    /// `target_peak_db` (`-60..=0`). Returns the applied gain in dB. Silent
    /// audio is left unchanged and reports zero.
    pub fn normalize(&mut self, target_peak_db: f32) -> Result<f32, StockError> {
        check_range("target_peak_db", target_peak_db, -60.0, 0.0)?;
        if self.frames() == 0 {
            return Err(StockError::Empty);
        }
        let peak = self.region_peak()?;
        if peak <= 0.0 || !peak.is_finite() {
            return Ok(0.0);
        }
        let target = 10.0_f32.powf(target_peak_db / 20.0);
        let gain = target / peak;
        self.push_undo();
        self.apply_region(|sample| sample * gain);
        Ok(20.0 * gain.log10())
    }

    /// Fade in over the selected range, or the whole buffer. The first frame
    /// becomes silent and the last frame keeps full level.
    pub fn fade_in(&mut self, curve: FadeCurve) -> Result<(), StockError> {
        let (start, end) = self.edit_region()?;
        let span = (end - start - 1).max(1) as f32;
        self.push_undo();
        for channel in &mut self.channels {
            for (offset, sample) in channel[start..end].iter_mut().enumerate() {
                let t = offset as f32 / span;
                *sample *= curve.shape(t);
            }
        }
        Ok(())
    }

    /// Fade out over the selected range, or the whole buffer. The first frame
    /// keeps full level and the last frame becomes silent.
    pub fn fade_out(&mut self, curve: FadeCurve) -> Result<(), StockError> {
        let (start, end) = self.edit_region()?;
        let span = (end - start - 1).max(1) as f32;
        self.push_undo();
        for channel in &mut self.channels {
            for (offset, sample) in channel[start..end].iter_mut().enumerate() {
                let t = 1.0 - offset as f32 / span;
                *sample *= curve.shape(t);
            }
        }
        Ok(())
    }

    /// Reverse the selected range, or the whole buffer.
    pub fn reverse(&mut self) -> Result<(), StockError> {
        let (start, end) = self.edit_region()?;
        self.push_undo();
        for channel in &mut self.channels {
            channel[start..end].reverse();
        }
        Ok(())
    }

    /// Silence the selected range, or the whole buffer.
    pub fn silence(&mut self) -> Result<(), StockError> {
        if self.frames() == 0 {
            return Err(StockError::Empty);
        }
        self.push_undo();
        self.apply_region(|_| 0.0);
        Ok(())
    }

    /// Apply a gain in dB (`-60..=24`) to the selected range or whole buffer.
    pub fn gain_db(&mut self, gain_db: f32) -> Result<(), StockError> {
        check_range("gain_db", gain_db, -60.0, 24.0)?;
        if self.frames() == 0 {
            return Err(StockError::Empty);
        }
        let gain = 10.0_f32.powf(gain_db / 20.0);
        self.push_undo();
        self.apply_region(|sample| sample * gain);
        Ok(())
    }

    /// Remove the mean sample value from the selected range or whole buffer.
    pub fn remove_dc_offset(&mut self) -> Result<(), StockError> {
        let (start, end) = self.edit_region()?;
        let count = (end - start) * self.channels.len();
        if count == 0 {
            return Err(StockError::Empty);
        }
        let sum: f64 = self
            .channels
            .iter()
            .flat_map(|channel| channel[start..end].iter())
            .map(|sample| f64::from(*sample))
            .sum();
        let offset = (sum / count as f64) as f32;
        self.push_undo();
        self.apply_region(|sample| sample - offset);
        Ok(())
    }

    /// Time stretch the selected range or whole buffer. `ratio > 1` makes the
    /// audio longer and `ratio < 1` makes it shorter; the allowed range is
    /// `0.25..=4.0`.
    pub fn time_stretch(&mut self, ratio: f32, mode: TimeStretchMode) -> Result<(), StockError> {
        check_range("ratio", ratio, 0.25, 4.0)?;
        if self.frames() == 0 {
            return Err(StockError::Empty);
        }
        let (start, end) = self.edit_region()?;
        let source_frames = end - start;
        let new_frames = ((source_frames as f64) * f64::from(ratio)).round().max(1.0) as usize;
        let total = self.frames() - source_frames + new_frames;
        if total > self.limit {
            return Err(StockError::TooLong {
                len: total,
                limit: self.limit,
            });
        }
        let mut stretched = Vec::with_capacity(self.channels.len());
        for channel in &self.channels {
            let source = &channel[start..end];
            let output = match mode {
                TimeStretchMode::Wsola => wsola(source, ratio, self.sample_rate),
                TimeStretchMode::Resample => resample_linear(source, new_frames),
            };
            stretched.push(output);
        }
        self.push_undo();
        for (channel, data) in self.channels.iter_mut().zip(stretched) {
            channel.splice(start..end, data);
        }
        let selection_end = start + new_frames;
        self.selection = Some((start, selection_end));
        Ok(())
    }

    /// Waveform min/max pairs for a display with `buckets` columns. Every
    /// bucket covers the same frame span, rounded to frame boundaries.
    pub fn peaks(&self, buckets: usize) -> Vec<(f32, f32)> {
        let frames = self.frames();
        if buckets == 0 || frames == 0 {
            return Vec::new();
        }
        let mut peaks = Vec::with_capacity(buckets);
        for bucket in 0..buckets {
            let start = bucket * frames / buckets;
            let end = ((bucket + 1) * frames / buckets).max(start + 1).min(frames);
            let mut low = f32::INFINITY;
            let mut high = f32::NEG_INFINITY;
            for channel in &self.channels {
                for &sample in &channel[start..end] {
                    low = low.min(sample);
                    high = high.max(sample);
                }
            }
            peaks.push((low, high));
        }
        peaks
    }

    /// Maximum absolute level per display bucket.
    pub fn waveform_preview(&self, buckets: usize) -> Vec<f32> {
        self.peaks(buckets)
            .into_iter()
            .map(|(low, high)| low.abs().max(high.abs()))
            .collect()
    }

    /// Peak, RMS, DC offset and frame count of the selected range, or the
    /// whole buffer when nothing is selected.
    pub fn stats(&self) -> Result<EdisonStats, StockError> {
        let (start, end) = self.edit_region()?;
        let mut peak = 0.0_f32;
        let mut sum = 0.0_f64;
        let mut square = 0.0_f64;
        let mut count = 0_usize;
        for channel in &self.channels {
            for &sample in &channel[start..end] {
                peak = peak.max(sample.abs());
                sum += f64::from(sample);
                square += f64::from(sample) * f64::from(sample);
                count += 1;
            }
        }
        if count == 0 {
            return Err(StockError::Empty);
        }
        let mean = sum / count as f64;
        let rms = (square / count as f64).sqrt() as f32;
        let rms_db = if rms <= 1e-6 {
            -120.0
        } else {
            20.0 * rms.log10()
        };
        Ok(EdisonStats {
            frames: end - start,
            peak,
            rms_db,
            dc_offset: mean as f32,
        })
    }

    /// Encode the whole buffer as a RIFF/WAVE PCM file.
    pub fn to_wav_bytes(&self, depth: WavDepth) -> Result<Vec<u8>, StockError> {
        let frames = self.frames();
        if frames == 0 {
            return Err(StockError::Empty);
        }
        let channels = self.channel_count() as u16;
        let bits: u16 = match depth {
            WavDepth::Pcm16 => 16,
            WavDepth::Pcm24 => 24,
        };
        let bytes_per_sample = usize::from(bits / 8);
        let data_len = frames * self.channel_count() * bytes_per_sample;
        let riff_len = 36_u32
            .checked_add(data_len as u32)
            .ok_or(StockError::TooLong {
                len: data_len,
                limit: u32::MAX as usize,
            })?;
        let mut out = Vec::with_capacity(44 + data_len);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_len.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16_u32.to_le_bytes());
        out.extend_from_slice(&1_u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&self.sample_rate.to_le_bytes());
        let block_align = channels * bits / 8;
        let byte_rate = self.sample_rate * u32::from(block_align);
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data_len as u32).to_le_bytes());
        for frame in 0..frames {
            for channel in &self.channels {
                let sample = channel[frame].clamp(-1.0, 1.0);
                match depth {
                    WavDepth::Pcm16 => {
                        let value = (sample * 32_767.0).round() as i16;
                        out.extend_from_slice(&value.to_le_bytes());
                    }
                    WavDepth::Pcm24 => {
                        let value = (sample * 8_388_607.0).round() as i32;
                        out.extend_from_slice(&value.to_le_bytes()[..3]);
                    }
                }
            }
        }
        Ok(out)
    }

    /// Decode a 16-bit or 24-bit PCM RIFF/WAVE byte slice.
    pub fn from_wav_bytes(bytes: &[u8]) -> Result<Self, StockError> {
        let invalid = |field: &'static str| StockError::InvalidValue { field, value: 0.0 };
        if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err(invalid("wav"));
        }
        let mut cursor = 12_usize;
        let mut format: Option<(u16, u16, u32, u16)> = None;
        let mut data: Option<&[u8]> = None;
        while cursor + 8 <= bytes.len() {
            let id = &bytes[cursor..cursor + 4];
            let size = u32::from_le_bytes([
                bytes[cursor + 4],
                bytes[cursor + 5],
                bytes[cursor + 6],
                bytes[cursor + 7],
            ]) as usize;
            let body_start = cursor + 8;
            let body_end = body_start.checked_add(size).ok_or(invalid("wav"))?;
            if body_end > bytes.len() {
                return Err(invalid("wav"));
            }
            let body = &bytes[body_start..body_end];
            if id == b"fmt " {
                if body.len() < 16 {
                    return Err(invalid("wav"));
                }
                let tag = u16::from_le_bytes([body[0], body[1]]);
                let channels = u16::from_le_bytes([body[2], body[3]]);
                let rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
                let bits = u16::from_le_bytes([body[14], body[15]]);
                format = Some((tag, channels, rate, bits));
            } else if id == b"data" {
                data = Some(body);
            }
            cursor = body_end + (size & 1);
        }
        let (tag, channels, rate, bits) = format.ok_or(invalid("wav"))?;
        let data = data.ok_or(invalid("wav"))?;
        if tag != 1 || !(bits == 16 || bits == 24) {
            return Err(invalid("wav"));
        }
        let channel_count = usize::from(channels);
        let width = usize::from(bits / 8);
        let frame_bytes = channel_count * width;
        if frame_bytes == 0 || data.len() % frame_bytes != 0 {
            return Err(invalid("wav"));
        }
        let frames = data.len() / frame_bytes;
        let mut samples = vec![Vec::with_capacity(frames); channel_count];
        for frame in 0..frames {
            for (channel, plane) in samples.iter_mut().enumerate() {
                let offset = frame * frame_bytes + channel * width;
                let value = if bits == 16 {
                    let raw = i16::from_le_bytes([data[offset], data[offset + 1]]);
                    f32::from(raw) / 32_768.0
                } else {
                    let raw = i32::from_le_bytes([
                        data[offset],
                        data[offset + 1],
                        data[offset + 2],
                        if data[offset + 2] & 0x80 != 0 {
                            0xFF
                        } else {
                            0x00
                        },
                    ]);
                    raw as f32 / 8_388_608.0
                };
                plane.push(value);
            }
        }
        Self::from_channels(rate, samples)
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            channels: self.channels.clone(),
            selection: self.selection,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.channels = snapshot.channels;
        self.selection = snapshot.selection;
    }

    fn push_undo(&mut self) {
        let snapshot = self.snapshot();
        self.undo_stack.push(snapshot);
        if self.undo_stack.len() > self.max_undo {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    fn require_selection(&self) -> Result<(usize, usize), StockError> {
        self.selection.ok_or(StockError::InvalidValue {
            field: "selection",
            value: 0.0,
        })
    }

    /// Selected range, or the whole buffer. The buffer must not be empty.
    fn edit_region(&self) -> Result<(usize, usize), StockError> {
        let frames = self.frames();
        if frames == 0 {
            return Err(StockError::Empty);
        }
        match self.selection {
            Some((start, end)) if start < end && end <= frames => Ok((start, end)),
            Some(_) => Err(StockError::InvalidValue {
                field: "selection",
                value: 0.0,
            }),
            None => Ok((0, frames)),
        }
    }

    fn region_peak(&self) -> Result<f32, StockError> {
        let (start, end) = self.edit_region()?;
        let mut peak = 0.0_f32;
        for channel in &self.channels {
            for &sample in &channel[start..end] {
                peak = peak.max(sample.abs());
            }
        }
        Ok(peak)
    }

    fn apply_region(&mut self, mut edit: impl FnMut(f32) -> f32) {
        let region = match self.selection {
            Some((start, end)) => Some((start, end)),
            None => Some((0, self.frames())),
        };
        let Some((start, end)) = region else {
            return;
        };
        for channel in &mut self.channels {
            for sample in &mut channel[start..end] {
                *sample = edit(*sample);
            }
        }
    }
}

/// Check a channel count of one or two.
fn check_channels(channels: usize) -> Result<(), StockError> {
    if channels == 0 || channels > 2 {
        return Err(StockError::InvalidIndex(channels));
    }
    Ok(())
}

/// Check a finite value inside an inclusive range.
fn check_range(field: &'static str, value: f32, min: f32, max: f32) -> Result<(), StockError> {
    if !value.is_finite() || value < min || value > max {
        return Err(StockError::InvalidValue { field, value });
    }
    Ok(())
}

/// Fit clipboard channels to the destination: mono copies to every channel,
/// stereo mixes down to mono.
fn fit_channels(clipboard: &EdisonClipboard, channels: usize) -> Vec<Vec<f32>> {
    if clipboard.channels == channels {
        return clipboard.samples.clone();
    }
    let frames = clipboard.frames();
    if channels == 1 {
        let mut mixed = vec![0.0_f32; frames];
        for plane in &clipboard.samples {
            for (dst, sample) in mixed.iter_mut().zip(plane) {
                *dst += *sample / clipboard.channels as f32;
            }
        }
        vec![mixed]
    } else {
        let mono = &clipboard.samples[0];
        (0..channels).map(|_| mono.clone()).collect()
    }
}

/// Per-channel linear interpolation to `out_len` frames.
fn resample_linear(input: &[f32], out_len: usize) -> Vec<f32> {
    if input.is_empty() || out_len == 0 {
        return vec![0.0; out_len];
    }
    let mut output = Vec::with_capacity(out_len);
    let scale = input.len() as f64 / out_len as f64;
    for index in 0..out_len {
        let position = index as f64 * scale;
        let left = position.floor() as usize;
        let fraction = (position - left as f64) as f32;
        let a = input.get(left).copied().unwrap_or(0.0);
        let b = input.get(left + 1).copied().unwrap_or(a);
        output.push(a + (b - a) * fraction);
    }
    output
}

/// Pitch-preserving WSOLA overlap-add. `ratio > 1` stretches the audio.
fn wsola(input: &[f32], ratio: f32, sample_rate: u32) -> Vec<f32> {
    let out_len = ((input.len() as f64) * f64::from(ratio)).round().max(1.0) as usize;
    if input.is_empty() {
        return vec![0.0; out_len];
    }
    // A 40 ms window gives a good pitch/transient trade-off at every rate.
    let window = ((sample_rate as usize) / 25).clamp(128, 2_048) & !1;
    let hop = (window / 2).max(1);
    let search = (window / 4).max(1);
    let hann: Vec<f32> = (0..window)
        .map(|index| {
            let phase = core::f32::consts::TAU * index as f32 / ((window - 1).max(1)) as f32;
            0.5 - 0.5 * phase.cos()
        })
        .collect();
    let correlation_len = hop.min(input.len()).max(1);
    let mut output = vec![0.0_f32; out_len];
    let mut previous: Option<usize> = None;
    let mut out_pos = 0_usize;
    while out_pos < out_len {
        let nominal = (out_pos as f64 / f64::from(ratio)).round() as isize;
        let start = match previous {
            Some(prev) if input.len() > window => {
                let natural = prev.saturating_add(hop);
                let natural = natural.min(input.len() - correlation_len);
                let max_start = input.len() - window;
                let low = (nominal - search as isize).max(0);
                let high = (nominal + search as isize).min(max_start as isize);
                if low > high {
                    nominal.clamp(0, max_start as isize)
                } else {
                    let mut best = low;
                    let mut best_score = f32::NEG_INFINITY;
                    for candidate in low..=high {
                        let candidate = candidate as usize;
                        let mut score = 0.0_f32;
                        for offset in 0..correlation_len {
                            score += input[candidate + offset] * input[natural + offset];
                        }
                        if score > best_score {
                            best_score = score;
                            best = candidate as isize;
                        }
                    }
                    best.max(0)
                }
            }
            _ => nominal.clamp(0, input.len().saturating_sub(1) as isize),
        };
        let start = (start.max(0) as usize).min(input.len().saturating_sub(1));
        for (offset, window_gain) in hann.iter().enumerate() {
            let target = out_pos + offset;
            if target >= out_len {
                break;
            }
            let source = start + offset;
            if source < input.len() {
                output[target] += input[source] * *window_gain;
            }
        }
        previous = Some(start);
        out_pos += hop;
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|index| (index as f32 / frames as f32) * 2.0 - 0.5)
            .collect()
    }

    fn tone(frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|index| (core::f32::consts::TAU * 440.0 * index as f32 / 48_000.0).sin() * 0.5)
            .collect()
    }

    #[test]
    fn constructor_and_channel_checks() {
        assert_eq!(
            EdisonBuffer::new(1_000, 1).err(),
            Some(StockError::InvalidSampleRate(1_000))
        );
        assert_eq!(
            EdisonBuffer::new(48_000, 3).err(),
            Some(StockError::InvalidIndex(3))
        );
        assert_eq!(
            EdisonBuffer::from_channels(48_000, Vec::new()).err(),
            Some(StockError::InvalidIndex(0))
        );
        assert_eq!(
            EdisonBuffer::from_stereo(48_000, vec![0.0; 4], vec![0.0; 3]).err(),
            Some(StockError::InvalidValue {
                field: "channel_lengths",
                value: 1.0,
            })
        );
        let buffer = EdisonBuffer::from_mono(48_000, vec![0.25; 10]).unwrap();
        assert_eq!(buffer.frames(), 10);
        assert_eq!(buffer.channel_count(), 1);
        assert!((buffer.duration_seconds() - 10.0 / 48_000.0).abs() < 1e-9);
    }

    #[test]
    fn selection_is_validated_and_cleared() {
        let mut buffer = EdisonBuffer::from_mono(48_000, vec![0.1; 10]).unwrap();
        assert!(buffer.set_selection(2, 6).is_ok());
        assert_eq!(buffer.selection(), Some((2, 6)));
        assert!(buffer.set_selection(5, 5).is_err());
        assert!(buffer.set_selection(0, 11).is_err());
        buffer.clear_selection();
        assert_eq!(buffer.selection(), None);
        buffer.select_all();
        assert_eq!(buffer.selection(), Some((0, 10)));
    }

    #[test]
    fn copy_and_paste_round_trip() {
        let mut buffer = EdisonBuffer::from_mono(48_000, vec![1.0, 2.0, 3.0, 4.0]).unwrap();
        buffer.set_selection(1, 3).unwrap();
        let clip = buffer.copy().unwrap();
        assert_eq!(clip.frames(), 2);
        assert_eq!(clip.samples, vec![vec![2.0, 3.0]]);
        let inserted = buffer.paste(4).unwrap();
        assert_eq!(inserted, 2);
        assert_eq!(buffer.channel(0).unwrap(), &[1.0, 2.0, 3.0, 4.0, 2.0, 3.0]);
        assert_eq!(buffer.selection(), Some((4, 6)));
        // Paste in the middle.
        buffer.paste(0).unwrap();
        assert_eq!(
            buffer.channel(0).unwrap(),
            &[2.0, 3.0, 1.0, 2.0, 3.0, 4.0, 2.0, 3.0]
        );
        assert!(buffer.paste(99).is_err());
    }

    #[test]
    fn stereo_and_mono_clipboards_adapt() {
        let mut stereo =
            EdisonBuffer::from_stereo(48_000, vec![0.5, 0.5, 0.5], vec![-0.5, -0.5, -0.5]).unwrap();
        stereo.set_selection(0, 3).unwrap();
        let clip = stereo.copy().unwrap();
        assert_eq!(clip.samples.len(), 2);
        // Fit a known stereo clipboard down to mono.
        let fitted = fit_channels(&clip, 1);
        assert_eq!(fitted, vec![vec![0.0, 0.0, 0.0]]);
        let fitted = fit_channels(&clip, 2);
        assert_eq!(fitted.len(), 2);
        assert_eq!(fitted[0], vec![0.5, 0.5, 0.5]);
        // A mono clipboard pasted into a stereo editor duplicates channels.
        let mut dual = EdisonBuffer::from_stereo(48_000, vec![0.0], vec![0.0]).unwrap();
        dual.set_clipboard(EdisonClipboard {
            channels: 1,
            sample_rate: 48_000,
            samples: vec![vec![0.25, 0.25]],
        })
        .unwrap();
        dual.paste(0).unwrap();
        assert_eq!(dual.frames(), 3);
        assert_eq!(dual.channel(0).unwrap(), &[0.25, 0.25, 0.0]);
        assert_eq!(dual.channel(1).unwrap(), &[0.25, 0.25, 0.0]);
        assert!(dual
            .set_clipboard(EdisonClipboard {
                channels: 2,
                sample_rate: 48_000,
                samples: vec![vec![0.0; 2]],
            })
            .is_err());
    }

    #[test]
    fn cut_delete_and_trim_edit_the_selection() {
        let mut buffer = EdisonBuffer::from_mono(48_000, vec![1.0, 2.0, 3.0, 4.0, 5.0]).unwrap();
        buffer.set_selection(1, 3).unwrap();
        let clip = buffer.cut().unwrap();
        assert_eq!(clip.samples, vec![vec![2.0, 3.0]]);
        assert_eq!(buffer.channel(0).unwrap(), &[1.0, 4.0, 5.0]);
        assert_eq!(buffer.selection(), None);
        assert!(buffer.delete_selection().is_err());
        buffer.set_selection(1, 2).unwrap();
        buffer.delete_selection().unwrap();
        assert_eq!(buffer.channel(0).unwrap(), &[1.0, 5.0]);
        buffer.set_selection(0, 1).unwrap();
        buffer.trim().unwrap();
        assert_eq!(buffer.channel(0).unwrap(), &[1.0]);
        assert_eq!(buffer.selection(), Some((0, 1)));
        assert_eq!(buffer.undo_depth(), 3);
    }

    #[test]
    fn undo_and_redo_restore_samples_and_selection() {
        let mut buffer = EdisonBuffer::from_mono(48_000, vec![0.25, 0.25, 0.25]).unwrap();
        buffer.set_selection(1, 3).unwrap();
        buffer.gain_db(6.0).unwrap();
        let boosted = buffer.channel(0).unwrap().to_vec();
        assert!(boosted[0] == 0.25 && boosted[1] > 0.4);
        assert_eq!(buffer.selection(), Some((1, 3)));
        assert!(buffer.undo());
        assert_eq!(buffer.channel(0).unwrap(), &[0.25, 0.25, 0.25]);
        assert_eq!(buffer.selection(), Some((1, 3)));
        assert!(!buffer.can_undo());
        assert!(buffer.can_redo());
        assert!(buffer.redo());
        assert_eq!(buffer.channel(0).unwrap(), boosted);
        // A fresh edit clears the redo stack.
        buffer.undo();
        buffer.gain_db(-6.0).unwrap();
        assert!(!buffer.can_redo());
        assert!(buffer.undo_depth() <= MAX_UNDO);
        assert!(!buffer.undo() || buffer.undo_depth() == 0);
    }

    #[test]
    fn normalize_reaches_the_target_peak() {
        let mut buffer = EdisonBuffer::from_mono(48_000, vec![0.1, -0.25, 0.2]).unwrap();
        let gain = buffer.normalize(-6.0).unwrap();
        let target = 10.0_f32.powf(-6.0 / 20.0);
        assert!((buffer.stats().unwrap().peak - target).abs() < 1e-5);
        assert!((gain - 20.0 * (target / 0.25_f32).log10()).abs() < 1e-3);
        assert!(buffer.normalize(3.0).is_err());
        let mut silent = EdisonBuffer::from_mono(48_000, vec![0.0, 0.0]).unwrap();
        assert_eq!(silent.normalize(0.0).unwrap(), 0.0);
    }

    #[test]
    fn fades_change_level_monotonically() {
        let mut buffer = EdisonBuffer::from_mono(48_000, vec![1.0; 100]).unwrap();
        buffer.fade_in(FadeCurve::Linear).unwrap();
        let samples = buffer.channel(0).unwrap();
        assert!(samples[0].abs() < samples[99]);
        assert!(samples.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!((samples[10] - 0.11).abs() < 0.02);

        let mut buffer = EdisonBuffer::from_mono(48_000, vec![1.0; 100]).unwrap();
        buffer.fade_out(FadeCurve::Smooth).unwrap();
        let samples = buffer.channel(0).unwrap();
        assert!(samples[0] > samples[99]);
        assert_eq!(samples[99], 0.0);
        assert_eq!(buffer.undo_depth(), 1);

        let mut buffer = EdisonBuffer::from_mono(48_000, vec![1.0; 100]).unwrap();
        buffer.fade_in(FadeCurve::Logarithmic).unwrap();
        let log = buffer.channel(0).unwrap().to_vec();
        let mut buffer = EdisonBuffer::from_mono(48_000, vec![1.0; 100]).unwrap();
        buffer.fade_in(FadeCurve::Exponential).unwrap();
        let exp = buffer.channel(0).unwrap();
        assert!(exp[25] > log[25]);
    }

    #[test]
    fn reverse_twice_restores_the_samples() {
        let mut buffer = EdisonBuffer::from_stereo(
            48_000,
            vec![1.0, 2.0, 3.0, 4.0],
            vec![-1.0, -2.0, -3.0, -4.0],
        )
        .unwrap();
        buffer.reverse().unwrap();
        assert_eq!(buffer.channel(0).unwrap(), &[4.0, 3.0, 2.0, 1.0]);
        assert_eq!(buffer.channel(1).unwrap(), &[-4.0, -3.0, -2.0, -1.0]);
        buffer.reverse().unwrap();
        assert_eq!(buffer.channel(0).unwrap(), &[1.0, 2.0, 3.0, 4.0]);
        assert_eq!(buffer.channel(1).unwrap(), &[-1.0, -2.0, -3.0, -4.0]);
        // Selection-limited reverse leaves the rest alone.
        buffer.set_selection(1, 3).unwrap();
        buffer.reverse().unwrap();
        assert_eq!(buffer.channel(0).unwrap(), &[1.0, 3.0, 2.0, 4.0]);
    }

    #[test]
    fn silence_gain_and_dc_offset_edit_the_region() {
        let mut buffer = EdisonBuffer::from_mono(48_000, vec![0.5, 0.5, 0.5, 0.5]).unwrap();
        buffer.gain_db(-6.0).unwrap();
        let expected = 0.5 * 10.0_f32.powf(-6.0 / 20.0);
        assert!((buffer.channel(0).unwrap()[0] - expected).abs() < 1e-5);
        assert!(buffer.gain_db(30.0).is_err());

        buffer.set_selection(0, 2).unwrap();
        buffer.silence().unwrap();
        assert_eq!(buffer.channel(0).unwrap()[0], 0.0);
        assert!(buffer.channel(0).unwrap()[3] > 0.1);

        let mut buffer = EdisonBuffer::from_mono(48_000, vec![0.4, 0.6, 0.5, 0.5]).unwrap();
        buffer.remove_dc_offset().unwrap();
        let stats = buffer.stats().unwrap();
        assert!(stats.dc_offset.abs() < 1e-6);
        assert!(stats.peak <= 0.1 + 1e-6);
    }

    #[test]
    fn stats_and_peaks_measure_the_buffer() {
        let mut buffer =
            EdisonBuffer::from_mono(48_000, vec![-0.5, 0.25, 0.25, -0.25, 0.0, 0.5]).unwrap();
        let stats = buffer.stats().unwrap();
        assert_eq!(stats.frames, 6);
        assert!((stats.peak - 0.5).abs() < 1e-6);
        assert!((stats.dc_offset - 0.041_666_7).abs() < 1e-4);

        let peaks = buffer.peaks(3);
        assert_eq!(peaks.len(), 3);
        assert_eq!(peaks[0], (-0.5, 0.25));
        assert_eq!(peaks[2], (0.0, 0.5));
        assert_eq!(buffer.waveform_preview(2).len(), 2);
        assert!(buffer.peaks(0).is_empty());

        buffer.set_selection(0, 2).unwrap();
        assert_eq!(buffer.stats().unwrap().frames, 2);
        let silent = EdisonBuffer::from_mono(48_000, vec![0.0; 4]).unwrap();
        assert_eq!(silent.stats().unwrap().rms_db, -120.0);
    }

    #[test]
    fn wsola_time_stretch_changes_length_and_stays_audible() {
        let source = tone(24_000);
        let mut longer = EdisonBuffer::from_mono(48_000, source.clone()).unwrap();
        longer.time_stretch(2.0, TimeStretchMode::Wsola).unwrap();
        let frames = longer.frames();
        assert_eq!(frames, 48_000);
        assert_eq!(longer.selection(), Some((0, 48_000)));
        let stretched = longer.channel(0).unwrap();
        assert!(stretched.iter().all(|sample| sample.is_finite()));
        let middle = &stretched[8_000..40_000];
        let rms = (middle.iter().map(|s| s * s).sum::<f32>() / middle.len() as f32).sqrt();
        assert!(rms > 0.2, "WSOLA went quiet: rms {rms}");
        // The pitch should stay near 440 Hz: one second has about 880 zero
        // crossings for a 440 Hz sine.
        let crossings = stretched[8_000..]
            .windows(2)
            .filter(|pair| pair[0].signum() != pair[1].signum())
            .count();
        let seconds = (stretched.len() - 8_000) as f32 / 48_000.0;
        let per_second = crossings as f32 / seconds;
        assert!(
            (700.0..=1_100.0).contains(&per_second),
            "pitch drifted: {per_second} crossings per second"
        );

        let mut shorter = EdisonBuffer::from_mono(48_000, source).unwrap();
        shorter.time_stretch(0.5, TimeStretchMode::Wsola).unwrap();
        assert_eq!(shorter.frames(), 12_000);
        assert!(shorter.channel(0).unwrap().iter().any(|s| s.abs() > 0.1));
    }

    #[test]
    fn time_stretch_respects_region_and_resample_mode() {
        let mut buffer = EdisonBuffer::from_mono(48_000, vec![0.5; 400]).unwrap();
        buffer.set_selection(100, 300).unwrap();
        buffer.time_stretch(2.0, TimeStretchMode::Resample).unwrap();
        assert_eq!(buffer.frames(), 600);
        assert_eq!(buffer.selection(), Some((100, 500)));
        assert!(buffer.channel(0).unwrap()[..100].iter().all(|s| *s == 0.5));
        assert!(buffer.channel(0).unwrap()[500..].iter().all(|s| *s == 0.5));
        assert!(buffer.time_stretch(5.0, TimeStretchMode::Wsola).is_err());
        assert!(buffer.time_stretch(0.1, TimeStretchMode::Wsola).is_err());

        let stretched = resample_linear(&[0.0, 1.0, 0.0], 5);
        assert_eq!(stretched.len(), 5);
        assert!((stretched[1] - 0.6).abs() < 1e-6);
        assert!((stretched[2] - 0.8).abs() < 1e-6);
        assert!(stretched.iter().all(|s| s.is_finite()));
    }

    #[test]
    fn wav_round_trip_preserves_pcm16_and_pcm24_samples() {
        let source = EdisonBuffer::from_stereo(
            48_000,
            vec![0.0, 0.5, -0.5, 1.0],
            vec![0.25, -0.25, 0.0, -1.0],
        )
        .unwrap();
        for depth in [WavDepth::Pcm16, WavDepth::Pcm24] {
            let bytes = source.to_wav_bytes(depth).unwrap();
            assert_eq!(&bytes[..4], b"RIFF");
            assert_eq!(&bytes[8..12], b"WAVE");
            assert_eq!(&bytes[12..16], b"fmt ");
            let riff_len = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
            assert_eq!(riff_len as usize, bytes.len() - 8);
            let bits = u16::from_le_bytes([bytes[34], bytes[35]]);
            assert_eq!(bits, if depth == WavDepth::Pcm16 { 16 } else { 24 });
            let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
            assert_eq!(channels, 2);
            let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
            assert_eq!(rate, 48_000);
            let data_len = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]);
            let width = usize::from(bits / 8);
            assert_eq!(data_len as usize, 4 * 2 * width);

            let decoded = EdisonBuffer::from_wav_bytes(&bytes).unwrap();
            assert_eq!(decoded.sample_rate(), 48_000);
            assert_eq!(decoded.channel_count(), 2);
            assert_eq!(decoded.frames(), 4);
            let tolerance = if depth == WavDepth::Pcm16 { 1e-4 } else { 1e-6 };
            for channel in 0..2 {
                for (got, want) in decoded
                    .channel(channel)
                    .unwrap()
                    .iter()
                    .zip(source.channel(channel).unwrap())
                {
                    assert!((got - want).abs() < tolerance, "{got} vs {want}");
                }
            }
        }
        assert_eq!(
            EdisonBuffer::from_mono(48_000, vec![0.1; 3])
                .unwrap()
                .to_wav_bytes(WavDepth::Pcm16)
                .unwrap()
                .len(),
            44 + 3 * 2
        );
    }

    #[test]
    fn wav_decoder_rejects_bad_input() {
        assert!(EdisonBuffer::from_wav_bytes(b"not a wave").is_err());
        let mut bytes = EdisonBuffer::from_mono(48_000, vec![0.1; 3])
            .unwrap()
            .to_wav_bytes(WavDepth::Pcm16)
            .unwrap();
        bytes.truncate(20);
        assert!(EdisonBuffer::from_wav_bytes(&bytes).is_err());
        let mut empty = EdisonBuffer::new(48_000, 1).unwrap();
        assert_eq!(
            empty.to_wav_bytes(WavDepth::Pcm16).err(),
            Some(StockError::Empty)
        );
        assert_eq!(empty.stats().err(), Some(StockError::Empty));
        assert_eq!(empty.reverse().err(), Some(StockError::Empty));
    }

    #[test]
    fn fade_curve_shapes_are_bounded() {
        for curve in [
            FadeCurve::Linear,
            FadeCurve::Logarithmic,
            FadeCurve::Exponential,
            FadeCurve::Smooth,
        ] {
            assert_eq!(curve.shape(0.0), 0.0);
            assert!((curve.shape(1.0) - 1.0).abs() < 1e-6);
            assert!(curve.shape(0.5) > 0.0 && curve.shape(0.5) < 1.0);
            assert_eq!(curve.shape(-1.0), 0.0);
            assert_eq!(curve.shape(2.0), 1.0);
        }
        let mut buffer = EdisonBuffer::from_mono(48_000, ramp(8)).unwrap();
        buffer.fade_in(FadeCurve::Linear).unwrap();
        assert_eq!(buffer.undo_depth(), 1, "fade in leaves one undo step");
    }
}
