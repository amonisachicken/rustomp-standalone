# Changelog

## [Unreleased] — v0.1.0

### Added

- 通用 `rustomp_standalone::run::<P: Plugin>(AppInfo)` 宿主，插件侧零 DSP/参数/editor 修改。
- 单父窗口 + iced 0.14 设置栏 + 插件 editor child 视图（NSView/X11）；单事件循环。
- CPAL 后端：CoreAudio / WASAPI / ALSA 代码路径；输入输出独立 stream + rtrb 交接。
- JACK 后端（`jack` feature）：端口自动连接、JACK 决定的实际采样率/buffer。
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
- CI/测试：34 个单元测试、无头端到端、Linux dummy/JACK、Xvfb 截图。
- 文档：README、ADR×2、architecture/integration/state/testing/troubleshooting/status。

### Known limitations

- 见 [docs/status.md](docs/status.md) §4。
