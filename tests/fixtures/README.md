Decode canary fixtures.

- `fujifilm-finepix-s5000.raf`: raw.pixls.us, CC0.
- `beatles-press-conference.jpg`: Wikimedia Commons, public domain.
- `pngsuite-rgb8.png`: PngSuite (free to use).
- `synthetic-gradient-{8,10}bit.heic`: synthetic, generated for RawWeave's test corpus.
- `test_static.avif`, `lossy_64x48.jxl`: small sample files from the avif_native / jxl_native test suites.
- `synthetic-plasma-24mp.{jpg,webp,jxl,avif,heic}`: synthetic 6000×4000 test images, generated for this repository and released as CC0. They are the 24 MP inputs for `docs/benchmarks.md`. The source was `magick -size 6000x4000 -seed 7 plasma:fractal -blur 0x1`, encoded as JPEG q90 and WebP q90 with `magick`, JXL with `cjxl -q 90 -e 7`, AVIF with `avifenc -q 70 -s 6` and HEIC with `heif-enc -q 70`. The release canary also decodes them through its glob.
- `beatles-thumbnail.heic`: `beatles-press-conference.jpg` resized with `magick -resize 640x` and encoded with `heif-enc -q 50 -t 256`, so it carries a 256×176 thumbnail item; tests the gallery's embedded-thumbnail path.
- `pano-20000x8.jpg`: a flat gray 20000×8 JPEG, wider than zune-jpeg's default 16384 limit; generated for this repository with `magick -size 20000x8 xc:gray50 -quality 50 -strip` (CC0).
- `shapes.svg`, `shapes.svgz`: a 120×80 SVG with a gradient, a half-transparent circle and text, written for this repository (CC0); the `.svgz` is `gzip -9 -n` of it.
