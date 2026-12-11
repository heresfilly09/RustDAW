//! Sample-accurate event scheduling.
//!
//! Events are ordered by absolute sample and then by insertion order. A block
//! drain takes every event in `[start, start + frames)` and leaves events on
//! the block boundary for the next block.
//!
//! Reference anchors: `TAudioRenderer` (80 bytes) derives the sample timing
//! constants at `+0x18..+0x3C` from the rate (1/sample, 44100/rate, 2*pi/rate,
//! ms/sample); `TMixerThread_DS` keeps a 32-bit sample counter and wraps it.
//! See `06-core-engine.md` section 3.

use crate::EngineError;

/// An event at an absolute sample position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledEvent<T> {
    /// Absolute sample position.
    pub at: u64,
    /// Insertion order for equal sample positions.
    pub sequence: u64,
    /// Event payload.
    pub data: T,
}

impl<T> ScheduledEvent<T> {
    /// Offset from the start of a block, when the event is inside it.
    pub fn offset_in(&self, start: u64, frames: usize) -> Option<usize> {
        if self.at < start || self.at >= start + frames as u64 {
            return None;
        }
        Some((self.at - start) as usize)
    }
}

/// A queue ordered by `(at, sequence)`.
#[derive(Debug)]
pub struct EventQueue<T> {
    events: Vec<ScheduledEvent<T>>,
    next_sequence: u64,
    read_sample: u64,
}

impl<T> Default for EventQueue<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> EventQueue<T> {
    /// Create an empty queue at sample zero.
    pub const fn new() -> Self {
        Self {
            events: Vec::new(),
            next_sequence: 0,
            read_sample: 0,
        }
    }

    /// Current read position.
    pub const fn read_sample(&self) -> u64 {
        self.read_sample
    }

    /// Number of waiting events.
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// True when no event waits.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Insert one event. An event in the past is rejected.
    pub fn push(&mut self, at: u64, data: T) -> Result<u64, EngineError> {
        if at < self.read_sample {
            return Err(EngineError::InvalidEventTime {
                at,
                now: self.read_sample,
            });
        }
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        let index = self
            .events
            .partition_point(|event| (event.at, event.sequence) <= (at, sequence));
        self.events
            .insert(index, ScheduledEvent { at, sequence, data });
        Ok(sequence)
    }

    /// Remove and return the events in `[start, start + frames)`.
    ///
    /// The caller must drain the block at the current read position. This
    /// prevents an event from being skipped silently.
    pub fn drain_block(
        &mut self,
        start: u64,
        frames: usize,
    ) -> Result<Vec<ScheduledEvent<T>>, EngineError> {
        if start != self.read_sample {
            return Err(EngineError::InvalidEventTime {
                at: start,
                now: self.read_sample,
            });
        }
        let end = start.saturating_add(frames as u64);
        let split = self.events.partition_point(|event| event.at < end);
        let tail = self.events.split_off(split);
        let block = core::mem::replace(&mut self.events, tail);
        self.read_sample = end;
        Ok(block)
    }

    /// Move the read position forward without returning events.
    pub fn advance(&mut self, frames: usize) {
        self.read_sample = self.read_sample.saturating_add(frames as u64);
    }

    /// Drop every event and reset the read position to zero.
    pub fn clear(&mut self) {
        self.events.clear();
        self.next_sequence = 0;
        self.read_sample = 0;
    }
}

/// A monotonic sample clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleClock {
    sample_rate: u32,
    position: u64,
}

impl SampleClock {
    /// Start at sample zero.
    pub const fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            position: 0,
        }
    }

    /// Sample rate in Hz.
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Current sample.
    pub const fn position(&self) -> u64 {
        self.position
    }

    /// Advance by one block.
    pub fn advance(&mut self, frames: usize) {
        self.position = self.position.saturating_add(frames as u64);
    }

    /// Seconds at the current position.
    pub fn seconds(&self) -> f64 {
        self.position as f64 / f64::from(self.sample_rate)
    }

    /// Reset to zero.
    pub fn reset(&mut self) {
        self.position = 0;
    }
}

/// Block offset of an absolute sample, or `None` outside the block.
pub fn offset_in_block(at: u64, start: u64, frames: usize) -> Option<usize> {
    if at < start || at >= start.saturating_add(frames as u64) {
        return None;
    }
    Some((at - start) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_orders_by_sample_then_insertion() {
        let mut queue = EventQueue::new();
        queue.push(20, "late").unwrap();
        queue.push(10, "first").unwrap();
        queue.push(10, "second").unwrap();
        let block = queue.drain_block(0, 30).unwrap();
        assert_eq!(
            block.iter().map(|event| event.data).collect::<Vec<_>>(),
            ["first", "second", "late"]
        );
        assert!(queue.is_empty());
        assert_eq!(queue.read_sample(), 30);
    }

    #[test]
    fn boundary_event_waits_for_the_next_block() {
        let mut queue = EventQueue::new();
        queue.push(4, "boundary").unwrap();
        assert!(queue.drain_block(0, 4).unwrap().is_empty());
        let block = queue.drain_block(4, 4).unwrap();
        assert_eq!(block.len(), 1);
        assert_eq!(block[0].offset_in(4, 4), Some(0));
    }

    #[test]
    fn queue_rejects_past_and_skipped_blocks() {
        let mut queue = EventQueue::new();
        queue.push(0, "now").unwrap();
        queue.drain_block(0, 8).unwrap();
        assert_eq!(
            queue.push(7, "past"),
            Err(EngineError::InvalidEventTime { at: 7, now: 8 })
        );
        assert_eq!(
            queue.drain_block(9, 8),
            Err(EngineError::InvalidEventTime { at: 9, now: 8 })
        );
    }

    #[test]
    fn offsets_are_relative_to_the_block() {
        assert_eq!(offset_in_block(10, 8, 4), Some(2));
        assert_eq!(offset_in_block(12, 8, 4), None);
        assert_eq!(offset_in_block(7, 8, 4), None);
    }

    #[test]
    fn clock_tracks_samples() {
        let mut clock = SampleClock::new(48_000);
        clock.advance(480);
        assert_eq!(clock.position(), 480);
        assert!((clock.seconds() - 0.01).abs() < 1e-12);
        clock.reset();
        assert_eq!(clock.position(), 0);
    }
}
