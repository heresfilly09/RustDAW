//! Map a saved track instrument name to a built-in preset.
//!
//! The sound banks live in `rustdaw-instruments`; this module only turns its
//! error into a project error. Unknown names return `None`, so the engine keeps
//! its sine fallback.

use rustdaw_engine::Instrument;

use crate::ProjectError;

/// Build the built-in instrument named by a track, or `None` for a name that
/// is not built in. The returned instrument uses the given sample rate.
pub fn builtin_instrument(
    name: &str,
    sample_rate: u32,
) -> Result<Option<Box<dyn Instrument>>, ProjectError> {
    if let Some(instrument) = stock_instrument(name, sample_rate) {
        return Ok(Some(instrument));
    }
    rustdaw_instruments::preset_instrument(name, sample_rate)
        .map_err(|error| ProjectError::InvalidProject(format!("built-in instrument: {error}")))
}

/// Build one clean-room FL stock generator clone by its key or display name.
fn stock_instrument(name: &str, sample_rate: u32) -> Option<Box<dyn Instrument>> {
    match name.to_ascii_lowercase().as_str() {
        "three_osc" | "3xosc" | "3x osc" => {
            Some(Box::new(rustdaw_stock::ThreeOsc::new(sample_rate).ok()?))
        }
        "sytrus" => Some(Box::new(rustdaw_stock::Sytrus::new(sample_rate).ok()?)),
        "flex" => Some(Box::new(rustdaw_stock::Flex::new(sample_rate).ok()?)),
        "directwave" => Some(Box::new(rustdaw_stock::DirectWave::new(sample_rate).ok()?)),
        "fpc" => Some(Box::new(rustdaw_stock::Fpc::new(sample_rate).ok()?)),
        "slicex" => Some(Box::new(rustdaw_stock::Slicex::new(sample_rate).ok()?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_names_map_to_the_built_in_presets() {
        for name in ["drums", "808", "fm", "pad", "synth"] {
            assert!(
                builtin_instrument(name, 48_000).unwrap().is_some(),
                "{name} did not build"
            );
        }
        assert!(builtin_instrument("sine", 48_000).unwrap().is_none());
        assert!(builtin_instrument("Surge XT", 48_000).unwrap().is_none());
    }

    #[test]
    fn stock_generator_keys_build_instruments() {
        for name in ["three_osc", "Sytrus", "FLEX", "DirectWave", "FPC", "Slicex"] {
            assert!(
                builtin_instrument(name, 48_000).unwrap().is_some(),
                "{name} did not build"
            );
        }
    }
}
