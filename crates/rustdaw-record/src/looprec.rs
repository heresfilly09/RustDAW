//! Loop recording and take comping.
//!
//! The reference has `TMidiLoopRecorder` (120 bytes, unit `LiveRec.MidiLoopRec`)
//! for MIDI, and the audio recorder keeps a take list with the
//! `Group loop recorded takes` and `Ignore silent takes` options. The audio
//! comp itself is a playlist workflow over those takes; no comp class appears
//! in the RTTI map. See `docs/re-notes/10-audio-recording.md` section 4.

use rustdaw_engine::AudioBlock;

use crate::recorder::{Recorder, Take};
use crate::RecordError;

/// A loop range on the timeline, in samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopRange {
    start_sample: i64,
    end_sample: i64,
}

impl LoopRange {
    /// Create a loop range. The start must come before the end.
    pub fn new(start_sample: i64, end_sample: i64) -> Result<Self, RecordError> {
        if start_sample < 0 || end_sample <= start_sample {
            return Err(RecordError::InvalidRange {
                start: start_sample,
                end: end_sample,
            });
        }
        Ok(Self {
            start_sample,
            end_sample,
        })
    }

    /// First sample of the loop.
    pub const fn start_sample(&self) -> i64 {
        self.start_sample
    }

    /// Sample after the last sample of the loop.
    pub const fn end_sample(&self) -> i64 {
        self.end_sample
    }
}

/// What one processed block did at the loop point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoopAction {
    /// The block opened a take pass.
    pub started: bool,
    /// The block closed the pass at the loop end.
    pub finished: bool,
    /// Index into `passes` when the pass closed.
    pub pass: Option<usize>,
}

/// A recorder that records one take pass per loop.
#[derive(Clone, Debug)]
pub struct LoopRecorder {
    recorder: Recorder,
    range: Option<LoopRange>,
    enabled: bool,
    group_takes: bool,
    passes: Vec<Vec<u64>>,
}

impl LoopRecorder {
    /// Wrap a recorder with loop recording disabled.
    pub fn new(recorder: Recorder) -> Self {
        Self {
            recorder,
            range: None,
            enabled: false,
            group_takes: true,
            passes: Vec::new(),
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

    /// Current loop range.
    pub const fn range(&self) -> Option<LoopRange> {
        self.range
    }

    /// Set or clear the loop range.
    pub fn set_range(&mut self, range: Option<LoopRange>) {
        self.range = range;
    }

    /// True when loop recording is enabled.
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Enable or disable loop recording.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// True when the takes of one pass are grouped.
    pub const fn group_takes(&self) -> bool {
        self.group_takes
    }

    /// Group or ungroup the takes of one loop pass.
    pub fn set_group_takes(&mut self, group: bool) {
        self.group_takes = group;
    }

    /// Take ids for every finished pass, oldest first.
    pub fn passes(&self) -> &[Vec<u64>] {
        &self.passes
    }

    /// Process one block at a timeline position.
    ///
    /// The caller splits the transport at the loop end. When a block crosses
    /// the loop start or end, only the frames inside the loop are recorded.
    pub fn process(
        &mut self,
        position: i64,
        blocks: &[(u32, &AudioBlock)],
    ) -> Result<LoopAction, RecordError> {
        let mut action = LoopAction::default();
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
        if position >= range.end_sample || block_end <= range.start_sample {
            return Ok(action);
        }
        if !self.recorder.recording() {
            self.recorder.start(position.max(range.start_sample))?;
            action.started = true;
        }
        let start = position.max(range.start_sample);
        let end = block_end.min(range.end_sample);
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
                windows.push((*track, crate::copy_window(block, offset, frames)?));
            }
            let sources: Vec<(u32, &AudioBlock)> = windows
                .iter()
                .map(|(track, block)| (*track, block))
                .collect();
            self.recorder.process(&sources)?;
        }
        if block_end >= range.end_sample {
            let ids = self.recorder.stop(range.end_sample)?;
            action.finished = true;
            if !ids.is_empty() {
                if self.group_takes {
                    self.passes.push(ids);
                    action.pass = Some(self.passes.len() - 1);
                } else {
                    action.pass = Some(self.passes.len());
                    for id in ids {
                        self.passes.push(vec![id]);
                    }
                }
            }
        }
        Ok(action)
    }
}

/// One comp segment: a half-open range on one track that plays one take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompSegment {
    /// First sample.
    pub start_sample: i64,
    /// Sample after the last one.
    pub end_sample: i64,
    /// Take that plays in the range.
    pub take_id: u64,
}

impl CompSegment {
    /// True when the sample is in the segment.
    pub const fn contains(&self, sample: i64) -> bool {
        self.start_sample <= sample && sample < self.end_sample
    }
}

/// One track in a comp set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompTrack {
    track: u32,
    segments: Vec<CompSegment>,
    default_take: Option<u64>,
}

impl CompTrack {
    /// Playlist track.
    pub const fn track(&self) -> u32 {
        self.track
    }

    /// Segments in timeline order.
    pub fn segments(&self) -> &[CompSegment] {
        &self.segments
    }

    /// Selected default take, or `None` to use the latest take.
    pub const fn default_take(&self) -> Option<u64> {
        self.default_take
    }
}

/// The comp selections of a take stack.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompSet {
    tracks: Vec<CompTrack>,
}

impl CompSet {
    /// Create an empty comp set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Segments for one track.
    pub fn segments(&self, track: u32) -> &[CompSegment] {
        self.track(track).map_or(&[], |item| item.segments())
    }

    /// Select a default take for a track. `None` restores the latest take.
    pub fn set_default_take(
        &mut self,
        recorder: &Recorder,
        track: u32,
        take_id: Option<u64>,
    ) -> Result<(), RecordError> {
        if let Some(id) = take_id {
            check_take(recorder, track, id)?;
        }
        self.ensure(track, |item| {
            item.default_take = take_id;
        });
        Ok(())
    }

    /// Make one take play from `start` to `end` on a track.
    pub fn set_take(
        &mut self,
        recorder: &Recorder,
        track: u32,
        start: i64,
        end: i64,
        take_id: u64,
    ) -> Result<(), RecordError> {
        if start >= end {
            return Err(RecordError::InvalidRange { start, end });
        }
        check_take(recorder, track, take_id)?;
        let item = self.track_mut(track);
        if item
            .segments
            .iter()
            .any(|segment| segment.start_sample < end && start < segment.end_sample)
        {
            return Err(RecordError::CompOverlap { track, start });
        }
        item.segments.push(CompSegment {
            start_sample: start,
            end_sample: end,
            take_id,
        });
        item.segments.sort_by_key(|segment| segment.start_sample);
        Ok(())
    }

    /// Remove every segment that overlaps `start..end`.
    pub fn clear(&mut self, track: u32, start: i64, end: i64) {
        if let Some(item) = self.tracks.iter_mut().find(|item| item.track == track) {
            item.segments
                .retain(|segment| !(segment.start_sample < end && start < segment.end_sample));
        }
    }

    /// The take that plays at a sample: a segment first, then the selected
    /// default, then the latest take on the track.
    pub fn take_at(&self, recorder: &Recorder, track: u32, sample: i64) -> Option<u64> {
        if let Some(item) = self.track(track) {
            if let Some(segment) = item
                .segments
                .iter()
                .find(|segment| segment.contains(sample))
            {
                return Some(segment.take_id);
            }
            if item.default_take.is_some() {
                return item.default_take;
            }
        }
        recorder.takes_for(track).last().map(Take::id)
    }

    /// Render one comp block from the take stack.
    pub fn render(
        &self,
        recorder: &Recorder,
        track: u32,
        start: i64,
        frames: usize,
    ) -> Result<AudioBlock, RecordError> {
        let channels = recorder.format().channels;
        let mut output = AudioBlock::new(channels, frames)?;
        for offset in 0..frames {
            let sample = start + offset as i64;
            let Some(id) = self.take_at(recorder, track, sample) else {
                continue;
            };
            let Some(take) = recorder.take(id) else {
                continue;
            };
            let source = sample - take.start_sample();
            if source < 0 || source as usize >= take.frames() {
                continue;
            }
            for channel in 0..channels.min(take.channels()) {
                output.channel_mut(channel)[offset] = take.channel(channel)[source as usize];
            }
        }
        Ok(output)
    }

    fn track(&self, track: u32) -> Option<&CompTrack> {
        self.tracks.iter().find(|item| item.track == track)
    }

    fn track_mut(&mut self, track: u32) -> &mut CompTrack {
        if !self.tracks.iter().any(|item| item.track == track) {
            self.tracks.push(CompTrack {
                segments: Vec::new(),
                default_take: None,
                track,
            });
        }
        self.tracks
            .iter_mut()
            .find(|item| item.track == track)
            .expect("track was just inserted")
    }

    fn ensure(&mut self, track: u32, update: impl FnOnce(&mut CompTrack)) {
        update(self.track_mut(track));
    }
}

fn check_take(recorder: &Recorder, track: u32, take_id: u64) -> Result<(), RecordError> {
    let take = recorder
        .take(take_id)
        .ok_or(RecordError::UnknownTake(take_id))?;
    if take.track() != track {
        return Err(RecordError::TakeTrackMismatch { take_id, track });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorder::{BitDepth, RecordFormat, RecordOptions};

    fn mono(value: f32, frames: usize) -> AudioBlock {
        AudioBlock::filled(1, frames, value).unwrap()
    }

    fn recorder(options: RecordOptions) -> Recorder {
        let format = RecordFormat::new(1, 48_000, BitDepth::F32).unwrap();
        let mut recorder = Recorder::new(format, options);
        recorder.arm(1, "Guitar").unwrap();
        recorder
    }

    #[test]
    fn loop_records_one_pass_per_repeat() {
        let mut looper = LoopRecorder::new(recorder(RecordOptions::default()));
        looper.set_range(Some(LoopRange::new(0, 4).unwrap()));
        looper.set_enabled(true);
        let block = mono(0.5, 4);
        let first = looper.process(0, &[(1, &block)]).unwrap();
        assert!(first.started && first.finished);
        assert_eq!(first.pass, Some(0));
        let second = looper.process(0, &[(1, &block)]).unwrap();
        assert!(second.started && second.finished);
        assert_eq!(second.pass, Some(1));
        assert_eq!(looper.passes().len(), 2);
        assert_eq!(looper.passes()[0].len(), 1);
        let names: Vec<&str> = looper.recorder().takes().iter().map(Take::name).collect();
        assert_eq!(names, ["Guitar (Take 1)", "Guitar (Take 2)"]);
        assert!(looper.group_takes());
    }

    #[test]
    fn loop_trims_to_the_range() {
        let mut looper = LoopRecorder::new(recorder(RecordOptions::default()));
        looper.set_range(Some(LoopRange::new(2, 6).unwrap()));
        looper.set_enabled(true);
        let block = mono(1.0, 8);
        let action = looper.process(0, &[(1, &block)]).unwrap();
        assert!(action.started && action.finished);
        let take = looper.recorder().takes().first().unwrap();
        assert_eq!(take.start_sample(), 2);
        assert_eq!(take.end_sample(), Some(6));
        assert_eq!(take.frames(), 4);
    }

    #[test]
    fn silent_loop_makes_no_take_or_group() {
        let options = RecordOptions {
            ignore_silent_takes: true,
            ..RecordOptions::default()
        };
        let mut looper = LoopRecorder::new(recorder(options));
        looper.set_range(Some(LoopRange::new(0, 4).unwrap()));
        looper.set_enabled(true);
        let block = mono(0.0, 4);
        let action = looper.process(0, &[(1, &block)]).unwrap();
        assert!(action.finished);
        assert_eq!(action.pass, None);
        assert!(looper.recorder().takes().is_empty());
        assert!(looper.passes().is_empty());
    }

    #[test]
    fn ungrouped_passes_keep_one_entry_per_take() {
        let format = RecordFormat::new(1, 48_000, BitDepth::F32).unwrap();
        let mut recorder = Recorder::new(format, RecordOptions::default());
        recorder.arm(1, "A").unwrap();
        recorder.arm(2, "B").unwrap();
        let mut looper = LoopRecorder::new(recorder);
        looper.set_range(Some(LoopRange::new(0, 2).unwrap()));
        looper.set_enabled(true);
        looper.set_group_takes(false);
        let block = mono(1.0, 2);
        let action = looper.process(0, &[(1, &block), (2, &block)]).unwrap();
        assert_eq!(action.pass, Some(0));
        assert_eq!(looper.passes().len(), 2);
        assert!(looper.passes().iter().all(|pass| pass.len() == 1));
    }

    #[test]
    fn blocks_outside_the_loop_do_not_start() {
        let mut looper = LoopRecorder::new(recorder(RecordOptions::default()));
        looper.set_range(Some(LoopRange::new(8, 12).unwrap()));
        looper.set_enabled(true);
        let block = mono(1.0, 4);
        let action = looper.process(0, &[(1, &block)]).unwrap();
        assert_eq!(action, LoopAction::default());
        assert!(looper.recorder().takes().is_empty());
    }

    fn two_pass_takes() -> Recorder {
        let mut looper = LoopRecorder::new(recorder(RecordOptions::default()));
        looper.set_range(Some(LoopRange::new(0, 4).unwrap()));
        looper.set_enabled(true);
        let one = mono(0.1, 4);
        looper.process(0, &[(1, &one)]).unwrap();
        let two = mono(0.2, 4);
        looper.process(0, &[(1, &two)]).unwrap();
        looper.recorder().clone()
    }

    #[test]
    fn comp_uses_latest_take_until_a_segment_selects_one() {
        let recorder = two_pass_takes();
        let first = recorder.takes()[0].id();
        let second = recorder.takes()[1].id();
        let mut comp = CompSet::new();
        assert_eq!(comp.take_at(&recorder, 1, 0), Some(second));
        comp.set_take(&recorder, 1, 1, 3, first).unwrap();
        assert_eq!(comp.take_at(&recorder, 1, 0), Some(second));
        assert_eq!(comp.take_at(&recorder, 1, 1), Some(first));
        assert_eq!(comp.take_at(&recorder, 1, 2), Some(first));
        assert_eq!(comp.take_at(&recorder, 1, 3), Some(second));
        let block = comp.render(&recorder, 1, 0, 4).unwrap();
        assert_eq!(block.channel(0), &[0.2, 0.1, 0.1, 0.2]);
    }

    #[test]
    fn comp_rejects_bad_segments_and_tracks() {
        let recorder = two_pass_takes();
        let first = recorder.takes()[0].id();
        let mut comp = CompSet::new();
        comp.set_take(&recorder, 1, 0, 2, first).unwrap();
        assert_eq!(
            comp.set_take(&recorder, 1, 1, 3, first),
            Err(RecordError::CompOverlap { track: 1, start: 1 })
        );
        assert_eq!(
            comp.set_take(&recorder, 2, 0, 2, first),
            Err(RecordError::TakeTrackMismatch {
                take_id: first,
                track: 2
            })
        );
        assert_eq!(
            comp.set_take(&recorder, 1, 3, 3, first),
            Err(RecordError::InvalidRange { start: 3, end: 3 })
        );
        comp.clear(1, 0, 2);
        assert!(comp.segments(1).is_empty());
    }
}
