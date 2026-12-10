# Development

## Toolchain

- Rust **1.100.1**, pinned in `rust-toolchain.toml` (gpui-pre 0.3.16 needs it). rustup
  installs it on first use: `rustup toolchain install 1.100.1 --profile minimal -c clippy -c rustfmt`.
- `nasm` (x86_64): rav1d's AV1 SIMD assembly, pulled in by `avif-decode`.
- A C compiler (`cc`/gcc): the default `libwebp` feature builds the vendored libwebp and links it
  statically, so there's no runtime dependency. `--no-default-features` builds pure-Rust WebP
  (`image-webp`) instead.
- `libjxl` and `libavif` (Arch `libjxl libavif`, Debian/Ubuntu `libjxl-dev libavif-dev`): the
  default `libjxl` and `libavif` features link them for JPEG XL and AVIF.
  `--no-default-features` uses pure-Rust jxl-oxide and avif-decode instead.
- Linux headers/libs: `wayland`, `libxkbcommon`, `fontconfig`, `freetype2`, `xz` (liblzma),
  `vulkan-icd-loader`. No X11 libraries are needed or linked.

## Everyday commands

```sh
cargo run -- ~/Pictures/photo.jpg          # debug build
cargo run --release -- --gallery ~/Pictures
cargo fmt
cargo clippy --all-targets -- -D warnings  # must be clean
cargo test                                 # GPUI crate + rapidimg-core (default-members)
cargo run --release -- --decode-check tests/fixtures/*.{jpg,png,heic,avif,jxl,raf}
```

Optional features: `--features system-libheif` (needs system libheif), `--features unrar`.

## Logging

rapidimg uses the [`log`](https://docs.rs/log) facade with `env_logger` set up in `main`.
Default filter: `rapidimg=info,warn`. env_logger matches targets by prefix, so `rapidimg`
also covers `rapidimg_core::*`.

```sh
RUST_LOG=rapidimg=debug rapidimg photo.raf   # per-image decode size/stage/timing, cancellations
RUST_LOG=debug rapidimg .                    # include GPUI/wgpu internals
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
- GPUI glob imports include GPUI's `test` macro: in test modules import items by name
  (`use super::{Viewer, fuzzy_score};`), not `use super::*`, in files that `use gpui_kit::*`.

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

## GUI testing

The window title can be prefixed for compositor rules or test harnesses:
`RAPIDIMG_TITLE_PREFIX='[agent-test] ' rapidimg …`. Use `XDG_CONFIG_HOME=<tmp>` for a
disposable config. rapidimg does not currently expose an accessibility tree, so automated
input needs a compositor-level tool.

## Checklists

**New image format:** add magic bytes to `sniff()` and a name to `format_name()`; decode to
RGBA in `decode_plain()`; decide whether EXIF orientation applies; add the extension to
`IMAGE_EXTS`; add a MIME type to `packaging/rapidimg.desktop`; add a fixture + canary entry;
update `README.md`, `docs/configuration.md` if configurable, and `CHANGELOG.md`.

**New action/keybinding:** add it to `actions!` and `defaults()` in `keys.rs`, register
`on_action` in `Viewer::render`, document it in `docs/configuration.md`.

**New config key:** field + default in `config.rs`, a case in `config::tests`, and a row in
`docs/configuration.md`.

## GPUI notes

- `RenderImage` frames are **BGRA**; build them with `to_render()`.
- Free textures with `window.drop_image` (via `pending_drop`); dropping the `Arc` alone does
  not release atlas space.
- `cx.spawn(async move |this, cx| …)` tasks are cancelled when the `Task` is dropped; store
  them in a field (`full_timer`, `anim_task`, `transform_task`) to control lifetime.
- `paint_image` has no transform; rotation happens on the CPU.
