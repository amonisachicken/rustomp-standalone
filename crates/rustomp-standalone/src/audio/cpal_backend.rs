// SPDX-License-Identifier: GPL-3.0-or-later

//! CPAL backend: CoreAudio (macOS), WASAPI/ASIO (Windows), ALSA (Linux).
//!
//! Input and output are separate CPAL streams. Input samples are handed to the
//! output callback through an `rtrb` ring buffer so different devices with
//! slightly different clocks can coexist; an empty ring is silence, not a
//! crash, and is counted as an xrun in the UI.

use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, Device, Sample, SampleFormat, Stream, StreamConfig, SupportedBufferSize,
    SupportedStreamConfigRange,
};
use nih_plug::prelude::Plugin;
use rtrb::{Producer, RingBuffer};

use super::processor::{Renderer, StreamStats};
use crate::error::AudioError;
use crate::host::Host;
use crate::settings::{AudioSettings, BackendKind, DeviceId, LayoutChoice};
use crate::status::{ActualFormat, DeviceCatalog};

/// How many periods of input audio the hand-off ring can hold.
const RING_PERIODS: usize = 16;

/// One opened CPAL engine. Must stay alive; dropping it stops the streams.
pub(crate) struct CpalStreams {
    _input: Option<Stream>,
    _output: Stream,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
    pub actual: ActualFormat,
    pub stats: Arc<StreamStats>,
    /// The devices that were actually opened (defaults resolved). The engine
    /// writes these back to `audio.toml` after a successful start.
    pub input_id: Option<DeviceId>,
    pub output_id: DeviceId,
}

impl Drop for CpalStreams {
    fn drop(&mut self) {
        // Stop the old callbacks before the new streams are created. Without
        // this, repeated Apply operations can leave CoreAudio/WASAPI streams
        // running and eventually exhaust the device.
        self.shutdown
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(input) = &self._input {
            let _ = input.pause();
        }
        let _ = self._output.pause();
    }
}

impl CpalStreams {
    /// Start both callbacks. Streams are built paused so the engine can
    /// initialize the plugin with the format the device actually accepted
    /// before the first callback runs.
    pub(crate) fn play(&self) -> Result<(), AudioError> {
        self._output
            .play()
            .map_err(|source| AudioError::PlayStream {
                side: "output",
                source,
            })?;
        if let Some(input) = &self._input {
            input.play().map_err(|source| AudioError::PlayStream {
                side: "input",
                source,
            })?;
        }
        Ok(())
    }
}

/// Everything needed to open a CPAL stream pair, resolved against the device
/// capabilities first so failures are reported before any stream is created.
struct Plan {
    input: Option<DevicePlan>,
    output: DevicePlan,
    backend: BackendKind,
    sample_rate: u32,
    buffer_size: u32,
}

struct DevicePlan {
    device: Device,
    id: DeviceId,
    config: StreamConfig,
    format: SampleFormat,
}

/// Open the streams and return the actual format for the UI.
pub(crate) fn open<P: Plugin>(
    host: Arc<Host<P>>,
    settings: &AudioSettings,
    layout: LayoutChoice,
    catalog: &DeviceCatalog,
    backend: BackendKind,
) -> Result<CpalStreams, AudioError> {
    let plan = resolve_plan(settings, layout.clone(), catalog, backend)?;
    let stats = StreamStats::new();

    // Ring for input -> output hand-off. Prefill one period of silence so the
    // first output callback does not report a spurious underrun.
    let input_channels = plan
        .input
        .as_ref()
        .map(|input| input.config.channels as usize)
        .unwrap_or(0);
    let output_channels = plan.output.config.channels as usize;
    let ring_capacity =
        (plan.buffer_size as usize * RING_PERIODS * input_channels.max(1)).max(4096);
    let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (producer, consumer) = RingBuffer::<f32>::new(ring_capacity);
    let mut producer = Some(producer);
    if let Some(producer) = producer.as_mut() {
        // Two periods: some backends deliver two engine periods per callback,
        // and starting with only one would report a spurious underrun.
        for _ in 0..(plan.buffer_size as usize * 2 * input_channels) {
            let _ = producer.push(0.0);
        }
    }

    // Preallocate for the largest block any backend may deliver. WASAPI shared
    // mode can hand the callback two engine periods even when one was
    // requested; growing later would allocate on the realtime thread.
    let max_block = 8192;
    let renderer = Renderer::new(
        host.clone(),
        layout.audio_io_layout,
        input_channels,
        output_channels,
        settings.input_l.saturating_sub(1) as usize,
        settings.input_r.saturating_sub(1) as usize,
        settings.output_l.saturating_sub(1) as usize,
        settings.output_r.saturating_sub(1) as usize,
        plan.sample_rate as f32,
        max_block,
        if input_channels > 0 {
            Some(consumer)
        } else {
            None
        },
        stats.clone(),
    );
    let renderer = Arc::new(parking_lot::Mutex::new(renderer));

    let _input = match &plan.input {
        Some(input) => {
            let producer = producer.expect("input producer");
            Some(build_input_stream(
                &input.device,
                input.config,
                input.format,
                producer,
                stats.clone(),
                input_channels,
                shutdown.clone(),
            )?)
        }
        None => None,
    };

    let output_plan = &plan.output;
    let output_stream = build_output_stream(
        &output_plan.device,
        output_plan.config,
        output_plan.format,
        renderer.clone(),
        stats.clone(),
        shutdown.clone(),
    )?;

    // The backend may round the requested period up (WASAPI shared mode) or
    // deliver a larger block than configured. Ask the stream what it really
    // uses and report/initialize with that value.
    let output_buffer = output_stream.buffer_size().unwrap_or(plan.buffer_size);
    let input_buffer = _input
        .as_ref()
        .and_then(|stream| stream.buffer_size().ok())
        .unwrap_or(output_buffer);
    let actual_buffer = output_buffer.max(input_buffer);

    let plugin_latency = host
        .latency_samples
        .load(std::sync::atomic::Ordering::Relaxed);
    let buffer_ms = actual_buffer as f32 / plan.sample_rate as f32 * 1000.0;
    // One buffer for capture and one for playback, plus the plugin's reported
    // latency. This is an estimate, not a measured round trip.
    let latency_ms = buffer_ms * 2.0 + plugin_latency as f32 / plan.sample_rate as f32 * 1000.0;

    let input_id = plan.input.as_ref().map(|input| input.id.clone());
    let output_id = plan.output.id.clone();
    let instance = CpalStreams {
        _input,
        _output: output_stream,
        shutdown,
        input_id,
        output_id,
        stats,
        actual: ActualFormat {
            backend: plan.backend,
            backend_label: plan.backend.short_label().to_owned(),
            input_device: plan.input.as_ref().map(|input| input.id.label()),
            output_device: plan.output.id.label(),
            sample_rate: plan.sample_rate,
            buffer_size: actual_buffer,
            input_channels: input_channels as u32,
            output_channels: output_channels as u32,
            layout_label: layout.label.clone(),
            latency_ms,
            plugin_latency_samples: plugin_latency,
            dummy: false,
        },
    };

    log::info!(
        "opened CPAL: {} in / {} out, {} Hz, {} frames",
        instance
            .actual
            .input_device
            .clone()
            .unwrap_or_else(|| "no input".to_owned()),
        instance.actual.output_device,
        instance.actual.sample_rate,
        instance.actual.buffer_size
    );

    Ok(instance)
}

fn resolve_plan(
    settings: &AudioSettings,
    layout: LayoutChoice,
    catalog: &DeviceCatalog,
    backend: BackendKind,
) -> Result<Plan, AudioError> {
    let host = cpal_host(backend)?;
    let sample_rate = settings.sample_rate;
    let buffer_size = settings.buffer_size;

    let output_id = settings
        .output_device
        .clone()
        .or_else(|| {
            // ASIO has one driver for both directions: if only the input was
            // chosen explicitly, use the same driver for the output.
            if backend == BackendKind::Asio {
                settings.input_device.clone()
            } else {
                None
            }
        })
        .or_else(|| {
            catalog
                .outputs
                .iter()
                .find(|device| device.is_default)
                .map(|device| device.id.clone())
                .or_else(|| catalog.outputs.first().map(|device| device.id.clone()))
        });

    let output_id = output_id.ok_or_else(|| AudioError::DeviceMissing {
        side: "output",
        name: "system default".to_owned(),
    })?;

    let input_id = settings.input_device.clone().or_else(|| {
        if !layout.has_input() {
            None
        } else if backend == BackendKind::Asio {
            // Default the input to the selected ASIO output driver instead of
            // the global default, which may be a different ASIO driver.
            Some(output_id.clone())
        } else {
            catalog
                .inputs
                .iter()
                .find(|device| device.is_default)
                .map(|device| device.id.clone())
        }
    });

    // ASIO can only load one driver at a time. Selecting different input and
    // output drivers cannot work; report it before touching the driver instead
    // of failing later with a confusing "device in use" error.
    if backend == BackendKind::Asio {
        if let Some(input) = &input_id {
            if input.name != output_id.name || input.instance != output_id.instance {
                return Err(AudioError::InvalidSettings(format!(
                    "ASIO can only load one driver at a time, but the input uses \"{}\" and the \
                     output uses \"{}\". Select the same ASIO device for both.",
                    input.label(),
                    output_id.label()
                )));
            }
        }
    }

    let output_device = find_device(&host, &output_id, Direction::Output)?;
    let strict_buffer = backend == BackendKind::Asio;
    let output_config = choose_config(
        &output_device,
        Direction::Output,
        settings.output_l.max(settings.output_r),
        sample_rate,
        buffer_size,
        &output_id.label(),
        strict_buffer,
    )?;

    let mut input = None;
    let mut input_buffer = output_config.buffer_size;
    if layout.has_input() {
        let input_id = input_id.ok_or_else(|| AudioError::DeviceMissing {
            side: "input",
            name: "system default".to_owned(),
        })?;
        let device = find_device(&host, &input_id, Direction::Input)?;
        let config = choose_config(
            &device,
            Direction::Input,
            settings.input_l.max(settings.input_r),
            sample_rate,
            output_config.buffer_size,
            &input_id.label(),
            strict_buffer,
        )?;
        input_buffer = config.buffer_size;
        input = Some(DevicePlan {
            device,
            id: input_id,
            config: config.config,
            format: config.format,
        });
    }
    let plan_buffer_size = output_config.buffer_size.max(input_buffer);

    Ok(Plan {
        input,
        output: DevicePlan {
            device: output_device,
            id: output_id,
            config: output_config.config,
            format: output_config.format,
        },
        backend,
        sample_rate,
        buffer_size: plan_buffer_size,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Input,
    Output,
}

fn cpal_host(backend: BackendKind) -> Result<cpal::Host, AudioError> {
    #[cfg(all(target_os = "windows", feature = "asio"))]
    if backend == BackendKind::Asio {
        return cpal::host_from_id(cpal::HostId::Asio)
            .map_err(|error| AudioError::HostUnavailable(error.to_string()));
    }
    let _ = backend;
    Ok(cpal::default_host())
}

fn find_device(
    host: &cpal::Host,
    id: &DeviceId,
    direction: Direction,
) -> Result<Device, AudioError> {
    let mut devices: Vec<Device> = match direction {
        Direction::Input => host
            .input_devices()
            .map_err(AudioError::Enumerate)?
            .collect(),
        Direction::Output => host
            .output_devices()
            .map_err(AudioError::Enumerate)?
            .collect(),
    };
    let mut instance = 0u32;
    for device in devices.drain(..) {
        let Ok(description) = device.description() else {
            continue;
        };
        if description.name() != id.name {
            continue;
        }
        if instance == id.instance {
            return Ok(device);
        }
        instance += 1;
    }
    Err(AudioError::DeviceMissing {
        side: match direction {
            Direction::Input => "input",
            Direction::Output => "output",
        },
        name: id.label(),
    })
}

struct ChosenConfig {
    config: StreamConfig,
    format: SampleFormat,
    /// Period size actually requested from the backend. WASAPI shared mode
    /// exposes the system period as the only supported size, so this can differ
    /// from the size in `audio.toml`.
    buffer_size: u32,
}

fn choose_config(
    device: &Device,
    direction: Direction,
    requested_channels: u32,
    sample_rate: u32,
    buffer_size: u32,
    device_label: &str,
    strict_buffer: bool,
) -> Result<ChosenConfig, AudioError> {
    let configs: Vec<SupportedStreamConfigRange> = match direction {
        Direction::Input => device
            .supported_input_configs()
            .map_err(AudioError::DeviceConfig)?
            .collect(),
        Direction::Output => device
            .supported_output_configs()
            .map_err(AudioError::DeviceConfig)?
            .collect(),
    };

    let mut candidates: Vec<(u16, SampleFormat, u32)> = Vec::new();
    let mut buffer_ranges: Vec<(u32, u32)> = Vec::new();
    for config in configs {
        let channels = config.channels();
        if channels < requested_channels as u16 {
            continue;
        }
        if sample_rate < config.min_sample_rate() || sample_rate > config.max_sample_rate() {
            continue;
        }
        let offered_buffer = match config.buffer_size() {
            SupportedBufferSize::Range { min, max } => {
                buffer_ranges.push((*min, *max));
                if buffer_size < *min || buffer_size > *max {
                    if strict_buffer {
                        // ASIO: a period size the driver did not report must be a
                        // visible error, not a silent substitution.
                        continue;
                    }
                    // WASAPI shared mode / CoreAudio can only run at the period
                    // the platform chose. Clamp to it and report the actual
                    // size in the UI.
                    buffer_size.clamp(*min, *max)
                } else {
                    buffer_size
                }
            }
            _ => buffer_size,
        };
        candidates.push((channels, config.sample_format(), offered_buffer));
    }

    if candidates.is_empty() {
        let mut supported_rates = Vec::new();
        let mut supported_channels = Vec::new();
        for config in configs_ref(device, direction) {
            supported_channels.push(config.channels());
            supported_rates.push(config.min_sample_rate());
            supported_rates.push(config.max_sample_rate());
        }
        supported_rates.sort_unstable();
        supported_rates.dedup();
        supported_channels.sort_unstable();
        supported_channels.dedup();
        buffer_ranges.sort_unstable();
        buffer_ranges.dedup();
        return Err(AudioError::InvalidSettings(format!(
            "{device_label}: no configuration supports {sample_rate} Hz, {requested_channels} \
             channel(s) and a {buffer_size} frame buffer (offered rates: {:?}, channels: {:?}, \
             buffer ranges: {:?})",
            supported_rates, supported_channels, buffer_ranges
        )));
    }

    // Prefer exact channel count and f32; otherwise take the fewest channels and
    // the first format CPAL offers.
    candidates.sort_by_key(|(channels, format, _)| {
        (
            (*channels as u32).abs_diff(requested_channels),
            format_rank(*format),
        )
    });
    let (device_channels, format, actual_buffer) = candidates[0];
    let config = StreamConfig {
        channels: device_channels,
        sample_rate,
        buffer_size: BufferSize::Fixed(actual_buffer),
    };

    Ok(ChosenConfig {
        config,
        format,
        buffer_size: actual_buffer,
    })
}

fn configs_ref(device: &Device, direction: Direction) -> Vec<SupportedStreamConfigRange> {
    match direction {
        Direction::Input => device
            .supported_input_configs()
            .map(|configs| configs.collect())
            .unwrap_or_default(),
        Direction::Output => device
            .supported_output_configs()
            .map(|configs| configs.collect())
            .unwrap_or_default(),
    }
}

fn format_rank(format: SampleFormat) -> u8 {
    match format {
        SampleFormat::F32 => 0,
        SampleFormat::F64 => 1,
        SampleFormat::I16 => 2,
        SampleFormat::I32 => 3,
        SampleFormat::I8 => 4,
        SampleFormat::U8 => 5,
        SampleFormat::U16 => 6,
        SampleFormat::U32 => 7,
        SampleFormat::I64 => 8,
        SampleFormat::U64 => 9,
        _ => 10,
    }
}

/// Classify a CPAL stream error. Xruns are counted and the stream keeps
/// running (every backend reports them through the same error callback);
/// losing the device or a configuration error is fatal for the stream and is
/// surfaced to the control thread.
fn handle_stream_error(stats: &StreamStats, side: &'static str, error: cpal::Error) {
    match error.kind() {
        cpal::ErrorKind::Xrun => {
            stats
                .xruns
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        cpal::ErrorKind::RealtimeDenied => {
            // Not fatal: audio still runs without realtime priority.
            log::warn!("{side} stream was not promoted to realtime priority: {error}");
        }
        _ => stats.push_error(format!("{side} stream error: {error}")),
    }
}

fn build_input_stream(
    device: &Device,
    config: StreamConfig,
    format: SampleFormat,
    producer: Producer<f32>,
    stats: Arc<StreamStats>,
    plugin_channels: usize,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
) -> Result<Stream, AudioError> {
    let error_callback = {
        let stats = stats.clone();
        move |error: cpal::Error| handle_stream_error(&stats, "input", error)
    };
    let device_channels = config.channels as usize;

    macro_rules! build {
        ($($format:pat, $ty:ty),* $(,)?) => {
            match format {
                $(
                    $format => {
                        let mut producer = producer;
                        let error_callback = error_callback;
                        let stats = stats.clone();
                        device
                            .build_input_stream::<$ty, _, _>(
                                config,
                                move |data: &[$ty], _info: &cpal::InputCallbackInfo| {
                                    if shutdown.load(std::sync::atomic::Ordering::Relaxed) {
                                        return;
                                    }
                                    for frame in data.chunks_exact(device_channels) {
                                        for sample in frame.iter().take(plugin_channels) {
                                            if producer.push(Sample::to_sample::<f32>(*sample)).is_err() {
                                                stats.input_overruns.fetch_add(
                                                    1,
                                                    std::sync::atomic::Ordering::Relaxed,
                                                );
                                                return;
                                            }
                                        }
                                    }
                                },
                                error_callback,
                                None,
                            )
                            .map_err(|source| AudioError::BuildStream { side: "input", source })
                    }
                )*
                _ => Err(AudioError::InvalidSettings(
                    "the device offered an unsupported sample format".to_owned(),
                )),
            }
        };
    }

    build!(
        SampleFormat::I8,
        i8,
        SampleFormat::I16,
        i16,
        SampleFormat::I24,
        cpal::I24,
        SampleFormat::I32,
        i32,
        SampleFormat::I64,
        i64,
        SampleFormat::U8,
        u8,
        SampleFormat::U16,
        u16,
        SampleFormat::U32,
        u32,
        SampleFormat::U64,
        u64,
        SampleFormat::F32,
        f32,
        SampleFormat::F64,
        f64,
    )
}

fn build_output_stream<P: Plugin>(
    device: &Device,
    config: StreamConfig,
    format: SampleFormat,
    renderer: Arc<parking_lot::Mutex<Renderer<P>>>,
    stats: Arc<StreamStats>,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
) -> Result<Stream, AudioError> {
    let error_callback = {
        let stats = stats.clone();
        move |error: cpal::Error| handle_stream_error(&stats, "output", error)
    };
    let device_channels = config.channels as usize;

    macro_rules! build {
        ($($format:pat, $ty:ty),* $(,)?) => {
            match format {
                $(
                    $format => {
                        let error_callback = error_callback;
                        device
                            .build_output_stream::<$ty, _, _>(
                                config,
                                move |data: &mut [$ty], _info: &cpal::OutputCallbackInfo| {
                                    if shutdown.load(std::sync::atomic::Ordering::Relaxed) {
                                        data.fill(<$ty as Sample>::from_sample(0.0));
                                        return;
                                    }
                                    let frames = data.len() / device_channels;
                                    let mut renderer = renderer.lock();
                                    let rendered = renderer.render(frames);
                                    let output = renderer.output();
                                    let output_channels = renderer.main_output_channels();
                                    // The backend may deliver a block larger
                                    // than the renderer's maximum; leave the
                                    // remainder silent instead of indexing out
                                    // of bounds.
                                    data.fill(<$ty as Sample>::from_sample(0.0));
                                    for (frame_index, frame) in data
                                        .chunks_mut(device_channels)
                                        .enumerate()
                                        .take(rendered)
                                    {
                                        for (channel, device_sample) in
                                            frame.iter_mut().enumerate()
                                        {
                                            let value = if channel < output_channels {
                                                output
                                                    [frame_index * output_channels + channel]
                                            } else if output_channels == 1 {
                                                // Mono plugin on a stereo device: duplicate.
                                                output[frame_index]
                                            } else {
                                                0.0
                                            };
                                            *device_sample =
                                                <$ty as Sample>::from_sample(value);
                                        }
                                    }
                                },
                                error_callback,
                                None,
                            )
                            .map_err(|source| {
                                AudioError::BuildStream { side: "output", source }
                            })
                    }
                )*
                _ => Err(AudioError::InvalidSettings(
                    "the device offered an unsupported sample format".to_owned(),
                )),
            }
        };
    }

    build!(
        SampleFormat::I8,
        i8,
        SampleFormat::I16,
        i16,
        SampleFormat::I24,
        cpal::I24,
        SampleFormat::I32,
        i32,
        SampleFormat::I64,
        i64,
        SampleFormat::U8,
        u8,
        SampleFormat::U16,
        u16,
        SampleFormat::U32,
        u32,
        SampleFormat::U64,
        u64,
        SampleFormat::F32,
        f32,
        SampleFormat::F64,
        f64,
    )
}
