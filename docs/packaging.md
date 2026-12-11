# Packaging and CI

## CI (`.github/workflows/release.yml`)

Runs on pushes to `main`, pull requests, `v*` tags and manual dispatch.

| Job | Runner | Produces |
| --- | --- | --- |
| `test` | `ubuntu-26.04` | fmt, clippy `-D warnings`, `cargo test` |
| `deb-appimage` (x86_64) | `ubuntu-26.04` | `.deb`, `.AppImage` |
| `deb-appimage` (aarch64) | `ubuntu-26.04-arm` | `.deb`, `.AppImage` |
| `pacman` | `archlinux:base-devel` container | `.pkg.tar.zst` via `makepkg` |
| `release` (tags only) | `ubuntu-26.04` | **Draft** GitHub release with every artifact + `PKGBUILD`, notes from the tag's `CHANGELOG.md` section; publish it by hand |

Each package job installs or runs **the packaged binary** and runs
`rapidimg --decode-check` over `tests/fixtures/` (RAF, HEIC 8/10-bit, AVIF, JXL, JPEG, PNG)
before uploading. The PKGBUILD's `check()` runs the same canary.

Action versions and runner labels are pinned exactly; bump them together.

## Releasing

1. Bump `version` in the rapidimg manifests and `pkgver` in `packaging/PKGBUILD`, update
   `Cargo.lock`, and add a dated `CHANGELOG.md` section.
2. Commit, tag `vX.Y.Z`, and push. CI builds and verifies the packages before creating a draft.
3. Check the draft's notes and assets, then publish it.

## Local builds

```sh
# Arch
cd packaging && makepkg -si           # downloads the tagged source tarball
# Debian/Ubuntu
cargo install cargo-deb && cargo deb  # target/debian/rapidimg_<ver>_<arch>.deb
# AppImage (needs linuxdeploy + appimagetool on PATH)
packaging/appimage.sh                 # target/rapidimg-<ver>-<arch>.AppImage
```

## Runtime dependencies

The binary links `libxkbcommon`, `liblzma`, `libjxl`/`libjxl_threads`, `libavif` and `libheif`
(≥ 1.21) directly (cargo-deb's `$auto` picks up libjxl, libavif and libheif); Wayland, EGL,
xkbcommon and fontconfig (fallback glyphs) are loaded at runtime with `dlopen`, and libheif loads its HEVC decoder as a plugin, so
automatic dependency detection misses them. They are listed explicitly:

- Arch: `wayland libglvnd libxkbcommon fontconfig xz libjxl libavif libheif`
  (Arch's libheif pulls in libde265)
- Debian: `$auto, libwayland-client0, libwayland-egl1, libegl1, libxkbcommon0, libfontconfig1,
  libheif-plugin-libde265`
- AppImage: bundles non-core libs, never `libEGL`, `libwayland-*` or `libc`, so the host GPU
  and compositor stack is used. It runs on hosts whose glibc is at least as new as the build
  runner's (Ubuntu 26.04). libheif's codec plugins are not bundled: on a host without the
  libde265 plugin, libheif fails and HEIF decodes through the built-in heic-rs (slower only on
  large single-picture files).

Jump to file uses the existing Wayland connection for clipboard support; it does not add X11 or
require a clipboard command-line tool.

## Installed files

```text
/usr/bin/rapidimg
/usr/share/applications/rapidimg.desktop
/usr/share/icons/hicolor/scalable/apps/rapidimg.svg
/usr/share/rapidimg/noctalia/colors.toml      # Noctalia template
/usr/share/licenses/rapidimg/LICENSE          # Arch
```
