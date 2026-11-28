# Windows packaging — handoff

See **[ASIO-REQUIREMENTS.md](ASIO-REQUIREMENTS.md)** for the full Windows/ASIO
specification and acceptance criteria.

Windows is intentionally **out of scope for the first implementation round**
(another developer owns it). The framework code itself is platform-neutral: CPAL
maps to WASAPI and the editor embedding path handles `Win32Hwnd`, but none of it
has been built or tested on Windows yet.

## What the Windows owner needs to implement

1. **Build**: `cargo build --release --target x86_64-pc-windows-msvc -p <plugin>
   --features standalone`. The standalone binary must be built with the
   `windows` subsystem so no console window appears:
   `#![windows_subsystem = "windows"]` behind `#[cfg(target_os = "windows")]`.
2. **ASIO (optional feature)**: build with `--features asio`, requires the ASIO
   SDK (`ASIO_SDK_DIR` / `CPAL_ASIO_DIR` as documented by `asio-sys`) and the
   `cpal/asio` feature already wired through `BackendKind::Asio`. The default
   build must not require the SDK (FR-60). Verify at least one real interface
   (FR-65) and the driver control panel (FR-62/FR-17).
3. **Bundle**: single `*.exe` + `README.txt` + `SHA256SUMS`, compressed as
   `7z` or `zip`. Optional Authenticode signing (`signtool`). The exe must keep
   per-user data in `%USERPROFILE%\.rustomp-standalone\<app-id>\`.
4. **Verify**:
   - WASAPI shared mode with the onboard device and one USB interface.
   - Sample rates 44.1/48/88.2/96/176.4/192 kHz and buffers 64–2048.
   - Unplug/replug the USB interface; the UI must show the error within 2 s and
     reconnect when it returns (auto-reconnect enabled).
   - Editor embedding in a Win32 child HWND: the framework creates the parent
     HWND via baseview and spawns the plugin editor as a child.
   - No console flash, microphone permission not applicable, SmartScreen
     warning documented.

The macOS (`packaging/macos/make-app.sh`) and Linux
(`packaging/linux/make-tar.sh`) scripts are the reference for the artifact
layout and the `ARTIFACT:` output convention.
