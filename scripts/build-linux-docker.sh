#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Build the Linux x86_64 standalone binary inside the pinned Debian image and
# assemble the release tar.gz. Requires Docker.
#
# Usage:
#   build-linux-docker.sh --package gain-example --bin gain-standalone \
#       --name "Gain Example" --app-id com.example.gain.standalone \
#       --version 0.1.0 [--features standalone,jack] [--out dist]
set -euo pipefail

PACKAGE=""; BIN=""; NAME=""; APP_ID=""; VERSION=""; FEATURES="standalone,jack"; OUT="dist"
while [[ $# -gt 0 ]]; do
    case "$1" in
        --package) PACKAGE="$2"; shift 2 ;;
        --bin) BIN="$2"; shift 2 ;;
        --name) NAME="$2"; shift 2 ;;
        --app-id) APP_ID="$2"; shift 2 ;;
        --version) VERSION="$2"; shift 2 ;;
        --features) FEATURES="$2"; shift 2 ;;
        --out) OUT="$2"; shift 2 ;;
        -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
for required in PACKAGE BIN NAME APP_ID VERSION; do
    if [[ -z "${!required}" ]]; then echo "missing --$(echo "$required" | tr '[:upper:]_' '[:lower:]-')" >&2; exit 2; fi
done

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
command -v docker >/dev/null || { echo "docker is required" >&2; exit 1; }
IMAGE="${RUSTOM_LINUX_IMAGE:-rustomp-standalone-linux-dev}"
if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
    echo "==> building Linux dev image ($IMAGE)"
    docker build -t "$IMAGE" -f packaging/linux/Dockerfile .
fi

mkdir -p "$OUT"
echo "==> cargo build --release -p $PACKAGE --features $FEATURES --bin $BIN (Linux x86_64)"
docker run --rm -v "$ROOT":/work \
    -v rustomp-cargo-registry:/usr/local/cargo/registry \
    -v rustomp-target-linux:/target \
    -e CARGO_TARGET_DIR=/target -w /work "$IMAGE" bash -c "
        set -euo pipefail
        cargo build --release --locked -p '$PACKAGE' --features '$FEATURES' --bin '$BIN'
        packaging/linux/make-tar.sh \
            --binary /target/release/'$BIN' \
            --bin-name '$BIN' \
            --name '$NAME' \
            --app-id '$APP_ID' \
            --version '$VERSION' \
            --out '/work/$OUT'
    "
