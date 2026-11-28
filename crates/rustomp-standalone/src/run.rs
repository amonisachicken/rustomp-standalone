// SPDX-License-Identifier: GPL-3.0-or-later

//! Application driver: CLI, single-instance lock, plugin/editor creation,
//! audio control thread, window creation and shutdown.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::bounded;
use fs2::FileExt;
use nih_plug::prelude::{Editor, GuiContext, ParentWindowHandle, Plugin, TaskExecutor};
use parking_lot::Mutex;
use raw_window_handle::HasWindowHandle;

use crate::app_info::AppInfo;
use crate::audio::engine::Engine;
use crate::cli::Cli;
use crate::host::contexts::HostGuiContext;
use crate::host::{spawn_task_worker, Host, TaskQueues};
use crate::logging;
use crate::paths::AppPaths;
use crate::persistence;
use crate::settings::{layout_choices, AudioSettings, BackendKind, LayoutChoice};
use crate::status::{AppShared, Phase, Shared, UiCommand, UiStatus};
use crate::ui::{self, ShellOptions};

/// Exit codes used by `run_with_exit_code`.
pub const EXIT_OK: i32 = 0;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_ALREADY_RUNNING: i32 = 3;
pub const EXIT_STARTUP: i32 = 4;

/// Run a standalone app for `P` and exit the process with its status.
///
/// This is the one-liner plugin authors call from their `src/bin/*-standalone.rs`.
pub fn run<P: Plugin>(info: AppInfo) {
    std::process::exit(run_with_exit_code::<P>(info));
}

/// Same as [`run`] but returns an exit code instead of terminating the process.
/// Useful for tests and for wrappers that want to clean up after the GUI.
pub fn run_with_exit_code<P: Plugin>(info: AppInfo) -> i32 {
    // GUI-subsystem binaries have no console of their own. Reattach to the
    // parent console (if any) before anything writes to stdout/stderr.
    crate::win_console::attach_parent_console();

    let cli = match Cli::parse(std::env::args()) {
        Ok(cli) => cli,
        Err(message) => {
            eprintln!("{message}");
            return if message.starts_with("unknown argument") || message.contains("needs a value") {
                EXIT_USAGE
            } else {
                EXIT_OK
            };
        }
    };

    if let Err(message) = info.validate() {
        eprintln!("rustomp-standalone: {message}");
        return EXIT_USAGE;
    }

    let paths = match cli
        .data_dir
        .clone()
        .map(AppPaths::from_base)
        .map(Ok)
        .unwrap_or_else(|| AppPaths::for_app(&info.app_id))
    {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("rustomp-standalone: could not resolve the data directory: {error:#}");
            return EXIT_STARTUP;
        }
    };
    if let Err(error) = paths.ensure() {
        eprintln!("rustomp-standalone: could not create the data directory: {error:#}");
        return EXIT_STARTUP;
    }
    logging::init(&paths, cli.verbose);
    log::info!(
        "starting {} {} (host {}) at {}",
        info.name,
        info.version,
        crate::VERSION,
        paths.display_base()
    );

    if cli.reset_audio {
        log::info!("--reset-audio: deleting audio.toml");
        persistence::reset_files(&paths, true, false);
    }
    if cli.reset_params {
        log::info!("--reset-params: deleting state.toml");
        persistence::reset_files(&paths, false, true);
    }

    // Single-instance lock. The guard must stay alive for the whole run.
    let _lock = match acquire_instance_lock(&paths, cli.allow_multi) {
        Ok(lock) => lock,
        Err(message) => {
            log::warn!("{message}");
            if cli.headless {
                eprintln!("rustomp-standalone: {message}");
                return EXIT_ALREADY_RUNNING;
            }
            let shared = make_refusal_shared::<P>(&info, &paths);
            return match ui::run_refusal_screen::<P>(
                shared,
                info.editor_fallback_size,
                info.sidebar_width,
                message,
            ) {
                Ok(()) => EXIT_ALREADY_RUNNING,
                Err(error) => {
                    eprintln!("rustomp-standalone: {error}");
                    EXIT_ALREADY_RUNNING
                }
            };
        }
    };

    let layouts = layout_choices::<P>();
    if layouts.is_empty() {
        let message = "rustomp-standalone: the plugin declares no usable audio IO layout";
        log::error!("{message}");
        eprintln!("{message}");
        return EXIT_STARTUP;
    }

    let defaults = AudioSettings::default_for_plugin::<P>();
    let mut loaded = persistence::load_audio_settings(&paths, defaults.clone());
    // A layout index can become stale after the plugin adds/removes layouts. Do
    // not silently fall back to the first layout: it may enable an input the
    // user did not expect. The engine reports the invalid config and the
    // settings UI lets the user pick a valid layout (FR-05).
    if loaded.value.layout_index >= layouts.len() {
        loaded.warnings.push(format!(
            "audio.toml referenced layout {} but the plugin declares {}; choose a layout and \
             press Apply.",
            loaded.value.layout_index,
            layouts.len()
        ));
    } else {
        loaded.value.sync_layout_label(&layouts);
    }

    let state = persistence::load_parameter_state(&paths, &info.app_id);
    let mut startup_warnings: Vec<String> = loaded.warnings;
    if let Some(warning) = &state.warning {
        startup_warnings.push(warning.clone());
    }
    for warning in &startup_warnings {
        log::warn!("{warning}");
    }

    let forced_backend = cli.backend;
    let effective_settings = loaded.value.clone();
    if forced_backend == Some(BackendKind::Dummy) {
        log::warn!("using the dummy backend: audio will be silent");
    }

    let plugin_start = Instant::now();
    let (host, editor, editor_size) =
        match create_plugin::<P>(&state.values, &effective_settings, &layouts) {
            Ok(result) => result,
            Err(message) => {
                let message = format!("could not create the plugin: {message}");
                log::error!("{message}");
                eprintln!("rustomp-standalone: {message}");
                return EXIT_STARTUP;
            }
        };
    log::info!(
        "plugin initialised in {:.1} ms; {} parameter(s)",
        plugin_start.elapsed().as_secs_f64() * 1000.0,
        host.param_infos.len()
    );

    let editor_arc = editor.map(|editor| Arc::new(Mutex::new(editor)));
    let (editor_width, editor_height) = editor_size;
    let screen = ui::screen_size();
    log::info!("screen size (logical): {screen:?}");
    let (layout, total_width, total_height) =
        ui::choose_layout(editor_size, info.sidebar_width, screen);

    let (command_tx, command_rx) = bounded(128);
    let shared: Shared = Arc::new(AppShared {
        status: parking_lot::RwLock::new(UiStatus::new(effective_settings.clone())),
        commands: command_tx,
        info: info.clone(),
        paths: paths.clone(),
    });

    {
        let mut status = shared.status.write();
        status.phase = Phase::Starting;
        status.dummy_forced = forced_backend == Some(BackendKind::Dummy);
        status.param_state_warning = if startup_warnings.is_empty() {
            None
        } else {
            Some(startup_warnings.join(" "))
        };
    }

    // Background plugin tasks run on their own thread.
    let task_stop = Arc::new(AtomicBool::new(false));
    let background_queue = host.background_queue();
    let task_executor = host.task_executor.clone();
    let task_worker = spawn_task_worker::<P>(background_queue, task_executor, task_stop.clone());

    let engine_host = host.clone();
    let engine_shared = shared.clone();
    let engine_layouts = layouts.clone();
    let engine_settings = effective_settings.clone();
    let engine_thread = std::thread::Builder::new()
        .name("rustomp-audio-control".to_owned())
        .spawn(move || {
            let engine = Engine::<P>::new(
                engine_host,
                engine_shared,
                engine_layouts,
                engine_settings,
                forced_backend,
            );
            engine.run(command_rx);
        })
        .expect("could not spawn the audio control thread");

    if cli.headless {
        let code = run_headless::<P>(shared.clone(), cli.headless_seconds, cli.print_status);
        let _ = shared.commands.send(UiCommand::Stop);
        let _ = engine_thread.join();
        task_stop.store(true, Ordering::SeqCst);
        let _ = task_worker.join();
        save_state_on_exit(&host, &paths, &info);
        return code;
    }

    // GUI path.
    let (parent, platform_handle) = match ui::create_parent_window(
        &format!("{} — standalone", info.name),
        total_width,
        total_height,
    ) {
        Ok(result) => result,
        Err(message) => {
            log::error!("{message}");
            eprintln!("rustomp-standalone: {message}");
            let _ = shared.commands.send(UiCommand::Stop);
            let _ = engine_thread.join();
            task_stop.store(true, Ordering::SeqCst);
            let _ = task_worker.join();
            return EXIT_STARTUP;
        }
    };

    let shell_options = ShellOptions::<P> {
        shared: shared.clone(),
        host: Some(host.clone()),
        editor: editor_arc.clone(),
        has_editor: editor_arc.is_some(),
        editor_size: (editor_width, editor_height),
        layout,
        refused: None,
    };
    let shell = match ui::create_shell_window::<P>(
        &platform_handle,
        total_width,
        total_height,
        shell_options,
    ) {
        Ok(window) => window,
        Err(error) => {
            let message = format!("could not create the iced shell: {error}");
            log::error!("{message}");
            eprintln!("rustomp-standalone: {message}");
            let _ = shared.commands.send(UiCommand::Stop);
            let _ = engine_thread.join();
            task_stop.store(true, Ordering::SeqCst);
            let _ = task_worker.join();
            drop(parent);
            return EXIT_STARTUP;
        }
    };

    if let Err(error) = shell.show() {
        log::warn!("could not show the settings shell: {error}");
    }
    if let Err(error) = parent.show() {
        log::warn!("could not show the main window: {error}");
    }
    log_parent_window_structure(&format!("{} — standalone", info.name));

    // Spawn the plugin editor as a child of the framework parent. This must
    // happen on the GUI thread on macOS and before the parent's run loop. It is
    // deliberately done *after* showing the shell and parent windows: on Win32
    // showing a child window raises it above its siblings, and spawning the
    // editor last keeps it above the full-size iced shell.
    let editor_guard = match (&editor_arc, nih_parent_handle(&platform_handle)) {
        (Some(editor), Ok(parent_handle)) => {
            let context: Arc<dyn GuiContext> = Arc::new(HostGuiContext { host: host.clone() });
            let editor = editor.lock();
            if !editor.set_scale_factor(1.0) {
                log::debug!("editor does not support a custom scale factor (baseview handles DPI)");
            }
            let guard = editor.spawn(parent_handle, context);
            #[cfg(target_os = "windows")]
            raise_editor_window(&platform_handle, &info.name, editor_size);
            Some(guard)
        }
        (Some(_), Err(error)) => {
            log::error!("could not convert the parent window handle: {error}");
            let error =
                crate::error::ErrorMessage::new("The plugin editor could not be embedded", error)
                    .with_hint("Audio and settings still work; the plugin UI will be missing.");
            shared.status.write().error = Some(error);
            None
        }
        (None, _) => None,
    };

    if let Some(seconds) = cli.quit_after {
        // QA-only watchdog: the GUI needs a second NSApplication loop to close
        // its own window cleanly, so save state, stop the engine and exit.
        let host = host.clone();
        let paths = paths.clone();
        let info = info.clone();
        let shared = shared.clone();
        std::thread::Builder::new()
            .name("rustomp-quit-after".to_owned())
            .spawn(move || {
                std::thread::sleep(Duration::from_secs_f32(seconds));
                save_state_on_exit(&host, &paths, &info);
                let _ = shared.commands.send(UiCommand::Stop);
                std::thread::sleep(Duration::from_millis(200));
                log::info!("--quit-after elapsed; exiting");
                std::process::exit(EXIT_OK);
            })
            .expect("could not spawn the --quit-after watchdog");
    }

    log::info!(
        "GUI ready: editor {}x{}, layout {:?}, total {}x{}",
        editor_width,
        editor_height,
        layout,
        total_width,
        total_height
    );

    let run_result = parent.run_until_closed();
    if let Err(error) = &run_result {
        log::warn!("window loop ended with an error: {error}");
    }

    // Stop audio before tearing down the editor/plugin.
    let _ = shared.commands.send(UiCommand::Stop);
    let _ = engine_thread.join();
    save_state_on_exit(&host, &paths, &info);
    task_stop.store(true, Ordering::SeqCst);
    let _ = task_worker.join();
    drop(editor_guard);
    drop(shell);

    log::info!("clean shutdown");
    EXIT_OK
}

fn create_plugin<P: Plugin>(
    state_values: &std::collections::BTreeMap<String, toml::Value>,
    settings: &AudioSettings,
    layouts: &[LayoutChoice],
) -> Result<(Arc<Host<P>>, Option<Box<dyn Editor>>, (u32, u32)), String> {
    let mut plugin = P::default();
    let params = plugin.params();
    let task_executor: TaskExecutor<P> = plugin.task_executor();
    let queues = TaskQueues::new();
    let async_executor = queues.async_executor();

    // Restore the last-session parameter snapshot *before* the editor is
    // created, so the GUI opens with the remembered values.
    let infos = crate::host::params::collect_param_infos(params.as_ref());
    let warnings =
        crate::host::params::apply_parameter_map(&infos, state_values, settings.sample_rate as f32);
    for warning in warnings {
        log::warn!("{warning}");
    }

    let editor = plugin.editor(async_executor);
    let editor_size = match &editor {
        Some(editor) => {
            let (width, height) = editor.size();
            if width == 0 || height == 0 {
                (760, 420)
            } else {
                (width, height)
            }
        }
        None => {
            let layout = layouts
                .get(settings.layout_index)
                .unwrap_or_else(|| layouts.first().expect("at least one layout"));
            let _ = layout;
            (760, 420)
        }
    };

    let host = Host::new(plugin, params, task_executor, queues);
    Ok((host, editor, editor_size))
}

fn run_headless<P: Plugin>(shared: Shared, seconds: Option<f32>, print_status: bool) -> i32 {
    let stop = Arc::new(AtomicBool::new(false));
    let ctrlc_stop = stop.clone();
    if let Err(error) = ctrlc::set_handler(move || {
        ctrlc_stop.store(true, Ordering::SeqCst);
    }) {
        log::debug!("could not install the Ctrl+C handler: {error}");
    }

    let started = Instant::now();
    let duration = seconds.map(Duration::from_secs_f32);
    let mut printed = !print_status;
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if let Some(duration) = duration {
            if started.elapsed() >= duration {
                break;
            }
        }
        if !printed {
            std::thread::sleep(Duration::from_millis(300));
            print_headless_status(&shared);
            printed = true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if print_status {
        print_headless_status(&shared);
    }
    log::info!("headless run finished");
    let status = shared.snapshot();
    if status.actual.is_none() {
        EXIT_STARTUP
    } else {
        EXIT_OK
    }
}

fn print_headless_status(shared: &Shared) {
    let status = shared.snapshot();
    let backend = status
        .actual
        .as_ref()
        .map(|actual| actual.backend_label.clone())
        .unwrap_or_else(|| status.settings.backend.short_label().to_owned());
    let sample_rate = status
        .actual
        .as_ref()
        .map(|actual| actual.sample_rate)
        .unwrap_or(status.settings.sample_rate);
    let buffer = status
        .actual
        .as_ref()
        .map(|actual| actual.buffer_size)
        .unwrap_or(status.settings.buffer_size);
    println!(
        "STATUS {{\"phase\":\"{:?}\",\"backend\":\"{}\",\"sample_rate\":{},\"buffer\":{},\"xruns\":{},\"callbacks\":{},\"dummy\":{}}}",
        status.phase,
        backend,
        sample_rate,
        buffer,
        status.xruns,
        status.callbacks,
        status
            .actual
            .as_ref()
            .map(|actual| actual.dummy)
            .unwrap_or(status.dummy_forced)
    );
    if let Some(error) = &status.error {
        eprintln!("ERROR: {}", error.to_diagnostics());
    }
}

fn save_state_on_exit<P: Plugin>(host: &Arc<Host<P>>, paths: &AppPaths, info: &AppInfo) {
    if let Err(error) = persistence::save_parameter_state(
        paths,
        &info.app_id,
        P::VERSION,
        host.snapshot_parameters(),
    ) {
        log::warn!("could not force-save state.toml on exit: {error:#}");
    }
}

fn acquire_instance_lock(
    paths: &AppPaths,
    allow_multi: bool,
) -> Result<Option<std::fs::File>, String> {
    if allow_multi {
        return Ok(None);
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&paths.lock)
        .map_err(|error| format!("could not open the instance lock file: {error}"))?;
    match file.try_lock_exclusive() {
        Ok(()) => {
            let _ = crate::paths::restrict_file_permissions(&paths.lock);
            Ok(Some(file))
        }
        Err(error) => {
            drop(file);
            Err(format!(
                "another {} instance is already running (lock: {}): {error}",
                paths.display_base(),
                paths.lock.display()
            ))
        }
    }
}

fn make_refusal_shared<P: Plugin>(info: &AppInfo, paths: &AppPaths) -> Shared {
    let (tx, _rx) = bounded(1);
    Arc::new(AppShared {
        status: parking_lot::RwLock::new(UiStatus::new(AudioSettings::default_for_plugin::<P>())),
        commands: tx,
        info: info.clone(),
        paths: paths.clone(),
    })
}

fn nih_parent_handle(handle: &baseview::PlatformHandle) -> Result<ParentWindowHandle, String> {
    let handle = handle
        .window_handle()
        .map_err(|error| format!("window handle unavailable: {error}"))?;
    let raw = handle.as_raw();
    match raw {
        raw_window_handle::RawWindowHandle::AppKit(appkit) => {
            Ok(ParentWindowHandle::AppKitNsView(appkit.ns_view.as_ptr()))
        }
        raw_window_handle::RawWindowHandle::Xlib(xlib) => {
            Ok(ParentWindowHandle::X11Window(xlib.window as u32))
        }
        raw_window_handle::RawWindowHandle::Xcb(xcb) => {
            Ok(ParentWindowHandle::X11Window(xcb.window.get()))
        }
        raw_window_handle::RawWindowHandle::Win32(win32) => Ok(ParentWindowHandle::Win32Hwnd(
            win32.hwnd.get() as *mut std::ffi::c_void,
        )),
        other => Err(format!("unsupported parent window handle: {other:?}")),
    }
}

#[cfg(target_os = "macos")]
fn log_parent_window_structure(title: &str) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    for window in app.windows().iter() {
        if window.title().to_string() != title {
            continue;
        }
        let Some(content) = window.contentView() else {
            continue;
        };
        let subviews = content.subviews();
        let frame = content.frame();
        log::info!(
            "macOS parent window: content {}x{}, {} child view(s)",
            frame.size.width,
            frame.size.height,
            subviews.len()
        );
        for (index, view) in subviews.iter().enumerate() {
            let frame = view.frame();
            log::info!(
                "  child[{index}]: {}x{} at ({}, {})",
                frame.size.width,
                frame.size.height,
                frame.origin.x,
                frame.origin.y
            );
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn log_parent_window_structure(_title: &str) {}

/// Bring the plugin editor's child HWND above the full-size iced shell.
///
/// Win32 child z-order is independent of creation order once a sibling is
/// shown; without this the opaque shell covers the editor completely. The
/// editor is located by its title first (many plugins use their own casing, so
/// an exact match is not guaranteed), then by the framework's editor size among
/// baseview children. The shell has an empty title and the full window size.
#[cfg(target_os = "windows")]
fn raise_editor_window(
    platform_handle: &baseview::PlatformHandle,
    title: &str,
    editor_size: (u32, u32),
) {
    use raw_window_handle::HasWindowHandle;

    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_SHOWWINDOW: u32 = 0x0040;

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn FindWindowExW(
            parent: *mut std::ffi::c_void,
            child_after: *mut std::ffi::c_void,
            class_name: *const u16,
            window_name: *const u16,
        ) -> *mut std::ffi::c_void;
        fn EnumChildWindows(
            parent: *mut std::ffi::c_void,
            callback: Option<unsafe extern "system" fn(*mut std::ffi::c_void, isize) -> i32>,
            lparam: isize,
        ) -> i32;
        fn GetClassNameW(window: *mut std::ffi::c_void, buffer: *mut u16, len: i32) -> i32;
        fn GetWindowTextW(window: *mut std::ffi::c_void, buffer: *mut u16, len: i32) -> i32;
        fn GetWindowRect(window: *mut std::ffi::c_void, rect: *mut Rect) -> i32;
        fn GetDpiForWindow(window: *mut std::ffi::c_void) -> u32;
        fn SetWindowPos(
            window: *mut std::ffi::c_void,
            insert_after: *mut std::ffi::c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
    }

    struct Search {
        width: i32,
        height: i32,
        found: *mut std::ffi::c_void,
    }

    unsafe extern "system" fn find_candidate(hwnd: *mut std::ffi::c_void, lparam: isize) -> i32 {
        // SAFETY: `lparam` always points at the live `Search` on this stack.
        let search = unsafe { &mut *(lparam as *mut Search) };
        let mut class = [0u16; 128];
        let class_len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
        if class_len <= 0 {
            return 1;
        }
        let class = String::from_utf16_lossy(&class[..class_len as usize]);
        if !class.starts_with("Baseview") {
            return 1;
        }
        let mut window_title = [0u16; 256];
        let title_len =
            unsafe { GetWindowTextW(hwnd, window_title.as_mut_ptr(), window_title.len() as i32) };
        let mut rect = Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let got_rect = unsafe { GetWindowRect(hwnd, &mut rect) } != 0;
        let size_matches = got_rect
            && (rect.right - rect.left - search.width).abs() <= 8
            && (rect.bottom - rect.top - search.height).abs() <= 8;
        // Prefer a titled baseview child (the editor); the shell has an empty
        // title. Fall back to the expected editor rectangle for plugins that do
        // not title their editor window.
        if title_len > 0 || size_matches {
            search.found = hwnd;
            return 0;
        }
        1
    }

    let Ok(handle) = platform_handle.window_handle() else {
        return;
    };
    let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let parent = win32.hwnd.get() as *mut std::ffi::c_void;
    let mut wide: Vec<u16> = title.encode_utf16().collect();
    wide.push(0);
    // SAFETY: `parent` is the HWND baseview just created for the framework
    // window; `wide` is a live null-terminated UTF-16 string. SetWindowPos with
    // HWND_TOP only changes z-order and never moves/resizes the window.
    unsafe {
        let mut editor = FindWindowExW(
            parent,
            std::ptr::null_mut(),
            std::ptr::null(),
            wide.as_ptr(),
        );
        if editor.is_null() {
            let dpi = GetDpiForWindow(parent);
            let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
            let mut search = Search {
                width: (editor_size.0 as f32 * scale).round() as i32,
                height: (editor_size.1 as f32 * scale).round() as i32,
                found: std::ptr::null_mut(),
            };
            EnumChildWindows(
                parent,
                Some(find_candidate),
                &mut search as *mut Search as isize,
            );
            editor = search.found;
        }
        if editor.is_null() {
            log::warn!("could not find the plugin editor HWND to raise it above the shell");
            return;
        }
        SetWindowPos(
            editor,
            std::ptr::null_mut(), // HWND_TOP
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}
