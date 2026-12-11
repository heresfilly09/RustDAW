//! Song loop points.
//!
//! The playlist marker path has a "song loop marker" action and the undo unit
//! has `TUndoEvent_PatLoopInfo` (72 B, 3 slots). The exact loop record and the
//! wrap rule are open in the recovered evidence. This model keeps the two
//! ticks and the enabled flag that the marker and transport need: the loop is
//! start inclusive and end exclusive, and a wrap keeps the overshoot so the
//! musical phase does not drift.
//!
//! See `docs/re-notes/11-transport-project.md` section 4.

use rustdaw_sequencer::{Tick, BAR_TICKS};

use crate::ProjectError;

/// A song loop range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopPoints {
    enabled: bool,
    start: Tick,
    end: Tick,
}

impl Default for LoopPoints {
    fn default() -> Self {
        Self {
            enabled: false,
            start: 0,
            end: 4 * BAR_TICKS,
        }
    }
}

impl LoopPoints {
    /// Build a disabled loop.
    pub fn new(start: Tick, end: Tick) -> Result<Self, ProjectError> {
        let mut points = Self::default();
        points.set(start, end)?;
        Ok(points)
    }

    /// True when the transport wraps at the end.
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Turn wrapping on or off. A loop with an empty range stays disabled.
    pub fn set_enabled(&mut self, enabled: bool) -> Result<(), ProjectError> {
        if enabled && self.end <= self.start {
            return Err(ProjectError::Transport(
                "loop range is empty".to_string(),
            ));
        }
        self.enabled = enabled;
        Ok(())
    }

    /// First tick of the loop.
    pub const fn start(&self) -> Tick {
        self.start
    }

    /// Exclusive end tick.
    pub const fn end(&self) -> Tick {
        self.end
    }

    /// Loop length in ticks.
    pub const fn length(&self) -> Tick {
        self.end - self.start
    }

    /// Set both ends. The end must be after the start.
    pub fn set(&mut self, start: Tick, end: Tick) -> Result<(), ProjectError> {
        if start < 0 || end <= start {
            return Err(ProjectError::Transport(format!(
                "invalid loop range {start}..{end}"
            )));
        }
        self.start = start;
        self.end = end;
        Ok(())
    }

    /// True when a tick is inside the loop.
    pub fn contains(&self, tick: Tick) -> bool {
        self.start <= tick && tick < self.end
    }

    /// Wrap one tick into the loop, keeping the phase.
    pub fn wrap(&self, tick: Tick) -> Tick {
        if self.length() <= 0 {
            return self.start;
        }
        self.start + (tick - self.start).rem_euclid(self.length())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loop_checks_its_range() {
        let loop_points = LoopPoints::new(96, 384).unwrap();
        assert!(!loop_points.is_enabled());
        assert_eq!(loop_points.start(), 96);
        assert_eq!(loop_points.end(), 384);
        assert_eq!(loop_points.length(), 288);
        assert!(loop_points.contains(96));
        assert!(loop_points.contains(383));
        assert!(!loop_points.contains(384));
        assert!(LoopPoints::new(-1, 96).is_err());
        assert!(LoopPoints::new(96, 96).is_err());
        assert_eq!(LoopPoints::default().length(), 4 * BAR_TICKS);
    }

    #[test]
    fn wrap_keeps_the_phase_and_handles_endpoints() {
        let loop_points = LoopPoints::new(48, 144).unwrap();
        assert_eq!(loop_points.wrap(48), 48);
        assert_eq!(loop_points.wrap(144), 48);
        assert_eq!(loop_points.wrap(150), 54);
        assert_eq!(loop_points.wrap(300), 108);
    }

    #[test]
    fn an_empty_loop_cannot_be_enabled() {
        let mut loop_points = LoopPoints::new(0, 96).unwrap();
        loop_points.set_enabled(true).unwrap();
        assert!(loop_points.is_enabled());
        loop_points.set(0, 0).unwrap_err();
        assert_eq!(loop_points.length(), 96);
    }
}
