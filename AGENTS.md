## Project

rapidimg: Wayland-only GPUI + gpui-kit image viewer. Read `docs/README.md` first; `docs/specs.md`
is the source of truth for behavior, `docs/architecture.md` for how the code is laid out.

## Conventions

- Borrow first. .clone() is a last resort, not a default fix for the
  borrow checker. If you reach for .clone(), justify it in a comment.
  (Cloning an `Arc`/`Sender` to move into a pool job or GPUI task is expected and needs no comment.)
- Threads: nothing blocking on the GPUI UI thread. File I/O, decoding, archive reads and
  folder scans run on the rayon decode pool (`Viewer::pool`); small CPU work may use
  `cx.background_spawn`. No `std::thread::sleep` anywhere; wait with
  `cx.background_executor().timer(..)`.
- Every pool job sends exactly one `Msg` back. Every `RenderImage` removed from the cache or
  view goes through `pending_drop` → `window.drop_image`.
- Naming: snake_case for fns/vars, CamelCase for types, SCREAMING_SNAKE
  for consts. Modules are singular nouns (handler, not handlers).

## Banned patterns

- No unwrap() or expect() outside tests/ and src/main.rs.
- No `println!`/`eprintln!` outside src/main.rs CLI output (`--version`, `--help`,
  `--decode-check`, argument errors). Use the `log` macros.
- No .clone() in hot loops without a comment.
- No unsafe blocks without // SAFETY: explaining the invariant.
- No X11/XCB dependencies or features (`gpui-kit` stays `default-features = false`).

## Logging (required)

- Use the `log` facade; `env_logger` is initialised once in `main`. Do not add another logger.
- Every handled error is logged exactly once, where it is handled (not where it is
  propagated with `?`):
  - `error!`: a user action failed (open, trash, restore, invalid config or keymap).
  - `warn!`: degraded but continuing (decode/thumbnail failure, watcher unavailable,
    unusable palette file).
  - `info!`: lifecycle facts, at most about one line per user action (source opened,
    palette chosen, file trashed).
  - `debug!`: per-image detail and timings (decode size/stage/ms, cancellations).
  - `trace!`: per-frame or per-event noise only.
- Never silently discard a `Result` from I/O, decoding, watchers or trash operations:
  log it or surface it in the UI. `let _ =` is allowed only for channel sends to a closed
  receiver, GPUI `update` on a dropped entity, and paint/drop_image calls.
- Never log file contents, EXIF GPS coordinates or other personal data at `info` or above.
- New code paths that can fail must come with their log line in the same change.

## Documentation (required)

A change is not done until the docs match the code. In the same change:

- Behavior visible to users → `CHANGELOG.md` under `[Unreleased]` (Keep a Changelog sections).
- New/changed config key, keybinding, action, env var or CLI flag →
  `docs/configuration.md` (and `README.md` if it is a headline feature).
- New module, thread, channel message, cache or invariant → `docs/architecture.md`.
- New build step, dependency with system requirements, test fixture, or logging rule →
  `docs/development.md`; fixtures also get provenance in `tests/fixtures/README.md`.
- CI, packaging, runtime dependency or installed-file change → `docs/packaging.md`.
- Deviating from `docs/specs.md`, or choosing between real alternatives →
  add a dated entry to `docs/decisions.md`. Do not edit `specs.md` to match the code
  unless asked.
- Every `src/*.rs` file starts with a `//!` module doc; public items get `///` docs.
  `cargo doc --no-deps --document-private-items` must build without warnings.
- Keep `shortcut:` comments for known limits; mirror user-visible ones in `docs/decisions.md`.

## Lints

- rustfmt enforced in CI.
- `cargo test` must pass, including the real-file decode canary in `tests/fixtures/`.
