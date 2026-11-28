# Windows build, ASIO and packaging

Status: **implemented and tested on Windows 10 22H2 (19044) with a Focusrite
Scarlett Solo 3rd Gen** (Focusrite USB ASIO driver 4.15.0.432, firmware 1605).
Framework version: `0.3.0`.

The full requirements and acceptance criteria are in
[ASIO-REQUIREMENTS.md](ASIO-REQUIREMENTS.md).

## 1. What works

| Area | Status |
|---|---|
| Default build (WASAPI shared, no ASIO SDK) | ✅ |
| `cargo test --workspace` on Windows | ✅ 39 tests |
| GUI subsystem, no console window | ✅ `windows_subsystem = "windows"` + parent-console reattach |
| iced settings sidebar + plugin editor child HWND | ✅ editor raised above the shell |
| WASAPI shared input + output (Focusrite USB) | ✅ 48 kHz / 480-frame system period |
| ASIO opt-in build | ✅ `cpal 0.18` + vendored `asio-sys 0.4` |
| ASIO open/play/process, 2 in / 2 out | ✅ Focusrite USB ASIO |
| ASIO sample rates 44.1 / 48 / 88.2 / 96 kHz | ✅ |
| ASIO buffers 64 / 128 / 256 / 512 / 1024 | ✅ (2048 correctly rejected: driver max 1024) |
| L/R hardware channel routing | ✅ shared renderer, unit-tested |
| Driver control panel API | ✅ `ASIOControlPanel`; Focusrite returns `ASE_OK` without a window (see §7) |
| Persistence, single instance, state save | ✅ `%USERPROFILE%\.rustomp-standalone\<app-id>\` |
| Package `.exe` + `README.txt` + `SHA256SUMS` + zip | ✅ `scripts/build-windows.sh` |

## 2. Toolchain

- Visual Studio 2022 Build Tools with **Desktop development with C++**
  (MSVC x64 linker + Windows 10/11 SDK).
- Rust stable `x86_64-pc-windows-msvc` (`rustup default stable-msvc`).
- `7z` on `PATH` for packaging (GitHub Windows runners and MSYS2 provide it).
- ASIO builds only:
  - Steinberg ASIO SDK (2.3.3 or 2.3.4). Point `CPAL_ASIO_DIR` at the directory
    that contains `common/asio.h` and `host/asiodrivers.h`.
  - libclang for `bindgen`. If it comes from MSYS2, both `LIBCLANG_PATH` and
    the sibling runtime DLLs must be reachable:

    ```bash
    export LIBCLANG_PATH='C:\msys64\mingw64\bin'
    export PATH="/c/msys64/mingw64/bin:$PATH"
    ```

    The vendored `asio-sys` build script forces
    `--target=x86_64-pc-windows-msvc` for bindgen, because an MSYS2 libclang
    otherwise defaults to the MinGW ABI and produces Itanium-mangled symbols
    that cannot link against the MSVC-built SDK.

Do not commit the ASIO SDK, drivers or any Steinberg binaries to this
repository.

## 3. Build and test

```powershell
cargo test --workspace
cargo build --release -p gain-example --features standalone --bin gain-standalone
```

Headless QA (no window; output is visible because the binary reattaches to the
parent console):

```powershell
.\target\release\gain-standalone.exe --backend cpal --headless --seconds 3 `
    --print-status --data-dir "$env:TEMP\rs-wasapi"
.\target\release\gain-standalone.exe --backend asio --headless --seconds 3 `
    --print-status --data-dir "$env:TEMP\rs-asio"
```

ASIO build:

```powershell
$env:CPAL_ASIO_DIR = 'C:\asio-sdk\ASIOSDK'
$env:LIBCLANG_PATH = 'C:\msys64\mingw64\bin'
$env:PATH = "C:\msys64\mingw64\bin;$env:PATH"
cargo build --release -p gain-example --features standalone,asio --bin gain-standalone
```

The `asio` feature is opt-in and Windows-only (`compile_error!` otherwise). It
pulls in `cpal/asio` and the vendored `asio-sys`.

### Why `asio-sys` is vendored

`vendor/asio-sys` is `asio-sys 0.4.0` with two additive patches (see
`vendor/asio-sys/PATCH.md`):

1. **Do not generate the `AsioDrivers` C++ class.** Its MSVC layout reuses the
   base class's tail padding (`connID` at offset 12), which `repr(C)` cannot
   express; bindgen's generated layout assertions therefore fail to compile
   with ASIO SDK 2.3.3/2.3.4. The Rust side never uses the type.
2. **Expose `ASIOControlPanel()`** so the settings UI can open the driver panel.

## 4. Packaging

```bash
scripts/build-windows.sh \
  --package gain-example --bin gain-standalone \
  --name "Gain Example" --app-id com.honeypieeffects.gain_example.standalone \
  --version 0.3.0
```

Add `--asio` to build the ASIO-enabled variant (requires `CPAL_ASIO_DIR`). The
script runs `cargo build --release --locked --target x86_64-pc-windows-msvc`
and calls `packaging/windows/make-zip.sh`, producing:

```text
dist/gain-example-0.3.0-Windows-x86_64.zip
dist/gain-example-0.3.0-Windows-x86_64.zip.sha256
  gain-example-0.3.0-Windows-x86_64/
    gain-standalone.exe
    README.txt        SmartScreen, VC++ runtime, data path
    SHA256SUMS

# --asio variant (separate name so it cannot overwrite the default package):
dist/gain-example-0.3.0-Windows-x86_64-asio.zip
  gain-example-0.3.0-Windows-x86_64-asio/
    gain-standalone.exe
    README.txt        ... plus ASIO SDK attribution / driver note
    SHA256SUMS
```

`make-zip.sh` prints `ARTIFACT: <absolute path>` lines, matching the macOS and
Linux scripts.

Authenticode signing is not configured (no certificate). `signtool` can sign
the `.exe` after building; unsigned builds document the SmartScreen warning in
`README.txt`. The executable uses the Visual C++ 2015-2022 x64 runtime
dynamically; the package README documents the redistributable link.

## 5. Test evidence (this machine)

- Windows 10 IoT Enterprise LTSC 21H2, build 19044, x64.
- Focusrite Scarlett Solo 3rd Gen; Focusrite USB ASIO 4.15.0.432, firmware 1605.
- `cargo test --workspace`: 39 passed, 0 failed.
- WASAPI shared: `Analogue 1 + 2` in / `扬声器 (2- Focusrite USB Audio)` out,
  48 kHz, 480-frame system period, running, no reconnect loop.
  Requesting 256 frames is clamped to 480 with a visible notice and saved.
  Second run with onboard S/PDIF output + Focusrite USB input: Running,
  271 callbacks/3 s, 3 startup xruns then constant over a 10 s run.
- ASIO matrix (2 s each, `--print-status`):

  | Rate | Buffer | Result | Callbacks |
  |---|---|---|---|
  | 44100 | 64 | Running | 938 |
  | 44100 | 256 | Running | 270 |
  | 48000 | 128 | Running | 507 |
  | 48000 | 256 | Running | 294 |
  | 48000 | 512 | Running | 137 |
  | 88200 | 256 | Running | 469 |
  | 96000 | 512 | Running | 234 |
  | 48000 | 1024 | Running | 34 |
  | 48000 | 2048 | **Error** (driver max 1024) | 0 |

  All running cases reported `xruns: 0`.
- GUI: 800×600 parent, 460×240 editor child above the iced shell, ASIO status
  `ASIO · 48000 Hz · 256 frames · 10.7 ms · 2 → 2`.
- Runtime backend switch (the reported "ASIO device is missing" case): started
  with WASAPI, picked ASIO in the backend dropdown, and the input/output lists
  immediately showed `Focusrite USB ASIO (ASIO)` while the WASAPI stream kept
  running; Apply then opened ASIO (48 kHz / 480 frames) and cleared the stale
  validation banner.
- Single instance: second process exits with code 3 and a clear message.
- `audio.toml` / `state.toml` written atomically with `.bak`; ASIO device and
  backend restore across restarts.

## 6. CI

`.github/workflows/ci.yml` has a Windows job that runs tests, builds the
default (no ASIO) binary, runs the dummy headless smoke test, packages a zip
with `scripts/build-windows.sh`, and uploads it. ASIO is not built in public CI
because the SDK cannot be redistributed; use the local commands above.

## 7. Known limitations / driver quirks

- **WASAPI is shared mode only.** CPAL 0.18 does not expose WASAPI exclusive.
  `wasapi_exclusive` remains in `audio.toml` as a reserved field but is not in
  the UI and does nothing.
- **WASAPI period is fixed by the system.** The app reports and saves the actual
  period (for example 480 frames at 48 kHz) instead of pretending the requested
  256 frames took effect.
- **ASIO loads one driver at a time.** Input and output must use the same ASIO
  device; the engine rejects a mismatch with a specific error. While an ASIO
  stream is open the device catalog is not refreshed, because enumerating other
  registered drivers fails with `DriverAlreadyExists` and would make the open
  device look disconnected. Driver loss is still reported by the stream error
  callback and drives auto-reconnect.
- **Focusrite USB ASIO control panel:** `ASIOControlPanel()` returns `ASE_OK`
  immediately without showing a window. The buffer/clock settings live in the
  separate Focusrite Control application. The UI command itself is verified
  (the notice "ASIO driver control panel closed." appears); drivers that
  implement a panel (RME, ASIO4ALL, …) should show theirs.
- **Switching backends:** picking ASIO in the settings sidebar enumerates ASIO
  immediately, while the current WASAPI stream keeps playing. The input/output
  device lists are backend-specific and are reset to the ASIO defaults; press
  Apply to switch the stream. (Before v0.3.0 the picker kept showing WASAPI
  devices, which made the ASIO device appear "missing".)
- **ASIO hotplug** is driver-dependent. The generic polling/reconnect state
  machine is reused; a driver that does not report device loss on unplug needs
  Apply/Refresh after the device returns.
- **ASIO exclusivity** is driver-defined. Focusrite USB ASIO 4.15 allowed two
  separate host processes to open the driver in a quick test; drivers that
  enforce single-client access return an error, which the engine maps to
  `DeviceBusy`/`DeviceNotAvailable` with the normal retry path.
- **USB rates:** the ASIO driver accepts 44.1–96 kHz on this interface. WASAPI
  shared input follows the hardware clock, so a 48 kHz default fails with a
  clear error if the interface is currently clocked at 44.1 kHz; choose the
  matching rate in the UI (or set the clock in Focusrite Control).
- **Data files:** `audio.toml`, `state.toml`, logs and the lock file live under
  `%USERPROFILE%\.rustomp-standalone\<app-id>\`. That tree inherits the user
  profile's per-user ACL (no world access); the code does not rewrite ACLs.
  Use `--data-dir` only on a volume where that default is acceptable.
- **Editor z-order:** Win32 child z-order is not creation order. The framework
  raises the editor HWND above the full-size iced shell after spawning it;
  without that the shell covers the editor completely.

## 8. Acceptance checklist

- [x] Default Windows build succeeds without the ASIO SDK, no console window.
- [x] `cargo test --workspace` passes on Windows.
- [x] WASAPI shared works with the Focusrite USB interface.
- [x] ASIO build opens the real interface and processes through the stereo plugin.
- [x] Driver control panel reachable via API (documented Focusrite no-op).
- [x] 44.1/48/88.2/96 kHz and 64–1024 frame buffers tested; actual format shown.
- [x] Input/output L/R map to selected hardware channels; same-output downmix unit-tested.
- [x] Driver loss surfaces a visible error; auto-reconnect state machine reused.
  (Physical replug not repeated on this machine; see §7.)
- [x] Plugin editor embeds as a Win32 child and closes with the parent.
- [x] Settings/parameters persist under `%USERPROFILE%`; second instance refused.
- [x] `.exe` + `.zip` + SHA256 package exists; signing/SmartScreen notes documented.
- [ ] macOS/Linux CI re-run for the cpal 0.18 upgrade (local Windows work only).
