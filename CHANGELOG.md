# Changelog

All notable changes to this project are documented here. Format:
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Wayland-only GPUI + gpui-kit viewer: fit/zoom-to-cursor/pan, rotate/flip, fullscreen,
  floating bottom pill with RAW status, EXIF card, gallery grid, Ctrl+P jump palette,
  trash with undo.
- Decoders: JPEG, PNG/APNG, WebP (static + animated), GIF (animated), JPEG XL, AVIF,
  HEIF/HEIC 8/10-bit, QOI, PSD, Radiance HDR, BMP, TIFF, ICO, ~40 camera RAW formats with
  embedded-preview-then-full development.
- Directory and in-memory archive sources: zip/cbz, tar(.gz/.zst/.xz), 7z/cb7, optional rar.
- Prefetch on a dedicated decode pool, cancellation, byte-bounded texture cache.
- Folder boundary modes and sibling-folder jumps.
- Noctalia palette integration with live reload and portal dark/light.
- Configurable keybindings and `config.toml`.
- `--decode-check` headless canary; `log`/`env_logger` logging (`RUST_LOG`).
- Packaging: PKGBUILD, `.deb`, AppImage; GitHub Actions building and verifying all three.
