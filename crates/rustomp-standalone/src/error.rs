// SPDX-License-Identifier: GPL-3.0-or-later

//! User-facing errors and the internal error chain.
//!
//! Anything shown in the UI is an [`ErrorMessage`]: a short title, an optional
//! suggested action and a technical detail block that can be copied into a bug
//! report. Internal errors stay in [`AudioError`] and are logged with their full
//! chain; the UI never shows a bare Rust panic.

use std::fmt;

/// A user-facing error. `detail` may contain an error chain, device names and
/// sample formats; it is only shown in the expandable diagnostics block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorMessage {
    /// Short, non-technical title, e.g. `"Output device not found"`.
    pub title: String,
    /// One sentence telling the user what to do next.
    pub hint: Option<String>,
    /// Technical detail: error chain, device list, supported formats.
    pub detail: String,
}

impl ErrorMessage {
    pub fn new(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            hint: None,
            detail: detail.into(),
        }
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Full text used by the "copy diagnostics" button and the log file.
    pub fn to_diagnostics(&self) -> String {
        let mut out = self.title.clone();
        if let Some(hint) = &self.hint {
            out.push_str("\nHint: ");
            out.push_str(hint);
        }
        if !self.detail.is_empty() {
            out.push_str("\nDetail: ");
            out.push_str(&self.detail);
        }
        out
    }
}

impl fmt::Display for ErrorMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.title)?;
        if let Some(hint) = &self.hint {
            write!(f, " ({hint})")?;
        }
        Ok(())
    }
}

impl std::error::Error for ErrorMessage {}

/// Internal audio/setup errors. These are mapped to [`ErrorMessage`] at the UI
/// boundary so the wording can stay user-centric.
#[derive(Debug, thiserror::Error)]
pub(crate) enum AudioError {
    #[error("no audio backend is available")]
    NoBackend,

    #[error("the {side} device {name:?} is not present")]
    DeviceMissing { side: &'static str, name: String },

    #[error("{side} stream could not be built: {source}")]
    BuildStream {
        side: &'static str,
        #[source]
        source: cpal::Error,
    },

    #[error("{side} stream could not be started: {source}")]
    PlayStream {
        side: &'static str,
        #[source]
        source: cpal::Error,
    },

    #[error("could not enumerate audio devices: {0}")]
    Enumerate(#[from] cpal::Error),

    #[error("could not read the device configuration: {0}")]
    DeviceConfig(cpal::Error),

    #[error("the audio host API is unavailable: {0}")]
    HostUnavailable(String),

    #[error("the plugin rejected the audio configuration during initialize()")]
    PluginInitFailed,

    #[error("the audio configuration is invalid: {0}")]
    InvalidSettings(String),

    #[error("the audio engine stopped unexpectedly: {0}")]
    EngineStopped(String),

    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl AudioError {
    /// Whether retrying the same configuration might succeed later (device
    /// unplugged / backend temporarily gone) as opposed to a permanently
    /// invalid request.
    pub(crate) fn retriable(&self) -> bool {
        match self {
            AudioError::BuildStream { source, .. } | AudioError::PlayStream { source, .. } => {
                cpal_error_is_transient(source)
            }
            AudioError::DeviceMissing { .. }
            | AudioError::EngineStopped(_)
            | AudioError::NoBackend
            | AudioError::HostUnavailable(_) => true,
            _ => false,
        }
    }

    /// Map an internal error to text the user can act on.
    pub(crate) fn user_message(&self) -> ErrorMessage {
        match self {
            AudioError::NoBackend => ErrorMessage::new(
                "No audio backend is available",
                "The platform audio API could not be initialised.",
            )
            .with_hint("Open the audio settings and choose a different backend."),

            AudioError::DeviceMissing { side, name } => ErrorMessage::new(
                format!("The selected {side} device is not connected"),
                format!("{side} device {name:?} was not found."),
            )
            .with_hint(format!(
                "Reconnect the device, then choose it again in the audio settings. The host \
                 will not silently switch to the system default {side} device."
            )),

            AudioError::BuildStream { side, source } => ErrorMessage::new(
                format!("Could not open the {side} stream"),
                format!("{source}"),
            )
            .with_hint(
                "The device may be in use by another application, or the format may be \
                 unsupported. Try another device, sample rate or buffer size.",
            ),

            AudioError::PlayStream { side, source } => ErrorMessage::new(
                format!("Could not start the {side} stream"),
                format!("{source}"),
            )
            .with_hint("Try applying the audio settings again."),

            AudioError::Enumerate(source) => {
                ErrorMessage::new("Could not list audio devices", format!("{source}"))
                    .with_hint("Check that the audio service is running.")
            }

            AudioError::DeviceConfig(source) => ErrorMessage::new(
                "Could not read the device capabilities",
                format!("{source}"),
            )
            .with_hint("Try another device."),

            AudioError::HostUnavailable(source) => {
                ErrorMessage::new("The audio host API is unavailable", source.clone())
                    .with_hint("Check that the platform audio service is installed and running.")
            }

            AudioError::PluginInitFailed => ErrorMessage::new(
                "The plugin rejected the audio format",
                "Plugin::initialize() returned false for the selected sample rate/layout.",
            )
            .with_hint("Try a different sample rate or mono/stereo layout."),

            AudioError::InvalidSettings(message) => {
                ErrorMessage::new("The audio settings are invalid", message.clone())
            }

            AudioError::EngineStopped(message) => {
                ErrorMessage::new("The audio engine stopped", message.clone())
            }

            AudioError::Other(error) => {
                ErrorMessage::new("Audio setup failed", format!("{error:#}"))
            }
        }
    }
}

/// CPAL errors that can disappear on their own (unplug/replug, driver busy,
/// ASIO reset after changing the driver control panel) instead of requiring a
/// different configuration.
fn cpal_error_is_transient(error: &cpal::Error) -> bool {
    use cpal::ErrorKind;
    matches!(
        error.kind(),
        ErrorKind::DeviceBusy
            | ErrorKind::DeviceNotAvailable
            | ErrorKind::DeviceChanged
            | ErrorKind::StreamInvalidated
            | ErrorKind::HostUnavailable
    )
}
