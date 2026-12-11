//! Theme: the shared [`rapidimg_core::palette::Palette`] as egui colors and `Visuals`, and the
//! UI font from [`rapidimg_core::font`], looked up with fontdb and loaded into egui's fonts.
//! Text sizes follow GPUI's rem scale (`text_xs` 0.75 rem … `text_xl` 1.25 rem).

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId, Stroke};
use rapidimg_core::palette::{self as core, Rgba};
use resvg::usvg::fontdb;
use std::sync::Arc;

/// Material 3 roles as egui colors; see [`rapidimg_core::palette::Palette`] for each role.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub surface: Color32,
    pub surface_container: Color32,
    pub surface_container_low: Color32,
    pub surface_container_high: Color32,
    pub surface_container_highest: Color32,
    pub outline: Color32,
    pub outline_variant: Color32,
    pub shadow: Color32,
    pub on_surface: Color32,
    pub on_surface_variant: Color32,
    pub primary: Color32,
    pub on_primary: Color32,
    pub secondary_container: Color32,
    pub on_secondary_container: Color32,
    pub hover: Color32,
    pub on_hover: Color32,
    pub error: Color32,
    pub error_container: Color32,
    pub on_error_container: Color32,
    overlay: Overlay,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Overlay {
    fill: Color32,
    on_surface: Color32,
    on_variant: Color32,
    primary: Color32,
    minimum_alpha: u8,
}

fn luminance([r, g, b]: [f32; 3]) -> f32 {
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

fn contrast(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

impl Overlay {
    fn new(p: &core::Palette) -> Self {
        let bg = [
            p.surface_container_high.r,
            p.surface_container_high.g,
            p.surface_container_high.b,
        ];
        let bg_luma = luminance(bg);
        let readable = |ink: Rgba| {
            let luma = luminance([ink.r, ink.g, ink.b]);
            if ink.a == 1. && contrast(luma, bg_luma) >= 4.55 {
                (ink, luma)
            } else if contrast(1., bg_luma) >= contrast(0., bg_luma) {
                (Rgba::WHITE, 1.)
            } else {
                (Rgba::BLACK, 0.)
            }
        };
        let (on_surface, text_luma) = readable(p.on_surface);
        let (on_variant, muted_luma) = readable(p.on_surface_variant);
        let (primary, accent_luma) = readable(p.primary);
        let safe = |alpha: u8| {
            let a = f32::from(alpha) / 255.;
            // Bound both sRGB and linear blending over any photo by testing black and white.
            let low = luminance(bg.map(|v| v * a));
            let high = bg_luma * a + 1. - a;
            [text_luma, muted_luma, accent_luma].into_iter().all(|ink| {
                (ink <= low && contrast(ink, low) >= 4.55)
                    || (ink >= high && contrast(ink, high) >= 4.55)
            })
        };
        let (mut low, mut high) = (0u8, 255u8);
        while low < high {
            let mid = low + (high - low) / 2;
            if safe(mid) { high = mid } else { low = mid + 1 }
        }
        Self {
            fill: color(Rgba {
                a: 1.,
                ..p.surface_container_high
            }),
            on_surface: color(on_surface),
            on_variant: color(on_variant),
            primary: color(primary),
            minimum_alpha: low,
        }
    }
}

impl Palette {
    /// Photo-overlay colors and fill, clamped so arbitrary photos cannot wash out the ink.
    pub fn photo_overlay(self, opacity: f32) -> (Self, Color32) {
        let ink = self.overlay;
        let fill = fade(ink.fill, opacity.max(f32::from(ink.minimum_alpha) / 255.));
        (
            Self {
                on_surface: ink.on_surface,
                on_surface_variant: ink.on_variant,
                primary: ink.primary,
                ..self
            },
            fill,
        )
    }
}

fn color(c: Rgba) -> Color32 {
    let u = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    Color32::from_rgba_unmultiplied(u(c.r), u(c.g), u(c.b), u(c.a))
}

impl From<core::Palette> for Palette {
    fn from(p: core::Palette) -> Self {
        Self {
            surface: color(p.surface),
            surface_container: color(p.surface_container),
            surface_container_low: color(p.surface_container_low),
            surface_container_high: color(p.surface_container_high),
            surface_container_highest: color(p.surface_container_highest),
            outline: color(p.outline),
            outline_variant: color(p.outline_variant),
            shadow: color(p.shadow),
            on_surface: color(p.on_surface),
            on_surface_variant: color(p.on_surface_variant),
            primary: color(p.primary),
            on_primary: color(p.on_primary),
            secondary_container: color(p.secondary_container),
            on_secondary_container: color(p.on_secondary_container),
            hover: color(p.hover),
            on_hover: color(p.on_hover),
            error: color(p.error),
            error_container: color(p.error_container),
            on_error_container: color(p.on_error_container),
            overlay: Overlay::new(&p),
        }
    }
}

/// `c` at `alpha` (0–1) of its own opacity.
pub fn fade(c: Color32, alpha: f32) -> Color32 {
    c.gamma_multiply(alpha)
}

/// `layer` (a state-layer color with its alpha) over `base`, opaque where `base` is.
pub fn blend(base: Color32, layer: Color32) -> Color32 {
    let [r, g, b, a] = layer.to_srgba_unmultiplied();
    let t = a as f32 / 255.;
    let [br, bg, bb, ba] = base.to_srgba_unmultiplied();
    let mix = |x: u8, y: u8| (x as f32 * (1. - t) + y as f32 * t).round() as u8;
    Color32::from_rgba_unmultiplied(mix(br, r), mix(bg, g), mix(bb, b), ba)
}

/// egui's widget colors from the palette, for the few stock widgets the viewer uses
/// (scroll bars, the card-size slider, text cursor).
pub fn apply(ctx: &egui::Context, p: &Palette, dark: bool) {
    let mut v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.panel_fill = p.surface;
    v.window_fill = p.surface_container_high;
    v.window_stroke = Stroke::new(1., p.outline_variant);
    v.extreme_bg_color = p.surface_container_highest;
    v.faint_bg_color = p.surface_container_low;
    v.override_text_color = Some(p.on_surface);
    v.hyperlink_color = p.primary;
    v.selection.bg_fill = p.primary;
    v.selection.stroke = Stroke::new(1., p.on_primary);
    v.weak_text_color = Some(p.on_surface_variant);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.surface_container;
    w.noninteractive.weak_bg_fill = p.surface_container;
    w.noninteractive.bg_stroke = Stroke::new(1., p.outline_variant);
    w.noninteractive.fg_stroke = Stroke::new(1., p.on_surface);
    w.inactive.bg_fill = p.surface_container_highest;
    w.inactive.weak_bg_fill = p.surface_container_highest;
    w.inactive.fg_stroke = Stroke::new(1., p.on_surface_variant);
    w.hovered.bg_fill = p.hover;
    w.hovered.weak_bg_fill = p.hover;
    w.hovered.fg_stroke = Stroke::new(1., p.on_hover);
    w.hovered.bg_stroke = Stroke::new(1., p.outline);
    w.active.bg_fill = p.primary;
    w.active.weak_bg_fill = p.secondary_container;
    w.active.fg_stroke = Stroke::new(1., p.on_secondary_container);
    w.open.weak_bg_fill = p.secondary_container;
    v.slider_trailing_fill = true;
    ctx.set_visuals(v);
}

/// GPUI's default rem in logical px; the resolved font may scale it.
pub const DEFAULT_REM: f32 = rapidimg_core::font::DEFAULT_REM;

/// Font faces found for the configured family: regular, and medium / semibold weights when
/// the family has them (egui draws weights as separate families).
#[derive(Clone)]
pub struct Faces {
    pub family: String,
    regular: (Arc<Vec<u8>>, u32),
    medium: Option<(Arc<Vec<u8>>, u32)>,
    semibold: Option<(Arc<Vec<u8>>, u32)>,
}

impl PartialEq for Faces {
    fn eq(&self, other: &Self) -> bool {
        self.family == other.family
    }
}

/// Families tried when no font is set or the set one isn't installed: GPUI's default, then a
/// common system sans. egui's bundled font is the last resort.
const DEFAULT_FAMILIES: [&str; 2] = ["IBM Plex Sans", "Noto Sans"];

/// Faces for `family`, or the default families when it is `None` or not installed (one
/// warning). Blocking (scans the font directories): pool only.
/// shortcut: no fontconfig aliases or fallback chains; a family fontconfig would substitute
/// (e.g. `sans-serif`) gets the defaults. Use fontconfig if users ask.
pub fn find_faces(family: Option<&str>) -> Option<Faces> {
    let t = std::time::Instant::now();
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    if let Some(f) = family {
        if let Some(faces) = query(&db, f) {
            log::debug!("font {f:?} loaded in {} ms", t.elapsed().as_millis());
            return Some(faces);
        }
        log::warn!("UI font {f:?} not found; using the default font");
    }
    DEFAULT_FAMILIES.iter().find_map(|f| query(&db, f))
}

fn query(db: &fontdb::Database, family: &str) -> Option<Faces> {
    let face = |weight: u16| {
        let id = db.query(&fontdb::Query {
            families: &[fontdb::Family::Name(family)],
            weight: fontdb::Weight(weight),
            ..Default::default()
        })?;
        db.with_face_data(id, |data, index| (id, (Arc::new(data.to_vec()), index)))
    };
    let (regular_id, regular) = face(400)?;
    // A family without the weight answers with its nearest face; keep only real ones.
    let other = |w| face(w).filter(|(id, _)| *id != regular_id).map(|f| f.1);
    let faces = Faces {
        family: family.to_string(),
        medium: other(500),
        semibold: other(600),
        regular,
    };
    Some(faces)
}

/// Install `faces` (or egui's default font) as the proportional family, with `medium` and
/// `semibold` named families.
pub fn install_fonts(ctx: &egui::Context, faces: Option<&Faces>) {
    let mut fonts = FontDefinitions::default();
    let base = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut add = |name: &str, face: Option<&(Arc<Vec<u8>>, u32)>| -> Vec<String> {
        let mut list = base.clone();
        if let Some((data, index)) = face {
            let mut fd = FontData::from_owned(data.as_ref().clone());
            fd.index = *index;
            fonts.font_data.insert(name.to_string(), Arc::new(fd));
            list.insert(0, name.to_string());
        }
        list
    };
    let regular = add("ui", faces.map(|f| &f.regular));
    let medium = match faces.and_then(|f| f.medium.as_ref()) {
        Some(m) => add("ui-medium", Some(m)),
        None => regular.clone(),
    };
    let semibold = match faces.and_then(|f| f.semibold.as_ref()) {
        Some(m) => add("ui-semibold", Some(m)),
        None => medium.clone(),
    };
    fonts.families.insert(FontFamily::Proportional, regular);
    fonts
        .families
        .insert(FontFamily::Name("medium".into()), medium);
    fonts
        .families
        .insert(FontFamily::Name("semibold".into()), semibold);
    ctx.set_fonts(fonts);
}

/// Font weight of a text run.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
}

/// GPUI's text sizes at the current rem.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Type {
    pub rem: f32,
}

impl Type {
    pub fn font(self, rems: f32, w: Weight) -> FontId {
        let family = match w {
            Weight::Regular => FontFamily::Proportional,
            Weight::Medium => FontFamily::Name("medium".into()),
            Weight::Semibold => FontFamily::Name("semibold".into()),
        };
        FontId::new(self.rem * rems, family)
    }
    pub fn xs(self) -> FontId {
        self.font(0.75, Weight::Regular)
    }
    pub fn sm(self) -> FontId {
        self.font(0.875, Weight::Regular)
    }
    pub fn base(self) -> FontId {
        self.font(1., Weight::Regular)
    }
    /// GPUI's line height (golden ratio) for `font`.
    pub fn line(self, font: &FontId) -> f32 {
        font.size * 1.618
    }
}

/// GPUI's text box for egui text: every line is 1.618 × the font size (GPUI's default
/// `line_height`), with the glyphs centred in it as GPUI's half-leading does.
pub trait GpuiText {
    /// Set `font` and GPUI's line height for it.
    fn gpui(self, font: FontId) -> Self;
}

impl GpuiText for egui::RichText {
    fn gpui(self, font: FontId) -> Self {
        let h = font.size * 1.618;
        self.font(font).line_height(Some(h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photo_overlays_keep_ink_readable_over_black_and_white_photos() {
        for mode in [
            rapidimg_core::config::ThemeMode::Dark,
            rapidimg_core::config::ThemeMode::Light,
        ] {
            let cfg = rapidimg_core::config::Theme {
                source: "github".into(),
                mode,
                ..Default::default()
            };
            let (p, _) = core::resolve(&cfg, true, None);
            let rgb = |c: Color32| {
                let [r, g, b, _] = c.to_srgba_unmultiplied();
                [r, g, b].map(|v| f32::from(v) / 255.)
            };
            let (ink, fill) = Palette::from(p).photo_overlay(0.1);
            assert!(fill.a() > 26);
            let a = f32::from(fill.a()) / 255.;
            let background = rgb(fill);
            let bg = luminance(background);
            for color in [ink.on_surface, ink.on_surface_variant, ink.primary] {
                let text = luminance(rgb(color));
                for photo in [0., 1.] {
                    let srgb = luminance(background.map(|v| v * a + photo * (1. - a)));
                    let linear = bg * a + photo * (1. - a);
                    assert!(contrast(text, srgb) >= 4.5, "{cfg:?}, {text} vs {srgb}");
                    assert!(contrast(text, linear) >= 4.5, "{cfg:?}, {text} vs {linear}");
                }
            }
        }
    }
}
