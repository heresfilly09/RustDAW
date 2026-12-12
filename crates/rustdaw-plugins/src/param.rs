//! Plugin parameters and sample-accurate automation.
//!
//! VST3 sends automation into a plugin through `IParameterChanges` and
//! `IParamValueQueue`. The reference implements both: `TVST3ParameterChanges`
//! (32 B, 6 slots) and `TVST3ParamValueQueue` (40 B, 7 slots, unit `VST3Plug`).
//! Those counts match the published interfaces: 3 `FUnknown` slots plus 3 for
//! `IParameterChanges` (count, get, add) and 4 for `IParamValueQueue` (id,
//! point count, get point, add point). The queued value is
//! `TVST3Plug.TVST3ParamValue`, held in a `TArray`.
//!
//! Edits that go the other way, from the plugin to the host, use
//! `IComponentHandler` (`TVST3ComponentHandler` 32 B, 7 slots, with 2 and 3
//! variants) and the 28-slot `IAudioPluginHost` (`AudioPlugIntf`). Menu strings
//! come from `TParamMenuInfo` (40 B) and `TVST3ParamMenuInfo` (312 B).
//!
//! See `07-plugin-host.md` section 4.

use crate::PluginError;

/// One parameter of a plugin.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamInfo {
    /// Stable parameter id.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// Lower bound in plain units.
    pub min: f32,
    /// Upper bound in plain units.
    pub max: f32,
    /// Value at load time, in plain units.
    pub default: f32,
    /// Unit string, such as `dB` or `ms`.
    pub unit: String,
}

impl ParamInfo {
    /// Build a parameter with the mid value as its default.
    pub fn new(id: u32, name: impl Into<String>, min: f32, max: f32) -> Result<Self, PluginError> {
        if !min.is_finite() || !max.is_finite() || min >= max {
            return Err(PluginError::InvalidRange { min, max });
        }
        Ok(Self {
            id,
            name: name.into(),
            min,
            max,
            default: min + (max - min) / 2.0,
            unit: String::new(),
        })
    }

    /// Set the default value. It must be inside the range.
    pub fn with_default(mut self, value: f32) -> Result<Self, PluginError> {
        if !value.is_finite() || value < self.min || value > self.max {
            return Err(PluginError::InvalidRange {
                min: self.min,
                max: self.max,
            });
        }
        self.default = value;
        Ok(self)
    }

    /// Set the unit string.
    pub fn with_unit(mut self, unit: impl Into<String>) -> Self {
        self.unit = unit.into();
        self
    }

    /// Clamp a plain value to the range.
    pub fn clamp(&self, value: f32) -> f32 {
        value.clamp(self.min, self.max)
    }

    /// Map a plain value to the normalized 0..1 range. A non-finite value
    /// maps to the lower bound.
    pub fn normalize(&self, value: f32) -> f32 {
        if !value.is_finite() {
            return 0.0;
        }
        ((value - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
    }

    /// Map a normalized 0..1 value to plain units. A non-finite value maps to
    /// the lower bound.
    pub fn denormalize(&self, normalized: f32) -> f32 {
        if !normalized.is_finite() {
            return self.min;
        }
        self.min + normalized.clamp(0.0, 1.0) * (self.max - self.min)
    }
}

/// A set of parameters with unique ids.
#[derive(Debug, Default)]
pub struct ParamSet {
    params: Vec<ParamInfo>,
}

impl ParamSet {
    /// Start an empty set.
    pub const fn new() -> Self {
        Self { params: Vec::new() }
    }

    /// Add one parameter.
    pub fn add(&mut self, param: ParamInfo) -> Result<usize, PluginError> {
        if self.params.iter().any(|known| known.id == param.id) {
            return Err(PluginError::DuplicateParam { id: param.id });
        }
        self.params.push(param);
        Ok(self.params.len() - 1)
    }

    /// Number of parameters.
    pub fn len(&self) -> usize {
        self.params.len()
    }

    /// True when the set is empty.
    pub fn is_empty(&self) -> bool {
        self.params.is_empty()
    }

    /// One parameter by id.
    pub fn get(&self, id: u32) -> Option<&ParamInfo> {
        self.params.iter().find(|param| param.id == id)
    }

    /// Normalize a plain value for one id.
    pub fn normalize(&self, id: u32, value: f32) -> Result<f32, PluginError> {
        let param = self.get(id).ok_or(PluginError::InvalidParam { id })?;
        Ok(param.normalize(value))
    }

    /// Default values in id order.
    pub fn defaults(&self) -> Vec<(u32, f32)> {
        self.params
            .iter()
            .map(|param| (param.id, param.default))
            .collect()
    }
}

/// One automation point for one block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamChange {
    /// Sample offset from the block start.
    pub offset: usize,
    /// Parameter id.
    pub id: u32,
    /// Normalized 0..1 value.
    pub value: f32,
}

/// The parameter changes of one block, ordered by offset.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamQueue {
    changes: Vec<ParamChange>,
    frames: usize,
}

impl ParamQueue {
    /// Build a queue for one block length.
    pub fn new(frames: usize) -> Self {
        Self {
            changes: Vec::new(),
            frames,
        }
    }

    /// Block length.
    pub const fn frames(&self) -> usize {
        self.frames
    }

    /// Number of points.
    pub fn len(&self) -> usize {
        self.changes.len()
    }

    /// True when no point waits.
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Add one point. The offset must be inside the block. A second point at
    /// the same offset and id replaces the first, as `addPoint` does.
    pub fn add(&mut self, offset: usize, id: u32, value: f32) -> Result<usize, PluginError> {
        if offset >= self.frames {
            return Err(PluginError::InvalidOffset {
                offset,
                frames: self.frames,
            });
        }
        if !value.is_finite() {
            return Err(PluginError::InvalidValue);
        }
        let point = ParamChange {
            offset,
            id,
            value: value.clamp(0.0, 1.0),
        };
        if let Some(index) = self
            .changes
            .iter()
            .position(|change| change.offset == offset && change.id == id)
        {
            self.changes[index] = point;
            return Ok(index);
        }
        let index = self
            .changes
            .partition_point(|change| (change.offset, change.id) <= (offset, id));
        self.changes.insert(index, point);
        Ok(index)
    }

    /// The points in order.
    pub fn points(&self) -> &[ParamChange] {
        &self.changes
    }

    /// Drop every point. Capacity is kept.
    pub fn clear(&mut self) {
        self.changes.clear();
    }
}

/// Drives one live VST3 parameter from a normalized sample lane.
///
/// `apply` reads one lane point and calls `Vst3Instance::set_parameter` when
/// the value changed. The lane lookup is a binary search over a `Vec`, so the
/// block path allocates nothing. The host calls `apply_block` before it hands
/// the block to the plugin; a value change lands at the block boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct TimelineParamAutomation {
    lane: AutomationLane,
    last_value: Option<f32>,
    applied: u64,
}

impl TimelineParamAutomation {
    /// Build an automation driver for a lane. The lane target is the VST3
    /// parameter id.
    pub fn new(lane: AutomationLane) -> Self {
        Self {
            lane,
            last_value: None,
            applied: 0,
        }
    }

    /// Parameter id that this lane drives.
    pub const fn target(&self) -> u32 {
        self.lane.target()
    }

    /// The lane.
    pub const fn lane(&self) -> &AutomationLane {
        &self.lane
    }

    /// Replace the lane. The change cache is cleared, so the first block
    /// writes even when the first value matches the old one.
    pub fn set_lane(&mut self, lane: AutomationLane) {
        self.lane = lane;
        self.last_value = None;
    }

    /// Number of parameter writes sent to a plugin.
    pub const fn applied(&self) -> u64 {
        self.applied
    }

    /// Forget the last written value. The next block writes again.
    pub fn reset(&mut self) {
        self.last_value = None;
    }

    /// Apply the lane at an absolute sample. Returns the normalized value, or
    /// `None` when the lane has no point. A missing parameter is an error.
    pub fn apply(
        &mut self,
        plugin: &mut crate::vst3::Vst3Instance,
        sample: u64,
    ) -> Result<Option<f32>, PluginError> {
        let Some(value) = self.lane.value_at(sample) else {
            return Ok(None);
        };
        if self.last_value == Some(value) {
            return Ok(Some(value));
        }
        plugin.set_parameter(self.lane.target(), f64::from(value))?;
        self.last_value = Some(value);
        self.applied = self.applied.saturating_add(1);
        Ok(Some(value))
    }

    /// Apply one point at the start of a block. `frames` must be non-zero.
    pub fn apply_block(
        &mut self,
        plugin: &mut crate::vst3::Vst3Instance,
        start_sample: u64,
        frames: usize,
    ) -> Result<Option<f32>, PluginError> {
        if frames == 0 {
            return Ok(None);
        }
        self.apply(plugin, start_sample)
    }
}

/// A normalized automation lane in absolute samples.
#[derive(Clone, Debug, PartialEq)]
pub struct AutomationLane {
    target: u32,
    points: Vec<(u64, f32)>,
}

impl AutomationLane {
    /// Build an empty lane for one parameter.
    pub const fn new(target: u32) -> Self {
        Self {
            target,
            points: Vec::new(),
        }
    }

    /// Parameter id.
    pub const fn target(&self) -> u32 {
        self.target
    }

    /// Number of points.
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// True when no point waits.
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Add a point at an absolute sample. It is clamped to 0..1. A second point
    /// at the same sample replaces the first.
    pub fn add(&mut self, sample: u64, value: f32) -> Result<(), PluginError> {
        if !value.is_finite() {
            return Err(PluginError::InvalidValue);
        }
        let value = value.clamp(0.0, 1.0);
        if let Some(index) = self.points.iter().position(|(at, _)| *at == sample) {
            self.points[index] = (sample, value);
            return Ok(());
        }
        let index = self.points.partition_point(|(at, _)| *at <= sample);
        self.points.insert(index, (sample, value));
        Ok(())
    }

    /// Value at a sample. It holds the end values and ramps in between.
    pub fn value_at(&self, sample: u64) -> Option<f32> {
        let first = self.points.first()?;
        let last = self.points.last()?;
        if sample <= first.0 {
            return Some(first.1);
        }
        if sample >= last.0 {
            return Some(last.1);
        }
        let index = self.points.partition_point(|(at, _)| *at <= sample);
        let (start_at, start_value) = self.points[index - 1];
        let (end_at, end_value) = self.points[index];
        let span = (end_at - start_at) as f32;
        let position = (sample - start_at) as f32;
        Some(start_value + (end_value - start_value) * position / span)
    }

    /// Drop every point.
    pub fn clear(&mut self) {
        self.points.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume() -> ParamInfo {
        ParamInfo::new(7, "Volume", -12.0, 12.0)
            .unwrap()
            .with_default(0.0)
            .unwrap()
            .with_unit("dB")
    }

    #[test]
    fn range_maps_between_plain_and_normalized() {
        let param = volume();
        assert_eq!(param.unit, "dB");
        assert_eq!(param.default, 0.0);
        assert!((param.normalize(0.0) - 0.5).abs() < 1e-6);
        assert!((param.denormalize(0.5) - 0.0).abs() < 1e-6);
        assert_eq!(param.normalize(100.0), 1.0);
        assert_eq!(param.normalize(-100.0), 0.0);
        assert_eq!(param.clamp(20.0), 12.0);
    }

    #[test]
    fn info_rejects_a_bad_range_and_default() {
        assert!(matches!(
            ParamInfo::new(1, "bad", 2.0, 1.0),
            Err(PluginError::InvalidRange { .. })
        ));
        assert!(ParamInfo::new(1, "bad", f32::NAN, 1.0).is_err());
        assert!(ParamInfo::new(1, "ok", 0.0, 1.0)
            .unwrap()
            .with_default(2.0)
            .is_err());
    }

    #[test]
    fn set_keeps_ids_unique_and_normalizes() {
        let mut set = ParamSet::new();
        assert_eq!(set.add(volume()).unwrap(), 0);
        assert_eq!(
            set.add(volume()),
            Err(PluginError::DuplicateParam { id: 7 })
        );
        assert!((set.normalize(7, 0.0).unwrap() - 0.5).abs() < 1e-6);
        assert_eq!(
            set.normalize(8, 0.0),
            Err(PluginError::InvalidParam { id: 8 })
        );
        assert_eq!(set.defaults(), vec![(7, 0.0)]);
    }

    #[test]
    fn queue_orders_offsets_and_replaces_a_duplicate() {
        let mut queue = ParamQueue::new(16);
        queue.add(8, 1, 0.25).unwrap();
        queue.add(0, 1, 0.10).unwrap();
        queue.add(8, 1, 0.50).unwrap();
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.points()[0].offset, 0);
        assert_eq!(queue.points()[1].value, 0.50);
        assert_eq!(queue.points()[1].id, 1);
    }

    #[test]
    fn queue_rejects_offsets_outside_the_block() {
        let mut queue = ParamQueue::new(8);
        assert_eq!(
            queue.add(8, 2, 0.5),
            Err(PluginError::InvalidOffset {
                offset: 8,
                frames: 8
            })
        );
        assert_eq!(queue.add(7, 2, 2.0).unwrap(), 0);
        assert_eq!(queue.points()[0].value, 1.0);
        assert_eq!(queue.add(1, 2, f32::NAN), Err(PluginError::InvalidValue));
    }

    #[test]
    fn non_finite_values_map_to_the_lower_bound() {
        let param = volume();
        assert_eq!(param.normalize(f32::NAN), 0.0);
        assert_eq!(param.denormalize(f32::INFINITY), param.min);
    }

    #[test]
    fn automation_ramps_between_points() {
        let mut lane = AutomationLane::new(3);
        assert_eq!(lane.target(), 3);
        assert_eq!(lane.value_at(0), None);
        lane.add(10, 1.0).unwrap();
        lane.add(0, 0.0).unwrap();
        assert_eq!(lane.len(), 2);
        assert_eq!(lane.value_at(0), Some(0.0));
        assert_eq!(lane.value_at(5), Some(0.5));
        assert_eq!(lane.value_at(10), Some(1.0));
        assert_eq!(lane.value_at(99), Some(1.0));
        assert_eq!(lane.add(5, 0.25), Ok(()));
        assert_eq!(lane.len(), 3);
        assert_eq!(lane.value_at(5), Some(0.25));
        assert_eq!(lane.add(6, f32::NAN), Err(PluginError::InvalidValue));
    }

    #[test]
    fn automation_clamps_and_clears() {
        let mut lane = AutomationLane::new(1);
        lane.add(0, -2.0).unwrap();
        lane.add(8, 3.0).unwrap();
        assert_eq!(lane.value_at(4), Some(0.5));
        lane.clear();
        assert!(lane.is_empty());
        assert_eq!(lane.value_at(0), None);
    }
}
