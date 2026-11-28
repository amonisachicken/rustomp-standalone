# 测试计划与当前结果

## 1. 自动化

### 单元 / 逻辑测试

`cargo test -p rustomp-standalone`（Windows 39 个；macOS/Linux 含 2 个 Unix 权限测试共 41 个，全部通过）：

| 区域 | 覆盖 |
|---|---|
| CLI | backend/seconds 解析、未知参数、`--help` |
| settings | backend 标签、DeviceId 身份、layout 列表 |
| paths | 0700 权限、原子写 + `.bak`、只读目录报错、corrupt 备份唯一性 |
| persistence | audio 往返、损坏备份、dummy 不落盘、state 往返、foreign app id、损坏备份、schema 形状 |
| host/params | float/int/bool/enum 快照、clamp、类型错误、未知 id、PluginState 往返 |
| host | 队列参数应用、reset、TOML 应用 |
| audio/engine | dummy 引擎启动 + callbacks 增长、重连退避边界 |
| audio/catalog | 同名设备序号、空 catalog 的默认采样率 |
| processor | peak hold |

### 端到端（无头）

```bash
# state.toml 恢复：手改 gain=0.25，运行 2s，重新读回仍为 0.25
./target/debug/gain-standalone --backend dummy --headless --seconds 2 --data-dir /tmp/rs

# 非法 state：gain=9、drive="loud"、未知参数 → 启动不崩溃；gain clamp 1.0，drive 缺省
# 单实例：第一个实例持锁，第二个 headless 退出码 3
```

已验证（macOS 12.7.6 / debug）：

- `state.toml` 恢复 + 去抖保存 + `.bak`；
- 缺失参数用默认值；未知参数忽略；越界 clamp；错误类型忽略；
- 单实例退出码 3；
- dummy 后端 2 s 约 500 次 process block（48 kHz / 256）。

### Linux / Docker

```bash
docker build -t rustomp-standalone-linux-dev -f packaging/linux/Dockerfile .
# 容器内：
cargo test -p rustomp-standalone
cargo build -p gain-example --features standalone --bin gain-standalone
/target/debug/gain-standalone --backend dummy --headless --seconds 2 --print-status --data-dir /tmp/t
```

已验证：

- 编译；
- dummy：`STATUS {"phase":"Running",...,"callbacks":38,"dummy":true}`；


### GUI 结构 / 像素

- **Linux X11**：Xvfb 下真实截图（`docs/assets/standalone-gain-linux.png`），父窗口
  800×600，子窗口 `Gain Example` 460×240 + shell 800×600。
- **单实例拒绝 UI**：Xvfb 下第二个实例显示 640×380 的拒绝窗口，
  见 `docs/assets/refusal-ui.png`；退出码 3。
- **macOS**：`NSApplication.windows()` → `contentView().subviews()` 探针，输出
  `2 child view(s)`（800×600 shell、460×240 editor）；iced/wgpu Metal compositor
  创建成功、100 ms tick 持续。屏幕录制 TCC 未授权，未抓像素截图。
- 自动退出：`--quit-after N` 仅 QA，保存 state 后退出码 0。

## 2. 手工硬件矩阵

当前工程环境是 macOS 虚拟机（Intel UHD 630、CoreAudio 虚拟/内建设备）和 Docker
（无真实 ALSA 硬件）。以下需要真机：

| 平台 | 项 | 状态 |
|---|---|---|
| macOS | 内建扬声器 + 内建麦克风，44.1/48/88.2/96/176.4/192 | 部分（48k 打开成功） |
| macOS | USB 接口拔插、默认设备切换 | 待测 |
| macOS | Intel + Apple Silicon 真机 | arm64 产物待 CI/真机 |
| Linux | ALSA 板载 / USB、PipeWire | 待测 |
| Windows | WASAPI 共享（Focusrite USB in/out，48k/480） | ✅ 实测 |
| Windows | ASIO（Scarlett Solo 3rd Gen，44.1/48/88.2/96k，64–1024） | ✅ 实测，见 `packaging/windows/README.md` §5 |
| Windows | Win32 editor 子窗口 / 无控制台 / zip 打包 | ✅ 实测 |
| Windows | 物理拔插 / 驱动占用 | 待测（错误路径/重连代码已复用） |
| 通用 | 64/128/256/512/1024/2048 buffer | 逻辑校验；Windows ASIO 全档实测 |
| 通用 | 30–60 min 长稳、20 次拔插、100 次设置开关 | 待测 |
| 通用 | 设备被其他 app 占用、驱动移除、格式不支持 | 错误路径有代码/提示，实测待补 |

## 3. CI 计划

`.github/workflows/ci.yml`：

- **macOS**：`cargo test --workspace`；build `gain-standalone`；headless dummy；
- **Linux**：apt 安装 ALSA/X11；`cargo test`；headless dummy；
  Xvfb CPU fallback 截图；
- **Windows（已实现）**：`cargo test --workspace`；默认（无 ASIO SDK）构建；
  dummy headless smoke；`scripts/build-windows.sh` 产出 zip + SHA256 并上传 artifact。
  ASIO 需本机 SDK，不进公共 CI；
- **release**（tag）：macOS universal + Linux Docker tar.gz + Windows zip，附 SHA256。

## 4. 验收对照（v0.1 当前）

| 需求 | 当前 | 备注 |
|---|---|---|
| AC-01 新增 feature+bin 即 standalone | ✅ | `examples/gain` |
| AC-02 首次启动选设备并听到处理信号 | 🟡 | 设备选择/CPAL 打开可用；真实听音待硬件 |
| AC-03 Apply 不关 editor、参数保留 | ✅ 逻辑 | 重启流 + 不重建 editor；未做 GUI 自动化点击 |
| AC-04 音频/参数重启恢复 | ✅ | state/audio TOML |
| AC-05 拔插 2s 提示/恢复 | 🟡 | 轮询 1s + 退避；真实拔插待测 |
| AC-06 不支持格式明确错误 | ✅ | 错误映射/UI banner |
| AC-07 无设备不静默 dummy | ✅ | 默认 Error + 设置栏 |
| AC-08 ASIO | ✅ | Windows 本机 Focusrite USB ASIO 实测 |
| AC-09 macOS 麦克风说明/签名 | 🟡 | Info.plist 有 NSMicrophoneUsageDescription；ad-hoc |
| AC-10 audio.toml/state.toml，无预设 | ✅ | |
| AC-20 删除/损坏 state 不崩溃 | ✅ | |
| AC-21 双实例不破坏 state | ✅ | 文件锁 + 拒绝 |
| AC-22 home 只读音频仍可用 | 🟡 | 写失败提示代码路径；实测待补 |
| AC-23 删/加/越界参数 | ✅ | 单测 + 端到端 |
