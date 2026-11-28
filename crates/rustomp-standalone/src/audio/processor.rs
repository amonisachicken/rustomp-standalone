// SPDX-License-Identifier: GPL-3.0-or-later

//! Realtime render path.
//!
//! One [`Renderer`] owns the plugin buffer storage and is moved into the output
//! stream callback (or the dummy backend thread). It does not allocate:
//! channel storage is allocated when the stream is configured, the nih-plug
//! `Buffer` view keeps its slice vector capacity across blocks, parameter
//! changes arrive through a lock-free queue and transport state is a plain
//! struct.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use crossbeam_queue::ArrayQueue;
use nih_plug::prelude::{
    AuxiliaryBuffers, Buffer, Plugin, PluginNoteEvent, ProcessStatus, Transport,
};
use rtrb::Consumer;

use crate::host::contexts::HostProcessContext;
use crate::host::Host;

const ERROR_QUEUE_CAPACITY: usize = 8;

/// Counters and diagnostics shared by all streams of one engine.
pub(crate) struct StreamStats {
    pub callbacks: AtomicU64,
    pub xruns: AtomicU64,
    pub input_overruns: AtomicU64,
    /// Peak output level since the last UI read, as f32 bits.
    pub peak_bits: AtomicU32,
    /// Backend/stream errors, drained by the control thread.
    errors: ArrayQueue<String>,
}

impl StreamStats {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            callbacks: AtomicU64::new(0),
            xruns: AtomicU64::new(0),
            input_overruns: AtomicU64::new(0),
            peak_bits: AtomicU32::new(0),
            errors: ArrayQueue::new(ERROR_QUEUE_CAPACITY),
        })
    }

    pub fn push_error(&self, message: impl Into<String>) {
        // Error path only: the string was already allocated by the caller.
        let _ = self.errors.push(message.into());
    }

    pub fn take_error(&self) -> Option<String> {
        self.errors.pop()
    }

    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak_bits.load(Ordering::Relaxed))
    }

    pub fn update_peak(&self, value: f32) {
        let mut current = self.peak_bits.load(Ordering::Relaxed);
        loop {
            let current_value = f32::from_bits(current);
            if value <= current_value {
                return;
            }
            match self.peak_bits.compare_exchange(
                current,
                value.to_bits(),
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return,
                Err(actual) => current = actual,
            }
        }
    }
}

/// Preallocated storage for one block.
///
/// The `Buffer` is `'static` because its slices point into `main`, which is
/// heap-allocated and never moved after construction. Slices are installed
/// before `process()` and cleared immediately afterwards, so the buffer and the
/// safe `main` access never alias.
struct BlockBuffers {
    /// `main_output_channels` channel buffers.
    main: Vec<Vec<f32>>,
    main_ptrs: Vec<*mut f32>,
    buffer: Buffer<'static>,
    max_block: usize,
}

// SAFETY: the raw pointers point into `main`, which this struct owns and never
// moves its heap allocations. Sending the buffers to another thread only moves
// the pointers together with their backing storage.
unsafe impl Send for BlockBuffers {}

impl BlockBuffers {
    fn new(out_channels: usize, max_block: usize) -> Self {
        let mut main: Vec<Vec<f32>> = (0..out_channels).map(|_| vec![0.0; max_block]).collect();
        let main_ptrs: Vec<*mut f32> = main
            .iter_mut()
            .map(|channel| channel.as_mut_ptr())
            .collect();

        let mut buffer = Buffer::default();
        // Reserve the buffer's slice vector exactly once, on the control thread.
        unsafe {
            buffer.set_slices(max_block, |slices| {
                for &ptr in &main_ptrs {
                    slices.push(std::slice::from_raw_parts_mut(ptr, max_block));
                }
            });
        }
        unsafe {
            buffer.set_slices(0, |slices| slices.clear());
        }

        Self {
            main,
            main_ptrs,
            buffer,
            max_block,
        }
    }
}

/// The realtime renderer. Lives in the output callback closure.
pub(crate) struct Renderer<P: Plugin> {
    host: Arc<Host<P>>,
    /// Channels the plugin layout expects/produces.
    main_input_channels: usize,
    main_output_channels: usize,
    /// Channels actually opened on the input/output CPAL devices. These may
    /// differ from the plugin layout; the renderer maps between them.
    device_input_channels: usize,
    device_output_channels: usize,
    /// Zero-based hardware channel selections from `AudioSettings`.
    input_l: usize,
    input_r: usize,
    output_l: usize,
    output_r: usize,
    buffers: BlockBuffers,
    input: Option<Consumer<f32>>,
    input_interleaved: Vec<f32>,
    output_interleaved: Vec<f32>,
    output_events: Vec<PluginNoteEvent<P>>,
    transport: Transport,
    stats: Arc<StreamStats>,
}

impl<P: Plugin> Renderer<P> {
    pub fn new(
        host: Arc<Host<P>>,
        layout: nih_plug::prelude::AudioIOLayout,
        device_input_channels: usize,
        device_output_channels: usize,
        input_l: usize,
        input_r: usize,
        output_l: usize,
        output_r: usize,
        sample_rate: f32,
        max_block: usize,
        input: Option<Consumer<f32>>,
        stats: Arc<StreamStats>,
    ) -> Self {
        let main_input_channels = layout
            .main_input_channels
            .map(|channels| channels.get() as usize)
            .unwrap_or(0);
        let main_output_channels = layout
            .main_output_channels
            .map(|channels| channels.get() as usize)
            .unwrap_or(0);
        let mut transport = Transport::new(sample_rate);
        transport.playing = true;
        transport.sample_rate = sample_rate;
        transport.tempo = Some(120.0);
        transport.time_sig_numerator = Some(4);
        transport.time_sig_denominator = Some(4);

        Self {
            host,
            main_input_channels,
            main_output_channels,
            device_input_channels,
            device_output_channels,
            input_l,
            input_r,
            output_l,
            output_r,
            buffers: BlockBuffers::new(main_output_channels, max_block),
            input,
            input_interleaved: vec![0.0; max_block * device_input_channels.max(1)],
            output_interleaved: vec![0.0; max_block * device_output_channels.max(1)],
            output_events: Vec::with_capacity(128),
            transport,
            stats,
        }
    }

    /// Process one block. Input is pulled from the lock-free ring; output is
    /// written to [`Self::output`] (interleaved f32). Returns the number of
    /// frames actually rendered, which can be smaller than `frames` when the
    /// backend delivers a block larger than the preallocated maximum.
    pub fn render(&mut self, frames: usize) -> usize {
        let frames = frames.min(self.buffers.max_block);
        if frames == 0 {
            return 0;
        }

        // 1. Pull device input from the lock-free ring. Missing samples become
        //    silence and count as an underrun (input/output clock mismatch).
        if let Some(input) = self.input.as_mut() {
            let needed = frames * self.device_input_channels;
            let mut written = 0;
            while written < needed {
                match input.pop() {
                    Ok(sample) => {
                        self.input_interleaved[written] = sample;
                        written += 1;
                    }
                    Err(_) => break,
                }
            }
            if written < needed {
                self.input_interleaved[written..needed].fill(0.0);
                self.stats.xruns.fetch_add(1, Ordering::Relaxed);
            }
        } else {
            let needed = frames * self.device_input_channels;
            self.input_interleaved[..needed].fill(0.0);
        }

        self.render_prepared(frames);
        frames
    }

    fn render_prepared(&mut self, frames: usize) {
        // 2. Apply GUI parameter changes at a block boundary.
        self.host.apply_pending_parameters();

        // 3. Map the selected hardware input channels to the plugin's stereo
        //    L/R inputs. The plugin is always a 2-in/2-out layout.
        let device_in = self.device_input_channels;
        let selected_input = [self.input_l, self.input_r];
        for channel in 0..self.main_output_channels {
            let destination = &mut self.buffers.main[channel][..frames];
            if channel < 2 && channel < self.main_input_channels && device_in > 0 {
                let source_channel = selected_input[channel].min(device_in - 1);
                for (frame, sample) in destination.iter_mut().enumerate() {
                    *sample = self.input_interleaved[frame * device_in + source_channel];
                }
            } else {
                destination.fill(0.0);
            }
        }

        // 4. Install the nih-plug buffer view without allocating.
        {
            let buffers = &mut self.buffers;
            unsafe {
                buffers.buffer.set_slices(frames, |slices| {
                    // `set_slices()` leaves the existing slice vector in place;
                    // it must be repopulated with the current block length. The
                    // vector's capacity was reserved in `BlockBuffers::new`.
                    slices.clear();
                    for &ptr in &buffers.main_ptrs {
                        slices.push(std::slice::from_raw_parts_mut(ptr, frames));
                    }
                });
            }
        }

        // Auxiliary ports are rejected by `layout_choices`, so an empty set is
        // always correct here.
        let mut no_aux_inputs: [Buffer<'_>; 0] = [];
        let mut no_aux_outputs: [Buffer<'_>; 0] = [];
        let mut aux = AuxiliaryBuffers {
            inputs: &mut no_aux_inputs,
            outputs: &mut no_aux_outputs,
        };

        // 5. Process. A panic inside the plugin is contained here: the app keeps
        //    running, the control thread stops the stream and the UI shows a
        //    banner (FR-26/FR-36).
        self.output_events.clear();
        let mut context =
            HostProcessContext::new(&self.host, &self.transport, &mut self.output_events);
        let status = {
            let buffers = &mut self.buffers;
            let result = catch_unwind(AssertUnwindSafe(|| {
                let mut plugin = self.host.plugin.lock();
                plugin.process(&mut buffers.buffer, &mut aux, &mut context)
            }));
            match result {
                Ok(status) => status,
                Err(panic) => {
                    let message = panic
                        .downcast_ref::<&str>()
                        .map(|text| (*text).to_owned())
                        .or_else(|| panic.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "plugin panicked in process()".to_owned());
                    self.host
                        .mark_process_failed(format!("plugin panicked: {message}"));
                    self.stats.push_error("plugin panicked in process()");
                    ProcessStatus::Error("plugin panicked")
                }
            }
        };

        // Release the buffer slices before touching `main` safely again.
        unsafe {
            self.buffers.buffer.set_slices(0, |slices| slices.clear());
        }

        if let ProcessStatus::Error(message) = &status {
            self.host
                .mark_process_failed(format!("plugin returned a processing error: {message}"));
            self.stats
                .push_error(format!("plugin process error: {message}"));
            for channel in &mut self.buffers.main {
                channel[..frames].fill(0.0);
            }
        }

        // 6. Map the plugin's stereo L/R to the selected hardware output
        //    channels. Selecting the same output for both channels downmixes
        //    with 0.5 * (L + R); unused hardware outputs stay silent.
        let device_out = self.device_output_channels;
        let mut peak = 0.0f32;
        for frame in 0..frames {
            let base = frame * device_out;
            for channel in 0..device_out {
                self.output_interleaved[base + channel] = 0.0;
            }
            if device_out == 0 {
                continue;
            }
            let left = self.buffers.main[0][frame];
            let right = self.buffers.main.get(1).map(|ch| ch[frame]).unwrap_or(left);
            let out_l = self.output_l.min(device_out - 1);
            let out_r = self.output_r.min(device_out - 1);
            if out_l == out_r {
                let mixed = 0.5 * (left + right);
                self.output_interleaved[base + out_l] = mixed;
            } else {
                self.output_interleaved[base + out_l] = left;
                self.output_interleaved[base + out_r] = right;
            }
            for channel in 0..device_out {
                let sample = self.output_interleaved[base + channel];
                let absolute = sample.abs();
                if absolute > peak {
                    peak = absolute;
                }
            }
        }
        if peak > 0.0 {
            self.stats.update_peak(peak);
        }
        self.stats.callbacks.fetch_add(1, Ordering::Relaxed);
    }

    pub fn output(&self) -> &[f32] {
        &self.output_interleaved
    }

    /// Number of channels in `output()`; this is the device output count after
    /// channel mapping.
    pub fn main_output_channels(&self) -> usize {
        self.device_output_channels
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::test_plugin::TestPlugin;
    use crate::host::TaskQueues;
    use nih_plug::prelude::AudioIOLayout;
    use rtrb::RingBuffer;
    use std::num::NonZeroU32;

    #[test]
    fn peak_only_moves_up() {
        let stats = StreamStats::new();
        stats.update_peak(0.25);
        stats.update_peak(0.5);
        stats.update_peak(0.1);
        assert_eq!(stats.peak(), 0.5);
    }

    #[test]
    fn renderer_calls_plugin_process_and_maps_channels() {
        let params = Arc::new(crate::host::test_plugin::TestParams::default());
        let plugin = TestPlugin {
            params: params.clone(),
            process_calls: Arc::new(AtomicU64::new(0)),
        };
        let host = Host::new(plugin, params, Box::new(|_| {}), TaskQueues::new());
        let stats = StreamStats::new();
        let (mut producer, consumer) = RingBuffer::<f32>::new(1024);
        let layout = AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        };
        let mut renderer = Renderer::new(
            host,
            layout,
            2,
            2,
            0,
            1,
            0,
            1,
            48_000.0,
            64,
            Some(consumer),
            stats,
        );
        for _ in 0..64 * 2 {
            producer.push(1.0).unwrap();
        }
        renderer.render(64);
        // TestPlugin applies its default 0.5 gain; the renderer must expose the
        // plugin output rather than the input dry signal.
        assert!((renderer.output()[0] - 0.5).abs() < 1e-6);
        assert!((renderer.output()[1] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn renderer_maps_stereo_plugin_to_mono_device() {
        let params = Arc::new(crate::host::test_plugin::TestParams::default());
        let plugin = TestPlugin {
            params: params.clone(),
            process_calls: Arc::new(AtomicU64::new(0)),
        };
        let host = Host::new(plugin, params, Box::new(|_| {}), TaskQueues::new());
        let stats = StreamStats::new();
        let (mut producer, consumer) = RingBuffer::<f32>::new(1024);
        let layout = AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        };
        let mut renderer = Renderer::new(
            host,
            layout,
            2,
            1,
            0,
            1,
            0,
            0,
            48_000.0,
            64,
            Some(consumer),
            stats,
        );
        for _ in 0..64 {
            producer.push(1.0).unwrap(); // L
            producer.push(0.0).unwrap(); // R
        }
        renderer.render(64);
        // Stereo plugin output L=0.5, R=0.0; mono device gets the average.
        assert!((renderer.output()[0] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn renderer_maps_selected_hardware_channels() {
        let params = Arc::new(crate::host::test_plugin::TestParams::default());
        let plugin = TestPlugin {
            params: params.clone(),
            process_calls: Arc::new(AtomicU64::new(0)),
        };
        let host = Host::new(plugin, params, Box::new(|_| {}), TaskQueues::new());
        let stats = StreamStats::new();
        let (mut producer, consumer) = RingBuffer::<f32>::new(1024);
        let layout = AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        };
        // Device channels 1..4; plugin L/R comes from inputs 3/4; outputs go
        // to device channels 2/4.
        let mut renderer = Renderer::new(
            host,
            layout,
            4,
            4,
            2,
            3,
            1,
            3,
            48_000.0,
            64,
            Some(consumer),
            stats,
        );
        for _ in 0..64 {
            producer.push(0.0).unwrap(); // 1
            producer.push(0.0).unwrap(); // 2
            producer.push(1.0).unwrap(); // 3 -> L
            producer.push(0.0).unwrap(); // 4 -> R
        }
        renderer.render(64);
        let out = renderer.output();
        assert!((out[0] - 0.0).abs() < 1e-6);
        assert!((out[1] - 0.5).abs() < 1e-6); // L at output 2
        assert!((out[2] - 0.0).abs() < 1e-6);
        assert!((out[3] - 0.0).abs() < 1e-6); // R at output 4 (input was 0)
    }

    #[test]
    fn same_output_channel_downmixes_lr() {
        let params = Arc::new(crate::host::test_plugin::TestParams::default());
        let plugin = TestPlugin {
            params: params.clone(),
            process_calls: Arc::new(AtomicU64::new(0)),
        };
        let host = Host::new(plugin, params, Box::new(|_| {}), TaskQueues::new());
        let stats = StreamStats::new();
        let (mut producer, consumer) = RingBuffer::<f32>::new(1024);
        let layout = AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        };
        let mut renderer = Renderer::new(
            host,
            layout,
            2,
            2,
            0,
            1,
            1,
            1,
            48_000.0,
            64,
            Some(consumer),
            stats,
        );
        for _ in 0..64 {
            producer.push(1.0).unwrap();
            producer.push(0.0).unwrap();
        }
        renderer.render(64);
        // Plugin output L=0.5, R=0; both mapped to output 2 -> 0.25.
        let out = renderer.output();
        assert!((out[0] - 0.0).abs() < 1e-6);
        assert!((out[1] - 0.25).abs() < 1e-6);
    }
}
