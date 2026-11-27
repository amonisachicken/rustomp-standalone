#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Install the standalone app for the current user (no root required).
# PREFIX defaults to ~/.local; pass a prefix as the first argument to override.
set -eu

PREFIX="${1:-$HOME/.local}"
HERE="$(cd "$(dirname "$0")" && pwd)"
APP_NAME="__APP_NAME__"
SLUG="__SLUG__"
BIN="__BIN__"

install -d "$PREFIX/bin"
install -m 0755 "$HERE/bin/$BIN" "$PREFIX/bin/$BIN"
install -d "$PREFIX/share/applications"
install -m 0644 "$HERE/share/applications/$SLUG.desktop" "$PREFIX/share/applications/$SLUG.desktop"
install -d "$PREFIX/share/icons/hicolor/512x512/apps"
install -m 0644 "$HERE/share/icons/hicolor/512x512/apps/$SLUG.png" \
    "$PREFIX/share/icons/hicolor/512x512/apps/$SLUG.png"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$PREFIX/share/applications" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f "$PREFIX/share/icons/hicolor" >/dev/null 2>&1 || true
fi

echo "Installed $APP_NAME to $PREFIX/bin/$BIN"
echo "Launch it from your application menu or run: $BIN"
