// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared UI/engine status snapshot.
//!
//! The control thread writes this behind an `RwLock`; the iced shell reads it on
//! every tick. No audio data is stored here — only device/format labels,
//! counters and user-facing errors.

use std::sync::Arc;

use crossbeam_channel::Sender;
use parking_lot::RwLock;

use crate::error::ErrorMessage;
use crate::paths::AppPaths;
use crate::settings::{AudioSettings, BackendKind, DeviceId};
use crate::AppInfo;

/// High-level audio state shown in the status bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Initial device probing / stream start.
    Starting,
    /// Stream is running.
    Running,
    /// Device disappeared; waiting for it to come back.
    Reconnecting,
    /// Not running because of an error (settings UI still usable).
    Error,
    /// Stopped by the user or on exit.
    Stopped,
}

/// The format the engine actually opened (this can differ from the requested
/// settings when the device dictates the sample rate).
#[derive(Clone, Debug, PartialEq)]
pub struct ActualFormat {
    pub backend: BackendKind,
    pub backend_label: String,
    pub input_device: Option<String>,
    pub output_device: String,
    pub sample_rate: u32,
    pub buffer_size: u32,
    pub input_channels: u32,
    pub output_channels: u32,
    pub layout_label: String,
    /// Estimated round-trip latency in milliseconds (buffer + plugin latency).
    pub latency_ms: f32,
    /// Latency reported by the plugin through `set_latency_samples()`.
    pub plugin_latency_samples: u32,
    pub dummy: bool,
}

impl ActualFormat {
    pub fn one_line(&self) -> String {
        format!(
            "{} · {} Hz · {} frames · {:.1} ms · {} → {}",
            self.backend_label,
            self.sample_rate,
            self.buffer_size,
            self.latency_ms,
            self.input_channels,
            self.output_channels
        )
    }
}

/// One enumerable device.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub id: DeviceId,
    pub is_default: bool,
    /// Highest channel count supported by the device for this direction.
    pub channels: u32,
    /// Channel names reported by the platform, in channel order. Empty when
    /// the backend has no names; the UI then uses `Input N`/`Output N`.
    pub channel_names: Vec<String>,
    /// Common sample rates supported by at least one configuration.
    pub sample_rates: Vec<u32>,
    /// Supported period range if the backend reports one.
    pub buffer_range: Option<(u32, u32)>,
}

impl DeviceInfo {
    pub fn supports_sample_rate(&self, sample_rate: u32) -> bool {
        self.sample_rates.is_empty() || self.sample_rates.contains(&sample_rate)
    }

    pub fn supports_buffer_size(&self, buffer_size: u32) -> bool {
        match self.buffer_range {
            Some((min, max)) => (min..=max).contains(&buffer_size),
            None => true,
        }
    }
}

/// Device lists for the current backend. Empty for dummy, which does not
/// expose selectable CPAL devices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceCatalog {
    pub backend: BackendKind,
    pub backend_label: String,
    pub inputs: Vec<DeviceInfo>,
    pub outputs: Vec<DeviceInfo>,
    pub error: Option<ErrorMessage>,
}

impl DeviceCatalog {
    pub fn find_input(&self, id: &DeviceId) -> Option<&DeviceInfo> {
        self.inputs.iter().find(|device| &device.id == id)
    }

    pub fn find_output(&self, id: &DeviceId) -> Option<&DeviceInfo> {
        self.outputs.iter().find(|device| &device.id == id)
    }

    /// Sample rates supported by both the selected input (if any) and output.
    pub fn common_sample_rates(
        &self,
        input: Option<&DeviceId>,
        output: Option<&DeviceId>,
    ) -> Vec<u32> {
        let mut rates: Option<Vec<u32>> = None;
        let mut intersect = |device: &DeviceInfo| {
            rates = Some(match rates.take() {
                None => device.sample_rates.clone(),
                Some(current) => current
                    .into_iter()
                    .filter(|rate| device.sample_rates.contains(rate))
                    .collect(),
            });
        };
        if let Some(info) = input.and_then(|id| self.find_input(id)) {
            intersect(info);
        }
        if let Some(info) = output.and_then(|id| self.find_output(id)) {
            intersect(info);
        }
        let mut rates = rates.unwrap_or_default();
        rates.sort_unstable();
        rates.dedup();
        rates
    }

    pub fn buffer_range(
        &self,
        input: Option<&DeviceId>,
        output: Option<&DeviceId>,
    ) -> Option<(u32, u32)> {
        let input_range = input
            .and_then(|id| self.find_input(id))
            .and_then(|info| info.buffer_range);
        let output_range = output
            .and_then(|id| self.find_output(id))
            .and_then(|info| info.buffer_range);
        match (input_range, output_range) {
            (Some(a), Some(b)) => Some((a.0.max(b.0), a.1.min(b.1))),
            (Some(range), None) | (None, Some(range)) => Some(range),
            (None, None) => None,
        }
    }
}

/// A full status snapshot. Cloned by the UI on every tick, so it stays small.
#[derive(Clone, Debug)]
pub struct UiStatus {
    pub phase: Phase,
    pub actual: Option<ActualFormat>,
    /// The settings the engine is currently using / has saved.
    pub settings: AudioSettings,
    pub catalog: DeviceCatalog,
    /// Current runtime error (non-blocking banner).
    pub error: Option<ErrorMessage>,
    /// One-off notice, e.g. a corrupt state file was moved aside.
    pub notice: Option<String>,
    /// Warning from loading `state.toml`.
    pub param_state_warning: Option<String>,
    pub xruns: u64,
    pub callbacks: u64,
    /// Peak output level since the last snapshot (linear 0..1).
    pub peak: f32,
    pub reconnect_attempt: u32,
    /// `true` when the current run uses the silent test backend (CLI only).
    pub dummy_forced: bool,
    /// `true` while an Apply command is in flight.
    pub applying: bool,
}

impl Phase {
    pub fn is_running(self) -> bool {
        matches!(self, Phase::Running | Phase::Starting)
    }
}

impl UiStatus {
    pub fn new(settings: AudioSettings) -> Self {
        Self {
            phase: Phase::Stopped,
            actual: None,
            settings,
            catalog: DeviceCatalog::default(),
            error: None,
            notice: None,
            param_state_warning: None,
            xruns: 0,
            callbacks: 0,
            peak: 0.0,
            reconnect_attempt: 0,
            dummy_forced: false,
            applying: false,
        }
    }
}

/// Commands sent from the iced shell to the audio control thread.
#[derive(Debug)]
pub(crate) enum UiCommand {
    Apply(AudioSettings),
    ResetAudio,
    ResetParams,
    RefreshDevices,
    /// Enumerate devices for the backend currently selected in the settings
    /// draft. This lets the picker show ASIO devices before Apply is pressed;
    /// it does not open or change the audio stream.
    PreviewBackend(BackendKind),
    /// Open the ASIO driver's own control panel (Windows + `asio` only).
    OpenAsioPanel,
    Stop,
}

/// State shared by the UI, the control thread and the app driver.
pub(crate) struct AppShared {
    pub status: RwLock<UiStatus>,
    pub commands: Sender<UiCommand>,
    pub info: AppInfo,
    pub paths: AppPaths,
}

impl AppShared {
    pub fn snapshot(&self) -> UiStatus {
        self.status.read().clone()
    }

    pub fn set_write_error(&self, message: impl Into<String>) {
        let message = message.into();
        self.status.write().notice = Some(message);
    }
}

pub(crate) type Shared = Arc<AppShared>;
