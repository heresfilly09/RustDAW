//! The playlist aggregate and its editing operations.
//!
//! `TPLArrangement` is 138400 bytes with no virtual slots. Its track array
//! uses `TPLTrackInfo` (276 bytes) and `TPLTrackInfo_LiveCache` (8 bytes).
//! The model keeps the parts the reference exposes: ordered tracks, pattern
//! and audio clips, automation clips, markers and regions, and the Song /
//! Pattern playback switch.
//!
//! See `09-playlist.md` for the evidence table.

use rustdaw_sequencer::{Note, Pattern, PatternBank, Tick, BAR_TICKS};

use crate::{
    automation::AutomationClip,
    clip::PlaylistClip,
    marker::{Marker, Region},
    mode::{PlayMode, PlaylistEvent},
    time_sig::{TimeSigChange, TimeSigMap, TimeSignature},
    track::Track,
    PlaylistError,
};

/// A playlist: tracks, clips, automation, markers and regions.
#[derive(Clone, Debug, PartialEq)]
pub struct Playlist {
    tracks: Vec<Track>,
    clips: Vec<PlaylistClip>,
    automations: Vec<AutomationClip>,
    markers: Vec<Marker>,
    regions: Vec<Region>,
    time_sigs: TimeSigMap,
    mode: PlayMode,
    pattern: u32,
    next_clip_id: u64,
    next_automation_id: u64,
}

impl Default for Playlist {
    fn default() -> Self {
        Self::new()
    }
}

impl Playlist {
    /// Start with no tracks or clips. Pattern mode uses pattern 1 and 4/4 by
    /// default.
    pub fn new() -> Self {
        Self {
            tracks: Vec::new(),
            clips: Vec::new(),
            automations: Vec::new(),
            markers: Vec::new(),
            regions: Vec::new(),
            time_sigs: TimeSigMap::default(),
            mode: PlayMode::Pattern,
            pattern: 1,
            next_clip_id: 1,
            next_automation_id: 1,
        }
    }

    /// Tracks in display order.
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// One track by id.
    pub fn track(&self, id: u32) -> Option<&Track> {
        self.tracks.iter().find(|track| track.id == id)
    }

    /// One track by id, for editing its controls.
    pub fn track_mut(&mut self, id: u32) -> Option<&mut Track> {
        self.tracks.iter_mut().find(|track| track.id == id)
    }

    /// Add a track with the lowest free id. This follows the reference empty
    /// track rule.
    pub fn add_track(&mut self, name: impl Into<String>) -> Result<u32, PlaylistError> {
        let mut id = 1;
        while self.track(id).is_some() {
            id += 1;
        }
        self.tracks.push(Track::new(id, name)?);
        Ok(id)
    }

    /// Remove a track and every clip and automation clip on it.
    pub fn remove_track(&mut self, id: u32) -> Option<Track> {
        let index = self.tracks.iter().position(|track| track.id == id)?;
        let track = self.tracks.remove(index);
        self.clips.retain(|clip| clip.track != id);
        self.automations.retain(|clip| clip.track != id);
        Some(track)
    }

    /// Move a track to a new display position.
    pub fn move_track(&mut self, id: u32, to: usize) -> Result<(), PlaylistError> {
        if to >= self.tracks.len() {
            return Err(PlaylistError::InvalidTrack(to as u32));
        }
        let from = self
            .tracks
            .iter()
            .position(|track| track.id == id)
            .ok_or(PlaylistError::InvalidTrack(id))?;
        let track = self.tracks.remove(from);
        self.tracks.insert(to, track);
        Ok(())
    }

    /// Clips in insertion order.
    pub fn clips(&self) -> &[PlaylistClip] {
        &self.clips
    }

    /// One clip by id.
    pub fn clip(&self, id: u64) -> Option<&PlaylistClip> {
        self.clips.iter().find(|clip| clip.id == id)
    }

    /// One clip by id, for editing. Call `validate` after a raw edit.
    pub fn clip_mut(&mut self, id: u64) -> Option<&mut PlaylistClip> {
        self.clips.iter_mut().find(|clip| clip.id == id)
    }

    /// Clips on one track, in insertion order.
    pub fn clips_on(&self, track: u32) -> Vec<&PlaylistClip> {
        self.clips
            .iter()
            .filter(|clip| clip.track == track)
            .collect()
    }

    /// Add a clip. The playlist assigns the id.
    pub fn add_clip(&mut self, mut clip: PlaylistClip) -> Result<u64, PlaylistError> {
        if self.track(clip.track).is_none() {
            return Err(PlaylistError::InvalidTrack(clip.track));
        }
        clip.validate()?;
        let id = self.next_clip_id;
        clip.id = id;
        self.check_overlap(&clip, None)?;
        self.next_clip_id = self.next_clip_id.saturating_add(1);
        self.clips.push(clip);
        Ok(id)
    }

    /// Remove one clip.
    pub fn remove_clip(&mut self, id: u64) -> Option<PlaylistClip> {
        let index = self.clips.iter().position(|clip| clip.id == id)?;
        Some(self.clips.remove(index))
    }

    /// Move a clip to a track and start tick.
    pub fn move_clip(&mut self, id: u64, track: u32, start: Tick) -> Result<(), PlaylistError> {
        if self.track(track).is_none() {
            return Err(PlaylistError::InvalidTrack(track));
        }
        let index = self.clip_index(id)?;
        let mut clip = self.clips[index].clone();
        clip.track = track;
        clip.start = start;
        clip.validate()?;
        self.check_overlap(&clip, Some(id))?;
        self.clips[index] = clip;
        Ok(())
    }

    /// Change the visible start, length and source offset of a clip.
    pub fn trim_clip(
        &mut self,
        id: u64,
        start: Tick,
        length: Tick,
        offset: Tick,
    ) -> Result<(), PlaylistError> {
        let index = self.clip_index(id)?;
        let mut clip = self.clips[index].clone();
        clip.start = start;
        clip.length = length;
        clip.offset = offset;
        clip.validate()?;
        self.check_overlap(&clip, Some(id))?;
        self.clips[index] = clip;
        Ok(())
    }

    /// Change the source offset without moving the clip.
    pub fn slip_clip(&mut self, id: u64, delta: Tick) -> Result<(), PlaylistError> {
        let index = self.clip_index(id)?;
        let offset = self.clips[index].offset.saturating_add(delta);
        if offset < 0 {
            return Err(PlaylistError::InvalidTick(offset));
        }
        self.clips[index].offset = offset;
        Ok(())
    }

    /// Set the clip fade lengths.
    pub fn set_fades(
        &mut self,
        id: u64,
        fade_in: Tick,
        fade_out: Tick,
    ) -> Result<(), PlaylistError> {
        let index = self.clip_index(id)?;
        let mut clip = self.clips[index].clone();
        clip.fades.fade_in = fade_in;
        clip.fades.fade_out = fade_out;
        clip.validate()?;
        self.clips[index] = clip;
        Ok(())
    }

    /// Split a clip at a tick inside it. Returns the left and right ids.
    pub fn split_clip(&mut self, id: u64, at: Tick) -> Result<(u64, u64), PlaylistError> {
        let index = self.clip_index(id)?;
        let original = self.clips[index].clone();
        if at <= original.start || at >= original.end() {
            return Err(PlaylistError::InvalidRange {
                start: original.start,
                end: original.end(),
            });
        }
        let right_id = self.next_clip_id;
        let original_end = original.end();
        let mut left = original.clone();
        let mut right = original.clone();
        left.length = at - left.start;
        left.fades.fade_in = left.fades.fade_in.min(left.length);
        left.fades.fade_out = 0;
        right.id = right_id;
        right.start = at;
        right.length = original_end - at;
        right.offset = right.offset.saturating_add(at - original.start);
        right.fades.fade_in = 0;
        right.fades.fade_out = right.fades.fade_out.min(right.length);
        left.validate()?;
        right.validate()?;
        self.clips[index] = left;
        self.clips.push(right);
        self.next_clip_id = self.next_clip_id.saturating_add(1);
        Ok((id, right_id))
    }

    /// Duplicate a clip to a track and start tick.
    pub fn duplicate_clip(
        &mut self,
        id: u64,
        track: u32,
        start: Tick,
    ) -> Result<u64, PlaylistError> {
        if self.track(track).is_none() {
            return Err(PlaylistError::InvalidTrack(track));
        }
        let source = self.clip(id).ok_or(PlaylistError::UnknownClip(id))?.clone();
        let mut copy = source;
        copy.id = self.next_clip_id;
        copy.track = track;
        copy.start = start;
        copy.validate()?;
        self.check_overlap(&copy, None)?;
        self.next_clip_id = self.next_clip_id.saturating_add(1);
        let new_id = copy.id;
        self.clips.push(copy);
        Ok(new_id)
    }

    /// Merge two adjacent clips that read the same source. The left clip
    /// keeps its properties and length grows by the right clip.
    pub fn merge_clips(&mut self, left: u64, right: u64) -> Result<(), PlaylistError> {
        if left == right {
            return Err(PlaylistError::UnknownClip(right));
        }
        let left_index = self.clip_index(left)?;
        let right_index = self.clip_index(right)?;
        let left_clip = self.clips[left_index].clone();
        let right_clip = self.clips[right_index].clone();
        if left_clip.track != right_clip.track
            || !left_clip.kind.same_source(right_clip.kind)
            || left_clip.end() != right_clip.start
        {
            return Err(PlaylistError::InvalidRange {
                start: left_clip.start,
                end: right_clip.start,
            });
        }
        let length = left_clip.length.saturating_add(right_clip.length);
        let fade_out = right_clip
            .fades
            .fade_out
            .min(length.saturating_sub(left_clip.fades.fade_in));
        let merged = &mut self.clips[left_index];
        merged.length = length;
        merged.fades.fade_out = fade_out;
        self.clips.remove(right_index);
        Ok(())
    }

    /// Exclusive end of the last clip.
    pub fn song_end(&self) -> Tick {
        self.clips.iter().map(PlaylistClip::end).max().unwrap_or(0)
    }

    /// Automation clips.
    pub fn automations(&self) -> &[AutomationClip] {
        &self.automations
    }

    /// One automation clip by id.
    pub fn automation(&self, id: u64) -> Option<&AutomationClip> {
        self.automations.iter().find(|clip| clip.id == id)
    }

    /// One automation clip by id, for point editing.
    pub fn automation_mut(&mut self, id: u64) -> Option<&mut AutomationClip> {
        self.automations.iter_mut().find(|clip| clip.id == id)
    }

    /// Automation clips on one track.
    pub fn automations_on(&self, track: u32) -> Vec<&AutomationClip> {
        self.automations
            .iter()
            .filter(|clip| clip.track == track)
            .collect()
    }

    /// Add an automation clip. The playlist assigns the id.
    pub fn add_automation(&mut self, mut clip: AutomationClip) -> Result<u64, PlaylistError> {
        if self.track(clip.track).is_none() {
            return Err(PlaylistError::InvalidTrack(clip.track));
        }
        let id = self.next_automation_id;
        clip.id = id;
        self.next_automation_id = self.next_automation_id.saturating_add(1);
        self.automations.push(clip);
        Ok(id)
    }

    /// Remove one automation clip.
    pub fn remove_automation(&mut self, id: u64) -> Option<AutomationClip> {
        let index = self.automations.iter().position(|clip| clip.id == id)?;
        Some(self.automations.remove(index))
    }

    /// Markers sorted by tick.
    pub fn markers(&self) -> &[Marker] {
        &self.markers
    }

    /// Add a marker and return its sorted index.
    pub fn add_marker(
        &mut self,
        tick: Tick,
        name: impl Into<String>,
    ) -> Result<usize, PlaylistError> {
        let marker = Marker::new(tick, name, 0)?;
        let index = self.markers.partition_point(|known| {
            known.tick < marker.tick
                || (known.tick == marker.tick && known.name.as_str() < marker.name.as_str())
        });
        self.markers.insert(index, marker);
        Ok(index)
    }

    /// Remove a marker by sorted index.
    pub fn remove_marker(&mut self, index: usize) -> Option<Marker> {
        if index >= self.markers.len() {
            return None;
        }
        Some(self.markers.remove(index))
    }

    /// Rename a marker by sorted index.
    pub fn rename_marker(
        &mut self,
        index: usize,
        name: impl Into<String>,
    ) -> Result<(), PlaylistError> {
        if index >= self.markers.len() {
            return Err(PlaylistError::InvalidMarker(index));
        }
        let name = name.into();
        if name.trim().is_empty() {
            return Err(PlaylistError::EmptyName);
        }
        self.markers[index].name = name;
        Ok(())
    }

    /// Next marker strictly after `tick`.
    pub fn next_marker(&self, tick: Tick) -> Option<&Marker> {
        self.markers.iter().find(|marker| marker.tick > tick)
    }

    /// Previous marker strictly before `tick`.
    pub fn previous_marker(&self, tick: Tick) -> Option<&Marker> {
        self.markers.iter().rev().find(|marker| marker.tick < tick)
    }

    /// Add a counted marker series, as the marker settings form does.
    pub fn add_marker_series(
        &mut self,
        start: Tick,
        count: usize,
        spacing: Tick,
    ) -> Result<Vec<usize>, PlaylistError> {
        if start < 0 || spacing < 1 || count == 0 || count > 512 {
            return Err(PlaylistError::InvalidRange {
                start,
                end: start.saturating_add(spacing.saturating_mul(count as Tick)),
            });
        }
        let mut indexes = Vec::with_capacity(count);
        for index in 0..count {
            let tick = start.saturating_add(spacing.saturating_mul(index as Tick));
            indexes.push(self.add_marker(tick, format!("Marker {}", index + 1))?);
        }
        Ok(indexes)
    }

    /// Regions sorted by start.
    pub fn regions(&self) -> &[Region] {
        &self.regions
    }

    /// Add a region.
    pub fn add_region(
        &mut self,
        start: Tick,
        end: Tick,
        name: impl Into<String>,
    ) -> Result<usize, PlaylistError> {
        let region = Region::new(start, end, name, 0)?;
        let index = self.regions.partition_point(|known| known.start < start);
        self.regions.insert(index, region);
        Ok(index)
    }

    /// Remove a region by sorted index.
    pub fn remove_region(&mut self, index: usize) -> Option<Region> {
        if index >= self.regions.len() {
            return None;
        }
        Some(self.regions.remove(index))
    }

    /// Rename a region by sorted index.
    pub fn rename_region(
        &mut self,
        index: usize,
        name: impl Into<String>,
    ) -> Result<(), PlaylistError> {
        if index >= self.regions.len() {
            return Err(PlaylistError::InvalidRegion(index));
        }
        let name = name.into();
        if name.trim().is_empty() {
            return Err(PlaylistError::EmptyName);
        }
        self.regions[index].name = name;
        Ok(())
    }

    /// Turn a marker into a region that ends at `end`.
    pub fn marker_to_region(&mut self, index: usize, end: Tick) -> Result<usize, PlaylistError> {
        if index >= self.markers.len() {
            return Err(PlaylistError::InvalidMarker(index));
        }
        let marker = self.markers[index].clone();
        let region = Region::new(marker.tick, end, marker.name, marker.color)?;
        self.markers.remove(index);
        let region_index = self
            .regions
            .partition_point(|known| known.start < region.start);
        self.regions.insert(region_index, region);
        Ok(region_index)
    }

    /// Turn a region into a marker at its start.
    pub fn region_to_marker(&mut self, index: usize) -> Result<usize, PlaylistError> {
        if index >= self.regions.len() {
            return Err(PlaylistError::InvalidRegion(index));
        }
        let region = self.regions[index].clone();
        self.regions.remove(index);
        let marker = Marker::new(region.start, region.name, region.color)?;
        let marker_index = self.markers.partition_point(|known| {
            known.tick < marker.tick
                || (known.tick == marker.tick && known.name.as_str() < marker.name.as_str())
        });
        self.markers.insert(marker_index, marker);
        Ok(marker_index)
    }

    /// Time-signature changes in tick order. The first change is at tick zero.
    pub fn time_signatures(&self) -> &[TimeSigChange] {
        self.time_sigs.changes()
    }

    /// Time signature in force at a tick.
    pub fn time_signature_at(&self, tick: Tick) -> TimeSignature {
        self.time_sigs.signature_at(tick)
    }

    /// Add a time-signature change, or replace the change at the same tick.
    pub fn set_time_signature(
        &mut self,
        tick: Tick,
        numerator: u8,
        denominator: u8,
    ) -> Result<TimeSignature, PlaylistError> {
        let signature = TimeSignature::new(numerator, denominator)?;
        self.time_sigs.set(tick, signature)?;
        Ok(signature)
    }

    /// Remove a time-signature change. The tick-zero change stays.
    pub fn remove_time_signature(&mut self, tick: Tick) -> Result<TimeSigChange, PlaylistError> {
        self.time_sigs.remove(tick)
    }

    /// Zero-based bar and beat of a tick, across every change.
    pub fn bar_beat(&self, tick: Tick) -> Result<(u64, u8), PlaylistError> {
        self.time_sigs.bar_beat(tick)
    }

    /// First tick of a zero-based bar and beat.
    pub fn bar_tick(&self, bar: u64, beat: u8) -> Result<Tick, PlaylistError> {
        self.time_sigs.bar_tick(bar, beat)
    }

    /// Tick length of a pattern that starts at `start`.
    ///
    /// A pattern whose length is a whole number of 4/4 bars follows the
    /// signature sections from `start`; a partial pattern keeps its own tick
    /// length.
    pub fn pattern_length(&self, pattern: &Pattern, start: Tick) -> Tick {
        if pattern.length >= BAR_TICKS && pattern.length % BAR_TICKS == 0 {
            self.time_sigs.length_for_bars(start, pattern.bars())
        } else {
            pattern.length
        }
    }

    /// Playback mode.
    pub const fn mode(&self) -> PlayMode {
        self.mode
    }

    /// Set the playback mode.
    pub fn set_mode(&mut self, mode: PlayMode) {
        self.mode = mode;
    }

    /// Selected pattern for Pattern mode.
    pub const fn pattern(&self) -> u32 {
        self.pattern
    }

    /// Select the pattern for Pattern mode.
    pub fn set_pattern(&mut self, pattern: u32) -> Result<(), PlaylistError> {
        if pattern == 0 {
            return Err(PlaylistError::UnknownPattern(0));
        }
        self.pattern = pattern;
        Ok(())
    }

    /// Resolve note events for the current mode.
    ///
    /// Pattern mode loops the selected pattern and ignores clips. Song mode
    /// reads the pattern clips and applies track mute and solo. Audio and
    /// automation clips do not produce note events.
    pub fn events(
        &self,
        bank: &PatternBank,
        from: Tick,
        to: Tick,
    ) -> Result<Vec<PlaylistEvent>, PlaylistError> {
        if from < 0 {
            return Err(PlaylistError::InvalidTick(from));
        }
        if to <= from {
            return Ok(Vec::new());
        }
        match self.mode {
            PlayMode::Pattern => self.pattern_events(bank, self.pattern, from, to),
            PlayMode::Song => self.song_events(bank, from, to),
        }
    }

    /// Resolve one pattern, tiled from the start of the range to its end.
    ///
    /// A whole-bar pattern repeats at bar boundaries that follow the
    /// time-signature map, so its loop length can change at each section. A
    /// partial pattern repeats on its own tick length.
    pub fn pattern_events(
        &self,
        bank: &PatternBank,
        pattern_id: u32,
        from: Tick,
        to: Tick,
    ) -> Result<Vec<PlaylistEvent>, PlaylistError> {
        if from < 0 {
            return Err(PlaylistError::InvalidTick(from));
        }
        if to <= from {
            return Ok(Vec::new());
        }
        let pattern = bank
            .get(pattern_id)
            .ok_or(PlaylistError::UnknownPattern(pattern_id))?;
        if pattern.length < 1 {
            return Ok(Vec::new());
        }
        let whole_bars = pattern.length >= BAR_TICKS && pattern.length % BAR_TICKS == 0;
        let bars = pattern.bars();
        let mut repeat = if whole_bars {
            let bar = (self.bar_beat(from)?.0 / u64::from(bars)) * u64::from(bars);
            self.bar_tick(bar, 0)?
        } else {
            from.div_euclid(pattern.length)
                .max(0)
                .saturating_mul(pattern.length)
        };
        let mut out = Vec::new();
        while repeat < to {
            let loop_length = self.pattern_length(pattern, repeat);
            if loop_length < 1 {
                break;
            }
            for note in pattern.notes.iter() {
                if note.start >= loop_length {
                    continue;
                }
                let tick = repeat.saturating_add(note.start);
                if tick < from {
                    continue;
                }
                if tick >= to {
                    break;
                }
                let note_end = note.end().min(loop_length);
                let length = (note_end - note.start).max(1);
                out.push(pattern_event(note, tick, length, pattern_id));
            }
            repeat = if whole_bars {
                let next = self.bar_tick(self.bar_beat(repeat)?.0 + u64::from(bars), 0)?;
                if next <= repeat {
                    break;
                }
                next
            } else {
                repeat.saturating_add(pattern.length)
            };
        }
        out.sort_by_key(|event| (event.tick, event.key));
        Ok(out)
    }

    /// Resolve pattern clips on audible tracks.
    ///
    /// Clip gain, pan, pitch, reverse, stretch and fades are applied to each
    /// note event. A reversed clip mirrors its source window; a stretched clip
    /// maps source ticks to timeline ticks by the stretch ratio.
    pub fn song_events(
        &self,
        bank: &PatternBank,
        from: Tick,
        to: Tick,
    ) -> Result<Vec<PlaylistEvent>, PlaylistError> {
        if from < 0 {
            return Err(PlaylistError::InvalidTick(from));
        }
        if to <= from {
            return Ok(Vec::new());
        }
        let any_solo = self.tracks.iter().any(|track| track.solo);
        let mut out = Vec::new();
        for clip in &self.clips {
            if !clip.is_pattern() || clip.muted {
                continue;
            }
            let track = self
                .track(clip.track)
                .ok_or(PlaylistError::InvalidTrack(clip.track))?;
            if !track.is_audible(any_solo) {
                continue;
            }
            let pattern_id = clip.kind.source();
            let pattern = bank
                .get(pattern_id)
                .ok_or(PlaylistError::UnknownPattern(pattern_id))?;
            let clip_end = clip.end();
            let stretch = if clip.stretch.is_finite() && clip.stretch > 0.0 {
                clip.stretch
            } else {
                1.0
            };
            // The mapped length is a timeline length and the pattern notes are
            // in source ticks. They line up only when the clip starts on a bar
            // line and is not stretched; other placements keep the pattern's
            // own tick length.
            let on_bar = self
                .bar_beat(clip.start)
                .and_then(|(bar, _)| self.bar_tick(bar, 0))
                .is_ok_and(|tick| tick == clip.start);
            let pattern_length = if on_bar && (stretch - 1.0).abs() < f32::EPSILON {
                self.pattern_length(pattern, clip.start)
            } else {
                pattern.length
            };
            if pattern_length < 1 {
                continue;
            }
            let source_span = (clip.length as f32 * stretch).round() as Tick;
            for note in pattern.notes.iter() {
                if note.start >= pattern_length {
                    continue;
                }
                let rel = note.start - clip.offset;
                if rel < 0 || rel >= source_span {
                    continue;
                }
                let note_length = (note.end().min(pattern_length) - note.start).max(1);
                let (local, source_length) = if clip.reversed {
                    let mirrored = source_span - rel - note_length;
                    if mirrored < 0 {
                        // The note crosses the window edge. Keep the part of it
                        // that is inside the clip.
                        let inside = note_length + mirrored;
                        if inside <= 0 {
                            continue;
                        }
                        (0, inside)
                    } else {
                        (mirrored, note_length)
                    }
                } else {
                    (rel, note_length)
                };
                let tick = clip
                    .start
                    .saturating_add((local as f32 / stretch).round() as Tick);
                if tick < clip.start || tick >= clip_end || tick < from || tick >= to {
                    continue;
                }
                let length = ((source_length as f32 / stretch).round() as Tick)
                    .max(1)
                    .min(clip_end - tick);
                let fade = clip.fade_gain(tick);
                let pan = (i16::from(note.pan) + i16::from(clip.pan)).clamp(-64, 64) as i8;
                out.push(PlaylistEvent {
                    tick,
                    key: note.key,
                    velocity: note.velocity,
                    length,
                    pan,
                    pitch: note.pitch + clip.pitch,
                    gain: clip.gain * fade,
                    fade,
                    reversed: clip.reversed,
                    stretch,
                    slide: note.slide,
                    porta: note.porta,
                    track: clip.track,
                    pattern: pattern_id,
                    clip: clip.id,
                });
            }
        }
        out.sort_by_key(|event| (event.tick, event.track, event.key));
        Ok(out)
    }

    fn clip_index(&self, id: u64) -> Result<usize, PlaylistError> {
        self.clips
            .iter()
            .position(|clip| clip.id == id)
            .ok_or(PlaylistError::UnknownClip(id))
    }

    fn check_overlap(&self, clip: &PlaylistClip, skip: Option<u64>) -> Result<(), PlaylistError> {
        let end = clip.end();
        for known in &self.clips {
            if Some(known.id) == skip {
                continue;
            }
            if known.track == clip.track && known.start < end && clip.start < known.end() {
                return Err(PlaylistError::Overlap {
                    track: clip.track,
                    tick: clip.start,
                });
            }
        }
        Ok(())
    }
}

/// One Pattern mode note event. Pattern mode has no clip and keeps the note
/// fields unchanged.
fn pattern_event(note: &Note, tick: Tick, length: Tick, pattern_id: u32) -> PlaylistEvent {
    PlaylistEvent {
        tick,
        key: note.key,
        velocity: note.velocity,
        length,
        pan: note.pan,
        pitch: note.pitch,
        gain: 1.0,
        fade: 1.0,
        reversed: false,
        stretch: 1.0,
        slide: note.slide,
        porta: note.porta,
        track: 0,
        pattern: pattern_id,
        clip: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        automation::{AutomationMode, AutomationPoint, AutomationTarget},
        clip::ClipKind,
    };
    use rustdaw_sequencer::{Note, Pattern};

    fn playlist() -> Playlist {
        let mut playlist = Playlist::new();
        playlist.add_track("Track 1").unwrap();
        playlist
    }

    fn bank_with_note(key: u8, note_tick: Tick, pattern_length: Tick) -> PatternBank {
        let mut bank = PatternBank::new();
        let id = bank.create("p", 1).unwrap();
        let pattern: &mut Pattern = bank.get_mut(id).unwrap();
        pattern.length = pattern_length;
        pattern
            .notes
            .add(Note::new(key, note_tick, 24).unwrap())
            .unwrap();
        bank
    }

    #[test]
    fn tracks_get_free_ids_and_remove_their_clips() {
        let mut playlist = Playlist::new();
        assert_eq!(playlist.add_track("A").unwrap(), 1);
        assert_eq!(playlist.add_track("B").unwrap(), 2);
        let clip = PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 1, 0, 96, 0).unwrap();
        let clip_id = playlist.add_clip(clip).unwrap();
        playlist.remove_track(1).unwrap();
        assert!(playlist.clip(clip_id).is_none());
        assert_eq!(playlist.tracks().len(), 1);
        playlist.move_track(2, 0).unwrap();
        assert_eq!(playlist.tracks()[0].id, 2);
    }

    #[test]
    fn clips_refuse_overlap_and_move() {
        let mut playlist = playlist();
        let id = playlist
            .add_clip(PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 1, 0, 96, 0).unwrap())
            .unwrap();
        assert_eq!(
            playlist.add_clip(
                PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 1, 48, 96, 0).unwrap()
            ),
            Err(PlaylistError::Overlap { track: 1, tick: 48 })
        );
        playlist.move_clip(id, 1, 96).unwrap();
        assert_eq!(playlist.clip(id).unwrap().start, 96);
        assert_eq!(playlist.song_end(), 192);
    }

    #[test]
    fn split_merge_slip_and_fades() {
        let mut playlist = playlist();
        let id = playlist
            .add_clip(PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 1, 0, 96, 0).unwrap())
            .unwrap();
        let (left, right) = playlist.split_clip(id, 48).unwrap();
        assert_eq!(playlist.clip(left).unwrap().length, 48);
        assert_eq!(playlist.clip(right).unwrap().start, 48);
        assert_eq!(playlist.clip(right).unwrap().offset, 48);
        playlist.slip_clip(right, 12).unwrap();
        assert_eq!(playlist.clip(right).unwrap().offset, 60);
        assert!(playlist.set_fades(left, 24, 24).is_ok());
        assert!(playlist.set_fades(left, 30, 30).is_err());
        assert_eq!(playlist.clip(left).unwrap().fades.fade_in, 24);
        playlist.merge_clips(left, right).unwrap();
        assert_eq!(playlist.clip(left).unwrap().length, 96);
        assert!(playlist.clip(right).is_none());
    }

    #[test]
    fn split_handles_fades_at_the_cut() {
        let mut playlist = playlist();
        let id = playlist
            .add_clip(PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 1, 0, 96, 0).unwrap())
            .unwrap();
        playlist.set_fades(id, 48, 48).unwrap();
        let (left, right) = playlist.split_clip(id, 48).unwrap();
        assert_eq!(playlist.clip(left).unwrap().fades.fade_in, 48);
        assert_eq!(playlist.clip(left).unwrap().fades.fade_out, 0);
        assert_eq!(playlist.clip(right).unwrap().fades.fade_in, 0);
        assert_eq!(playlist.clip(right).unwrap().fades.fade_out, 48);
        playlist.merge_clips(left, right).unwrap();
        let merged = playlist.clip(left).unwrap();
        assert_eq!(merged.length, 96);
        assert_eq!(merged.fades.fade_out, 48);
    }

    #[test]
    fn duplicate_and_trim_copy_the_source_window() {
        let mut playlist = playlist();
        let mut clip = PlaylistClip::new(ClipKind::Audio { source: 7 }, 1, 0, 96, 24).unwrap();
        clip.gain = 0.5;
        clip.pan = -20;
        clip.reversed = true;
        clip.fades.fade_in = 12;
        clip.fades.fade_out = 24;
        let id = playlist.add_clip(clip).unwrap();
        playlist.trim_clip(id, 24, 48, 12).unwrap();
        assert_eq!(playlist.clip(id).unwrap().start, 24);
        assert_eq!(playlist.clip(id).unwrap().length, 48);
        assert_eq!(playlist.clip(id).unwrap().offset, 12);
        let copy = playlist.duplicate_clip(id, 1, 96).unwrap();
        let copy = playlist.clip(copy).unwrap();
        assert_ne!(copy.id, id);
        assert_eq!(copy.start, 96);
        assert_eq!(copy.offset, 12);
        assert_eq!(copy.gain, 0.5);
        assert_eq!(copy.pan, -20);
        assert!(copy.reversed);
        assert_eq!(copy.fades.fade_in, 12);
        assert_eq!(copy.fades.fade_out, 24);
    }

    #[test]
    fn pattern_clip_offsets_and_trim() {
        let mut bank = bank_with_note(60, 24, 96);
        let mut playlist = playlist();
        let id = playlist
            .add_clip(PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 1, 96, 48, 24).unwrap())
            .unwrap();
        let events = playlist.song_events(&bank, 0, 1000).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].tick, 96);
        assert_eq!(events[0].length, 24);
        assert_eq!(events[0].clip, id);
        bank.get_mut(1).unwrap().notes.clear();
        assert!(playlist.song_events(&bank, 0, 1000).unwrap().is_empty());
    }

    #[test]
    fn song_mode_applies_clip_gain_pan_pitch_and_fades() {
        let mut bank = PatternBank::new();
        let id = bank.create("p", 1).unwrap();
        let pattern = bank.get_mut(id).unwrap();
        pattern.length = 96;
        let mut first = Note::new(60, 0, 24).unwrap();
        first.pan = 10;
        first.pitch = 50.0;
        pattern.notes.add(first).unwrap();
        pattern.notes.add(Note::new(64, 48, 24).unwrap()).unwrap();

        let mut playlist = playlist();
        let mut clip = PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 1, 0, 96, 0).unwrap();
        clip.gain = 0.5;
        clip.pan = 20;
        clip.pitch = 100.0;
        clip.fades.fade_in = 48;
        clip.fades.fade_out = 48;
        playlist.add_clip(clip).unwrap();

        let events = playlist.song_events(&bank, 0, 96).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].tick, 0);
        assert_eq!(events[0].fade, 0.0);
        assert_eq!(events[0].gain, 0.0);
        assert_eq!(events[0].pan, 30);
        assert!((events[0].pitch - 150.0).abs() < 1e-6);
        assert_eq!(events[1].tick, 48);
        assert_eq!(events[1].fade, 1.0);
        assert_eq!(events[1].gain, 0.5);
        assert_eq!(events[1].pan, 20);
    }

    #[test]
    fn song_mode_reverses_and_stretches_clip_time() {
        let bank = bank_with_note(60, 0, 24);
        let mut playlist = playlist();
        let mut clip = PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 1, 96, 96, 0).unwrap();
        clip.stretch = 2.0;
        let id = playlist.add_clip(clip).unwrap();

        let events = playlist.song_events(&bank, 0, 1000).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].tick, 96);
        assert_eq!(events[0].length, 12);
        assert!((events[0].stretch - 2.0).abs() < 1e-6);
        assert!(!events[0].reversed);

        playlist.clip_mut(id).unwrap().reversed = true;
        let events = playlist.song_events(&bank, 0, 1000).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].tick, 96 + 84);
        assert_eq!(events[0].length, 12);
        assert!(events[0].reversed);

        // A note that crosses the window edge is trimmed, not dropped.
        playlist.clip_mut(id).unwrap().stretch = 1.0;
        playlist.clip_mut(id).unwrap().length = 12;
        playlist.trim_clip(id, 96, 12, 0).unwrap();
        playlist.clip_mut(id).unwrap().reversed = true;
        let events = playlist.song_events(&bank, 0, 1000).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].tick, 96);
        assert_eq!(events[0].length, 12);
    }

    #[test]
    fn playlist_time_signatures_place_bars() {
        let mut playlist = playlist();
        assert_eq!(playlist.time_signature_at(0).name(), "4/4");
        playlist.set_time_signature(768, 3, 4).unwrap();
        assert_eq!(playlist.time_signatures().len(), 2);
        assert_eq!(playlist.time_signature_at(1056).name(), "3/4");
        assert_eq!(playlist.bar_beat(1152).unwrap(), (3, 1));
        assert_eq!(playlist.bar_tick(3, 0).unwrap(), 1056);
        assert!(playlist.set_time_signature(0, 5, 0).is_err());
        assert!(playlist.remove_time_signature(0).is_err());
        playlist.remove_time_signature(768).unwrap();
        assert_eq!(playlist.bar_tick(1, 0).unwrap(), 384);
    }

    #[test]
    fn pattern_length_follows_signature_sections() {
        let mut bank = PatternBank::new();
        let id = bank.create("p", 2).unwrap();
        let mut playlist = playlist();
        assert_eq!(playlist.pattern_length(bank.get(id).unwrap(), 0), 768);
        playlist.set_time_signature(384, 3, 4).unwrap();
        assert_eq!(playlist.pattern_length(bank.get(id).unwrap(), 0), 672);
        assert_eq!(playlist.pattern_length(bank.get(id).unwrap(), 384), 576);
        bank.get_mut(id).unwrap().length = 96;
        assert_eq!(playlist.pattern_length(bank.get(id).unwrap(), 0), 96);
    }

    #[test]
    fn pattern_mode_repeats_on_bar_lines_per_signature() {
        let mut bank = PatternBank::new();
        let id = bank.create("p", 1).unwrap();
        bank.get_mut(id)
            .unwrap()
            .notes
            .add(Note::new(60, 0, 24).unwrap())
            .unwrap();
        let mut playlist = playlist();
        playlist.set_time_signature(384, 3, 4).unwrap();
        let events = playlist.pattern_events(&bank, id, 0, 960).unwrap();
        let ticks: Vec<Tick> = events.iter().map(|event| event.tick).collect();
        assert_eq!(ticks, vec![0, 384, 672]);

        let events = playlist.pattern_events(&bank, id, 200, 960).unwrap();
        let ticks: Vec<Tick> = events.iter().map(|event| event.tick).collect();
        assert_eq!(ticks, vec![384, 672]);
    }

    #[test]
    fn a_clip_spanning_a_signature_change_follows_bars() {
        let mut bank = PatternBank::new();
        let id = bank.create("p", 2).unwrap();
        let pattern = bank.get_mut(id).unwrap();
        pattern.notes.add(Note::new(60, 0, 24).unwrap()).unwrap();
        pattern.notes.add(Note::new(62, 384, 24).unwrap()).unwrap();
        pattern.notes.add(Note::new(64, 700, 24).unwrap()).unwrap();

        let mut playlist = playlist();
        playlist.set_time_signature(384, 3, 4).unwrap();
        let clip = PlaylistClip::new(ClipKind::Pattern { pattern: id }, 1, 0, 672, 0).unwrap();
        playlist.add_clip(clip).unwrap();

        assert_eq!(playlist.pattern_length(bank.get(id).unwrap(), 0), 672);
        assert_eq!(playlist.bar_beat(384).unwrap(), (1, 0));
        let events = playlist.song_events(&bank, 0, 1000).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].tick, 0);
        assert_eq!(events[1].tick, 384);
        assert_eq!(events[1].length, 24);
    }

    #[test]
    fn a_mid_bar_clip_keeps_its_pattern_content() {
        let mut bank = PatternBank::new();
        let id = bank.create("p", 1).unwrap();
        let pattern = bank.get_mut(id).unwrap();
        pattern.notes.add(Note::new(60, 0, 24).unwrap()).unwrap();
        pattern.notes.add(Note::new(64, 300, 24).unwrap()).unwrap();

        let mut playlist = playlist();
        playlist.set_time_signature(384, 3, 4).unwrap();
        let clip = PlaylistClip::new(ClipKind::Pattern { pattern: id }, 1, 200, 384, 0).unwrap();
        playlist.add_clip(clip).unwrap();

        let events = playlist.song_events(&bank, 0, 1000).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].tick, 200);
        assert_eq!(events[1].tick, 500);
    }

    #[test]
    fn pattern_mode_loops_and_song_mode_reads_clips() {
        let bank = bank_with_note(60, 0, 96);
        let mut playlist = playlist();
        playlist
            .add_clip(PlaylistClip::new(ClipKind::Pattern { pattern: 1 }, 1, 0, 192, 0).unwrap())
            .unwrap();
        playlist.set_mode(PlayMode::Song);
        assert_eq!(playlist.events(&bank, 0, 192).unwrap().len(), 1);
        playlist.set_mode(PlayMode::Pattern);
        assert_eq!(playlist.events(&bank, 0, 192).unwrap().len(), 2);
        assert_eq!(playlist.events(&bank, 96, 192).unwrap()[0].tick, 96);
        playlist.track_mut(1).unwrap().muted = true;
        playlist.set_mode(PlayMode::Song);
        assert!(playlist.events(&bank, 0, 192).unwrap().is_empty());
    }

    #[test]
    fn automation_and_markers_edit() {
        let mut playlist = playlist();
        let target = AutomationTarget::new(1, "Volume").unwrap();
        let mut automation =
            AutomationClip::new(1, target, 0, 96, 0, AutomationMode::Envelope).unwrap();
        automation
            .add_point(AutomationPoint::new(0, 0.0).unwrap())
            .unwrap();
        automation
            .add_point(AutomationPoint::new(96, 1.0).unwrap())
            .unwrap_err();
        automation
            .add_point(AutomationPoint::new(48, 1.0).unwrap())
            .unwrap();
        let id = playlist.add_automation(automation).unwrap();
        let linked = playlist.automation(id).unwrap();
        assert_eq!(linked.points.len(), 2);
        assert_eq!(linked.target.parameter, 1);
        assert_eq!(linked.target.label, "Volume");
        assert!(playlist
            .automation_mut(id)
            .unwrap()
            .remove_point(0)
            .is_err());
        assert_eq!(playlist.markers().len(), 0);
        let marker = playlist.add_marker(96, "Verse").unwrap();
        assert_eq!(playlist.next_marker(0).unwrap().tick, 96);
        assert!(playlist.previous_marker(96).is_none());
        assert_eq!(playlist.previous_marker(97).unwrap().tick, 96);
        let region = playlist.marker_to_region(marker, 192).unwrap();
        assert_eq!(playlist.regions()[region].end, 192);
        assert_eq!(playlist.region_to_marker(region).unwrap(), 0);
        assert_eq!(playlist.markers()[0].name, "Verse");
    }

    #[test]
    fn duplicate_marker_ticks_return_inserted_indexes() {
        let mut playlist = playlist();
        assert_eq!(playlist.add_marker(96, "Z").unwrap(), 0);
        assert_eq!(playlist.add_marker(96, "A").unwrap(), 0);
        assert_eq!(playlist.markers()[0].name, "A");
        assert_eq!(playlist.markers()[1].name, "Z");
        playlist.rename_marker(1, "Y").unwrap();
        assert_eq!(playlist.markers()[0].name, "A");
        assert_eq!(playlist.markers()[1].name, "Y");

        assert_eq!(playlist.add_region(10, 20, "Z").unwrap(), 0);
        assert_eq!(playlist.add_region(10, 30, "A").unwrap(), 0);
        assert_eq!(playlist.regions()[0].name, "A");
        assert_eq!(playlist.marker_to_region(0, 200).unwrap(), 2);
        assert_eq!(playlist.regions()[2].name, "A");
    }

    #[test]
    fn marker_series_and_song_end() {
        let mut playlist = playlist();
        let indexes = playlist.add_marker_series(0, 4, 96).unwrap();
        assert_eq!(indexes.len(), 4);
        assert_eq!(playlist.markers().len(), 4);
        assert_eq!(playlist.markers()[3].tick, 288);
        playlist
            .add_clip(PlaylistClip::new(ClipKind::Audio { source: 5 }, 1, 384, 96, 0).unwrap())
            .unwrap();
        assert_eq!(playlist.song_end(), 480);
        assert!(playlist.remove_region(99).is_none());
    }
}
