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

## 2026-12-10: Launch to first image on screen, GPUI vs egui vs NSH frontends

The three frontends share `rapidimg-core` (same decoders, same launch path: the first decode
starts on the pool before the toolkit initialises). Only the toolkit differs.

### Method

- **Probe:** `tools/firstframe` (in the repo). It spawns the viewer and reads every damaged
  output frame through `wlr-screencopy` (`copy_with_damage`). The time is the frame's
  presentation timestamp on CLOCK_MONOTONIC, from just before `spawn`. "Image on screen" is
  the first frame whose 24×24 px window-centre patch both differs from the pre-launch desktop
  in ≥ 90% of its pixels and has luma stdev > 2 (textured image, not a flat background).
  Toolkit-neutral: no viewer log line or self-report is used.
- **Compositor:** a private headless umbriel (`tools/firstframe/umbriel-headless.toml`):
  1920×1080 at 240 Hz (frames 4.2 ms apart), window animations off, startup cheatsheet off.
  The first harness run found that the cheatsheet overlay at the output centre tripped
  the detector. That is why the "differs from the desktop" test exists.
- **Check:** `--dump` frames of every frontend were compared by eye on the 24 MP JPEG and a
  photo. Same image, same colours (no R/B swap), fitted and centred.
- **Runs:** 20 trials per cell. In each trial the viewer order is shuffled per image, and two
  warm-up launches per viewer and image are discarded. The page cache is warm. Every viewer
  gets an empty `XDG_CONFIG_HOME` (defaults). 0 of 480 measured launches failed detection.
- **Machine:** 32 threads, RTX 3070 (NVIDIA 620.85), CachyOS kernel 7.4.0-rc5, `powersave`
  governor. Release builds of `alt-frontends`: GPUI (`rapidimg`), egui 0.38 / eframe with
  the glow renderer (`rapidimg-egui`), NSH 0.9 on GTK 4.24 with GSK `ngl` (`rapidimg-nsh`).
- Raw data: `tools/firstframe/results/frontends-2026-12-10.jsonl`.

### First image on screen (ms from spawn)

Median [bootstrap 95% CI of the median] (IQR). "decode" is `--decode-check` on the same file.

| image | decode | GPUI | egui | NSH |
|---|---:|---|---|---|
| 32 px PNG | 0 | 195 [185–208] (184–210) | **78** [73–84] (73–86) | 131 [125–139] (124–141) |
| 24 MP JPEG | 69 | 285 [279–288] (276–290) | **114** [111–120] (109–124) | 148 [142–153] (142–154) |
| 24 MP PNG | 141 | 362 [352–376] (349–378) | **185** [183–195] (183–198) | 202 [198–215] (198–216) |
| 24 MP WebP | 75 | 291 [281–300] (279–302) | **123** [118–130] (115–131) | 150 [143–156] (143–160) |
| 24 MP JXL | 48 | 261 [256–265] (255–266) | **120** [115–126] (114–129) | 180 [173–186] (172–193) |
| 24 MP AVIF | 120 | 348 [340–356] (337–359) | **183** [177–186] (176–189) | 192 [184–194] (183–195) |
| 24 MP HEIC | 657 | 881 [873–886] (872–889) | **705** [698–709] (696–710) | 718 [714–726] (708–727) |
| RAF (preview) | 5 | 194 [191–200] (188–204) | **83** [76–90] (75–91) | 130 [123–137] (122–142) |

Window first visible (median ms): GPUI and egui map with the image already in their first
buffer (map = image). NSH maps a blank window at 118–151 ms and the image follows.

### Findings

- **egui is fastest for every format**, 1.5–2.5× faster than GPUI to first image. Its floor
  (window + EGL context + first frame) is about 78 ms. GPUI's is about 195 ms: its
  Vulkan/GL device setup and surface test (see the 2026-12-08 notes).
- **NSH** has a floor of about 125–130 ms (GTK 4 start, engine thread, first mount). It shows
  the window before the decode ends, so for slow formats (HEIC) the window is up at about
  120 ms while egui and GPUI stay invisible until the image is ready.
- With a fast decode, all three are bound by toolkit start-up. With a slow decode (HEIC
  657 ms), all three converge on decode + 50–220 ms of upload and first frame. GPUI adds the
  most because it creates its window only after the decode (`docs/architecture.md`, Startup).
- **Refactor check:** GPUI built from `main` (before the core split) against this branch,
  same harness, 10 trials: 192/283/355/260/874 ms against 193/287/364/264/876 ms for
  tiny/JPEG/PNG/JXL/HEIC. Within run-to-run noise: the RGBA→BGRA swap moving to the
  frontend costs nothing measurable.

### Frontend options measured and not adopted

10 trials each, same harness (`tools/firstframe/results/variants-2026-12-10.jsonl`):

| variant | tiny | JPEG | PNG | JXL | HEIC |
|---|---:|---:|---:|---:|---:|
| egui glow (default) | 80 | 109 | 185 | 127 | 713 |
| egui wgpu (Vulkan) | 151 | 173 | 200 | 208 | 702 |
| egui, launch image shrunk to 2560×1440 on the pool | 89 | 122 | 196 | 117 | 700 |
| NSH, GSK `ngl` (default; NSH forces it on NVIDIA) | 129 | 142 | 203 | 180 | 711 |
| NSH, GSK `gl` | 128 | 149 | 212 | 191 | 712 |
| NSH, GSK `vulkan` | 208 | 225 | 230 | 250 | 715 |
| NSH, wait ≤150 ms in the root component so the first mount has the image | 124 | 157 | 211 | 175 | 720 |
| NSH, launch image shrunk to 2560×1440 | 137 | 142 | 212 | 171 | 734 |

- wgpu's Vulkan start-up costs egui 50–90 ms, which is why glow is the default.
- Shrinking the launch image saves upload and conversion but spends 15–20 ms resizing. The
  result is mixed, so both frontends keep source resolution at launch.
- Waiting in NSH's root component only delays the window. GTK's own start-up is the floor
  either way.

Limits: one machine and one GPU vendor, a headless compositor (no scanout or real vblank),
and a warm cache only. Cold-cache launches were not measured: dropping caches needs root.
Navigation (arrow keys) in the egui and NSH frontends was not exercised by the harness.

## 2026-12-10: Launch to first image, full egui port vs GPUI

Same harness and machine as the previous entry (`tools/firstframe/bench.sh`, private headless
umbriel, fresh config, 2 warm-ups, 12 interleaved shuffled trials, single-image folders),
release builds of branch `egui-port`. The egui build is now the full port (theme, font
lookup, gallery, scheduler), not the minimal viewer.

| image | egui (full port) | GPUI | GPUI / egui |
| --- | --- | --- | --- |
| tiny.png | 94 [84–107] | 199 [187–213] | 2.1× |
| big.jpg | 118 [116–134] | 286 [281–300] | 2.4× |
| big.png | 191 [187–210] | 375 [360–392] | 2.0× |
| big.webp | 129 [123–132] | 294 [292–302] | 2.3× |
| big.jxl | 124 [120–133] | 274 [266–279] | 2.2× |
| big.avif | 185 [180–187] | 354 [349–363] | 1.9× |
| big.heic | 714 [700–723] | 896 [879–915] | 1.25× |
| big.raf | 99 [83–115] | 196 [190–212] | 2.0× |

Median ms from spawn to first image on screen [95% bootstrap CI]. Both map with the image in
their first frame. Compared with the minimal egui viewer in the previous entry (80 / 109 / 185 / 127 ms for
tiny / jpg / png / webp), the full port costs 5–15 ms: the UI font lookup runs on the pool in
parallel with window creation (~30 ms, done before GL is ready), and theme resolution and the
first frame's layout add the rest.

## 2026-12-10: HEIF decode paths

In-process decode to RGBA8, median of 9 (15 for the first table) after warm-up, rayon on 32
threads. "Grid" files are the plasma image re-encoded the way phones store photos:
`heif-enc -q 70 [-b 10] --cut-tiles 512 -t 320` from a 16-bit PNG (10-bit) or the JPEG
(8-bit). The plasma fixture is one 6000×4000 Main 10 picture with WPP (x265 default).

| file | RGBA16 + rounding (old) | RGBA8 (new) |
| --- | --- | --- |
| plasma 24 MP, single picture | 648 | 611 |
| grid 24 MP, 10-bit | 79 | 44 |
| grid 12 MP, 10-bit | 44 | 27 |
| grid 24 MP, 8-bit | 77 | 44 |
| grid 12 MP, 8-bit | 44 | 26 |

| file | heic-rs | libheif default (1 codec, 4 tile threads) | libheif 32 codec / 32 tile threads |
| --- | --- | --- | --- |
| plasma 24 MP, single picture | 608 | 673 | 142 |
| grid 24 MP, 10-bit | 45 | 260 | 128 |
| grid 12 MP, 10-bit | 25 | 133 | 66 |

End to end (`--decode-check`, `system-libheif` build after the routing change): plasma
164 ms, grids 25–44 ms; 64×32 fixtures 0 ms (they took 4–8 ms through libheif before the
1 MP floor).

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
