# Changelog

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
