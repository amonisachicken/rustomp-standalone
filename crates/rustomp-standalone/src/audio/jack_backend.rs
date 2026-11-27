// SPDX-License-Identifier: GPL-3.0-or-later

//! JACK backend (Linux required, macOS optional, Windows when a JACK install
//! exists). Enabled with the `jack` Cargo feature.
//!
//! The JACK server dictates the sample rate and buffer size; the settings UI
//! shows those actual values instead of the requested ones. Ports are
//! auto-connected to `system:capture_*` / `system:playback_*` when available and
//! otherwise left unconnected (silence, with a warning in the log).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use jack::{
    AudioIn, AudioOut, Client, ClientOptions, ClientStatus, Control, NotificationHandler, Port,
    ProcessHandler, ProcessScope,
};
use nih_plug::prelude::Plugin;

use super::processor::{Renderer, StreamStats};
use crate::error::AudioError;
use crate::host::Host;
use crate::settings::{BackendKind, LayoutChoice};
use crate::status::ActualFormat;

/// A connected but not yet activated JACK client. Used to learn the server's
/// sample rate/buffer size before calling `Plugin::initialize()`.
pub(crate) struct JackClient {
    client: Client,
    sample_rate: u32,
    buffer_size: u32,
}

impl JackClient {
    pub fn connect(app_name: &str) -> Result<Self, AudioError> {
        let (client, _status) = Client::new(app_name, ClientOptions::NO_START_SERVER)
            .map_err(|error| AudioError::Jack(error.to_string()))?;
        let sample_rate = client.sample_rate() as u32;
        let buffer_size = client.buffer_size();
        Ok(Self {
            client,
            sample_rate,
            buffer_size,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn buffer_size(&self) -> u32 {
        self.buffer_size
    }

    /// Register ports, activate the client and return the live streams.
    pub fn activate<P: Plugin>(
        self,
        host: Arc<Host<P>>,
        layout: LayoutChoice,
    ) -> Result<JackStreams<P>, AudioError> {
        let JackClient {
            client,
            sample_rate,
            buffer_size,
        } = self;

        let client_name = client.name().to_owned();
        let mut in_ports = Vec::with_capacity(layout.input_channels as usize);
        let mut out_ports = Vec::with_capacity(layout.output_channels as usize);
        for channel in 0..layout.input_channels {
            let name = format!("in_{}", channel + 1);
            let port = client
                .register_port(&name, AudioIn::default())
                .map_err(|error| AudioError::Jack(format!("could not register {name}: {error}")))?;
            in_ports.push(port);
        }
        for channel in 0..layout.output_channels {
            let name = format!("out_{}", channel + 1);
            let port = client
                .register_port(&name, AudioOut::default())
                .map_err(|error| AudioError::Jack(format!("could not register {name}: {error}")))?;
            out_ports.push(port);
        }

        let stats = StreamStats::new();
        let current_rate = Arc::new(AtomicU32::new(sample_rate));
        let max_block = (buffer_size as usize).max(64) * 2;
        let renderer = Renderer::new(
            host.clone(),
            layout.audio_io_layout,
            sample_rate as f32,
            max_block,
            None,
            stats.clone(),
        );
        let input_interleaved = vec![0.0f32; max_block * layout.input_channels as usize];

        let process = JackProcess {
            renderer,
            in_ports,
            out_ports,
            input_interleaved,
        };
        let active = client
            .activate_async(
                JackNotifications {
                    stats: stats.clone(),
                    sample_rate: current_rate,
                },
                process,
            )
            .map_err(|error| AudioError::Jack(error.to_string()))?;

        // Best-effort auto-connect to the system ports. This must happen after
        // activation, because JACK only publishes the client's ports then.
        for channel in 0..layout.input_channels {
            let source = format!("system:capture_{}", channel + 1);
            let destination = format!("{client_name}:in_{}", channel + 1);
            if let Err(error) = active
                .as_client()
                .connect_ports_by_name(&source, &destination)
            {
                log::warn!("JACK: could not connect {source} -> {destination}: {error}");
            }
        }
        for channel in 0..layout.output_channels {
            let source = format!("{client_name}:out_{}", channel + 1);
            let destination = format!("system:playback_{}", channel + 1);
            if let Err(error) = active
                .as_client()
                .connect_ports_by_name(&source, &destination)
            {
                log::warn!("JACK: could not connect {source} -> {destination}: {error}");
            }
        }

        let plugin_latency = host
            .latency_samples
            .load(std::sync::atomic::Ordering::Relaxed);
        let latency_ms = buffer_size as f32 / sample_rate as f32 * 1000.0 * 2.0
            + plugin_latency as f32 / sample_rate as f32 * 1000.0;

        Ok(JackStreams {
            _client: active,
            stats,
            actual: ActualFormat {
                backend: BackendKind::Jack,
                backend_label: "JACK".to_owned(),
                input_device: if layout.has_input() {
                    Some("JACK system capture".to_owned())
                } else {
                    None
                },
                output_device: "JACK system playback".to_owned(),
                sample_rate,
                buffer_size,
                input_channels: layout.input_channels,
                output_channels: layout.output_channels,
                layout_label: layout.label,
                latency_ms,
                plugin_latency_samples: plugin_latency,
                dummy: false,
            },
        })
    }
}

/// Surfaces JACK server shutdown/sample-rate changes as stream errors so the
/// control thread can stop and reconnect (FR-34).
struct JackNotifications {
    stats: Arc<StreamStats>,
    sample_rate: Arc<AtomicU32>,
}

impl NotificationHandler for JackNotifications {
    fn shutdown(&mut self, status: ClientStatus, reason: &str) {
        self.stats
            .push_error(format!("JACK server shutdown ({status:?}): {reason}"));
    }

    fn sample_rate(&mut self, _client: &Client, sample_rate: jack::Frames) -> Control {
        let new_rate = sample_rate as u32;
        // The callback is also delivered once during activation with the
        // current rate; only a real change needs a restart.
        let previous = self.sample_rate.swap(new_rate, Ordering::Relaxed);
        if previous != 0 && previous != new_rate {
            self.stats.push_error(format!(
                "JACK server changed its sample rate from {previous} to {new_rate} Hz; reapply \
                 the audio settings"
            ));
        }
        Control::Continue
    }
}

struct JackProcess<P: Plugin> {
    renderer: Renderer<P>,
    in_ports: Vec<Port<AudioIn>>,
    out_ports: Vec<Port<AudioOut>>,
    input_interleaved: Vec<f32>,
}

impl<P: Plugin> ProcessHandler for JackProcess<P> {
    fn process(&mut self, _client: &Client, process_scope: &ProcessScope) -> Control {
        let frames = process_scope.n_frames() as usize;
        let in_channels = self.in_ports.len();
        let out_channels = self.out_ports.len();

        for (channel, port) in self.in_ports.iter().enumerate() {
            let samples = port.as_slice(process_scope);
            let count = frames.min(samples.len());
            for frame in 0..count {
                self.input_interleaved[frame * in_channels + channel] = samples[frame];
            }
        }
        let input_len = frames * in_channels;
        self.renderer
            .render_with_input(frames, &self.input_interleaved[..input_len]);

        let output = self.renderer.output();
        for (channel, port) in self.out_ports.iter_mut().enumerate() {
            let samples = port.as_mut_slice(process_scope);
            let count = frames.min(samples.len());
            for frame in 0..count {
                samples[frame] = output[frame * out_channels + channel];
            }
        }

        Control::Continue
    }
}

pub(crate) struct JackStreams<P: Plugin> {
    _client: jack::AsyncClient<JackNotifications, JackProcess<P>>,
    pub actual: ActualFormat,
    pub stats: Arc<StreamStats>,
}

// The `AsyncClient` is generic over the process handler type. We only ever use
// the type-erased handle here; the concrete handler lives inside the client.
