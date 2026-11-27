// SPDX-License-Identifier: GPL-3.0-or-later

//! Audio engine: device catalog, backends and the realtime renderer.

pub(crate) mod catalog;
pub(crate) mod cpal_backend;
pub(crate) mod dummy;
pub(crate) mod engine;
#[cfg(feature = "jack")]
pub(crate) mod jack_backend;
pub(crate) mod processor;
