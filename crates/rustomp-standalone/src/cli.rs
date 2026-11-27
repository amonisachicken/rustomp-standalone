// SPDX-License-Identifier: GPL-3.0-or-later

//! Minimal command line parser.
//!
//! The standalone app is a GUI product first, so the CLI is deliberately small:
//! backend override, headless QA mode, and reset switches. Unknown arguments are
//! a hard error instead of being ignored, so typos in CI scripts are visible.

use std::path::PathBuf;
use std::time::Duration;

use crate::settings::BackendKind;

#[derive(Clone, Debug, Default)]
pub(crate) struct Cli {
    /// Force a backend for this run (not persisted).
    pub backend: Option<BackendKind>,
    /// Run without a window and without touching the GUI.
    pub headless: bool,
    /// How long to run in headless mode before exiting normally.
    pub headless_seconds: Option<f32>,
    /// Delete `audio.toml` before loading it.
    pub reset_audio: bool,
    /// Delete `state.toml` before loading it.
    pub reset_params: bool,
    /// Allow a second instance (disables the single-instance lock).
    pub allow_multi: bool,
    /// Verbose console logging.
    pub verbose: bool,
    /// Override the per-app data directory (tests/QA only).
    pub data_dir: Option<PathBuf>,
    /// Print the diagnostic JSON once after the engine starts (headless QA).
    pub print_status: bool,
    /// Automatically close the GUI window after this many seconds (QA only).
    pub quit_after: Option<f32>,
}

impl Cli {
    pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Result<Self, String> {
        let mut cli = Cli::default();
        let mut args = args.into_iter().peekable();
        // Skip argv[0].
        let _ = args.next();

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--help" | "-h" => return Err(HELP.to_owned()),
                "--headless" => cli.headless = true,
                "--verbose" | "-v" => cli.verbose = true,
                "--reset-audio" => cli.reset_audio = true,
                "--reset-params" => cli.reset_params = true,
                "--allow-multi" => cli.allow_multi = true,
                "--print-status" => cli.print_status = true,
                "--quit-after" => {
                    let value = args
                        .next()
                        .ok_or_else(|| "--quit-after needs a value".to_owned())?;
                    let seconds: f32 = value
                        .parse()
                        .map_err(|_| format!("invalid --quit-after value {value:?}"))?;
                    if !(0.1..=86_400.0).contains(&seconds) {
                        return Err("--quit-after must be between 0.1 and 86400".to_owned());
                    }
                    cli.quit_after = Some(seconds);
                }
                "--backend" => {
                    let value = args.next().ok_or_else(|| {
                        "--backend needs a value (auto|cpal|jack|asio|dummy)".to_owned()
                    })?;
                    cli.backend = Some(parse_backend(&value)?);
                }
                "--seconds" => {
                    let value = args
                        .next()
                        .ok_or_else(|| "--seconds needs a value".to_owned())?;
                    let seconds: f32 = value
                        .parse()
                        .map_err(|_| format!("invalid --seconds value {value:?}"))?;
                    if !(0.1..=86_400.0).contains(&seconds) {
                        return Err("--seconds must be between 0.1 and 86400".to_owned());
                    }
                    cli.headless_seconds = Some(seconds);
                    cli.headless = true;
                }
                "--data-dir" => {
                    let value = args
                        .next()
                        .ok_or_else(|| "--data-dir needs a path".to_owned())?;
                    cli.data_dir = Some(PathBuf::from(value));
                }
                other if other.starts_with("--backend=") => {
                    cli.backend = Some(parse_backend(&other["--backend=".len()..])?);
                }
                other if other.starts_with("--seconds=") => {
                    let value = &other["--seconds=".len()..];
                    let seconds: f32 = value
                        .parse()
                        .map_err(|_| format!("invalid --seconds value {value:?}"))?;
                    cli.headless_seconds = Some(seconds);
                    cli.headless = true;
                }
                other => return Err(format!("unknown argument {other:?}\n\n{HELP}")),
            }
        }

        Ok(cli)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn headless_duration(&self) -> Option<Duration> {
        self.headless_seconds.map(Duration::from_secs_f32)
    }
}

fn parse_backend(value: &str) -> Result<BackendKind, String> {
    match value {
        "auto" => Ok(BackendKind::Auto),
        "cpal" | "platform" => Ok(BackendKind::Cpal),
        "jack" => Ok(BackendKind::Jack),
        "asio" => Ok(BackendKind::Asio),
        "dummy" => Ok(BackendKind::Dummy),
        other => Err(format!(
            "unknown backend {other:?} (expected auto, cpal, jack, asio or dummy)"
        )),
    }
}

const HELP: &str = "\
rustomp-standalone — standalone host for nih-plug effects

USAGE:
    <app> [OPTIONS]

OPTIONS:
    --backend <auto|cpal|jack|asio|dummy>   Override the audio backend for this run
    --headless                              Run without a window (QA/CI)
    --seconds <SECONDS>                     Exit automatically after N seconds (implies --headless)
    --reset-audio                           Ignore and delete audio.toml before starting
    --reset-params                          Ignore and delete state.toml before starting
    --data-dir <PATH>                       Override the per-app data directory (QA only)
    --allow-multi                           Do not take the single-instance lock
    --print-status                          Print a status JSON line when the engine starts
    --quit-after <SECONDS>                  Close the GUI automatically (QA only)
    --verbose                               Verbose console logging
    -h, --help                              Show this help

DATA:
    $HOME/.rustomp-standalone/<app_id>/audio.toml
    $HOME/.rustomp-standalone/<app_id>/state.toml
    $HOME/.rustomp-standalone/<app_id>/logs/standalone.log
";

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, String> {
        Cli::parse(std::iter::once("app".to_owned()).chain(args.iter().map(|a| (*a).to_owned())))
    }

    #[test]
    fn parses_backend_and_seconds() {
        let cli = parse(&["--backend", "dummy", "--seconds", "2.5"]).unwrap();
        assert_eq!(cli.backend, Some(BackendKind::Dummy));
        assert!(cli.headless);
        assert_eq!(cli.headless_duration(), Some(Duration::from_secs_f32(2.5)));
    }

    #[test]
    fn rejects_unknown_backend() {
        assert!(parse(&["--backend", "wasapi"]).is_err());
    }

    #[test]
    fn rejects_unknown_argument() {
        assert!(parse(&["--window-size", "1"]).is_err());
    }

    #[test]
    fn inline_values_work() {
        let cli = parse(&["--backend=jack", "--seconds=1"]).unwrap();
        assert_eq!(cli.backend, Some(BackendKind::Jack));
        assert_eq!(cli.headless_seconds, Some(1.0));
    }
}
