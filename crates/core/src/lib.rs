//! rapidimg-core: everything a rapidimg frontend shares, with no UI toolkit in it.
//!
//! A frontend (GPUI in the `rapidimg` crate; egui or NSH ports) owns the window, input and
//! textures. It gets straight RGBA pixels from [`decode`] (BGRA after
//! [`decode::Decoded::to_bgra`], on the decode thread), listings from [`source`], settings from [`config`], a byte-bounded
//! texture cache from [`cache`], and the launch path (first image before the window) from
//! [`launch`]. Theme resolution ([`palette`], [`font`]), default keybindings ([`keymap`]) and
//! shared presentation rules ([`ui`]) are here too, so every frontend looks and behaves alike.

pub mod cache;
pub mod config;
pub mod decode;
pub mod font;
pub mod keymap;
pub mod launch;
pub mod palette;
pub mod source;
pub mod ui;

static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Mark process start; call first thing in `main`. Later calls keep the first instant.
pub fn mark_start() {
    START.get_or_init(std::time::Instant::now);
}

/// Milliseconds since [`mark_start`], for `debug!` startup timings.
pub fn since_start() -> u128 {
    START.get().map_or(0, |t| t.elapsed().as_millis())
}
