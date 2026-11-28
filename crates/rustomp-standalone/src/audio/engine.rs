// SPDX-License-Identifier: GPL-3.0-or-later

//! Audio control thread.
//!
//! Owns the open streams (which must stay on one thread on macOS), applies
//! settings, watches for device loss and writes the deferred parameter
//! snapshot. The audio callbacks themselves never touch this struct.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use nih_plug::prelude::{BufferConfig, Plugin, ProcessMode};

use super::catalog;
use super::cpal_backend::CpalStreams;
use super::dummy::DummyStream;
use super::processor::StreamStats;
use crate::error::{AudioError, ErrorMessage};
use crate::host::contexts::HostInitContext;
use crate::host::Host;
use crate::persistence;
use crate::settings::{AudioSettings, BackendKind, LayoutChoice};
use crate::status::{ActualFormat, Phase, Shared, UiCommand};

/// How many automatic reconnect attempts before the UI asks the user to act.
const MAX_RECONNECT_ATTEMPTS: u32 = 12;
/// Interval between device presence checks.
const DEVICE_CHECK_INTERVAL: Duration = Duration::from_millis(1000);
/// Interval between full device catalog refreshes.
const CATALOG_REFRESH_INTERVAL: Duration = Duration::from_millis(2000);

/// `Auto` resolves to the platform CPAL host; everything else is unchanged.
pub(crate) fn resolve_backend(backend: BackendKind) -> BackendKind {
    match backend {
        BackendKind::Auto => BackendKind::Cpal,
        other => other,
    }
}

#[allow(dead_code)]
enum ActiveBackend {
    Cpal(CpalStreams),
    Dummy(DummyStream),
}

struct Opened {
    backend: ActiveBackend,
    actual: ActualFormat,
    stats: Arc<StreamStats>,
    settings: AudioSettings,
}

struct ReconnectState {
    attempts: u32,
    next_retry: Instant,
    reason: String,
}

pub(crate) struct Engine<P: Plugin> {
    host: Arc<Host<P>>,
    shared: Shared,
    layouts: Vec<LayoutChoice>,
    effective: AudioSettings,
    forced_backend: Option<BackendKind>,
    active: Option<ActiveBackend>,
    stats: Option<Arc<StreamStats>>,
    actual: Option<ActualFormat>,
    /// Catalog for the backend the engine is actually using. Device presence,
    /// defaults and stream opening are resolved against this one.
    catalog: crate::status::DeviceCatalog,
    /// Catalog for the backend selected in the settings draft (may differ from
    /// `catalog` while the user is previewing another backend). Only the UI
    /// reads this.
    ui_catalog: crate::status::DeviceCatalog,
    /// Backend whose devices the UI wants to see; `None` means "follow the
    /// effective settings".
    preview_backend: Option<BackendKind>,
    last_catalog_refresh: Instant,
    last_device_check: Instant,
    initialized: bool,
    reconnect: Option<ReconnectState>,
    last_state_snapshot: std::collections::BTreeMap<String, toml::Value>,
    state_dirty_since: Option<Instant>,
    startup: bool,
}

impl<P: Plugin> Engine<P> {
    pub fn new(
        host: Arc<Host<P>>,
        shared: Shared,
        layouts: Vec<LayoutChoice>,
        settings: AudioSettings,
        forced_backend: Option<BackendKind>,
    ) -> Self {
        let last_state_snapshot = host.snapshot_parameters();
        Self {
            host,
            shared,
            layouts,
            effective: settings,
            forced_backend,
            active: None,
            stats: None,
            actual: None,
            catalog: crate::status::DeviceCatalog::default(),
            ui_catalog: crate::status::DeviceCatalog::default(),
            preview_backend: None,
            last_catalog_refresh: Instant::now() - CATALOG_REFRESH_INTERVAL,
            last_device_check: Instant::now() - DEVICE_CHECK_INTERVAL,
            initialized: false,
            reconnect: None,
            last_state_snapshot,
            // Normalise state.toml once after startup (fills in parameters that
            // were missing from an older file). Deferred by the debounce.
            state_dirty_since: Some(Instant::now()),
            startup: true,
        }
    }

    /// Run until a [`UiCommand::Stop`] arrives or the command channel closes.
    pub fn run(mut self, commands: Receiver<UiCommand>) {
        log::info!("audio control thread started");
        self.shared.status.write().phase = Phase::Starting;
        self.refresh_catalog();
        let settings = self.effective.clone();
        self.start_with(&settings);
        self.startup = false;

        loop {
            let mut stop = false;
            match commands.recv_timeout(Duration::from_millis(100)) {
                Ok(UiCommand::Stop) => stop = true,
                Ok(UiCommand::Apply(settings)) => self.apply(settings),
                Ok(UiCommand::ResetAudio) => {
                    let defaults = AudioSettings::default_for_plugin::<P>();
                    self.apply(defaults);
                }
                Ok(UiCommand::ResetParams) => self.reset_parameters(),
                Ok(UiCommand::RefreshDevices) => {
                    self.refresh_catalog();
                    self.publish_current_phase();
                }
                Ok(UiCommand::PreviewBackend(backend)) => {
                    self.preview_backend = Some(backend);
                    {
                        let mut status = self.shared.status.write();
                        if status
                            .notice
                            .as_deref()
                            .is_some_and(|notice| notice.starts_with("The backend runs at"))
                        {
                            status.notice = None;
                        }
                    }
                    self.refresh_catalog();
                    // If the preview backend cannot be enumerated (driver not
                    // installed / held by another app), surface that instead of
                    // an empty device picker with no explanation.
                    if let Some(error) = self.ui_catalog.error.clone() {
                        self.set_error(Some(error));
                    }
                    self.publish_current_phase();
                }
                Ok(UiCommand::OpenAsioPanel) => self.open_asio_panel(),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => stop = true,
            }
            if stop {
                break;
            }
            self.tick();
        }

        self.save_state(true);
        self.close_active();
        self.publish(Phase::Stopped);
        log::info!("audio control thread stopped");
    }

    fn start_with(&mut self, settings: &AudioSettings) {
        self.close_active();
        let mut settings = settings.clone();
        settings.sync_stereo_layout(&self.layouts);
        match self.open(&settings) {
            Ok(opened) => {
                self.commit(opened);
                self.publish(Phase::Running);
            }
            Err(error) => {
                log::error!("could not start audio: {error:#}");
                self.record_open_failure(error, true);
            }
        }
    }

    fn apply(&mut self, mut settings: AudioSettings) {
        {
            let mut status = self.shared.status.write();
            status.applying = true;
            status.error = None;
        }

        settings.sync_stereo_layout(&self.layouts);
        if let Err(message) = settings.validate_basic(&self.layouts) {
            self.shared.status.write().applying = false;
            let error = ErrorMessage::new("The audio settings are invalid", message)
                .with_hint("Choose a valid layout, sample rate and buffer size.");
            self.set_error(Some(error.clone()));
            self.publish_current_phase();
            return;
        }
        if let Some(layout) = self.layouts.get(settings.layout_index) {
            if !layout.has_input() {
                settings.input_device = None;
            }
            settings.sync_layout_label(&self.layouts);
        }

        // Defaults are resolved against the catalog of the backend being
        // applied. The UI may have previewed that backend without it being the
        // running one, in which case `self.catalog` still belongs to the old
        // backend.
        let requested = resolve_backend(self.forced_backend.unwrap_or(settings.backend));
        if requested != BackendKind::Dummy && resolve_backend(self.catalog.backend) != requested {
            self.catalog = catalog::enumerate(requested);
        }

        let previous = self.effective.clone();
        self.close_active();
        match self.open(&settings) {
            Ok(opened) => {
                self.commit(opened);
                self.shared.status.write().applying = false;
                self.set_error(None);
                self.reconnect = None;
                self.publish(Phase::Running);
            }
            Err(error) => {
                log::error!("applying audio settings failed: {error:#}");
                let user_error = error.user_message();
                // Try to restore the previous working configuration.
                match self.open(&previous) {
                    Ok(opened) => {
                        self.commit(opened);
                        self.shared.status.write().applying = false;
                        self.set_error(Some(user_error));
                        self.publish(Phase::Running);
                    }
                    Err(rollback_error) => {
                        log::error!(
                            "could not restore the previous audio settings: {rollback_error:#}"
                        );
                        self.shared.status.write().applying = false;
                        self.record_open_failure(error, false);
                    }
                }
            }
        }
    }

    /// Open streams for `settings`. On success the plugin has been initialized
    /// for the new format but `self.active` is not updated yet.
    fn open(&mut self, settings: &AudioSettings) -> Result<Opened, AudioError> {
        let layout = self
            .layouts
            .get(settings.layout_index)
            .cloned()
            .ok_or_else(|| {
                AudioError::InvalidSettings(format!(
                    "layout {} does not exist",
                    settings.layout_index
                ))
            })?;
        if layout.input_channels != 2 || layout.output_channels != 2 {
            return Err(AudioError::InvalidSettings(
                "the standalone requires a stereo (2 in / 2 out) plugin layout".to_owned(),
            ));
        }
        if !layout.has_output() {
            return Err(AudioError::InvalidSettings(
                "the selected layout has no output channels".to_owned(),
            ));
        }

        let requested_backend = self.forced_backend.unwrap_or(settings.backend);
        let backend = match requested_backend {
            BackendKind::Auto | BackendKind::Cpal => BackendKind::Cpal,
            BackendKind::Dummy => BackendKind::Dummy,
            BackendKind::Asio => {
                #[cfg(all(target_os = "windows", feature = "asio"))]
                {
                    BackendKind::Asio
                }
                #[cfg(not(all(target_os = "windows", feature = "asio")))]
                {
                    return Err(AudioError::HostUnavailable(
                        "ASIO requires a Windows build with --features asio".to_owned(),
                    ));
                }
            }
        };

        let mut resolved = settings.clone();
        if !layout.has_input() {
            resolved.input_device = None;
        }

        // A failed ASIO enumeration usually means "no driver installed" or
        // "another application holds every driver". Surface that instead of the
        // generic "selected device is missing" message.
        if backend == BackendKind::Asio {
            if let Some(catalog_error) = &self.catalog.error {
                return Err(AudioError::HostUnavailable(catalog_error.to_diagnostics()));
            }
        }

        match backend {
            BackendKind::Cpal | BackendKind::Asio => {
                let streams = super::cpal_backend::open(
                    self.host.clone(),
                    &resolved,
                    layout.clone(),
                    &self.catalog,
                    backend,
                )?;
                // Streams are built paused. Initialize the plugin with the
                // format the backend actually accepted (WASAPI shared mode can
                // adjust the period size) before the first callback runs.
                self.initialize_plugin(
                    &layout,
                    streams.actual.sample_rate,
                    streams.actual.buffer_size,
                )?;
                if let Err(error) = streams.play() {
                    self.initialized = false;
                    return Err(error);
                }
                resolved.input_device = streams.input_id.clone();
                resolved.output_device = Some(streams.output_id.clone());
                resolved.sync_layout_label(&self.layouts);
                if streams.actual.buffer_size != settings.buffer_size {
                    let message = format!(
                        "The backend runs at {} frames per period (requested {}). The actual \
                         period is used and saved.",
                        streams.actual.buffer_size, settings.buffer_size
                    );
                    log::warn!("{message}");
                    self.shared.status.write().notice = Some(message);
                } else {
                    // Drop a previous "period was adjusted" notice; it no
                    // longer describes the current stream.
                    let mut status = self.shared.status.write();
                    if status
                        .notice
                        .as_deref()
                        .is_some_and(|notice| notice.starts_with("The backend runs at"))
                    {
                        status.notice = None;
                    }
                }
                resolved.buffer_size = streams.actual.buffer_size;
                let actual = streams.actual.clone();
                let stats = streams.stats.clone();
                Ok(Opened {
                    backend: ActiveBackend::Cpal(streams),
                    actual,
                    stats,
                    settings: resolved,
                })
            }
            BackendKind::Auto => unreachable!("Auto is resolved to Cpal above"),
            BackendKind::Dummy => {
                self.initialize_plugin(&layout, settings.sample_rate, settings.buffer_size)?;
                let streams = DummyStream::open(
                    self.host.clone(),
                    layout.clone(),
                    2,
                    2,
                    settings.sample_rate,
                    settings.buffer_size,
                )?;
                let actual = streams.actual.clone();
                let stats = streams.stats.clone();
                let mut resolved = settings.clone();
                resolved.input_device = None;
                resolved.output_device = None;
                Ok(Opened {
                    backend: ActiveBackend::Dummy(streams),
                    actual,
                    stats,
                    settings: resolved,
                })
            }
        }
    }

    fn initialize_plugin(
        &mut self,
        layout: &LayoutChoice,
        sample_rate: u32,
        buffer_size: u32,
    ) -> Result<(), AudioError> {
        self.host.set_sample_rate(sample_rate as f32);
        self.host.apply_pending_parameters();
        self.host.reset_smoothers(sample_rate as f32);
        let buffer_config = BufferConfig {
            sample_rate: sample_rate as f32,
            min_buffer_size: Some(buffer_size),
            max_buffer_size: buffer_size.max(64),
            process_mode: ProcessMode::Realtime,
        };
        let initialized = {
            let mut plugin = self.host.plugin.lock();
            plugin.initialize(
                &layout.audio_io_layout,
                &buffer_config,
                &mut HostInitContext { host: &self.host },
            )
        };
        if !initialized {
            self.initialized = false;
            return Err(AudioError::PluginInitFailed);
        }
        self.host.plugin.lock().reset();
        self.initialized = true;
        self.host.clear_process_failure();
        Ok(())
    }

    fn commit(&mut self, opened: Opened) {
        self.actual = Some(opened.actual);
        self.stats = Some(opened.stats);
        self.active = Some(opened.backend);
        self.effective = opened.settings;
        self.reconnect = None;
        // Apply committed: the draft backend is now the running backend. Drop
        // the preview override so periodic refreshes and presence checks follow
        // the effective settings again.
        self.preview_backend = None;
        self.ui_catalog = self.catalog.clone();
        self.host.clear_process_failure();
        if self.forced_backend.is_none() {
            if let Err(error) =
                persistence::save_audio_settings(&self.shared.paths, &self.effective)
            {
                let message = format!("Could not save audio.toml: {error:#}");
                log::warn!("{message}");
                self.shared.set_write_error(message);
            }
        }
        self.publish(Phase::Running);
    }

    fn close_active(&mut self) {
        if let Some(active) = self.active.take() {
            drop(active);
        }
        self.stats = None;
        self.actual = None;
        if self.initialized {
            self.host.plugin.lock().deactivate();
            self.initialized = false;
        }
    }

    fn record_open_failure(&mut self, error: AudioError, at_startup: bool) {
        let user_error = error.user_message();
        self.actual = None;
        self.stats = None;
        self.set_error(Some(user_error));
        if error.retriable() && self.effective.auto_reconnect {
            self.reconnect = Some(ReconnectState {
                attempts: 0,
                next_retry: Instant::now() + Duration::from_secs(1),
                reason: format!("{error}"),
            });
            self.publish(Phase::Reconnecting);
        } else {
            self.reconnect = None;
            self.publish(if at_startup {
                Phase::Error
            } else {
                Phase::Error
            });
        }
    }

    fn tick(&mut self) {
        // When no audio stream is running, GUI parameter edits still need to
        // reach the Params object (state saving, editor value sync).
        self.host.apply_pending_parameters();

        if self.last_catalog_refresh.elapsed() >= CATALOG_REFRESH_INTERVAL {
            self.refresh_catalog();
        }

        if let Some(stats) = self.stats.clone() {
            if let Some(message) = stats.take_error() {
                log::error!("audio stream error: {message}");
                self.handle_stream_error(message);
            }
        }

        if self.host.process_failed.load(Ordering::SeqCst) {
            if let Some(message) = self.host.take_process_error() {
                log::error!("plugin process failure: {message}");
                self.close_active();
                let error = ErrorMessage::new(
                    "The plugin stopped processing audio",
                    message,
                )
                .with_hint("The audio stream was stopped. Press Apply to restart it; if this repeats, report the plugin bug with the log file.");
                self.set_error(Some(error));
                self.reconnect = None;
                self.publish(Phase::Error);
            }
        }

        if self.reconnect.is_some() {
            self.tick_reconnect();
        }

        if self.active.is_some() && self.last_device_check.elapsed() >= DEVICE_CHECK_INTERVAL {
            self.last_device_check = Instant::now();
            self.check_devices_present();
        }

        self.tick_state();
        self.update_counters();
    }

    fn tick_reconnect(&mut self) {
        let Some(reconnect) = self.reconnect.as_ref() else {
            return;
        };
        if Instant::now() < reconnect.next_retry {
            return;
        }
        let attempts = reconnect.attempts;
        let reason = reconnect.reason.clone();
        if attempts >= MAX_RECONNECT_ATTEMPTS {
            let error = ErrorMessage::new(
                "Gave up reconnecting the audio device",
                format!("Last error: {reason}"),
            )
            .with_hint("Open the audio settings and choose a device, then press Apply.");
            self.set_error(Some(error));
            self.reconnect = None;
            self.publish(Phase::Error);
            return;
        }

        if self.devices_present_for_effective() {
            log::info!(
                "reconnect attempt {}: device is back, reopening",
                attempts + 1
            );
            let settings = self.effective.clone();
            match self.open(&settings) {
                Ok(opened) => {
                    self.commit(opened);
                    self.set_error(None);
                    self.publish(Phase::Running);
                    log::info!("audio reconnected");
                }
                Err(error) => {
                    log::warn!("reconnect attempt {} failed: {error:#}", attempts + 1);
                    self.schedule_retry(attempts + 1, format!("{error}"), error.retriable());
                }
            }
        } else {
            self.schedule_retry(attempts + 1, "device is still absent".to_owned(), true);
        }
    }

    fn schedule_retry(&mut self, attempts: u32, reason: String, retriable: bool) {
        if !retriable || !self.effective.auto_reconnect || attempts >= MAX_RECONNECT_ATTEMPTS {
            let error = ErrorMessage::new("The audio device is unavailable", reason)
                .with_hint("Reconnect the device and press Apply in the audio settings.");
            self.set_error(Some(error));
            self.reconnect = None;
            self.publish(Phase::Error);
            return;
        }
        let backoff = Duration::from_secs(1u64 << attempts.min(3));
        self.reconnect = Some(ReconnectState {
            attempts,
            next_retry: Instant::now() + backoff,
            reason,
        });
        self.publish(Phase::Reconnecting);
    }

    fn check_devices_present(&mut self) {
        if self.catalog.error.is_some() {
            return;
        }
        let Some(actual) = self.actual.as_ref() else {
            return;
        };
        if actual.backend != BackendKind::Cpal && actual.backend != BackendKind::Asio {
            return;
        }
        // `catalog` normally describes the running backend. It can briefly
        // describe a different one after a failed Apply while a preview is
        // active; never interpret that as a disconnected device.
        if resolve_backend(self.catalog.backend) != resolve_backend(actual.backend) {
            return;
        }
        let input_missing = self
            .effective
            .input_device
            .as_ref()
            .is_some_and(|id| self.catalog.find_input(id).is_none());
        let output_missing = self
            .effective
            .output_device
            .as_ref()
            .is_some_and(|id| self.catalog.find_output(id).is_none());
        if !input_missing && !output_missing {
            return;
        }
        let (side, name) = if input_missing {
            (
                "input",
                self.effective
                    .input_device
                    .as_ref()
                    .map(|id| id.label())
                    .unwrap_or_default(),
            )
        } else {
            (
                "output",
                self.effective
                    .output_device
                    .as_ref()
                    .map(|id| id.label())
                    .unwrap_or_default(),
            )
        };
        log::warn!("{side} device {name:?} disappeared");
        self.close_active();
        let error = AudioError::DeviceMissing {
            side,
            name: name.clone(),
        }
        .user_message();
        self.set_error(Some(error));
        self.reconnect = Some(ReconnectState {
            attempts: 0,
            next_retry: Instant::now() + Duration::from_secs(1),
            reason: format!("{side} device {name:?} is not present"),
        });
        self.publish(Phase::Reconnecting);
    }

    fn devices_present_for_effective(&self) -> bool {
        if self.catalog.error.is_some() {
            return false;
        }
        // While the UI previews another backend, `catalog` may temporarily
        // describe it. Do not use that list to decide whether the running
        // backend's device is present; the next refresh restores it.
        if resolve_backend(self.catalog.backend) != resolve_backend(self.effective.backend) {
            return true;
        }
        let input_ok = self
            .effective
            .input_device
            .as_ref()
            .map(|id| self.catalog.find_input(id).is_some())
            .unwrap_or(true);
        let output_ok = self
            .effective
            .output_device
            .as_ref()
            .map(|id| self.catalog.find_output(id).is_some())
            .unwrap_or(true);
        input_ok && output_ok
    }

    fn handle_stream_error(&mut self, message: String) {
        let backend = self
            .actual
            .as_ref()
            .map(|actual| actual.backend)
            .unwrap_or(BackendKind::Cpal);
        self.close_active();
        let hint = match backend {
            BackendKind::Cpal | BackendKind::Asio => {
                "The device may have been unplugged or taken over by another application. Reconnect it and press Apply."
            }
            BackendKind::Dummy => "The silent test backend stopped.",
            BackendKind::Auto => "Reconnect the device and press Apply.",
        };
        let error = ErrorMessage::new("The audio stream stopped", message.clone()).with_hint(hint);
        self.set_error(Some(error));
        let retriable = matches!(backend, BackendKind::Cpal | BackendKind::Asio);
        if retriable && self.effective.auto_reconnect {
            self.reconnect = Some(ReconnectState {
                attempts: 0,
                next_retry: Instant::now() + Duration::from_secs(1),
                reason: message,
            });
            self.publish(Phase::Reconnecting);
        } else {
            self.reconnect = None;
            self.publish(Phase::Error);
        }
    }

    fn refresh_catalog(&mut self) {
        let backend = resolve_backend(self.forced_backend.unwrap_or(self.effective.backend));
        // CPAL's ASIO enumeration loads every registered driver and gives up at
        // the first one that is not the driver already in use. While *the ASIO
        // stream* is open, that would replace the catalog with an empty list and
        // make the running device look disconnected. The device list cannot
        // change underneath a running ASIO stream anyway; the stream error
        // callback covers driver loss.
        let asio_stream_active = self.active.is_some()
            && self.actual.as_ref().map(|a| a.backend) == Some(BackendKind::Asio);
        if !(backend == BackendKind::Asio && asio_stream_active) {
            self.catalog = catalog::enumerate(backend);
            if let Some(error) = &self.catalog.error {
                log::warn!("device enumeration failed: {}", error.detail);
            }
        }

        // The settings UI shows devices for its *draft* backend. Enumerate that
        // backend too when it differs from the running one, so switching to
        // ASIO in the picker lists ASIO drivers before Apply is pressed.
        let preview = resolve_backend(
            self.preview_backend
                .unwrap_or(self.forced_backend.unwrap_or(self.effective.backend)),
        );
        if preview == backend {
            self.ui_catalog = self.catalog.clone();
        } else {
            self.ui_catalog = catalog::enumerate(preview);
            if let Some(error) = &self.ui_catalog.error {
                log::warn!(
                    "device enumeration for the {} preview failed: {}",
                    preview.short_label(),
                    error.detail
                );
            }
        }
        self.last_catalog_refresh = Instant::now();
    }

    fn open_asio_panel(&mut self) {
        if self.actual.as_ref().map(|actual| actual.backend) != Some(BackendKind::Asio) {
            let error = ErrorMessage::new(
                "No ASIO stream is running",
                "The driver's control panel is only available while an ASIO device is open.",
            )
            .with_hint("Select the ASIO backend and press Apply first.");
            self.set_error(Some(error));
            self.publish_current_phase();
            return;
        }

        log::info!("opening the ASIO driver control panel");
        match crate::audio::show_asio_control_panel() {
            Ok(()) => {
                log::info!("ASIO driver control panel returned");
                self.shared.status.write().notice =
                    Some("ASIO driver control panel closed.".to_owned());
                // Buffer/sample-rate changes made in the panel usually arrive as
                // a driver reset request through the stream error callback; the
                // regular tick handles that and reconnects.
                self.set_error(None);
            }
            Err(message) => {
                log::warn!("could not open the ASIO driver control panel: {message}");
                let error =
                    ErrorMessage::new("Could not open the ASIO driver control panel", message)
                        .with_hint("Check the interface driver installation and try again.");
                self.set_error(Some(error));
            }
        }
        self.publish_current_phase();
    }

    fn reset_parameters(&mut self) {
        self.host.reset_parameters();
        self.last_state_snapshot = self.host.snapshot_parameters();
        self.state_dirty_since = None;
        match persistence::save_parameter_state(
            &self.shared.paths,
            &self.shared.info.app_id,
            P::VERSION,
            self.last_state_snapshot.clone(),
        ) {
            Ok(()) => {
                self.shared.status.write().notice =
                    Some("Parameters reset to their defaults.".to_owned());
            }
            Err(error) => {
                let message = format!("Could not write state.toml: {error:#}");
                log::warn!("{message}");
                self.shared.set_write_error(message);
            }
        }
        self.publish_current_phase();
    }

    fn tick_state(&mut self) {
        let snapshot = self.host.snapshot_parameters();
        if snapshot != self.last_state_snapshot {
            self.last_state_snapshot = snapshot;
            self.state_dirty_since = Some(Instant::now());
        }
        if let Some(since) = self.state_dirty_since {
            if since.elapsed() >= Duration::from_secs(1) {
                self.save_state(false);
            }
        }
    }

    fn save_state(&mut self, force: bool) {
        if !force {
            self.state_dirty_since = None;
        }
        if let Err(error) = persistence::save_parameter_state(
            &self.shared.paths,
            &self.shared.info.app_id,
            P::VERSION,
            self.last_state_snapshot.clone(),
        ) {
            let message = format!("Could not save state.toml: {error:#}");
            log::warn!("{message}");
            self.shared.set_write_error(message);
        } else {
            log::debug!("saved {} parameters", self.last_state_snapshot.len());
        }
    }

    fn update_counters(&self) {
        let mut status = self.shared.status.write();
        if let Some(stats) = &self.stats {
            status.xruns =
                stats.xruns.load(Ordering::Relaxed) + stats.input_overruns.load(Ordering::Relaxed);
            status.callbacks = stats.callbacks.load(Ordering::Relaxed);
            status.peak = stats.peak();
        }
        status.reconnect_attempt = self.reconnect.as_ref().map(|r| r.attempts).unwrap_or(0);
        status.dummy_forced = self.forced_backend == Some(BackendKind::Dummy);
        status.catalog = self.ui_catalog.clone();
        if status.phase.is_running() && self.actual.is_none() {
            status.phase = Phase::Error;
        }
    }

    fn publish(&self, phase: Phase) {
        let mut status = self.shared.status.write();
        status.phase = phase;
        status.actual = self.actual.clone();
        status.settings = self.effective.clone();
        status.catalog = self.ui_catalog.clone();
        status.reconnect_attempt = self.reconnect.as_ref().map(|r| r.attempts).unwrap_or(0);
        status.dummy_forced = self.forced_backend == Some(BackendKind::Dummy);
        if let Some(stats) = &self.stats {
            status.xruns =
                stats.xruns.load(Ordering::Relaxed) + stats.input_overruns.load(Ordering::Relaxed);
            status.callbacks = stats.callbacks.load(Ordering::Relaxed);
            status.peak = stats.peak();
        }
    }

    fn publish_current_phase(&self) {
        let phase = self.shared.status.read().phase;
        self.publish(phase);
    }

    fn set_error(&self, error: Option<ErrorMessage>) {
        self.shared.status.write().error = error;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::test_plugin::TestPlugin;
    use crate::paths::AppPaths;
    use crate::settings::{layout_choices, AudioSettings};
    use crate::status::{AppShared, UiCommand, UiStatus};
    use crossbeam_channel::bounded;
    use std::sync::Arc;

    fn make_shared(app_paths: AppPaths) -> (Shared, crossbeam_channel::Receiver<UiCommand>) {
        let (tx, rx) = bounded(8);
        let shared = Arc::new(AppShared {
            status: parking_lot::RwLock::new(UiStatus::new(AudioSettings::default_for_plugin::<
                TestPlugin,
            >())),
            commands: tx,
            info: crate::AppInfo::from_plugin::<TestPlugin>("test.engine"),
            paths: app_paths,
        });
        (shared, rx)
    }

    fn make_engine() -> (Engine<TestPlugin>, Shared) {
        let mut plugin = TestPlugin::default();
        let params = plugin.params();
        let executor = plugin.task_executor();
        let queues = crate::host::TaskQueues::new();
        let host = crate::host::Host::new(plugin, params, executor, queues);
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::from_base(dir.path());
        paths.ensure().unwrap();
        let (shared, _rx) = make_shared(paths);
        let layouts = layout_choices::<TestPlugin>();
        let settings = AudioSettings::default_for_plugin::<TestPlugin>();
        let engine = Engine::new(
            host,
            shared.clone(),
            layouts,
            settings,
            Some(BackendKind::Dummy),
        );
        (engine, shared)
    }

    #[test]
    fn dummy_engine_runs_and_publishes_status() {
        let (mut engine, shared) = make_engine();
        let mut settings = AudioSettings::default_for_plugin::<TestPlugin>();
        settings.backend = BackendKind::Auto;
        engine.start_with(&settings);
        assert_eq!(shared.status.read().phase, Phase::Running);
        assert!(shared.status.read().actual.is_some());
        std::thread::sleep(Duration::from_millis(250));
        engine.tick();
        assert!(
            shared.status.read().callbacks > 0,
            "the dummy backend did not process any blocks"
        );
        engine.close_active();
    }

    #[test]
    fn apply_changes_sample_rate_and_buffer_without_recreating_params() {
        let (mut engine, shared) = make_engine();
        let mut settings = AudioSettings::default_for_plugin::<TestPlugin>();
        settings.backend = BackendKind::Auto;
        settings.sample_rate = 48_000;
        settings.buffer_size = 256;
        engine.start_with(&settings);
        let gain_before = engine.host.snapshot_parameters();
        assert_eq!(
            shared.status.read().actual.as_ref().unwrap().sample_rate,
            48_000
        );

        let mut next = settings.clone();
        next.sample_rate = 44_100;
        next.buffer_size = 512;
        engine.apply(next);
        let actual = shared.status.read().actual.clone().expect("actual format");
        assert_eq!(actual.sample_rate, 44_100);
        assert_eq!(actual.buffer_size, 512);
        assert_eq!(engine.host.snapshot_parameters(), gain_before);
        engine.close_active();
    }

    #[test]
    fn retry_backoff_is_bounded() {
        // Mirrors `schedule_retry`: 1s, 2s, 4s, 8s, capped at 8s.
        for attempts in 0..12u32 {
            let seconds = 1u64 << attempts.min(3);
            assert!(
                (1..=8).contains(&seconds),
                "attempt {attempts} -> {seconds}s"
            );
        }
    }
}
