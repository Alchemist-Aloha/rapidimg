//! GPUI side of the color scheme: the resolved [`rapidimg_core::palette::Palette`] as GPUI
//! colors, installed as a global and pushed into gpui-kit's theme.

use crate::config;
use gpui_kit::Hsla;
use rapidimg_core::palette::{self as core, Rgba};
pub use rapidimg_core::palette::{SCHEMES, has_light_variant, watch_paths};

/// Material 3 roles as GPUI colors; see [`rapidimg_core::palette::Palette`] for each role.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub surface: Hsla,
    pub surface_container: Hsla,
    pub surface_container_low: Hsla,
    pub surface_container_high: Hsla,
    pub surface_container_highest: Hsla,
    pub outline: Hsla,
    pub outline_variant: Hsla,
    pub shadow: Hsla,
    pub on_surface: Hsla,
    pub on_surface_variant: Hsla,
    pub primary: Hsla,
    pub on_primary: Hsla,
    pub secondary_container: Hsla,
    pub on_secondary_container: Hsla,
    pub hover: Hsla,
    pub on_hover: Hsla,
    pub error: Hsla,
    pub error_container: Hsla,
    pub on_error_container: Hsla,
}

impl gpui_kit::Global for Palette {}

fn hsla(c: Rgba) -> Hsla {
    gpui_kit::Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
    .into()
}

impl From<core::Palette> for Palette {
    fn from(p: core::Palette) -> Self {
        Self {
            surface: hsla(p.surface),
            surface_container: hsla(p.surface_container),
            surface_container_low: hsla(p.surface_container_low),
            surface_container_high: hsla(p.surface_container_high),
            surface_container_highest: hsla(p.surface_container_highest),
            outline: hsla(p.outline),
            outline_variant: hsla(p.outline_variant),
            shadow: hsla(p.shadow),
            on_surface: hsla(p.on_surface),
            on_surface_variant: hsla(p.on_surface_variant),
            primary: hsla(p.primary),
            on_primary: hsla(p.on_primary),
            secondary_container: hsla(p.secondary_container),
            on_secondary_container: hsla(p.on_secondary_container),
            hover: hsla(p.hover),
            on_hover: hsla(p.on_hover),
            error: hsla(p.error),
            error_container: hsla(p.error_container),
            on_error_container: hsla(p.on_error_container),
        }
    }
}

/// Resolve the active scheme (see [`rapidimg_core::palette::resolve`]) as GPUI colors.
pub fn resolve(cfg: &config::Theme, system_dark: bool, accent: Option<Rgba>) -> (Palette, bool) {
    let (p, dark) = core::resolve(cfg, system_dark, accent);
    (p.into(), dark)
}

/// Push the palette into gpui-kit's theme so kit components match.
pub fn apply(p: &Palette, dark: bool, cx: &mut gpui_kit::App) {
    use gpui_kit::component::theme::{Theme, ThemeMode as KitMode};
    Theme::change(if dark { KitMode::Dark } else { KitMode::Light }, None, cx);
    // `update`, not `global_mut`: kit paints from `tokens`, which only `update` keeps in step.
    Theme::update(cx, |t| {
        t.colors.background = p.surface;
        t.colors.foreground = p.on_surface;
        t.colors.muted_foreground = p.on_surface_variant;
        t.colors.border = p.outline_variant;
        t.colors.popover = p.surface_container;
        t.colors.popover_foreground = p.on_surface;
        t.colors.primary = p.primary;
        t.colors.primary_foreground = p.on_primary;
        t.colors.ring = p.primary;
        t.colors.progress_bar = p.primary;
        t.colors.list_hover = p.hover;
        // Menu item highlight: the Material 3 hover state layer.
        t.colors.accent = p.hover;
        t.colors.accent_foreground = p.on_hover;
        t.colors.danger = p.error;
    });
    cx.set_global(*p);
}
