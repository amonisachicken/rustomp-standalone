# ADR-0001：单父窗口 + iced shell + 插件 editor 子视图

- 状态：**已采纳**（M0 Go）
- 日期：2026-11-28
- 相关：需求 §6.3 / FR-70 / FR-72 / FR-75、`docs/status.md`

## 背景

插件 editor 是 nih-plug `Editor::spawn(parent, gui_context)`：它拿到一个
`ParentWindowHandle`（X11 window id / NSView / HWND），然后由编辑器自己创建
baseview 子窗口。框架还需要一个**自己拥有**的音频设置 UI。

需求文档把这件事列为最大架构不确定点，并明确禁止：

> 不在 macOS 主线程创建第二个独立事件循环。

候选方案：

1. 单一 baseview 主循环 + iced 设置窗口；
2. 单一 baseview 主循环 + egui 设置面板（引入新栈）；
3. 同一父窗口内设置覆盖层；
4. iced/winit 主窗口 + baseview 子窗口（两套窗口栈）。

## 决策

**采用方案 1 的变体：一个 framework-owned baseview 父窗口，内部两个 baseview 子视图。**

```text
baseview parent window (titled, fixed size, framework)
├── iced shell child at (0,0), size = full content      ← settings sidebar + status bar
└── plugin editor child at (0,0), size = editor.size()  ← created last, therefore on top
```

- 父窗口只负责标题栏和原生窗口生命周期；它自己不绘制内容。
- shell 是 iced 0.14 + iced_baseview 0.6 的 child window，画设置栏、状态栏和
  editor 区域下方的背景。
- editor 是插件通过 `Editor::spawn` 创建的 baseview child；它位于父窗口原点，
  **覆盖** shell 的左上 `editor_size` 区域。因此设置栏始终在右侧可见，editor
  与设置栏同时刷新，且只有**一个** NSApplication run loop。
- editor 必须最后创建/显示，保证 z-order 在 shell 之上（macOS `addSubview` 顺序、
  X11 子窗口创建顺序一致）。
- 主窗口高度取 `max(editor_height, 560)`；小 editor 不会把设置栏挤到不可用。
- 设置不是第二个窗口，而是 shell 内的常驻侧栏。这样避免了“关闭设置窗口后如何
  重新创建 NSWindow”的跨线程问题；`Apply`/`Revert` 不重建 editor。
- 侧栏/底部自适应：若 `editor_width + 340` 或高度超出屏幕，shell 改为“editor 在上、
  设置面板在下”的 bottom 布局（例如 1024×640 的 Tube Heater 在 1280×1024 屏幕上）。
  两种模式仍是同一个父窗口和同一事件循环。
- 退出：关闭父窗口 → 停止音频 → 强制保存 `state.toml` → 释放 editor guard。

### 为什么不是 iced/winit 主窗口 + baseview 子窗口

winit 的 NSApplication 循环和 baseview 父视图的 NSTimer 帧循环理论可以共存，但
会把编辑器绑定到 winit 的 NSView 上，并引入第二套窗口/输入/DPI 栈。插件 editor
本身已经用 iced_baseview，保持同一栈可以复用项目已经验证的 baseview 0.4.2
（含 macOS 12 NSTimer 补丁）。

### 为什么不用覆盖层（候选 3）

覆盖层会遮住 editor，违背 M0 要求的“设置打开时 editor 仍能刷新”。常驻侧栏不需要
隐藏/重建 editor，也不需要第二窗口。

## 证据

### macOS 12.7.6（Intel，无 Developer ID）

M0 spike 与真实 gain 示例（dummy 后端）的运行时探针：

```text
macOS parent window: content 800x600, 2 child view(s)
  child[0]: 800x600 at (0, 0)      ← iced shell
  child[1]: 460x240 at (0, 0)      ← plugin editor (on top)
GUI ready: editor 460x240, content height 560, sidebar 340, total 800x600
```

探针通过 `NSApplication.windows()` → `contentView().subviews()` 读取真实 AppKit
视图树，证明两个 child 都挂在父窗口上、尺寸正确。iced 主循环持续收到 100 ms
tick；shell 和 editor 的 wgpu compositor 都创建成功（Metal）。

> 该机器屏幕录制权限（TCC）未授予 agent，无法用 `screencapture` 抓窗口内容；
> 因此 macOS 侧以视图树 + compositor 日志为证据，Linux 侧提供真实像素截图。

### Linux / X11（Xvfb）

```text
0x200003 "Gain Example — standalone": 800x600+0+0
  2 children:
    0xa00003 "Gain Example": 460x240+0+0     ← editor
    (shell 800x600)
```

CPU fallback（tiny-skia）截图见 `docs/assets/standalone-gain-linux.png`。

## 后果

**正向**

- 每个平台只有一个主事件循环；window/DPI/输入都交给 baseview。
- 插件 editor 代码零修改，继续用 iced_baseview。
- 设置栏常驻，Apply 不重建 editor，参数保持在内存中。
- shell 可以独立于 editor 存在（无 editor 插件显示占位）。

**代价 / 约束**

- editor 只能位于父窗口原点。设置栏只能放右侧/底部；本项目按屏幕尺寸自适应。
- 设置窗口不能作为独立原生窗口移动/关闭（v1 是常驻侧栏）。
- editor 尺寸固定；`GuiContext::request_resize()` 返回 `false`。
- 父窗口的尺寸必须覆盖 `editor_size` + 侧栏 + 状态栏；启动时一次性确定。
- shell 与 editor 重叠区域由 editor 覆盖，shell 在该区域的绘制不可见。

## 重新评估触发条件

- 插件 editor 需要可调整大小/多窗口；
- 需要把设置作为独立可移动窗口；
- 某个平台的 z-order 行为与 macOS/X11 不一致；Windows 已确认“后 show 的 shell 会盖住
  editor”，由 `raise_editor_window()` 显式把 editor HWND 置顶解决（v0.3.0）。
- baseview 上游改变 child window 定位能力。
