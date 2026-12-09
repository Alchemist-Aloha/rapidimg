# Benchmarks

Launch and decode timings of rapidimg against other Linux image viewers.

## 2026-12-08: rapidimg 0.1.0 (working tree after `7763bd7`) vs imv, swayimg, koko

### Setup

- **Viewers:** rapidimg in a release build, imv 5.0.1 (Wayland), swayimg 5.7, and koko (KDE Photos).
- **Machine:** 32 threads, CachyOS, kernel 7.4.0-rc5.
- **Compositor:** a separate headless umbriel instance (`WLR_BACKENDS=headless`), the same for every viewer. It has no real display refresh, so numbers on real hardware may differ.
- **Images:** a synthetic 6000×4000 (24 MP) ImageMagick `plasma:fractal` image, saved as
  - JPEG at q90
  - 8-bit PNG
  - WebP at q90
  - JXL at q90, effort 7
  - AVIF at q70
  - HEIC at q70

  Every encoding except the PNG is committed as `tests/fixtures/synthetic-plasma-24mp.{jpg,webp,jxl,avif,heic}`. The 20 MB PNG is left out to keep the repository small. `bench/run.sh` rebuilds it from the JPEG, so later PNG rows are not byte-for-byte the same input. The RAW file is `tests/fixtures/fujifilm-finepix-s5000.raf`, and the launch test uses `tests/fixtures/pngsuite-rgb8.png` (32×32). Each image sits in its own directory, so rapidimg does not scan or preload any neighbouring files.
- **Runs:** each figure is the median of 10 runs, with the page cache warm.
- **Timing:** all times are in ms, counted from process start.
  - `map`: when the compositor reports the window (from the `umbriel subscribe windows` event).
  - `ready`: when the image is decoded and the window is mapped. Each viewer gives a different signal:
    - rapidimg: the `decoded …` debug log line.
    - imv: the window title switching from `0x0` to the image size.
    - swayimg: its `on_image_change` Lua hook.
    - koko: no signal is available, so only `map` is measured.

  None of these signals confirms that a frame was painted, so allow up to about one frame of error.

### Time until the window appears (`map`, ms)

| image | rapidimg | imv | swayimg | koko |
|---|---|---|---|---|
| tiny PNG (pure launch) | 213 | 114 | 66 | 502 |
| JPEG | 215 | 126 | 137 | 612 |
| PNG | 214 | 121 | 380 | 824 |
| WebP | 216 | 123 | 178 | 630 |
| JXL | 207 | 111 | 120 | 572 |
| AVIF | 206 | 326 | 393 | 838 |
| HEIC | 204 | 797 | 778 | 1967 |
| RAF | 202 | 125 | 145 | 617 |

rapidimg shows its window first and decodes afterwards, so its `map` time stays the same for every format. swayimg, and imv for AVIF and HEIC, decode before showing the window.

### Time until the image is decoded and the window is up (`ready`, ms)

| image | rapidimg | rapidimg decode alone | imv | swayimg |
|---|---|---|---|---|
| JPEG | 274 | 74 | 208 | 137 |
| PNG | 382 | 186 | 441 | 380 |
| WebP | 529 | 330 | 268 | 178 |
| JXL | 605 | 421 | 407 | 120 |
| AVIF | 382 | 191 | 372 | 393 |
| HEIC | 841 | 657 | 842 | 778 |
| RAF | 202 (embedded preview, 7 ms) | 7 | cannot open | 145 |

For comparison, the reference command-line decoders on the same machine:

| decoder | time (ms) |
|---|---|
| `djxl` | 123–133 |
| `djpeg` | 97 |

The `heif-dec` and `avifdec` runs were not valid measurements, so they are left out.

### Findings

- **Launch:** rapidimg takes about 210 ms before its first window, 100–150 ms more than imv and swayimg. This is the largest gap. It is most likely GPUI GPU and font setup, but this has not been profiled.
- **JXL:** decoding takes 421 ms, against about 125 ms for `djxl`, which matches swayimg. The decoder appears to run on one thread.
- **WebP:** decoding takes 330 ms, against about 178 ms in total for swayimg.
- **JPEG, PNG, AVIF and HEIC:** decode times are in the same range as the other viewers.
- **RAW:** rapidimg opens it fastest, because it shows the embedded preview first.

## 2026-12-08: rapidimg after the startup and decode optimizations (`236f495`)

Same machine, headless umbriel, fixtures and method as above. This is rapidimg only, with the
median of 10 runs, in ms. "Before" is `7e3daf0`, re-measured in the same session.

| image | map before | map after | ready before | ready after | decode before | decode after |
|---|---|---|---|---|---|---|
| tiny PNG | 215 | 232 | 215 | 232 | 0 | 0 |
| JPEG | 226 | 226 | 287 | 226 | 74 | 71 |
| PNG | 230 | 236 | 396 | 236 | 180 | 149 |
| WebP | 208 | 236 | 539 | 236 | 330 | 116 |
| JXL | 223 | 327 | 642 | 327 | 430 | 172 |
| AVIF | 234 | 251 | 407 | 251 | 189 | 144 |
| HEIC | 220 | 211 | 886 | 697 | 660 | 680 |
| RAF | 212 | 219 | 212 | 219 | 12 | 12 |

What changed:

- **Early decode:** the first image now decodes while GPUI creates the GPU device and the
  window. `ready` is about `max(map, decode)` instead of `map + decode`, so JPEG, PNG, WebP and
  AVIF are on screen in the first frame.
- **JXL:** jxl-oxide's float planes are converted to RGBA in parallel (423 → 172 ms).
- **WebP:** still images go through libwebp, vendored and linked statically (330 → 116 ms).
- **AVIF and PNG:** pixel conversion and alpha expansion run in parallel.

Remaining:

- **`map` between runs:** it varies by about ±15 ms in the headless compositor.
- **GPU setup is the floor:**
  - Startup phases (`RUST_LOG=rapidimg=debug`) put about 150–180 ms of the `map` time inside
    GPUI's `open_window`.
  - The steps are the wgpu instance (GPUI asks for Vulkan and GL, so EGL also initialises), the
    NVIDIA Vulkan device with its surface test, and the pipelines.
  - None of it can be changed from rapidimg. Asking only for Vulkan would have to happen upstream.
- **JXL `map`:** it is about 90 ms later because jxl-oxide fills every core while GPUI sets up
  the GPU. Making the decode pool rayon's global pool did not change that.
- **HEIC:** the synthetic file is a single HEVC tile, so heic-rs decodes it on one thread.
  Phone HEICs are tile grids and decode in parallel.

## 2026-12-08: First-frame decode on Wayland

Release builds on the live Umbriel session (`DP-1`, `agent-test`), warm file cache,
seven interleaved runs per build and image. Times are medians in ms from process spawn.
`Map` is the compositor's window event. `Image render` is the first app render containing
the image; it is not a display refresh timestamp.

| Image | Map before | Map after | Image render before | Image render after |
|---|---:|---:|---:|---:|
| Tiny PNG | 229 | 231 | 211 | 214 |
| 24 MP JPEG | 239 | 306 | 201 | 269 |
| 24 MP JXL | 347 | 398 | 303 | 365 |
| 24 MP HEIC | 216 | 913 | not observed | 881 |

Before, the HEIC mapped blank; its decode completed at 683 ms, and the inactive test
workspace did not produce a subsequent render. After, the first submitted buffer
contains the image. The trade-off is that GPUI's roughly 180–200 ms of window and GPU
setup no longer overlaps the decode. A tiny file still maps at roughly the same time.

On the same display, opening a folder with 12,001 PNG entries took **17.8 → 9.6 ms**
from window creation to the sorted listing reaching the gallery (nine interleaved
runs). Window mapping was unchanged at 218 → 219 ms; the scan runs asynchronously.

Reading PNG animation metadata from the decoder instead of scanning compressed bytes
cut 24 MP still-PNG decode from **150 to 145 ms** (`--decode-check`, 11 interleaved runs).
In nine GUI runs, the first image render was unchanged at about 345 ms.

## 2026-12-08: libjxl instead of jxl-oxide

Headless umbriel, same method as above, 10 interleaved runs per build, medians in ms.
"jxl-oxide" is `--no-default-features --features libwebp`; "libjxl" is the default build.

| 24 MP JXL | jxl-oxide | libjxl |
|---|---:|---:|
| decode (`--decode-check`) | 170 | 56 |
| decoded (log line) | 175 | 64 |
| map = first image on screen | 369 | 261 |

The window maps about 100 ms earlier too: the decode used to keep every core busy while GPUI
set up the GPU, and now finishes before that setup does. JXL is now at the GPU-setup floor,
the same as JPEG.

## 2026-12-08: decoder alternatives for the other formats

See the table in `docs/decisions.md` ("decoder choice per format"). End to end through
`--decode-check` (24 MP fixtures, ms): WebP 119 → 80 with libwebp `use_threads`, AVIF 140 → 124
with libavif. JPEG, PNG and HEIC kept their decoders.

Prefetch now waits for the first image to be presented. With nine 24 MP JPEG or JXL files
in the opened folder, headless umbriel showed no measurable change in window map or first
render (10 interleaved runs): the first frame is drawn inside the same `open_window` call
that creates the view, so prefetch jobs could not delay it in this setup. The gate makes the
ordering explicit and keeps neighbour decodes off the CPU during the first texture upload.

## 2026-12-09: opaque screen copies

`resize` used fast_image_resize's default alpha handling, which premultiplies and
un-premultiplies the whole source. For opaque images that is two wasted passes. It now checks
the alpha channel (in parallel, stopping at the first transparent pixel) and skips them.
`decode::timings::screen_copy_bench` (24 MP JPEG → 2560×1707, Lanczos3, median of 25, three
runs each, same harness):

| | before | after |
|---|---:|---:|
| median | 30.7–32.3 ms | 16.7–18.6 ms |
| min | 24.0–24.5 ms | 12.4–13.5 ms |

Output is byte-identical for opaque images (`opaque_resize_skips_alpha_without_changing_pixels`).

Measured and not adopted: IDCT-scaled JPEG thumbnails through jpeg-decoder (1/8 scale). On
the synthetic 24 MP file decode fell from 69 to 48 ms, but on real 12 MP and 8 MP phone
photos only from 39 to 31 ms and from 23.5 to 23 ms, which does not justify a second JPEG
decoder. The non-decoder part of `decode::decode` (EXIF, RGBA→BGRA, size limit) is 3–5 ms for
24 MP and was left alone.

## 2026-12-09: Thumbnail decode and bounded image preloads

Local release microbenchmark, nine interleaved trials, median milliseconds and process
peak RSS. Warm input bytes were loaded before timing; this does not include window creation,
I/O, GPU upload, or other cache entries. The GIF is 24 synthetic 1024×512 frames.

| Work | Before | After | Peak RSS before → after |
| --- | ---: | ---: | ---: |
| GIF gallery thumbnail | 80.3 ms | 5.6 ms | 64 → 18 MiB |
| Three 24 MP JPEG screen copies, same parallelism | 113 ms | 101 ms | 406 → 388 MiB |
| Three 24 MP JXL screen copies, same parallelism | 168 ms | 134 ms | 610 → 608 MiB |
| Three 24 MP AVIF screen copies, same parallelism | 225 ms | 216 ms | 1,290 → 1,284 MiB |

For the three-image batches below, the old scheduler launched all three immediately.
The Balanced preset now decodes them nearest first, one at a time:

| 24 MP format | First ready, before → Balanced | All ready, before → Balanced | Peak RSS, before → Balanced |
| --- | ---: | ---: | ---: |
| JPEG | 112 → 88 ms | 113 → 263 ms | 406 → 194 MiB |
| JXL | 154 → 61 ms | 168 → 172 ms | 610 → 365 MiB |
| AVIF | 219 → 140 ms | 225 → 410 ms | 1,290 → 606 MiB |

The nearest copy typically becomes available sooner and the process uses less peak RAM,
at the cost of taking longer to fill the entire window. Foreground full-size still decode
keeps the same codecs; its timings are not claimed as a speedup. The raw local measurements
are in `bench/results-memory-2026-12-09.tsv`.

## Re-running

The scripts live in `bench/`. That directory is git-ignored, so they exist only in local checkouts.

- `bench/run.sh [RUNS]` does the whole run:
  1. builds the release binary
  2. copies the fixture images into `bench/work/` and rebuilds the PNG
  3. starts a headless umbriel instance
  4. runs every viewer against every image
  5. prints the median tables
- `bench/bench.py VIEWER IMAGE RUNS [HOLD_S]` runs one viewer against one image. It prints one JSON line per run, with `t_map`, `t_mark` and `t_ready`.
  - With `BENCH_WL` set, it runs inside that headless compositor.
  - Without it, it uses the live session's `agent-test` workspace. Each window is tagged `[agent-test] ` and is killed if it lands anywhere else.
  - On the live session, swayimg 5.7 sets its own title before mapping and cannot be tagged, so it must be run headless.
- `bench/summarize.py RESULTS.jsonl` prints the median tables from a results file.
- `bench/results-2026-12-08.jsonl` holds the raw per-run data behind the tables above.

Requirements: `magick`, `imv`, `swayimg`, `koko` and `umbriel`.
