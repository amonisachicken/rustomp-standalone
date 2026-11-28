# 持久化：`audio.toml` 与 `state.toml`

框架只持久化两类数据，**没有命名预设**：

1. 音频设置：后端、设备、采样率、buffer、layout、自动重连；
2. 参数状态：上次会话的参数值快照，一份。

目录固定：

```text
Linux/macOS:  $HOME/.rustomp-standalone/<app-id>/
Windows:      %USERPROFILE%\.rustomp-standalone\<app-id>\
├── audio.toml
├── audio.toml.bak
├── state.toml
├── state.toml.bak
├── .lock
└── logs/standalone.log
```

目录 0700、文件 0600（Unix）。`--data-dir` / `RUSTOM_STANDALONE_DIR` 仅用于 QA。

## 1. `audio.toml`

```toml
schema_version = 1
backend = "auto"            # auto | cpal | asio | (dummy 不落盘)
input_device = { name = "MacBook Pro Microphone", host = "CoreAudio", instance = 0 }
output_device = { name = "MacBook Pro Speakers", host = "CoreAudio", instance = 0 }
sample_rate = 48000
buffer_size = 256
layout_index = 0
layout_label = "Stereo (2 → 2)"
# 1-based hardware channel indices; the plugin is always stereo.
input_l = 1
input_r = 2
output_l = 1
output_r = 2
auto_reconnect = true
wasapi_exclusive = false
```

- `input_device = None` 表示没有输入（output-only）；`output_device = None` 表示系统
  默认输出（仅首次启动，启动后会把实际设备写回）。
- `input_l` / `input_r` / `output_l` / `output_r` 是 1-based 硬件通道号。插件始终使用
  stereo（2 in / 2 out）layout；L/R 可以选同一个通道（输入复制，输出按 `(L+R)*0.5`
  下混）。
- 设备身份 = name + host API (+ 同名序号)。CPAL 没有稳定 device id；设备缺失时
  **不会**静默切默认输入（FR-54/FR-33）。
- `schema_version != 1`、解析失败、或手改为 `backend = "dummy"`：文件被移走/回退，
  启动仍继续并显示非阻塞警告。
- 成功 Apply 后才写入；写入失败不阻断音频，只在状态区提示。
- `wasapi_exclusive` 是保留字段：CPAL 0.18 不支持 WASAPI exclusive，UI 不暴露它，
  值只被原样保存/读回，不产生任何效果。

## 2. `state.toml`

```toml
schema_version = 1
app_id = "com.honeypieeffects.tube_heater.standalone"
plugin_version = "0.1.0"

[parameters]
gain = 0.5
level = 0.5
hi_pass = 0
voltage_300 = true
tube_model = 0
```

- 键是**稳定参数 ID**（`Params::param_map()` 的 id），不是 GUI 文案；
- float → TOML float；int/enum → TOML integer（enum 用 variant 索引）；bool → boolean；
- 也接受 enum 的字符串 id（如果插件给 enum 定义了 `#[id]`）；非法 id 忽略并警告；
- 缺失参数使用插件默认值；未知参数忽略并警告；越界值 clamp 并警告；
- 人工编辑允许；非法 TOML/类型不匹配不会崩溃。

### 保存触发

- 控制线程每 100 ms 比较参数快照；有变化后去抖 1 s 写盘；
- 启动后也会写一次，把缺失字段补全；
- 退出/关闭窗口强制写；
- **音频线程绝不写文件**；
- 写失败（磁盘满/只读 home）只显示非阻塞提示，音频继续，下次变化重试。

### 原子写与恢复

1. 同目录 `.state.toml.tmp-<pid>-<nanos>` 写入 + `sync_all`；
2. 旧文件复制到 `state.toml.bak`；
3. rename 覆盖；
4. 失败清理临时文件。

损坏/版本不符 → 重命名 `state.toml.corrupt-<时间戳>`，用默认参数启动，日志+UI 警告。
`app_id` 不匹配 → 不使用该文件、不删除；默认参数启动。

## 3. 单实例

`base/.lock` 用 `fs2` 排他锁：

- 第二个实例拿不到锁 → 明确拒绝（退出码 3）；GUI 模式显示拒绝窗口；
- `--allow-multi` 跳过锁（不推荐；两个实例会互相覆盖 `state.toml`）；
- 进程退出自动释放。

## 4. 重置

- “Reset audio”：删除/忽略 `audio.toml`，用默认设置重新 Apply；不影响参数。
- “Reset parameters”：把全部参数设为插件默认，覆盖 `state.toml`；不影响
  `audio.toml`（FR-98）。
- CLI：`--reset-audio` / `--reset-params` 在启动前删除对应文件。

## 5. 明确不做

- 命名预设/预设浏览器/工厂预设；
- 插件自定义（非参数）状态；
- 编辑器状态、窗口位置（v1 不持久化）；
- 崩溃恢复（最多丢失去抖窗口内约 1 s 的参数变化）。
