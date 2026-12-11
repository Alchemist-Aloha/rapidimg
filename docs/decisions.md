# Decision log

Short records of choices that differ from `specs.md` or that a future reader would question.
Newest first. Add an entry whenever you deviate from the spec or pick between real options.

## 2026-12-10: preserve viewer shortcuts while making controls keyboard-accessible

`F10` enters the gallery/canvas/Information control group. Defer Tab to that group only while it
owns keyboard focus; otherwise keep the documented gallery and folder shortcuts. When the
gallery is too narrow for its tree, disable the Folders button rather than toggling a hidden pane.

Jump to file uses an editable field. A Wayland-only clipboard worker is used instead of enabling
egui's clipboard feature, which also brings in an X11 backend and intercepts configurable Ctrl+C/X/V
bindings outside the editor.

Toolbar and floating Information opacity settings are requests. At render time the active scheme
sets a contrast floor against black and white image backdrops, without rewriting the setting or
sampling image pixels.

## 2026-12-10: keep single `g` and `g g` without the long gallery delay

The default `g` toggles the gallery and `g g` goes to the first image. A prefix that is also
a complete binding now waits 350 ms rather than one second. Prefix-only sequences keep the
one-second window. This avoids a visible toggle and reversal on `g g`, and keeps the
unambiguous `Tab` immediate. Auto-repeat is not a second key press.

Settings menus use the measured width of their options, including the checkmark and padding,
rather than a 200 px minimum. Long menus scroll within the window instead of covering or
clipping their trigger.

## 2026-12-10: egui replaces GPUI as the app

The egui frontend is now the root `rapidimg` crate and the GPUI frontend (`gpui-pre`,
`gpui-kit`) is gone. This departs from `specs.md` §1.1 (framework `gpui` + `gpui-kit`, Vulkan
rendering, `RenderImage` uploads) and §6 (Vulkan runtime dependencies): rendering is OpenGL ES
through EGL (eframe's glow backend, the faster of eframe's two renderers to first image), so
the packages depend on `libEGL`/`libwayland-egl` instead of the Vulkan loader. `--features
wgpu` (with the codec features) still builds a Vulkan renderer.

Parity was checked with a headless A/B harness (`tools/guitest`, `tools/wldrive`): the same
input on the same disposable data against the last GPUI build, a screenshot per step (view,
pointer and drag-pan, toolbar clicks, gallery and tree, jump palette, Settings pages and edits,
trash/undo, folder watcher, animation, live font reload). Differences found that way were fixed
in egui to match GPUI (toolbar dead zone on the first move, Ctrl+wheel rate, line heights,
Settings focus and rail pitch, palette width and result count, tree divider, drag start, toolbar
centring, gallery header and Information card heights, default font). What remains is
sub-pixel text and image filtering.

Deliberately not carried over, because GPUI contradicted the documented behavior:

- `g g` (go to first image) never fired under GPUI; it works.
- With the folder tree focused (F6), GPUI's global keymap took Up/Down/Enter/Escape, so Escape
  left the gallery. The tree now gets those keys first, as the CHANGELOG described.

Font fallback now follows GPUI rather than egui: with no font set, or a family that isn't
installed, IBM Plex Sans then Noto Sans; glyphs the font lacks come from system fonts through
fontconfig (eframe `system_fonts`, dlopened). This supersedes the "unknown family uses
egui's built-in font" note in the port entry below.

## 2026-12-10: HEIF decodes to RGBA8; libheif (default) only for large single pictures

`heif.prefer_10bit` decoded 10-bit HEIF to RGBA16 and rounded to 8 bits on one thread, on
the premise that heic-rs truncates. It does not: its fixed-point color conversion rounds to
within 1 LSB of float, and both paths differ on 0.02% of channels by 1. The 16-bit path
cost 40% of the decode on tiled phone-style files (and also ran for 8-bit files), so HEIF now
always decodes to RGBA8. The key is kept and ignored so existing config files parse; the
spec's 10-bit pipeline would need an HDR display path that does not exist yet.

With `system-libheif`, libheif went first for every file, with its default single codec
thread. Measured (24 MP): heic-rs is 2–5× faster on grids, while libheif with one codec
thread per core is 4× faster on a large single WPP picture (608 → 142 ms), because heic-rs
decodes wavefront rows serially. libheif now takes only non-grid files of at least 1 MP;
below that its thread start-up costs more than the decode. libheif's chroma upsampling differs
from heic-rs's (mean 0.7, max 10 on the plasma fixture), like the libavif case. The feature
is now a default, like `libjxl` and `libavif`, against `specs.md` §1.1 (which keeps it off by
default for AppImages): libheif is a runtime dependency of the .deb (plus
`libheif-plugin-libde265`, which `$auto` cannot see) and the Arch package. The AppImage
bundles libheif but not its plugins; there, libheif fails and heic-rs decodes, so the
missing-codec risk the spec guards against only costs speed. libheif-rs is pinned to the 1.21
API (Ubuntu 26.04's libheif, the first with `num_codec_threads`).

## 2026-12-10: egui frontend ported to GPUI parity; shared rules in the core

`crates/egui` now has the GPUI viewer's behavior, not the minimal subset. To keep the two from
drifting, everything that is not toolkit code moved to the core: palettes resolve to a
toolkit-free `Rgba` (`core::palette`, GPUI converts to `Hsla`), the UI font (`core::font`), the
default keymap and action labels (`core::keymap`), and layout constants, Settings choice
tables, grid layout, fuzzy match, prefetch window and name formatting (`core::ui`). The
scheduler is still written once per frontend (see the core-crate entry below).

Choices in the egui port:

- **Rotation and flips are UV permutations** on one quad, not a CPU re-layout of the pixels
  as in GPUI: free on the GPU and no second copy of the image.
- **Textures are created on the decode pool** (`Context::load_texture` is thread-safe). The UI
  thread does no per-image work; GPUI needs `window.drop_image`, egui frees a texture when its
  last handle drops.
- **Images larger than the GL texture limit are shrunk** on the pool to fit (the info panel
  still shows the source size). GPUI hands oversize images to the GPU as is. The launch
  image is decoded before the window exists, so it uses a 16384 px limit
  (`shortcut:` comment in `main.rs`); later decodes use the real limit.
- **UI font lookup uses fontdb** (already linked through resvg) on the pool, in parallel
  with window creation (about 30 ms, finished before GL is ready). It matches family names only:
  no fontconfig aliases or fallback chains (`shortcut:` comment in `theme.rs`); an unknown
  family uses egui's built-in font.
- **Settings dropdowns are a custom button plus `egui::Popup` menu** so they match the
  Material 3 look of the GPUI ones; egui's `ComboBox` cannot be styled to it.
- **Keys go through GPUI's keystroke syntax and matcher**, reimplemented in `keys.rs`, so
  `[keys]` overrides mean the same in both frontends. Bound keys are removed in
  `raw_input_hook` before egui widgets see them; Tab focus traversal in dialogs is egui's own.

## 2026-12-10: Minimal egui and NSH frontends; glow, source-resolution launch

`crates/egui` and `crates/nsh` are porting references and benchmark subjects, not replacements:
one fitted image and folder stepping, no gallery, zoom, prefetch or theming. egui uses the
glow (GL ES) renderer. wgpu was 50–90 ms slower to the first image (docs/benchmarks.md). Both
keep the launch image at source resolution: shrinking it on the pool was not a consistent
win. NSH is a Rust-only app (no QuickJS) on its GTK 4 backend with GSK `ngl`. It mounts its
window at once rather than waiting for the decode, because waiting measured no faster.
Navigation in NSH decodes for a fixed 2560×1440 cover (`shortcut:` comment): NSH exposes no
monitor size to the app.

## 2026-12-10: Toolkit-free core crate; RGBA out of the decoders

To port rapidimg to other toolkits (egui, NSH), config, sources, decoders, the byte LRU and the
launch path moved to `crates/core` (`rapidimg-core`), which has no GPUI dependency. Decoders now
end in straight RGBA, the order egui and NSH take, and the GPUI frontend swaps to BGRA on the
pool (`Decoded::to_bgra`) at the same point in the pipeline as before, so its cost and the
"swizzle only retained pixels" property are unchanged. Not chosen: a pixel-order parameter on
`decode` (more call-site churn for the same work), or moving the prefetch scheduler into the
core now. The scheduler is written against GPUI's executor, entities and `RenderImage`;
extracting it is worth doing once a second frontend needs prefetch, not before.

## 2026-12-09: Folder jumps follow the folder tree's pre-order

The spec jumps to the next sibling directory. Sibling-only jumps skipped a folder's own
archives and sub-folders, and could not return from an archive to the folder holding it. Jumps
now walk the same tree the gallery panel shows, in pre-order, so archives behave exactly like
folders. The walk stops at the home folder (or a `/mnt/<disk>`-style second-level folder outside
home) instead of the parent, and gives up after 2048 folder listings to bound image-less trees
and symlink loops. The alternative, a recursive "has images anywhere below" check per sibling,
costs a full subtree scan for every candidate.

## 2026-12-09: In-place toggles save to the config; snackbar action uses its own ink

The toolbar show-mode button and the Information dock/float switch write `toolbar.show` and
`overlay.style` like the Settings menus, so the choice survives a restart instead of being a
session-only override. The trash snackbar sits on the inverse surface; the palette has no
inverse primary, and `primary` on that fill fails contrast in dark schemes, so Undo uses the
snackbar's `surface` ink with a state layer rather than an accent colour.

## 2026-12-09: Memory presets rather than a process-wide RAM ceiling

Keep the displayed image and visible thumbnails usable even when their pixels exceed a
cache budget. Use live decoded-pixel budgets and cap speculative jobs instead of promising
a whole-process limit; codecs and opened archives may allocate their own buffers. Existing
explicit cache and neighbor counts override presets. Preload only random-access siblings:
streamed tar and solid archive contents are opened on demand, not retained speculatively.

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

## 2026-12-09: SVG renders to the screen, not at a fixed size

The spec lists only raster formats. SVG is rendered with resvg, which GPUI already builds,
so it adds no new dependency to compile. A fixed 4096 px render took up to 4.5 s for real
icons with Gaussian-blur filters (filter cost grows with the area), so a view renders only
what covers the screen (0.17–0.3 s for the same icons at 1280 px). The zoom render is capped
at 4096 px, and zooming beyond that magnifies pixels. "Actual size" is relative to the zoom
render, not the document's declared size, because many icons declare 16–48 px. Transparent
areas show the canvas background, as for PNG.

## 2026-12-08: decoder choice per format, by measurement

Core decode to RGBA8, best of five in one process, 32 threads (ms). "Real" is a 12 MP Samsung
photo (HEIC, re-encoded as JPEG and PNG), a 2292×3299 iPhone HEIC, and the 24 MP plasma
re-encoded by `avifenc --autotiling`.

| Format | Current | Alternative | 24 MP synthetic | Real |
|---|---|---|---|---|
| JPEG | zune-jpeg | libjpeg-turbo / jpeg-decoder | 69 / 63 / 90 | 36 / 34 / 49 |
| PNG | png | zune-png | 129 / 183 | 68 / 84 |
| HEIC | heic-rs | libheif (libde265) | 610 / 685 | Samsung 52 / 104, iPhone 17 / 82 |
| AVIF | avif-decode (rav1d) | libavif + dav1d | 124 / 89 | tiled 39 / 38 |
| WebP | libwebp, 1 thread | libwebp `use_threads` | 107 / 70 | |

- **JPEG:** stays on zune-jpeg. libjpeg-turbo is ~5% faster but would add a runtime dependency.
- **PNG:** stays on png (fdeflate); zune-png is slower here. libspng was not available to test.
- **HEIC:** stays on heic-rs. It decodes phone grids in parallel and beats libheif by 2–5×.
  `system-libheif` remains an opt-in feature for files heic-rs can't decode.
- **WebP:** libwebp's own threaded decode, no new dependency.
- **AVIF:** the `libavif` default feature links the system libavif through a hand-written FFI
  subset (end to end 140 → 124 ms untiled, 50 → 42 ms tiled). It adds a runtime dependency on
  `libavif`. libavif upsamples chroma bilinearly where avif-decode uses nearest neighbour, so the
  test compares the mean difference (~2.2) rather than the maximum. avif-decode stays the fallback.

## 2026-12-08: libjxl is a default feature

The spec lists `jxl-oxide`. For the 24 MP fixture it takes ~170 ms (after the parallel RGBA
conversion) against ~56 ms for libjxl, the `djxl` decoder, and its decode competes with GPUI's
GPU setup for every core. The `libjxl` feature (default) links the system libjxl through a
hand-written FFI subset in `decode::libjxl`; `jpegxl-sys` was not used because it is
GPL-3.0 while libjxl is BSD-3-Clause and rapidimg is MIT. Unlike libwebp this adds a runtime
dependency (`libjxl`). If libjxl rejects a file, jxl-oxide tries it; `--no-default-features`
builds use jxl-oxide only. A test checks struct sizes against the C headers and compares
both decoders' pixels. swayimg uses libjxl the same way (8-bit RGBA, full image, no DC preview).

## 2026-12-08: libwebp is a default feature

The spec lists `image-webp` first and `libwebp-sys` as an option. For a 24 MP lossy WebP,
image-webp takes ~330 ms and libwebp ~120 ms. libwebp is compiled from vendored sources and
linked statically, so packages gain no runtime dependency, only a C compiler at build time (the
build already needs `nasm`). Still images use libwebp. Animated WebP and builds with
`--no-default-features` use image-webp. A test checks that both decode lossless WebP identically.

## 2026-12-09: UI font from the desktop, sized by rem

- **Size:** rapidimg sizes text with `text_*` rems, so the font size sets the window rem size. A
  desktop size in points draws body text (`text_sm`) at that size, so rem = pt × 4/3 ÷ 0.875.
  Spacing written in rems scales with it, like a Qt UI following its font. Noctalia gives only a
  scale, which multiplies GPUI's 16 px rem.
- **Family names:** GPUI matches only the base family a font file declares. Noctalia and Pango
  accept fontconfig's legacy per-style names, such as `FiraCode Nerd Font Med`. Trailing style
  words are stripped by a word list rather than with `fc-match`, which costs about 19 ms per
  start. Known limit: a family whose real name ends in a style word (`Archivo Black`) falls
  back to GPUI's default.
- **GNOME:** read through the settings portal that rapidimg already uses for the accent colour,
  not by spawning `gsettings` on the UI thread. It arrives after the first frame, so the font can
  change once at start. It is read once; a later GNOME font change applies on restart.
- **Not fixed:** gpui-kit's monospace check still logs a warning for
  `gpui-kit-font-that-is-not-installed` inside `gpui_kit::init`, before the app can intervene.

## 2026-12-11: cheaper gallery thumbnails, eight at once on Balanced

Supersedes the job counts of "cap concurrent gallery thumbnail jobs at half the pool"; the
memory presets had since lowered them to 1 / 2 / 4. With two jobs, 35 visible 24 MP cards
took 2.1 s to fill while 29 of 31 pool threads idled.

Measured on 48 × 24 MP JPEG/HEIC/WebP, 32 threads, 35 visible cells; ms after Tab:

| Change | First | 12th | Last |
| --- | --- | --- | --- |
| Before (2 jobs, full decodes) | 114 | 728 | 2074 |
| Reduced JPEG/WebP decode | 96 | 661 | 1929 |
| + 8 jobs | 98 | 350 | 864 |
| + 16 jobs | 101 | 278 | 783 |
| 8 jobs + HEICs with embedded thumbnails | 31 | 113 | 309 |

- **jpeg-decoder for JPEG thumbnails:** zune-jpeg can't scale in the DCT. jpeg-decoder's 1/8
  decode is 82 → 52 ms (entropy decoding still dominates) and its output is ~1.5 MB instead
  of 96 MB. Full-size views stay on zune-jpeg. CMYK and 16-bit JPEGs keep the full path.
- **WebP scaling:** no faster (VP8 decoding dominates), but libwebp rescales row by row, so the
  job holds no full-size buffer.
- **HEIF thumbnail item** only when its longer side reaches the card size (phones and cameras
  store 320 px or more); otherwise the primary image is decoded.
- **8 / 16 jobs:** 16 saves only 80 ms more over 8 on Balanced, so Balanced stays at 8. Formats
  without a reduced path (AVIF, JXL, PNG, full HEIF) still hold a full-size buffer per job, so
  worst-case transient memory on Balanced is ~8 × 96 MB for 24 MP. Low stays at one job.
- shortcut: no persistent (freedesktop) thumbnail cache, so every gallery visit after a
  restart decodes again; add one if large folders are revisited often.
