#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Assemble a reproducible Linux tar.gz with the binary, .desktop file, icon and
# install.sh. Prints "ARTIFACT: <path>" lines on success.
#
# Usage: make-tar.sh --binary <path> --bin-name <name> --name "Gain Example" \
#                    --app-id <id> --version <semver> --out <dir> [--icon png]
set -euo pipefail

BINARY=""; BIN_NAME=""; NAME=""; APP_ID=""; VERSION=""; OUT="dist"; ICON=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --binary) BINARY="$2"; shift 2 ;;
        --bin-name) BIN_NAME="$2"; shift 2 ;;
        --name) NAME="$2"; shift 2 ;;
        --app-id) APP_ID="$2"; shift 2 ;;
        --version) VERSION="$2"; shift 2 ;;
        --out) OUT="$2"; shift 2 ;;
        --icon) ICON="$2"; shift 2 ;;
        -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
for required in BINARY BIN_NAME NAME APP_ID VERSION; do
    if [[ -z "${!required}" ]]; then echo "missing required argument" >&2; exit 2; fi
done
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ICON="${ICON:-$HERE/icon.png}"
[[ -f "$BINARY" ]] || { echo "binary not found: $BINARY" >&2; exit 1; }
[[ -f "$ICON" ]] || { echo "icon not found: $ICON" >&2; exit 1; }

SLUG="$(echo "$NAME" | tr '[:upper:] ' '[:lower:]-' | tr -cd 'a-z0-9-')"
STAGE="$(mktemp -d "${TMPDIR:-/tmp}/rustomp-linux.XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT
ROOT="$STAGE/${SLUG}-${VERSION}-linux-x86_64"
mkdir -p "$ROOT/bin" "$ROOT/share/applications" "$ROOT/share/icons/hicolor/512x512/apps"

install -m 0755 "$BINARY" "$ROOT/bin/$BIN_NAME"
install -m 0644 "$ICON" "$ROOT/share/icons/hicolor/512x512/apps/$SLUG.png"
sed -e "s|__APP_NAME__|$NAME|g" -e "s|__BIN__|$BIN_NAME|g" -e "s|__SLUG__|$SLUG|g" \
    "$HERE/standalone.desktop.in" > "$ROOT/share/applications/$SLUG.desktop"
sed -e "s|__APP_NAME__|$NAME|g" -e "s|__BIN__|$BIN_NAME|g" -e "s|__SLUG__|$SLUG|g" \
    "$HERE/install.sh" > "$ROOT/install.sh"
chmod 0755 "$ROOT/install.sh"

cat > "$ROOT/README.txt" <<TXT
$NAME $VERSION — standalone app (Linux x86_64)

Install for the current user:
  ./install.sh
or install system-wide:
  sudo ./install.sh /usr/local

Run:
  $BIN_NAME
or launch "$NAME" from your application menu.

Requirements: X11 (or XWayland), ALSA/PipeWire, and optionally JACK.
Files are written to ~/.rustomp-standalone/$APP_ID/.
TXT

mkdir -p "$OUT"
ARCHIVE="$OUT/${SLUG}-${VERSION}-Linux-x86_64.tar.gz"
tar --sort=name --owner=0 --group=0 --numeric-owner \
    --mtime='UTC 2026-01-01' -czf "$ARCHIVE" -C "$STAGE" "$(basename "$ROOT")"
(cd "$OUT" && sha256sum "$(basename "$ARCHIVE")" > "$(basename "$ARCHIVE").sha256")
ABS="$(cd "$(dirname "$ARCHIVE")" && pwd)/$(basename "$ARCHIVE")"
echo "ARTIFACT: $ABS"
echo "ARTIFACT: $ABS.sha256"
