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
- 用设置栏里列出的采样率和通道；设备能力由 CPAL 报告。
- 插件固定使用 stereo layout（2 in / 2 out）；不提供 mono 回退。
- 输入/输出通道分别在 ROUTING 的 L/R 下选择。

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

### Windows 构建 / ASIO
- 完整说明：`packaging/windows/README.md`；需要 MSVC + Windows SDK，默认构建不需要
  ASIO SDK。
- ASIO 构建报找不到 `asio.h`：设置 `CPAL_ASIO_DIR` 指向 SDK 根目录（含
  `common/asio.h`、`host/asiodrivers.h`）。
- ASIO 构建 bindgen 报 `LoadLibraryExW failed`：`LIBCLANG_PATH` 指向 libclang，
  并把同目录的 mingw64 运行时 DLL 加入 `PATH`。
- ASIO 打不开：确认 Windows 声音设置/驱动里没有其他程序独占驱动；ASIO 一次只能
  加载一个驱动，输入和输出必须选同一个设备。
- 切到 ASIO 后设备列表仍是 WASAPI/看不到 Scarlett：0.3.0 起切换后端会立即按 ASIO
  重新枚举，输入/输出设备重置为 ASIO 默认；确认后端下拉已选 “ASIO”，等 1 秒再
  Apply。若仍为空，看日志里的 “device enumeration for the ASIO preview failed”。
- “Open ASIO driver panel”无反应：部分驱动（Focusrite USB ASIO）的
  `ASIOControlPanel` 立即返回 `ASE_OK` 但不显示窗口，设置在其 Focusrite Control
  应用里；实现面板的驱动可正常弹出。
- WASAPI 请求的 buffer 变成 480（48 kHz）：shared 模式的周期由系统决定，框架会
  钳到实际周期并提示，audio.toml 保存实际值。
- 启动时没有控制台输出：GUI 子系统只在有父控制台或 stdout 被重定向时输出；
  从 Explorer 启动本来就没有控制台。
