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
