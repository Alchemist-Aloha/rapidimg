# Architecture

rapidimg is one binary crate with one GPUI window and one view (`Viewer`). Everything slow
(file I/O, decoding, archive reads, folder scans) runs off the UI thread.

## Module map

| Module | Owns | Talks to |
| --- | --- | --- |
| `main.rs` | CLI, logging init, decode thread pool, GPUI app/window, `--decode-check` canary | everything |
| `viewer.rs` | View state, scheduler (request/prefetch/cancel), texture cache, rendering, input actions | all modules |
| `source.rs` | `MediaSource` trait, `DirSource`, `ArchiveSource`, sorting, sibling-folder lookup | `config` |
| `decode.rs` | Magic-byte sniffing, per-format decoders, EXIF, orientation, resize, animation frames | `config`, `source` |
| `cache.rs` | `ByteLru`: byte-bounded LRU with pinning, returns evicted values | — |
| `palette.rs` | Noctalia palette discovery/parsing, Material 3 role mapping, gpui-kit theme push | `config` |
| `keys.rs` | Actions (`actions!`), default keymap, `[keys]` overrides, key contexts | `config` |
| `config.rs` | `config.toml` schema with defaults | — |

## Threads and data flow

```text
 UI thread (GPUI)                          rapidimg-decode-N (rayon pool)
 ────────────────                          ──────────────────────────────
 action / mouse ─► Viewer::set_index
                   ├─ cache hit ─► display()
                   └─ request(idx) ─────────► job: check epoch + prefetch window
                      prefetch(±N) ───────►      read_bytes ─► decode ─► RenderImage
                                                 │
 on_msg(Msg::Image) ◄── unbounded channel ◄──────┘
   ├─ cache.insert (evicted → pending_drop → window.drop_image next frame)
   └─ if still current → display() (RAW preview → full hot-swap keeps zoom/pan)
```

- **Pool:** `rayon::ThreadPool` built in `main` (`performance.decode_threads`, 0 = cores−1).
  Decoders that parallelize internally (heic-rs grids, flashraw, jxl-oxide) run on the same pool.
- **Channel:** `futures::channel::mpsc::unbounded<Msg>`; one GPUI task drains it and calls
  `Viewer::on_msg`. Every job sends exactly one message so in-flight bookkeeping can't leak.
- **Epoch:** `Viewer::epoch` increments on every `open()`. Jobs carry the epoch they were
  started under; results for an old epoch are ignored. (`gen` is reserved in edition 2024.)
- **Cancellation:** before decoding, a job checks `cur_atomic` against the prefetch window and
  bails if the user has moved on. Full RAW developments also carry a `flashraw::CancelToken`
  that `set_index` cancels.
- **Small UI-thread work** (rotate/flip re-layout of pixels) uses `cx.background_spawn`.

## Decode pipeline (`decode.rs`)

1. `sniff()` picks a format from magic bytes; RAW is chosen by extension (TIFF-based RAWs
   share TIFF magic), CR3 also by its `crx ` brand.
2. One decoder per format (table in `specs.md` §1.2). HEIF uses `heic-rs` (10-bit capable),
   with optional system libheif first under `--features system-libheif`.
3. EXIF via `kamadak-exif` fills the HUD and gives orientation; applied for formats whose
   decoders don't already orient (JPEG/PNG/WebP/TIFF…, not HEIF/JXL/RAW display output).
4. `limit_size` downsamples anything over `MAX_TEXTURE` (16384 px) once.
5. RGBA → BGRA in place (GPUI `RenderImage` is BGRA).

Animations (GIF, APNG, animated WebP) come back as fully composited frames
(`Decoded::more`), capped at `MAX_ANIM_BYTES`; the viewer advances `frame` on a timer task.

### Two-stage RAW

`Want::Fast` returns the embedded JPEG preview (`Stage::RawPreview`). `display()` schedules a
`Want::RawFull` request after `raw.decode_delay_ms`, or immediately when zooming past 100%.
The full frame is cached under `(key, true)` and swapped in with zoom rescaled by the width
ratio so the view doesn't jump.

## Cache

`ByteLru<(String, bool), Tex>` keyed by `"<location>\0<entry name>"` plus "is full RAW".
Weight = width × height × 4 × frames. The current entry is pinned. Evicted textures are pushed
to `pending_drop` and released with `window.drop_image` at the start of the next render, which
frees their GPU atlas space. Gallery thumbnails use a separate 128 MiB `ByteLru<usize, Thumb>`.

## Rendering

- Canvas: a GPUI `canvas()` element calls `window.paint_image(bounds, image_bounds, …)`;
  zoom is device pixels per image pixel, so 100% is 1:1 on fractional-scale outputs.
- Rotation/flip are CPU re-layouts of the base texture (GPUI sprites can't be transformed).
- Overlays (bottom pill, EXIF card, toast, edge pill, palette) are plain `div`s styled from
  the `Palette` global; gpui-kit's `Theme` is updated too so kit components match.
- Gallery: `uniform_list` of rows; visible rows request thumbnails lazily.
- Key contexts: `RapidImg` normally, `RapidImgPalette` while the jump palette is open so typed
  characters reach `on_key_down` instead of triggering bindings.

## Theme

`palette::load` tries, in order: Noctalia `palettes/<Name>.json` (v5), `colorschemes/` (v4),
`~/.config/rapidimg/colors.toml` (Noctalia template output), Luciole's `colors.toml`, built-in.
`notify` watchers and `observe_window_appearance` (xdg-desktop-portal color-scheme) trigger
reloads; `palette::apply` sets the global and repaints.

## Invariants

- No blocking I/O or decoding on the UI thread.
- Every pool job sends exactly one `Msg`.
- Every `RenderImage` that leaves the cache or the view is passed to `window.drop_image`.
- Cache keys are built only by `Viewer::key`.
- Decode results are matched to the screen by cache key, never by index: a folder scan or
  rescan can reorder entries while a job is in flight. Index-keyed thumbnails are dropped
  whenever the listing changes.
- Theme reloads repaint (and log) only when the resolved palette actually changed.
