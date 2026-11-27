# rustomp-standalone

**给 rustomp / nih-plug 插件用的通用 standalone 宿主。**
一个插件只加一个 feature 和一个 10 行的 `main.rs`，就能得到一个带音频设备设置、参数自动恢复、设备热插拔/错误提示的独立 app。

![Gain Example standalone on Linux](docs/assets/standalone-gain-linux.png)

> 上图：框架自己的 iced 设置栏（右）+ 插件自己的 iced editor（左上）在**同一个原生父窗口**里。Linux / X11，Xvfb 截图。

---

## 当前状态

| 项 | 状态 |
|---|---|
| 通用 `run<P: Plugin>` / `AppInfo` | ✅ |
| 框架设置 UI（iced 0.14，设备/采样率/buffer/layout/延迟/xrun） | ✅ |
| 插件 editor 嵌入（baseview child view） | ✅ macOS（NSView，结构探针）/ Linux（X11 child） |
| CPAL 后端（CoreAudio / ALSA / WASAPI 代码路径） | ✅ macOS 实测打开；Linux 编译 + 设备错误路径 |
| JACK 后端（`jack` feature） | ✅ Linux `jackd -d dummy` 实测（48 kHz / 256，549 blocks / 3 s） |
| Dummy 测试后端（仅 `--backend dummy`） | ✅ |
| `audio.toml` / `state.toml`（原子写、`.bak`、损坏回退、0600/0700） | ✅ 单测 + 端到端 |
| 参数去抖保存 / 退出保存 / 恢复 | ✅ |
| 单实例（文件锁，第二个实例明确拒绝） | ✅ 无头路径实测；拒绝窗口为 iced UI |
| 设备轮询 / 丢失 / 自动重连状态机 | ✅ 代码 + mock/逻辑测试；真实 USB 拔插待手工矩阵 |
| ASIO（Windows，可选 feature） | 🚧 仅占位与构建开关；Windows 由其他人负责 |
| macOS `.app` universal 打包 | ✅ 本机 x86_64+arm64 lipo 产物 + tar.gz |
| Linux tar.gz / `.desktop` / install.sh | ✅ Docker 脚本 |
| Windows exe/7z | 🚧 `packaging/windows/README.md` 占位 |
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
rustomp-standalone = { git = "https://github.com/amonisachicken/rustomp-standalone", tag = "v0.1.0", optional = true }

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

### Linux（Docker，含 JACK）

```bash
packaging/linux/Dockerfile 构建的镜像包含 Rust 1.93 + ALSA/JACK/X11/Xvfb：

docker build -t rustomp-standalone-linux-dev -f packaging/linux/Dockerfile .

docker run --rm -v "$PWD":/work -v rustomp-cargo-registry:/usr/local/cargo/registry \
  -v rustomp-target-linux:/target -e CARGO_TARGET_DIR=/target \
  -w /work rustomp-standalone-linux-dev bash -c '
    cargo test -p rustomp-standalone
    cargo build -p gain-example --features standalone,jack --bin gain-standalone
    /target/debug/gain-standalone --backend dummy --headless --seconds 2 --print-status --data-dir /tmp/t
  '
```

JACK 实测（容器需要 `--shm-size=1g`）：

```bash
jackd -r -d dummy -r 48000 -p 256 &
./target/debug/gain-standalone --backend jack --headless --seconds 3 --print-status --data-dir /tmp/j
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

见 [packaging/windows/README.md](packaging/windows/README.md)（占位）。

---

## 平台矩阵

| | macOS | Windows | Linux |
|---|---|---|---|
| 架构 | universal x86_64 + arm64（脚本） | x64 | x86_64 |
| 默认后端 | CoreAudio (CPAL) | WASAPI (CPAL，占位) | ALSA / PipeWire (CPAL) |
| 可选后端 | JACK（feature） | ASIO（feature，占位）、JACK | JACK（feature） |
| editor 父窗口 | NSView child | Win32 HWND child | X11 child |
| 输入权限 | 麦克风 TCC + Info.plist | 无 | 无 |
| 签名 | ad-hoc；Developer ID 可选 | 占位 | 无 |
| 包 | `.app` + tar.gz | `.exe` + 7z/zip（占位） | tar.gz + `.desktop` |

---

## 已知限制（v0.1）

- 只支持插件主输入/输出端口；带 aux/sidechain 的 layout 会被隐藏（首版范围）；
- 无 MIDI 输入、无录音、无自动化、无命名预设；
- 音频后端在控制线程打开；macOS 首次访问虚拟/真实输入设备时，系统权限弹窗可能让
  “打开设备”阻塞（UI 仍可操作，状态栏停在 STARTING）；
- 自动重连靠轮询 + stream error；真实 USB 拔插/系统默认设备切换还没有完整手工矩阵；
- ASIO 只有 feature 开关和 UI 入口，未在 Windows 上编译/测试；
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

---

## 发布

[v0.1.0](https://github.com/amonisachicken/rustomp-standalone/releases/tag/v0.1.0)：
macOS universal `.app`（ad-hoc）+ Linux x86_64 tar.gz（JACK-enabled）+ SHA256。

## 参考接入

Tube Heater 的 standalone 接入在独立分支：
<https://github.com/amonisachicken/tube-heater/tree/standalone>

DSP、参数、editor 零修改，只加 workspace patch + feature/bin + 10 行 `main.rs`。
验证：headless dummy（5 参数）与 GUI 嵌入（1024×902 父窗口、1024×640 editor、
自适应 bottom 设置栏）。

## License

GPL-3.0-or-later。`vendor/baseview` 是 MIT/Apache-2.0 的 baseview 0.4.2，仅含
macOS 12 NSTimer 补丁，见 [vendor/baseview/PATCH.md](vendor/baseview/PATCH.md)。
