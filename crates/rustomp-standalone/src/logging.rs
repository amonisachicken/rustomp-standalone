// SPDX-License-Identifier: GPL-3.0-or-later

//! File + console logging.
//!
//! Logs live in `~/.rustomp-standalone/<app_id>/logs/standalone.log`, rotate at
//! 5 MiB and are the first thing to ask for in a bug report. Audio samples are
//! never logged.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::OnceLock;

use chrono::Local;
use log::{Level, LevelFilter, Log, Metadata, Record};

use crate::paths::AppPaths;

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();

struct FileLogger {
    file: Mutex<File>,
    level: LevelFilter,
    console: bool,
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= self.level
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let now = Local::now();
        let target = record.target();
        let line = format!(
            "{} {:<5} [{}] {}\n",
            now.format("%Y-%m-%d %H:%M:%S%.3f"),
            record.level(),
            target,
            record.args()
        );

        if let Ok(mut file) = self.file.lock() {
            let _ = file.write_all(line.as_bytes());
        }

        let show_console = self.console || record.level() <= Level::Warn;
        if show_console {
            let mut stderr = io::stderr().lock();
            let _ = stderr.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {
        if let Ok(mut file) = self.file.lock() {
            let _ = file.flush();
        }
    }
}

/// Install the process logger writing into `paths.logs`.
///
/// Safe to call more than once (later calls are ignored). Returns the log file
/// path so diagnostics can include it.
pub(crate) fn init(paths: &AppPaths, verbose: bool) -> PathBuf {
    let log_file = paths.log_file.clone();
    let _ = LOG_PATH.set(log_file.clone());

    let _ = paths.ensure();
    rotate_if_needed(&log_file);

    let file = OpenOptions::new().create(true).append(true).open(&log_file);

    let level = if verbose {
        LevelFilter::Debug
    } else {
        LevelFilter::Info
    };

    if let Ok(file) = file {
        let logger = FileLogger {
            file: Mutex::new(file),
            level,
            console: verbose,
        };
        // `set_boxed_logger` fails when a logger is already installed; that is fine.
        if log::set_boxed_logger(Box::new(logger)).is_ok() {
            log::set_max_level(level);
        }
    } else {
        // Fall back to a stderr-only logger so the app still starts.
        let logger = FileLogger {
            file: Mutex::new(
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(std::env::temp_dir().join("rustomp-standalone.log"))
                    .unwrap_or_else(|_| {
                        File::create(std::env::temp_dir().join("rustomp-standalone.log"))
                            .expect("log file")
                    }),
            ),
            level,
            console: true,
        };
        if log::set_boxed_logger(Box::new(logger)).is_ok() {
            log::set_max_level(level);
        }
    }

    install_panic_hook();
    log_file
}

fn rotate_if_needed(path: &Path) {
    let Ok(metadata) = fs::metadata(path) else {
        return;
    };
    if metadata.len() <= MAX_LOG_BYTES {
        return;
    }
    let rotated = path.with_extension("log.1");
    let _ = fs::remove_file(&rotated);
    let _ = fs::rename(path, &rotated);
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|location| format!("{}:{}", location.file(), location.line()))
            .unwrap_or_else(|| "unknown location".to_owned());
        log::error!("panic at {location}: {info}");
        previous(info);
    }));
}

/// Header used by the "copy diagnostics" action.
pub(crate) fn diagnostics_header(info: &crate::AppInfo, paths: &AppPaths) -> String {
    format!(
        "{} {} ({})\napp_id: {}\nhost: {} {}\nprofile: {}\ndata: {}\nlog: {}\n",
        info.name,
        info.version,
        info.vendor,
        info.app_id,
        std::env::consts::OS,
        std::env::consts::ARCH,
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        paths.display_base(),
        paths.log_file.display(),
    )
}
