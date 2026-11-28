# 插件接入契约

目标：**插件 DSP / 参数 / editor 零修改**，只增加 standalone feature、一个 bin 和
一个 workspace patch。

## 1. 前置：nih-plug patch

宿主需要从 crate 外设置参数，必须使用 additive fork：

```toml
# 插件项目 workspace 根 Cargo.toml
[patch."https://github.com/robbert-vdh/nih-plug.git"]
nih_plug = { git = "https://github.com/amonisachicken/nih-plug.git", rev = "9d988faaed8c62b7f54bd98d52ca8cdf862cb788" }
```

插件自身的 `nih_plug = { git = ".../nih-plug", rev = "de42101" }` **保持不变**。
原因与 fork diff 见 [ADR-0002](adr/0002-nih-plug-param-patch.md)。

## 2. `plugin/Cargo.toml`

```toml
[features]
default = ["gui"]
gui = []
standalone = ["dep:rustomp-standalone"]

[dependencies]
rustomp-standalone = { git = "https://github.com/amonisachicken/rustomp-standalone", tag = "v0.3.0", optional = true }

[[bin]]
name = "tube-heater-standalone"
path = "src/bin/standalone.rs"
required-features = ["standalone"]
```

- Windows 下给 bin 加 `#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]`，
  避免启动时闪控制台；框架会在从终端启动时重挂父控制台，`--headless` 输出仍可见。
- ASIO 是 opt-in：插件 crate 增加 `asio = ["rustomp-standalone/asio"]` 并转发，
  需要 ASIO 的 Windows 包用 `--features standalone,asio` 构建。默认构建不需要
  ASIO SDK。Linux 使用 ALSA/PipeWire，不再提供 JACK。
- 插件 crate 保持 `crate-type = ["cdylib", "lib"]`。
- nih-plug 的 `standalone` feature **不要**打开；本框架不使用
  `nih_export_standalone`。

## 3. `plugin/src/bin/standalone.rs`

```rust
fn main() {
    rustomp_standalone::run::<tube_heater::TubeHeater>(
        rustomp_standalone::AppInfo::from_plugin::<tube_heater::TubeHeater>(
            "com.honeypieeffects.tube_heater.standalone",
        ),
    );
}
```

可选：

```rust
AppInfo::from_plugin::<P>("...")
    .with_sidebar_width(340)
    .with_editor_fallback_size(760, 420)
    .with_copyright("© 2026 …")
```

- `name/vendor/version/url` 来自 `Plugin` 常量，不要手写；
- `app_id` 必须与插件的 CLAP/VST3/AU id 不同（FR-83），且只含
  `[A-Za-z0-9._-]`，最长 128；
- 无 editor 插件：`editor()` 返回 `None`，窗口显示占位 + 设置栏，音频可用；
- editor 尺寸必须是固定逻辑像素；`request_resize()` 由宿主拒绝（FR-73）；
- `--data-dir` / `--backend` 等 CLI 由框架统一提供。

## 4. 构建

```bash
# 开发/测试
cargo build -p tube-heater --features standalone --bin tube-heater-standalone

# 无头 QA
./target/debug/tube-heater-standalone --backend dummy --headless --seconds 2 --print-status

# macOS universal app
scripts/build-macos-universal.sh --package tube-heater --bin tube-heater-standalone \
  --name "Tube Heater" --app-id com.honeypieeffects.tube_heater.standalone --version 0.1.0

# Linux
scripts/build-linux-docker.sh --package tube-heater --bin tube-heater-standalone \
  --name "Tube Heater" --app-id com.honeypieeffects.tube_heater.standalone --version 0.1.0
```

所有 rustomp 插件都提供 stereo（2 in / 2 out）layout；standalone 固定使用该
layout，不再回退 mono。`audio.toml` 额外保存 `input_l/input_r/output_l/output_r`
四个 1-based 硬件通道号，分别映射到插件的 L/R 输入和输出。

## 5. `rustomp-gen` 预留（FR-07）

计划在 `rustomp.toml` 增加：

```toml
[standalone]
enabled = true
app_id = "com.honeypieeffects.tube_heater.standalone"
name = "Tube Heater"
icon = "assets/icon.png"
auto_reconnect = true
```

生成器负责 bin target/feature、AppInfo、patch 校验与漂移检查；v0.1 先手写 bin，
不修改生成器。

## 6. 参考实现

Tube Heater 已在独立分支完成接入：
<https://github.com/amonisachicken/tube-heater/tree/standalone>

该分支只改了三处：workspace `[patch]`、`plugin/Cargo.toml` 的 feature/bin、
`plugin/src/bin/standalone.rs`。验证记录见 [testing.md](testing.md)。

## 7. 常见错误

| 现象 | 原因 |
|---|---|
| `the trait bound P: Plugin is not satisfied` / 两个 nih_plug | workspace 忘记加 `[patch]` |
| `no matching package / rev` | patch rev 拼错；见 ADR-0002 |
| 启动即 Error “no audio devices” | 没设备或权限被拒；打开设置换设备 |
| macOS 首次启动卡在 STARTING 数十秒 | 输入设备权限弹窗/虚拟声卡初始化；允许麦克风后重试 |
| editor 不显示 | 插件 `editor()` 返回 None，或 `gui` feature 没开 |
| 第二个实例被拒绝 | 单实例锁；需要多实例用 `--allow-multi`（不写同一 state.toml） |
