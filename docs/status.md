# 当前状态

> 快照：2026-11-28，v0.1.0 开发中。历史/过程见 git log 与 CHANGELOG。

## 1. 版本

| 组件 | 版本 / rev |
|---|---|
| rustomp-standalone | `0.1.0` |
| nih-plug（上游 rev） | `de42101` |
| nih-plug fork（patch） | `9d988faa…`（tag `rustomp-host-v2`） |
| baseview | 0.4.2 + macOS 12 NSTimer patch（vendored） |
| iced / iced_baseview | 0.14 / 0.6.0 |
| cpal | 0.15.3 |
| jack | 0.11.4（optional feature） |
| Rust | 1.93.1（Homebrew）/ 1.100.0（rustup universal）；stable |

## 2. 能力

| 能力 | 状态 | 证据 |
|---|---|---|
| `run<P: Plugin>(AppInfo)` 泛型宿主 | ✅ | `examples/gain`、`cargo test` |
| iced 设置栏（后端/输入输出/采样率/buffer/layout/自动重连/延迟/xrun） | ✅ | Xvfb 截图 |
| 插件 editor child 嵌入（NSView/X11） | ✅ | macOS 视图树探针 + Linux X11 tree |
| 单主循环（macOS） | ✅ | ADR-0001 |
| CPAL 后端 | ✅ | macOS CoreAudio 输出实测 349 blocks/2s；Linux 编译 |
| JACK 后端 | ✅ | Linux `jackd -d dummy`，3 s 549 blocks |
| Dummy 后端（CLI only） | ✅ | 单测 + 端到端 |
| 设备枚举/刷新/同名区分 | ✅ | `DeviceId {name,host,instance}` |
| 错误映射/UI banner/诊断复制 | ✅ | 代码 + 单测 |
| `audio.toml` 持久化 | ✅ | 单测 |
| `state.toml` 自动保存/恢复/去抖/退出保存 | ✅ | 单测 + 端到端 |
| 原子写 + `.bak` + 损坏备份 | ✅ | 单测 |
| 单实例文件锁 | ✅ | headless 退出码 3 |
| 设备丢失/自动重连状态机 | ✅ 代码/逻辑 | 真实拔插待手工；JACK shutdown 通知已接 |
| editor 固定尺寸 / request_resize 拒绝 | ✅ | |
| ASIO feature 开关/占位 | 🚧 | Windows 不在本轮 |
| macOS `.app` universal 打包 | 🟡 | 脚本 + x86_64；arm64 target + lipo |
| Linux tar.gz/.desktop/install.sh | ✅ | Docker 脚本 |
| Windows exe/7z | 🚧 | 占位文档 |
| 签名/公证 | ❌ | 本机 0 个 Developer ID |

## 3. 已验证环境

- **macOS 12.7.6，Intel UHD 630，Xcode CLT**：
  - `cargo test -p rustomp-standalone` 34/34；
  - dummy 无头 2–3 s；GUI 窗口结构 2 child；iced Metal compositor；
  - CoreAudio **output-only** 实测：48 kHz/256/stereo，2 s 349 callbacks，无 xrun；
    `audio.toml` 写回实际输出设备；
  - CoreAudio 输入（`OrayVirtualAudioDevice`）+ 内建输出也能打开（虚拟输入端
    初始化较慢，受 macOS TCC 影响）；
  - 单实例退出码 3；`--quit-after` 干净退出；
  - Tube Heater 参考接入：headless dummy + GUI（bottom 布局 1024×902）。
- **Linux（Docker, Debian bookworm, Rust 1.93）**：
  - `cargo test`、`--features jack` 编译；
  - dummy / JACK 无头；Xvfb + tiny-skia 截图。
- **Windows**：未验证。

## 4. 已知限制

1. aux/sidechain layout 被隐藏；只支持主 IO。
2. 无 MIDI 输入、录音、自动化、命名预设、插件链。
3. macOS 输入权限/虚拟声卡可能让“打开设备”阻塞；UI 有状态但 Apply 看起来很久。
4. 热插拔依赖 CPAL 轮询 + stream error；真实 USB/默认设备切换未完整手工验证。
5. WASAPI exclusive、ASIO 控制面板未实现/未验证。
6. 固定 editor 尺寸；side 布局设置栏固定 340 px，极窄屏幕（如 1280×800 + 1024×640 editor）可能两边都放不下。
7. 参数保存只保证去抖窗口；崩溃最多丢约 1 s。
8. 无 Developer ID/公证；ad-hoc 签名需右键打开。
9. universal 的 arm64 slice 未在本机运行验证。
10. `state.toml` 的 enum 字符串 id 支持取决于插件是否给 enum 定义 id；TOML 仍以索引写出。

## 5. 发布

- GitHub Release：<https://github.com/amonisachicken/rustomp-standalone/releases/tag/v0.1.0>
  - `gain-example-0.1.0-macOS.tar.gz`（universal `.app`，ad-hoc）
  - `gain-example-0.1.0-Linux-x86_64.tar.gz`（JACK-enabled，含 `.desktop`/图标/install.sh）
  - 两个 `.sha256`
- CI：Linux（测试 + dummy/JACK + Xvfb）与 Windows `cargo check` 已通过；
  macOS runner 在本环境长期排队，未在 CI 上完成一次 macOS run（本机已验证）。

## 6. 下一步

- [x] Tube Heater 真实接入：`tube-heater` 仓库 `standalone` 分支（v0.1.0 tag 依赖），headless + GUI 已验证
- [ ] macOS arm64 真机 / CI universal 产物
- [ ] 真实音频硬件矩阵（macOS USB、Linux ALSA/PipeWire、JACK 真音频）
- [ ] 拔插 20 次、30 min 长稳、Apply 100 次
- [ ] Windows WASAPI + ASIO（另一位负责人）
- [ ] Developer ID 签名/公证
- [ ] `rustomp-gen` 的 `[standalone]` 生成与漂移检查
- [ ] 音频打开超时/权限预检
- [ ] 输入电平表 / 测试音（FR-18 Could）
- [ ] 设置栏可折叠/独立窗口（若用户体验需要）
