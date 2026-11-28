#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Assemble a Windows x86_64 release folder (exe + README + SHA256SUMS) and zip
# it. Prints "ARTIFACT: <path>" lines on success.
#
# Usage:
#   make-zip.sh --binary <path> --bin-name <name> --name "Gain Example" \
#               --app-id <id> --version <semver> --out <dir> [--asio]
set -euo pipefail

BINARY=""
BIN_NAME=""
NAME=""
APP_ID=""
VERSION=""
OUT="dist"
ASIO=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --binary) BINARY="$2"; shift 2 ;;
        --bin-name) BIN_NAME="$2"; shift 2 ;;
        --name) NAME="$2"; shift 2 ;;
        --app-id) APP_ID="$2"; shift 2 ;;
        --version) VERSION="$2"; shift 2 ;;
        --out) OUT="$2"; shift 2 ;;
        --asio) ASIO=1; shift ;;
        -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
for required in BINARY BIN_NAME NAME APP_ID VERSION; do
    if [[ -z "${!required}" ]]; then
        echo "missing --$(echo "$required" | tr '[:upper:]_' '[:lower:]-')" >&2
        exit 2
    fi
done
[[ -f "$BINARY" ]] || { echo "binary not found: $BINARY" >&2; exit 1; }
command -v 7z >/dev/null || { echo "7z is required to create the zip" >&2; exit 1; }

SLUG="$(echo "$NAME" | tr '[:upper:] ' '[:lower:]-' | tr -cd 'a-z0-9-')"
STAGE="$(mktemp -d "${TMPDIR:-/tmp}/rustomp-win.XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT
DIR_NAME="${SLUG}-${VERSION}-Windows-x86_64"
if [[ "$ASIO" -eq 1 ]]; then
    # Keep ASIO and WASAPI packages distinguishable; they have different
    # dependency/licensing notes.
    DIR_NAME="${DIR_NAME}-asio"
fi
ROOT="$STAGE/$DIR_NAME"
mkdir -p "$ROOT"

install -m 0755 "$BINARY" "$ROOT/$BIN_NAME.exe" 2>/dev/null || cp "$BINARY" "$ROOT/$BIN_NAME.exe"

ASIO_NOTE=""
if [[ "$ASIO" -eq 1 ]]; then
    ASIO_NOTE="$(cat <<'EOF'

ASIO
----
This build includes the optional ASIO backend. It needs a 64-bit ASIO driver
installed by the audio interface vendor (the driver is not bundled). Settings
are made in the interface control panel, reachable from the app audio settings
("Open ASIO driver panel") when supported by the driver.

Built with the Steinberg ASIO SDK. ASIO is a trademark of Steinberg Media
Technologies GmbH. No ASIO SDK sources or driver binaries are included in this
archive.
EOF
)"
fi

cat > "$ROOT/README.txt" <<TXT
$NAME $VERSION — standalone app (Windows x86_64)

Run:
  $BIN_NAME.exe

The app has no console window. Command line options are available when it is
started from a terminal, for example:
  $BIN_NAME.exe --backend dummy --headless --seconds 5 --print-status

Audio backends:
  * WASAPI (shared mode) is used by default and needs no extra software.
  * ASIO is available only in builds made with the ASIO feature.$ASIO_NOTE

Data files:
  %USERPROFILE%\\.rustomp-standalone\\$APP_ID\\
    audio.toml   audio device/format settings
    state.toml   last session's parameter values
    logs\\standalone.log

Windows SmartScreen:
  This build is not Authenticode-signed. Windows may show "Windows protected
  your PC". Choose "More info" -> "Run anyway" only if the SHA256 of the .exe
  matches SHA256SUMS in this folder:
    certutil -hashfile $BIN_NAME.exe SHA256

Microsoft Visual C++ runtime:
  The executable uses the Visual C++ 2015-2022 x64 runtime
  (VCRUNTIME140.dll / VCRUNTIME140_1.dll / MSVCP140.dll). It ships with current
  Windows 10/11 and with the Visual C++ Redistributable
  (https://aka.ms/vs/17/release/vc_redist.x64.exe); install that if Windows
  reports a missing DLL.

Uninstall: delete the folder and %USERPROFILE%\\.rustomp-standalone\\$APP_ID\\.
TXT

(
    cd "$ROOT"
    sha256sum "$BIN_NAME.exe" README.txt > SHA256SUMS
)

mkdir -p "$OUT"
OUT_ABS="$(cd "$OUT" && pwd)"
ARCHIVE="$OUT_ABS/${DIR_NAME}.zip"
rm -f "$ARCHIVE"
(
    cd "$STAGE"
    # -mx=9: best compression; the executable is already compressed by the
    # linker, so this mostly helps the README.
    7z a -tzip -mx=9 "$ARCHIVE" "$DIR_NAME" >/dev/null
)
(
    cd "$OUT_ABS"
    sha256sum "$(basename "$ARCHIVE")" > "$(basename "$ARCHIVE").sha256"
)
echo "ARTIFACT: $ARCHIVE"
echo "ARTIFACT: $ARCHIVE.sha256"
