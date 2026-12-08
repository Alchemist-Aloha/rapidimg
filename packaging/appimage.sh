#!/usr/bin/env bash
# Build target/rapidimg-<ver>-<arch>.AppImage. Run on an old-glibc base (e.g. Ubuntu 22.04).
# Needs linuxdeploy and appimagetool on PATH. Host GPU/Wayland/libc libs are never bundled.
set -euo pipefail
cd "$(dirname "$0")/.."
ver=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(uname -m)
cargo build --release --locked
app=target/AppDir
rm -rf "$app"
linuxdeploy --appdir "$app" \
  --executable target/release/rapidimg \
  --desktop-file packaging/rapidimg.desktop \
  --icon-file packaging/rapidimg.svg \
  --exclude-library 'libvulkan.so*' \
  --exclude-library 'libwayland-client.so*' \
  --exclude-library 'libc.so*'
ARCH=$arch appimagetool "$app" "target/rapidimg-$ver-$arch.AppImage"
