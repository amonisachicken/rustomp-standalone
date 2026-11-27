// SPDX-License-Identifier: GPL-3.0-or-later

//! Minimal gain/drive effect used as the rustomp-standalone integration example.
//!
//! It deliberately uses all four nih-plug parameter kinds (float, int, bool,
//! enum) so `state.toml` round-trips can be exercised against a real plugin.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use nih_plug::prelude::*;

mod editor;

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    #[name = "Clean"]
    Clean,
    #[name = "Boost"]
    Boost,
}

impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Mode::Clean => f.write_str("Clean"),
            Mode::Boost => f.write_str("Boost"),
        }
    }
}

#[derive(Params)]
pub struct GainParams {
    #[id = "gain"]
    pub gain: FloatParam,
    #[id = "drive"]
    pub drive: IntParam,
    #[id = "bypass"]
    pub bypass: BoolParam,
    #[id = "mode"]
    pub mode: EnumParam<Mode>,
}

impl Default for GainParams {
    fn default() -> Self {
        Self {
            gain: FloatParam::new("Gain", 0.5, FloatRange::Linear { min: 0.0, max: 1.0 })
                .with_smoother(SmoothingStyle::Linear(10.0)),
            drive: IntParam::new("Drive", 3, IntRange::Linear { min: 0, max: 10 }),
            bypass: BoolParam::new("Bypass", false),
            mode: EnumParam::new("Mode", Mode::Clean),
        }
    }
}

pub struct GainPlugin {
    params: Arc<GainParams>,
    params_dirty: Arc<AtomicBool>,
}

impl Default for GainPlugin {
    fn default() -> Self {
        Self {
            params: Arc::new(GainParams::default()),
            params_dirty: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl Plugin for GainPlugin {
    const NAME: &'static str = "Gain Example";
    const VENDOR: &'static str = "HONEYPIE EFFECTS";
    const URL: &'static str = "https://github.com/amonisachicken/rustomp-standalone";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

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
        // Output-only layout: proves the host can run an effect without an
        // input device (useful for settings/format tests and QA).
        AudioIOLayout {
            main_input_channels: None,
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
    ];

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        Some(Box::new(editor::GainEditor {
            params: self.params.clone(),
            params_dirty: self.params_dirty.clone(),
        }))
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
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        _context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let gain = self.params.gain.value();
        let drive = 1.0 + self.params.drive.value() as f32 * 0.15;
        let mode = match self.params.mode.value() {
            Mode::Clean => 1.0,
            Mode::Boost => 1.6,
        };
        let factor = if self.params.bypass.value() {
            1.0
        } else {
            gain * drive * mode
        };
        for channel in buffer.as_slice() {
            for sample in channel.iter_mut() {
                *sample *= factor;
            }
        }
        ProcessStatus::Normal
    }
}
