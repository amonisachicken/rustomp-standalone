#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Build a plugin's standalone binary for Windows x86_64 and package it as a zip.
# Run from a shell where the MSVC toolchain is available (Developer PowerShell, or
# an MSYS2 bash with vcvars already loaded). For ASIO builds the Steinberg ASIO
# SDK must be installed and CPAL_ASIO_DIR must point at its root.
#
# Usage:
#   build-windows.sh --package gain-example --bin gain-standalone \
#       --name "Gain Example" --app-id com.example.gain.standalone \
#       --version 0.1.0 [--features standalone] [--asio] [--out dist]
set -euo pipefail

PACKAGE=""; BIN=""; NAME=""; APP_ID=""; VERSION=""; FEATURES="standalone"; OUT="dist"; ASIO=0
while [[ $# -gt 0 ]]; do
    case "$1" in
        --package) PACKAGE="$2"; shift 2 ;;
        --bin) BIN="$2"; shift 2 ;;
        --name) NAME="$2"; shift 2 ;;
        --app-id) APP_ID="$2"; shift 2 ;;
        --version) VERSION="$2"; shift 2 ;;
        --features) FEATURES="$2"; shift 2 ;;
        --asio) ASIO=1; shift ;;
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

if [[ "$ASIO" -eq 1 ]]; then
    case ",$FEATURES," in
        *,asio,*) : ;;
        *) FEATURES="$FEATURES,asio" ;;
    esac
    if [[ -z "${CPAL_ASIO_DIR:-}" ]]; then
        echo "--asio needs CPAL_ASIO_DIR pointing at the ASIO SDK root" >&2
        echo "  (the directory containing common/asio.h and host/asiodrivers.h)" >&2
        exit 1
    fi
fi

if ! command -v cargo >/dev/null 2>&1; then
    echo "cargo is not on PATH" >&2
    exit 1
fi

echo "==> cargo build --release --locked -p $PACKAGE --features $FEATURES --bin $BIN (x86_64-pc-windows-msvc)"
"$CARGO" build --release --locked -p "$PACKAGE" --features "$FEATURES" --bin "$BIN" \
    --target x86_64-pc-windows-msvc

mkdir -p "$OUT"
PACK_ARGS=(
    --binary "target/x86_64-pc-windows-msvc/release/$BIN.exe"
    --bin-name "$BIN"
    --name "$NAME"
    --app-id "$APP_ID"
    --version "$VERSION"
    --out "$OUT"
)
if [[ "$ASIO" -eq 1 ]]; then PACK_ARGS+=(--asio); fi
packaging/windows/make-zip.sh "${PACK_ARGS[@]}"
