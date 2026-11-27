// SPDX-License-Identifier: GPL-3.0-or-later

//! Per-application paths and small filesystem helpers.
//!
//! Everything the host writes lives under
//! `$HOME/.rustomp-standalone/<app_id>/` (Windows: `%USERPROFILE%`), with the
//! base directory mode 0700 and files 0600 on Unix. No plugin directories are
//! ever touched.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Resolved paths for one standalone application.
#[derive(Clone, Debug)]
pub struct AppPaths {
    /// `~/.rustomp-standalone/<app_id>/`
    pub base: PathBuf,
    /// `base/audio.toml`
    pub audio: PathBuf,
    /// `base/state.toml`
    pub state: PathBuf,
    /// `base/logs/`
    pub logs: PathBuf,
    /// `base/.lock` (single-instance advisory lock)
    pub lock: PathBuf,
    /// `base/logs/standalone.log`
    pub log_file: PathBuf,
}

impl AppPaths {
    /// Resolve the paths for an app id without creating anything.
    ///
    /// The `RUSTOM_STANDALONE_DIR` environment variable overrides the full base
    /// directory (used by tests and `--data-dir`).
    pub fn for_app(app_id: &str) -> Result<Self> {
        let base = match std::env::var_os("RUSTOM_STANDALONE_DIR") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => {
                let home = home_dir().context(
                    "could not determine the user home directory (HOME/USERPROFILE is unset)",
                )?;
                home.join(".rustomp-standalone").join(app_id)
            }
        };

        Ok(Self::from_base(base))
    }

    /// Use an explicit base directory. The directory is created by [`Self::ensure`].
    pub fn from_base(base: impl Into<PathBuf>) -> Self {
        let base = base.into();
        Self {
            audio: base.join("audio.toml"),
            state: base.join("state.toml"),
            logs: base.join("logs"),
            lock: base.join(".lock"),
            log_file: base.join("logs").join("standalone.log"),
            base,
        }
    }

    /// Create the directory tree with the documented permissions.
    pub fn ensure(&self) -> Result<()> {
        fs::create_dir_all(&self.base).with_context(|| {
            format!(
                "could not create the data directory {}",
                self.base.display()
            )
        })?;
        fs::create_dir_all(&self.logs).with_context(|| {
            format!("could not create the log directory {}", self.logs.display())
        })?;
        restrict_dir_permissions(&self.base);
        restrict_dir_permissions(&self.logs);
        Ok(())
    }

    /// Human-readable directory used in diagnostics.
    pub fn display_base(&self) -> String {
        self.base.display().to_string()
    }
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .or_else(|| {
                let drive = std::env::var_os("HOMEDRIVE")?;
                let path = std::env::var_os("HOMEPATH")?;
                Some(PathBuf::from(drive).join(path))
            })
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

#[cfg(unix)]
fn restrict_dir_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn restrict_dir_permissions(_path: &Path) {}

/// Restrict a file to the current user (0600) where the platform supports it.
pub fn restrict_file_permissions(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Write `bytes` to `path` atomically:
///
/// 1. write a sibling temporary file and `sync_all()` it;
/// 2. copy the previous file to `<name>.bak` (if it exists);
/// 3. rename the temporary file over the target.
///
/// The rename is atomic on the same filesystem; a crash before it leaves the old
/// file (and `.bak`) intact. The temporary file is removed on failure.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .context("internal error: state file has no parent directory")?;
    fs::create_dir_all(parent).with_context(|| format!("could not create {}", parent.display()))?;

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("internal error: invalid state file name")?;
    let unique = format!(
        ".{file_name}.tmp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    );
    let tmp = parent.join(unique);

    let write_result = (|| -> Result<()> {
        let mut file = fs::File::create(&tmp)
            .with_context(|| format!("could not create {}", tmp.display()))?;
        file.write_all(bytes)
            .with_context(|| format!("could not write {}", tmp.display()))?;
        file.sync_all()
            .with_context(|| format!("could not flush {}", tmp.display()))?;
        drop(file);
        restrict_file_permissions(&tmp).ok();

        if path.exists() {
            let backup = path.with_extension(format!(
                "{}.bak",
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .unwrap_or_default()
            ));
            // Best effort: the .bak is a convenience, never the source of truth.
            let _ = fs::copy(path, &backup);
            restrict_file_permissions(&backup).ok();
        }

        fs::rename(&tmp, path).with_context(|| {
            format!("could not replace {} with the new contents", path.display())
        })?;
        restrict_file_permissions(path).ok();
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_result
}

/// Serialize a value to pretty TOML and write it atomically.
pub fn write_toml<T: serde::Serialize>(path: &Path, value: &T) -> Result<()> {
    let text = toml::to_string_pretty(value).context("could not serialize TOML")?;
    atomic_write(path, text.as_bytes())
}

/// Read a TOML file into a string, returning `None` if it does not exist.
pub fn read_toml_text(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("could not read {}", path.display())),
    }
}

/// Rename a corrupt file out of the way. Returns the new path.
pub fn backup_corrupt(path: &Path, reason: &str) -> Result<PathBuf> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut backup = path.with_extension(format!(
        "{}.corrupt-{stamp}",
        path.extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
    ));
    let mut counter = 1;
    while backup.exists() {
        backup = path.with_extension(format!(
            "{}.corrupt-{stamp}-{counter}",
            path.extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or_default()
        ));
        counter += 1;
    }
    fs::rename(path, &backup).with_context(|| {
        format!(
            "could not move the corrupt file {} to {} ({reason})",
            path.display(),
            backup.display()
        )
    })?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_creates_backup_and_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audio.toml");
        atomic_write(&path, b"one").unwrap();
        atomic_write(&path, b"two").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        let backup = dir.path().join("audio.toml.bak");
        assert_eq!(fs::read_to_string(&backup).unwrap(), "one");
    }

    #[test]
    fn corrupt_backup_is_unique() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.toml");
        fs::write(&path, b"broken").unwrap();
        let first = backup_corrupt(&path, "test").unwrap();
        assert!(first.exists());
        assert!(!path.exists());
        fs::write(&path, b"broken again").unwrap();
        let second = backup_corrupt(&path, "test").unwrap();
        assert_ne!(first, second);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_reports_a_read_only_directory() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let read_only = dir.path().join("read-only");
        fs::create_dir(&read_only).unwrap();
        fs::set_permissions(&read_only, fs::Permissions::from_mode(0o500)).unwrap();
        let result = atomic_write(&read_only.join("state.toml"), b"x");
        fs::set_permissions(&read_only, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            result.is_err(),
            "writing into a read-only directory must fail, not be silently ignored"
        );
    }

    #[cfg(unix)]
    #[test]
    fn ensure_uses_private_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("app");
        let paths = AppPaths::from_base(&base);
        paths.ensure().unwrap();
        let mode = fs::metadata(paths.base).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }
}
