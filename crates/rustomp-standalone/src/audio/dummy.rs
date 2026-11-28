// SPDX-License-Identifier: GPL-3.0-or-later

//! Silent test backend (`--backend dummy`).
//!
//! Runs the full plugin process loop at wall-clock speed with zeroed input so
//! settings, parameter state and the UI can be exercised without any audio
//! hardware. It is intentionally only reachable from the command line, never
//! as a fallback (FR-42).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nih_plug::prelude::Plugin;

use super::processor::{Renderer, StreamStats};
use crate::error::AudioError;
use crate::host::Host;
use crate::settings::{BackendKind, LayoutChoice};
use crate::status::ActualFormat;

pub(crate) struct DummyStream {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub actual: ActualFormat,
    pub stats: Arc<StreamStats>,
}

impl DummyStream {
    pub fn open<P: Plugin>(
        host: Arc<Host<P>>,
        layout: LayoutChoice,
        input_channels: u32,
        output_channels: u32,
        sample_rate: u32,
        buffer_size: u32,
    ) -> Result<Self, AudioError> {
        let period = buffer_size.max(64);
        let stats = StreamStats::new();
        let mut renderer = Renderer::new(
            host,
            layout.audio_io_layout,
            input_channels as usize,
            output_channels as usize,
            0,
            1,
            0,
            1,
            sample_rate as f32,
            period as usize * 2,
            None,
            stats.clone(),
        );
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let block_duration = Duration::from_secs_f64(period as f64 / sample_rate as f64);

        let thread = std::thread::Builder::new()
            .name("rustomp-dummy-audio".to_owned())
            .spawn(move || {
                let mut next = Instant::now();
                while !thread_stop.load(Ordering::Relaxed) {
                    renderer.render(period as usize);
                    next += block_duration;
                    let now = Instant::now();
                    if next > now {
                        std::thread::sleep(next - now);
                    } else {
                        // Fell behind (debug build / loaded machine): reset the
                        // deadline instead of accumulating a sleep debt.
                        next = now;
                    }
                }
            })
            .map_err(|error| AudioError::EngineStopped(format!("dummy backend thread: {error}")))?;

        Ok(Self {
            stop,
            thread: Some(thread),
            stats,
            actual: ActualFormat {
                backend: BackendKind::Dummy,
                backend_label: "Dummy (no audio)".to_owned(),
                input_device: None,
                output_device: "Dummy".to_owned(),
                sample_rate,
                buffer_size: period,
                input_channels,
                output_channels,
                layout_label: layout.label,
                latency_ms: period as f32 / sample_rate as f32 * 1000.0,
                plugin_latency_samples: 0,
                dummy: true,
            },
        })
    }
}

impl Drop for DummyStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
