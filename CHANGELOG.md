# Changelog

All notable changes to this project are documented here. Format:
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.0] - 2026-12-08

### Changed

- Opening an image or archive now shows the first image (or an error) in the first window
  frame, rather than mapping an empty canvas during a slow decode. Folder and `--gallery`
  launches still show the grid without waiting for a full-size image.
- Large folders populate the gallery sooner by scanning the folder once on open.
- JPEG XL decodes about 2.5× faster (24 MP: 423 → 170 ms) by converting jxl-oxide's float
  planes to RGBA in parallel instead of through its single-threaded sample stream.
- Still WebP decodes through libwebp by default (vendored, statically linked), about 2.7× faster
  (24 MP: 330 → 116 ms). Animated WebP and `--no-default-features` builds still use image-webp.
- Gallery thumbnails are faster. The 24 MP → 256 px resize now super-samples instead of running
  a full Lanczos3 pass (≈40 → 2 ms), so a 24 MP JPEG thumbnail takes 71 ms instead of 125 ms.
  `resize` no longer copies its source.
- PNG decodes about 15% faster (24 MP: 177 → 149 ms): alpha is added in parallel.
- Still PNGs skip a scan of the compressed image data when checking for animation. PNG
  comments containing `acTL` no longer prevent a still image from opening.
- AVIF decodes about 25% faster (24 MP: 190 → 146 ms); gray/RGB → RGBA expansion for WebP,
  PNG and others is parallel.

### Added

- Settings page (`Ctrl+,`): default display size, mouse wheel, folder-end behavior, sort key
  and order, info overlay trigger, color scheme and mode, and click-to-rebind key bindings.
  Changes apply at once and are saved to `rapidimg.toml` with your comments kept.
- Live config: editing `~/.config/rapidimg/rapidimg.toml` applies without a restart; an
  invalid file is reported once and ignored.
- `view.default_size`: `shrink`, `fit`, `fit_width`, `fit_height`, `fill`, `actual`.
- Info overlay shows the file name, the folder position (`14 of 128`), image count, total size,
  sort order and modified time, plus image and EXIF details. `overlay.trigger` can show it on
  mouse movement or only while `i` is held.
- `created` sort order (file birth time).
- Color schemes: KDE (`kdeglobals`), GNOME (libadwaita and the portal accent color), and
  built-in Dracula, Tokyo Night, GitHub, Nord, Gruvbox, Catppuccin, Solarized, One and Rosé Pine.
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
- Configurable keybindings and `rapidimg.toml` (renamed from `config.toml`).
- `--decode-check` headless canary; `log`/`env_logger` logging (`RUST_LOG`).
- Packaging: PKGBUILD, `.deb`, AppImage; GitHub Actions building and verifying all three.

[Unreleased]: https://github.com/Alchemist-Aloha/rapidimg/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/Alchemist-Aloha/rapidimg/releases/tag/v0.1.0
