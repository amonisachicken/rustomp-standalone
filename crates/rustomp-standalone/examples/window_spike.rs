// SPDX-License-Identifier: GPL-3.0-or-later

//! M0 window spike (not part of the public API).
//!
//! Verifies the architecture the requirements make the M0 go/no-go condition:
//! one framework-owned baseview parent window, an iced "shell" child window
//! that draws the settings/status chrome, and a second iced child window at the
//! parent origin that stands in for the plugin editor. All windows share the
//! host's single NSApplication run loop on macOS; on X11 baseview gives each
//! window its own thread.
//!
//! Run with: `cargo run -p rustomp-standalone --example window_spike --release`

use std::sync::{Arc, Mutex};
use std::time::Duration;

use baseview::{
    Event, EventStatus, HandlerError, Window, WindowContext, WindowHandler, WindowSettings,
    WindowSize,
};
use iced_baseview::{
    application,
    baseview::dpi::LogicalSize,
    widget::{column, container, row, text, Space},
    Alignment, Color, Element, IcedWindowSettings, Length, PollSubNotifier, Theme,
};

const EDITOR_W: f32 = 1000.0;
const EDITOR_H: f32 = 640.0;
const SIDEBAR_W: f32 = 340.0;
const STATUS_H: f32 = 40.0;

struct ParentHandler;

impl WindowHandler for ParentHandler {
    fn draw(&self) -> Result<(), HandlerError> {
        Ok(())
    }

    fn resized(&self, _new_size: WindowSize) -> Result<(), HandlerError> {
        Ok(())
    }

    fn on_event(&self, _event: Event) -> EventStatus {
        EventStatus::Ignored
    }
}

#[derive(Debug, Clone, Copy)]
enum ShellMessage {
    Poll,
}

struct Shell {
    ticks: u64,
}

impl Shell {
    fn update(&mut self, _message: ShellMessage) {
        self.ticks += 1;
        println!("shell update {}", self.ticks);
    }

    fn view(&self) -> Element<'_, ShellMessage> {
        let editor_hole = container(Space::new())
            .width(Length::Fixed(EDITOR_W))
            .height(Length::Fixed(EDITOR_H))
            .style(|_theme: &Theme| container::Style {
                background: Some(Color::from_rgb(0.12, 0.12, 0.12).into()),
                ..Default::default()
            });

        let sidebar = column![
            text("AUDIO SETTINGS").size(18),
            text("Backend: CoreAudio").size(14),
            text("Input: MacBook Pro Microphone").size(14),
            text("Output: MacBook Pro Speakers").size(14),
            text("Sample rate: 48000 Hz").size(14),
            text("Buffer: 256 frames").size(14),
            text("Layout: Stereo").size(14),
            text("Latency: ~5.3 ms").size(14),
            Space::new().height(12),
            text("This sidebar is drawn by the framework shell.").size(13),
        ]
        .spacing(6)
        .padding(16)
        .width(Length::Fixed(SIDEBAR_W))
        .height(Length::Fixed(EDITOR_H));

        let status = container(
            text("RUNNING  |  CoreAudio  |  48 kHz  |  256  |  xruns 0")
                .size(13)
                .width(Length::Fill)
                .align_x(Alignment::Start),
        )
        .width(Length::Fill)
        .height(Length::Fixed(STATUS_H))
        .style(|_theme: &Theme| container::Style {
            background: Some(Color::from_rgb(0.10, 0.11, 0.13).into()),
            ..Default::default()
        })
        .padding([0, 16]);

        column![row![editor_hole, sidebar], status]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

#[derive(Debug, Clone, Copy)]
enum EditorMessage {
    Poll,
}

struct FakeEditor {
    ticks: u64,
}

impl FakeEditor {
    fn update(&mut self, _message: EditorMessage) {
        self.ticks += 1;
        println!("editor update {}", self.ticks);
    }

    fn view(&self) -> Element<'_, EditorMessage> {
        container(
            column![
                text("PLUGIN EDITOR AREA").size(34),
                text("1000 x 640 child baseview window at parent origin").size(16),
            ]
            .spacing(10)
            .align_x(Alignment::Center),
        )
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(Color::from_rgb(0.55, 0.22, 0.18).into()),
            ..Default::default()
        })
        .into()
    }
}

fn dark_theme<S>(_state: &S) -> Theme {
    Theme::Dark
}

fn create_iced_child<State, Message, F, U, V, S>(
    parent: &baseview::PlatformHandle,
    title: &str,
    size: (f32, f32),
    boot: F,
    update: U,
    view: V,
    subscription: S,
) -> Result<Window, baseview::Error>
where
    State: Send + 'static,
    Message: Send + Clone + 'static,
    F: Fn() -> State + Send + 'static,
    U: Fn(&mut State, Message) + Send + 'static,
    V: for<'a> Fn(&'a State) -> Element<'a, Message> + Send + 'static,
    S: Fn(&State) -> iced_baseview::Subscription<Message> + Send + 'static,
{
    let mut settings = IcedWindowSettings::new()
        .with_title(title)
        .with_size(LogicalSize {
            width: size.0 as f64,
            height: size.1 as f64,
        })
        .with_resizable(false)
        .with_always_redraw(true)
        .with_poll_interval(std::time::Duration::from_millis(100));
    settings.parent = Some(baseview::ParentWindowHandle::from_window(parent));

    let (window, _sender) = iced_baseview::create_window(
        settings,
        PollSubNotifier::new(),
        move |_shared| {
            let application = application(boot, update, view)
                .subscription(subscription)
                .theme(dark_theme::<State>)
                .antialiasing(true)
                .run();
            Ok(application)
        },
        None,
    )?;

    Ok(window)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    unsafe { baseview::assume_standalone_in_process() };

    let total_w = EDITOR_W + SIDEBAR_W;
    let total_h = EDITOR_H + STATUS_H;

    let handle_slot = Arc::new(Mutex::new(None));
    let parent_settings = WindowSettings::new()
        .with_title("rustomp-standalone M0 spike")
        .with_size(LogicalSize {
            width: total_w as f64,
            height: total_h as f64,
        })
        .with_resizable(false);

    let parent = {
        let slot = handle_slot.clone();
        Window::create(parent_settings, move |context: WindowContext| {
            *slot.lock().expect("handle slot") = Some(context.platform_handle());
            Ok(ParentHandler)
        })?
    };

    let handle = handle_slot
        .lock()
        .expect("handle slot")
        .clone()
        .expect("platform handle");

    let shell = create_iced_child(
        &handle,
        "shell",
        (total_w, total_h),
        || {
            println!("shell boot");
            Shell { ticks: 0 }
        },
        Shell::update,
        Shell::view,
        |_| {
            iced_futures::backend::default::time::every(Duration::from_millis(100))
                .map(|_| ShellMessage::Poll)
        },
    )?;

    let editor = create_iced_child(
        &handle,
        "editor",
        (EDITOR_W, EDITOR_H),
        || {
            println!("editor boot");
            FakeEditor { ticks: 0 }
        },
        FakeEditor::update,
        FakeEditor::view,
        |_| {
            iced_futures::backend::default::time::every(Duration::from_millis(100))
                .map(|_| EditorMessage::Poll)
        },
    )?;

    editor.show()?;
    shell.show()?;
    parent.show()?;

    macos_probe("rustomp-standalone M0 spike");
    println!("spike window created ({total_w}x{total_h}); close it to exit");
    parent.run_until_closed()?;
    Ok(())
}

/// macOS-only structural probe: print the NSWindow content view's subviews and their
/// frames. This proves the iced shell and the editor child were attached to the
/// framework-owned parent at the expected geometry without needing screen recording.
#[cfg(target_os = "macos")]
fn macos_probe(parent_title: &str) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    let Some(mtm) = MainThreadMarker::new() else {
        println!("probe: not on main thread");
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let windows = app.windows();
    println!("probe: {} NSWindows", windows.len());
    for window in windows.iter() {
        if window.title().to_string() != parent_title {
            continue;
        }
        let Some(content) = window.contentView() else {
            continue;
        };
        let subviews = content.subviews();
        println!(
            "probe: parent '{}' content {}x{} has {} subview(s)",
            parent_title,
            content.frame().size.width,
            content.frame().size.height,
            subviews.len()
        );
        for (index, view) in subviews.iter().enumerate() {
            let frame = view.frame();
            println!(
                "probe:   subview[{index}] {}x{} at ({}, {})",
                frame.size.width, frame.size.height, frame.origin.x, frame.origin.y
            );
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn macos_probe(_parent_title: &str) {}
