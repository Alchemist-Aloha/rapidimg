# Decision log

Short records of choices that differ from `specs.md` or that a future reader would question.
Newest first. Add an entry whenever you deviate from the spec or pick between real options.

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
