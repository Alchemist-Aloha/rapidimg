# Decision log

Short records of choices that differ from `specs.md` or that a future reader would question.
Newest first. Add an entry whenever you deviate from the spec or pick between real options.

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
everything. That also drops gpui-kit's component bindings, which rapidimg doesn't use (no kit
text inputs or menus). Revisit if kit inputs are added.

## 2026-12-08: `fit_width` centers instead of top-aligning

All preset sizes center the image so zoom-to-cursor math stays one formula. Long webtoon
pages open mid-page. Top alignment is a possible follow-up.

## 2026-12-08: libwebp is a default feature

The spec lists `image-webp` first and `libwebp-sys` as an option. For a 24 MP lossy WebP,
image-webp takes ~330 ms and libwebp ~120 ms. libwebp is compiled from vendored sources and
linked statically, so packages gain no runtime dependency, only a C compiler at build time (the
build already needs `nasm`). Still images use libwebp. Animated WebP and builds with
`--no-default-features` use image-webp. A test checks that both decode lossless WebP identically.
