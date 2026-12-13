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
    rustdaw_instruments::preset_instrument(name, sample_rate)
        .map_err(|error| ProjectError::InvalidProject(format!("built-in instrument: {error}")))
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
}
