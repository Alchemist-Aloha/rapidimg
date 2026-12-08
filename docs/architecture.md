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
| `palette.rs` | Color schemes (Noctalia, KDE `kdeglobals`, GNOME, built-ins), Material 3 role mapping, gpui-kit theme push | `config` |
| `keys.rs` | Actions (`actions!`), default keymap, `[keys]` overrides, key contexts, rebinding | `config` |
| `config.rs` | `rapidimg.toml` schema with defaults, `read`, comment-preserving `write` (`toml_edit`) | — |

## Startup

1. `main` loads the config, builds the decode pool and calls `viewer::boot`.
2. For an image or archive path without `--gallery`, `boot` prepares the first displayable
   image on the pool while GPUI starts. For an archive this includes opening and sorting its
   entries. RAW starts with its configured preview or full development.
3. GPUI awaits the pool's one-shot result without blocking its event loop, then opens the
   window. Its first frame uses the prepared image or the open/decode error. Window creation,
   including GPUI's surface-dependent GPU setup, follows the decode.
4. For a single image the folder scan and prefetch do not gate the window. For a gallery
   launch, neither the listing nor any thumbnail decode gates the window.
   The directory listing used to decide archive fallback is also the gallery's listing.

`RUST_LOG=rapidimg=debug` prints `startup: … at N ms` lines for each phase, measured from process start.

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
- **Watcher thread (`notify`):** one watcher covers `~/.config/rapidimg/` (config and
  `colors.toml`), Noctalia, Luciole and, for the KDE scheme, `~/.config` itself (only
  `kdeglobals` counts). A change to `rapidimg.toml` is parsed *on the watcher thread* and sent
  as `Msg::Config`; other changes send `Msg::Theme`. `arm_watcher` rebuilds it when the theme
  section changes.
- **Settings writes:** the settings page applies the new `Config` immediately, then a pool
  job runs `config::write` (read, edit with `toml_edit`, write a temp file, rename) under a
  process-wide mutex and replies with `Msg::Saved`. The watcher then delivers an equal config,
  which `apply_config` ignores.
- **Portal accent:** a GPUI task reads the xdg-desktop-portal accent color through `ashpd`
  (already built by GPUI) and follows changes. It only feeds the GNOME scheme.

| `Msg` | Sent by | Effect |
| --- | --- | --- |
| `Opened` / `OpenFailed` / `Rescan` | open/rescan jobs, folder watcher | new listing |
| `Image` / `Thumb` | decode jobs | cache + display |
| `Theme` | watcher | `reload_theme` |
| `Config(Result)` | watcher | `apply_config` (or one error toast) |
| `Saved(Option<err>)` | settings write job | re-arm watcher after first save, or error toast |

## Decode pipeline (`decode.rs`)

1. `sniff()` picks a format from magic bytes; RAW is chosen by extension (TIFF-based RAWs
   share TIFF magic), CR3 also by its `crx ` brand.
2. One decoder per format (table in `specs.md` §1.2). HEIF uses `heic-rs` (10-bit capable),
   with optional system libheif first under `--features system-libheif`.
3. EXIF via `kamadak-exif` fills the HUD and gives orientation; applied for formats whose
   decoders don't already orient (JPEG/PNG/WebP/TIFF…, not HEIF/JXL/RAW display output).
4. `limit_size` downsamples anything over `MAX_TEXTURE` (16384 px) once.
5. RGBA → BGRA in place (GPUI `RenderImage` is BGRA).

JPEG XL: jxl-oxide renders float planes on rayon's global pool. `jxl_rgba` converts them to
RGBA8 in parallel rows. jxl-oxide's own `ImageStream` does that one sample at a time and takes
~250 ms for 24 MP. Orientation, CMYK and integer planes still go through the stream.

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
- Key contexts on the root: `RapidImg` normally, `RapidImgPalette` while the jump palette is
  open, `RapidImgSettings` on the settings page (only Escape/Ctrl+, bound), and
  `RapidImgCapture` (nothing bound) while a rebind waits, so the keystroke reaches
  `on_key_down`. `keys::bind` clears and rebuilds the whole keymap on config changes.
- Info overlay visibility: `show_info` (key toggle/pin), `info_mouse` (hide-timer task for the
  mouse trigger), `info_held` (set by the action, cleared by `on_key_up` of the bound key).
- View size: `ViewMode::Preset(DisplaySize)` is recomputed from the window every frame;
  `ViewMode::Zoom` is a fixed device-pixel ratio after the user zooms.

## Theme

`palette::resolve` dispatches on `theme.source`. For `noctalia`/`custom` it tries, in order:
Noctalia `palettes/<Name>.json` (v5), `colorschemes/` (v4), `~/.config/rapidimg/colors.toml`
(Noctalia template output), Luciole's `colors.toml`, built-in. `kde` parses `kdeglobals`;
`gnome` uses libadwaita colors plus the portal accent; built-ins are 9-role tables. The
watcher, `observe_window_appearance` (portal color-scheme) and accent changes trigger reloads;
`palette::apply` sets the global and repaints.

## Invariants

- No blocking I/O or decoding on the UI thread.
- Every pool job sends exactly one `Msg`.
- Every `RenderImage` that leaves the cache or the view is passed to `window.drop_image`.
- Cache keys are built only by `Viewer::key`.
- Decode results are matched to the screen by cache key, never by index: a folder scan or
  rescan can reorder entries while a job is in flight. Index-keyed thumbnails are dropped
  whenever the listing changes.
- Theme reloads repaint (and log) only when the resolved palette actually changed.
- `Viewer::cfg` is replaced only through `apply_config`, which no-ops on an equal config and
  redoes only what changed (keymap, listing sort, watcher + theme, view mode, overlay state).
