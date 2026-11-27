// SPDX-License-Identifier: GPL-3.0-or-later

//! Minimal iced 0.14 editor for the gain example, embedded by
//! rustomp-standalone as a baseview child window.

use std::any::Any;
use std::num::{NonZeroIsize, NonZeroU32};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use iced_baseview::baseview;
use iced_baseview::baseview::dpi::LogicalSize;
use iced_baseview::widget::{checkbox, column, container, pick_list, slider, text, Space};
use iced_baseview::{
    application, Alignment, Color, Element, IcedWindowSettings, Length, PollSubNotifier, Task,
    Theme,
};
use nih_plug::prelude::*;
use raw_window_handle::{
    AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle,
    WindowHandle, XcbWindowHandle,
};

use crate::{GainParams, Mode};

const WIDTH: u32 = 460;
const HEIGHT: u32 = 240;

pub struct GainEditor {
    pub params: Arc<GainParams>,
    pub params_dirty: Arc<AtomicBool>,
}

impl Editor for GainEditor {
    fn spawn(
        &self,
        parent: ParentWindowHandle,
        context: Arc<dyn GuiContext>,
    ) -> Box<dyn Any + Send> {
        let shutdown = Arc::new(AtomicBool::new(false));
        let window = match create_window(
            self.params.clone(),
            context,
            self.params_dirty.clone(),
            parent,
        ) {
            Ok(window) => Some(window),
            Err(error) => {
                eprintln!("gain example editor failed to create: {error}");
                None
            }
        };
        Box::new(EditorGuard { window, shutdown })
    }

    fn size(&self) -> (u32, u32) {
        (WIDTH, HEIGHT)
    }

    fn set_scale_factor(&self, _factor: f32) -> bool {
        false
    }

    fn param_value_changed(&self, _id: &str, _normalized_value: f32) {
        self.params_dirty.store(true, Ordering::Relaxed);
    }

    fn param_modulation_changed(&self, _id: &str, _modulation_offset: f32) {
        self.params_dirty.store(true, Ordering::Relaxed);
    }

    fn param_values_changed(&self) {
        self.params_dirty.store(true, Ordering::Relaxed);
    }
}

struct EditorGuard {
    window: Option<baseview::Window>,
    shutdown: Arc<AtomicBool>,
}

// The baseview window is only dropped on the GUI thread; the host's editor
// handle must be Send.
unsafe impl Send for EditorGuard {}

impl Drop for EditorGuard {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        drop(self.window.take());
    }
}

fn create_window(
    params: Arc<GainParams>,
    context: Arc<dyn GuiContext>,
    params_dirty: Arc<AtomicBool>,
    parent: ParentWindowHandle,
) -> Result<baseview::Window, baseview::Error> {
    let mut settings = IcedWindowSettings::new()
        .with_title("Gain Example")
        .with_size(LogicalSize {
            width: WIDTH as f64,
            height: HEIGHT as f64,
        })
        .with_resizable(false)
        .with_always_redraw(true)
        .with_poll_interval(Duration::from_millis(50));
    settings.parent = baseview_parent(parent);

    let boot_params = params.clone();
    let boot_context = context.clone();
    let boot_dirty = params_dirty.clone();
    let (window, _sender) = iced_baseview::create_window(
        settings,
        PollSubNotifier::new(),
        move |_shared| {
            let boot_params = boot_params.clone();
            let boot_context = boot_context.clone();
            let boot_dirty = boot_dirty.clone();
            Ok(application(
                move || {
                    App::new(
                        boot_params.clone(),
                        boot_context.clone(),
                        boot_dirty.clone(),
                    )
                },
                App::update,
                App::view,
            )
            .title(|_state: &App| "Gain Example".to_owned())
            .subscription(|_state: &App| {
                iced_futures::backend::default::time::every(Duration::from_millis(50))
                    .map(|_| Message::Tick)
            })
            .theme(|_state: &App| Theme::Dark)
            .antialiasing(true)
            .run())
        },
        None,
    )?;
    window.show()?;
    Ok(window)
}

#[derive(Debug, Clone, Copy)]
enum Message {
    Tick,
    GainChanged(f32),
    DriveChanged(f32),
    BypassToggled(bool),
    ModeSelected(Mode),
}

struct App {
    params: Arc<GainParams>,
    context: Arc<dyn GuiContext>,
    dirty: Arc<AtomicBool>,
    gain: f32,
    drive: i32,
    bypass: bool,
    mode: Mode,
}

impl App {
    fn new(params: Arc<GainParams>, context: Arc<dyn GuiContext>, dirty: Arc<AtomicBool>) -> Self {
        Self {
            gain: params.gain.value(),
            drive: params.drive.value(),
            bypass: params.bypass.value(),
            mode: params.mode.value(),
            params,
            context,
            dirty,
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                if self.dirty.swap(false, Ordering::Relaxed) {
                    self.gain = self.params.gain.value();
                    self.drive = self.params.drive.value();
                    self.bypass = self.params.bypass.value();
                    self.mode = self.params.mode.value();
                }
            }
            Message::GainChanged(value) => {
                self.gain = value;
                let setter = ParamSetter::new(self.context.as_ref());
                setter.begin_set_parameter(&self.params.gain);
                setter.set_parameter(&self.params.gain, value);
                setter.end_set_parameter(&self.params.gain);
            }
            Message::DriveChanged(value) => {
                let value = value.round() as i32;
                self.drive = value;
                let setter = ParamSetter::new(self.context.as_ref());
                setter.begin_set_parameter(&self.params.drive);
                setter.set_parameter(&self.params.drive, value);
                setter.end_set_parameter(&self.params.drive);
            }
            Message::BypassToggled(value) => {
                self.bypass = value;
                let setter = ParamSetter::new(self.context.as_ref());
                setter.begin_set_parameter(&self.params.bypass);
                setter.set_parameter(&self.params.bypass, value);
                setter.end_set_parameter(&self.params.bypass);
            }
            Message::ModeSelected(mode) => {
                self.mode = mode;
                let setter = ParamSetter::new(self.context.as_ref());
                setter.begin_set_parameter(&self.params.mode);
                setter.set_parameter(&self.params.mode, mode);
                setter.end_set_parameter(&self.params.mode);
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        container(
            column![
                text("GAIN EXAMPLE")
                    .size(20)
                    .color(Color::from_rgb(0.93, 0.55, 0.22)),
                text("iced editor embedded by rustomp-standalone")
                    .size(11)
                    .color(Color::from_rgb(0.58, 0.61, 0.66)),
                Space::new().height(10),
                text(format!("GAIN   {:.0}%", self.gain * 100.0))
                    .size(12)
                    .color(Color::from_rgb(0.9, 0.91, 0.93)),
                slider(0.0..=1.0, self.gain, Message::GainChanged)
                    .step(0.01_f32)
                    .width(Length::Fill),
                text(format!("DRIVE  {}", self.drive))
                    .size(12)
                    .color(Color::from_rgb(0.9, 0.91, 0.93)),
                slider(0.0..=10.0, self.drive as f32, Message::DriveChanged)
                    .step(1.0_f32)
                    .width(Length::Fill),
                Space::new().height(4),
                iced_baseview::widget::row![
                    checkbox(self.bypass)
                        .label("Bypass")
                        .on_toggle(Message::BypassToggled),
                    Space::new().width(24),
                    pick_list(
                        vec![Mode::Clean, Mode::Boost],
                        Some(self.mode),
                        Message::ModeSelected
                    )
                    .width(Length::Fill),
                ]
                .align_y(Alignment::Center)
                .width(Length::Fill),
            ]
            .spacing(6)
            .width(Length::Fill),
        )
        .padding(20)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_theme| container::Style {
            background: Some(Color::from_rgb(0.075, 0.08, 0.09).into()),
            ..Default::default()
        })
        .into()
    }
}

struct NihParentHandle(ParentWindowHandle);

impl HasWindowHandle for NihParentHandle {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let raw = match self.0 {
            ParentWindowHandle::X11Window(id) => {
                let id = NonZeroU32::new(id).ok_or(HandleError::Unavailable)?;
                RawWindowHandle::Xcb(XcbWindowHandle::new(id))
            }
            ParentWindowHandle::AppKitNsView(ptr) => {
                let ptr = NonNull::new(ptr).ok_or(HandleError::Unavailable)?;
                RawWindowHandle::AppKit(AppKitWindowHandle::new(ptr))
            }
            ParentWindowHandle::Win32Hwnd(ptr) => {
                let hwnd = NonZeroIsize::new(ptr as isize).ok_or(HandleError::Unavailable)?;
                RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))
            }
        };
        // The host owns the parent window for the lifetime of the editor.
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

fn baseview_parent(parent: ParentWindowHandle) -> Option<baseview::ParentWindowHandle> {
    let present = match parent {
        ParentWindowHandle::X11Window(id) => id != 0,
        ParentWindowHandle::AppKitNsView(ptr) => !ptr.is_null(),
        ParentWindowHandle::Win32Hwnd(ptr) => !ptr.is_null(),
    };
    if !present {
        return None;
    }
    let wrapper = NihParentHandle(parent);
    Some(baseview::ParentWindowHandle::from_window(&wrapper))
}
