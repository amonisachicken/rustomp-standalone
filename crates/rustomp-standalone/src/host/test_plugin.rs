// SPDX-License-Identifier: GPL-3.0-or-later

//! Tiny nih-plug plugin used by the crate's unit tests. Not part of the public
//! API and not compiled into normal builds.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use nih_plug::prelude::*;

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestMode {
    #[name = "Clean"]
    Clean,
    #[name = "Boost"]
    Boost,
}

impl std::fmt::Display for TestMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TestMode::Clean => f.write_str("Clean"),
            TestMode::Boost => f.write_str("Boost"),
        }
    }
}

#[derive(Params)]
pub struct TestParams {
    #[id = "gain"]
    pub gain: FloatParam,
    #[id = "level"]
    pub level: IntParam,
    #[id = "voltage_300"]
    pub voltage_300: BoolParam,
    #[id = "tube_model"]
    pub tube_model: EnumParam<TestMode>,
}

impl Default for TestParams {
    fn default() -> Self {
        Self {
            gain: FloatParam::new("Gain", 0.5, FloatRange::Linear { min: 0.0, max: 1.0 }),
            level: IntParam::new("Level", 3, IntRange::Linear { min: 0, max: 10 }),
            voltage_300: BoolParam::new("Voltage 300", true),
            tube_model: EnumParam::new("Tube Model", TestMode::Clean),
        }
    }
}

pub struct TestPlugin {
    pub params: Arc<TestParams>,
    pub process_calls: Arc<AtomicU64>,
}

impl Default for TestPlugin {
    fn default() -> Self {
        Self {
            params: Arc::new(TestParams::default()),
            process_calls: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl Plugin for TestPlugin {
    const NAME: &'static str = "Test Plugin";
    const VENDOR: &'static str = "rustomp-standalone tests";
    const URL: &'static str = "https://example.invalid";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = "0.1.0";

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(1),
            main_output_channels: NonZeroU32::new(1),
            ..AudioIOLayout::const_default()
        },
    ];

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn initialize(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        _buffer_config: &BufferConfig,
        _context: &mut impl InitContext<Self>,
    ) -> bool {
        true
    }

    fn process(
        &mut self,
        buffer: &mut Buffer<'_>,
        _aux: &mut AuxiliaryBuffers<'_>,
        _context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        self.process_calls.fetch_add(1, Ordering::Relaxed);
        let gain = self.params.gain.value();
        for channel in buffer.as_slice() {
            for sample in channel.iter_mut() {
                *sample *= gain;
            }
        }
        ProcessStatus::Normal
    }
}
