# macOS 打包

## 快速开始

```bash
scripts/build-macos-universal.sh \
  --package gain-example --bin gain-standalone \
  --name "Gain Example" --app-id com.honeypieeffects.gain_example.standalone \
  --version 0.1.0 --out dist
```

脚本会：

1. 用 `cargo build --release --locked` 构建 `x86_64-apple-darwin` 和
   `aarch64-apple-darwin`；
2. `lipo` 成 universal binary；
3. 调 `packaging/macos/make-app.sh` 生成 `.app`、Info.plist、图标、ad-hoc 签名、
   README、tar.gz 和 SHA256。

需要两个 rust target：

```bash
rustup target add x86_64-apple-darwin aarch64-apple-darwin
```

## `make-app.sh`

```bash
packaging/macos/make-app.sh \
  --binary dist/gain-standalone \
  --name "Gain Example" \
  --app-id com.honeypieeffects.gain_example.standalone \
  --version 0.1.0 \
  --out dist \
  [--icon packaging/macos/AppIcon.icns] \
  [--copyright "© 2026 …"]
```

成功时 stdout 输出：

```text
ARTIFACT: /abs/path/...-macOS.tar.gz
ARTIFACT: /abs/path/...-macOS.tar.gz.sha256
```

Info.plist 包含：

- `CFBundleIdentifier` = app id（必须与插件 CLAP/VST3/AU id 不同）；
- `CFBundleShortVersionString` / `CFBundleVersion`；
- `LSMinimumSystemVersion` = 11.0；
- `NSMicrophoneUsageDescription`（输入设备 TCC 必需）；
- `CFBundleIconFile` = `AppIcon`；
- `NSHighResolutionCapable`。

## 签名

### ad-hoc（默认）

```bash
packaging/macos/make-app.sh ...   # codesign --sign -
```

用户可以右键 → Open 打开。未公证；首次运行会提示麦克风权限。

### Developer ID + 公证

```bash
export MACOS_SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)"
packaging/macos/make-app.sh ...
```

脚本使用 `codesign --force --deep --options runtime --timestamp`。公证需要额外：

```bash
xcrun notarytool submit dist/*.tar.gz \
  --apple-id you@example.com --team-id TEAMID --password app-specific-password \
  --wait
xcrun stapler staple "Gain Example.app"
# 重新打 tar 包（stapled ticket 在 .app 内）
```

> `.tar.gz` 里的 `.app` 经公证后应重新打包/上传；`notarytool` 也可以直接提交
> `.app` 的 zip，再 staple 后重打 tar.gz。

本仓库的 CI 不配置 Developer ID；没有账号时 release 产物是 ad-hoc 签名。

## 图标

`AppIcon.svg` 是源文件；`AppIcon.icns` 已入库。重新生成：

```bash
rsvg-convert -w 1024 -h 1024 AppIcon.svg -o /tmp/icon.png
# 用 iconutil 生成 AppIcon.icns（见 git 历史或 make-app 文档）
```

## 验证

```bash
file dist/gain-standalone            # universal binary: x86_64 + arm64
codesign --verify --strict "dist/Gain Example.app"
/usr/libexec/PlistBuddy -c Print "dist/Gain Example.app/Contents/Info.plist"
"dist/Gain Example.app/Contents/MacOS/standalone" --backend dummy --headless \
    --seconds 1 --print-status --data-dir /tmp/app-smoke
```

本机实测（macOS 12.7.6 / Intel）：universal 产物、ad-hoc 校验通过；x86_64 slice 以
CoreAudio output-only 48 kHz/256 运行。
