# 架构

## 1. 分层

```text
crates/rustomp-standalone/src
├── run.rs            启动顺序：CLI → 路径/锁 → 插件/editor → 音频线程 → 窗口 → 退出
├── app_info.rs       AppInfo（name / app_id / version / vendor / URL / 侧栏宽度）
├── cli.rs            --backend / --headless / --seconds / --reset-* / --data-dir / --quit-after
├── paths.rs          ~/.rustomp-standalone/<app-id>/、原子写、权限
├── persistence.rs    audio.toml / state.toml 的 schema、损坏备份、恢复
├── settings.rs       AudioSettings / BackendKind / DeviceId / LayoutChoice
├── status.rs         UiStatus（phase/actual/catalog/error/counters）+ UiCommand
├── logging.rs        文件 + stderr 日志、panic hook、诊断头
├── host/
│   ├── mod.rs        Host<P>：plugin、参数表、无锁队列、任务、计数器
│   ├── contexts.rs   InitContext / ProcessContext / GuiContext 实现
│   └── params.rs     ParamPtr 的类型擦除快照/恢复/PluginState 桥
├── audio/
│   ├── engine.rs     控制线程：打开/重启、热插拔、重连、状态发布、state 保存去抖
│   ├── catalog.rs    CPAL 设备枚举（名称+host+序号、采样率、buffer 范围、默认设备）
│   ├── cpal_backend.rs 输入/输出 stream、格式转换、rtrb 输入环
│   ├── jack_backend.rs JACK client/ports/process handler
│   ├── dummy.rs      静音测试后端（CLI only）
│   └── processor.rs  Renderer：Buffer 视图、插件 process、参数应用、panic 隔离、计量
└── ui/mod.rs         iced shell：设置栏、状态栏、editor 占位、拒绝启动屏
```

## 2. 线程模型

| 线程 | 内容 |
|---|---|
| **GUI / main** | baseview 父窗口 run loop；iced shell；插件 editor；`GuiContext` 回调；任务队列 drain；退出 |
| **audio control** | `Engine::run`：打开/关闭 stream；每次 Apply 重启；设备枚举/热插拔；重连退避；`state.toml` 去抖保存 |
| **audio callbacks** | CPAL 输入回调（写 rtrb）、输出回调（Renderer::render）；JACK process；dummy 线程 |
| **plugin tasks** | 专用 worker：`P::BackgroundTask`；GUI 任务由 shell tick 执行 |
| **quit-after watchdog** | 仅 QA：到点保存 state、Stop、退出 |

实时约束：

- 音频回调只做：pop 参数队列 → `plugin.process()` → 格式转换/计量；
- 不在回调里分配（Buffer 的切片 Vec 在控制线程预热，回调内 `clear`/重新赋值；
  参数队列、输入环、错误环都是预分配）；
- 不在回调里写文件、枚举设备、print；
- 插件 panic/`ProcessStatus::Error` 被 `catch_unwind` 包裹，置错误标志，控制线程
  停流并显示 banner。

## 3. 窗口模型

见 [ADR-0001](adr/0001-ui-and-event-loop.md)。要点：

```text
parent (framework)  size = W×H
├── iced shell      size = W×H      (child 0)
└── plugin editor   size = ew×eh    (child 1, on top at origin)
```

- shell 左侧 `ew×H` 被 editor 覆盖（顶部 `eh` 是 editor，下面是 shell 背景）；
- 默认 **side 布局**：shell 右侧 `340 px` 是设置栏，底部 40 px 是状态栏；
  主窗口 `W = ew + 340`，`H = max(eh, 560) + 40`；
- 宽 editor（例如 1024×640）在 1280×1024 屏幕上放不下 side 布局时，自动切到
  **bottom 布局**：editor 在顶部、设置面板在下方（高度 220–360），窗口为
  `ew × (eh + settings_h + 40)`；两种布局都是同一个父窗口/同一事件循环；
- 无 editor 插件：不创建 child 1，shell 在占位区域显示说明。

## 4. 音频数据流

```text
input device ──CPAL callback(T)──► f32 interleaved ──rtrb──┐
                                                           │  (默认设备时钟不同步会 xrun)
output device ◄──CPAL callback(T)── f32 interleaved ◄── Renderer::render
                                                           │
parameters: GuiContext ──ArrayQueue<(ParamPtr,f32)>──► block boundary set_normalized_value
tasks:      Context::execute_background/gui ──ArrayQueue──► worker / shell tick
```

- 输入/输出可以是不同设备；环形缓冲容量 8 个 period，预填一个 period 静音。
- Layout 的输入通道数必须 ≤ 输出通道数（nih-plug `Buffer` 的约束）；否则该 layout
  被隐藏。
- Mono 插件接立体声设备时：输入取第一通道，输出复制到所有设备通道。
- 采样格式：按设备支持的 `f32/f64/i8…u64` 构建对应 CPAL stream 并转换。

## 5. 控制流

### 启动

1. 解析 CLI；校验 `app_id`；建立目录；初始化日志/panic hook。
2. 单实例锁（`fs2`）。
3. 读 `audio.toml` + `state.toml`；损坏备份。
4. `P::default()`；取 `params()` / `task_executor()`；**先把 state.toml 的值应用到
   params**；再 `P::editor(async_executor)`；取 editor size。
5. `Host<P>`；创建 AppShared / 命令通道；启动任务 worker；启动 audio control。
6. 主线程创建父窗口、shell、editor 子窗口；show；run loop。

### Apply

`iced → UiCommand::Apply(settings) → control thread`

1. `validate_basic`（布局/sample rate/buffer/backend 合法性）。
2. 关闭旧 streams → `plugin.deactivate()`。
3. `plugin.initialize(layout, BufferConfig{sr,buffer}, ctx)`（失败：回滚旧配置）。
4. 打开新 streams（失败：尽量回滚旧配置；显示错误，不退出、不重建 editor）。
5. 成功：写 `audio.toml`（除非 CLI 强制 backend），发布 Running。

### 退出

关闭父窗口 → `UiCommand::Stop` → 停 stream → `plugin.deactivate()` → 保存
`state.toml` → join worker → drop editor guard/shell → release lock。

## 6. 设备丢失 / 自动重连

- 控制线程每 1 s 检查当前输入/输出 `DeviceId` 是否还在 catalog；每 2 s 重新枚举。
- 丢失：停 stream → 保留 settings/params/editor → phase `Reconnecting` → 显示
  `ErrorMessage`；**不会**自动切到默认输入（FR-33）。
- 自动重连（默认开）：指数退避 1/2/4/8 s，最多 12 次；设备回来时按原 `DeviceId`
  重开；失败保留错误和设置入口。
- 关闭自动重连：停在 Error，用户改设置后 `Apply`。
- CPAL stream error 回调、插件 process 错误走不同路径：前者可重连，后者停流并要求
  用户重启（插件 bug）。
