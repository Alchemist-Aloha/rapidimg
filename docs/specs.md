# `rapidimg` Technical Specification

`rapidimg` is a Wayland-only, GPU-accelerated Linux image viewer written in Rust using `gpui` and `gpui-kit`. It is designed for instant startup, multi-threaded SIMD image decoding, native in-memory archive browsing without disk extraction, camera RAW and HEIF support, and a minimal Material 3 interface styled dynamically from Noctalia's active palette.

---

## 1. Core Architecture & Tech Stack

### 1.1 UI & Rendering (Wayland-Only)

* **Framework:** `gpui` + `gpui-kit` (`longbridge/gpui-kit`) for windowing, layout, action dispatch, and minimal Material 3 primitives.
* **Backend:** Linux Wayland-only (`wayland-client` via GPUI's native Wayland platform layer). Zero X11/XCB dependencies and no XWayland fallback.
* **GPU Acceleration:** GPUI's Vulkan/Blade rendering pipeline handles compositing, smooth pan/zoom transforms, rotation, and fractional HiDPI scaling on the GPU. Decoded pixel buffers upload directly as `gpui::RenderImage` textures.
* **Window Behavior:** Native `xdg-shell` client-side decorations (or borderless mode for tiling compositors like Hyprland, configurable). Supports `wp-fractional-scale-v1` and `wp-viewporter` for crisp 1:1 pixel rendering on HiDPI displays.

### 1.2 High-Speed Decoding Pipeline

To keep keypress-to-frame latency as low as possible, `rapidimg` sniffs magic bytes (`infer` or custom header checks) and dispatches directly to the fastest Rust-native decoders:

| Format | Crate | Rationale |
| --- | --- | --- |
| **PNG / APNG** | `png` (`image-png`) | Fastest PNG decoder available (~410 MP/s avg, AVX-512/NEON `simd_adler32` and in-place unfiltering) |
| **JPEG** | `zune-jpeg` | SIMD-accelerated IDCT and chroma upsampling; rivals `libjpeg-turbo` in pure Rust |
| **Camera RAW** (`.raf`, `.dng`, `.cr2`, `.cr3`, `.nef`, `.arw`, `.rw2`, `.orf`, `.pef`, `.x3f`, ~40 formats) | `flashraw` | Pure-Rust, memory-safe RAW parser and decoder with SIMD/GPU acceleration, instant embedded preview/metadata access, and single fused-pass development |
| **HEIF / HEIC** (`.heif`, `.heic`, `.hif`) | `heic-rs` (or `zune-heic`) + optional `libheif-rs` feature | Pure-Rust default handles ISOBMFF containers, grid tiles, 8/10-bit, 4:2:0/4:2:2/4:4:4, and rotation with zero C/CMake dependencies |
| **WebP** | `image-webp` (or `libwebp-sys` feature) | Fast pure-Rust decoding for static and animated WebP |
| **JPEG XL** | `jxl-oxide` | Pure-Rust JXL decoding |
| **AVIF** | `avif-decode` / `rav1d` | Safe, fast AV1 still-image decoding |
| **QOI / PSD / HDR** | `zune-qoi`, `zune-psd`, `zune-hdr` | Fast SIMD-backed secondary formats |
| **Fallback (GIF, BMP, TIFF, ICO)** | `image` (minimal features) | Catch-all for legacy formats |
| **Resizing / Thumbnails** | `fast_image_resize` | SIMD-accelerated (AVX2/AVX-512/NEON) Lanczos3/Mitchell downscaling for gallery thumbnails and mipmaps |
| **EXIF / Orientation** | `kamadak-exif` | Zero-copy EXIF parsing for auto-rotation and HUD metadata |

### 1.3 Two-Stage RAW Pipeline (`flashraw`)

Full sensor demosaicing on 24 to 60 MP RAW files adds noticeable latency when flipping quickly through a shoot. `rapidimg` takes advantage of `flashraw`'s split between container parsing and sensor decoding:

1. **Stage 1: Instant Embedded Preview (under 15 ms).** Open the file handle with `flashraw` to extract metadata and the largest embedded JPEG preview without decoding sensor data. Pipe that preview straight into `zune-jpeg` and upload to GPUI so the image appears immediately. Gallery thumbnails (`g`) exclusively use embedded previews (falling back to half-size demosaic only if a RAW file has no embedded preview).
2. **Stage 2: Background Full Development.** Once the user pauses on an image for `raw.decode_delay_ms` (default `150ms`) or zooms past `100%`, dispatch `FlashRaw::decode` on the `rayon` worker pool. Run `flashraw`'s fused-pass development (demosaic, camera white balance, ICC color conversion) and hot-swap the `RenderImage` texture in place without resetting zoom or pan.
3. **Archive Compatibility:** Because `MediaSource::read_bytes` returns an in-memory buffer, RAW files packed inside `.zip` or `.tar` archives pass directly into `flashraw` from memory with no `/tmp` extraction.

### 1.4 HEIF / HEIC Pipeline

* **Default Pure-Rust Path (`heic-rs` / `zune-heic`):** Decodes standard phone and camera HEIF/HEIC stills (including multi-tile iPhone grids and 10-bit camera `.hif` files) directly to RGBA8/RGBA16. Respects ISOBMFF `irot` (rotation) and `imir` (mirror) transform boxes natively so orientation matches EXIF expectations. Down-converts 10-bit/16-bit output cleanly with sRGB or Display P3 color handling before GPU texture upload.
* **Optional System Backend (`--features system-libheif`):** Available as a compile-time Cargo feature wrapping `libheif-rs` for users or distro builds that want system `libheif` codec plugins (such as niche HEVC range extensions or auxiliary depth/gain maps). Disabled by default in AppImage builds to prevent missing-codec runtime failures across distros.

### 1.5 Concurrency, Prefetching & Cache

* **Decode Pool:** Dedicated `rayon` thread pool separate from GPUI's main UI thread so decoding never drops a frame.
* **Sliding Window Prefetch:** Automatically decodes `N-1`, `N+1`, and `N+2` in the background (configurable prefetch depth).
* **LRU Texture Cache:** Bounded in-memory LRU cache (default 512 MB, configurable) storing decoded `RenderImage` handles. Evicts distant frames automatically to keep RAM predictable on large 4K and RAW folders.
* **Cancellation:** Rapidly holding `Right` or `l` cancels in-flight decode jobs (including pending full RAW demosaics) for skipped indices via atomic generation counters.

---

## 2. Virtual Source & Archive Engine

`rapidimg` abstracts file access behind a `MediaSource` trait so directories and archives behave identically everywhere in the app.

```rust
pub trait MediaSource: Send + Sync {
    fn list_entries(&self) -> Result<Vec<MediaEntry>>;
    fn read_bytes(&self, entry: &MediaEntry) -> Result<Vec<u8>>;
    fn source_label(&self) -> String;
}

```

### 2.1 Directory Source (`DirSource`)

* **Auto-Load Directory:** Launching `rapidimg /path/to/photo.jpg` immediately decodes `photo.jpg` first (priority decode) while asynchronously scanning `/path/to/` for all supported image files.
* **Sorting:** Natural alphanumeric sort (`natord`) by default; configurable to `name`, `modified`, `created` (birth time, falling back to modified where the filesystem or archive has none), `size`, or `random`, each ascending or descending.
* **Live Watch (Optional):** `notify` watcher to handle added or deleted files in the current directory without crashing.

### 2.2 Archive Source (`ArchiveSource`)

* **Zero Disk Extraction:** Archives are read directly into memory per entry. No `/tmp` extraction and no FUSE mount required.
* **Supported Formats:**
* `.zip`, `.cbz` via `zip` (random-access central directory, near-instant entry reads).
* `.tar`, `.tar.gz`, `.tar.zst`, `.tar.xz` via `tar` + `flate2` / `zstd` / `xz2`.
* `.7z`, `.cb7` via `sevenz-rust` (with solid-block caching so sequential image viewing does not re-decompress the entire solid block on every page).
* `.rar`, `.cbr` via optional `unrar` crate feature (gated for clean distro packaging).


* **Nested Folders in Archives:** Flattened in natural path order (e.g., `ch01/001.jpg`, `ch01/002.jpg`, `ch02/001.jpg`) so arrow-key browsing flows seamlessly across chapters or subfolders.

### 2.3 Folder Navigation (Configurable)

When the user reaches the first or last image in a directory, behavior is controlled by `navigation.folder_boundary` in `rapidimg.toml` (or the settings page):

* `stop`: Halt at the first/last image (shows a subtle Material 3 edge pill indicator).
* `wrap`: Repeat the current folder: loop back to the start/end of the current directory.
* `next_folder` (default): Automatically advance to the next (or previous) sibling directory that contains at least one supported image (or archive, if `include_archives = true`).
* **Explicit Folder Jump:** Dedicated keybinds (`]` / `[` or `Shift+Right` / `Shift+Left`) always jump directly to the next or previous sibling folder regardless of boundary mode.

---

## 3. UI & Design System (Minimal Material 3 + Noctalia)

Following Luciole's restraint, the image owns 100% of the viewport, and UI chrome only appears on demand or as lightweight floating pills.

### 3.1 Color Schemes & Noctalia Palette Integration

`theme.source` selects the color scheme. All schemes map to the same Material 3 roles below and repaint live.

* `noctalia` (default): the system Noctalia palette, as described in this section.
* `kde`: the active KDE color scheme from `$XDG_CONFIG_HOME/kdeglobals` (`[Colors:Window]`, `[Colors:Button]`, `[Colors:Selection]`); dark or light follows the scheme's window background. Watched live.
* `gnome`: libadwaita window colors in the light or dark variant, with `primary` taken from the xdg-desktop-portal accent color (`org.freedesktop.appearance accent-color`, followed live; libadwaita blue when unset).
* `custom`: only `~/.config/rapidimg/colors.toml`.
* Built-in schemes: `dracula`, `tokyo_night`, `github`, `nord`, `gruvbox`, `catppuccin`, `solarized`, `one`, `rose_pine`. Each has dark and light variants (Dracula is dark only) chosen by `theme.mode`.


* **Palette Discovery:** Reads Noctalia's active theme config (honoring `$NOCTALIA_CONFIG_HOME`, falling back to `~/.config/noctalia/`) and loads the active palette JSON from `palettes/<Name>.json` (v5 format) with fallback support for legacy v4 `colorschemes/` paths.
* **Role Mapping:** Maps Noctalia's Material 3 `snake_case` roles directly into `gpui-kit` theme tokens (with fallback parsing for `mPrimary`-style camelCase keys):
* Canvas background: `surface` (or `#000000` when `pure_black` is enabled or in fullscreen).
* Floating pills / HUD / Toolbar: `surface_container` with a subtle `outline_variant` 1px border and `shadow`.
* Primary text / icons: `on_surface`.
* Secondary metadata: `on_surface_variant`.
* Active selection / focus ring / progress bar: `primary` and `on_primary`.
* Hover states: `hover` / `on_hover`.


* **Dark/Light & Live Reload:** Watches the Noctalia config and palette files with `notify` and respects `xdg-desktop-portal` `color-scheme` (`prefer-dark` / `prefer-light`). Theme changes repaint GPUI live without restarting `rapidimg`.

### 3.2 Layout & Components

* **Canvas View (Default):** Full-bleed image surface. Zero permanent toolbars or window chrome.
* **Floating Bottom Pill (Auto-Hide):** Appears on mouse movement near the bottom edge or via toggle (`b`). Displays filename, index (`14 / 128`), zoom percentage, an archive badge when inside an archive, and a `RAW (Preview)` badge that transitions to `RAW` once the full `flashraw` demosaic lands. Uses Material 3 full-pill radius (`9999px`) and 12 to 16px padding.
* **Info Overlay (`i`):** Floating M3 card in the top-left corner with three groups:
  * File: the file name and the folder or archive label.
  * Folder: the position (`14 of 128 (10%)`), total number of images, total size, sort order, and the file's modified time.
  * Image (canvas view only): resolution, format, file size, color space, and EXIF tags (camera, lens, shutter, aperture, ISO, focal length, date taken).
  * `overlay.trigger` sets when it shows:
    * `toggle` (default): the key turns it on and off.
    * `mouse`: it appears on mouse movement and hides after `overlay.hide_delay_ms` idle; the key pins it.
    * `hold`: it shows only while the key is held down.
* **Default Display Size:** `view.default_size` sets how each newly shown image is sized:
  * `shrink` (default): fit to the window, never upscale.
  * `fit`, `fit_width`, `fit_height`.
  * `fill`: cover the window.
  * `actual`: 100%.
  Fit (`f`), 100% (`1`) and zoom keys override it for the current image; double-click toggles between 100% and the default.
* **Gallery / Thumbnail Grid (`g` or `Tab`):** Virtualized GPU-accelerated grid view (using `gpui-kit` virtual list/grid primitives) with `fast_image_resize` thumbnails. Supports keyboard navigation (`hjkl`/arrows) and instant jump back to canvas view.
* **Command / Jump Palette (`Ctrl+P`):** Fuzzy-find any filename inside the current folder or archive.

### 3.3 Settings Page (`Ctrl+,`)

A scrollable M3 card over a dimmed canvas. It is mouse-driven; `Escape`, `Ctrl+,` or a click outside it closes it. Every change applies at once and is written to `rapidimg.toml`, preserving the user's comments and unrelated keys.

* **Viewing:** default display size, mouse wheel (zoom / next-previous), folder-end behavior (go to next folder / repeat this folder / stop), sort key (natural name, name, modified, created, size, random) and order (ascending / descending).
* **Info overlay:** trigger (toggle with key / on mouse movement / while key is held).
* **Appearance:** color scheme (Noctalia, KDE, GNOME, custom, built-ins) and mode (follow system / dark / light).
* **Key bindings:** every action with its current keys. Click one and press the new key to rebind it (`Escape` cancels). Reset restores the defaults.

### 3.4 Live Configuration

`~/.config/rapidimg/rapidimg.toml` is watched. Saving it from any editor applies the new settings without a restart: keybindings, sorting, theme, default size, overlay and navigation. An invalid file is reported once (log and toast) and the current settings stay. `performance.*`, `general.start_fullscreen` and `general.borderless` take effect on the next start.

---

## 4. Controls & Keybindings

All keybindings are overridable in `~/.config/rapidimg/rapidimg.toml` or on the settings page.

| Action | Default Key(s) | Mouse / Gesture |
| --- | --- | --- |
| Next / Previous Image | `Right` / `Left`, `l` / `h`, `Space` / `Backspace` | Scroll wheel (configurable) |
| First / Last Image | `Home` / `End`, `g g` / `G` | None |
| Next / Previous Folder | `]` / `[`, `Shift+Right` / `Shift+Left` | None |
| Zoom In / Out | `+` / `-`, `=` / `_` | `Ctrl + Scroll` (zoom to cursor) |
| Fit to Window / 100% | `f` / `1` (or `0`) | Double-click toggles 100% ↔ default size |
| Pan Image | `w`/`a`/`s`/`d` or `Ctrl+Arrows` | Left-click drag |
| Rotate CW / CCW | `r` / `Shift+r` | None |
| Flip Horizontal / Vertical | `x` / `y` | None |
| Toggle RAW Preview / Full | `Shift+E` | None |
| Toggle Gallery Grid | `g` or `Tab` | Middle-click |
| Info Overlay (toggle, or hold, per `overlay.trigger`) | `i` | Mouse movement (`overlay.trigger = "mouse"`) |
| Settings Page | `Ctrl+,` | None |
| Toggle Bottom Pill | `b` | None |
| Fullscreen | `F11` | None |
| Move to Trash | `Delete` (with M3 undo toast) | None |
| Quit | `q` or `Escape` | None |

---

## 5. Configuration (`~/.config/rapidimg/rapidimg.toml`)

```toml
[general]
start_fullscreen = false
sort_by = "natural"           # natural | name | modified | created | size | random
sort_descending = false
include_archives = true       # treat archives as navigable entries

[view]
default_size = "shrink"       # shrink | fit | fit_width | fit_height | fill | actual

[overlay]
trigger = "toggle"            # toggle | mouse | hold
hide_delay_ms = 2500          # mouse trigger: hide after this long without movement

[navigation]
folder_boundary = "next_folder"  # stop | wrap | next_folder
scroll_action = "zoom"           # zoom | navigate
prefetch_ahead = 2
prefetch_behind = 1

[performance]
cache_limit_mb = 512
decode_threads = 0            # 0 = auto (num_cpus - 1)
upscale_filter = "linear"     # linear | nearest (for pixel art)

[raw]
mode = "preview_then_full"    # preview_then_full | full_only | preview_only
decode_delay_ms = 150         # wait before starting full demosaic while flipping fast
white_balance = "camera"      # camera | auto | daylight
color_space = "srgb"          # srgb | display_p3
auto_decode_on_zoom = true    # trigger full RAW decode immediately if zoomed past 100%

[heif]
prefer_10bit = true           # decode 10-bit pipeline before tone/display mapping

[theme]
source = "noctalia"           # noctalia | kde | gnome | custom | dracula | tokyo_night | github
                              # | nord | gruvbox | catppuccin | solarized | one | rose_pine
mode = "auto"                 # auto | dark | light
noctalia_config_dir = ""      # empty = auto-detect XDG_CONFIG_HOME/noctalia
canvas_background = "surface" # surface | pure_black | checkerboard

[keys]                        # action = [keystrokes]; replaces that action's defaults
# next = ["n", "right"]

```

---

## 6. CLI Interface & Desktop Integration

* **Invocation:**
* `rapidimg <image_path>`: Opens the image and auto-loads its parent directory.
* `rapidimg <dir_path>`: Opens the directory (starts in gallery mode or on the first image).
* `rapidimg <archive_path>`: Opens the archive directly in memory.
* `rapidimg --gallery <path>`: Forces thumbnail grid on launch.


* **Desktop Entry (`rapidimg.desktop`):** Registers `MimeType` for `image/*`, `image/heif`, `image/heic`, camera RAW MIME types (`image/x-dcraw`, `image/x-adobe-dng`, `image/x-fuji-raf`, `image/x-nikon-nef`, `image/x-canon-cr2`, `image/x-canon-cr3`, `image/x-sony-arw`, `image/x-olympus-orf`, `image/x-panasonic-rw2`), plus `application/zip`, `application/x-7z-compressed`, `application/x-cbz`, `application/x-cbr`, and `application/x-tar` as secondary handlers so it does not hijack default archive extraction unless chosen.

---

## 7. Build & Packaging Pipeline

Target: `x86_64-unknown-linux-gnu` (and `aarch64-unknown-linux-gnu` for ARM Linux).

Because both `flashraw` and `heic-rs`/`zune-heic` are pure Rust, the default build adds zero extra C runtime dependencies (`libraw` and `libheif`/`libde265` are not required on the target system).

### 7.1 Cargo Release Profile

```toml
[profile.release]
lto = "thin"
codegen-units = 1
opt-level = 3
strip = "symbols"

```

### 7.2 Distribution Targets

1. **Arch Linux (`pacman` / `PKGBUILD`):**
* Builds from source with `cargo build --release --locked`.
* Runtime `depends`: `wayland`, `vulkan-icd-loader`, `libxkbcommon`, `fontconfig`.
* Installs `/usr/bin/rapidimg`, `/usr/share/applications/rapidimg.desktop`, `/usr/share/icons/hicolor/scalable/apps/rapidimg.svg`, and license.


2. **Debian / Ubuntu (`.deb` via `cargo-deb`):**
* Configured directly in `[package.metadata.deb]` inside `Cargo.toml`.
* Automatically resolves shared library dependencies (`libwayland-client0`, `libvulkan1`, `libxkbcommon0`, `libfontconfig1`) via `dpkg-shlibdeps`.
* Output via `cargo deb` -> `target/debian/rapidimg_<ver>_amd64.deb`.


3. **AppImage (`.AppImage`):**
* Built in CI on an older glibc base (e.g., Ubuntu 22.04 container) for broad distro compatibility.
* Assembled with `linuxdeploy` + `appimagetool` into an `AppDir` containing the binary, `.desktop`, icon, and non-core libs (excluding `libvulkan.so.1`, `libwayland-client.so.0`, and `libc` so the host GPU and Wayland stack are always used).


4. **CI Canary Check:**
* Include small real `.raf`/`.dng`, `.heic`, and `.zip` fixture files in the release CI test suite to verify end-to-end pixel decoding on the packaged binary before publishing artifacts.



---

## 8. Implementation Milestones

1. **Phase 1: Core Viewer & Fast Decoders.** GPUI Wayland window, `zune-jpeg` + `image-png` + `heic-rs`/`zune-heic` decoder pipeline, `RenderImage` upload, pan/zoom/fit, and `DirSource` auto-loading.
2. **Phase 2: Navigation, Cache & Two-Stage RAW.** `rayon` prefetch worker with atomic job cancellation, bounded LRU cache, two-stage `flashraw` preview-then-full decoding, configurable `folder_boundary` sibling directory jumping, EXIF auto-rotation, and full keybind config.
3. **Phase 3: Noctalia & Material 3 UI.** Noctalia v5 palette JSON parser with live `notify` watcher, floating M3 bottom pill (with RAW status badge), EXIF card, and virtualized gallery grid.
4. **Phase 4: Archive Engine.** `ArchiveSource` for `.zip`/`.cbz`, `.tar.*`, and `.7z` with in-memory streaming and solid-block caching.
5. **Phase 5: Packaging & CI.** GitHub Actions workflow running decode canary tests and producing `PKGBUILD`, `.deb`, and `.AppImage` artifacts on tagged releases.