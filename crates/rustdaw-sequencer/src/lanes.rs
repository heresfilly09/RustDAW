//! Velocity and controller lanes.
//!
//! The reference has a controller recording class (`TCtrlRecChannel`, 80 B,
//! 10 slots), velocity controls in the toolbar and the note property form, and
//! `TLegacyMIDICCOutEvent` in the plugin event list. Controller points are
//! MIDI events, so a lane holds one value per tick.
//!
//! See `08-sequencer.md` section 6.

use crate::{note::NoteSet, SequencerError, Tick};

/// One controller lane. Points are ordered by tick and hold a step value.
#[derive(Clone, Debug, PartialEq)]
pub struct ControllerLane {
    controller: u8,
    points: Vec<(Tick, u8)>,
}

impl ControllerLane {
    /// Build an empty lane for controller 0..=127.
    pub fn new(controller: u8) -> Result<Self, SequencerError> {
        if controller > 127 {
            return Err(SequencerError::InvalidController(controller));
        }
        Ok(Self {
            controller,
            points: Vec::new(),
        })
    }

    /// Controller number.
    pub const fn controller(&self) -> u8 {
        self.controller
    }

    /// Number of points.
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// True when no point waits.
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Points in tick order.
    pub fn points(&self) -> &[(Tick, u8)] {
        &self.points
    }

    /// Add or replace one point.
    pub fn add(&mut self, tick: Tick, value: u8) -> Result<(), SequencerError> {
        if tick < 0 {
            return Err(SequencerError::InvalidTick(tick));
        }
        if value > 127 {
            return Err(SequencerError::InvalidVelocity(value));
        }
        match self.points.binary_search_by_key(&tick, |(at, _)| *at) {
            Ok(index) => self.points[index] = (tick, value),
            Err(index) => self.points.insert(index, (tick, value)),
        }
        Ok(())
    }

    /// Value at a tick. It holds the last point at or before the tick.
    pub fn value_at(&self, tick: Tick) -> Option<u8> {
        let index = self.points.partition_point(|(at, _)| *at <= tick);
        if index == 0 {
            None
        } else {
            Some(self.points[index - 1].1)
        }
    }

    /// Resolve the points that fall in `from..to` as MIDI controller events
    /// on one channel. The transport can send these events to a plugin or an
    /// instrument together with the pattern notes.
    pub fn events(
        &self,
        from: Tick,
        to: Tick,
        channel: u8,
    ) -> Result<Vec<crate::MidiEvent>, SequencerError> {
        if from < 0 {
            return Err(SequencerError::InvalidTick(from));
        }
        if channel > 15 {
            return Err(SequencerError::InvalidChannel(channel));
        }
        let mut out = Vec::new();
        for (tick, value) in self.points.iter().copied() {
            if tick >= from && tick < to {
                out.push(crate::MidiEvent::new(
                    tick,
                    channel,
                    crate::MidiMessage::ControlChange {
                        controller: self.controller,
                        value,
                    },
                )?);
            }
        }
        Ok(out)
    }

    /// Drop every point.
    pub fn clear(&mut self) {
        self.points.clear();
    }
}

/// A snapshot of one velocity per note.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VelocityLane {
    values: Vec<u8>,
}

impl VelocityLane {
    /// Start with no values.
    pub const fn new() -> Self {
        Self { values: Vec::new() }
    }

    /// Copy the velocities from a note set, in note order.
    pub fn capture(&mut self, notes: &NoteSet) {
        self.values.clear();
        self.values.extend(notes.iter().map(|note| note.velocity));
    }

    /// Number of captured values.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// True when no value is captured.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The captured values.
    pub fn values(&self) -> &[u8] {
        &self.values
    }

    /// Change one captured value.
    pub fn set(&mut self, index: usize, velocity: u8) -> Result<(), SequencerError> {
        if velocity > 127 {
            return Err(SequencerError::InvalidVelocity(velocity));
        }
        let value = self
            .values
            .get_mut(index)
            .ok_or(SequencerError::NoteNotFound(index))?;
        *value = velocity;
        Ok(())
    }

    /// Write the values back to a note set. The lane must still match the note
    /// count, so a sort or delete cannot shift values onto other notes.
    /// Returns how many notes changed.
    pub fn apply(&self, notes: &mut NoteSet) -> Result<usize, SequencerError> {
        if self.values.len() != notes.len() {
            return Err(SequencerError::LaneMismatch {
                values: self.values.len(),
                notes: notes.len(),
            });
        }
        let mut changed = 0;
        for (index, velocity) in self.values.iter().enumerate() {
            let Some(note) = notes.get_mut(index) else {
                break;
            };
            if note.velocity != *velocity {
                note.velocity = *velocity;
                changed += 1;
            }
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::note::Note;

    #[test]
    fn controller_lane_orders_points_and_replaces_a_duplicate() {
        let mut lane = ControllerLane::new(1).unwrap();
        assert_eq!(lane.controller(), 1);
        assert!(lane.is_empty());
        lane.add(24, 64).unwrap();
        lane.add(0, 32).unwrap();
        lane.add(24, 96).unwrap();
        assert_eq!(lane.len(), 2);
        assert_eq!(lane.points(), [(0, 32), (24, 96)]);
    }

    #[test]
    fn controller_lane_holds_a_step_value() {
        let mut lane = ControllerLane::new(11).unwrap();
        assert_eq!(lane.value_at(0), None);
        lane.add(10, 20).unwrap();
        lane.add(20, 80).unwrap();
        assert_eq!(lane.value_at(9), None);
        assert_eq!(lane.value_at(10), Some(20));
        assert_eq!(lane.value_at(19), Some(20));
        assert_eq!(lane.value_at(20), Some(80));
        assert_eq!(lane.value_at(999), Some(80));
        lane.clear();
        assert!(lane.is_empty());
    }

    #[test]
    fn controller_lane_emits_midi_events_for_playback() {
        let mut lane = ControllerLane::new(11).unwrap();
        lane.add(10, 20).unwrap();
        lane.add(20, 80).unwrap();
        let events = lane.events(10, 20, 3).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].tick, 10);
        assert_eq!(events[0].channel, 3);
        assert_eq!(
            events[0].message,
            crate::MidiMessage::ControlChange {
                controller: 11,
                value: 20
            }
        );
        assert_eq!(lane.events(0, 10, 0).unwrap().len(), 0);
        assert!(lane.events(0, 1, 16).is_err());
    }

    #[test]
    fn controller_lane_rejects_bad_input() {
        assert_eq!(
            ControllerLane::new(128),
            Err(SequencerError::InvalidController(128))
        );
        let mut lane = ControllerLane::new(1).unwrap();
        assert_eq!(lane.add(-1, 0), Err(SequencerError::InvalidTick(-1)));
        assert_eq!(lane.add(0, 200), Err(SequencerError::InvalidVelocity(200)));
    }

    #[test]
    fn velocity_lane_captures_sets_and_applies() {
        let mut notes = NoteSet::new();
        notes
            .add(Note::new(60, 0, 12).unwrap().with_velocity(80).unwrap())
            .unwrap();
        notes
            .add(Note::new(64, 12, 12).unwrap().with_velocity(90).unwrap())
            .unwrap();
        let mut lane = VelocityLane::new();
        assert!(lane.is_empty());
        lane.capture(&notes);
        assert_eq!(lane.values(), [80, 90]);
        assert_eq!(lane.len(), 2);
        lane.set(1, 127).unwrap();
        assert_eq!(lane.set(2, 10), Err(SequencerError::NoteNotFound(2)));
        assert_eq!(lane.set(0, 200), Err(SequencerError::InvalidVelocity(200)));
        assert_eq!(lane.apply(&mut notes).unwrap(), 1);
        assert_eq!(notes.notes()[1].velocity, 127);
        assert_eq!(lane.apply(&mut notes).unwrap(), 0);
    }

    #[test]
    fn velocity_lane_refuses_a_changed_note_count() {
        let mut notes = NoteSet::new();
        notes.add(Note::new(60, 0, 12).unwrap()).unwrap();
        let mut lane = VelocityLane::new();
        lane.capture(&notes);
        lane.values.push(1);
        assert_eq!(
            lane.apply(&mut notes),
            Err(SequencerError::LaneMismatch {
                values: 2,
                notes: 1
            })
        );
    }
}
