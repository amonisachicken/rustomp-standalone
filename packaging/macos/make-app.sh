#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Wrap a standalone binary into a macOS .app bundle, ad-hoc/Developer ID sign it
# and produce a tar.gz + SHA2SUMS release archive.
#
# Usage:
#   make-app.sh --binary <path> --name "Gain Example" --app-id <id> \
#               --version <semver> --out <dir> [--icon <icns>] [--copyright <text>]
#
# Prints one "ARTIFACT: <absolute path>" line for the tar.gz on success.
set -euo pipefail

BINARY=""
NAME=""
APP_ID=""
VERSION=""
OUT="dist"
ICON=""
COPYRIGHT=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --binary) BINARY="$2"; shift 2 ;;
        --name) NAME="$2"; shift 2 ;;
        --app-id) APP_ID="$2"; shift 2 ;;
        --version) VERSION="$2"; shift 2 ;;
        --out) OUT="$2"; shift 2 ;;
        --icon) ICON="$2"; shift 2 ;;
        --copyright) COPYRIGHT="$2"; shift 2 ;;
        -h|--help) sed -n '2,16p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done

for required in BINARY NAME APP_ID VERSION; do
    if [[ -z "${!required}" ]]; then
        echo "missing --$(echo "$required" | tr '[:upper:]_' '[:lower:]-')" >&2
        exit 2
    fi
done
if [[ ! -f "$BINARY" ]]; then
    echo "binary not found: $BINARY" >&2
    exit 1
fi
if ! file "$BINARY" | grep -q "Mach-O"; then
    echo "$BINARY does not look like a Mach-O binary" >&2
    exit 1
fi

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ICON="${ICON:-$HERE/AppIcon.icns}"
APP_NAME="$NAME.app"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/rustomp-app.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
APP="$WORK/$APP_NAME"

mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
install -m 0755 "$BINARY" "$APP/Contents/MacOS/standalone"
install -m 0644 "$ICON" "$APP/Contents/Resources/AppIcon.icns"

PLIST="$APP/Contents/Info.plist"
cat > "$PLIST" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict/>
</plist>
PLIST
plist_add() {
    /usr/libexec/PlistBuddy -c "Add :$1 $2 $3" "$PLIST" >/dev/null
}
plist_add CFBundleDevelopmentRegion string en
plist_add CFBundleDisplayName string "$NAME"
plist_add CFBundleName string "$NAME"
plist_add CFBundleExecutable string standalone
plist_add CFBundleIdentifier string "$APP_ID"
plist_add CFBundleInfoDictionaryVersion string 6.0
plist_add CFBundlePackageType string APPL
plist_add CFBundleShortVersionString string "$VERSION"
plist_add CFBundleVersion string "$VERSION"
plist_add CFBundleIconFile string AppIcon
plist_add LSMinimumSystemVersion string 11.0
plist_add NSHighResolutionCapable bool true
plist_add NSPrincipalClass string NSApplication
plist_add NSMicrophoneUsageDescription string "$NAME needs microphone access to process your audio input."
if [[ -n "$COPYRIGHT" ]]; then
    plist_add NSHumanReadableCopyright string "$COPYRIGHT"
fi

# Signing: Developer ID when explicitly requested, otherwise ad-hoc so the app
# can be run locally by right-clicking -> Open.
if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
    echo "codesign: using identity $MACOS_SIGN_IDENTITY"
    codesign --force --deep --options runtime --timestamp \
        --sign "$MACOS_SIGN_IDENTITY" "$APP"
else
    echo "codesign: ad-hoc (set MACOS_SIGN_IDENTITY for Developer ID)"
    codesign --force --deep --sign - "$APP"
fi
codesign --verify --strict "$APP" >/dev/null 2>&1 || {
    echo "codesign verification failed" >&2
    exit 1
}

mkdir -p "$OUT"
SLUG="$(echo "$NAME" | tr '[:upper:] ' '[:lower:]-' | tr -cd 'a-z0-9-')"
ARCHIVE="$OUT/${SLUG}-${VERSION}-macOS.tar.gz"
README="$WORK/README.txt"
cat > "$README" <<TXT
$NAME $VERSION — standalone app (macOS 11+, universal)

Install:
  1. Move "$APP_NAME" to /Applications (or anywhere you like).
  2. The first launch asks for microphone access. This is required to process
     the audio input; the app does not record or send audio anywhere.
  3. If macOS blocks an unsigned build, right-click the app and choose Open.

Files are written to:
  ~/.rustomp-standalone/$APP_ID/
    audio.toml   audio settings
    state.toml   last-session parameter values (not a preset library)
    logs/        diagnostic log

This build is $( [[ -n "${MACOS_SIGN_IDENTITY:-}" ]] && echo "Developer ID signed" || echo "ad-hoc signed (not notarized)" ).
TXT
COPYFILE_DISABLE=1 tar -czf "$ARCHIVE" -C "$WORK" "$APP_NAME" README.txt
(cd "$OUT" && shasum -a 256 "$(basename "$ARCHIVE")" > "$(basename "$ARCHIVE").sha256")

ABS_ARCHIVE="$(cd "$(dirname "$ARCHIVE")" && pwd)/$(basename "$ARCHIVE")"
echo "ARTIFACT: $ABS_ARCHIVE"
echo "ARTIFACT: $ABS_ARCHIVE.sha256"
