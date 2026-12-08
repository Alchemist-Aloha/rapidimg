#!/usr/bin/env bash
# Build target/rapidimg-<ver>-<arch>.AppImage from target/release/rapidimg.
# The AppImage runs on hosts whose glibc is at least the build host's. Needs linuxdeploy and appimagetool on PATH
# (set APPIMAGE_EXTRACT_AND_RUN=1 where FUSE is unavailable). Host GPU/Wayland/libc are never bundled.
set -euo pipefail
cd "$(dirname "$0")/.."
ver=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(uname -m)
[ -x target/release/rapidimg ] || cargo build --release --locked
app=target/AppDir
rm -rf "$app"
linuxdeploy --appdir "$app" \
  --executable target/release/rapidimg \
  --desktop-file packaging/rapidimg.desktop \
  --icon-file packaging/rapidimg.svg \
  --exclude-library 'libvulkan.so*' \
  --exclude-library 'libwayland-client.so*' \
  --exclude-library 'libwayland-cursor.so*' \
  --exclude-library 'libwayland-egl.so*' \
  --exclude-library 'libc.so*'
install -Dm644 packaging/noctalia/colors.toml "$app/usr/share/rapidimg/noctalia/colors.toml"
ARCH=$arch appimagetool "$app" "target/rapidimg-$ver-$arch.AppImage"
