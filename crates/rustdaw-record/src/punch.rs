//! Punch in/out recording.
//!
//! The reference names punch markers with `PunchIn` and `PunchOut`, shows
//! `Punches` on the playlist marker bar and can render `Background punches`.
//! There is no punch RTTI class, so the range lives in the marker layer and
//! the recorder switch is sample-accurate. See
//! `docs/re-notes/10-audio-recording.md` section 3.

use rustdaw_engine::AudioBlock;

use crate::recorder::Recorder;
use crate::RecordError;

/// A punch range on the timeline, in samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PunchRange {
    in_sample: i64,
    out_sample: i64,
}

impl PunchRange {
    /// Create a range. The in point must come before the out point.
    pub fn new(in_sample: i64, out_sample: i64) -> Result<Self, RecordError> {
        if in_sample < 0 || out_sample <= in_sample {
            return Err(RecordError::InvalidRange {
                start: in_sample,
                end: out_sample,
            });
        }
        Ok(Self {
            in_sample,
            out_sample,
        })
    }

    /// Punch-in sample.
    pub const fn in_sample(&self) -> i64 {
        self.in_sample
    }

    /// Punch-out sample.
    pub const fn out_sample(&self) -> i64 {
        self.out_sample
    }

    /// True when the range contains the sample.
    pub const fn contains(&self, sample: i64) -> bool {
        self.in_sample <= sample && sample < self.out_sample
    }

    /// True when the half-open block `start..end` overlaps the range.
    pub const fn overlaps(&self, start: i64, end: i64) -> bool {
        start < self.out_sample && end > self.in_sample
    }
}

/// What one processed block did at a punch boundary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PunchAction {
    /// The block crossed the punch-in point and opened takes.
    pub started: bool,
    /// The block crossed the punch-out point and closed takes.
    pub stopped: bool,
}

/// A recorder that follows a punch range.
#[derive(Clone, Debug)]
pub struct PunchRecorder {
    recorder: Recorder,
    range: Option<PunchRange>,
    enabled: bool,
}

impl PunchRecorder {
    /// Wrap a recorder with punch disabled.
    pub fn new(recorder: Recorder) -> Self {
        Self {
            recorder,
            range: None,
            enabled: false,
        }
    }

    /// The wrapped recorder.
    pub const fn recorder(&self) -> &Recorder {
        &self.recorder
    }

    /// The wrapped recorder.
    pub fn recorder_mut(&mut self) -> &mut Recorder {
        &mut self.recorder
    }

    /// Current punch range.
    pub const fn range(&self) -> Option<PunchRange> {
        self.range
    }

    /// Set or clear the punch range.
    pub fn set_range(&mut self, range: Option<PunchRange>) {
        self.range = range;
    }

    /// True when punch recording is enabled.
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Enable or disable punch recording.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Process one block at a timeline position.
    ///
    /// With punch off this passes a running take straight through. With punch
    /// on it opens takes at the in point, copies only the frames inside the
    /// range and closes the takes at the out point. A block can contain both
    /// boundaries.
    pub fn process(
        &mut self,
        position: i64,
        blocks: &[(u32, &AudioBlock)],
    ) -> Result<PunchAction, RecordError> {
        let mut action = PunchAction::default();
        if !self.enabled || self.range.is_none() {
            if self.recorder.recording() {
                self.recorder.process(blocks)?;
            }
            return Ok(action);
        }
        let range = self.range.expect("range checked above");
        let block_end = blocks
            .iter()
            .map(|(_, block)| position + block.frames() as i64)
            .max()
            .unwrap_or(position);

        if !self.recorder.recording() {
            if range.in_sample < position || range.in_sample >= block_end {
                return Ok(action);
            }
            self.recorder.start(range.in_sample)?;
            action.started = true;
        }

        let start = position.max(range.in_sample);
        let end = block_end.min(range.out_sample);
        if end > start {
            let mut windows: Vec<(u32, AudioBlock)> = Vec::new();
            for (track, block) in blocks {
                let block_stop = position + block.frames() as i64;
                let window_start = start.max(position);
                let window_stop = end.min(block_stop);
                if window_stop <= window_start {
                    continue;
                }
                let offset = (window_start - position) as usize;
                let frames = (window_stop - window_start) as usize;
                windows.push((*track, window(block, offset, frames)?));
            }
            let sources: Vec<(u32, &AudioBlock)> = windows
                .iter()
                .map(|(track, block)| (*track, block))
                .collect();
            self.recorder.process(&sources)?;
        }

        if block_end >= range.out_sample {
            if self.recorder.recording() {
                self.recorder.stop(range.out_sample)?;
            }
            action.stopped = true;
        }
        Ok(action)
    }
}

fn window(block: &AudioBlock, offset: usize, frames: usize) -> Result<AudioBlock, RecordError> {
    if offset + frames > block.frames() {
        return Err(RecordError::WindowOutsideBlock {
            offset,
            frames,
            block_frames: block.frames(),
        });
    }
    let mut output = AudioBlock::new(block.channels(), frames)?;
    for channel in 0..block.channels() {
        output
            .channel_mut(channel)
            .copy_from_slice(&block.channel(channel)[offset..offset + frames]);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorder::{BitDepth, RecordFormat, RecordOptions};

    fn mono(value: f32, frames: usize) -> AudioBlock {
        AudioBlock::filled(1, frames, value).unwrap()
    }

    fn recorder() -> Recorder {
        let format = RecordFormat::new(1, 48_000, BitDepth::F32).unwrap();
        let mut recorder = Recorder::new(format, RecordOptions::default());
        recorder.arm(1, "Guitar").unwrap();
        recorder
    }

    #[test]
    fn punch_records_only_inside_the_range() {
        let mut punch = PunchRecorder::new(recorder());
        punch.set_range(Some(PunchRange::new(3, 6).unwrap()));
        punch.set_enabled(true);
        let block = mono(1.0, 8);
        let action = punch.process(0, &[(1, &block)]).unwrap();
        assert!(action.started && action.stopped);
        let take = punch.recorder().takes().first().unwrap();
        assert_eq!(take.start_sample(), 3);
        assert_eq!(take.end_sample(), Some(6));
        assert_eq!(take.frames(), 3);
        assert_eq!(take.channel(0), &[1.0, 1.0, 1.0]);
    }

    #[test]
    fn punch_starts_mid_block() {
        let mut punch = PunchRecorder::new(recorder());
        punch.set_range(Some(PunchRange::new(10, 20).unwrap()));
        punch.set_enabled(true);
        let early = mono(0.5, 8);
        assert_eq!(
            punch.process(0, &[(1, &early)]).unwrap(),
            PunchAction::default()
        );
        let crossing = mono(0.5, 8);
        let action = punch.process(8, &[(1, &crossing)]).unwrap();
        assert!(action.started);
        assert!(!action.stopped);
        let take = punch.recorder().takes().first().unwrap();
        assert_eq!(take.start_sample(), 10);
        assert_eq!(take.frames(), 6);
    }

    #[test]
    fn punch_stops_on_a_later_block() {
        let mut punch = PunchRecorder::new(recorder());
        punch.set_range(Some(PunchRange::new(4, 13).unwrap()));
        punch.set_enabled(true);
        let first = mono(1.0, 8);
        let one = punch.process(0, &[(1, &first)]).unwrap();
        assert!(one.started && !one.stopped);
        let second = mono(1.0, 8);
        let two = punch.process(8, &[(1, &second)]).unwrap();
        assert!(!two.started && two.stopped);
        let take = punch.recorder().takes().first().unwrap();
        assert_eq!(take.start_sample(), 4);
        assert_eq!(take.end_sample(), Some(13));
        assert_eq!(take.frames(), 9);
    }

    #[test]
    fn disabled_punch_does_not_start() {
        let mut punch = PunchRecorder::new(recorder());
        punch.set_range(Some(PunchRange::new(0, 4).unwrap()));
        let block = mono(1.0, 4);
        let action = punch.process(0, &[(1, &block)]).unwrap();
        assert_eq!(action, PunchAction::default());
        assert!(punch.recorder().takes().is_empty());
    }

    #[test]
    fn manual_recording_passes_through_when_punch_is_off() {
        let mut punch = PunchRecorder::new(recorder());
        punch.recorder_mut().start(0).unwrap();
        let block = mono(0.25, 4);
        punch.process(0, &[(1, &block)]).unwrap();
        punch.recorder_mut().stop(4).unwrap();
        let take = punch.recorder().takes().first().unwrap();
        assert_eq!(take.frames(), 4);
        assert_eq!(take.start_sample(), 0);
    }

    #[test]
    fn range_must_run_forwards() {
        assert_eq!(
            PunchRange::new(4, 4),
            Err(RecordError::InvalidRange { start: 4, end: 4 })
        );
        assert_eq!(
            PunchRange::new(-1, 4),
            Err(RecordError::InvalidRange { start: -1, end: 4 })
        );
        let range = PunchRange::new(2, 9).unwrap();
        assert!(range.contains(2));
        assert!(range.contains(8));
        assert!(!range.contains(9));
        assert!(range.overlaps(0, 3));
        assert!(!range.overlaps(9, 12));
    }
}
