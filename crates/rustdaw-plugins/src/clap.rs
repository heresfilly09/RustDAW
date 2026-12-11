//! CLAP plugin discovery and registry.
//!
//! CLAP is a C ABI, not COM. The module exports one symbol, `clap_entry`, and
//! the host reads its factory table. The reference has `TCLAPPlugin` (2504 B,
//! 119 slots, unit `CLAPPlug`) with 32 overrides of `TBaseAudioPlugin`, a
//! nested `TCLAPPlugin.TEventList` (40 B), `TCLAPPluginEditor` (128 B) and
//! `TPluginFormatCLAP` (48 B). The strings `CLAP (fx)`, `CLAP (gen)`,
//! `CLAP plugin failed loading: ` and `CLAP plugin failed init function: `
//! name the failure points. `kernel32.dll!GetProcAddress` is imported, so the
//! entry symbol is resolved at run time.
//!
//! See `07-plugin-host.md` section 3.

use crate::PluginError;

/// The one exported symbol of a CLAP module.
pub const ENTRY_SYMBOL: &str = "clap_entry";

/// A CLAP ABI version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct ClapVersion {
    /// Major number. A host and a plugin must share it.
    pub major: u32,
    /// Minor number.
    pub minor: u32,
    /// Revision number.
    pub revision: u32,
}

impl ClapVersion {
    /// Build a version.
    pub const fn new(major: u32, minor: u32, revision: u32) -> Self {
        Self {
            major,
            minor,
            revision,
        }
    }

    /// True when both sides can talk. Only the major number must match.
    pub const fn is_compatible_with(self, host: Self) -> bool {
        self.major == host.major
    }
}

/// The `clap_entry` record of one module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClapEntry {
    /// ABI version written by the plugin.
    pub version: ClapVersion,
}

impl ClapEntry {
    /// The entry symbol.
    pub const fn symbol() -> &'static str {
        ENTRY_SYMBOL
    }

    /// Check the entry against the host version.
    pub fn check(&self, host: ClapVersion) -> Result<(), PluginError> {
        if self.version.is_compatible_with(host) {
            return Ok(());
        }
        Err(PluginError::Clap(format!(
            "ABI {} does not match host {}",
            self.version.major, host.major
        )))
    }
}

/// A plugin role from the CLAP feature list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClapFeature {
    /// A generator.
    Instrument,
    /// An audio effect.
    AudioEffect,
    /// A note effect.
    NoteEffect,
    /// Any other feature string.
    Other(String),
}

impl ClapFeature {
    /// Map a feature string. The match ignores ASCII case.
    pub fn from_name(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "instrument" => Self::Instrument,
            "audio-effect" => Self::AudioEffect,
            "note-effect" | "note-detector" => Self::NoteEffect,
            _ => Self::Other(name.to_string()),
        }
    }

    /// Feature string.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Instrument => "instrument",
            Self::AudioEffect => "audio-effect",
            Self::NoteEffect => "note-effect",
            Self::Other(name) => name,
        }
    }

    /// True for a generator.
    pub const fn is_instrument(&self) -> bool {
        matches!(self, Self::Instrument)
    }
}

/// One CLAP plugin descriptor.
#[derive(Clone, Debug, PartialEq)]
pub struct ClapPluginInfo {
    /// Stable plugin id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Vendor name.
    pub vendor: String,
    /// Plugin version.
    pub version: ClapVersion,
    /// Declared features.
    pub features: Vec<ClapFeature>,
}

impl ClapPluginInfo {
    /// Build a descriptor with no features.
    pub fn new(id: impl Into<String>, name: impl Into<String>, vendor: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            vendor: vendor.into(),
            version: ClapVersion::new(1, 0, 0),
            features: Vec::new(),
        }
    }

    /// Add feature names and return the descriptor.
    pub fn with_features(mut self, features: &[&str]) -> Self {
        self.features = features
            .iter()
            .map(|name| ClapFeature::from_name(name))
            .collect();
        self
    }

    /// Check the id and name rules. The host allows ASCII letters, digits,
    /// `-`, `_` and `.` in an id of 1 to 64 bytes.
    pub fn validate(&self) -> Result<(), PluginError> {
        if self.name.trim().is_empty() {
            return Err(PluginError::Clap("plugin name is empty".into()));
        }
        if self.id.is_empty() || self.id.len() > 64 {
            return Err(PluginError::Clap(format!(
                "bad plugin id length: {}",
                self.id.len()
            )));
        }
        if !self
            .id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err(PluginError::Clap(format!("bad plugin id: {}", self.id)));
        }
        Ok(())
    }

    /// True when the plugin is a generator.
    pub fn is_instrument(&self) -> bool {
        self.features.iter().any(ClapFeature::is_instrument)
    }
}

/// A host registry of CLAP descriptors.
#[derive(Debug, Default)]
pub struct ClapRegistry {
    plugins: Vec<ClapPluginInfo>,
}

impl ClapRegistry {
    /// Start an empty registry.
    pub const fn new() -> Self {
        Self {
            plugins: Vec::new(),
        }
    }

    /// Number of plugins.
    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    /// True when the registry is empty.
    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// Add one descriptor. Its id must be valid and unique.
    pub fn add(&mut self, plugin: ClapPluginInfo) -> Result<usize, PluginError> {
        plugin.validate()?;
        if self.plugins.iter().any(|known| known.id == plugin.id) {
            return Err(PluginError::Clap(format!(
                "duplicate plugin id: {}",
                plugin.id
            )));
        }
        self.plugins.push(plugin);
        Ok(self.plugins.len() - 1)
    }

    /// Find one descriptor by id.
    pub fn find(&self, id: &str) -> Option<&ClapPluginInfo> {
        self.plugins.iter().find(|plugin| plugin.id == id)
    }

    /// Find one descriptor by name.
    pub fn find_by_name(&self, name: &str) -> Option<&ClapPluginInfo> {
        self.plugins.iter().find(|plugin| plugin.name == name)
    }

    /// Instruments only.
    pub fn instruments(&self) -> impl Iterator<Item = &ClapPluginInfo> {
        self.plugins.iter().filter(|plugin| plugin.is_instrument())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: ClapVersion = ClapVersion::new(1, 2, 0);

    #[test]
    fn entry_checks_the_major_version() {
        assert_eq!(ClapEntry::symbol(), "clap_entry");
        let good = ClapEntry {
            version: ClapVersion::new(1, 0, 3),
        };
        assert_eq!(good.check(HOST), Ok(()));
        let bad = ClapEntry {
            version: ClapVersion::new(2, 0, 0),
        };
        assert!(matches!(bad.check(HOST), Err(PluginError::Clap(_))));
    }

    #[test]
    fn feature_names_map_to_roles() {
        assert_eq!(
            ClapFeature::from_name("instrument"),
            ClapFeature::Instrument
        );
        assert_eq!(
            ClapFeature::from_name("Audio-Effect"),
            ClapFeature::AudioEffect
        );
        assert_eq!(
            ClapFeature::from_name("note-effect"),
            ClapFeature::NoteEffect
        );
        assert_eq!(
            ClapFeature::from_name("utility"),
            ClapFeature::Other("utility".into())
        );
        assert_eq!(ClapFeature::Instrument.as_str(), "instrument");
    }

    #[test]
    fn descriptor_checks_id_and_name() {
        let good = ClapPluginInfo::new("com.acme.synth-1", "Acme Synth", "Acme");
        assert_eq!(good.validate(), Ok(()));
        assert_eq!(
            ClapPluginInfo::new("", "Acme", "Acme").validate(),
            Err(PluginError::Clap("bad plugin id length: 0".into()))
        );
        assert!(ClapPluginInfo::new("bad id", "Acme", "Acme")
            .validate()
            .is_err());
        assert!(ClapPluginInfo::new("com.acme", "  ", "Acme")
            .validate()
            .is_err());
        assert!(ClapPluginInfo::new("x".repeat(65), "Acme", "Acme")
            .validate()
            .is_err());
    }

    #[test]
    fn registry_rejects_duplicate_ids() {
        let mut registry = ClapRegistry::new();
        let first = ClapPluginInfo::new("com.acme.fx", "Acme FX", "Acme");
        assert_eq!(registry.add(first.clone()), Ok(0));
        assert!(matches!(
            registry.add(first),
            Err(PluginError::Clap(message)) if message.starts_with("duplicate")
        ));
    }

    #[test]
    fn registry_finds_plugins_by_id_and_role() {
        let mut registry = ClapRegistry::new();
        registry
            .add(
                ClapPluginInfo::new("com.acme.synth", "Synth", "Acme")
                    .with_features(&["instrument"]),
            )
            .unwrap();
        registry
            .add(
                ClapPluginInfo::new("com.acme.echo", "Echo", "Acme")
                    .with_features(&["audio-effect"]),
            )
            .unwrap();
        assert!(registry.find("com.acme.synth").unwrap().is_instrument());
        assert_eq!(registry.find_by_name("Echo").unwrap().id, "com.acme.echo");
        assert_eq!(registry.instruments().count(), 1);
        assert_eq!(registry.len(), 2);
    }

    #[test]
    fn registry_skips_an_invalid_descriptor() {
        let mut registry = ClapRegistry::new();
        assert!(registry
            .add(ClapPluginInfo::new("bad id", "Bad", "Acme"))
            .is_err());
        assert!(registry.is_empty());
    }
}
