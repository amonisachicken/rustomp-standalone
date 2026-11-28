// SPDX-License-Identifier: GPL-3.0-or-later

//! **rustomp-standalone** — a reusable standalone host for `nih_plug` plugins.
//!
//! The crate is generic over any [`nih_plug::prelude::Plugin`]. A plugin only adds a
//! feature and a tiny binary:
//!
//! ```ignore
//! fn main() {
//!     rustomp_standalone::run::<MyPlugin>(
//!         rustomp_standalone::AppInfo::from_plugin::<MyPlugin>(
//!             "com.example.my_plugin.standalone",
//!         ),
//!     );
//! }
//! ```
//!
//! The host owns the audio device, the plugin instance and the window. The plugin's
//! own editor is embedded as a child view of the framework window; the framework
//! draws the audio settings/status sidebar with iced (the same stack as the
//! reference plugins) so there is exactly one windowing event loop per platform.
//!
//! See `README.md` and `docs/` for the architecture, integration contract and the
//! known limitations.

#![forbid(unsafe_op_in_unsafe_fn)]
#![deny(rust_2018_idioms)]
#![allow(clippy::too_many_arguments)]

mod app_info;
mod audio;
mod cli;
mod error;
mod host;
mod logging;
mod paths;
mod persistence;
mod run;
mod settings;
mod status;
mod ui;
mod win_console;

pub use app_info::AppInfo;
pub use error::ErrorMessage;
pub use paths::AppPaths;
pub use run::{run, run_with_exit_code};

#[cfg(all(feature = "asio", not(target_os = "windows")))]
compile_error!("the `asio` feature is Windows-only; disable it on macOS/Linux");
pub use settings::{layout_choices, AudioSettings, BackendKind, DeviceId, LayoutChoice};

/// The crate version, also written to `state.toml` diagnostics.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
