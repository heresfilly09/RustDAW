//! Dashboard MIDI controller mapping.
//!
//! A [`ControlSurface`] holds a list of [`Mapping`] records. Each record binds
//! one MIDI control change or note to one target parameter with a range and a
//! response curve. Learn mode waits for the next MIDI message and binds it to
//! the pending target. Incoming messages update the mapping and return the
//! parameter values to apply. Seven-bit CC, 14-bit CC pairs and notes are
//! supported.

use serde::{Deserialize, Serialize};

use crate::StockError;

/// Highest MIDI channel number (channel is zero-based).
pub const MAX_CHANNEL: u8 = 15;

/// Highest MIDI control or note number.
pub const MAX_NUMBER: u8 = 127;

/// Highest 14-bit control value.
pub const MAX_14BIT: u16 = 16_383;

/// MIDI message that drives a mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum MidiSource {
    /// Control change message.
    ControlChange {
        /// MIDI channel, `0..=15`.
        channel: u8,
        /// Controller number, `0..=127`.
        cc: u8,
    },
    /// Note-on acts as a gate; a note-off sets the value back to zero.
    Note {
        /// MIDI channel, `0..=15`.
        channel: u8,
        /// Note number, `0..=127`.
        note: u8,
    },
}

impl MidiSource {
    /// Build a control change source.
    pub fn control_change(channel: u8, cc: u8) -> Result<Self, StockError> {
        if channel > MAX_CHANNEL {
            return Err(StockError::InvalidValue {
                field: "channel",
                value: f32::from(channel),
            });
        }
        if cc > MAX_NUMBER {
            return Err(StockError::InvalidValue {
                field: "cc",
                value: f32::from(cc),
            });
        }
        Ok(Self::ControlChange { channel, cc })
    }

    /// Build a note source.
    pub fn note(channel: u8, note: u8) -> Result<Self, StockError> {
        if channel > MAX_CHANNEL {
            return Err(StockError::InvalidValue {
                field: "channel",
                value: f32::from(channel),
            });
        }
        if note > MAX_NUMBER {
            return Err(StockError::InvalidValue {
                field: "note",
                value: f32::from(note),
            });
        }
        Ok(Self::Note { channel, note })
    }

    /// MIDI channel of the source.
    pub const fn channel(self) -> u8 {
        match self {
            Self::ControlChange { channel, .. } | Self::Note { channel, .. } => channel,
        }
    }

    /// Display label, such as `Ch 1 CC 74`.
    pub fn label(self) -> String {
        match self {
            Self::ControlChange { channel, cc } => format!("Ch {} CC {cc}", channel + 1),
            Self::Note { channel, note } => format!("Ch {} Note {note}", channel + 1),
        }
    }
}

/// Response curve from the normalized MIDI input (`0..=1`) to the normalized
/// parameter value (`0..=1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MappingCurve {
    /// Straight line.
    Linear,
    /// Fine control near the low end (`x^2`).
    Exponential,
    /// Fine control near the high end (`sqrt(x)`).
    Logarithmic,
    /// Smooth S-curve.
    SCurve,
}

impl MappingCurve {
    /// Shape a normalized input value.
    pub fn shape(self, raw: f32) -> f32 {
        let x = raw.clamp(0.0, 1.0);
        match self {
            Self::Linear => x,
            Self::Exponential => x * x,
            Self::Logarithmic => x.sqrt(),
            Self::SCurve => x * x * (3.0 - 2.0 * x),
        }
    }
}

/// One bound MIDI control.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mapping {
    /// Stable id, starting at 1.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// MIDI message that drives the mapping.
    pub source: MidiSource,
    /// Target parameter id.
    pub target_parameter: u32,
    /// Target display name.
    pub target_name: String,
    /// Lowest target value.
    pub min: f32,
    /// Highest target value.
    pub max: f32,
    /// Response curve.
    pub curve: MappingCurve,
    /// Last normalized MIDI input, `0..=1`.
    pub raw: f32,
    /// Last mapped target value, always inside `min..=max`.
    pub value: f32,
    /// Disabled mappings ignore MIDI input.
    pub enabled: bool,
}

impl Mapping {
    /// Scale a normalized raw value into the target range.
    pub fn mapped_value(&self, raw: f32) -> f32 {
        self.min + (self.max - self.min) * self.curve.shape(raw)
    }

    fn refresh(&mut self) {
        self.raw = self.raw.clamp(0.0, 1.0);
        self.value = self.mapped_value(self.raw);
    }
}

/// One target parameter change produced by MIDI input.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamUpdate {
    /// Mapping that produced the change.
    pub mapping_id: u32,
    /// Target parameter id.
    pub target_parameter: u32,
    /// New target value.
    pub value: f32,
}

/// Pending learn request.
#[derive(Clone, Debug, PartialEq)]
pub struct LearnRequest {
    /// Name for the mapping that will be created.
    pub name: String,
    /// Target parameter id.
    pub target_parameter: u32,
    /// Target display name.
    pub target_name: String,
    /// Lowest target value.
    pub min: f32,
    /// Highest target value.
    pub max: f32,
    /// Response curve.
    pub curve: MappingCurve,
}

/// A set of MIDI controller mappings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ControlSurface {
    mappings: Vec<Mapping>,
    next_id: u32,
    #[serde(skip)]
    learn: Option<LearnRequest>,
}

impl Default for ControlSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl ControlSurface {
    /// Build an empty surface.
    pub fn new() -> Self {
        Self {
            mappings: Vec::new(),
            next_id: 1,
            learn: None,
        }
    }

    /// Every mapping, in creation order.
    pub fn mappings(&self) -> &[Mapping] {
        &self.mappings
    }

    /// Every mapping, for the Dashboard control grid.
    pub fn controls(&self) -> &[Mapping] {
        &self.mappings
    }

    /// Number of mappings.
    pub fn mapping_count(&self) -> usize {
        self.mappings.len()
    }

    /// One mapping by id.
    pub fn mapping(&self, id: u32) -> Option<&Mapping> {
        self.mappings.iter().find(|mapping| mapping.id == id)
    }

    /// Mappings that target one parameter id.
    pub fn mappings_for_target(&self, target_parameter: u32) -> Vec<&Mapping> {
        self.mappings
            .iter()
            .filter(|mapping| mapping.target_parameter == target_parameter)
            .collect()
    }

    /// Add a mapping. A source can drive only one mapping at a time.
    #[allow(clippy::too_many_arguments)]
    pub fn add_mapping(
        &mut self,
        name: impl Into<String>,
        source: MidiSource,
        target_parameter: u32,
        target_name: impl Into<String>,
        min: f32,
        max: f32,
        curve: MappingCurve,
    ) -> Result<u32, StockError> {
        let name = validate_name("name", name.into())?;
        let target_name = validate_name("target_name", target_name.into())?;
        validate_range(min, max)?;
        if self.mappings.iter().any(|mapping| mapping.source == source) {
            return Err(StockError::InvalidValue {
                field: "source",
                value: float_from_source(source),
            });
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let mut mapping = Mapping {
            id,
            name,
            source,
            target_parameter,
            target_name,
            min,
            max,
            curve,
            raw: 0.0,
            value: 0.0,
            enabled: true,
        };
        mapping.refresh();
        self.mappings.push(mapping);
        Ok(id)
    }

    /// Remove a mapping. Returns false when the id is unknown.
    pub fn remove_mapping(&mut self, id: u32) -> bool {
        let before = self.mappings.len();
        self.mappings.retain(|mapping| mapping.id != id);
        self.mappings.len() != before
    }

    /// Remove every mapping and cancel learn.
    pub fn clear(&mut self) {
        self.mappings.clear();
        self.learn = None;
    }

    /// Rename a mapping.
    pub fn rename_mapping(&mut self, id: u32, name: impl Into<String>) -> Result<(), StockError> {
        let name = validate_name("name", name.into())?;
        let mapping = self.mapping_mut(id)?;
        mapping.name = name;
        Ok(())
    }

    /// Change the target of a mapping.
    pub fn retarget_mapping(
        &mut self,
        id: u32,
        target_parameter: u32,
        target_name: impl Into<String>,
    ) -> Result<(), StockError> {
        let target_name = validate_name("target_name", target_name.into())?;
        let mapping = self.mapping_mut(id)?;
        mapping.target_parameter = target_parameter;
        mapping.target_name = target_name;
        Ok(())
    }

    /// Change the target range. The current value is recomputed.
    pub fn set_range(&mut self, id: u32, min: f32, max: f32) -> Result<(), StockError> {
        validate_range(min, max)?;
        let mapping = self.mapping_mut(id)?;
        mapping.min = min;
        mapping.max = max;
        mapping.refresh();
        Ok(())
    }

    /// Change the response curve. The current value is recomputed.
    pub fn set_curve(&mut self, id: u32, curve: MappingCurve) -> Result<(), StockError> {
        let mapping = self.mapping_mut(id)?;
        mapping.curve = curve;
        mapping.refresh();
        Ok(())
    }

    /// Enable or disable a mapping.
    pub fn set_enabled(&mut self, id: u32, enabled: bool) -> Result<(), StockError> {
        let mapping = self.mapping_mut(id)?;
        mapping.enabled = enabled;
        Ok(())
    }

    /// Set a mapping from the UI, without MIDI input. Returns the parameter
    /// update when the mapping is enabled.
    pub fn set_raw(&mut self, id: u32, raw: f32) -> Result<ParamUpdate, StockError> {
        if !raw.is_finite() || !(0.0..=1.0).contains(&raw) {
            return Err(StockError::InvalidValue {
                field: "raw",
                value: raw,
            });
        }
        let mapping = self.mapping_mut(id)?;
        mapping.raw = raw;
        mapping.refresh();
        Ok(ParamUpdate {
            mapping_id: mapping.id,
            target_parameter: mapping.target_parameter,
            value: mapping.value,
        })
    }

    /// Set every mapping back to its lowest value.
    pub fn reset_values(&mut self) {
        for mapping in &mut self.mappings {
            mapping.raw = 0.0;
            mapping.refresh();
        }
    }

    /// Start MIDI learn for a target with the default `0..=1` linear range.
    pub fn begin_learn(&mut self, target_parameter: u32, target_name: impl Into<String>) {
        let target_name = target_name.into();
        self.learn = Some(LearnRequest {
            name: target_name.clone(),
            target_parameter,
            target_name,
            min: 0.0,
            max: 1.0,
            curve: MappingCurve::Linear,
        });
    }

    /// Start MIDI learn with a name, range and curve.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_learn_with(
        &mut self,
        name: impl Into<String>,
        target_parameter: u32,
        target_name: impl Into<String>,
        min: f32,
        max: f32,
        curve: MappingCurve,
    ) -> Result<(), StockError> {
        let name = validate_name("name", name.into())?;
        let target_name = validate_name("target_name", target_name.into())?;
        validate_range(min, max)?;
        self.learn = Some(LearnRequest {
            name,
            target_parameter,
            target_name,
            min,
            max,
            curve,
        });
        Ok(())
    }

    /// Pending learn request.
    pub fn learning(&self) -> Option<&LearnRequest> {
        self.learn.as_ref()
    }

    /// True while the surface waits for a MIDI message to learn.
    pub fn is_learning(&self) -> bool {
        self.learn.is_some()
    }

    /// Cancel learn mode. Returns true when a request was pending.
    pub fn cancel_learn(&mut self) -> bool {
        self.learn.take().is_some()
    }

    /// Handle a control change message. In learn mode the message is bound to
    /// the pending target. Otherwise every enabled mapping with the same
    /// source updates and returns its parameter value.
    pub fn handle_midi(
        &mut self,
        channel: u8,
        cc: u8,
        value: u8,
    ) -> Result<Vec<ParamUpdate>, StockError> {
        let source = MidiSource::control_change(channel, cc)?;
        if value > MAX_NUMBER {
            return Err(StockError::InvalidValue {
                field: "value",
                value: f32::from(value),
            });
        }
        let raw = f32::from(value) / f32::from(MAX_NUMBER);
        if self.learn.is_some() {
            return self.learn_source(source, raw).map(|update| vec![update]);
        }
        Ok(self.update_matching(source, raw))
    }

    /// Alias for [`ControlSurface::handle_midi`].
    pub fn handle_cc(
        &mut self,
        channel: u8,
        cc: u8,
        value: u8,
    ) -> Result<Vec<ParamUpdate>, StockError> {
        self.handle_midi(channel, cc, value)
    }

    /// Handle a 14-bit control change pair. `cc_msb` is the controller number
    /// in `0..=31`; the low seven bits come from `lsb`.
    pub fn handle_midi14(
        &mut self,
        channel: u8,
        cc_msb: u8,
        msb: u8,
        lsb: u8,
    ) -> Result<Vec<ParamUpdate>, StockError> {
        if cc_msb > 31 {
            return Err(StockError::InvalidValue {
                field: "cc_msb",
                value: f32::from(cc_msb),
            });
        }
        let source = MidiSource::control_change(channel, cc_msb)?;
        if msb > MAX_NUMBER {
            return Err(StockError::InvalidValue {
                field: "msb",
                value: f32::from(msb),
            });
        }
        if lsb > MAX_NUMBER {
            return Err(StockError::InvalidValue {
                field: "lsb",
                value: f32::from(lsb),
            });
        }
        let combined = (u16::from(msb) << 7) | u16::from(lsb);
        let raw = f32::from(combined) / f32::from(MAX_14BIT);
        if self.learn.is_some() {
            return self.learn_source(source, raw).map(|update| vec![update]);
        }
        Ok(self.update_matching(source, raw))
    }

    /// Handle a note. A note-on maps the velocity to the range; a note-off
    /// returns the mapping to its lowest value.
    pub fn handle_note(
        &mut self,
        channel: u8,
        note: u8,
        velocity: u8,
        on: bool,
    ) -> Result<Vec<ParamUpdate>, StockError> {
        let source = MidiSource::note(channel, note)?;
        if velocity > MAX_NUMBER {
            return Err(StockError::InvalidValue {
                field: "velocity",
                value: f32::from(velocity),
            });
        }
        let raw = if on {
            f32::from(velocity) / f32::from(MAX_NUMBER)
        } else {
            0.0
        };
        if self.learn.is_some() {
            return self.learn_source(source, raw).map(|update| vec![update]);
        }
        Ok(self.update_matching(source, raw))
    }

    fn mapping_mut(&mut self, id: u32) -> Result<&mut Mapping, StockError> {
        self.mappings
            .iter_mut()
            .find(|mapping| mapping.id == id)
            .ok_or(StockError::InvalidIndex(id as usize))
    }

    /// Bind the learned source to the pending target, replacing any mapping
    /// that already uses that source.
    fn learn_source(&mut self, source: MidiSource, raw: f32) -> Result<ParamUpdate, StockError> {
        let Some(request) = self.learn.take() else {
            return Err(StockError::InvalidValue {
                field: "learn",
                value: 0.0,
            });
        };
        self.mappings.retain(|mapping| mapping.source != source);
        let id = self.add_mapping(
            request.name,
            source,
            request.target_parameter,
            request.target_name,
            request.min,
            request.max,
            request.curve,
        )?;
        let mapping = self.mapping_mut(id)?;
        mapping.raw = raw.clamp(0.0, 1.0);
        mapping.refresh();
        Ok(ParamUpdate {
            mapping_id: mapping.id,
            target_parameter: mapping.target_parameter,
            value: mapping.value,
        })
    }

    fn update_matching(&mut self, source: MidiSource, raw: f32) -> Vec<ParamUpdate> {
        let mut updates = Vec::new();
        let raw = raw.clamp(0.0, 1.0);
        for mapping in &mut self.mappings {
            if !mapping.enabled || mapping.source != source {
                continue;
            }
            mapping.raw = raw;
            mapping.refresh();
            updates.push(ParamUpdate {
                mapping_id: mapping.id,
                target_parameter: mapping.target_parameter,
                value: mapping.value,
            });
        }
        updates
    }
}

fn validate_name(field: &'static str, name: String) -> Result<String, StockError> {
    if name.trim().is_empty() {
        return Err(StockError::InvalidValue { field, value: 0.0 });
    }
    Ok(name)
}

fn validate_range(min: f32, max: f32) -> Result<(), StockError> {
    if !min.is_finite() || !max.is_finite() || min >= max {
        return Err(StockError::InvalidValue {
            field: "range",
            value: min,
        });
    }
    Ok(())
}

fn float_from_source(source: MidiSource) -> f32 {
    match source {
        MidiSource::ControlChange { channel, cc } => f32::from(channel) * 1_000.0 + f32::from(cc),
        MidiSource::Note { channel, note } => f32::from(channel) * 1_000.0 + f32::from(note),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cc(channel: u8, cc: u8) -> MidiSource {
        MidiSource::control_change(channel, cc).unwrap()
    }

    #[test]
    fn sources_validate_and_format() {
        assert_eq!(
            MidiSource::control_change(16, 0).err(),
            Some(StockError::InvalidValue {
                field: "channel",
                value: 16.0,
            })
        );
        assert_eq!(
            MidiSource::control_change(0, 128).err(),
            Some(StockError::InvalidValue {
                field: "cc",
                value: 128.0,
            })
        );
        assert_eq!(
            MidiSource::note(0, 200).err(),
            Some(StockError::InvalidValue {
                field: "note",
                value: 200.0,
            })
        );
        assert_eq!(cc(0, 74).label(), "Ch 1 CC 74");
        assert_eq!(MidiSource::note(2, 36).unwrap().label(), "Ch 3 Note 36");
        assert_eq!(cc(2, 74).channel(), 2);
        assert_eq!(MidiSource::note(5, 60).unwrap().channel(), 5);
    }

    #[test]
    fn learn_assigns_a_cc_and_updates_the_target() {
        let mut surface = ControlSurface::new();
        surface
            .begin_learn_with(
                "Cutoff",
                7,
                "Filter cutoff",
                200.0,
                2_000.0,
                MappingCurve::Linear,
            )
            .unwrap();
        assert!(surface.is_learning());
        assert_eq!(surface.learning().unwrap().name, "Cutoff");

        let updates = surface.handle_midi(2, 74, 64).unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].target_parameter, 7);
        assert_eq!(updates[0].mapping_id, 1);
        let expected = 200.0 + 1_800.0 * 64.0 / 127.0;
        assert!((updates[0].value - expected).abs() < 1e-3);
        assert!(updates[0].value >= 200.0 && updates[0].value <= 2_000.0);
        assert!(!surface.is_learning());
        assert_eq!(surface.mapping_count(), 1);

        let mapping = &surface.mappings()[0];
        assert_eq!(mapping.name, "Cutoff");
        assert_eq!(mapping.target_name, "Filter cutoff");
        assert_eq!(mapping.source, cc(2, 74));
        assert_eq!(mapping.curve, MappingCurve::Linear);
        assert!(mapping.enabled);
        assert!((mapping.raw - 64.0 / 127.0).abs() < 1e-6);
        assert!((mapping.value - expected).abs() < 1e-3);

        // The learned CC now drives the target on later messages.
        let updates = surface.handle_cc(2, 74, 127).unwrap();
        assert_eq!(updates.len(), 1);
        assert!((updates[0].value - 2_000.0).abs() < 1e-3);
        let updates = surface.handle_cc(2, 74, 0).unwrap();
        assert!((updates[0].value - 200.0).abs() < 1e-3);
        // Another CC and another channel do nothing.
        assert!(surface.handle_cc(2, 75, 127).unwrap().is_empty());
        assert!(surface.handle_cc(1, 74, 127).unwrap().is_empty());
        assert!(!surface.cancel_learn());

        let docs = serde_json_like(&surface);
        assert!(docs.contains("Cutoff"));
        assert_eq!(surface.clone(), surface);
    }

    /// Small structural check that the surface derives serde traits: format
    /// the debug text, since this crate has no serde format dependency.
    fn serde_json_like(surface: &ControlSurface) -> String {
        format!("{:?}", surface.mappings())
    }

    #[test]
    fn simple_learn_defaults_to_a_linear_zero_to_one_range() {
        let mut surface = ControlSurface::new();
        surface.begin_learn(3, "Volume");
        let updates = surface.handle_midi(0, 7, 127).unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].target_parameter, 3);
        assert!((updates[0].value - 1.0).abs() < 1e-6);
        let mapping = surface.mapping(1).unwrap();
        assert_eq!(mapping.name, "Volume");
        assert_eq!(mapping.min, 0.0);
        assert_eq!(mapping.max, 1.0);
        assert_eq!(mapping.curve, MappingCurve::Linear);
        assert!(surface
            .begin_learn_with("", 1, "x", 0.0, 1.0, MappingCurve::Linear)
            .is_err());
        assert!(surface
            .begin_learn_with("x", 1, "y", 1.0, 0.5, MappingCurve::Linear)
            .is_err());
        assert!(!surface.cancel_learn());
        surface.begin_learn(4, "Pan");
        assert!(surface.cancel_learn());
        assert!(!surface.is_learning());
    }

    #[test]
    fn curves_scale_the_raw_value_inside_the_range() {
        assert_eq!(MappingCurve::Linear.shape(0.25), 0.25);
        assert!((MappingCurve::Exponential.shape(0.25) - 0.0625).abs() < 1e-6);
        assert!((MappingCurve::Logarithmic.shape(0.25) - 0.5).abs() < 1e-6);
        assert!((MappingCurve::SCurve.shape(0.25) - 0.15625).abs() < 1e-6);
        for curve in [
            MappingCurve::Linear,
            MappingCurve::Exponential,
            MappingCurve::Logarithmic,
            MappingCurve::SCurve,
        ] {
            assert_eq!(curve.shape(-1.0), 0.0);
            assert_eq!(curve.shape(2.0), 1.0);
        }

        let mut surface = ControlSurface::new();
        let id = surface
            .add_mapping(
                "Exp",
                cc(0, 20),
                1,
                "Param",
                100.0,
                500.0,
                MappingCurve::Exponential,
            )
            .unwrap();
        assert_eq!(id, 1);
        let updates = surface.handle_midi(0, 20, 64).unwrap();
        let raw = 64.0_f32 / 127.0;
        let expected = 100.0 + 400.0 * raw * raw;
        assert!((updates[0].value - expected).abs() < 1e-3);
        assert!(updates[0].value >= 100.0 && updates[0].value <= 500.0);
        surface.set_curve(id, MappingCurve::Logarithmic).unwrap();
        let mapping = surface.mapping(id).unwrap();
        assert!((mapping.value - (100.0 + 400.0 * raw.sqrt())).abs() < 1e-3);
        surface.set_range(id, -10.0, 10.0).unwrap();
        let mapping = surface.mapping(id).unwrap();
        assert!(mapping.value >= -10.0 && mapping.value <= 10.0);
        assert!(surface.set_range(id, 5.0, 5.0).is_err());
        assert!(surface.set_range(id, f32::NAN, 1.0).is_err());
    }

    #[test]
    fn note_mappings_follow_note_on_and_off() {
        let mut surface = ControlSurface::new();
        surface
            .add_mapping(
                "Gate",
                MidiSource::note(0, 60).unwrap(),
                11,
                "Amp",
                0.0,
                1.0,
                MappingCurve::Linear,
            )
            .unwrap();
        let updates = surface.handle_note(0, 60, 127, true).unwrap();
        assert_eq!(updates.len(), 1);
        assert!((updates[0].value - 1.0).abs() < 1e-6);
        let updates = surface.handle_note(0, 60, 0, false).unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].value, 0.0);
        assert!(surface.handle_note(0, 61, 127, true).unwrap().is_empty());
        assert!(surface.handle_note(1, 60, 127, true).unwrap().is_empty());
        let updates = surface.handle_note(0, 60, 64, true).unwrap();
        assert!((updates[0].value - 64.0 / 127.0).abs() < 1e-5);

        // Learn a note source.
        surface
            .begin_learn_with("Drum", 5, "Pitch", 100.0, 200.0, MappingCurve::Linear)
            .unwrap();
        let updates = surface.handle_note(1, 36, 100, true).unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].target_parameter, 5);
        assert_eq!(surface.mapping_count(), 2);
        assert_eq!(
            surface.mapping(2).unwrap().source,
            MidiSource::note(1, 36).unwrap()
        );
        let expected = 100.0 + 100.0 * 100.0 / 127.0;
        assert!((updates[0].value - expected).abs() < 1e-3);
    }

    #[test]
    fn removal_and_disable_stop_updates() {
        let mut surface = ControlSurface::new();
        let id = surface
            .add_mapping("Mix", cc(0, 10), 2, "Mix", 0.0, 1.0, MappingCurve::Linear)
            .unwrap();
        assert_eq!(surface.handle_midi(0, 10, 64).unwrap().len(), 1);
        surface.set_enabled(id, false).unwrap();
        assert!(surface.handle_midi(0, 10, 64).unwrap().is_empty());
        surface.set_enabled(id, true).unwrap();
        assert_eq!(surface.handle_midi(0, 10, 64).unwrap().len(), 1);
        assert!(surface.remove_mapping(id));
        assert!(!surface.remove_mapping(id));
        assert!(surface.handle_midi(0, 10, 64).unwrap().is_empty());
        assert_eq!(surface.mapping_count(), 0);
    }

    #[test]
    fn learning_an_existing_cc_rebinds_it_to_the_new_target() {
        let mut surface = ControlSurface::new();
        surface
            .add_mapping(
                "Old",
                cc(0, 74),
                1,
                "Old target",
                0.0,
                1.0,
                MappingCurve::Linear,
            )
            .unwrap();
        surface.begin_learn(9, "New target");
        let updates = surface.handle_midi(0, 74, 127).unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].target_parameter, 9);
        assert_eq!(updates[0].mapping_id, 2, "a fresh mapping id is issued");
        assert_eq!(surface.mapping_count(), 1);
        let mapping = surface.mapping(2).unwrap();
        assert_eq!(mapping.name, "New target");
        assert_eq!(mapping.target_parameter, 9);
        assert_eq!(surface.mappings_for_target(9).len(), 1);
        assert!(surface.mappings_for_target(1).is_empty());
    }

    #[test]
    fn duplicates_and_bad_ranges_are_rejected() {
        let mut surface = ControlSurface::new();
        assert!(surface
            .add_mapping("", cc(0, 1), 0, "x", 0.0, 1.0, MappingCurve::Linear)
            .is_err());
        assert!(surface
            .add_mapping("a", cc(0, 1), 0, " ", 0.0, 1.0, MappingCurve::Linear)
            .is_err());
        assert!(surface
            .add_mapping("a", cc(0, 1), 0, "x", 1.0, 0.0, MappingCurve::Linear)
            .is_err());
        assert!(surface
            .add_mapping(
                "a",
                cc(0, 1),
                0,
                "x",
                0.0,
                f32::INFINITY,
                MappingCurve::Linear
            )
            .is_err());
        let id = surface
            .add_mapping("a", cc(0, 1), 0, "x", 0.0, 1.0, MappingCurve::Linear)
            .unwrap();
        assert_eq!(
            surface
                .add_mapping("b", cc(0, 1), 2, "y", 0.0, 1.0, MappingCurve::Linear)
                .err(),
            Some(StockError::InvalidValue {
                field: "source",
                value: 1.0,
            })
        );
        assert!(surface.rename_mapping(id, " ").is_err());
        assert!(surface.rename_mapping(99, "x").is_err());
        assert!(surface.retarget_mapping(99, 1, "x").is_err());
        assert!(surface.set_curve(99, MappingCurve::Linear).is_err());
        assert!(surface.set_enabled(99, true).is_err());
        surface.rename_mapping(id, "Renamed").unwrap();
        surface.retarget_mapping(id, 4, "Other").unwrap();
        let mapping = surface.mapping(id).unwrap();
        assert_eq!(mapping.name, "Renamed");
        assert_eq!(mapping.target_parameter, 4);
        assert_eq!(mapping.target_name, "Other");
    }

    #[test]
    fn fourteen_bit_cc_uses_both_bytes() {
        let mut surface = ControlSurface::new();
        let id = surface
            .add_mapping(
                "HiRes",
                cc(0, 1),
                6,
                "Cutoff",
                0.0,
                10.0,
                MappingCurve::Linear,
            )
            .unwrap();
        let updates = surface.handle_midi14(0, 1, 127, 127).unwrap();
        assert_eq!(updates.len(), 1);
        assert!((updates[0].value - 10.0).abs() < 1e-3);
        assert_eq!(updates[0].mapping_id, id);
        let updates = surface.handle_midi14(0, 1, 64, 0).unwrap();
        let expected = 10.0 * 8_192.0 / 16_383.0;
        assert!((updates[0].value - expected).abs() < 1e-3);
        assert!((surface.mapping(id).unwrap().raw - 8_192.0 / 16_383.0).abs() < 1e-6);
        // Learn from a 14-bit message stores the controller number.
        surface.begin_learn(3, "Resonance");
        let updates = surface.handle_midi14(1, 7, 127, 0).unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(surface.mappings().last().unwrap().source, cc(1, 7));
    }

    #[test]
    fn direct_set_raw_and_reset_values_keep_the_range() {
        let mut surface = ControlSurface::new();
        let id = surface
            .add_mapping(
                "Direct",
                cc(0, 5),
                1,
                "Gain",
                2.0,
                6.0,
                MappingCurve::Exponential,
            )
            .unwrap();
        let update = surface.set_raw(id, 0.5).unwrap();
        assert!((update.value - (2.0 + 4.0 * 0.25)).abs() < 1e-6);
        assert_eq!(update.mapping_id, id);
        assert!(surface.set_raw(id, 1.5).is_err());
        assert!(surface.set_raw(id, f32::NAN).is_err());
        assert!(surface.set_raw(99, 0.5).is_err());
        surface.set_raw(id, 0.9).unwrap();
        surface.reset_values();
        let mapping = surface.mapping(id).unwrap();
        assert_eq!(mapping.raw, 0.0);
        assert!((mapping.value - 2.0).abs() < 1e-6);
        surface.clear();
        assert_eq!(surface.mapping_count(), 0);
    }

    #[test]
    fn out_of_range_messages_are_rejected() {
        let mut surface = ControlSurface::new();
        assert!(surface.handle_midi(16, 0, 0).is_err());
        assert!(surface.handle_midi(0, 200, 0).is_err());
        assert!(surface.handle_midi(0, 0, 128).is_err());
        assert!(surface.handle_cc(0, 128, 0).is_err());
        assert!(surface.handle_midi14(0, 32, 0, 0).is_err());
        assert!(surface.handle_midi14(0, 1, 128, 0).is_err());
        assert!(surface.handle_midi14(0, 1, 0, 128).is_err());
        assert!(surface.handle_midi14(16, 1, 0, 0).is_err());
        assert!(surface.handle_note(16, 60, 0, true).is_err());
        assert!(surface.handle_note(0, 128, 0, true).is_err());
        assert!(surface.handle_note(0, 60, 128, true).is_err());
        // A bad message during learn must not consume the request.
        surface.begin_learn(1, "Target");
        assert!(surface.handle_midi(20, 0, 0).is_err());
        assert!(surface.is_learning());
        assert_eq!(surface.handle_midi(0, 0, 0).unwrap().len(), 1);
    }
}
