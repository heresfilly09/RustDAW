//! Editor preferences that survive a restart.
//!
//! The theme accent and the panel sizes live in one small JSON file under the
//! user profile. A missing or broken file falls back to the dark defaults, so
//! the editor always opens.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Saved editor preferences.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    /// Accent color as red, green and blue bytes.
    pub accent: [u8; 3],
    /// Width of the left browser panel.
    pub left_width: f32,
    /// Width of the right inspector panel.
    pub right_width: f32,
    /// Show the left browser panel.
    pub show_browser: bool,
    /// Show the right inspector panel.
    pub show_inspector: bool,
    /// Show the bottom status bar.
    pub show_status: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            accent: [255, 184, 76],
            left_width: 240.0,
            right_width: 220.0,
            show_browser: true,
            show_inspector: true,
            show_status: true,
        }
    }
}

impl UiSettings {
    /// Load the preferences from the default file. A missing file is the
    /// default theme.
    pub fn load() -> Self {
        Self::load_from(&Self::default_path())
    }

    /// Load from one file. A read or parse error is the default theme.
    pub fn load_from(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Save to the default file.
    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::default_path())
    }

    /// Save to one file. The parent folder is created on first use.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| error.to_string())?;
        std::fs::write(path, bytes).map_err(|error| error.to_string())
    }

    /// Default preference file under the user profile.
    pub fn default_path() -> PathBuf {
        if let Some(app_data) = std::env::var_os("APPDATA") {
            return PathBuf::from(app_data).join("RustDAW").join("ui.json");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".config")
                .join("rustdaw")
                .join("ui.json");
        }
        PathBuf::from("rustdaw-ui.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_through_a_file() {
        let path = std::env::temp_dir().join(format!(
            "rustdaw-ui-settings-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = UiSettings {
            accent: [12, 34, 56],
            left_width: 300.0,
            right_width: 180.0,
            show_browser: false,
            show_inspector: true,
            show_status: false,
        };
        settings.save_to(&path).unwrap();
        assert_eq!(UiSettings::load_from(&path), settings);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_missing_file_is_the_default_theme() {
        let path = std::env::temp_dir().join("rustdaw-ui-settings-missing.json");
        let _ = std::fs::remove_file(&path);
        assert_eq!(UiSettings::load_from(&path), UiSettings::default());
    }
}
