# Development

## Toolchain

- Rust **1.100.1**, pinned in `rust-toolchain.toml` (the CI and package toolchain). rustup
  installs it on first use: `rustup toolchain install 1.100.1 --profile minimal -c clippy -c rustfmt`.
- `nasm` (x86_64): rav1d's AV1 SIMD assembly, pulled in by `avif-decode`.
- A C compiler (`cc`/gcc): the default `libwebp` feature builds the vendored libwebp and links it
  statically, so there's no runtime dependency. `--no-default-features` builds pure-Rust WebP
  (`image-webp`) instead.
- `libjxl` and `libavif` (Arch `libjxl libavif`, Debian/Ubuntu `libjxl-dev libavif-dev`): the
  default `libjxl` and `libavif` features link them for JPEG XL and AVIF.
  `--no-default-features` uses pure-Rust jxl-oxide and avif-decode instead.
- Linux libs: `xz` (liblzma) at build time; at run time eframe loads `libwayland-client`,
  `libwayland-egl`, `libEGL` (Mesa or the NVIDIA EGL driver), `libxkbcommon` and `libfontconfig`
(glyphs the UI font lacks) with `dlopen`.
  No X11 libraries are needed or linked. The `wgpu` feature (instead of the default `glow`)
  renders through Vulkan.

## Everyday commands

```sh
cargo run -- ~/Pictures/photo.jpg          # debug build
cargo run --release -- --gallery ~/Pictures
cargo fmt
cargo clippy --all-targets -- -D warnings  # must be clean
cargo test                                 # rapidimg + rapidimg-core (default-members)
cargo run --release -- --decode-check tests/fixtures/*.{jpg,png,heic,avif,jxl,raf}
```

Default features link system libraries: `libjxl`, `libavif` and `system-libheif` (libheif ≥ 1.21
with its libde265 plugin; Debian/Ubuntu `libheif-dev libheif-plugin-libde265`). Turn one off
with `--no-default-features --features …`; each falls back to a pure-Rust decoder. Optional:
`--features unrar`.

## Logging

rapidimg uses the [`log`](https://docs.rs/log) facade with `env_logger` set up in `main`.
Default filter: `rapidimg=info,warn`. env_logger matches targets by prefix, so `rapidimg`
also covers `rapidimg_core::*`.

```sh
RUST_LOG=rapidimg=debug rapidimg photo.raf   # per-image decode size/stage/timing, cancellations
RUST_LOG=debug rapidimg .                    # include eframe/winit/glow internals
```

| Level | Use for |
| --- | --- |
| `error!` | A user action failed (open, trash, restore, bad config/keymap) |
| `warn!` | Degraded but continuing (decode/thumbnail failure, watcher unavailable, unusable palette) |
| `info!` | Lifecycle facts, about one line per user action (source opened, palette chosen, file trashed) |
| `debug!` | Per-image detail and timings |
| `trace!` | Per-frame or per-event detail; never on by default |

Rules: log at the point where an error is handled (not where it is propagated with `?`);
never log file contents, EXIF GPS coordinates or other personal data at `info` or above;
`println!` is only for the CLI's own output (`--version`, `--decode-check`).

## Tests

- Unit tests live next to the code (`#[cfg(test)] mod tests`). The workspace's
  `default-members` makes a plain `cargo test` run both crates.
- `rapidimg-core` tests read fixtures from the root `tests/fixtures/` through
  `env!("CARGO_MANIFEST_DIR")/../../tests/fixtures`.
- `decode::tests::decodes_fixtures` (in `crates/core`) is the canary: real files in `tests/fixtures/`.
  Add a fixture (with provenance in `tests/fixtures/README.md`) when adding a format.

## Performance

- **Decode and thumbnail timings:**
  `cargo test --release timings -- --ignored --nocapture` decodes and thumbnails the 24 MP
  fixtures, times a 2560 px screen copy, and prints release-mode times. `screen_copy_bench`
  in the same module prints the median of 25 screen copies, for A/B comparisons. With
  `RUST_LOG=rapidimg=debug`, every decode logs `screen copy of … in N ms` when it was shrunk.
- **Startup phases:** with `RUST_LOG=rapidimg=debug`, rapidimg prints `startup: … at N ms` from
  process start: app running, window created, first frame, and the first render containing
  the image (not a compositor presentation timestamp).
- **Launch versus other viewers:** see [benchmarks.md](benchmarks.md) (local `bench/` scripts,
  headless umbriel).
- **Launch to first image, frame-accurate:** `tools/firstframe` (committed) spawns a viewer on a
  private headless umbriel (`tools/firstframe/umbriel-headless.toml`: 240 Hz, no animations,
  no cheatsheet) and timestamps the first compositor frame whose window centre shows image
  content, from `wlr-screencopy` presentation times. `--dump FILE.ppm` saves that frame to
  check it by eye. `tools/firstframe/bench.sh RUNS OUT.jsonl name=BINARY...` runs the
  interleaved, shuffled matrix with warm-up launches and fresh config dirs, then
  `summarize.py` prints medians with bootstrap 95% CIs. Images come from `bench/work/img`
  (`bench/run.sh` builds it). Needs `umbriel`; no other viewer.

## Alternative frontend

`crates/nsh` (`rapidimg-nsh`) is a minimal frontend over `rapidimg-core`: one image fitted to
the window, arrow keys / Space / Backspace / Page keys to step through the folder or archive,
Escape or Q to quit. It is not in `default-members`, so `cargo test` and CI do not build it;
check it with `cargo test --workspace` and `cargo clippy --workspace --all-targets`.

```sh
cargo run --release -p rapidimg-nsh -- photo.jpg    # Native Shell 0.9, GTK 4 backend, Rust only
cargo run --release --no-default-features --features wgpu,libwebp,libjxl,libavif,system-libheif -- photo.jpg  # rapidimg on Vulkan
```

- NSH needs GTK 4.14+ development files (`gtk4`, `pango`, `cairo`). It is a Rust-only NSH app
  (`nsh-platform-linux` without default features: no QuickJS, web view, GStreamer). NSH
  forces `GSK_RENDERER=ngl` on NVIDIA unless the variable is set.
- It honours `RAPIDIMG_TITLE_PREFIX` and `RUST_LOG=rapidimg=debug` (`startup: …` lines).
- rapidimg's icons are Lucide SVGs in `assets/icons/` (ISC, `LICENSE-LUCIDE`), copied from
  `gpui-kit-assets` 0.13.0, the set the GPUI frontend drew.

## GUI testing

The window title can be prefixed for compositor rules or test harnesses:
`RAPIDIMG_TITLE_PREFIX='[agent-test] ' rapidimg …`. Use `XDG_CONFIG_HOME=<tmp>` for a
disposable config.

`tools/guitest` runs scripted scenarios against a private **headless** umbriel
(`WLR_BACKENDS=headless`, 1920×1080, `tools/guitest/umbriel.toml`), so nothing reaches the
desktop session. Input and screenshots go through `tools/wldrive` (built with the workspace:
`cargo build --release -p wldrive`), a long-running client of that compositor's virtual
keyboard, virtual pointer and `wlr-screencopy` v3. Each run gets disposable images (copied from
`tests/fixtures`, plus an archive, an animated GIF and a second folder) and fresh XDG config,
data and cache dirs.

```sh
tools/guitest/run.sh target/release/rapidimg out/view tools/guitest/steps/view.txt
tools/guitest/compare.sh OLD_BINARY target/release/rapidimg out   # every scenario, A/B
sort -g -r out/rmse.txt | head                                    # biggest visual differences
```

A steps file has one `name: cmd; cmd` line per step and a screenshot after each. wldrive
commands: `key ctrl-o` (keystroke syntax as in the keymap), `type text`, `hold ctrl`,
`move X Y`, `click [left|right|middle] [X Y]`, `press`/`release`, `drag X1 Y1 X2 Y2`,
`scroll DY`; the runner adds `sleep S` and `sh CMD` (run in the data dir, e.g. to add a file
for the watcher). `compare.sh` writes side-by-side PNGs to `out/cmp/` and RMSE per step to
`out/rmse.txt`. `CONFIG=file run.sh …` seeds `rapidimg.toml`; `sh` steps can rewrite it at
`$W/cfg/rapidimg/rapidimg.toml` to test live reload. Never point it at a real session: it needs `umbriel` and headless wlroots, and
must not use a screenshot tool that talks to the desktop compositor.

`cargo test -p rapidimg --bin rapidimg` also exercises navigation and layout through the
viewer’s offscreen egui frames. It sends input through the raw hook and inspects rendered
bounds and accessibility nodes, without starting a compositor or using the desktop session.
The search scenarios inject egui clipboard and IME events; native clipboard transfers
go through Smithay on the existing Wayland display and require a compositor to exercise end to end.

## Checklists

**New image format:** add magic bytes to `sniff()` and a name to `format_name()`; decode to
RGBA in `decode_plain()`; decide whether EXIF orientation applies; add the extension to
`IMAGE_EXTS`; add a MIME type to `packaging/rapidimg.desktop`; add a fixture + canary entry;
update `README.md`, `docs/configuration.md` if configurable, and `CHANGELOG.md`.

**New action/keybinding:** add it to `DEFAULT_KEYS` and its label in `core::keymap`, handle the
name in `Viewer::run`, document it in `docs/configuration.md`.

**New config key:** field + default in `config.rs`, a case in `config::tests`, and a row in
`docs/configuration.md`.

## egui notes

- Decode jobs create textures on the pool (`Context::load_texture` is thread-safe); dropping
  the last `TextureHandle` frees it.
- No GPUI-style tasks: timers are `Instant` deadlines in `Viewer::tick`, and `frame` asks for a
  repaint at the next one.
- Scroll areas and popups size from the previous frame. If content grew, call
  `ctx.request_discard(reason)` or the first frame shows it clipped.
- `pointer.delta()` is zero on the first move after the pointer enters; look for
  `Event::PointerMoved`. Drags start after a movement threshold; anchor them at
  `pointer.press_origin()`.
- A `Modal`'s first frame is a sizing pass whose widgets drop focus; keep re-requesting focus
  until `has_focus` is true.
- Use `GpuiText::gpui(font)` rather than `RichText::font` for text, so line heights match the
  1.618× the layout was designed with. `ui.horizontal` centres children vertically; use
  `horizontal_top` when a child's height is not known yet.
