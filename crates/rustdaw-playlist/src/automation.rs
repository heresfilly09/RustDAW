//! Automation clips and points.
//!
//! The reference automation editor is `TPLMEnvEditor` (240 bytes). A control
//! point is a 24-byte record, and `TAutomationControlPoints` is a 24-byte
//! container. `TCreateAutoClipInfo` is 20 bytes. The automation undo classes
//! are `TUndoEvent_AutoClip` (40 bytes, 3 slots) and
//! `TUndoEvent_CreateAutoClip` (48 bytes, 3 slots).
//!
//! The command strings name the operations: add, delete, move and tension
//! move a point, change point curve, set and paste point value, and step
//! editing. The reference refuses to delete the last LFO point or the last
//! two envelope points.
//!
//! The exact 24-byte point field map is not read. The Rust model uses the four
//! values the commands touch: tick, value, tension and curve.
//!
//! See `09-playlist.md` section 3.

use crate::{PlaylistError, Tick};

/// Automation curve mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveMode {
    /// Straight line to the next point.
    Linear,
    /// Hold the point value until the next point.
    Hold,
    /// Tension curve to the next point.
    Curve,
}

impl CurveMode {
    /// Short display name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Hold => "hold",
            Self::Curve => "curve",
        }
    }
}

/// Automation clip kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutomationMode {
    /// Envelope. At least two points are required.
    Envelope,
    /// LFO. At least one point is required.
    Lfo,
}

impl AutomationMode {
    /// Smallest allowed point count.
    pub const fn minimum_points(self) -> usize {
        match self {
            Self::Envelope => 2,
            Self::Lfo => 1,
        }
    }
}

/// One automation point. Points are in clip-local ticks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutomationPoint {
    /// Clip-local tick.
    pub tick: Tick,
    /// Point value.
    pub value: f64,
    /// Curve tension.
    pub tension: f64,
    /// Curve to the next point.
    pub curve: CurveMode,
}

impl AutomationPoint {
    /// Build a linear point with zero tension.
    pub fn new(tick: Tick, value: f64) -> Result<Self, PlaylistError> {
        if tick < 0 {
            return Err(PlaylistError::InvalidTick(tick));
        }
        if !value.is_finite() {
            return Err(PlaylistError::InvalidGain(value as f32));
        }
        Ok(Self {
            tick,
            value,
            tension: 0.0,
            curve: CurveMode::Linear,
        })
    }
}

/// Automation target link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutomationTarget {
    /// Parameter id.
    pub parameter: u32,
    /// Target label, for display.
    pub label: String,
}

impl AutomationTarget {
    /// Build a target.
    pub fn new(parameter: u32, label: impl Into<String>) -> Result<Self, PlaylistError> {
        let label = label.into();
        if label.trim().is_empty() {
            return Err(PlaylistError::EmptyName);
        }
        Ok(Self { parameter, label })
    }
}

/// One automation clip on a track.
#[derive(Clone, Debug, PartialEq)]
pub struct AutomationClip {
    /// Stable id, starting at 1.
    pub id: u64,
    /// Track id.
    pub track: u32,
    /// Timeline start.
    pub start: Tick,
    /// Clip length.
    pub length: Tick,
    /// First source tick that the clip shows.
    pub offset: Tick,
    /// Linked parameter.
    pub target: AutomationTarget,
    /// Envelope or LFO.
    pub mode: AutomationMode,
    /// Clip-local points, sorted by tick.
    pub points: Vec<AutomationPoint>,
    /// Muted clip.
    pub muted: bool,
}

impl AutomationClip {
    /// Build an empty automation clip.
    pub fn new(
        track: u32,
        target: AutomationTarget,
        start: Tick,
        length: Tick,
        offset: Tick,
        mode: AutomationMode,
    ) -> Result<Self, PlaylistError> {
        if track == 0 {
            return Err(PlaylistError::InvalidTrack(0));
        }
        if start < 0 || offset < 0 {
            return Err(PlaylistError::InvalidTick(start.min(offset)));
        }
        if length < 1 {
            return Err(PlaylistError::InvalidLength(length));
        }
        Ok(Self {
            id: 0,
            track,
            start,
            length,
            offset,
            target,
            mode,
            points: Vec::new(),
            muted: false,
        })
    }

    /// Exclusive end tick.
    pub fn end(&self) -> Tick {
        self.start.saturating_add(self.length)
    }

    /// Add a point and keep the list sorted. Two points cannot share a tick.
    pub fn add_point(&mut self, point: AutomationPoint) -> Result<usize, PlaylistError> {
        if point.tick >= self.length {
            return Err(PlaylistError::InvalidTick(point.tick));
        }
        if self.points.iter().any(|known| known.tick == point.tick) {
            return Err(PlaylistError::DuplicatePoint(point.tick));
        }
        self.points.push(point);
        self.points.sort_by_key(|known| known.tick);
        Ok(self
            .points
            .iter()
            .position(|known| known.tick == point.tick)
            .unwrap_or(0))
    }

    /// Remove one point, unless the mode minimum would be crossed.
    pub fn remove_point(&mut self, index: usize) -> Result<AutomationPoint, PlaylistError> {
        if index >= self.points.len() {
            return Err(PlaylistError::InvalidPoint(index));
        }
        let remaining = self.points.len() - 1;
        if remaining < self.mode.minimum_points() {
            return Err(PlaylistError::TooFewPoints {
                minimum: self.mode.minimum_points(),
                remaining,
            });
        }
        Ok(self.points.remove(index))
    }

    /// Move one point to a new tick and value.
    pub fn move_point(
        &mut self,
        index: usize,
        tick: Tick,
        value: f64,
    ) -> Result<(), PlaylistError> {
        if index >= self.points.len() {
            return Err(PlaylistError::InvalidPoint(index));
        }
        if tick < 0 || tick >= self.length {
            return Err(PlaylistError::InvalidTick(tick));
        }
        if !value.is_finite() {
            return Err(PlaylistError::InvalidGain(value as f32));
        }
        if self
            .points
            .iter()
            .enumerate()
            .any(|(other, point)| other != index && point.tick == tick)
        {
            return Err(PlaylistError::DuplicatePoint(tick));
        }
        self.points[index].tick = tick;
        self.points[index].value = value;
        self.points.sort_by_key(|point| point.tick);
        Ok(())
    }

    /// Set one point tension.
    pub fn set_tension(&mut self, index: usize, tension: f64) -> Result<(), PlaylistError> {
        if index >= self.points.len() {
            return Err(PlaylistError::InvalidPoint(index));
        }
        if !tension.is_finite() {
            return Err(PlaylistError::InvalidGain(tension as f32));
        }
        self.points[index].tension = tension;
        Ok(())
    }

    /// Set one point curve mode.
    pub fn set_curve(&mut self, index: usize, curve: CurveMode) -> Result<(), PlaylistError> {
        if index >= self.points.len() {
            return Err(PlaylistError::InvalidPoint(index));
        }
        self.points[index].curve = curve;
        Ok(())
    }

    /// Value at a song tick. The point list is clip-local, so the clip offset
    /// is removed before the lookup. Outside the clip the result is zero.
    pub fn value_at(&self, tick: Tick) -> f64 {
        if tick < self.start || tick >= self.end() || self.points.is_empty() {
            return 0.0;
        }
        let local = tick - self.start;
        if local <= self.points[0].tick {
            return self.points[0].value;
        }
        let last = self.points[self.points.len() - 1];
        if local >= last.tick {
            return last.value;
        }
        for pair in self.points.windows(2) {
            let [a, b] = pair else {
                continue;
            };
            if local < a.tick || local >= b.tick {
                continue;
            }
            let span = (b.tick - a.tick) as f64;
            if span <= 0.0 {
                return b.value;
            }
            let t = (local - a.tick) as f64 / span;
            return match a.curve {
                CurveMode::Hold => a.value,
                CurveMode::Linear => a.value + (b.value - a.value) * t,
                CurveMode::Curve => {
                    let curve = 2.0_f64.powf(a.tension);
                    let shaped = t.powf(curve);
                    a.value + (b.value - a.value) * shaped
                }
            };
        }
        last.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(mode: AutomationMode) -> AutomationClip {
        AutomationClip::new(
            1,
            AutomationTarget::new(7, "Volume").unwrap(),
            100,
            96,
            0,
            mode,
        )
        .unwrap()
    }

    #[test]
    fn points_are_sorted_and_duplicates_are_refused() {
        let mut clip = clip(AutomationMode::Envelope);
        clip.add_point(AutomationPoint::new(48, 1.0).unwrap())
            .unwrap();
        clip.add_point(AutomationPoint::new(0, 0.0).unwrap())
            .unwrap();
        assert_eq!(clip.points[0].tick, 0);
        assert_eq!(clip.points[1].tick, 48);
        assert_eq!(
            clip.add_point(AutomationPoint::new(48, 0.5).unwrap()),
            Err(PlaylistError::DuplicatePoint(48))
        );
        assert_eq!(
            clip.add_point(AutomationPoint::new(96, 0.5).unwrap()),
            Err(PlaylistError::InvalidTick(96))
        );
    }

    #[test]
    fn envelope_keeps_two_points_and_lfo_keeps_one() {
        let mut envelope = clip(AutomationMode::Envelope);
        envelope
            .add_point(AutomationPoint::new(0, 0.0).unwrap())
            .unwrap();
        envelope
            .add_point(AutomationPoint::new(48, 1.0).unwrap())
            .unwrap();
        assert!(envelope.remove_point(0).is_err());

        let mut lfo = clip(AutomationMode::Lfo);
        lfo.add_point(AutomationPoint::new(0, 0.0).unwrap())
            .unwrap();
        assert!(lfo.remove_point(0).is_err());
    }

    #[test]
    fn values_interpolate_and_hold() {
        let mut clip = clip(AutomationMode::Envelope);
        let mut a = AutomationPoint::new(0, 0.0).unwrap();
        a.curve = CurveMode::Linear;
        clip.add_point(a).unwrap();
        let mut b = AutomationPoint::new(48, 1.0).unwrap();
        b.curve = CurveMode::Hold;
        clip.add_point(b).unwrap();
        assert_eq!(clip.value_at(99), 0.0);
        assert_eq!(clip.value_at(100), 0.0);
        assert!((clip.value_at(124) - 0.5).abs() < 1e-9);
        assert_eq!(clip.value_at(148), 1.0);
        assert_eq!(clip.value_at(195), 1.0);
        assert_eq!(clip.value_at(196), 0.0);
    }

    #[test]
    fn values_use_clip_local_ticks_and_exact_point_boundaries() {
        let mut clip = AutomationClip::new(
            1,
            AutomationTarget::new(7, "Volume").unwrap(),
            100,
            96,
            24,
            AutomationMode::Envelope,
        )
        .unwrap();
        let mut a = AutomationPoint::new(0, 0.0).unwrap();
        a.curve = CurveMode::Linear;
        clip.add_point(a).unwrap();
        let mut b = AutomationPoint::new(48, 1.0).unwrap();
        b.curve = CurveMode::Hold;
        clip.add_point(b).unwrap();
        clip.add_point(AutomationPoint::new(72, 0.0).unwrap())
            .unwrap();
        assert_eq!(clip.value_at(100), 0.0);
        assert!((clip.value_at(124) - 0.5).abs() < 1e-9);
        assert_eq!(clip.value_at(148), 1.0);
        assert_eq!(clip.value_at(172), 0.0);
    }
}
