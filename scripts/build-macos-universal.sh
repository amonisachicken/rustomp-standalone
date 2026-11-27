#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Build a plugin's standalone binary for both macOS architectures, lipo them
# into one universal binary and wrap it with packaging/macos/make-app.sh.
#
# Usage:
#   build-macos-universal.sh --package gain-example --bin gain-standalone \
#       --name "Gain Example" --app-id com.example.gain.standalone \
#       --version 0.1.0 [--features standalone] [--out dist]
set -euo pipefail

PACKAGE=""
BIN=""
NAME=""
APP_ID=""
VERSION=""
FEATURES="standalone"
OUT="dist"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --package) PACKAGE="$2"; shift 2 ;;
        --bin) BIN="$2"; shift 2 ;;
        --name) NAME="$2"; shift 2 ;;
        --app-id) APP_ID="$2"; shift 2 ;;
        --version) VERSION="$2"; shift 2 ;;
        --features) FEATURES="$2"; shift 2 ;;
        --out) OUT="$2"; shift 2 ;;
        -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
for required in PACKAGE BIN NAME APP_ID VERSION; do
    if [[ -z "${!required}" ]]; then echo "missing --$(echo "$required" | tr '[:upper:]_' '[:lower:]-')" >&2; exit 2; fi
done

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
CARGO="${CARGO:-cargo}"
TARGETS=(x86_64-apple-darwin aarch64-apple-darwin)
for target in "${TARGETS[@]}"; do
    if ! rustc --print target-libdir --target "$target" >/dev/null 2>&1; then
        echo "Rust target $target is not installed. Install rustup and run:" >&2
        echo "  rustup target add ${TARGETS[*]}" >&2
        exit 1
    fi
    echo "==> cargo build --release --target $target -p $PACKAGE --features $FEATURES --bin $BIN"
    "$CARGO" build --release --target "$target" -p "$PACKAGE" \
        --features "$FEATURES" --bin "$BIN" --locked
done

mkdir -p "$OUT"
UNIVERSAL="$OUT/$BIN"
lipo -create -output "$UNIVERSAL" \
    "target/x86_64-apple-darwin/release/$BIN" \
    "target/aarch64-apple-darwin/release/$BIN"
echo "lipo: $(lipo -info "$UNIVERSAL")"

packaging/macos/make-app.sh \
    --binary "$UNIVERSAL" \
    --name "$NAME" \
    --app-id "$APP_ID" \
    --version "$VERSION" \
    --out "$OUT" \
    --copyright "rustomp-standalone"
