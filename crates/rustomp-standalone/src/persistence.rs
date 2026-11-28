// SPDX-License-Identifier: GPL-3.0-or-later

//! Persistent state: `audio.toml` (audio configuration) and `state.toml`
//! (last-session parameter snapshot).
//!
//! Both use a schema version, atomic writes and a `.bak` copy. A corrupt or
//! unsupported file is moved to `<name>.corrupt-<timestamp>` and the app starts
//! with defaults. `state.toml` is *not* a preset library: there is exactly one
//! snapshot per app id.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::paths::{backup_corrupt, read_toml_text, write_toml, AppPaths};
use crate::settings::{AudioSettings, BackendKind};

/// Current `audio.toml` schema version.
pub const AUDIO_SCHEMA_VERSION: u32 = 1;
/// Current `state.toml` schema version.
pub const STATE_SCHEMA_VERSION: u32 = 1;

/// Result of loading a persisted file.
#[derive(Debug)]
pub(crate) struct Loaded<T> {
    pub value: T,
    /// Warnings to show non-blocking in the UI (and log).
    pub warnings: Vec<String>,
}

/// Load `audio.toml`. Missing files and corrupt files both produce defaults;
/// corrupt files are backed up and reported through `warnings`.
pub(crate) fn load_audio_settings(
    paths: &AppPaths,
    defaults: AudioSettings,
) -> Loaded<AudioSettings> {
    let mut warnings = Vec::new();
    let text = match read_toml_text(&paths.audio) {
        Ok(Some(text)) => text,
        Ok(None) => {
            return Loaded {
                value: defaults,
                warnings,
            }
        }
        Err(error) => {
            warnings.push(format!(
                "Could not read audio.toml ({}). Using the default audio settings.",
                first_line(&format!("{error:#}"))
            ));
            return Loaded {
                value: defaults,
                warnings,
            };
        }
    };

    let mut document: toml::Value = match toml::from_str(&text) {
        Ok(document) => document,
        Err(error) => {
            let backup = backup_corrupt(&paths.audio, "invalid TOML");
            warnings.push(format!(
                "audio.toml could not be parsed ({}). It was moved to {} and the defaults are \
                 being used.",
                first_line(&error.to_string()),
                backup
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|_| "the backup location".to_owned())
            ));
            return Loaded {
                value: defaults,
                warnings,
            };
        }
    };
    // JACK support was removed. Migrate old settings to the platform default
    // instead of treating the whole file as corrupt.
    let jack_removed = document.get("backend").and_then(toml::Value::as_str) == Some("jack");
    if jack_removed {
        if let Some(table) = document.as_table_mut() {
            table.insert("backend".to_owned(), toml::Value::String("auto".to_owned()));
        }
    }
    let parsed: Result<AudioSettings, _> = document.try_into();
    match parsed {
        Ok(mut settings) => {
            if settings.schema_version != AUDIO_SCHEMA_VERSION {
                let backup = backup_corrupt(&paths.audio, "unsupported schema version");
                warnings.push(format!(
                    "audio.toml uses schema version {} (expected {}). It was moved to {} and the \
                     defaults are being used.",
                    settings.schema_version,
                    AUDIO_SCHEMA_VERSION,
                    backup
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|_| "the backup location".to_owned())
                ));
                return Loaded {
                    value: defaults,
                    warnings,
                };
            }
            if jack_removed {
                warnings.push(
                    "audio.toml selected JACK, which is no longer supported; falling back to the \
                     platform default."
                        .to_owned(),
                );
            }
            if settings.backend == BackendKind::Dummy {
                // Never persist the silent test backend (FR-42).
                settings.backend = BackendKind::Auto;
                warnings.push(
                    "audio.toml selected the dummy backend; falling back to the platform default."
                        .to_owned(),
                );
            }
            // Normalise obviously broken values so the UI can still show
            // something usable; the caller validates against the device list.
            if settings.sample_rate < 8_000 || settings.sample_rate > 384_000 {
                settings.sample_rate = defaults.sample_rate;
                warnings
                    .push("audio.toml had an invalid sample rate; reset to default.".to_owned());
            }
            if settings.buffer_size < 64 || settings.buffer_size > 8192 {
                settings.buffer_size = defaults.buffer_size;
                warnings
                    .push("audio.toml had an invalid buffer size; reset to default.".to_owned());
            }
            Loaded {
                value: settings,
                warnings,
            }
        }
        Err(error) => {
            let backup = backup_corrupt(&paths.audio, "invalid TOML");
            warnings.push(format!(
                "audio.toml could not be parsed ({}). It was moved to {} and the defaults are \
                 being used.",
                first_line(&error.to_string()),
                backup
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|_| "the backup location".to_owned())
            ));
            Loaded {
                value: defaults,
                warnings,
            }
        }
    }
}

/// Persist `audio.toml` atomically.
pub(crate) fn save_audio_settings(paths: &AppPaths, settings: &AudioSettings) -> Result<()> {
    paths.ensure()?;
    write_toml(&paths.audio, settings)
        .with_context(|| format!("could not save {}", paths.audio.display()))
}

/// The on-disk `state.toml` document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParamStateFile {
    pub schema_version: u32,
    pub app_id: String,
    pub plugin_version: String,
    #[serde(default)]
    pub parameters: BTreeMap<String, toml::Value>,
}

impl ParamStateFile {
    pub(crate) fn new(
        app_id: impl Into<String>,
        plugin_version: impl Into<String>,
        parameters: BTreeMap<String, toml::Value>,
    ) -> Self {
        Self {
            schema_version: STATE_SCHEMA_VERSION,
            app_id: app_id.into(),
            plugin_version: plugin_version.into(),
            parameters,
        }
    }
}

/// Parameters loaded from `state.toml`, plus any non-blocking warnings.
#[derive(Debug, Default)]
pub(crate) struct LoadedParams {
    pub values: BTreeMap<String, toml::Value>,
    /// `Some(message)` when the file existed but had to be ignored.
    pub warning: Option<String>,
}

/// Load the last-session parameter snapshot. Missing, corrupt, foreign and
/// wrong-schema files all result in "no values" plus an optional warning; they
/// never prevent startup (FR-95).
pub(crate) fn load_parameter_state(paths: &AppPaths, expected_app_id: &str) -> LoadedParams {
    let text = match read_toml_text(&paths.state) {
        Ok(Some(text)) => text,
        Ok(None) => return LoadedParams::default(),
        Err(error) => {
            return LoadedParams {
                warning: Some(format!(
                    "Could not read state.toml ({}). Starting with the plugin defaults.",
                    first_line(&format!("{error:#}"))
                )),
                ..Default::default()
            }
        }
    };

    match toml::from_str::<ParamStateFile>(&text) {
        Ok(state) => {
            if state.schema_version != STATE_SCHEMA_VERSION {
                let backup = backup_corrupt(&paths.state, "unsupported schema version");
                return LoadedParams {
                    warning: Some(format!(
                        "state.toml uses schema version {} (expected {}). It was moved to {}; \
                         the plugin defaults are being used.",
                        state.schema_version,
                        STATE_SCHEMA_VERSION,
                        backup
                            .map(|path| path.display().to_string())
                            .unwrap_or_else(|_| "the backup location".to_owned())
                    )),
                    ..Default::default()
                };
            }
            if state.app_id != expected_app_id {
                return LoadedParams {
                    warning: Some(format!(
                        "state.toml belongs to app id {:?} but this app is {:?}; the file is left \
                         untouched and the plugin defaults are being used.",
                        state.app_id, expected_app_id
                    )),
                    ..Default::default()
                };
            }
            let mut warning = None;
            if !state.plugin_version.is_empty() {
                // Informational: parameter IDs are the compatibility contract, not
                // the version string. Unknown/missing IDs are handled per parameter.
                log::info!(
                    "state.toml was written by plugin version {} (current {})",
                    state.plugin_version,
                    env!("CARGO_PKG_VERSION")
                );
            }
            if state.parameters.is_empty() {
                warning = Some("state.toml contains no parameter values.".to_owned());
            }
            LoadedParams {
                values: state.parameters,
                warning,
            }
        }
        Err(error) => {
            let backup = backup_corrupt(&paths.state, "invalid TOML");
            LoadedParams {
                warning: Some(format!(
                    "state.toml could not be parsed ({}). It was moved to {}; the plugin defaults \
                     are being used.",
                    first_line(&error.to_string()),
                    backup
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|_| "the backup location".to_owned())
                )),
                ..Default::default()
            }
        }
    }
}

/// Persist `state.toml` atomically (keeping the previous file as `.bak`).
pub(crate) fn save_parameter_state(
    paths: &AppPaths,
    app_id: &str,
    plugin_version: &str,
    parameters: BTreeMap<String, toml::Value>,
) -> Result<()> {
    paths.ensure()?;
    let state = ParamStateFile::new(app_id, plugin_version, parameters);
    write_toml(&paths.state, &state)
        .with_context(|| format!("could not save {}", paths.state.display()))
}

/// Delete `audio.toml` and/or `state.toml` (and their `.bak` copies).
pub(crate) fn reset_files(paths: &AppPaths, audio: bool, state: bool) {
    if audio {
        let _ = std::fs::remove_file(&paths.audio);
        let _ = std::fs::remove_file(paths.audio.with_extension("toml.bak"));
    }
    if state {
        let _ = std::fs::remove_file(&paths.state);
        let _ = std::fs::remove_file(paths.state.with_extension("toml.bak"));
    }
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{AudioSettings, DeviceId};

    fn paths(dir: &std::path::Path) -> AppPaths {
        AppPaths::from_base(dir)
    }

    fn defaults() -> AudioSettings {
        AudioSettings {
            schema_version: AUDIO_SCHEMA_VERSION,
            backend: BackendKind::Auto,
            input_device: Some(DeviceId::new("In", "CoreAudio")),
            output_device: Some(DeviceId::new("Out", "CoreAudio")),
            sample_rate: 48_000,
            buffer_size: 256,
            layout_index: 0,
            layout_label: "Stereo (2 → 2)".to_owned(),
            input_l: 1,
            input_r: 2,
            output_l: 1,
            output_r: 2,
            auto_reconnect: true,
            wasapi_exclusive: false,
        }
    }

    #[test]
    fn audio_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        let settings = defaults();
        save_audio_settings(&paths, &settings).unwrap();
        let loaded = load_audio_settings(&paths, defaults());
        assert_eq!(loaded.value, settings);
        assert!(loaded.warnings.is_empty());
    }

    #[test]
    fn corrupt_audio_is_backed_up() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        paths.ensure().unwrap();
        std::fs::write(&paths.audio, "this is not toml [").unwrap();
        let loaded = load_audio_settings(&paths, defaults());
        assert_eq!(loaded.value, defaults());
        assert_eq!(loaded.warnings.len(), 1);
        assert!(!paths.audio.exists());
        let backups: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1);
    }

    #[test]
    fn removed_jack_backend_falls_back_to_auto() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        let settings = defaults();
        let text = toml::to_string(&settings)
            .unwrap()
            .replace("backend = \"auto\"", "backend = \"jack\"");
        std::fs::write(&paths.audio, text).unwrap();
        let loaded = load_audio_settings(&paths, defaults());
        assert_eq!(loaded.value.backend, BackendKind::Auto);
        assert!(loaded
            .warnings
            .iter()
            .any(|warning| warning.contains("JACK")));
    }

    #[test]
    fn dummy_backend_is_not_restored() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        let mut settings = defaults();
        settings.backend = BackendKind::Dummy;
        std::fs::write(&paths.audio, toml::to_string(&settings).unwrap()).unwrap();
        let loaded = load_audio_settings(&paths, defaults());
        assert_eq!(loaded.value.backend, BackendKind::Auto);
        assert!(!loaded.warnings.is_empty());
    }

    #[test]
    fn state_roundtrip_and_foreign_app_id() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        let mut values = BTreeMap::new();
        values.insert("gain".to_owned(), toml::Value::Float(0.25));
        values.insert("voltage_300".to_owned(), toml::Value::Boolean(false));
        values.insert("tube_model".to_owned(), toml::Value::Integer(2));
        save_parameter_state(&paths, "com.example.app", "0.1.0", values.clone()).unwrap();
        let loaded = load_parameter_state(&paths, "com.example.app");
        assert_eq!(loaded.values, values);
        assert!(loaded.warning.is_none());

        let foreign = load_parameter_state(&paths, "com.example.other");
        assert!(foreign.values.is_empty());
        assert!(foreign.warning.is_some());
        assert!(paths.state.exists(), "foreign state must not be deleted");
    }

    #[test]
    fn corrupt_state_is_backed_up_and_defaults_start() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        paths.ensure().unwrap();
        std::fs::write(&paths.state, "gain = ").unwrap();
        let loaded = load_parameter_state(&paths, "app");
        assert!(loaded.values.is_empty());
        assert!(loaded.warning.is_some());
        assert!(!paths.state.exists());
    }

    #[test]
    fn state_file_has_documented_shape() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        let mut values = BTreeMap::new();
        values.insert("gain".to_owned(), toml::Value::Float(0.5));
        save_parameter_state(&paths, "com.example.app", "0.1.0", values).unwrap();
        let text = std::fs::read_to_string(&paths.state).unwrap();
        assert!(text.contains("schema_version = 1"));
        assert!(text.contains("app_id = \"com.example.app\""));
        assert!(text.contains("[parameters]"));
        assert!(text.contains("gain = 0.5"));
    }
}
