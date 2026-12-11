# Architecture

rapidimg is a Cargo workspace: a toolkit-free core and its frontends. Everything slow (file I/O, decoding, archive
reads, folder scans) runs off the UI thread.

- `crates/core` (`rapidimg-core`): no UI toolkit. Config, sources, decoders, the byte LRU,
  the launch path, and the presentation rules every frontend shares: color schemes
  (`palette`, colors as `Rgba`), UI font (`font`), default keymap and action labels
  (`keymap`), and layout constants, choice tables and small UI helpers (`ui`: grid layout,
  fuzzy palette match, prefetch window, name truncation). Its pixels are straight RGBA8.
- the root crate (`rapidimg`): the egui/eframe frontend (glow: OpenGL ES through EGL), one
  window and one view (`Viewer`). Until 0.4 this was a GPUI frontend; see
  `docs/decisions.md` (2026-12-10).
- `crates/nsh` (`rapidimg-nsh`): minimal frontend (one fitted image, folder stepping), a
  single `main.rs`. It hands the RGBA buffer to `ImageSrc::rgba` without a copy.
- `tools/guitest` + `tools/wldrive`: scripted GUI scenarios with screenshots on a private
  headless compositor, see `docs/development.md`.
- `tools/firstframe`: launch-to-first-image probe (screencopy), see `docs/development.md`.
  It re-imports the core modules at the crate root (`use rapidimg_core::{cache, config, …}`),
  so `crate::decode` and friends still resolve inside it.

Porting to another toolkit means writing a new frontend crate against `rapidimg-core`:
`launch::prepare` on a worker thread while the window system starts, then
`launch::decode_entry` per navigation (`launch::rescan` lists the folder after a single-file
launch), and upload `Decoded::pixels` in the order the
toolkit takes (egui takes RGBA as is; `Decoded::to_bgra` exists for BGRA toolkits). Colors, fonts, default keys
and layout rules come from the core; the scheduler (prefetch, cancellation, epochs) is
written per frontend against its toolkit's executor and texture type.

## Module map

| Module | Owns | Talks to |
| --- | --- | --- |
| `main.rs` | CLI, logging init, decode thread pool, boot decode and font lookup on the pool before eframe starts, `eframe::App` glue (`raw_input_hook` → `Viewer::filter_input`, `ui` → `Viewer::frame`), `--decode-check` canary | everything |
| `core::lib` | `mark_start` / `since_start` startup clock | — |
| `core::launch` | `prepare` (path → source, listing, first decode), `rescan`, `decode_entry` with its `decoded … in N ms` log line, `entry_key`, `priority_entry`, `sort_listing` | `config`, `decode`, `source` |
| `viewer.rs` | View state, scheduler (request/prefetch/cancel), texture cache, `Msg` handling, actions (`run(name)`), key dispatch, timers (`tick`), theme reload | all modules |
| `viewer/render.rs` | Per-frame layout: canvas (image mesh, checkerboard), toolbar, edge pill, toast, gallery grid, Information panel, pointer input | `viewer`, `material`, `theme` |
| `viewer/search.rs` | Jump editor, active-result navigation and one-at-a-time ranking of immutable listing snapshots | `core::ui`, `viewer` |
| `clipboard.rs` | Wayland clipboard worker; translates search-editor clipboard shortcuts only when the editor owns focus | `main`, `smithay-clipboard` |
| `viewer/tree.rs` | Gallery folder tree: listings, expansion, flattened rows | `core::source` |
| `viewer/settings.rs` | Settings modal: rail, pages, dropdowns, key capture | `core::ui`, `keys` |
| `core::source` | `MediaSource` trait, `DirSource`, `ArchiveSource`, sorting, folder-tree listing (`tree_children`, `tree_root`) and folder-jump walk (`neighbor_container`) | `config` |
| `core::decode` | Magic-byte sniffing, per-format decoders, EXIF, orientation, resize, animation frames | `config`, `source` |
| `core::cache` | `ByteLru`: byte-bounded LRU with pinning, returns evicted values | — |
| `core::palette` | Color schemes (Noctalia, KDE `kdeglobals`, GNOME, built-ins), Material 3 role mapping to `Rgba` | `config` |
| `core::font` | UI font (`UiFont`: family + rem size) from Noctalia, KDE, GNOME (portal) or the config | `config` |
| `theme.rs` | egui `Palette` (`Color32`) from `core::palette`, visuals, system font faces via fontdb, type scale and GPUI-compatible line heights (`GpuiText`) | `core::palette`, `core::font` |
| `core::keymap` | Default bindings in display order (`DEFAULT_KEYS`), `[keys]` overrides, action labels | `config` |
| `core::ui` | Shared constants (thumb size, delays, toast time), Settings choice tables, `grid`, `SearchIndex`, `in_window`, `frame_delay_ms`, name and size formatting | — |
| `material.rs` | Lucide icons (resvg, tinted, cached), Material 3 buttons, rail items, dialog and toolbar containers | `theme` |
| `keys.rs` | Keystroke syntax (`ctrl-shift-x`, `g g`), exact-modifier matching, 1 s sequence timeout, key contexts (Main, Palette, Settings, Capture) | `core::keymap` |
| `portal.rs` | `rapidimg-portal` thread: color-scheme, accent, GNOME font name, reduced motion via ashpd | — |
| `core::config` | `rapidimg.toml` schema with defaults, `read`, comment-preserving `write` (`toml_edit`) | — |

## Startup

1. `main` loads the config, builds the decode pool and calls `viewer::boot`. A folder or archive
   path starts in the gallery only with `--gallery` or `general.launch_view = "gallery"`.
2. Otherwise `main` prepares the first displayable image (and resolves the UI font) on the
   pool while eframe starts. For a
   folder or archive this includes opening and sorting its entries. RAW starts with its configured preview or full development.
3. eframe creates the window and GL context; the app creator then waits for the pool's
   one-shot result and uploads it, so the first frame already shows the prepared image or the
   open/decode error.
4. For a single image the folder scan and prefetch do not gate the window. Prefetch (neighbour
   decodes and folder preload) stays closed until the first image or its error has been
   presented: the frame that shows either arms `prefetch_armed`, and the next frame sets
   `Viewer::prefetch_open` and calls `prefetch`. Until then `prefetch` returns at once, so
   neighbour decodes never compete with GPU setup, texture upload or the first present. For a gallery
   launch, neither the listing nor any thumbnail decode gates the window.
   The directory listing used to decide archive fallback is also the gallery's listing.

`RUST_LOG=rapidimg=debug` prints `startup: … at N ms` lines for each phase, measured from process start.

## Threads and data flow

```text
 UI thread (eframe)                        rapidimg-decode-N (rayon pool)
 ──────────────────                        ──────────────────────────────
 action / mouse ─► Viewer::set_index
                   ├─ cache hit ─► display()
                   └─ request(idx) ─────────► job: check epoch + prefetch window
                      prefetch(±N) ───────►      read_bytes ─► decode ─► load_texture
                                                 │
 on_msg(Msg::Image) ◄── channel + repaint ◄──────┘
   ├─ cache.insert (evicted TextureHandle dropped → texture freed)
   └─ if still current → display() (RAW preview → full hot-swap keeps zoom/pan)
```

- **Pool:** `rayon::ThreadPool` built in `main` (`performance.decode_threads`, 0 = cores−1).
  Decoders that parallelize internally (heic-rs grids, flashraw, jxl-oxide) run on the same pool.
- **Channel:** an mpsc channel wrapped in `Tx`, whose `send` also requests a repaint; each
  frame drains it into `Viewer::on_msg`. Every job sends exactly one message so in-flight bookkeeping can't leak.
- **Epoch:** `Viewer::epoch` increments on every `open()`. Jobs carry the epoch they were
  started under; results for an old epoch are ignored. (`gen` is reserved in edition 2024.)
- **Cancellation:** before and after a speculative decode, its worker checks the source epoch,
  memory-policy revision, and `cur_atomic` against the current prefetch window. Full RAW also
  has a `flashraw::CancelToken`, canceled by `set_index`.
- **Prefetch scheduling:** `prefetch` replaces its queue on navigation, nearest first, and checks
  for pending siblings only after nearby images. `start_preloads` limits in-flight speculative
  image decodes (one Balanced, two High), counting old-source jobs until they reply. Low has
  no speculative neighbors by default. Demand requests enter the pool without waiting for an
  empty speculative slot.
- **Folder preload:** with the `next_folder` boundary, `prefetch` calls `preload_folder` when
  within a nonzero preset or configured neighbor distance of a folder edge. Streamed tar and
  solid archives are opened only on demand.
  A pool job finds the neighbour (`neighbor_container`: pre-order over `tree_children` under
  `tree_root`, archives as leaf folders, at most 2048 folder listings per jump), lists and sorts it, and replies with
  `Msg::Folder`. The listing goes into `Viewer::folders` (previous [0] / next [1]), stamped
  with the location it neighbours. If the arrival image (first, or last going back) is not cached,
  `request_entry` decodes its screen copy. Its cache key carries the sibling's location, so it sits
  in the shared cache. `jump_folder` takes a matching listing and skips the scan:
  `leave_source` → `Msg::Opened` → a cache hit. It then rescans to pick up changes, except
  with random sort, which would reshuffle the order. Otherwise a pool job runs the same walk and
  replies with `Msg::Jump`, which calls `open()` (or flashes "No next folder"). `leave_source` and sort/archive config changes clear the slots;
  the epoch makes in-flight preload replies stale.
- **Timers** (rescan debounce, full-resolution delay, animation frames, auto-hide, toast) are
  `Instant` deadlines checked by `tick` each frame; `frame` ends with
  `request_repaint_after(next deadline)`.
- **Watcher thread (`notify`):** one watcher covers `~/.config/rapidimg/` (config and
  `colors.toml`), Noctalia, Luciole, for the KDE scheme or font `~/.config` itself (only
  `kdeglobals` counts) and, for the Noctalia font, Noctalia's state dir (only `settings.toml`
  counts). A change to `rapidimg.toml` sends `Msg::ConfigChanged`; other changes send
  `Msg::Theme`. `arm_watcher` rebuilds it when the theme section changes.
- **Settings writes:** the viewer applies the new `Config` immediately. A lazy FIFO worker
  coalesces edits by key, preserves unrelated TOML, and reads current disk state when the watcher
  invalidates it. Replies have revisions so an older snapshot cannot undo a newer edit.
  Unwritten edits are retried on another edit or valid external reload. Normal exit drains the
  worker after the window closes.
- **Portal:** the `rapidimg-portal` thread follows XDG color scheme, accent, and reduced motion
  (or GNOME's animation setting on older portals). GNOME font is read once. Theme/font resolution
  runs off-thread and only the newest request may apply its result.
- **Clipboard:** a lazy thread owns text transfers on the application's existing Wayland display.
  Paste replies only reach the search session that requested them.

| `Msg` | Sent by | Effect |
| --- | --- | --- |
| `Opened` / `OpenFailed` / `Rescan` | open/rescan jobs, folder watcher | new listing; `Rescan` events within 300 ms share one rescan (`rescan_timer`) |
| `Trashed` / `Restored` | trash and restore jobs | drop the entry and re-key thumbnails, or reopen the restored file; toast. `trash_busy` serializes them |
| `Image` / `Thumb` | decode jobs | cache + display |
| `Folder` | folder preload job | keep the neighbour listing; decode its arrival image into the cache |
| `Jump` | folder-jump job (no preloaded listing) | open the target folder or archive |
| `Tree` | gallery tree listing job | store one folder's children; rebuild the tree rows |
| `Theme` | watcher | spawn off-thread theme/font resolution (`reload_theme`) |
| `ThemeResolved` | theme reload job | apply palette and font if the revision is current |
| `ConfigChanged` / `Preferences` | watcher / settings worker | ask for a fresh read, then apply a current reply or surface a save failure |
| `Search` | search ranker | apply matching indices only for the current query and listing; start any newer queued query |

## Decode pipeline (`decode.rs`)

1. `sniff()` picks a format from magic bytes; RAW is chosen by extension (TIFF-based RAWs
   share TIFF magic), CR3 also by its `crx ` brand.
2. One decoder per format (table in `specs.md` §1.2). HEIF uses `heic-rs` (10-bit capable),
   straight to rounded RGBA8. With the default `system-libheif` feature, large (≥ 1 MP) single-picture
   files go to libheif first with one codec thread per core (libde265 decodes WPP rows in
   parallel); grids stay on heic-rs.
3. EXIF via `kamadak-exif` fills the HUD and gives orientation; applied for formats whose
   decoders don't already orient (JPEG/PNG/WebP/TIFF…, not HEIF/JXL/RAW display output).
4. `limit_size` downsamples anything over `MAX_TEXTURE` (16384 px) once.
5. The core returns RGBA; the decode job uploads it as an egui `TextureHandle` on the pool
   (`Context::load_texture` is thread-safe), so the UI thread never copies pixels.
6. `Want::Fast` navigation and prefetch shrink native RGBA to cover the screen. `Decoded::full_width` carries
   the source width when the result is smaller.

SVG/SVGZ: `decode_svg` renders with resvg (system fonts loaded once into a shared fontdb).
`decode` takes the screen box (`cover`), and a `Want::Fast` SVG renders just large enough to
cover it (2048 px on the longer side before a window exists), because filter cost grows with
the area. It sets `Decoded::full_width` to the width of the 4096 px `Want::Full` render, and
`decode_entry` uses that as `Tex::source_w`, so zooming past the screen copy re-renders it as
it does for downscaled rasters. Detection is by `.svg`/`.svgz` name, else an `<svg` tag in the
first KiB of a text file. Thumbnails render straight at the cell size.

WebP: still images go through libwebp's advanced API with `use_threads` (the loop filter
runs on a second thread). A screen copy (`decode::screen_scaled`) is decoded straight at the
size that covers the screen by libwebp's scaler, so it needs no full-size buffer or resize pass. AVIF: with the default `libavif` feature, `decode::libavif` decodes
through the system libavif and dav1d (one thread per core) straight to RGBA8; on failure, or
without the feature, avif-decode (rav1d) does it. JPEG, PNG and HEIC stay on zune-jpeg, png
and heic-rs, which measured as fast as or faster than the C libraries (see `docs/decisions.md`).

JPEG XL: with the default `libjxl` feature, `decode::libjxl` decodes straight to RGBA8 on
libjxl's own thread pool (`JxlThreadParallelRunner`, one thread per core), outside rayon. If it fails, or
without the feature, jxl-oxide renders float planes on rayon's global pool. `jxl_rgba` converts them to
RGBA8 in parallel rows. jxl-oxide's own `ImageStream` does that one sample at a time and takes
~250 ms for 24 MP. Orientation, CMYK and integer planes still go through the stream.

Animations (GIF, APNG, animated WebP) come back as fully composited frames
(`Decoded::more`), capped at `MAX_ANIM_BYTES`; the viewer advances `frame` on a timer task.
Gallery thumbnails decode only the first displayed frame of GIF, APNG, or animated WebP.
`decode::reduced` skips the full-size decode where it can: JPEG through jpeg-decoder's DCT
scaling (1/2 to 1/8; zune-jpeg has none), WebP through libwebp's scaler, and HEIF through its
embedded thumbnail when that covers the card. Anything else, or a failure, decodes in full.

### Screen copy, then source resolution

Ordinary requests (`Want::Fast`: navigation and prefetch) produce a screen copy. A 24 MP image
on a 2560 × 1440 monitor becomes 2560 × 1707: about 17 MB instead of 96 MB to copy, upload
and cache. The GPU then rarely shrinks the copy by more than 2× (it samples bilinearly without
mipmaps, so larger shrink ratios shimmer).

`ViewMode::Zoom` is in device pixels per texture pixel, so source-relative zoom divides by
`Tex::scale()` (`Viewer::shown_scale`). That covers 100% (`actual`, double-click), the
`shrink` preset's no-upscale cap and the toolbar's percentage.

Each render, `ensure_resolution` checks whether a screen copy would be magnified (zoom in,
100%, a window bigger than the monitor the copy was made for). If so, it shows the cached
`(key, true)` source-resolution decode, or requests it with `Want::Full`. The swap uses the
same width-ratio zoom rescale as RAW, so the view doesn't jump. The source-resolution texture
stays on screen when you zoom back out.

Pausing also loads source resolution. `display()` calls `schedule_full`, which arms `full_timer`
for `view.full_resolution_delay_ms`; `0` skips the timer. When the timer fires and the index and
epoch are unchanged, it requests `Want::Full`. `set_index` drops the timer, so flipping past an
image never starts its full decode. The same timer handles the RAW development, using
`raw.decode_delay_ms`.

The launch image is decoded before any window exists, so it keeps source resolution.

### Two-stage RAW

`Want::Fast` returns the embedded JPEG preview (`Stage::RawPreview`), shrunk like any screen
copy. `display()` schedules a `Want::Full` request after `raw.decode_delay_ms`, or immediately
when zooming past 100% of the preview texture. The full development is never shrunk. It is
cached under `(key, true)` and swapped in with zoom rescaled by the width ratio, so the view
doesn't jump.

## Cache

`ByteLru<(String, bool), Tex>` keyed by `"<location>\0<entry name>"` plus "full resolution"
(`Want::Full`: source size, and the full development for RAW). `(key, false)` holds the screen
copy or RAW preview. A screen copy or preview that arrives late never replaces the `(key, true)`
texture on screen.
Weight = width × height × 4 × frames. `MemoryPolicy` resolves the preset and explicit cache
overrides. Changes resize both `ByteLru` caches live. The displayed image and visible
thumbnails are pinned. Dropping the last `TextureHandle` of an evicted entry frees its texture.

## Rendering

- Canvas: one textured mesh per image; zoom is device pixels per image pixel, so 100% is 1:1
  on fractional-scale outputs. Rotation and flips permute the quad's UVs (`corner_uvs`), no
  pixel re-layout. The checkerboard tiles a cached 240×240 texture (`Viewer::checker`),
  rebuilt when its colors change.
- The canvas toolbar, gallery controls and dialogs share Material 3 components
  (`material.rs`). Missing tonal-container roles are derived once when resolving the selected
  desktop or built-in scheme. Text uses GPUI's 1.618× line height (`GpuiText`) so layouts keep
  the sizes they had under GPUI. The toolbar wraps and centers complete action groups.
- Gallery: a `ScrollArea::show_rows` of grid rows. The rows laid out in a frame queue their
  thumbnails (`request_thumb` → `thumbs_queue`, in reading order) and record `gallery_visible`.
  `start_thumbs` caps concurrent decodes at one (Low), eight (Balanced), or sixteen (High),
  limited by pool size. It drops queued cells that have scrolled out of view. A listing
  generation prevents late thumbnails from being assigned to a reordered row. Jobs are
  counted until their one `Msg::Thumb` reply even if the source changed in the meantime.
  Failed previews are remembered until the listing is refreshed, preventing repaint-driven retries.
  Each virtual list uses the same row pitch for keyboard scroll targets and layout.
  Gallery and tree click actions are applied after rendering their visible rows so a view change
  or collapse can't invalidate the range in use. Pointer selection leaves the grid scroll position alone.
  Thumbnails are keyed by listing index. A rescan of the same source re-keys them by name
  (`ByteLru::rekey`), keeping files whose name, size and time are unchanged; trashing shifts the
  later ones down. The generation bump discards in-flight jobs for old indices.
- Jump to file uses a native egui text editor and one active result. It shares its source listing
  with a single ranking job on the pool. A per-listing index caches normalized names, and the
  worker keeps only the best displayed results. Revision checks discard old queries and listings.
- Keys are filtered in `raw_input_hook` before egui widgets see them. Physical key-down state
  distinguishes repeats from sequence presses because egui annotates repeat after the hook.
  `keys::Context` picks the bindings: `Main` normally, `Palette` for Jump to file, `Settings`
  for the dialog, and `Capture` during a rebind. Focused modal controls and popups handle their
  own keys before viewer navigation. The visible folder tree gets first use of its navigation keys.
  `F10` explicitly enters the toolbar/Information focus group instead of replacing the main Tab
  shortcut. Tab stays in that group until Escape, F10, a view change, or pointer use exits it.
- `viewer::tree` owns the gallery folder panel: listed children per folder, the expanded set and
  flattened rows (rebuilt only when a listing or expansion changes, rendered with `show_rows`).
  Row identity follows the path, so an asynchronous branch expansion does not move keyboard focus.
  `source_ready` reveals each newly opened location by expanding its ancestors from `tree_root`.
  Collapsing drops that folder's listing, so the next expand re-lists it on the pool.
- `viewer::settings` renders only the selected page, with a scroll area separate from the rail.
  The rail can collapse to icons without unmounting the page or resetting its scroll.
  Keyboard traversal stays in the dialog; capturing a shortcut returns focus to its binding.
- `Workspace` partitions the viewport into media and the optional Information dock. The dock can
  be on any edge (from `overlay.*_position` by aspect ratio), so the media region has an
  `origin`. Window-coordinate pointer positions go through `Workspace::local` before canvas math
  such as the zoom anchor. The floating Information card never docks; its position lives in
  `Viewer::info_pos`.
- Toolbar visibility: `toolbar_visible()` combines `toolbar.show` with the `toggle_pill` flip,
  pointer hover and a mouse idle timer (shared with the Information card). While
  the toolbar is hidden, the pointer must move more than `TOOLBAR_DEAD_ZONE` (8 logical px)
  from where it was first seen (`toolbar_anchor`, `past_dead_zone`) to show it. Gallery
  columns, preset zoom, cursor anchoring and keyboard pan all use the media size. Manual zoom
  stays a fixed device-pixel ratio. A pointer-triggered info card does not change the layout.
- The Jump to file popup retries layout when its result list grows. The Information dock and cards
  give the metadata scroll area its own layout rectangle below the header. A floating card is
  dragged from the title region; its Dock and Close controls sit outside that hit region.

## Theme

`palette::resolve` dispatches on `theme.source`. For `noctalia`/`custom` it tries, in order:
Noctalia `palettes/<Name>.json` (v5), `colorschemes/` (v4), `~/.config/rapidimg/colors.toml`
(Noctalia template output), Luciole's `colors.toml`, built-in. `kde` parses `kdeglobals`;
`gnome` uses libadwaita colors plus the portal accent; built-ins are 9-role tables. The
watcher and the portal thread (color scheme, accent) trigger reloads; `reload_theme`
resolves off the UI thread and `Msg::ThemeResolved` → `apply_theme` sets visuals and fonts.

`font::resolve` dispatches on `theme.font` and returns a `UiFont`. `main` resolves it on the
pool during startup (with no GNOME font yet) and `theme.rs` loads the family's faces from the
system fontdb into egui (`set_fonts`), with egui's default fonts as fallback. `reload_theme`
re-resolves it, using the GNOME `font-name` from the portal thread.

## Invariants

- No blocking I/O or decoding on the UI thread.
- Every pool job sends exactly one `Msg`. A decoder panic would abort the process from the
  rayon pool and skip that reply, so `decode::decode` and `decode::thumbnail` run the decoders
  under `catch_unwind` (`decode::contain`) and return the panic as an error.
- File and archive headers are untrusted. Sizes they declare never become an allocation as is:
  pixel buffers are capped at `decode::MAX_PIXELS` (2^28) before decoding where the decoder
  allows it, and archive entry buffers reserve at most 64 MiB up front (`source::entry_buf`).
- Textures are owned only by `TextureHandle`s in the caches and the view; nothing else keeps
  one alive, so eviction frees GPU memory.
- Cache keys are built only by `Viewer::key` (through `launch::entry_key`).
- Decode results are matched to the screen by cache key, never by index: a folder scan or
  rescan can reorder entries while a job is in flight. Index-keyed thumbnails are dropped
  whenever the listing changes.
- Theme reloads repaint (and log) only when the resolved palette actually changed.
- `Viewer::cfg` is replaced only through `apply_config`, which no-ops on an equal config and
  redoes only what changed (keymap, listing sort, watcher + theme, view mode, overlay state).
