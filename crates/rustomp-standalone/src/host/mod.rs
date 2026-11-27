// SPDX-License-Identifier: GPL-3.0-or-later

//! The nih-plug host: plugin instance, parameter bridge, task queues and the
//! context implementations the plugin sees.
//!
//! Threading model:
//! * the plugin instance lives behind a `Mutex` and is locked by the audio
//!   callback only for the duration of `process()`;
//! * GUI parameter changes go through a lock-free `ArrayQueue` and are applied
//!   at the start of the next process block (or by the control thread when no
//!   stream is running);
//! * plugin background tasks are executed on a dedicated worker thread; GUI
//!   tasks are drained by the iced shell on the GUI thread;
//! * no file or device IO happens on the audio thread.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use crossbeam_queue::ArrayQueue;
use nih_plug::prelude::{AsyncExecutor, ParamPtr, Params, Plugin, PluginState, TaskExecutor};
use parking_lot::Mutex;

pub(crate) mod contexts;
pub(crate) mod params;
#[cfg(test)]
pub(crate) mod test_plugin;

use params::{collect_param_infos, ParamInfo};

const PARAM_QUEUE_CAPACITY: usize = 8192;
const GUI_TASK_CAPACITY: usize = 1024;
const BACKGROUND_TASK_CAPACITY: usize = 256;

/// Task queues shared between the plugin contexts and the host threads.
pub(crate) struct TaskQueues<P: Plugin> {
    gui: Arc<ArrayQueue<P::BackgroundTask>>,
    background: Arc<ArrayQueue<P::BackgroundTask>>,
}

impl<P: Plugin> TaskQueues<P> {
    pub fn new() -> Self {
        Self {
            gui: Arc::new(ArrayQueue::new(GUI_TASK_CAPACITY)),
            background: Arc::new(ArrayQueue::new(BACKGROUND_TASK_CAPACITY)),
        }
    }

    /// An `AsyncExecutor` for `Plugin::editor()` that defers tasks to the host
    /// queues instead of running them inline.
    pub fn async_executor(&self) -> AsyncExecutor<P> {
        let background = self.background.clone();
        let gui = self.gui.clone();
        AsyncExecutor::new(
            Arc::new(move |task| {
                if background.push(task).is_err() {
                    log::warn!("background task queue full; dropping plugin task");
                }
            }),
            Arc::new(move |task| {
                if gui.push(task).is_err() {
                    log::warn!("GUI task queue full; dropping plugin task");
                }
            }),
        )
    }
}

/// Shared host state. One instance per running standalone app.
pub(crate) struct Host<P: Plugin> {
    /// The plugin instance. Locked by `process()` and by initialize/deactivate
    /// on the control thread.
    pub plugin: Mutex<P>,
    /// The plugin's parameters. Kept alive for as long as the host exists; the
    /// `ParamPtr`s in `param_infos` point into this object.
    pub params: Arc<dyn Params>,
    /// Stable (id, pointer, kind) list captured once at startup.
    pub param_infos: Vec<(String, ParamInfo)>,
    /// GUI -> audio parameter changes.
    param_changes: Arc<ArrayQueue<(ParamPtr, f32)>>,
    /// Plugin background/GUI tasks.
    pub queues: TaskQueues<P>,
    /// The plugin's task executor. Guarded because `TaskExecutor` is a boxed
    /// `Fn` and is invoked from more than one thread.
    pub task_executor: Arc<Mutex<TaskExecutor<P>>>,
    /// Current reported plugin latency in samples.
    pub latency_samples: AtomicU32,
    /// Current audio sample rate, used to update parameter smoothers.
    pub sample_rate: atomic_float::AtomicF32,
    pub dropped_param_changes: AtomicU64,
    /// Set when the plugin returned `ProcessStatus::Error` or panicked.
    pub process_error: Mutex<Option<String>>,
    pub process_failed: AtomicBool,
}

impl<P: Plugin> Host<P> {
    pub fn new(
        plugin: P,
        params: Arc<dyn Params>,
        task_executor: TaskExecutor<P>,
        queues: TaskQueues<P>,
    ) -> Arc<Self> {
        let param_infos = collect_param_infos(params.as_ref());
        Arc::new(Self {
            plugin: Mutex::new(plugin),
            params,
            param_infos,
            param_changes: Arc::new(ArrayQueue::new(PARAM_QUEUE_CAPACITY)),
            queues,
            task_executor: Arc::new(Mutex::new(task_executor)),
            latency_samples: AtomicU32::new(0),
            sample_rate: atomic_float::AtomicF32::new(48_000.0),
            dropped_param_changes: AtomicU64::new(0),
            process_error: Mutex::new(None),
            process_failed: AtomicBool::new(false),
        })
    }

    /// Queue a normalized parameter change from the GUI. Realtime-safe: no
    /// allocation and no blocking.
    pub fn queue_param_change(&self, param: ParamPtr, normalized: f32) {
        let normalized = normalized.clamp(0.0, 1.0);
        if self.param_changes.push((param, normalized)).is_err() {
            self.dropped_param_changes.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Apply all queued parameter changes at the current sample rate. Called at
    /// the start of every process block and by the control thread when no audio
    /// stream is running.
    pub fn apply_pending_parameters(&self) {
        let sample_rate = self.sample_rate.load(Ordering::Relaxed);
        while let Some((param, normalized)) = self.param_changes.pop() {
            unsafe {
                if param.set_normalized_value(normalized) {
                    param.update_smoother(sample_rate, false);
                }
            }
        }
    }

    /// Drain plugin GUI tasks. Must be called on the GUI thread.
    pub fn run_gui_tasks(&self) {
        while let Some(task) = self.queues.gui.pop() {
            (self.task_executor.lock())(task);
        }
    }

    /// Snapshot all parameter values for `state.toml`.
    pub fn snapshot_parameters(&self) -> std::collections::BTreeMap<String, toml::Value> {
        params::snapshot_parameters(&self.param_infos)
    }

    /// Restore values from `state.toml`. Returns user-readable warnings.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn apply_parameter_map(
        &self,
        values: &std::collections::BTreeMap<String, toml::Value>,
    ) -> Vec<String> {
        params::apply_parameter_map(
            &self.param_infos,
            values,
            self.sample_rate.load(Ordering::Relaxed),
        )
    }

    pub fn reset_parameters(&self) {
        params::reset_parameters(&self.param_infos, self.sample_rate.load(Ordering::Relaxed));
    }

    pub fn reset_smoothers(&self, sample_rate: f32) {
        self.sample_rate.store(sample_rate, Ordering::Relaxed);
        params::reset_smoothers(&self.param_infos, sample_rate);
    }

    pub fn set_sample_rate(&self, sample_rate: f32) {
        if (self.sample_rate.load(Ordering::Relaxed) - sample_rate).abs() > f32::EPSILON {
            self.sample_rate.store(sample_rate, Ordering::Relaxed);
        }
    }

    pub fn plugin_state(&self) -> PluginState {
        params::plugin_state(&self.param_infos, self.params.as_ref(), P::VERSION)
    }

    pub fn apply_plugin_state(&self, state: &PluginState) -> Vec<String> {
        params::apply_plugin_state(
            &self.param_infos,
            self.params.as_ref(),
            state,
            self.sample_rate.load(Ordering::Relaxed),
        )
    }

    pub fn background_queue(&self) -> Arc<ArrayQueue<P::BackgroundTask>> {
        self.queues.background.clone()
    }

    pub fn push_background_task(&self, task: P::BackgroundTask) {
        if self.queues.background.push(task).is_err() {
            log::warn!("background task queue full; dropping plugin task");
        }
    }

    pub fn push_gui_task(&self, task: P::BackgroundTask) {
        if self.queues.gui.push(task).is_err() {
            log::warn!("GUI task queue full; dropping plugin task");
        }
    }

    pub fn take_process_error(&self) -> Option<String> {
        self.process_error.lock().take()
    }

    pub fn mark_process_failed(&self, message: impl Into<String>) {
        self.process_failed.store(true, Ordering::SeqCst);
        *self.process_error.lock() = Some(message.into());
    }

    pub fn clear_process_failure(&self) {
        self.process_failed.store(false, Ordering::SeqCst);
    }
}

/// Spawn the plugin task worker. Tasks are executed on a dedicated thread so
/// they never block audio or the GUI.
pub(crate) fn spawn_task_worker<P: Plugin>(
    queues: Arc<ArrayQueue<P::BackgroundTask>>,
    executor: Arc<Mutex<TaskExecutor<P>>>,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("rustomp-tasks".to_owned())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Some(task) = queues.pop() {
                    (executor.lock())(task);
                } else {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        })
        .expect("could not spawn the plugin task thread")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::test_plugin::{TestMode, TestPlugin};
    use nih_plug::prelude::Param;

    fn make_host() -> (
        Arc<Host<TestPlugin>>,
        Arc<crate::host::test_plugin::TestParams>,
    ) {
        let mut plugin = TestPlugin::default();
        let params = plugin.params.clone();
        let task_executor = plugin.task_executor();
        let queues = TaskQueues::new();
        let host = Host::new(plugin, params.clone(), task_executor, queues);
        (host, params)
    }

    #[test]
    fn applies_toml_values_and_snapshots_them() {
        let (host, params) = make_host();
        let mut values = std::collections::BTreeMap::new();
        values.insert("gain".to_owned(), toml::Value::Float(0.25));
        values.insert("level".to_owned(), toml::Value::Integer(7));
        values.insert("voltage_300".to_owned(), toml::Value::Boolean(false));
        values.insert("tube_model".to_owned(), toml::Value::Integer(1));
        let warnings = host.apply_parameter_map(&values);
        assert!(warnings.is_empty(), "{warnings:?}");

        assert_eq!(params.gain.value(), 0.25);
        assert_eq!(params.level.value(), 7);
        assert!(!params.voltage_300.value());
        assert_eq!(params.tube_model.value(), TestMode::Boost);

        let snapshot = host.snapshot_parameters();
        assert_eq!(snapshot.get("gain"), Some(&toml::Value::Float(0.25)));
        assert_eq!(snapshot.get("level"), Some(&toml::Value::Integer(7)));
        assert_eq!(
            snapshot.get("voltage_300"),
            Some(&toml::Value::Boolean(false))
        );
        assert_eq!(snapshot.get("tube_model"), Some(&toml::Value::Integer(1)));
    }

    #[test]
    fn unknown_and_invalid_values_do_not_break_startup() {
        let (host, params) = make_host();
        let mut values = std::collections::BTreeMap::new();
        values.insert("unknown".to_owned(), toml::Value::Float(1.0));
        values.insert("gain".to_owned(), toml::Value::Float(9.0)); // clamped
        values.insert("level".to_owned(), toml::Value::Boolean(true)); // wrong type
        let warnings = host.apply_parameter_map(&values);
        assert!(warnings.iter().any(|warning| warning.contains("unknown")));
        assert!(warnings.iter().any(|warning| warning.contains("level")));
        assert_eq!(params.gain.value(), 1.0);
        assert_eq!(params.level.value(), 3);
    }

    #[test]
    fn queued_gui_changes_are_applied() {
        let (host, params) = make_host();
        host.queue_param_change(params.gain.as_ptr(), 0.75);
        host.apply_pending_parameters();
        assert_eq!(params.gain.value(), 0.75);
    }

    #[test]
    fn reset_returns_defaults() {
        let (host, params) = make_host();
        let mut values = std::collections::BTreeMap::new();
        values.insert("gain".to_owned(), toml::Value::Float(0.1));
        values.insert("level".to_owned(), toml::Value::Integer(9));
        host.apply_parameter_map(&values);
        host.reset_parameters();
        assert_eq!(params.gain.value(), 0.5);
        assert_eq!(params.level.value(), 3);
        assert!(params.voltage_300.value());
        assert_eq!(params.tube_model.value(), TestMode::Clean);
    }

    #[test]
    fn plugin_state_roundtrip() {
        let (host, params) = make_host();
        let mut state = host.plugin_state();
        state.params.insert(
            "gain".to_owned(),
            nih_plug::wrapper::state::ParamValue::F32(0.2),
        );
        state.params.insert(
            "voltage_300".to_owned(),
            nih_plug::wrapper::state::ParamValue::Bool(false),
        );
        let warnings = host.apply_plugin_state(&state);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(params.gain.value(), 0.2);
        assert!(!params.voltage_300.value());
    }
}
