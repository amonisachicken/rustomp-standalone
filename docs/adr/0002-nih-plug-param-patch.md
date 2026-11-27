# ADR-0002：为外部宿主暴露 nih-plug 的参数 setter

- 状态：**已采纳**
- 日期：2026-11-28
- 相关：需求 FR-08 / FR-90–FR-102 / NFR-13

## 问题

rustomp-standalone 是**在 nih-plug crate 外部**实现的宿主。它必须：

1. 在 `Plugin::initialize()` / editor 创建之前恢复 `state.toml` 的参数；
2. 应用插件 GUI 通过 `GuiContext::raw_set_parameter_normalized` 发来的值；
3. 在采样率变化后重置 smoother；
4. 在 `GuiContext::set_state` 中应用 `PluginState`。

nih-plug 把这些 setter 放在 `pub(crate) trait ParamMut` 和
`ParamPtr::set_normalized_value` / `update_smoother`（`pub(crate)`）里，因为上游
只考虑了自己的 wrapper 作为宿主。外部代码无法合法地写参数。

搜索过所有公开 API：

- `Param` 只有 getter；
- `ParamPtr` 的 `set_normalized_value` / `update_smoother` 是 `pub(crate)`；
- `Params` 没有 `deserialize` 参数的方法；
- `PluginState` 是公开的，但 `deserialize_object` 是 `pub(crate)`；
- `Transport::new`、`AsyncExecutor::new` 也是 `pub(crate)`，外部宿主无法构造
  `ProcessContext` 和 `Plugin::editor()` 所需的值。

在不修改插件 DSP/参数/editor 的前提下，没有绕过办法。

## 决策

维护一个**极小的 additive fork**：
<https://github.com/amonisachicken/nih-plug>，分支 `rustomp-host`。

基于 rustomp 生态当前钉的 rev `de42101`，只改可见性/新增构造函数：

| 文件 | 变更 |
|---|---|
| `src/params/internals.rs` | `ParamPtr::{set_normalized_value, modulate_value, update_smoother}` 由 `pub(crate)` 改为 `pub` |
| `src/context/gui.rs` | 新增 `AsyncExecutor::new(background, gui)` |
| `src/context/process.rs` | `Transport::new(sample_rate)` 由 `pub(crate)` 改为 `pub` |

- 纯 additive，不改变任何行为、布局或 ABI 语义；
- 不改变上游 rev 对应的依赖关系（插件仍然依赖上游 URL + rev）；
- 通过 Cargo `[patch]` 覆盖，插件项目只需在 workspace 根加 3 行；
- fork rev：`9d988faaed8c62b7f54bd98d52ca8cdf862cb788`（tag `rustomp-host-v2`）；
- 变更说明同时提交在 fork 的 commit message 里。

### 插件侧 `[patch]`

```toml
[patch."https://github.com/robbert-vdh/nih-plug.git"]
nih_plug = { git = "https://github.com/amonisachicken/nih-plug.git", rev = "9d988faaed8c62b7f54bd98d52ca8cdf862cb788" }
```

## 替代方案（否决）

| 方案 | 否决原因 |
|---|---|
| 反射/镜像 `FloatParam` 内存布局写 atomics | UB、随 nih-plug 内部布局变化立即失效 |
| 通过插件 editor 伪造参数事件 | editor 不负责应用参数；不可靠 |
| 修改每个插件的生成代码，让它自己 set 参数 | 仍然没有 public setter；且违反“不修改生成物”的约束 |
| Fork 整个 nih-plug 并让插件直接依赖 fork | 改动面大，破坏 rustomp 的版本契约；patch 可回退 |
| 只做单实例/不持久化参数 | 不满足 FR-90–FR-102 |

## 维护

- 上游 rev 升级时：`git rebase` 到新 rev，若上游已把对应 API 公开，则删除 patch 并
  回到上游依赖；
- 下游插件若忘记 patch，会出现 **两个 nih_plug crate 实例**的类型不匹配编译错误；
  `rustomp-gen` 应在生成 standalone feature 时写入 patch（TODO）。
