# Changelog

## [0.3.0] — 2026-11-28

### Added

- **Windows 平台支持（WASAPI shared）**：`cargo test --workspace` 39 项通过；
  默认构建不需要 ASIO SDK。
- **ASIO 后端（opt-in `asio` feature）**：真实 Scarlett Solo 3rd Gen 上验证
  44.1/48/88.2/96 kHz 与 64–1024 帧；输入/输出共用同一驱动，L/R 路由沿用通用
  stereo 渲染器。
- Windows 无控制台子系统；从终端启动时重挂父控制台，`--headless/--print-status`
  输出仍可用（`win_console.rs`）。
- ASIO 驱动控制面板：`ASIOControlPanel` 经 vendored `asio-sys` 暴露，设置栏新增
  “Open ASIO driver panel” 按钮。
- 切换后端时按**草稿后端**异步枚举设备：在设备选择器里切到 ASIO 后立即列出
  Focusrite/ASIO 驱动（无需先 Apply），并清空旧后端的设备 id。
- Windows 打包：`scripts/build-windows.sh` + `packaging/windows/make-zip.sh`
  产出 exe + README.txt（SmartScreen/VC++ 运行时/数据路径/ASIO 说明）+
  SHA256SUMS + zip。
- Windows CI job：测试、默认构建、dummy 无头 smoke、zip 打包并上传 artifact；
  release workflow 增加 Windows 产物。
- `vendor/asio-sys`（0.4.0 + 三处补丁，见 `vendor/asio-sys/PATCH.md`）。

### Changed

- **CPAL 0.15 → 0.18.2**：统一 `cpal::Error`、`StreamConfig` 按值、稳定设备
  `description()`、I24 采样格式、ASIO 双 stream 共享驱动缓冲与驱动事件
  （reset/resync/xrun）。
- 插件初始化改用后端实际接受的格式（采样率/周期）后再 `play()`；WASAPI 的固定
  系统周期会被如实上报并写回 `audio.toml`，请求值不生效时 UI 给出提示。
- 输入/输出流错误分类：`Xrun` 只累加计数，不再触发断流/重连；设备丢失/配置错误
  才进入错误/重连状态。
- Win32 editor 在 iced shell 之后创建并显式置顶，修复 editor 被子窗口完全覆盖。
- Rust 最低版本 1.80 → 1.85（CPAL 0.18）。
- 版本 `0.2.0` → `0.3.0`；文档与打包示例同步。

### Fixed

- 重复 Apply / 流重建时旧回调继续写入导致的爆音与设备耗尽（`CpalStreams` 保持
  shutdown + pause 语义）。
- WASAPI 回调块大于预分配上限时的越界 panic：渲染器现在返回实际帧数，回调其余
  部分填静音，并预留 8192 帧。
- ASIO stream 运行期间设备枚举把目录清空、误判设备丢失；ASIO 运行中暂停枚举。
- 修复“ASIO 版本里看不到 Scarlett ASIO 设备”：设备列表原来只跟随**正在运行**的后端，
  切到 ASIO 时仍显示 WASAPI 设备，Apply 又被 WASAPI 的 44.1 kHz 限制挡住。现在
  UI 按草稿后端预枚举，Apply 用该后端的 catalog 打开，成功后清除瞬时提示。

### Verification

- Windows 10 19044 + VS 2022 Build Tools + Rust 1.99.1 MSVC。
- Focusrite USB ASIO 4.15.0.432 / Scarlett Solo 3rd Gen：ASIO 矩阵全部 Running、
  xruns 0；2048 帧按驱动上限 1024 拒绝。
- GUI 截图：800×600 父窗口 + 460×240 editor + ASIO 状态栏。
- 单实例退出码 3；audio.toml/state.toml 保存恢复；zip + SHA256 产物。
- 详见 `packaging/windows/README.md`。

## [0.2.0] — 2026-11-28

### Added

- 独立 L/R 硬件通道路由：`input_l/input_r/output_l/output_r`，支持同一输出下混
  `0.5*(L+R)`；插件固定 stereo，不回退 mono。
- macOS CoreAudio 通道名读取（有名称显示名称，否则 `Input/Output N`）。
- UI ROUTING 改为纵向 L/R 分组；全局 Input/Output device 只显示一次。
- Windows/ASIO handoff 需求文档：`packaging/windows/ASIO-REQUIREMENTS.md`。

### Fixed

- 直通 bug：每个 block 重新填充 nih-plug `Buffer` 的通道 slice，插件不再看到 0 通道。
- 重复 Apply 爆音/无声：`CpalStreams` 显式 shutdown + pause 旧流后再开新流。
- 旧 `audio.toml` 的 `backend = "jack"` 迁移到平台默认并给出警告。

### Removed

- 全平台 JACK 后端、`jack` feature/依赖、CLI/文档/CI/Docker 支持。
- Windows 默认构建不再需要 JACK 或 ASIO SDK；ASIO 仍为 opt-in `asio` feature。

### Verification

- `rustomp-standalone`: 41 个测试通过。
- macOS air：BlackHole → Oray 处理链路；连续 10 次 Apply xrun=0。
- Linux/macOS 打包构建通过。

## [0.1.0] — 初始版本

### Added

- 通用 `rustomp_standalone::run::<P: Plugin>(AppInfo)` 宿主，插件侧零 DSP/参数/editor 修改。
- 单父窗口 + iced 0.14 设置栏 + 插件 editor child 视图（NSView/X11）；单事件循环。
- CPAL 后端：CoreAudio / WASAPI / ALSA 代码路径；输入输出独立 stream + rtrb 交接。
- Dummy 测试后端（仅 `--backend dummy` / QA）。
- 设备枚举、刷新、同名序号、能力校验、错误映射、诊断复制。
- `audio.toml` / `state.toml`：schema、原子写、`.bak`、损坏备份、0600/0700。
- 参数去抖自动保存、退出强制保存、启动恢复（缺失/未知/越界/错误类型容错）。
- 单实例文件锁；第二个实例明确拒绝。
- 设备丢失/自动重连状态机（指数退避，不静默切默认输入）。
- `--headless` / `--seconds` / `--print-status` QA；`--quit-after` 自动退出。
- macOS `.app` 通用打包脚本（Info.plist、麦克风说明、ad-hoc/Developer ID 签名、tar.gz+SHA256）。
- Linux tar.gz（`.desktop`、图标、install.sh、SHA256）+ Docker 构建镜像。
- Windows 打包占位文档（WASAPI/ASIO、无控制台、7z/zip）。
- CI/测试：单元测试、无头端到端、Linux dummy、Xvfb 截图。
- 文档：README、ADR×2、architecture/integration/state/testing/troubleshooting/status。

### Known limitations

- 见 [docs/status.md](docs/status.md) §4。
