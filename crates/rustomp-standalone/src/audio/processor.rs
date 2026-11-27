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
    main_input_channels: usize,
    main_output_channels: usize,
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
            buffers: BlockBuffers::new(main_output_channels, max_block),
            input,
            input_interleaved: vec![0.0; max_block * main_input_channels.max(1)],
            output_interleaved: vec![0.0; max_block * main_output_channels.max(1)],
            output_events: Vec::with_capacity(128),
            transport,
            stats,
        }
    }

    /// Process one block with input already supplied as interleaved f32 (used
    /// by backends that hand us the input samples directly, e.g. JACK).
    #[cfg_attr(not(feature = "jack"), allow(dead_code))]
    pub fn render_with_input(&mut self, frames: usize, input: &[f32]) {
        let frames = frames.min(self.buffers.max_block);
        if frames == 0 {
            return;
        }
        let needed = frames * self.main_input_channels;
        let available = input.len().min(needed);
        self.input_interleaved[..available].copy_from_slice(&input[..available]);
        if available < needed {
            self.input_interleaved[available..needed].fill(0.0);
            self.stats.xruns.fetch_add(1, Ordering::Relaxed);
        }
        self.render_prepared(frames);
    }

    /// Process one block. Input is pulled from the lock-free ring; output is
    /// written to [`Self::output`] (interleaved f32).
    pub fn render(&mut self, frames: usize) {
        let frames = frames.min(self.buffers.max_block);
        if frames == 0 {
            return;
        }

        // 1. Pull device input from the lock-free ring. Missing samples become
        //    silence and count as an underrun (input/output clock mismatch).
        if let Some(input) = self.input.as_mut() {
            let needed = frames * self.main_input_channels;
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
            let needed = frames * self.main_input_channels;
            self.input_interleaved[..needed].fill(0.0);
        }

        self.render_prepared(frames);
    }

    fn render_prepared(&mut self, frames: usize) {
        // 2. Apply GUI parameter changes at a block boundary.
        self.host.apply_pending_parameters();

        // 3. Deinterleave into the plugin buffer; zero channels the plugin
        //    should produce itself.
        for channel in 0..self.main_output_channels {
            let destination = &mut self.buffers.main[channel][..frames];
            if channel < self.main_input_channels {
                for (frame, sample) in destination.iter_mut().enumerate() {
                    *sample = self.input_interleaved[frame * self.main_input_channels + channel];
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
                    for (channel, slice) in slices.iter_mut().enumerate() {
                        *slice = std::slice::from_raw_parts_mut(buffers.main_ptrs[channel], frames);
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

        // 6. Interleave the result and update meters.
        let mut peak = 0.0f32;
        for frame in 0..frames {
            for channel in 0..self.main_output_channels {
                let sample = self.buffers.main[channel][frame];
                self.output_interleaved[frame * self.main_output_channels + channel] = sample;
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

    pub fn main_output_channels(&self) -> usize {
        self.main_output_channels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_only_moves_up() {
        let stats = StreamStats::new();
        stats.update_peak(0.25);
        stats.update_peak(0.5);
        stats.update_peak(0.1);
        assert_eq!(stats.peak(), 0.5);
    }
}
