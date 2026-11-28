// SPDX-License-Identifier: GPL-3.0-or-later

//! Audio settings model shared by the engine, the persistence layer and the UI.

use std::fmt;

use nih_plug::prelude::{AudioIOLayout, Plugin};
use serde::{Deserialize, Serialize};

/// Sample rates the settings UI offers by default. The actual list is filtered
/// against the device capabilities before Apply is enabled.
pub const COMMON_SAMPLE_RATES: &[u32] = &[44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

/// Buffer sizes the settings UI offers by default (64–2048).
pub const COMMON_BUFFER_SIZES: &[u32] = &[64, 128, 256, 512, 1024, 2048];

/// Default sample rate on first launch.
pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;
/// Default period size on first launch.
pub const DEFAULT_BUFFER_SIZE: u32 = 256;

/// Audio backend selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    /// Platform default: CoreAudio on macOS, WASAPI on Windows, ALSA on Linux.
    Auto,
    /// CPAL's platform host API (CoreAudio / WASAPI / ALSA).
    Cpal,
    /// ASIO through CPAL's `asio` feature. Windows only, opt-in build.
    Asio,
    /// Silent test backend. Only reachable through `--backend dummy` or tests.
    Dummy,
}

impl Default for BackendKind {
    fn default() -> Self {
        BackendKind::Auto
    }
}

impl BackendKind {
    pub fn label(self) -> &'static str {
        match self {
            BackendKind::Auto => "Auto (platform default)",
            BackendKind::Cpal => cpal_label(),
            BackendKind::Asio => "ASIO",
            BackendKind::Dummy => "Dummy (no audio)",
        }
    }

    /// Short label used in the status bar.
    pub fn short_label(self) -> &'static str {
        match self {
            BackendKind::Auto => "Auto",
            BackendKind::Cpal => cpal_short_label(),
            BackendKind::Asio => "ASIO",
            BackendKind::Dummy => "Dummy",
        }
    }

    /// Backends that may be shown in the settings picker. `Dummy` is CLI-only
    /// (FR-42: no silent fallback to dummy) and ASIO only exists on Windows
    /// builds with the feature enabled.
    pub fn selectable() -> Vec<Self> {
        let mut backends = vec![BackendKind::Auto, BackendKind::Cpal];
        if cfg!(all(target_os = "windows", feature = "asio")) {
            backends.push(BackendKind::Asio);
        }
        backends
    }

    pub fn is_test_only(self) -> bool {
        matches!(self, BackendKind::Dummy)
    }
}

fn cpal_label() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "CoreAudio (CPAL)"
    }
    #[cfg(target_os = "windows")]
    {
        "WASAPI (CPAL)"
    }
    #[cfg(target_os = "linux")]
    {
        "ALSA / PipeWire (CPAL)"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        "Platform default (CPAL)"
    }
}

fn cpal_short_label() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "CoreAudio"
    }
    #[cfg(target_os = "windows")]
    {
        "WASAPI"
    }
    #[cfg(target_os = "linux")]
    {
        "ALSA"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        "CPAL"
    }
}

impl fmt::Display for BackendKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// A stable-ish device identity: the device name plus its host API.
///
/// CPAL does not expose persistent device ids. Name + host API is the best
/// available identity; duplicate names within one host are disambiguated in the
/// UI by appending an index. If a saved device disappears the engine reports an
/// error instead of silently opening the default device (FR-33/FR-54).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceId {
    pub name: String,
    pub host: String,
    /// Disambiguates identical names within one host API (CPAL has no stable
    /// device id). 0 for the first occurrence.
    #[serde(default)]
    pub instance: u32,
}

impl DeviceId {
    pub fn new(name: impl Into<String>, host: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            host: host.into(),
            instance: 0,
        }
    }

    pub fn with_instance(mut self, instance: u32) -> Self {
        self.instance = instance;
        self
    }

    /// Display name used by the UI and by diagnostics.
    pub fn label(&self) -> String {
        let base = if self.host.is_empty() {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.host)
        };
        if self.instance > 0 {
            format!("{base} #{}", self.instance + 1)
        } else {
            base
        }
    }

    /// True when the device exists in `candidates`.
    pub fn is_present<'a>(&self, candidates: impl IntoIterator<Item = &'a DeviceId>) -> bool {
        candidates.into_iter().any(|candidate| candidate == self)
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label())
    }
}

/// The persisted audio configuration (`audio.toml`).
///
/// `layout_index` points into the plugin's `AUDIO_IO_LAYOUTS`; `layout_label`
/// is stored as a human-readable guard so a reordered layout list is detected.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioSettings {
    pub schema_version: u32,
    pub backend: BackendKind,
    /// `None` means "no input" (output-only test mode).
    pub input_device: Option<DeviceId>,
    /// `None` means the system default output on first launch.
    pub output_device: Option<DeviceId>,
    pub sample_rate: u32,
    pub buffer_size: u32,
    pub layout_index: usize,
    #[serde(default)]
    pub layout_label: String,
    /// Hardware channel indices, 1-based, for the plugin's stereo L/R inputs.
    #[serde(default = "default_input_l")]
    pub input_l: u32,
    #[serde(default = "default_input_r")]
    pub input_r: u32,
    /// Hardware channel indices, 1-based, for the plugin's stereo L/R outputs.
    #[serde(default = "default_output_l")]
    pub output_l: u32,
    #[serde(default = "default_output_r")]
    pub output_r: u32,
    #[serde(default = "default_true")]
    pub auto_reconnect: bool,
    #[serde(default)]
    pub wasapi_exclusive: bool,
}

fn default_true() -> bool {
    true
}

fn default_input_l() -> u32 {
    1
}
fn default_input_r() -> u32 {
    2
}
fn default_output_l() -> u32 {
    1
}
fn default_output_r() -> u32 {
    2
}

impl AudioSettings {
    /// Defaults for a plugin, with no explicit devices (the engine resolves the
    /// system defaults on first launch).
    pub fn default_for_plugin<P: Plugin>() -> Self {
        let layouts = layout_choices::<P>();
        let stereo = stereo_layout_index(&layouts);
        let first = stereo.map(|index| &layouts[index]);
        Self {
            schema_version: crate::persistence::AUDIO_SCHEMA_VERSION,
            backend: BackendKind::Auto,
            input_device: None,
            output_device: None,
            sample_rate: DEFAULT_SAMPLE_RATE,
            buffer_size: DEFAULT_BUFFER_SIZE,
            layout_index: stereo.unwrap_or(0),
            layout_label: first.map(|layout| layout.label.clone()).unwrap_or_default(),
            input_l: 1,
            input_r: 2,
            output_l: 1,
            output_r: 2,
            auto_reconnect: true,
            wasapi_exclusive: false,
        }
    }

    /// Fill in the layout label for the current index.
    pub fn sync_layout_label(&mut self, layouts: &[LayoutChoice]) {
        if let Some(layout) = layouts.get(self.layout_index) {
            self.layout_label = layout.label.clone();
        }
    }

    /// Force the plugin's stereo layout. All rustomp plugins ship a stereo
    /// variant; the standalone host does not fall back to mono.
    pub fn sync_stereo_layout(&mut self, layouts: &[LayoutChoice]) {
        if let Some(index) = stereo_layout_index(layouts) {
            self.layout_index = index;
            self.layout_label = layouts[index].label.clone();
        }
    }

    /// Basic range validation that does not need access to the devices.
    pub fn validate_basic(&self, layouts: &[LayoutChoice]) -> Result<(), String> {
        if layouts.is_empty() {
            return Err("the plugin declares no usable audio IO layouts".to_owned());
        }
        if self.layout_index >= layouts.len() {
            return Err(format!(
                "layout index {} does not exist (the plugin declares {} layout(s))",
                self.layout_index,
                layouts.len()
            ));
        }
        if !COMMON_SAMPLE_RATES.contains(&self.sample_rate)
            && !(8_000..=384_000).contains(&self.sample_rate)
        {
            return Err(format!(
                "sample rate {} is outside the supported range",
                self.sample_rate
            ));
        }
        if !(64..=8192).contains(&self.buffer_size) {
            return Err(format!(
                "buffer size {} is outside the supported range (64–8192)",
                self.buffer_size
            ));
        }
        if self.input_l == 0 || self.input_r == 0 || self.output_l == 0 || self.output_r == 0 {
            return Err("hardware input/output channel indices must be 1 or greater".to_owned());
        }
        let layout = layouts.get(self.layout_index);
        if !layout
            .map(|layout| layout.input_channels == 2 && layout.output_channels == 2)
            .unwrap_or(false)
        {
            return Err(
                "this standalone requires a stereo (2 in / 2 out) plugin layout".to_owned(),
            );
        }
        if self.backend == BackendKind::Asio && !cfg!(all(target_os = "windows", feature = "asio"))
        {
            return Err("ASIO is only available in Windows builds with --features asio".to_owned());
        }
        if self.backend == BackendKind::Dummy {
            return Err("the dummy backend can only be selected with --backend dummy".to_owned());
        }
        Ok(())
    }

    /// Human-readable one-liner for diagnostics.
    pub fn describe(&self, layouts: &[LayoutChoice]) -> String {
        let layout = layouts
            .get(self.layout_index)
            .map(|layout| layout.label.as_str())
            .unwrap_or("?");
        format!(
            "{} · {} · {} Hz · {} frames · in {}/{} → out {}/{} · {} · auto-reconnect {}",
            self.backend.short_label(),
            self.output_device
                .as_ref()
                .map(DeviceId::label)
                .unwrap_or_else(|| "system default".to_owned()),
            self.sample_rate,
            self.buffer_size,
            self.input_l,
            self.input_r,
            self.output_l,
            self.output_r,
            layout,
            if self.auto_reconnect { "on" } else { "off" }
        )
    }
}

/// One of the plugin's main-IO layouts, with a stable index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutChoice {
    pub index: usize,
    pub label: String,
    pub input_channels: u32,
    pub output_channels: u32,
    pub audio_io_layout: AudioIOLayout,
}

impl LayoutChoice {
    pub fn has_input(&self) -> bool {
        self.input_channels > 0
    }

    pub fn has_output(&self) -> bool {
        self.output_channels > 0
    }
}

impl fmt::Display for LayoutChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

/// All layouts declared by the plugin. The first entry is the default layout.
///
/// Layouts with more input than output channels are skipped: nih-plug's `Buffer`
/// is sized by the main output channels, so the host cannot represent them.
/// The plugin's stereo layout (2 inputs / 2 outputs). Every rustomp plugin
/// ships one; a missing stereo layout is a hard error.
pub fn stereo_layout_index(layouts: &[LayoutChoice]) -> Option<usize> {
    layouts
        .iter()
        .find(|layout| layout.input_channels == 2 && layout.output_channels == 2)
        .map(|layout| layout.index)
}

pub fn layout_choices<P: Plugin>() -> Vec<LayoutChoice> {
    P::AUDIO_IO_LAYOUTS
        .iter()
        .enumerate()
        .filter_map(|(index, layout)| {
            let input = layout
                .main_input_channels
                .map(|channels| channels.get())
                .unwrap_or(0);
            let output = layout
                .main_output_channels
                .map(|channels| channels.get())
                .unwrap_or(0);
            if output == 0 || input > output {
                return None;
            }
            // Auxiliary sidechain ports are out of scope for v1: the processor
            // would have to build silence buffers for every declared port. Such
            // layouts are hidden instead of silently opening an unusable stream.
            if !layout.aux_input_ports.is_empty() || !layout.aux_output_ports.is_empty() {
                return None;
            }
            let label = match (input, output) {
                (0, 1) => "Output only (mono)".to_owned(),
                (0, 2) => "Output only (stereo)".to_owned(),
                (1, 1) => "Mono (1 → 1)".to_owned(),
                (2, 2) => "Stereo (2 → 2)".to_owned(),
                (1, 2) => "Mono → Stereo (1 → 2)".to_owned(),
                (i, o) => format!("{i} → {o} channels"),
            };
            Some(LayoutChoice {
                index,
                label,
                input_channels: input,
                output_channels: output,
                audio_io_layout: *layout,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_labels_are_stable() {
        assert_eq!(BackendKind::Auto.label(), "Auto (platform default)");
        assert_eq!(BackendKind::Dummy.short_label(), "Dummy");
        assert!(BackendKind::selectable().contains(&BackendKind::Auto));
    }

    #[test]
    fn device_identity_uses_name_and_host() {
        let device = DeviceId::new("Built-in Audio", "ALSA");
        assert_eq!(device.label(), "Built-in Audio (ALSA)");
        assert_eq!(device.to_string(), "Built-in Audio (ALSA)");
    }

    fn test_layouts() -> Vec<LayoutChoice> {
        vec![
            LayoutChoice {
                index: 0,
                label: "Stereo (2 → 2)".to_owned(),
                input_channels: 2,
                output_channels: 2,
                audio_io_layout: AudioIOLayout::default(),
            },
            LayoutChoice {
                index: 1,
                label: "Mono (1 → 1)".to_owned(),
                input_channels: 1,
                output_channels: 1,
                audio_io_layout: AudioIOLayout::default(),
            },
        ]
    }

    #[test]
    fn chooses_the_stereo_layout() {
        let layouts = test_layouts();
        assert_eq!(stereo_layout_index(&layouts), Some(0));
    }

    #[test]
    fn missing_stereo_layout_is_rejected() {
        let layouts = vec![LayoutChoice {
            index: 0,
            label: "Mono (1 → 1)".to_owned(),
            input_channels: 1,
            output_channels: 1,
            audio_io_layout: AudioIOLayout::default(),
        }];
        assert_eq!(stereo_layout_index(&layouts), None);
    }
}
