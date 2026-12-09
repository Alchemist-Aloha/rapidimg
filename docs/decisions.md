# Decision log

Short records of choices that differ from `specs.md` or that a future reader would question.
Newest first. Add an entry whenever you deviate from the spec or pick between real options.

## 2026-12-08: Dock explicitly opened image information

The spec puts the info card over the image. The Material 3 viewer gives explicit metadata
inspection a separate right or bottom pane, keeping the photo visible without changing
manual zoom. Automatic mouse-triggered info remains a transient card so pointer movement
doesn't resize the image.

## 2026-12-08: Decode before requesting the first window

For a single-image or archive launch, await the initial decode before asking GPUI to
open a window. GPUI draws immediately when creating the Wayland window and exposes no
way to defer its first presentation while setting up the GPU. Slow inputs therefore
delay mapping, but do not show a blank canvas. Gallery launches stay asynchronous.

## 2026-12-08: CI on Ubuntu 26.04 runners

Latest GitHub images (`ubuntu-26.04`, `ubuntu-26.04-arm`) and pinned action versions.
Trade-off: the AppImage needs host glibc ≥ the runner's; the spec's "older glibc base"
(22.04) would widen compatibility. Revisit if users on older distros need the AppImage.

## 2026-12-08: headless `--decode-check`

Spec §7.2.4 asks to verify pixel decoding on the *packaged* binary. A CLI mode that runs the
real decoders without a window lets every package job and `makepkg check()` do that on CI
machines with no GPU or display.

## 2026-12-08: `heic-rs` instead of `zune-heic`

zune-heic 0.5.1 rejects Main 10 HEVC (`bit_depth (luma) = 10`), so 10-bit `.hif` files fail.
heic-rs decodes 8/10-bit, grids, `irot`/`imir`, and offers 16-bit output, which
`heif.prefer_10bit` rounds to 8 bits. MIT/Apache, no `unsafe`, no C.

## 2026-12-08: Rust 1.100.1 pinned

gpui-pre 0.3.16 (the GPUI behind gpui-kit 0.13) uses `str::trim_prefix`, stable in 1.100.

## 2026-12-08: rotation and flip on the CPU

GPUI's `paint_image` has no transform. A 90° rotation also changes layout size, so
re-laying out pixels off the UI thread is simpler than a custom shader.

## 2026-12-08: gallery uses GPUI `uniform_list`

Rows of fixed height fit `uniform_list` directly; gpui-kit's virtual list adds nothing here.

## 2026-12-08: directory argument opens the gallery

The spec allows gallery or first image; a folder of hundreds of images is easier to enter
from the grid.

## 2026-12-08: `Escape` closes overlays before quitting

The spec binds Escape to quit. Closing the jump palette or gallery first avoids quitting
by accident.

## 2026-12-08: compressed tar archives are held in memory

`.tar.gz/.zst/.xz` have no random access; entries are decompressed once on open. Fine for
comics; revisit for multi-GB archives (seekable zstd/xz frames).

## 2026-12-08: config file renamed to `rapidimg.toml`

Requested by the user. `config.toml` is no longer read. The project is unreleased, so there
is no migration path.

## 2026-12-08: settings page writes single keys with `toml_edit`

Serializing the whole `Config` would erase user comments and write every default.
`toml_edit` (already in the dependency tree) edits only the changed key. Writes go to a temp
file and are renamed, so the watcher never reads a half-written file.

## 2026-12-08: GNOME scheme = libadwaita palette + portal accent

GNOME exposes no full color scheme, only dark/light and an accent color. rapidimg uses
libadwaita's window colors and reads the accent through `ashpd`, which GPUI already builds,
instead of spawning `gsettings`.

## 2026-12-08: rebinding on the settings page replaces an action's keys

One click = one key keeps the page simple. Multiple keys per action, chords and binding
Escape still need the file. A shortcut: Escape always cancels capture.

## 2026-12-08: `keys::bind` clears the whole keymap

GPUI has no per-binding removal, so a config change calls `clear_key_bindings` and rebinds
everything. That also drops gpui-kit's component bindings. rapidimg uses no kit text inputs, so
those stay dropped. The settings dropdowns are kit `PopupMenu`s, so `keys::bind` re-adds that
context's Escape, Enter, Up and Down. Escape closes only the open menu, because the menu context
sits deeper than `RapidImgSettings`. Re-add a kit component's keys here when one is adopted.

## 2026-12-08: the toolbar shows on any pointer movement

The spec reveals the bottom pill on movement near the bottom edge. Mouse users need the toolbar
to navigate, so with the default `toolbar.show = "mouse"`, any movement over the image shows it.
It hides after `overlay.hide_delay_ms` idle; that key is shared rather than adding a separate
toolbar delay. `always` and `key` cover users who want it fixed or out of the way.

## 2026-12-08: Information panel edge comes from settings, not a width breakpoint

The panel used to sit on the right, and moved to the bottom below 760 px of window width. Two
settings now choose the edge: `overlay.landscape_position` (default right) and
`overlay.portrait_position` (default top), picked by the window's aspect ratio. The floating
style is a draggable card instead.

Shortcut: the card's dragged position is not persisted. It also is not reset when a drag
overshoots the window edge, which is clamped only at render.

Opacity settings are integer percentages, not floats. `toml_edit` would otherwise write f32
round-off such as `0.8999999761581543` into the user's file.

## 2026-12-08: folders open in image view by default (`general.launch_view`)

`specs.md` allows either view for `rapidimg <dir>` ("starts in gallery mode or on the first
image"); 0.1.0 and 0.2.0 started folders in the gallery.

- **Image view is now the default.** At the user's request, a folder or archive opens on its first
  image, the same as an archive did before.
- **`launch_view = "gallery"`** restores the grid for both folders and archives.
- **`--gallery`** forces the grid regardless, and an image file always opens in image view.
- **Launch only:** the setting is read once in `main`, before the window exists.

## 2026-12-08: `ashpd` stays on 0.13 in the 0.2.0 dependency upgrade

Every other direct dependency moved to its newest release. `ashpd` 0.14 is out, but
`gpui-pre-linux`, `gpui-base` and `oo7` pin 0.13. Moving rapidimg alone would compile a
second portal and zbus stack only to read the accent color. Bump it when GPUI does.

## 2026-12-08: cap concurrent gallery thumbnail jobs at half the pool

Each `Msg::Thumb` already re-rendered the grid. Thumbnails still looked as if they waited for each
other, because every visible cell started at once and they all finished together.

Measured on 48 × 24 MP JPEGs, 32 threads, 24 visible cells; times in ms from launch:

| Jobs at once | First cell | 12 cells | All 24 |
| --- | --- | --- | --- |
| 4 | 308 | 511 | 746 |
| 8 | ~275 | ~410 | ~545 |
| 16 | ~285 | ~400 | ~500 |
| All (31) | ~340 | ~420 | ~470 |

Half the pool shows the first thumbnails sooner and fills the grid in reading order, for about
30 ms more until the last cell. This is a scheduling fix. Making each thumbnail cheaper
(scaled JPEG decode, a freedesktop thumbnail cache) is a separate, larger change.

## 2026-12-08: load full resolution after a pause (`view.full_resolution_delay_ms`)

- **Default 0 (off, load only on zoom):** a screen copy already looks sharp at fit, and with
  the timer on, each image you pause on would cache a source-size texture (96 MB for 24 MP).
  Over a session these would crowd the screen-size neighbours out of the cache. Users who want
  it pick a delay; 1 s is long enough that flipping through never starts a full decode.
- **Separate from RAW:** `raw.decode_delay_ms` stays its own setting. A RAW development is a
  different stage with its own default (150 ms) in `specs.md`.
- **Settings menu:** 0.5 s, 1 s, 2 s and 5 s, plus "Only when zooming in" (0). Any other value
  typed into the file shows as "Custom".

## 2026-12-08: preload the neighbouring folder near a folder boundary

- **Trigger:** the existing prefetch window. Once `prefetch_ahead` reaches past the last entry,
  the next folder is what the user would see next. A separate distance setting would add a knob
  nobody asked for.
- **Only with `next_folder`:** the `]` / `[` jumps also use a preload when one is ready, but
  they are not anticipated, so they don't trigger one.
- **Scope:** only the listing and the arrival image's screen copy. Once the user arrives, the
  regular prefetch takes over. The arrival decode is requested from the UI thread only when the
  image is not already cached, so walking back into the folder just left costs nothing.
- **Freshness:** the preloaded listing is used as is, then rescanned once, except with random
  sort.
- **Shortcut:** the parent folder is not watched, so a sibling created after the preload is
  missed until the next folder change.

## 2026-12-08: screen-size textures with on-demand source resolution

Decoding still runs at source resolution; no decoder here offers a cheap reduced decode except
the RAW preview. The decoded image is then shrunk to cover the monitor before upload.

- **Cost:** about 21–30 ms of Lanczos3 on the pool for 24 MP, hidden by prefetch.
- **Payoff:** about 6× less data to copy, upload and cache, and no heavy GPU minification, which
  GPUI does bilinearly without mipmaps.
- **Rejected alternatives:** a cheaper Box or bilinear filter measured no faster.
  `fast_image_resize`'s `rayon` feature is on, but it gained little here.
- **Shortcuts:**
  - The launch image keeps source resolution, because it decodes before the window and monitor
    are known.
  - After zooming back out, the source-resolution texture stays on screen instead of swapping
    back to the cached copy.

## 2026-12-08: `fit_width` centers instead of top-aligning

All preset sizes center the image so zoom-to-cursor math stays one formula. Long webtoon
pages open mid-page. Top alignment is a possible follow-up.

## 2026-12-08: libwebp is a default feature

The spec lists `image-webp` first and `libwebp-sys` as an option. For a 24 MP lossy WebP,
image-webp takes ~330 ms and libwebp ~120 ms. libwebp is compiled from vendored sources and
linked statically, so packages gain no runtime dependency, only a C compiler at build time (the
build already needs `nasm`). Still images use libwebp. Animated WebP and builds with
`--no-default-features` use image-webp. A test checks that both decode lossless WebP identically.
