// SPDX-License-Identifier: GPL-3.0-or-later

//! Audio engine: device catalog, backends and the realtime renderer.

pub(crate) mod catalog;
pub(crate) mod channel_names;
pub(crate) mod cpal_backend;
pub(crate) mod dummy;
pub(crate) mod engine;
pub(crate) mod processor;

/// Open the control panel of the ASIO driver that owns the running stream.
///
/// The call blocks until the driver's panel closes and must run on the thread
/// that opened the driver (the audio control thread). It is a no-op error when
/// no ASIO stream is open, because the driver is unloaded in that case.
#[cfg(all(target_os = "windows", feature = "asio"))]
pub(crate) fn show_asio_control_panel() -> Result<(), String> {
    asio_sys::show_control_panel().map_err(|error| error.to_string())
}

#[cfg(not(all(target_os = "windows", feature = "asio")))]
pub(crate) fn show_asio_control_panel() -> Result<(), String> {
    Err("ASIO is not compiled into this build".to_owned())
}
