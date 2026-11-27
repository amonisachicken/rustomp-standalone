// SPDX-License-Identifier: GPL-3.0-or-later

//! Static application metadata. Everything here is derived from the plugin's
//! `Plugin` constants, except the standalone `app_id` which the plugin author
//! chooses (it must differ from the plugin's CLAP/VST3/AU identifiers).

use nih_plug::prelude::Plugin;

/// Metadata for one standalone application.
#[derive(Clone, Debug)]
pub struct AppInfo {
    /// Human readable application name, e.g. `"Tube Heater"`.
    pub name: String,
    /// Reverse-DNS application id, e.g. `"com.honeypieeffects.tube_heater.standalone"`.
    /// Used as the per-app data directory name (`~/.rustomp-standalone/<app_id>/`).
    pub app_id: String,
    /// Plugin version, written to `state.toml`.
    pub version: String,
    /// Vendor name, shown in the About/status area.
    pub vendor: String,
    /// Project URL, shown in diagnostics.
    pub url: String,
    /// Copyright line, shown in diagnostics.
    pub copyright: String,
    /// Window size used when the plugin has no editor (logical pixels).
    pub editor_fallback_size: (u32, u32),
    /// Width of the framework-owned settings sidebar (logical pixels).
    pub sidebar_width: u32,
}

impl AppInfo {
    /// Derive the name, vendor, URL and version from the plugin and only ask for
    /// the standalone app id.
    pub fn from_plugin<P: Plugin>(app_id: impl Into<String>) -> Self {
        Self {
            name: P::NAME.to_owned(),
            app_id: app_id.into(),
            version: P::VERSION.to_owned(),
            vendor: P::VENDOR.to_owned(),
            url: P::URL.to_owned(),
            copyright: String::new(),
            editor_fallback_size: (760, 420),
            sidebar_width: 340,
        }
    }

    /// Construct metadata manually. Prefer [`AppInfo::from_plugin`] so the
    /// version can never drift from the plugin.
    pub fn new(name: impl Into<String>, app_id: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            app_id: app_id.into(),
            version: crate::VERSION.to_owned(),
            vendor: String::new(),
            url: String::new(),
            copyright: String::new(),
            editor_fallback_size: (760, 420),
            sidebar_width: 340,
        }
    }

    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = version.into();
        self
    }

    pub fn with_vendor(mut self, vendor: impl Into<String>) -> Self {
        self.vendor = vendor.into();
        self
    }

    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = url.into();
        self
    }

    pub fn with_copyright(mut self, copyright: impl Into<String>) -> Self {
        self.copyright = copyright.into();
        self
    }

    pub fn with_editor_fallback_size(mut self, width: u32, height: u32) -> Self {
        self.editor_fallback_size = (width, height);
        self
    }

    pub fn with_sidebar_width(mut self, width: u32) -> Self {
        self.sidebar_width = width;
        self
    }

    /// Validate the app id before it is used as a directory name and window id.
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.app_id.is_empty() {
            return Err("AppInfo.app_id must not be empty".to_owned());
        }
        if self.app_id.len() > 128 {
            return Err("AppInfo.app_id is longer than 128 bytes".to_owned());
        }
        let valid = self
            .app_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
        if !valid {
            return Err(format!(
                "AppInfo.app_id {:?} may only contain ASCII letters, digits, '.', '-' and '_'",
                self.app_id
            ));
        }
        if self.sidebar_width < 240 || self.sidebar_width > 640 {
            return Err("AppInfo.sidebar_width must be between 240 and 640".to_owned());
        }
        Ok(())
    }
}
