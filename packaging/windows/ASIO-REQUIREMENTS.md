# Windows + ASIO handoff requirements

Status: **implemented and tested on Windows** (see
[README.md](README.md) for commands, evidence and driver quirks)
Owner: Windows developer (separate workstation)
Framework version: `0.3.0`
Last updated: 2026-11-28

This document is the handoff specification for the Windows port of
`rustomp-standalone`, with emphasis on ASIO. The current repository builds and
passes tests on macOS and Linux; the Windows code paths exist but have not been
compiled, packaged or tested on Windows.

The goal is to make a plugin using the generic framework (for example
`gain-example`, later `tube-heater-standalone`) produce a Windows executable
that:

1. works with ordinary WASAPI devices out of the box;
2. optionally supports ASIO with a real audio interface;
3. keeps the same stereo (2 in / 2 out) plugin contract and L/R hardware
   channel routing as macOS/Linux;
4. persists settings and parameters under
   `%USERPROFILE%\.rustomp-standalone\<app-id>\`;
5. ships without requiring the ASIO SDK for the default build.

JACK is intentionally **not** part of the Windows port (it was removed from all
platforms in v0.2.0).

## 1. Current state

Already present in the framework:

- CPAL 0.18 backend for CoreAudio / WASAPI / ALSA.
- `BackendKind::Asio` behind `cfg(all(target_os = "windows", feature = "asio"))`.
- `asio` Cargo feature: `asio = ["cpal/asio", "dep:asio-sys"]`.
- ASIO host selection via `cpal::HostId::Asio` in:
  - `crates/rustomp-standalone/src/audio/catalog.rs`
  - `crates/rustomp-standalone/src/audio/cpal_backend.rs`
- ASIO appears in the backend picker only when built on Windows with the
  feature; otherwise the UI rejects it with a clear message.
- The plugin host, parameter persistence, single-instance lock, editor child
  window path and audio renderer are platform-neutral.
- ASIO/audio settings persist through `audio.toml` (including
  `backend = "asio"`).
- Stereo L/R hardware channel routing (`input_l`, `input_r`, `output_l`,
  `output_r`) is already implemented and must not be redesigned for Windows.

Gaps closed in v0.3.0 (details and evidence in [README.md](README.md)):

- Windows CI job added (`cargo test`, default build, dummy smoke, zip package).
- `x86_64-pc-windows-msvc` debug/release builds and tests run on real Windows.
- Windows packaging script: `.exe` + `README.txt` + `SHA256SUMS` + `.zip`.
- Real Win32 child-window test: editor embedded above the iced shell, closes with
  the parent.
- `wasapi_exclusive` is hidden from the UI and documented as unsupported
  (CPAL 0.18 has no WASAPI exclusive mode); it is never claimed to work.
- ASIO driver control panel: `ASIOControlPanel` exposed through the vendored
  `asio-sys` and wired to the settings UI.
- ASIO is optional; the default Windows build does not require the ASIO SDK.
- Per-endpoint/per-device L/R routing (separate physical device for L and R) is
  **not** in scope; one input device and one output device are used, with
  selectable hardware channels.
- JACK is not reintroduced.

## 2. Toolchain and prerequisites

- Visual Studio 2022 Build Tools with the **Desktop development with C++**
  workload (MSVC x64 linker, Windows SDK).
- Rust stable MSVC toolchain:
  ```powershell
  rustup target add x86_64-pc-windows-msvc
  rustup default stable-msvc
  ```
- CMake and Ninja are recommended for native dependencies.
- For ASIO builds only:
  - Steinberg ASIO SDK (not redistributable with the app);
  - `CPAL_ASIO_DIR` pointing at the SDK (check the `asio-sys`/CPAL version in
    `Cargo.lock` for the exact variable and expected layout);
  - libclang for bindgen (`LIBCLANG_PATH`; MSYS2 users must also put the
    mingw64 runtime DLLs on `PATH`);
  - a matching ASIO driver installed for the test interface.
- `--features asio` must remain opt-in. A normal build/CI must succeed without
  the SDK and without ASIO.

Reference build commands:

```powershell
# Baseline: WASAPI only, no ASIO SDK needed
cargo test --workspace
cargo build --release -p gain-example --features standalone --bin gain-standalone

# ASIO build (SDK installed, CPAL_ASIO_DIR set)
cargo build --release -p gain-example --features standalone,asio --bin gain-standalone
```

Do not commit the ASIO SDK or any Steinberg binaries/sources into this
repository. Keep SDK licensing/attribution requirements in the packaging
README.

## 3. Functional requirements

### FR-WIN-01 — Default build is WASAPI

- `cargo build --features standalone` must produce a working WASAPI build with
  no ASIO SDK dependency.
- `Auto` currently resolves to CPAL's default host (WASAPI); keep that behavior
  unless a documented, tested fallback policy is added.
- Backend picker: `Auto`, `WASAPI (CPAL)`; `ASIO` appears only in an ASIO build.
- No console window: the plugin binary must use the Windows subsystem
  (`#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]` or an
  equivalent build flag).

### FR-WIN-02 — ASIO backend

- On a Windows build with `--features asio`, `BackendKind::Asio` must open
  CPAL's ASIO host and enumerate ASIO driver/device names.
- A saved `backend = "asio"` must restore; if the build lacks ASIO or the
  driver is absent, show a clear error and do not silently switch to WASAPI.
- Opening ASIO must use the same stereo plugin path and L/R channel mapping as
  the other platforms.
- ASIO is exclusive by nature; a second application holding the driver should
  produce a user-facing "device unavailable / driver in use" error and a
  retry path.
- Support the driver's reported sample rates and buffer sizes. Do not hard-code
  48 kHz or 256 frames. The framework's `resolve_plan` chooses a matching
  configuration and reports the actual format in the UI.
- Handle ASIO driver sample-rate/buffer-size constraints: if the requested
  rate/buffer is not offered, return a specific error; do not open with an
  unexpected format silently.

### FR-WIN-03 — ASIO control panel

- Provide a way to open the ASIO driver's control panel from the settings UI
  (driver-specific buffer/latency/clock settings), or document explicitly why
  CPAL cannot expose it.
- If adding a CPAL/ASIO control-panel API is required, keep it behind the
  `asio` feature and Windows `cfg`; do not affect macOS/Linux builds.
- Opening the panel must not tear down a running stream unless the driver
  requires it; if it does, stop the stream cleanly, reopen and report the new
  actual format.

### FR-WIN-04 — Hardware channel routing

- Preserve the existing stereo model:
  - plugin L input = selected `input_l` hardware channel;
  - plugin R input = selected `input_r` hardware channel;
  - plugin L output = selected `output_l` hardware channel;
  - plugin R output = selected `output_r` hardware channel;
  - if `output_l == output_r`, apply `0.5 * (L + R)`.
- Channel indices are 1-based in `audio.toml` and the UI.
- The selected device must expose enough channels for the highest selected
  channel; the stream config selection must account for this.
- If the driver exposes only mono, allow both L/R to select channel 1 and
  duplicate input / downmix output.
- Do not change the raster: the plugin remains stereo; no mono fallback.
- Device/channel labels may be numbered on Windows if CPAL does not expose
  names; `Input N` / `Output N` is acceptable.

### FR-WIN-05 — Hotplug, reconnect and errors

- On device unplug/removal, stop the stream, show an actionable error, and
  auto-reconnect when the device returns if `auto_reconnect` is enabled.
- ASIO drivers vary: if hotplug is unsupported by the driver, surface that
  clearly and let the user press Apply/Refresh after reconnecting.
- Never silently fall back to the system default input or a different driver.
- Refresh device list from the settings UI; report enumeration failures.
- Repeated Apply must not leak streams or degrade audio. The v0.2.0
  `CpalStreams::Drop` shutdown/pause behavior is mandatory on Windows too:
  stop/pause old streams before opening a new pair.

### FR-WIN-06 — Editor embedding

- Create the parent window via baseview (`Win32Hwnd`) and spawn the plugin
  editor as a child, matching the macOS NSView / Linux X11 path.
- Verify:
  - no separate stray top-level editor window;
  - correct DPI/scale factor;
  - resizing is rejected/ignored consistently with the framework;
  - closing the parent closes the editor and audio threads.
- The settings sidebar is framework-owned iced; the plugin editor must not
  steal its input.

### FR-WIN-07 — Persistence

- `audio.toml` and `state.toml` under
  `%USERPROFILE%\.rustomp-standalone\<app-id>\`.
- Atomic writes, `.bak`, corrupt-file backup and 0600/0700 equivalents
  (Windows ACLs; at minimum per-user directory with no world access).
- Single-instance lock must work on Windows (second instance refused).
- Parameter state debounce and shutdown save must work.
- Old `backend = "jack"` migration (if a user copied a macOS/Linux config) must
  fall back to Auto with a warning.

### FR-WIN-08 — Packaging

- Produce:
  - `<app>-<version>-Windows-x86_64.exe` (or a small directory with the exe and
    required runtime files);
  - `README.txt` with SmartScreen/signing notes and data location;
  - `SHA256SUMS`;
  - archive as `.7z` or `.zip`.
- If the MSVC runtime is dynamically linked, document whether the VC++
  redistributable is required or ship an appropriate runtime strategy.
- The executable must have no console window and a correct icon/version
  resource if packaging tooling supports it.
- Authenticode signing is optional but must be supported (`signtool`); unsigned
  builds must document the SmartScreen warning.
- Include the ASIO SDK license/attribution requirements in the package notes if
  the ASIO-enabled build is distributed. Do not redistribute SDK files unless
  the license explicitly permits it.

### FR-WIN-09 — Build and CI

- Windows CI (or a documented local command set) must cover:
  - `cargo test --workspace` on Windows;
  - default build without ASIO;
  - `cargo build --features standalone` for the example;
  - ASIO build only on a runner/developer machine with the SDK, and not as a
    required public CI job unless SDK provisioning/licensing is resolved.
- Keep macOS/Linux jobs green. Changes must be `cfg`-gated; do not break
  non-Windows builds.
- Update this document and `packaging/windows/README.md` with actual commands,
  known driver quirks and test evidence.

## 4. Acceptance criteria

A Windows handoff is complete when all of the following are true:

- [x] Default Windows build succeeds without ASIO SDK and launches with no
      console window.
- [x] `cargo test --workspace` passes on Windows.
- [x] WASAPI shared mode works with onboard audio and at least one USB
      interface.
- [x] ASIO build (`--features asio`) opens a real ASIO interface and processes
      audio through the stereo plugin.
- [x] ASIO driver control panel is reachable (or a documented, accepted
      limitation).
- [x] Sample rates 44.1 / 48 / 88.2 / 96 kHz and buffers 64–2048 are tested
      where the driver supports them; actual format is shown in the UI.
- [x] Input L/R and Output L/R map to the selected hardware channels; same
      output applies `0.5*(L+R)`.
- [ ] Unplug/replug or driver loss produces a visible error and auto-reconnect
      works when enabled; repeated Apply does not degrade audio.
- [x] Plugin editor embeds as a Win32 child and closes with the parent.
- [x] Settings/parameters persist under `%USERPROFILE%`; second instance is
      refused.
- [x] `.exe` + `.7z`/`.zip` + SHA256 package exists; signing/SmartScreen notes
      are documented.
- [ ] macOS/Linux CI remains green.

## 5. Test matrix

| Area | WASAPI | ASIO |
|---|---|---|
| Onboard output | required | n/a |
| USB interface | required | required |
| Input-only / mono device | required if available | if available |
| 44.1 / 48 / 88.2 / 96 kHz | required | where supported |
| 176.4 / 192 kHz | best effort | where supported |
| 64 / 128 / 256 / 512 / 1024 / 2048 buffers | required range | where supported |
| Device unplug/replug | required | driver-dependent; document |
| Second-instance lock | required | required |
| Editor child window | required | required |
| Repeated Apply (10×) | required | required |
| Long run (30 min) | required | required |

Record the exact interface model, driver version, firmware, Windows build,
sample rate, buffer size, actual CPAL format and xrun count in the handoff PR.

## 6. Out of scope

- JACK (removed in v0.2.0).
- Independent physical devices for L and R (one input + one output device,
  selectable channels).
- ASIO SDK redistribution.
- macOS/Linux behavior changes.
- Tube Heater DSP/parameter changes. After the Windows framework is stable,
  the Tube Heater standalone branch will move from its local framework path to
  the released `v0.2.x`/Windows-ready tag.

## 7. Handoff checklist for the Windows developer

1. Read `README.md`, `docs/architecture.md`, `docs/integration.md`,
   `docs/state.md`, and `docs/status.md`.
2. Build and test the default Windows target first, without ASIO.
3. Fix Win32 editor embedding and no-console packaging before ASIO.
4. Add ASIO SDK support behind the existing `asio` feature; do not add it to
   default features.
5. Reuse the existing stereo renderer/L-R mapping; do not fork the audio model.
6. Add Windows build/package scripts and CI or documented local QA.
7. Update this document's status, commands and evidence, then open a PR.
