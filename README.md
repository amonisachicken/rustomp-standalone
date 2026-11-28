# rustomp-standalone

**给 rustomp / nih-plug 插件用的通用 standalone 宿主。**
一个插件只加一个 feature 和一个 10 行的 `main.rs`，就能得到一个带音频设备设置、参数自动恢复、设备热插拔/错误提示的独立 app。

![Gain Example standalone on Linux](docs/assets/standalone-gain-linux.png)

> 上图：框架自己的 iced 设置栏（右）+ 插件自己的 iced editor（左上）在**同一个原生父窗口**里。Linux / X11，Xvfb 截图。

![Gain Example standalone on Windows with ASIO](docs/assets/standalone-gain-windows-asio.png)

> 上图：Windows 10 + Focusrite Scarlett Solo 3rd Gen。运行中从 WASAPI 切到 ASIO：
> 设备列表立即出现 Focusrite USB ASIO，Apply 后状态栏为 ASIO · 48000 Hz · 480 帧。
> 左侧插件 editor 是 Win32 child HWND，已显式置于 iced shell 之上。

---

## 当前状态

| 项 | 状态 |
|---|---|
| 通用 `run<P: Plugin>` / `AppInfo` | ✅ |
| 框架设置 UI（iced 0.14，设备/L&R 路由/采样率/buffer/延迟/xrun） | ✅ 强制 stereo；L/R 独立硬件通道 |
| 插件 editor 嵌入（baseview child view） | ✅ macOS（NSView）/ Linux（X11 child）/ Windows（Win32 child，置顶于 shell） |
| CPAL 后端（CoreAudio / ALSA / WASAPI / ASIO） | ✅ macOS CoreAudio、Windows WASAPI+ASIO 实测；Linux 编译 + 设备错误路径 |
| Dummy 测试后端（仅 `--backend dummy`） | ✅ |
| `audio.toml` / `state.toml`（原子写、`.bak`、损坏回退、0600/0700） | ✅ 单测 + 端到端 |
| 参数去抖保存 / 退出保存 / 恢复 | ✅ |
| 单实例（文件锁，第二个实例明确拒绝） | ✅ 无头路径实测；拒绝窗口为 iced UI |
| 设备轮询 / 丢失 / 自动重连状态机 | ✅ 代码 + mock/逻辑测试；真实 USB 拔插待手工矩阵 |
| ASIO（Windows，可选 feature） | ✅ Windows 本机 Scarlett Solo 3rd Gen 实测：44.1/48/88.2/96 kHz、64–1024 帧、输入/输出同驱动、控制面板 API |
| macOS `.app` universal 打包 | ✅ 本机 x86_64+arm64 lipo 产物 + tar.gz |
| Linux tar.gz / `.desktop` / install.sh | ✅ Docker 脚本 |
| Windows exe/zip + SHA256SUMS | ✅ `scripts/build-windows.sh`；本机 MSVC 实测 |
| macOS 公证 / Windows Authenticode | ❌ 无 Developer ID；见打包文档 |

详细能力、验证记录与限制见 **[docs/status.md](docs/status.md)**。

---

## 为什么不是 `nih_export_standalone`

nih-plug 自带的 standalone 很适合“快速看一眼 GUI”，但不适合作为产品：

- 默认不连输入，必须手工 `--input-device`；
- 没有设备设置 UI、没有热插拔、没有面向用户的错误；
- macOS/Windows 用旧版 baseview，与本项目编辑器使用的打过 macOS 12 补丁的 baseview 0.4.2 不是同一套；
- 失败时倾向静默回退 dummy。

rustomp-standalone 自己实现宿主循环和音频后端，同时**复用插件现有的 nih-plug editor**。见 [ADR-0001](docs/adr/0001-ui-and-event-loop.md)。

---

## 架构一览

```text
┌──────────────────────────────────────────────────────────────┐
│ baseview parent window (framework owns the NSWindow/X11 win) │
│  ┌───────────────────────────────┬─────────────────────────┐ │
│  │ plugin editor child window    │ iced shell child window │ │
│  │ (nih_plug::Editor::spawn)     │ settings + status bar   │ │
│  │ 460×240 … 1024×640            │ 340 px sidebar          │ │
│  └───────────────────────────────┴─────────────────────────┘ │
└──────────────────────────────────────────────────────────────┘
        ▲ one NSApplication run loop (macOS) / per-window
          baseview threads (X11). No second winit/eframe loop.
```

音频侧：

```text
CPAL input stream ──rtrb ring──► output callback ──► plugin.process()
                                      │
GUI (iced shell) ──lock-free queue──► 参数变更在 block 边界应用
control thread   ──commands──────► open/close/restart streams, hotplug, state.toml
```

细节见 [docs/architecture.md](docs/architecture.md)。

---

## 在插件里接入

### 1. 给插件 workspace 打上 nih-plug 的 additive patch

宿主需要从 crate 外设置参数；上游 `ParamPtr` 的 setter 是 `pub(crate)`。仓库提供了一个
**只增加可见性、不改行为** 的 nih-plug fork：

```toml
# 插件 workspace 的 Cargo.toml（根）
[patch."https://github.com/robbert-vdh/nih-plug.git"]
nih_plug = { git = "https://github.com/amonisachicken/nih-plug.git", rev = "9d988faaed8c62b7f54bd98d52ca8cdf862cb788" }
```

为什么必须这样做、改了哪几行，见 [ADR-0002](docs/adr/0002-nih-plug-param-patch.md)。

### 2. `plugin/Cargo.toml` 加 feature + bin

```toml
[features]
standalone = ["dep:rustomp-standalone"]

[dependencies]
rustomp-standalone = { git = "https://github.com/amonisachicken/rustomp-standalone", tag = "v0.3.0", optional = true }

[[bin]]
name = "tube-heater-standalone"
path = "src/bin/standalone.rs"
required-features = ["standalone"]
```

### 3. 一个 `main.rs`

```rust
fn main() {
    rustomp_standalone::run::<tube_heater::TubeHeater>(
        rustomp_standalone::AppInfo::from_plugin::<tube_heater::TubeHeater>(
            "com.honeypieeffects.tube_heater.standalone",
        ),
    );
}
```

插件 DSP、参数定义、editor 代码**零修改**。`AppInfo::from_plugin` 自动取
`NAME/VENDOR/VERSION/URL`；app id 必须与插件的 CLAP/VST3/AU id 不同。

完整说明（无 editor 插件、DPI、feature 组合、`rustomp-gen` 预留）见
[docs/integration.md](docs/integration.md)。

---

## 数据文件

```text
$HOME/.rustomp-standalone/<app-id>/          # Windows: %USERPROFILE%\.rustomp-standalone\
├── audio.toml        # 后端/设备/采样率/buffer/layout/自动重连
├── state.toml        # 上次会话参数快照（不是命名预设！）
├── state.toml.bak
├── audio.toml.bak
└── logs/standalone.log
```

- 目录 0700、文件 0600（Unix）；
- 原子写：临时文件 + `sync_all` + rename，保留 `.bak`；
- 损坏/版本不符：重命名为 `.corrupt-<时间戳>`，用默认值启动；
- 第二个实例默认被文件锁拒绝；`state.toml` 不会被两个进程同时写；
- **没有命名预设、预设浏览器或工厂预设。**

schema、迁移规则与手改约束见 [docs/state.md](docs/state.md)。

---

## 构建与测试

### macOS

```bash
cargo test -p rustomp-standalone
cargo build -p gain-example --features standalone --bin gain-standalone

# 无头 QA（不打开窗口、dummy 音频）
./target/debug/gain-standalone --backend dummy --headless --seconds 2 --print-status \
    --data-dir /tmp/rs-demo

# GUI（真设备；首次会提示麦克风权限）
./target/debug/gain-standalone
```

### Linux（Docker）

```bash
packaging/linux/Dockerfile 构建的镜像包含 Rust 1.93 + ALSA/X11/Xvfb：

docker build -t rustomp-standalone-linux-dev -f packaging/linux/Dockerfile .

docker run --rm -v "$PWD":/work -v rustomp-cargo-registry:/usr/local/cargo/registry \
  -v rustomp-target-linux:/target -e CARGO_TARGET_DIR=/target \
  -w /work rustomp-standalone-linux-dev bash -c '
    cargo test -p rustomp-standalone
    cargo build -p gain-example --features standalone --bin gain-standalone
    /target/debug/gain-standalone --backend dummy --headless --seconds 2 --print-status --data-dir /tmp/t
  '
```

Xvfb GUI 截图：

```bash
Xvfb :99 -screen 0 1280x1024x24 &
DISPLAY=:99 WGPU_BACKEND=vulkan VK_ICD_FILENAMES=/dev/null \
  ./target/debug/gain-standalone --backend dummy --quit-after 6 --data-dir /tmp/gui &
DISPLAY=:99 import -window root screenshot.png
```

> `VK_ICD_FILENAMES=/dev/null` 强制 iced 走 tiny-skia CPU fallback，X11 截图才能读到窗口内容
> （Vulkan swapchain 的内容不在 X pixmap 里）。

### Windows

前置：Visual Studio 2022 Build Tools（C++ 桌面工作负载）、Rust stable MSVC。

```bash
# 默认构建：只有 WASAPI，不需要 ASIO SDK
cargo test --workspace
cargo build --release -p gain-example --features standalone --bin gain-standalone

# 无头 WASAPI/ASIO QA（不打开窗口）
./target/release/gain-standalone.exe --backend cpal --headless --seconds 3 \
    --print-status --data-dir "$TEMP/rs-wasapi"
./target/release/gain-standalone.exe --backend asio --headless --seconds 3 \
    --print-status --data-dir "$TEMP/rs-asio"

# 打包：dist/<slug>-<version>-Windows-x86_64.zip + .sha256
scripts/build-windows.sh --package gain-example --bin gain-standalone \
    --name "Gain Example" --app-id com.honeypieeffects.gain_example.standalone \
    --version 0.3.0
```

ASIO 是 opt-in：构建机需要 Steinberg ASIO SDK，并设置 `CPAL_ASIO_DIR`
（根目录下含 `common/asio.h` 与 `host/asiodrivers.h`）；还需要 libclang 供
bindgen 使用（`LIBCLANG_PATH`，见
[packaging/windows/README.md](packaging/windows/README.md)）。然后：

```bash
CPAL_ASIO_DIR='C:\asio-sdk\ASIOSDK' \
scripts/build-windows.sh --package gain-example --bin gain-standalone \
    --name "Gain Example" --app-id com.honeypieeffects.gain_example.standalone \
    --version 0.3.0 --asio
```

默认构建不需要 SDK。ASIO SDK 源码/驱动不随仓库或安装包分发。Windows 构建的
`windows_subsystem = "windows"`（无控制台闪烁）；从终端启动时会挂到父控制台，
`--headless` 输出仍可见。Windows 打包、驱动兼容性与实测矩阵见
[packaging/windows/README.md](packaging/windows/README.md)。

测试矩阵与当前结果：[docs/testing.md](docs/testing.md)。

---

## 打包

### macOS

```bash
scripts/build-macos-universal.sh \
  --package gain-example --bin gain-standalone \
  --name "Gain Example" --app-id com.honeypieeffects.gain_example.standalone \
  --version 0.1.0
```

产出 `dist/<slug>-<version>-macOS.tar.gz`（`.app` + README + SHA256）。默认 ad-hoc 签名；
`MACOS_SIGN_IDENTITY="Developer ID Application: …"` 时做 hardened runtime 签名。
Info.plist 带 `NSMicrophoneUsageDescription`，最低 macOS 11。公证配置见
[packaging/macos/README.md](packaging/macos/README.md)。

### Linux

```bash
scripts/build-linux-docker.sh \
  --package gain-example --bin gain-standalone \
  --name "Gain Example" --app-id com.honeypieeffects.gain_example.standalone \
  --version 0.1.0
```

tar.gz 里包含 `bin/`、`.desktop`、512 px 图标、`install.sh`、README、SHA256。

### Windows

```bash
scripts/build-windows.sh \
  --package gain-example --bin gain-standalone \
  --name "Gain Example" --app-id com.honeypieeffects.gain_example.standalone \
  --version 0.3.0
```

产出 zip（exe + README.txt + SHA256SUMS）与 `.zip.sha256`。加 `--asio` 生成
ASIO 版本（构建机需 ASIO SDK）。详见
[packaging/windows/README.md](packaging/windows/README.md)。

---

## 平台矩阵

| | macOS | Windows | Linux |
|---|---|---|---|
| 架构 | universal x86_64 + arm64（脚本） | x64 | x86_64 |
| 默认后端 | CoreAudio (CPAL) | WASAPI shared (CPAL) | ALSA / PipeWire (CPAL) |
| 可选后端 | — | ASIO（feature，实测） | — |
| editor 父窗口 | NSView child | Win32 HWND child（editor 置顶于 iced shell） | X11 child |
| 输入权限 | 麦克风 TCC + Info.plist | 无 | 无 |
| 签名 | ad-hoc；Developer ID 可选 | 未签名；SmartScreen 说明 | 无 |
| 包 | `.app` + tar.gz | `.exe` + zip + SHA256SUMS | tar.gz + `.desktop` |

---

## 已知限制（v0.2）

- 插件固定使用 stereo（2 in / 2 out）layout；只支持主输入/输出端口，aux/sidechain 不启用；
- 无 MIDI 输入、无录音、无自动化、无命名预设；
- 音频后端在控制线程打开；macOS 首次访问虚拟/真实输入设备时，系统权限弹窗可能让
  “打开设备”阻塞（UI 仍可操作，状态栏停在 STARTING）；
- 自动重连靠轮询 + stream error；真实 USB 拔插/系统默认设备切换还没有完整手工矩阵；
- WASAPI 为 shared 模式：系统周期固定（本机 48 kHz 时 480 帧），请求其他 buffer 会被
  钳到实际周期并在 UI 提示；`wasapi_exclusive` 字段保留但未在 UI 暴露、未生效
  （CPAL 0.18 不支持 WASAPI exclusive）；
- ASIO 一次只能加载一个驱动，输入/输出必须选同一个设备；ASIO stream 运行期间不刷新
  设备目录（CPAL 的枚举会尝试加载其他已注册驱动并失败）；
- “Open ASIO driver panel”走 `ASIOControlPanel`。Focusrite USB ASIO 4.15 调用立即返回
  `ASE_OK` 但不弹窗（缓冲/时钟设置在独立的 Focusrite Control 程序里）；对实现了面板的
  驱动（如 RME、ASIO4ALL）可正常打开；
- macOS 无 Developer ID、未公证；universal 的 arm64 slice 依赖交叉 target 或 CI；
- iced 设置栏为固定宽度 340 px；插件 editor 尺寸固定（FR-73）。

---

## 文档

- [docs/README.md](docs/README.md) — 索引
- [docs/adr/0001-ui-and-event-loop.md](docs/adr/0001-ui-and-event-loop.md) — M0 决策与证据
- [docs/adr/0002-nih-plug-param-patch.md](docs/adr/0002-nih-plug-param-patch.md) — nih-plug fork
- [docs/architecture.md](docs/architecture.md) — 线程/窗口/数据流
- [docs/integration.md](docs/integration.md) — 插件接入契约
- [docs/state.md](docs/state.md) — TOML schema 与恢复规则
- [docs/testing.md](docs/testing.md) — 自动化 + 手工矩阵
- [docs/troubleshooting.md](docs/troubleshooting.md) — 排障
- [docs/status.md](docs/status.md) — 当前快照与下一步
- [packaging/windows/README.md](packaging/windows/README.md) — Windows 构建/ASIO/打包与实测
- [packaging/windows/ASIO-REQUIREMENTS.md](packaging/windows/ASIO-REQUIREMENTS.md) — Windows/ASIO 规格

---

## 发布

当前框架 tag：`v0.3.0`（Windows + ASIO 支持，见
`packaging/windows/README.md`）。

上一版 GitHub Release [v0.1.0](https://github.com/amonisachicken/rustomp-standalone/releases/tag/v0.1.0)：
macOS universal `.app`（ad-hoc）+ Linux x86_64 tar.gz + SHA256。

## 参考接入

Tube Heater 的 standalone 接入在独立分支：
<https://github.com/amonisachicken/tube-heater/tree/standalone>

DSP、参数、editor 零修改，只加 workspace patch + feature/bin + 10 行 `main.rs`。
验证：headless dummy（5 参数）与 GUI 嵌入（1024×902 父窗口、1024×640 editor、
自适应 bottom 设置栏）。

## License

GPL-3.0-or-later。`vendor/baseview` 是 MIT/Apache-2.0 的 baseview 0.4.2，仅含
macOS 12 NSTimer 补丁，见 [vendor/baseview/PATCH.md](vendor/baseview/PATCH.md)。
`vendor/asio-sys` 是 Apache-2.0 的 asio-sys 0.4.0，补丁见
[vendor/asio-sys/PATCH.md](vendor/asio-sys/PATCH.md)。
