//! GPUI side of the UI font: [`rapidimg_core::font::resolve`] as a GPUI global.

use crate::config;
use gpui_kit::{Pixels, SharedString, px};
pub use rapidimg_core::font::noctalia_state_dir;

/// The resolved UI font. `None` keeps GPUI's defaults (`.SystemUIFont`, 16 px rem).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiFont {
    pub family: Option<SharedString>,
    pub rem: Option<Pixels>,
}

impl gpui_kit::Global for UiFont {}

/// Resolve `theme.font` / `theme.font_size`. `gnome` is the portal's
/// `org.gnome.desktop.interface font-name`, read asynchronously (`None` until it arrives).
pub fn resolve(cfg: &config::Theme, gnome: Option<&str>) -> UiFont {
    let f = rapidimg_core::font::resolve(cfg, gnome);
    UiFont {
        family: f.family.map(SharedString::from),
        rem: f.rem.map(px),
    }
}
