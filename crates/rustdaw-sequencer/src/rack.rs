//! FL-style channel rack.
//!
//! A rack lists one row per instrument channel. Each row has its own step
//! grid, so one pattern can drive several instruments at once. The grid burns
//! into the existing [`Pattern`] model: every lit step becomes a one-step note
//! on that channel's track. `PatternBank` remains the pattern picker.

use crate::note::Note;
use crate::pattern::{Pattern, PatternBank};
use crate::{SequencerError, Tick, BAR_TICKS, TICKS_PER_STEP};

/// Largest step grid that a rack accepts.
pub const MAX_STEPS: usize = 64;

/// One channel in the rack.
#[derive(Clone, Debug, PartialEq)]
pub struct RackChannel {
    /// Engine instrument channel. Pattern notes carry the same number.
    pub track: u32,
    /// Display name.
    pub name: String,
    /// Instrument name, for the label.
    pub instrument: String,
    /// MIDI key that one step plays.
    pub key: u8,
    /// One flag per step.
    pub steps: Vec<bool>,
    /// Muted channel. The rack does not write notes for a muted channel.
    pub muted: bool,
}

impl RackChannel {
    /// Build a channel with every step off.
    pub fn new(
        track: u32,
        name: impl Into<String>,
        instrument: impl Into<String>,
        key: u8,
        steps: usize,
    ) -> Result<Self, SequencerError> {
        if key >= 128 {
            return Err(SequencerError::InvalidKey(key));
        }
        if !(1..=MAX_STEPS).contains(&steps) {
            return Err(SequencerError::InvalidStep(steps));
        }
        let name = name.into();
        let instrument = instrument.into();
        if name.trim().is_empty() || instrument.trim().is_empty() {
            return Err(SequencerError::Midi(
                "a rack channel needs a name and an instrument".into(),
            ));
        }
        Ok(Self {
            track,
            name,
            instrument,
            key,
            steps: vec![false; steps],
            muted: false,
        })
    }
}

/// All channels and their step grids for one pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelRack {
    channels: Vec<RackChannel>,
    steps: usize,
    pattern: Option<u32>,
}

impl ChannelRack {
    /// Build an empty rack with a fixed step count.
    pub fn new(steps: usize) -> Result<Self, SequencerError> {
        if !(1..=MAX_STEPS).contains(&steps) {
            return Err(SequencerError::InvalidStep(steps));
        }
        Ok(Self {
            channels: Vec::new(),
            steps,
            pattern: None,
        })
    }

    /// Channels in display order.
    pub fn channels(&self) -> &[RackChannel] {
        &self.channels
    }

    /// One channel.
    pub fn channel(&self, index: usize) -> Option<&RackChannel> {
        self.channels.get(index)
    }

    /// One channel, for a label edit.
    pub fn channel_mut(&mut self, index: usize) -> Option<&mut RackChannel> {
        self.channels.get_mut(index)
    }

    /// Number of steps in one row.
    pub const fn step_count(&self) -> usize {
        self.steps
    }

    /// Pattern that the rack edits, when one is selected.
    pub const fn pattern(&self) -> Option<u32> {
        self.pattern
    }

    /// True when no channel is in the rack.
    pub fn is_empty(&self) -> bool {
        self.channels.is_empty()
    }

    /// Number of channels.
    pub fn len(&self) -> usize {
        self.channels.len()
    }

    /// Add one channel row. The track may repeat, but a repeated track then
    /// shares one instrument.
    pub fn add_channel(
        &mut self,
        track: u32,
        name: impl Into<String>,
        instrument: impl Into<String>,
        key: u8,
    ) -> Result<usize, SequencerError> {
        let channel = RackChannel::new(track, name, instrument, key, self.steps)?;
        self.channels.push(channel);
        Ok(self.channels.len() - 1)
    }

    /// Remove one channel.
    pub fn remove_channel(&mut self, index: usize) -> Option<RackChannel> {
        if index >= self.channels.len() {
            return None;
        }
        Some(self.channels.remove(index))
    }

    /// Insert one channel row at an index. An index past the end appends.
    pub fn insert_channel(
        &mut self,
        index: usize,
        channel: RackChannel,
    ) -> Result<usize, SequencerError> {
        if channel.steps.len() != self.steps {
            return Err(SequencerError::InvalidStep(channel.steps.len()));
        }
        let index = index.min(self.channels.len());
        self.channels.insert(index, channel);
        Ok(index)
    }

    /// Clone one channel row and place the copy right after it.
    pub fn clone_channel(&mut self, index: usize) -> Option<usize> {
        let copy = self.channels.get(index)?.clone();
        let position = index + 1;
        self.channels.insert(position, copy);
        Some(position)
    }

    /// Move one channel row to a new index. Returns true when the order
    /// changed.
    pub fn move_channel(&mut self, from: usize, to: usize) -> bool {
        if from >= self.channels.len() {
            return false;
        }
        let to = to.min(self.channels.len() - 1);
        if from == to {
            return false;
        }
        let row = self.channels.remove(from);
        self.channels.insert(to, row);
        true
    }

    /// Set one step. A missing channel or step is an error.
    pub fn set_step(
        &mut self,
        channel: usize,
        step: usize,
        on: bool,
    ) -> Result<(), SequencerError> {
        if step >= self.steps {
            return Err(SequencerError::InvalidStep(step));
        }
        let row = self
            .channels
            .get_mut(channel)
            .ok_or(SequencerError::InvalidTrack(channel as u32))?;
        row.steps[step] = on;
        Ok(())
    }

    /// Flip one step and return its new value.
    pub fn toggle(&mut self, channel: usize, step: usize) -> Result<bool, SequencerError> {
        if step >= self.steps {
            return Err(SequencerError::InvalidStep(step));
        }
        let row = self
            .channels
            .get_mut(channel)
            .ok_or(SequencerError::InvalidTrack(channel as u32))?;
        row.steps[step] = !row.steps[step];
        Ok(row.steps[step])
    }

    /// Clear every step on one channel.
    pub fn clear_channel(&mut self, channel: usize) -> Result<(), SequencerError> {
        let row = self
            .channels
            .get_mut(channel)
            .ok_or(SequencerError::InvalidTrack(channel as u32))?;
        row.steps.fill(false);
        Ok(())
    }

    /// Mute or unmute one channel.
    pub fn set_muted(&mut self, channel: usize, muted: bool) -> Result<(), SequencerError> {
        let row = self
            .channels
            .get_mut(channel)
            .ok_or(SequencerError::InvalidTrack(channel as u32))?;
        row.muted = muted;
        Ok(())
    }

    /// True when one step is on.
    pub fn step(&self, channel: usize, step: usize) -> Option<bool> {
        self.channels
            .get(channel)
            .and_then(|row| row.steps.get(step))
            .copied()
    }

    /// Load a pattern into the grid. Existing channels keep their names and
    /// instruments; a track that the pattern needs is added with a default
    /// name and the pattern note's key.
    pub fn load_pattern(&mut self, pattern: &Pattern) {
        let mut keys: Vec<(u32, u8)> = Vec::new();
        for note in pattern.notes.iter() {
            let track = note.track.unwrap_or(0);
            if !keys.iter().any(|(known, _)| *known == track) {
                keys.push((track, note.key));
            }
        }
        for (track, key) in keys {
            if let Some(channel) = self
                .channels
                .iter_mut()
                .find(|channel| channel.track == track)
            {
                channel.key = key;
            } else {
                let mut steps = vec![false; self.steps];
                for note in pattern
                    .notes
                    .iter()
                    .filter(|note| note.track.unwrap_or(0) == track)
                {
                    let step = (note.start / TICKS_PER_STEP) as usize;
                    if step < steps.len() {
                        steps[step] = true;
                    }
                }
                self.channels.push(RackChannel {
                    track,
                    name: format!("Channel {}", track + 1),
                    instrument: "sine".to_string(),
                    key,
                    steps,
                    muted: false,
                });
            }
        }
        for channel in &mut self.channels {
            channel.steps.fill(false);
        }
        for note in pattern.notes.iter() {
            let step = (note.start / TICKS_PER_STEP) as usize;
            if step >= self.steps {
                continue;
            }
            if let Some(channel) = self
                .channels
                .iter_mut()
                .find(|channel| channel.track == note.track.unwrap_or(0))
            {
                channel.steps[step] = true;
            }
        }
        self.pattern = Some(pattern.id);
    }

    /// Pick one pattern from a bank and load it into the grid.
    pub fn select_pattern(&mut self, bank: &PatternBank, id: u32) -> Result<(), SequencerError> {
        let pattern = bank.get(id).ok_or(SequencerError::UnknownPattern(id))?;
        self.load_pattern(pattern);
        Ok(())
    }

    /// Copy the grid into a pattern. Every lit step becomes a note of one
    /// step length on that channel's track. The pattern notes are replaced.
    pub fn write_to_pattern(&self, pattern: &mut Pattern) -> Result<usize, SequencerError> {
        if self.channels.is_empty() {
            return Err(SequencerError::Midi("the rack has no channels".into()));
        }
        pattern.clear_notes();
        let grid = self.steps as Tick * TICKS_PER_STEP;
        pattern.length = pattern.length.max(grid.max(1));
        let mut written = 0;
        for channel in &self.channels {
            if channel.muted {
                continue;
            }
            for (step, on) in channel.steps.iter().enumerate() {
                if !*on {
                    continue;
                }
                let mut note =
                    Note::new(channel.key, step as Tick * TICKS_PER_STEP, TICKS_PER_STEP)?;
                note.track = Some(channel.track);
                pattern.notes.add(note)?;
                written += 1;
            }
        }
        Ok(written)
    }

    /// Create a new pattern in the bank, write the grid into it and select it.
    pub fn burn_into(
        &mut self,
        bank: &mut PatternBank,
        name: impl Into<String>,
    ) -> Result<u32, SequencerError> {
        let bars = ((self.steps as Tick * TICKS_PER_STEP + BAR_TICKS - 1) / BAR_TICKS).max(1);
        let bars = u32::try_from(bars).map_err(|_| SequencerError::InvalidLength(bars))?;
        let id = bank.create(name, bars)?;
        let pattern = bank.get_mut(id).ok_or(SequencerError::UnknownPattern(id))?;
        self.write_to_pattern(pattern)?;
        self.pattern = Some(id);
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::note::Note;
    use crate::pattern::{Arrangement, Clip, PatternBank};
    use rustdaw_engine::graph::Constant;
    use rustdaw_engine::{
        AudioBlock, DeviceConfig, Engine, EngineError, Instrument, Lane, LaneSet, NoteEvent,
    };
    use std::sync::{Arc, Mutex};

    fn rack() -> ChannelRack {
        let mut rack = ChannelRack::new(16).unwrap();
        rack.add_channel(0, "Lead", "synth", 60).unwrap();
        rack.add_channel(1, "Drums", "drums", 36).unwrap();
        rack.set_step(0, 0, true).unwrap();
        rack.set_step(0, 4, true).unwrap();
        rack.set_step(1, 8, true).unwrap();
        rack
    }

    #[test]
    fn the_grid_round_trips_through_a_pattern() {
        let mut rack = rack();
        let mut bank = PatternBank::new();
        let id = rack.burn_into(&mut bank, "Rack").unwrap();
        assert_eq!(rack.pattern(), Some(id));
        let pattern = bank.get(id).unwrap();
        assert_eq!(pattern.notes.len(), 3);
        let lead: Vec<_> = pattern
            .notes
            .iter()
            .filter(|note| note.track == Some(0))
            .collect();
        assert_eq!(lead.len(), 2);
        assert_eq!(lead[0].key, 60);
        assert_eq!(lead[0].start, 0);
        assert_eq!(lead[1].start, 4 * TICKS_PER_STEP);
        let drums: Vec<_> = pattern
            .notes
            .iter()
            .filter(|note| note.track == Some(1))
            .collect();
        assert_eq!(drums.len(), 1);
        assert_eq!(drums[0].key, 36);
        assert_eq!(drums[0].start, 8 * TICKS_PER_STEP);

        let mut loaded = ChannelRack::new(16).unwrap();
        loaded.select_pattern(&bank, id).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded.step(0, 0), Some(true));
        assert_eq!(loaded.step(0, 1), Some(false));
        assert_eq!(loaded.step(1, 8), Some(true));
        assert_eq!(loaded.channel(0).unwrap().key, 60);
        assert_eq!(loaded.channel(1).unwrap().key, 36);
        assert!(loaded.select_pattern(&bank, 99).is_err());
    }

    #[test]
    fn steps_toggle_and_mute_keeps_notes_out() {
        let mut rack = rack();
        assert!(rack.toggle(0, 1).unwrap());
        assert_eq!(rack.step(0, 1), Some(true));
        assert!(!rack.toggle(0, 1).unwrap());
        assert!(rack.toggle(1, 9).unwrap());
        rack.set_muted(1, true).unwrap();
        let mut bank = PatternBank::new();
        let id = rack.burn_into(&mut bank, "Mute").unwrap();
        assert_eq!(bank.get(id).unwrap().notes.len(), 2);
        assert!(rack.set_step(4, 0, true).is_err());
        assert!(rack.toggle(0, 99).is_err());
        assert!(rack.clear_channel(0).is_ok());
        assert_eq!(rack.step(0, 0), Some(false));
    }

    struct Recorder {
        seen: Arc<Mutex<Vec<u8>>>,
        active: bool,
    }

    impl Instrument for Recorder {
        fn note(&mut self, event: &NoteEvent, _offset: usize) {
            if event.is_on() {
                if let Ok(mut seen) = self.seen.lock() {
                    seen.push(event.key);
                }
                self.active = true;
            } else {
                self.active = false;
            }
        }

        fn render(&mut self, output: &mut AudioBlock) -> Result<(), EngineError> {
            if self.active {
                for channel in 0..output.channels() {
                    for sample in output.channel_mut(channel) {
                        *sample += 0.2;
                    }
                }
            }
            Ok(())
        }
    }

    #[test]
    fn a_channel_can_be_inserted_cloned_and_moved() {
        let mut rack = ChannelRack::new(16).unwrap();
        rack.add_channel(0, "Kick", "drums", 36).unwrap();
        rack.add_channel(1, "Snare", "drums", 38).unwrap();
        rack.set_step(0, 0, true).unwrap();
        rack.set_step(1, 4, true).unwrap();
        let cloned = rack.clone_channel(0).expect("clone");
        assert_eq!(cloned, 1);
        assert_eq!(rack.len(), 3);
        assert_eq!(rack.channel(1).unwrap().name, "Kick");
        assert!(rack.step(1, 0) == Some(true), "the clone keeps the steps");
        assert!(rack.move_channel(2, 0));
        assert_eq!(rack.channel(0).unwrap().name, "Snare");
        assert!(!rack.move_channel(0, 0));
        let extra = RackChannel::new(2, "Hat", "drums", 42, 16).unwrap();
        assert_eq!(rack.insert_channel(1, extra).unwrap(), 1);
        assert_eq!(rack.channel(1).unwrap().name, "Hat");
        assert_eq!(rack.clone_channel(99), None);
        assert!(rack.remove_channel(1).is_some());
        assert_eq!(rack.len(), 3);
    }

    #[test]
    fn two_rack_channels_play_their_own_instruments() {
        let mut rack = ChannelRack::new(16).unwrap();
        rack.add_channel(0, "Lead", "synth", 60).unwrap();
        rack.add_channel(1, "Drums", "drums", 36).unwrap();
        rack.set_step(0, 0, true).unwrap();
        rack.set_step(1, 0, true).unwrap();
        let mut bank = PatternBank::new();
        let id = rack.burn_into(&mut bank, "Two channels").unwrap();
        let pattern = bank.get(id).unwrap().clone();
        let mut arrangement = Arrangement::new(1).unwrap();
        arrangement
            .add_clip(Clip::new(id, 0, 0, pattern.length, 0).unwrap())
            .unwrap();

        let config = DeviceConfig::new(48_000, 1, 512).unwrap();
        let mut lanes = LaneSet::new(1, 512).unwrap();
        let mut lane = Lane::new("silent", 1, 512).unwrap();
        lane.add(Constant::new(0.0)).unwrap();
        lanes.add(lane).unwrap();
        let mut engine = Engine::new(config, lanes, 1).unwrap();
        let lead_seen = Arc::new(Mutex::new(Vec::new()));
        let drum_seen = Arc::new(Mutex::new(Vec::new()));
        engine
            .set_channel_instrument(
                0,
                Recorder {
                    seen: Arc::clone(&lead_seen),
                    active: false,
                },
            )
            .unwrap();
        engine
            .set_channel_instrument(
                1,
                Recorder {
                    seen: Arc::clone(&drum_seen),
                    active: false,
                },
            )
            .unwrap();

        let scheduler = crate::playback::PlaybackScheduler::new(
            48_000,
            crate::tempo::TempoMap::new(120.0).unwrap(),
        )
        .unwrap();
        engine.start_routing().unwrap();
        scheduler
            .schedule_into(&mut engine, &bank, &arrangement, pattern.length)
            .unwrap();
        let mut block = AudioBlock::new(1, 512).unwrap();
        let mut peak = 0.0_f32;
        for _ in 0..20 {
            engine.render_next(&mut block).unwrap();
            peak = peak.max(
                block
                    .channel(0)
                    .iter()
                    .fold(0.0_f32, |peak, sample| peak.max(sample.abs())),
            );
        }
        assert_eq!(&*lead_seen.lock().unwrap(), &[60]);
        assert_eq!(&*drum_seen.lock().unwrap(), &[36]);
        assert!(peak > 0.2, "both instruments were silent: {peak}");
        assert_eq!(pattern.notes.len(), 2);
        assert!(pattern
            .notes
            .iter()
            .any(|note: &Note| note.track == Some(0) && note.key == 60));
        assert!(pattern
            .notes
            .iter()
            .any(|note: &Note| note.track == Some(1) && note.key == 36));
    }
}
