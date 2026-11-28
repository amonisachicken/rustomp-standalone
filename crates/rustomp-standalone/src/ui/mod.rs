// SPDX-License-Identifier: GPL-3.0-or-later

//! Framework-owned iced shell: audio settings sidebar, status bar and the
//! placeholder area where the plugin editor is embedded.
//!
//! The shell is a child baseview window covering the whole parent window. The
//! plugin editor is a second child at the parent origin, drawn on top of the
//! left `editor_size` rectangle. The sidebar is therefore always visible next to
//! the editor, with no second plugin-editor window and no second event loop.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced_baseview::widget::{
    button, checkbox, column, container, pick_list, row, scrollable, text, Space,
};
use iced_baseview::{Alignment, Border, Color, Element, Length, Shadow, Subscription, Task, Theme};
use nih_plug::prelude::Editor;
use parking_lot::Mutex;

use crate::audio::catalog;
use crate::error::ErrorMessage;
use crate::host::Host;
use crate::settings::{layout_choices, AudioSettings, BackendKind, DeviceId, LayoutChoice};
use crate::status::{DeviceInfo, Phase, Shared, UiCommand, UiStatus};
use crate::AppInfo;

const BG: Color = Color::from_rgb(0.071, 0.075, 0.086);
const PANEL: Color = Color::from_rgb(0.105, 0.112, 0.128);
const PANEL_DARK: Color = Color::from_rgb(0.062, 0.066, 0.077);
const TEXT: Color = Color::from_rgb(0.90, 0.91, 0.93);
const MUTED: Color = Color::from_rgb(0.58, 0.61, 0.66);
const FAINT: Color = Color::from_rgb(0.38, 0.41, 0.46);
const ACCENT: Color = Color::from_rgb(0.93, 0.55, 0.22);
const ACCENT_DARK: Color = Color::from_rgb(0.66, 0.36, 0.11);
const ERROR: Color = Color::from_rgb(0.95, 0.45, 0.42);
const ERROR_BG: Color = Color::from_rgb(0.22, 0.105, 0.11);
const OK: Color = Color::from_rgb(0.45, 0.82, 0.52);
const WARN: Color = Color::from_rgb(0.95, 0.75, 0.35);
const STATUS_H: f32 = 40.0;

/// Options for building the shell. `refused` is used by the single-instance
/// error screen; in that case there is no host, editor or audio engine.
/// Where the framework settings panel lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UiLayout {
    /// Editor on the left, settings on the right (roomy screens / small editors).
    Side {
        sidebar_width: u32,
        /// Height of the top row; `max(editor height, 560)`.
        content_height: u32,
    },
    /// Editor on top, settings below (wide editors on 1280×1024-class screens).
    Bottom { settings_height: u32 },
}

pub(crate) struct ShellOptions<P: nih_plug::prelude::Plugin> {
    pub shared: Shared,
    pub host: Option<Arc<Host<P>>>,
    pub editor: Option<Arc<Mutex<Box<dyn Editor>>>>,
    pub has_editor: bool,
    pub editor_size: (u32, u32),
    pub layout: UiLayout,
    pub refused: Option<String>,
}

impl<P: nih_plug::prelude::Plugin> Clone for ShellOptions<P> {
    fn clone(&self) -> Self {
        Self {
            shared: self.shared.clone(),
            host: self.host.clone(),
            editor: self.editor.clone(),
            has_editor: self.has_editor,
            editor_size: self.editor_size,
            layout: self.layout,
            refused: self.refused.clone(),
        }
    }
}

pub(crate) struct ShellApp<P: nih_plug::prelude::Plugin> {
    shared: Shared,
    info: AppInfo,
    host: Option<Arc<Host<P>>>,
    editor: Option<Arc<Mutex<Box<dyn Editor>>>>,
    has_editor: bool,
    editor_size: (u32, u32),
    layout: UiLayout,
    layouts: Vec<LayoutChoice>,
    status: UiStatus,
    draft: AudioSettings,
    draft_dirty: bool,
    apply_error: Option<String>,
    /// An Apply command was sent and its result has not been observed yet.
    apply_pending: bool,
    last_param_snapshot: BTreeMap<String, toml::Value>,
    reset_armed: bool,
    copied_at: Option<Instant>,
    refused: Option<String>,
    ticks: u64,
}

#[derive(Debug, Clone)]
pub(crate) enum Message {
    Tick,
    BackendSelected(BackendKind),
    InputSelected(DeviceChoice),
    OutputSelected(DeviceChoice),
    SampleRateSelected(u32),
    BufferSelected(u32),
    InputLSelected(ChannelChoice),
    InputRSelected(ChannelChoice),
    OutputLSelected(ChannelChoice),
    OutputRSelected(ChannelChoice),
    AutoReconnectToggled(bool),
    Apply,
    RevertDraft,
    RefreshDevices,
    OpenAsioPanel,
    ResetAudio,
    ResetParams,
    CancelResetParams,
    CopyDiagnostics,
    Quit,
}

/// One hardware channel shown in an Input/Output dropdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChannelChoice {
    pub index: u32,
    pub label: String,
}

impl fmt::Display for ChannelChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

/// A pickable device, including the "system default" and "missing" pseudo
/// entries. `id == None` means the backend default device.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DeviceChoice {
    pub id: Option<DeviceId>,
    pub label: String,
}

impl fmt::Display for DeviceChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

impl DeviceChoice {
    fn system_default() -> Self {
        Self {
            id: None,
            label: "System default".to_owned(),
        }
    }

    fn none() -> Self {
        Self {
            id: None,
            label: "No input".to_owned(),
        }
    }

    fn from_device(device: &DeviceInfo) -> Self {
        Self {
            id: Some(device.id.clone()),
            label: if device.is_default {
                format!("{} · default", device.id.label())
            } else {
                device.id.label()
            },
        }
    }

    fn missing(id: &DeviceId) -> Self {
        Self {
            id: Some(id.clone()),
            label: format!("{} · missing", id.label()),
        }
    }
}

impl<P: nih_plug::prelude::Plugin> ShellApp<P> {
    pub fn new(options: ShellOptions<P>) -> Self {
        let layouts = layout_choices::<P>();
        let status = options.shared.snapshot();
        let draft = status.settings.clone();
        let last_param_snapshot = options
            .host
            .as_ref()
            .map(|host| host.snapshot_parameters())
            .unwrap_or_default();
        let mut app = Self {
            info: options.shared.info.clone(),
            shared: options.shared,
            host: options.host,
            editor: options.editor,
            has_editor: options.has_editor,
            editor_size: options.editor_size,
            layout: options.layout,
            layouts,
            status,
            draft,
            draft_dirty: false,
            apply_error: None,
            apply_pending: false,
            last_param_snapshot,
            reset_armed: false,
            copied_at: None,
            refused: options.refused,
            ticks: 0,
        };
        app.clamp_input_channels();
        app.clamp_output_channels();
        app
    }

    pub fn theme(&self) -> Theme {
        Theme::Dark
    }

    pub fn subscription(&self) -> Subscription<Message> {
        if self.refused.is_some() {
            return Subscription::none();
        }
        iced_futures::backend::default::time::every(Duration::from_millis(100))
            .map(|_| Message::Tick)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                self.ticks += 1;
                self.status = self.shared.snapshot();
                if !self.draft_dirty {
                    self.draft = self.status.settings.clone();
                    self.draft.sync_stereo_layout(&self.layouts);
                    self.clamp_input_channels();
                    self.clamp_output_channels();
                }
                if self.apply_pending {
                    if self.status.applying {
                        // Still in flight.
                    } else if self.status.error.is_some() {
                        // The engine rejected the settings; its banner replaces
                        // the local validation text.
                        self.apply_pending = false;
                    } else if self.status.actual.is_some() {
                        let running =
                            crate::audio::engine::resolve_backend(self.status.settings.backend);
                        let drafted = crate::audio::engine::resolve_backend(self.draft.backend);
                        if running == drafted {
                            // Apply succeeded: drop any stale validation text.
                            self.apply_error = None;
                            self.apply_pending = false;
                        }
                    }
                }
                if let Some(host) = &self.host {
                    host.run_gui_tasks();
                    let snapshot = host.snapshot_parameters();
                    if snapshot != self.last_param_snapshot {
                        self.last_param_snapshot = snapshot;
                        if let Some(editor) = &self.editor {
                            editor.lock().param_values_changed();
                        }
                    }
                }
                if let Some(copied) = self.copied_at {
                    if copied.elapsed() > Duration::from_secs(4) {
                        self.copied_at = None;
                    }
                }
                Task::none()
            }
            Message::BackendSelected(backend) => {
                if self.draft.backend != backend {
                    self.draft.backend = backend;
                    // Device ids are backend-specific (`WASAPI` vs `ASIO` names).
                    // Clear them so the defaults for the new backend are used,
                    // and ask the engine to enumerate that backend before Apply.
                    self.draft.input_device = None;
                    self.draft.output_device = None;
                    self.draft_dirty = true;
                    self.apply_error = None;
                    let _ = self
                        .shared
                        .commands
                        .send(UiCommand::PreviewBackend(backend));
                }
                Task::none()
            }
            Message::InputSelected(choice) => {
                if self.draft.input_device != choice.id {
                    self.draft.input_device = choice.id;
                    self.clamp_input_channels();
                    self.draft_dirty = true;
                    self.apply_error = None;
                }
                Task::none()
            }
            Message::OutputSelected(choice) => {
                if self.draft.output_device != choice.id {
                    self.draft.output_device = choice.id;
                    self.clamp_output_channels();
                    self.draft_dirty = true;
                    self.apply_error = None;
                }
                Task::none()
            }
            Message::SampleRateSelected(rate) => {
                if self.draft.sample_rate != rate {
                    self.draft.sample_rate = rate;
                    self.draft_dirty = true;
                    self.apply_error = None;
                }
                Task::none()
            }
            Message::BufferSelected(size) => {
                if self.draft.buffer_size != size {
                    self.draft.buffer_size = size;
                    self.draft_dirty = true;
                    self.apply_error = None;
                }
                Task::none()
            }
            Message::InputLSelected(choice) => {
                if self.draft.input_l != choice.index {
                    self.draft.input_l = choice.index;
                    self.draft_dirty = true;
                    self.apply_error = None;
                }
                Task::none()
            }
            Message::InputRSelected(choice) => {
                if self.draft.input_r != choice.index {
                    self.draft.input_r = choice.index;
                    self.draft_dirty = true;
                    self.apply_error = None;
                }
                Task::none()
            }
            Message::OutputLSelected(choice) => {
                if self.draft.output_l != choice.index {
                    self.draft.output_l = choice.index;
                    self.draft_dirty = true;
                    self.apply_error = None;
                }
                Task::none()
            }
            Message::OutputRSelected(choice) => {
                if self.draft.output_r != choice.index {
                    self.draft.output_r = choice.index;
                    self.draft_dirty = true;
                    self.apply_error = None;
                }
                Task::none()
            }
            Message::AutoReconnectToggled(value) => {
                self.draft.auto_reconnect = value;
                self.draft_dirty = true;
                Task::none()
            }
            Message::RevertDraft => {
                self.draft = self.status.settings.clone();
                self.draft_dirty = false;
                self.apply_error = None;
                let _ = self
                    .shared
                    .commands
                    .send(UiCommand::PreviewBackend(self.draft.backend));
                Task::none()
            }
            Message::RefreshDevices => {
                let _ = self.shared.commands.send(UiCommand::RefreshDevices);
                Task::none()
            }
            Message::OpenAsioPanel => {
                let _ = self.shared.commands.send(UiCommand::OpenAsioPanel);
                Task::none()
            }
            Message::Apply => {
                match self.validate_draft() {
                    Ok(()) => {
                        let _ = self
                            .shared
                            .commands
                            .send(UiCommand::Apply(self.draft.clone()));
                        self.draft_dirty = false;
                        self.apply_error = None;
                        self.apply_pending = true;
                    }
                    Err(message) => self.apply_error = Some(message),
                }
                Task::none()
            }
            Message::ResetAudio => {
                let _ = self.shared.commands.send(UiCommand::ResetAudio);
                let _ = self
                    .shared
                    .commands
                    .send(UiCommand::PreviewBackend(BackendKind::Auto));
                self.draft_dirty = false;
                self.apply_error = None;
                Task::none()
            }
            Message::ResetParams => {
                if self.reset_armed {
                    let _ = self.shared.commands.send(UiCommand::ResetParams);
                    self.reset_armed = false;
                } else {
                    self.reset_armed = true;
                }
                Task::none()
            }
            Message::CancelResetParams => {
                self.reset_armed = false;
                Task::none()
            }
            Message::CopyDiagnostics => {
                let diagnostics = self.diagnostics();
                self.copied_at = Some(Instant::now());
                iced_baseview::clipboard::write(diagnostics)
            }
            Message::Quit => {
                // Only reachable from the single-instance refusal screen, where
                // no audio/editor resources exist yet.
                std::process::exit(0);
            }
        }
    }

    fn validate_draft(&self) -> Result<(), String> {
        self.draft.validate_basic(&self.layouts)?;
        let mut draft = self.draft.clone();
        draft.sync_stereo_layout(&self.layouts);
        if self.layouts.get(draft.layout_index).is_none() {
            return Err("The selected layout no longer exists.".to_owned());
        }

        let cpal_backend = matches!(
            self.draft.backend,
            BackendKind::Auto | BackendKind::Cpal | BackendKind::Asio
        );
        if !cpal_backend {
            return Ok(());
        }

        // Switching the backend triggers an asynchronous enumeration on the
        // audio control thread. Never validate a WASAPI device list against an
        // ASIO draft (or vice versa); ask the user to retry after the list has
        // arrived.
        let requested = crate::audio::engine::resolve_backend(self.draft.backend);
        let listed = crate::audio::engine::resolve_backend(self.status.catalog.backend);
        if requested != listed {
            return Err(format!(
                "The {} device list is still loading. Wait a moment and press Apply again.",
                self.draft.backend.short_label()
            ));
        }

        let catalog = &self.status.catalog;
        if catalog.outputs.is_empty() && catalog.inputs.is_empty() {
            return Err(
                "No audio devices are available for the selected backend. Check the audio \
                 service, or choose another backend."
                    .to_owned(),
            );
        }

        let output = match self.draft.output_device.as_ref() {
            Some(id) => catalog.find_output(id).ok_or_else(|| {
                format!(
                    "The selected output device \"{}\" is not connected.",
                    id.label()
                )
            })?,
            None => catalog
                .outputs
                .iter()
                .find(|device| device.is_default)
                .or_else(|| catalog.outputs.first())
                .ok_or_else(|| "No output device is available.".to_owned())?,
        };
        if output.channels > 0
            && (draft.output_l > output.channels || draft.output_r > output.channels)
        {
            return Err(format!(
                "\"{}\" has {} output channel(s); selected output channels are {}/{}.",
                output.id.label(),
                output.channels,
                draft.output_l,
                draft.output_r
            ));
        }
        if !output.supports_sample_rate(self.draft.sample_rate) {
            return Err(format!(
                "\"{}\" does not support {} Hz.",
                output.id.label(),
                self.draft.sample_rate
            ));
        }
        if !output.supports_buffer_size(self.draft.buffer_size) {
            return Err(format!(
                "\"{}\" does not support a {} frame buffer.",
                output.id.label(),
                self.draft.buffer_size
            ));
        }

        {
            let input = match self.draft.input_device.as_ref() {
                Some(id) => catalog.find_input(id).ok_or_else(|| {
                    format!(
                        "The selected input device \"{}\" is not connected.",
                        id.label()
                    )
                })?,
                None => catalog
                    .inputs
                    .iter()
                    .find(|device| device.is_default)
                    .or_else(|| catalog.inputs.first())
                    .ok_or_else(|| "No input device is available.".to_owned())?,
            };
            if input.channels > 0
                && (draft.input_l > input.channels || draft.input_r > input.channels)
            {
                return Err(format!(
                    "\"{}\" has {} input channel(s); selected input channels are {}/{}.",
                    input.id.label(),
                    input.channels,
                    draft.input_l,
                    draft.input_r
                ));
            }
            if !input.supports_sample_rate(self.draft.sample_rate) {
                return Err(format!(
                    "\"{}\" does not support {} Hz.",
                    input.id.label(),
                    self.draft.sample_rate
                ));
            }
            if !input.supports_buffer_size(self.draft.buffer_size) {
                return Err(format!(
                    "\"{}\" does not support a {} frame buffer.",
                    input.id.label(),
                    self.draft.buffer_size
                ));
            }
        }

        Ok(())
    }

    fn diagnostics(&self) -> String {
        let mut out = crate::logging::diagnostics_header(&self.info, &self.shared.paths);
        out.push_str(&format!("host version: {}\n", crate::VERSION));
        out.push_str(&format!(
            "phase: {:?}\nsettings: {}\n",
            self.status.phase,
            self.draft.describe(&self.layouts)
        ));
        if let Some(actual) = &self.status.actual {
            out.push_str(&format!(
                "actual: {} ({} Hz, {} frames, {} in / {} out, latency ~{:.1} ms)\ninput: {}\noutput: {}\n",
                actual.backend_label,
                actual.sample_rate,
                actual.buffer_size,
                actual.input_channels,
                actual.output_channels,
                actual.latency_ms,
                actual.input_device.as_deref().unwrap_or("none"),
                actual.output_device,
            ));
        }
        out.push_str(&format!(
            "xruns: {}\ncallbacks: {}\n",
            self.status.xruns, self.status.callbacks
        ));
        if let Some(error) = &self.status.error {
            out.push_str(&format!("error: {}\n", error.to_diagnostics()));
        }
        if let Some(notice) = &self.status.notice {
            out.push_str(&format!("notice: {notice}\n"));
        }
        out.push_str("\ndevices:\n");
        for device in &self.status.catalog.inputs {
            out.push_str(&format!(
                "  in: {} [{} ch, {:?} Hz]{}",
                device.id.label(),
                device.channels,
                device.sample_rates,
                if device.is_default { " (default)" } else { "" }
            ));
            out.push('\n');
        }
        for device in &self.status.catalog.outputs {
            out.push_str(&format!(
                "  out: {} [{} ch, {:?} Hz]{}",
                device.id.label(),
                device.channels,
                device.sample_rates,
                if device.is_default { " (default)" } else { "" }
            ));
            out.push('\n');
        }
        out
    }

    fn backend_options(&self) -> Vec<BackendKind> {
        let mut options = BackendKind::selectable();
        if !options.contains(&self.draft.backend) && !self.draft.backend.is_test_only() {
            options.push(self.draft.backend);
        }
        options
    }

    fn selected_input_info(&self) -> Option<&DeviceInfo> {
        self.draft
            .input_device
            .as_ref()
            .and_then(|id| self.status.catalog.find_input(id))
            .or_else(|| {
                self.status
                    .catalog
                    .inputs
                    .iter()
                    .find(|device| device.is_default)
                    .or_else(|| self.status.catalog.inputs.first())
            })
    }

    fn selected_output_info(&self) -> Option<&DeviceInfo> {
        self.draft
            .output_device
            .as_ref()
            .and_then(|id| self.status.catalog.find_output(id))
            .or_else(|| {
                self.status
                    .catalog
                    .outputs
                    .iter()
                    .find(|device| device.is_default)
                    .or_else(|| self.status.catalog.outputs.first())
            })
    }

    fn channel_label(info: Option<&DeviceInfo>, index: u32, is_input: bool) -> String {
        let fallback = || format!("{} {}", if is_input { "Input" } else { "Output" }, index);
        info.and_then(|device| device.channel_names.get(index.saturating_sub(1) as usize))
            .filter(|name| !name.trim().is_empty())
            .cloned()
            .unwrap_or_else(fallback)
    }

    fn channel_options(&self, info: Option<&DeviceInfo>, is_input: bool) -> Vec<ChannelChoice> {
        let count = info
            .map(|device| device.channels)
            .filter(|channels| *channels > 0)
            .unwrap_or(2)
            .max(1);
        (1..=count)
            .map(|index| ChannelChoice {
                index,
                label: Self::channel_label(info, index, is_input),
            })
            .collect()
    }

    fn selected_channel(options: &[ChannelChoice], index: u32) -> Option<ChannelChoice> {
        options.iter().find(|choice| choice.index == index).cloned()
    }

    fn clamp_input_channels(&mut self) {
        let channels = self
            .selected_input_info()
            .map(|device| device.channels)
            .filter(|channels| *channels > 0)
            .unwrap_or(2);
        self.draft.input_l = self.draft.input_l.clamp(1, channels.max(1));
        self.draft.input_r = self.draft.input_r.clamp(1, channels.max(1));
        if channels == 1 {
            self.draft.input_l = 1;
            self.draft.input_r = 1;
        }
    }

    fn clamp_output_channels(&mut self) {
        let channels = self
            .selected_output_info()
            .map(|device| device.channels)
            .filter(|channels| *channels > 0)
            .unwrap_or(2);
        self.draft.output_l = self.draft.output_l.clamp(1, channels.max(1));
        self.draft.output_r = self.draft.output_r.clamp(1, channels.max(1));
        if channels == 1 {
            self.draft.output_l = 1;
            self.draft.output_r = 1;
        }
    }

    fn input_options(&self) -> Vec<DeviceChoice> {
        let mut options = vec![DeviceChoice::system_default()];
        options.extend(
            self.status
                .catalog
                .inputs
                .iter()
                .map(DeviceChoice::from_device),
        );
        if let Some(selected) = &self.draft.input_device {
            if !options
                .iter()
                .any(|option| option.id.as_ref() == Some(selected))
            {
                options.push(DeviceChoice::missing(selected));
            }
        }
        if options.len() == 1 {
            options.push(DeviceChoice::none());
        }
        options
    }

    fn output_options(&self) -> Vec<DeviceChoice> {
        let mut options = vec![DeviceChoice::system_default()];
        options.extend(
            self.status
                .catalog
                .outputs
                .iter()
                .map(DeviceChoice::from_device),
        );
        if let Some(selected) = &self.draft.output_device {
            if !options
                .iter()
                .any(|option| option.id.as_ref() == Some(selected))
            {
                options.push(DeviceChoice::missing(selected));
            }
        }
        options
    }

    fn selected_input(&self) -> DeviceChoice {
        self.draft
            .input_device
            .as_ref()
            .map(|id| {
                self.status
                    .catalog
                    .find_input(id)
                    .map(DeviceChoice::from_device)
                    .unwrap_or_else(|| DeviceChoice::missing(id))
            })
            .unwrap_or_else(DeviceChoice::system_default)
    }

    fn selected_output(&self) -> DeviceChoice {
        self.draft
            .output_device
            .as_ref()
            .map(|id| {
                self.status
                    .catalog
                    .find_output(id)
                    .map(DeviceChoice::from_device)
                    .unwrap_or_else(|| DeviceChoice::missing(id))
            })
            .unwrap_or_else(DeviceChoice::system_default)
    }

    fn sample_rate_options(&self) -> Vec<u32> {
        let mut rates = catalog::offered_sample_rates(
            &self.status.catalog,
            self.draft.input_device.as_ref(),
            self.draft.output_device.as_ref(),
        );
        if !rates.contains(&self.draft.sample_rate) {
            rates.push(self.draft.sample_rate);
            rates.sort_unstable();
        }
        rates
    }

    fn buffer_options(&self) -> Vec<u32> {
        let mut sizes = catalog::offered_buffer_sizes(
            &self.status.catalog,
            self.draft.input_device.as_ref(),
            self.draft.output_device.as_ref(),
        );
        if sizes.is_empty() {
            sizes = crate::settings::COMMON_BUFFER_SIZES.to_vec();
        }
        if !sizes.contains(&self.draft.buffer_size) {
            sizes.push(self.draft.buffer_size);
            sizes.sort_unstable();
        }
        sizes
    }

    fn view_sidebar(&self) -> Element<'_, Message> {
        let status = &self.status;
        let header = column![
            text("AUDIO SETTINGS").size(11).color(ACCENT),
            text(self.info.name.clone()).size(22).color(TEXT),
            text(format!("{} · standalone", self.info.vendor))
                .size(11)
                .color(FAINT),
        ]
        .spacing(2);

        let mut banner_column = column![].spacing(8);
        if let Some(error) = &status.error {
            banner_column = banner_column.push(error_banner(error, false));
        }
        if let Some(notice) = &status.notice {
            banner_column = banner_column.push(info_banner(notice));
        }
        if let Some(warning) = &status.param_state_warning {
            banner_column = banner_column.push(info_banner(warning));
        }
        if let Some(error) = &self.apply_error {
            banner_column = banner_column.push(text(error.clone()).size(12).color(ERROR));
        }
        if self.status.dummy_forced {
            banner_column = banner_column.push(info_banner(
                "Running with --backend dummy. Audio is disabled and audio.toml is not saved.",
            ));
        }

        let mut settings_column = column![].spacing(12);
        settings_column = settings_column.push(
            row![
                text("DEVICE").size(10).color(FAINT).width(Length::Fill),
                button(text("Refresh").size(9))
                    .on_press(Message::RefreshDevices)
                    .padding([3, 2])
                    .width(Length::Fixed(58.0))
                    .style(secondary_button),
            ]
            .align_y(Alignment::Center)
            .width(Length::Fill),
        );
        settings_column = settings_column.push(labeled(
            "Backend",
            pick_list(
                self.backend_options(),
                Some(self.draft.backend),
                Message::BackendSelected,
            )
            .width(Length::Fill)
            .padding(8)
            .text_size(13)
            .into(),
        ));

        if matches!(self.draft.backend, BackendKind::Dummy) {
            settings_column = settings_column.push(
                text("The dummy backend has no devices.")
                    .size(11)
                    .color(MUTED),
            );
        } else {
            settings_column = settings_column.push(labeled(
                "Input device",
                pick_list(
                    self.input_options(),
                    Some(self.selected_input()),
                    Message::InputSelected,
                )
                .width(Length::Fill)
                .padding(8)
                .text_size(13)
                .into(),
            ));
            settings_column = settings_column.push(labeled(
                "Output device",
                pick_list(
                    self.output_options(),
                    Some(self.selected_output()),
                    Message::OutputSelected,
                )
                .width(Length::Fill)
                .padding(8)
                .text_size(13)
                .into(),
            ));
            if matches!(self.draft.backend, BackendKind::Asio) {
                settings_column = settings_column.push(
                    button(text("Open ASIO driver panel").size(12))
                        .on_press(Message::OpenAsioPanel)
                        .padding([7, 10])
                        .width(Length::Fill)
                        .style(secondary_button),
                );
                settings_column = settings_column.push(
                    text(
                        "Driver panel is available while the ASIO stream is running. Changing \
                         the buffer size there restarts the stream.",
                    )
                    .size(10)
                    .color(FAINT),
                );
            }
            settings_column = settings_column.push(
                text("Use headphones: speaker monitoring can feed back into the input.")
                    .size(10)
                    .color(WARN),
            );

            let input_info = self.selected_input_info();
            let output_info = self.selected_output_info();
            let input_choices = self.channel_options(input_info, true);
            let output_choices = self.channel_options(output_info, false);
            let selected_l = Self::selected_channel(&input_choices, self.draft.input_l);
            let selected_r = Self::selected_channel(&input_choices, self.draft.input_r);
            let selected_out_l = Self::selected_channel(&output_choices, self.draft.output_l);
            let selected_out_r = Self::selected_channel(&output_choices, self.draft.output_r);
            settings_column = settings_column.push(section_label("ROUTING"));
            settings_column = settings_column.push(text("L").size(13).color(TEXT));
            settings_column = settings_column.push(labeled(
                "Input",
                pick_list(input_choices.clone(), selected_l, Message::InputLSelected)
                    .width(Length::Fill)
                    .padding(8)
                    .text_size(13)
                    .into(),
            ));
            settings_column = settings_column.push(labeled(
                "Output",
                pick_list(
                    output_choices.clone(),
                    selected_out_l,
                    Message::OutputLSelected,
                )
                .width(Length::Fill)
                .padding(8)
                .text_size(13)
                .into(),
            ));
            settings_column = settings_column.push(text("R").size(13).color(TEXT));
            settings_column = settings_column.push(labeled(
                "Input",
                pick_list(input_choices, selected_r, Message::InputRSelected)
                    .width(Length::Fill)
                    .padding(8)
                    .text_size(13)
                    .into(),
            ));
            settings_column = settings_column.push(labeled(
                "Output",
                pick_list(output_choices, selected_out_r, Message::OutputRSelected)
                    .width(Length::Fill)
                    .padding(8)
                    .text_size(13)
                    .into(),
            ));
            settings_column = settings_column.push(
                text(format!(
                    "Routing: input {}/{} → L/R, output L/R → {}/{}",
                    self.draft.input_l,
                    self.draft.input_r,
                    self.draft.output_l,
                    self.draft.output_r
                ))
                .size(10)
                .color(FAINT),
            );
        }

        settings_column = settings_column.push(section_label("FORMAT"));
        settings_column = settings_column.push(labeled(
            "Sample rate",
            pick_list(
                self.sample_rate_options(),
                Some(self.draft.sample_rate),
                Message::SampleRateSelected,
            )
            .width(Length::Fill)
            .padding(8)
            .text_size(13)
            .into(),
        ));
        settings_column = settings_column.push(labeled(
            "Buffer size (frames)",
            pick_list(
                self.buffer_options(),
                Some(self.draft.buffer_size),
                Message::BufferSelected,
            )
            .width(Length::Fill)
            .padding(8)
            .text_size(13)
            .into(),
        ));
        settings_column = settings_column.push(
            checkbox(self.draft.auto_reconnect)
                .label("Reconnect automatically")
                .on_toggle(Message::AutoReconnectToggled)
                .text_size(12)
                .size(16),
        );

        settings_column = settings_column.push(section_label("STATUS"));
        settings_column = settings_column.push(self.view_actual_format());
        settings_column = settings_column.push(
            row![
                text(format!("xruns {}", status.xruns))
                    .size(11)
                    .color(MUTED),
                Space::new().width(Length::Fill),
                text(format!("callbacks {}", status.callbacks))
                    .size(11)
                    .color(FAINT),
            ]
            .width(Length::Fill),
        );
        if let Some(actual) = &status.actual {
            settings_column = settings_column.push(
                text(format!(
                    "engine {} · layout {}",
                    actual.backend_label, actual.layout_label
                ))
                .size(11)
                .color(FAINT),
            );
        }

        settings_column = settings_column.push(section_label("MAINTENANCE"));
        settings_column = settings_column.push(
            row![
                button(text("Reset audio").size(12))
                    .on_press(Message::ResetAudio)
                    .padding([7, 10])
                    .style(secondary_button),
                Space::new().width(8),
                if self.reset_armed {
                    button(text("Confirm reset").size(12))
                        .on_press(Message::ResetParams)
                        .padding([7, 10])
                        .style(danger_button)
                } else {
                    button(text("Reset parameters").size(12))
                        .on_press(Message::ResetParams)
                        .padding([7, 10])
                        .style(secondary_button)
                },
                Space::new().width(8),
                if self.reset_armed {
                    Element::from(
                        button(text("Cancel").size(12))
                            .on_press(Message::CancelResetParams)
                            .padding([7, 10])
                            .style(secondary_button),
                    )
                } else {
                    Element::from(Space::new().width(0))
                },
            ]
            .align_y(Alignment::Center),
        );
        if self.reset_armed {
            settings_column = settings_column.push(
                text("This overwrites state.toml with the plugin defaults.")
                    .size(11)
                    .color(WARN),
            );
        }
        settings_column = settings_column.push(
            button(text("Copy diagnostics").size(12))
                .on_press(Message::CopyDiagnostics)
                .padding([7, 10])
                .width(Length::Fill)
                .style(secondary_button),
        );
        if self.copied_at.is_some() {
            settings_column = settings_column.push(
                text("Diagnostics copied to the clipboard.")
                    .size(11)
                    .color(OK),
            );
        }
        settings_column =
            settings_column.push(text(self.shared.paths.display_base()).size(9).color(FAINT));

        let apply_row = row![
            button(
                text("Apply")
                    .size(14)
                    .color(Color::from_rgb(0.1, 0.08, 0.05))
            )
            .on_press(Message::Apply)
            .padding([10, 18])
            .width(Length::Fill)
            .style(primary_button),
            Space::new().width(8),
            button(text("Revert").size(13))
                .on_press(Message::RevertDraft)
                .padding([10, 14])
                .style(secondary_button),
        ]
        .width(Length::Fill);

        column![
            header,
            banner_column,
            scrollable(settings_column).height(Length::Fill),
            apply_row,
        ]
        .spacing(12)
        .height(Length::Fill)
        .into()
    }

    fn view_actual_format(&self) -> Element<'_, Message> {
        match &self.status.actual {
            Some(actual) => container(
                column![
                    text(actual.one_line()).size(12).color(TEXT),
                    text(format!(
                        "input: {}",
                        actual.input_device.as_deref().unwrap_or("none")
                    ))
                    .size(10)
                    .color(MUTED),
                    text(format!("output: {}", actual.output_device))
                        .size(10)
                        .color(MUTED),
                    text(format!(
                        "plugin latency: {} samples",
                        actual.plugin_latency_samples
                    ))
                    .size(10)
                    .color(FAINT),
                ]
                .spacing(3),
            )
            .padding(10)
            .width(Length::Fill)
            .style(panel_style)
            .into(),
            None => container(
                text(match self.status.phase {
                    Phase::Starting => "Starting audio…",
                    Phase::Reconnecting => "Waiting for the audio device…",
                    Phase::Error => "No audio stream (see the error above).",
                    Phase::Stopped => "Audio stopped.",
                    Phase::Running => "No format information.",
                })
                .size(12)
                .color(MUTED),
            )
            .padding(10)
            .width(Length::Fill)
            .style(panel_style)
            .into(),
        }
    }

    fn view_editor_hole(&self, height: u32) -> Element<'_, Message> {
        let (width, editor_height) = self.editor_size;
        if self.has_editor {
            return container(Space::new())
                .width(Length::Fixed(width as f32))
                .height(Length::Fixed(height as f32))
                .style(|_theme| container::Style {
                    background: Some(PANEL_DARK.into()),
                    ..Default::default()
                })
                .into();
        }
        let placeholder = container(
            column![
                text("PLUGIN HAS NO EDITOR").size(12).color(FAINT),
                text(self.info.name.clone())
                    .size(30)
                    .color(Color::from_rgb(0.35, 0.30, 0.26)),
                text(format!(
                    "{} × {} reserved by the host",
                    width, editor_height
                ))
                .size(10)
                .color(FAINT),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .width(Length::Fixed(width as f32))
        .height(Length::Fixed(height as f32))
        .center_x(Length::Fixed(width as f32))
        .center_y(Length::Fixed(height as f32))
        .style(|_theme| container::Style {
            background: Some(PANEL_DARK.into()),
            ..Default::default()
        });

        placeholder.into()
    }

    fn view_status_bar(&self) -> Element<'_, Message> {
        let (phase, color) = match self.status.phase {
            Phase::Running => ("RUNNING", OK),
            Phase::Starting => ("STARTING", WARN),
            Phase::Reconnecting => ("RECONNECTING", WARN),
            Phase::Error => ("ERROR", ERROR),
            Phase::Stopped => ("STOPPED", MUTED),
        };
        let detail = if self.status.applying {
            "applying audio settings…".to_owned()
        } else {
            self.status
                .actual
                .as_ref()
                .map(|actual| actual.one_line())
                .unwrap_or_else(|| match self.status.phase {
                    Phase::Starting => "probing audio devices".to_owned(),
                    Phase::Reconnecting => {
                        format!(
                            "waiting for device · attempt {}",
                            self.status.reconnect_attempt
                        )
                    }
                    Phase::Error => "no audio stream".to_owned(),
                    Phase::Stopped => "audio stopped".to_owned(),
                    Phase::Running => "starting".to_owned(),
                })
        };

        container(
            row![
                container(Space::new().width(8).height(8))
                    .width(8)
                    .height(8)
                    .style(move |_theme| container::Style {
                        background: Some(color.into()),
                        border: Border::default().rounded(4),
                        ..Default::default()
                    }),
                text(phase).size(10).color(color),
                text(detail).size(11).color(MUTED),
                Space::new().width(Length::Fill),
                text(format!(
                    "peak {}",
                    if self.status.peak > 0.0001 {
                        format!("{:.1} dB", 20.0 * self.status.peak.log10())
                    } else {
                        "-inf".to_owned()
                    }
                ))
                .size(10)
                .color(FAINT),
                if self.status.dummy_forced {
                    text("NO AUDIO (DUMMY)").size(10).color(WARN)
                } else {
                    text("").size(10)
                },
                text(format!("v{}", self.info.version))
                    .size(10)
                    .color(FAINT),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fixed(STATUS_H))
        .padding([0, 16])
        .style(|_theme| container::Style {
            background: Some(PANEL_DARK.into()),
            border: Border {
                color: Color::from_rgb(0.16, 0.17, 0.19),
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        })
        .into()
    }

    pub fn view(&self) -> Element<'_, Message> {
        if let Some(refused) = &self.refused {
            let card = container(
                column![
                    text("rustomp-standalone").size(11).color(ACCENT),
                    text(self.info.name.clone()).size(24).color(TEXT),
                    text(refused.clone())
                        .size(13)
                        .color(ERROR)
                        .width(Length::Fill),
                    text(
                        "Close this window after quitting the other instance, or start with \
                         --allow-multi if you really need two."
                    )
                    .size(11)
                    .color(MUTED)
                    .width(Length::Fill),
                    button(text("Quit").size(13))
                        .on_press(Message::Quit)
                        .padding([8, 16])
                        .style(secondary_button),
                ]
                .spacing(12)
                .align_x(Alignment::Center)
                .width(Length::Fill),
            )
            .width(Length::Fixed(560.0))
            .padding(24)
            .style(|_theme| container::Style {
                background: Some(PANEL.into()),
                border: Border {
                    color: Color::from_rgb(0.25, 0.26, 0.30),
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..Default::default()
            });
            return container(card)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .style(|_theme| container::Style {
                    background: Some(BG.into()),
                    ..Default::default()
                })
                .into();
        }

        let editor_width = self.editor_size.0;
        let (body, total_width) = match self.layout {
            UiLayout::Side {
                sidebar_width,
                content_height,
            } => {
                let top = row![
                    self.view_editor_hole(content_height),
                    container(self.view_sidebar())
                        .width(Length::Fixed(sidebar_width as f32))
                        .height(Length::Fixed(content_height as f32))
                        .padding(14)
                        .style(panel_container),
                ];
                (
                    Element::from(top),
                    editor_width as f32 + sidebar_width as f32,
                )
            }
            UiLayout::Bottom { settings_height } => {
                let settings_width = (editor_width as f32).min(760.0);
                let panel = container(
                    container(self.view_sidebar())
                        .width(Length::Fixed(settings_width))
                        .height(Length::Fill),
                )
                .width(Length::Fill)
                .height(Length::Fixed(settings_height as f32))
                .padding([0, 16])
                .center_x(Length::Fill)
                .style(panel_container);
                let body = column![self.view_editor_hole(self.editor_size.1), panel,];
                (Element::from(body), editor_width as f32)
            }
        };

        container(column![body, self.view_status_bar()])
            .width(Length::Fixed(total_width))
            .height(Length::Fill)
            .style(|_theme| container::Style {
                background: Some(BG.into()),
                ..Default::default()
            })
            .into()
    }
}

fn section_label(label: &str) -> Element<'_, Message> {
    text(label).size(10).color(FAINT).into()
}

fn labeled<'a>(label: &'a str, control: Element<'a, Message>) -> Element<'a, Message> {
    column![text(label).size(11).color(MUTED), control]
        .spacing(4)
        .width(Length::Fill)
        .into()
}

fn error_banner(error: &ErrorMessage, _fatal: bool) -> Element<'_, Message> {
    let mut content = column![text(error.title.clone()).size(12).color(ERROR)].spacing(4);
    if let Some(hint) = &error.hint {
        content = content.push(
            text(hint.clone())
                .size(11)
                .color(Color::from_rgb(0.95, 0.80, 0.78)),
        );
    }
    if !error.detail.is_empty() {
        content = content.push(
            text(error.detail.clone())
                .size(9)
                .color(Color::from_rgb(0.75, 0.58, 0.56)),
        );
    }
    container(content)
        .padding(10)
        .width(Length::Fill)
        .style(|_theme| container::Style {
            background: Some(ERROR_BG.into()),
            border: Border {
                color: Color::from_rgb(0.45, 0.16, 0.16),
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn info_banner(message: &str) -> Element<'_, Message> {
    container(text(message.to_owned()).size(10).color(WARN))
        .padding(8)
        .width(Length::Fill)
        .style(|_theme| container::Style {
            background: Some(Color::from_rgb(0.16, 0.14, 0.08).into()),
            border: Border {
                color: Color::from_rgb(0.35, 0.28, 0.12),
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn panel_container(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(PANEL.into()),
        border: Border {
            color: Color::from_rgb(0.16, 0.17, 0.19),
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

fn panel_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(PANEL_DARK.into()),
        border: Border {
            color: Color::from_rgb(0.15, 0.16, 0.18),
            width: 1.0,
            radius: 6.0.into(),
        },
        ..Default::default()
    }
}

fn primary_button(_theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => Color::from_rgb(1.0, 0.64, 0.30),
        button::Status::Pressed => ACCENT_DARK,
        _ => ACCENT,
    };
    button::Style {
        background: Some(background.into()),
        text_color: Color::from_rgb(0.09, 0.07, 0.04),
        border: Border::default().rounded(6),
        shadow: Shadow::default(),
        snap: true,
    }
}

fn secondary_button(_theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => Color::from_rgb(0.19, 0.20, 0.23),
        button::Status::Pressed => Color::from_rgb(0.14, 0.15, 0.17),
        _ => Color::from_rgb(0.15, 0.16, 0.19),
    };
    button::Style {
        background: Some(background.into()),
        text_color: TEXT,
        border: Border {
            color: Color::from_rgb(0.23, 0.24, 0.27),
            width: 1.0,
            radius: 6.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

fn danger_button(_theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => Color::from_rgb(0.45, 0.16, 0.16),
        button::Status::Pressed => Color::from_rgb(0.32, 0.10, 0.10),
        _ => Color::from_rgb(0.26, 0.12, 0.12),
    };
    button::Style {
        background: Some(background.into()),
        text_color: Color::from_rgb(0.98, 0.82, 0.80),
        border: Border {
            color: Color::from_rgb(0.48, 0.20, 0.20),
            width: 1.0,
            radius: 6.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Create the iced shell child window. Must run on the GUI thread (macOS main
/// thread).
pub(crate) fn create_shell_window<P: nih_plug::prelude::Plugin>(
    parent: &baseview::PlatformHandle,
    width: u32,
    height: u32,
    options: ShellOptions<P>,
) -> Result<baseview::Window, baseview::Error> {
    let mut settings = iced_baseview::IcedWindowSettings::new()
        .with_title("")
        .with_size(iced_baseview::baseview::dpi::LogicalSize {
            width: width as f64,
            height: height as f64,
        })
        .with_resizable(false)
        .with_always_redraw(true)
        .with_poll_interval(Duration::from_millis(100));
    settings.parent = Some(baseview::ParentWindowHandle::from_window(parent));

    let options = options;
    let boot_options = options.clone();
    let (window, _sender) = iced_baseview::create_window(
        settings,
        iced_baseview::PollSubNotifier::new(),
        move |_shared_size| {
            let boot_options = boot_options.clone();
            let application = iced_baseview::application(
                move || ShellApp::<P>::new(boot_options.clone()),
                ShellApp::<P>::update,
                ShellApp::<P>::view,
            )
            .title(|state: &ShellApp<P>| state.info.name.clone())
            .subscription(|state: &ShellApp<P>| state.subscription())
            .theme(|state: &ShellApp<P>| state.theme())
            .antialiasing(true)
            .run();
            Ok(application)
        },
        None,
    )?;

    Ok(window)
}

struct NoopParent;

impl baseview::WindowHandler for NoopParent {
    fn draw(&self) -> Result<(), baseview::HandlerError> {
        Ok(())
    }

    fn resized(&self, _new_size: baseview::WindowSize) -> Result<(), baseview::HandlerError> {
        Ok(())
    }

    fn on_event(&self, _event: baseview::Event) -> baseview::EventStatus {
        baseview::EventStatus::Ignored
    }
}

/// Parent-window handler used by the normal app window. It ignores input; the
/// shell and the plugin editor are child windows that receive their own events.
pub(crate) struct AppParent;

impl baseview::WindowHandler for AppParent {
    fn draw(&self) -> Result<(), baseview::HandlerError> {
        Ok(())
    }

    fn resized(&self, _new_size: baseview::WindowSize) -> Result<(), baseview::HandlerError> {
        Ok(())
    }

    fn on_event(&self, _event: baseview::Event) -> baseview::EventStatus {
        baseview::EventStatus::Ignored
    }
}

/// Build the baseview parent window and return it with its platform handle.
pub(crate) fn create_parent_window(
    title: &str,
    width: u32,
    height: u32,
) -> Result<(baseview::Window, baseview::PlatformHandle), String> {
    let settings = baseview::WindowSettings::new()
        .with_title(title.to_owned())
        .with_size(baseview::dpi::LogicalSize {
            width: width as f64,
            height: height as f64,
        })
        .with_resizable(false);

    let handle_slot: Arc<Mutex<Option<baseview::PlatformHandle>>> = Arc::new(Mutex::new(None));
    let parent = {
        let slot = handle_slot.clone();
        baseview::Window::create(settings, move |context| {
            *slot.lock() = Some(context.platform_handle());
            Ok(AppParent)
        })
        .map_err(|error| format!("could not create the main window: {error}"))?
    };
    let handle = handle_slot
        .lock()
        .clone()
        .ok_or_else(|| "the platform window handle is unavailable".to_owned())?;
    Ok((parent, handle))
}

/// Create only a refusal screen (single-instance guard).
pub(crate) fn run_refusal_screen<P: nih_plug::prelude::Plugin>(
    shared: Shared,
    editor_size: (u32, u32),
    sidebar_width: u32,
    message: String,
) -> Result<(), String> {
    let _ = (editor_size, sidebar_width);
    let total_w = 640.0f32;
    let total_h = 380.0f32;
    let options = ShellOptions::<P> {
        shared,
        host: None,
        editor: None,
        has_editor: false,
        editor_size,
        layout: UiLayout::Side {
            sidebar_width,
            content_height: (total_h - STATUS_H) as u32,
        },
        refused: Some(message),
    };

    let settings = baseview::WindowSettings::new()
        .with_title("rustomp-standalone")
        .with_size(baseview::dpi::LogicalSize {
            width: total_w as f64,
            height: total_h as f64,
        })
        .with_resizable(false);

    let handle_slot: Arc<Mutex<Option<baseview::PlatformHandle>>> = Arc::new(Mutex::new(None));
    let parent = {
        let slot = handle_slot.clone();
        baseview::Window::create(settings, move |context| {
            *slot.lock() = Some(context.platform_handle());
            Ok(NoopParent)
        })
        .map_err(|error| format!("could not create the window: {error}"))?
    };
    let handle = handle_slot
        .lock()
        .clone()
        .ok_or_else(|| "no platform window handle".to_owned())?;

    let mut window_settings = iced_baseview::IcedWindowSettings::new()
        .with_title("")
        .with_size(iced_baseview::baseview::dpi::LogicalSize {
            width: total_w as f64,
            height: total_h as f64,
        })
        .with_resizable(false)
        .with_always_redraw(true);
    window_settings.parent = Some(baseview::ParentWindowHandle::from_window(&handle));

    let (window, _sender) = iced_baseview::create_window(
        window_settings,
        iced_baseview::PollSubNotifier::new(),
        move |_shared| {
            let boot_options = options.clone();
            let app = iced_baseview::application(
                move || ShellApp::<P>::new(boot_options.clone()),
                ShellApp::<P>::update,
                ShellApp::<P>::view,
            )
            .theme(|state: &ShellApp<P>| state.theme())
            .antialiasing(true)
            .run();
            Ok(app)
        },
        None,
    )
    .map_err(|error| format!("could not create the refusal window: {error}"))?;

    window
        .show()
        .map_err(|error| format!("could not show the refusal window: {error}"))?;
    parent
        .run_until_closed()
        .map_err(|error| format!("window loop failed: {error}"))?;
    Ok(())
}

/// Logical size of the main screen, used to choose between the side and bottom
/// settings layouts. Returns `None` when unavailable (platform or headless).
#[cfg(target_os = "macos")]
pub(crate) fn screen_size() -> Option<(u32, u32)> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;

    let mtm = MainThreadMarker::new()?;
    let screen = NSScreen::mainScreen(mtm)?;
    let frame = screen.visibleFrame();
    Some((
        frame.size.width.max(1.0) as u32,
        frame.size.height.max(1.0) as u32,
    ))
}

#[cfg(target_os = "linux")]
pub(crate) fn screen_size() -> Option<(u32, u32)> {
    use x11rb::connection::Connection as _;
    let (connection, screen_num) = x11rb::connect(None).ok()?;
    let screen = connection.setup().roots.get(screen_num)?;
    Some((
        screen.width_in_pixels as u32,
        screen.height_in_pixels as u32,
    ))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn screen_size() -> Option<(u32, u32)> {
    None
}

/// Choose the settings layout that fits on `screen`, preferring the side panel.
pub(crate) fn choose_layout(
    editor_size: (u32, u32),
    sidebar_width: u32,
    screen: Option<(u32, u32)>,
) -> (UiLayout, u32, u32) {
    let (editor_width, editor_height) = editor_size;
    let (screen_width, screen_height) = screen.unwrap_or((1440, 900));
    // `screen_size` already reports the visible frame (menu bar/dock
    // excluded). Leave room for the title bar only.
    let usable_width = screen_width.saturating_sub(8);
    let usable_height = screen_height.saturating_sub(30);

    let side_fits = editor_width + sidebar_width <= usable_width
        && editor_height + STATUS_H as u32 <= usable_height;
    if side_fits {
        let content_height = editor_height
            .max(560)
            .min(usable_height.saturating_sub(STATUS_H as u32));
        return (
            UiLayout::Side {
                sidebar_width,
                content_height,
            },
            editor_width + sidebar_width,
            content_height + STATUS_H as u32,
        );
    }

    let available = usable_height.saturating_sub(editor_height + STATUS_H as u32);
    let settings_height = available.clamp(220, 360);
    let bottom_fits = editor_width <= usable_width
        && editor_height + settings_height + STATUS_H as u32 <= usable_height;
    if bottom_fits {
        return (
            UiLayout::Bottom { settings_height },
            editor_width,
            editor_height + settings_height + STATUS_H as u32,
        );
    }

    // Last resort: side layout, window may exceed the screen. The settings are
    // still reachable by moving/resizing the window with the OS.
    let content_height = editor_height.max(560);
    (
        UiLayout::Side {
            sidebar_width,
            content_height,
        },
        editor_width + sidebar_width,
        content_height + STATUS_H as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_editor_uses_side_panel() {
        let (layout, width, height) = choose_layout((460, 240), 340, Some((1280, 1024)));
        assert!(matches!(layout, UiLayout::Side { .. }));
        assert_eq!(width, 800);
        assert_eq!(height, 600); // min content height 560 + status 40
    }

    #[test]
    fn wide_editor_uses_bottom_panel_on_1280_screen() {
        let (layout, width, height) = choose_layout((1024, 640), 340, Some((1280, 1024)));
        match layout {
            UiLayout::Bottom { settings_height } => {
                assert!((220..=360).contains(&settings_height));
                assert_eq!(width, 1024);
                assert_eq!(height, 640 + settings_height + 40);
            }
            other => panic!("expected bottom layout, got {other:?}"),
        }
    }

    #[test]
    fn wide_editor_uses_side_panel_on_1440_screen() {
        let (layout, width, height) = choose_layout((1024, 640), 340, Some((1440, 900)));
        assert!(matches!(layout, UiLayout::Side { .. }));
        assert_eq!(width, 1364);
        assert_eq!(height, 680);
    }

    #[test]
    fn no_screen_information_falls_back_to_side() {
        let (layout, _, _) = choose_layout((460, 240), 340, None);
        assert!(matches!(layout, UiLayout::Side { .. }));
    }
}
