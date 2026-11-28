# vendored `asio-sys` 0.4.0

Upstream: <https://github.com/RustAudio/cpal> (`asio-sys` crate, Apache-2.0).
Only the changes below are ours; the rest is the published 0.4.0 source.

## 1. Do not generate the `AsioDrivers` binding

`build.rs` no longer allowlists `AsioDrivers`. That class inherits
`AsioDriverList`; with the MSVC C++ ABI the derived `connID` member reuses the
base's tail padding (offset 12), while a Rust `repr(C)` struct places it at 16.
bindgen 0.72 emits compile-time layout assertions, so the generated file fails
to compile with ASIO SDK 2.3.3/2.3.4 on `x86_64-pc-windows-msvc`. The Rust side
never touches the type — only `asio-link/helpers.cpp` instantiates it — so
omitting it is safe.

## 2. Expose `ASIOControlPanel()`

`build.rs` allowlists `ASIOControlPanel` and `src/bindings/mod.rs` adds:

```rust
pub fn show_control_panel() -> Result<(), AsioError>
```

This calls the ASIO SDK's global wrapper and opens the driver's own control
panel. It is a no-op with `ASE_OK` for drivers that delegate their settings to
a separate application (Focusrite USB ASIO does this).

## 3. Force the MSVC target for bindgen

`build.rs` passes `--target=x86_64-pc-windows-msvc` to clang. When `libclang`
comes from an MSYS2/mingw LLVM installation it otherwise defaults to the
`windows-gnu` target and mangles the SDK's C++ symbols with the Itanium ABI;
those cannot link against the MSVC-built `libasio.a`.

## Updating

When bumping `asio-sys`, re-apply the three edits above and re-run the ASIO
build and matrix in `packaging/windows/README.md`.
