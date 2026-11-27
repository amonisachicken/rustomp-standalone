// SPDX-License-Identifier: GPL-3.0-or-later

//! `InitContext`, `ProcessContext` and `GuiContext` implementations passed to the
//! plugin and its editor.

use std::sync::Arc;

use nih_plug::prelude::{
    GuiContext, InitContext, ParamPtr, Plugin, PluginApi, PluginNoteEvent, PluginState,
    ProcessContext, Transport,
};

use super::Host;

/// Context passed to `Plugin::initialize()` and `Plugin::reset()`.
pub(crate) struct HostInitContext<'a, P: Plugin> {
    pub host: &'a Arc<Host<P>>,
}

impl<P: Plugin> InitContext<P> for HostInitContext<'_, P> {
    fn plugin_api(&self) -> PluginApi {
        PluginApi::Standalone
    }

    fn execute(&self, task: P::BackgroundTask) {
        // `execute()` is documented to run the task on this thread before
        // initialize returns, so it is safe to invoke it synchronously here.
        (self.host.task_executor.lock())(task);
    }

    fn set_latency_samples(&self, samples: u32) {
        self.host
            .latency_samples
            .store(samples, std::sync::atomic::Ordering::Relaxed);
    }

    fn set_current_voice_capacity(&self, _capacity: u32) {
        // Only meaningful for CLAP polyphonic modulation; a standalone host has no
        // modulation sources.
    }
}

/// Context passed to `Plugin::process()`.
pub(crate) struct HostProcessContext<'a, P: Plugin> {
    pub host: &'a Arc<Host<P>>,
    pub transport: &'a Transport,
    pub output_events: &'a mut Vec<PluginNoteEvent<P>>,
    input_events_idx: usize,
}

impl<'a, P: Plugin> HostProcessContext<'a, P> {
    pub fn new(
        host: &'a Arc<Host<P>>,
        transport: &'a Transport,
        output_events: &'a mut Vec<PluginNoteEvent<P>>,
    ) -> Self {
        Self {
            host,
            transport,
            output_events,
            input_events_idx: 0,
        }
    }
}

impl<P: Plugin> ProcessContext<P> for HostProcessContext<'_, P> {
    fn plugin_api(&self) -> PluginApi {
        PluginApi::Standalone
    }

    fn execute_background(&self, task: P::BackgroundTask) {
        self.host.push_background_task(task);
    }

    fn execute_gui(&self, task: P::BackgroundTask) {
        self.host.push_gui_task(task);
    }

    fn transport(&self) -> &Transport {
        self.transport
    }

    fn next_event(&mut self) -> Option<PluginNoteEvent<P>> {
        // Standalone audio has no MIDI input. A future version can feed a MIDI
        // device into this iterator without changing the plugin contract.
        self.input_events_idx += 1;
        None
    }

    fn send_event(&mut self, event: PluginNoteEvent<P>) {
        // Keep the no-allocation promise: the processor preallocates capacity.
        if self.output_events.len() < self.output_events.capacity() {
            self.output_events.push(event);
        }
    }

    fn set_latency_samples(&self, samples: u32) {
        self.host
            .latency_samples
            .store(samples, std::sync::atomic::Ordering::Relaxed);
    }

    fn set_current_voice_capacity(&self, _capacity: u32) {}
}

/// Context passed to `Editor::spawn()`.
///
/// Parameter edits from the plugin GUI are queued and applied by the audio
/// thread at the start of the next block (or by the control thread when no
/// stream is running). The host rejects editor resizing: plugin editors are
/// expected to have a fixed size (FR-73), and the parent window is sized around
/// the editor before it is spawned.
pub(crate) struct HostGuiContext<P: Plugin> {
    pub host: Arc<Host<P>>,
}

impl<P: Plugin> GuiContext for HostGuiContext<P> {
    fn plugin_api(&self) -> PluginApi {
        PluginApi::Standalone
    }

    fn request_resize(&self) -> bool {
        false
    }

    unsafe fn raw_begin_set_parameter(&self, _param: ParamPtr) {
        // No automation recording in a standalone host.
    }

    unsafe fn raw_set_parameter_normalized(&self, param: ParamPtr, normalized: f32) {
        let known = self
            .host
            .param_infos
            .iter()
            .any(|(_, info)| info.ptr == param);
        if !known {
            log::warn!("editor set an unknown parameter pointer; ignoring");
            return;
        }
        self.host.queue_param_change(param, normalized);
    }

    unsafe fn raw_end_set_parameter(&self, _param: ParamPtr) {}

    fn get_state(&self) -> PluginState {
        self.host.plugin_state()
    }

    fn set_state(&self, state: PluginState) {
        let warnings = self.host.apply_plugin_state(&state);
        for warning in warnings {
            log::warn!("{warning}");
        }
    }
}
