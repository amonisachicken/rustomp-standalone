# 排障

先看 `~/.rustomp-standalone/<app-id>/logs/standalone.log`，再点设置栏里的
**Copy diagnostics**（会复制 app id、实际格式、设备表、错误链、路径）。

## 启动/设备

### 状态一直 STARTING
- macOS 首次访问输入设备会弹麦克风权限；允许后通常继续。
- 某些虚拟声卡（例如 Oray/BlackHole 的异常配置）打开可能要数十秒；状态栏仍响应。
  可以换输出/输入设备后 Apply。
- 若日志最后一行是 `opened CPAL…` 但 UI 没更新，请提交日志和诊断信息。

### “The selected input/output device is not connected”
- 保存的设备不存在。框架**不会**自动切默认输入（防止意外反馈）。
- 插回设备，或打开设置选择可用设备，再 Apply。

### “No audio devices are available”
- Linux：确认 `aplay -l` 有设备、用户在 `audio` 组；容器里通常没有真实 ALSA 设备。
- macOS：系统设置 → 隐私与安全性 → 麦克风，允许应用。
- 选 JACK 时：确认 `jackd`/PipeWire JACK 已启动（`jack_lsp` 能看到 system 端口）。

### 没有声音
1. 状态栏是否 RUNNING（不是 ERROR/DUMMY）？
2. 设置栏 “Input device” / “Output device” 是否正确？
3. 是否把输入和输出都选成了内建设备？**用耳机**；扬声器会回授。
4. gain/level 是否为 0？看插件 editor。
5. `--backend dummy` 运行时明确无音频（状态栏 `NO AUDIO (DUMMY)`）。

### 延迟太大 / xrun
- 降低 buffer（64/128），提高采样率；确认设备支持。
- 输入/输出是不同设备时会因时钟漂移产生 xrun；尽量同一接口。
- USB 接口请直接接主机，不要经过 hub。

## 格式/后端

### “does not support 48000 Hz” / “too few channels”
- 用设置栏里列出的采样率/布局；设备能力由 CPAL 报告。
- Mono 插件在只支持立体声的设备上会自动用 2 通道（输入取第一路，输出复制）。

### JACK 错误
- `JACK is not available: … SERVER_FAILED`：服务器没起。
- 启动：`jackd -d alsa -r 48000 -p 256` 或 PipeWire 的 JACK 层。
- 端口自动连到 `system:capture_*` / `system:playback_*`；没有 system 端口时用
  `jack_lsp -c` 手工连接。
- 容器里 `jackd -d dummy` 需要 `--shm-size=1g`。

### ASIO
- 只有 Windows + `--features asio` 的构建才会出现在后端列表；默认构建不需要 ASIO
  SDK。本仓库 Windows 部分为占位，见 `packaging/windows/README.md`。

## 参数 / 状态文件

### 参数没有恢复
- 打开 `state.toml`，确认 `app_id` 与当前 app 完全一致；
- 确认参数 id 是稳定的 `#[id]`，不是显示名；
- 看日志中的 `state.toml: parameter … was ignored` 警告。

### `state.toml` 损坏
- 启动时会自动移到 `state.toml.corrupt-<时间戳>`，用默认参数启动；
- 把 `.bak` 改回 `state.toml` 可恢复上一版。

### “Could not save state.toml”
- home 只读/磁盘满/权限不对；音频继续，但参数不会保存。
- 检查 `ls -ld ~/.rustomp-standalone/<app-id>`（应为 700）与文件 600。

### 第二个实例
- 默认单实例；第二个实例退出码 3，GUI 显示拒绝窗口。
- 真要双开：`--allow-multi`，但两个实例会写同一个 `state.toml`，后写覆盖前写。

## GUI

### editor 不显示
- 插件 `editor()` 返回 `None` 或 `gui` feature 未开；
- 看日志是否有 `editor failed to create` / `parent window handle` 错误；
- 无 editor 时窗口左侧显示 “PLUGIN HAS NO EDITOR”，设置/音频仍可用。

### 设置栏内容被截断
- 设置区可滚动（鼠标滚轮）；`Apply`/`Revert`固定在底部。
- 小 editor 会自动把窗口内容高度抬到至少 560 px。

### Windows 构建
- 预期入口：`packaging/windows/README.md`；需要 MSVC、无控制台子系统、可选 ASIO、
  7z/zip + SHA256。当前未实现。
