//! Material 3 surfaces and controls drawn with egui, matching the GPUI frontend's
//! `material.rs`: icon buttons with state layers, text/outlined/tonal/filled buttons, rail
//! destinations, section headers, and the dialog / toolbar / pill containers. Icons are the
//! Lucide SVGs gpui-kit ships (`assets/icons`, ISC), rasterized once per size.

use crate::theme::GpuiText;
use crate::theme::{Palette, Type, Weight, blend, fade};
use eframe::egui::{
    self, Color32, CornerRadius, Frame, Margin, Rect, Response, RichText, Sense, Shadow, Stroke,
    TextureHandle, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use std::collections::HashMap;

macro_rules! icons {
    ($($name:ident => $file:literal),* $(,)?) => {
        /// Icons the viewer draws.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Icon { $($name),* }
        impl Icon {
            fn svg(self) -> &'static [u8] {
                match self { $(Icon::$name => include_bytes!(concat!("../assets/icons/", $file, ".svg"))),* }
            }
        }
    };
}

icons! {
    Archive => "archive",
    Check => "check",
    ChevronDown => "chevron-down",
    ChevronRight => "chevron-right",
    Close => "close",
    Cpu => "cpu",
    EyeOff => "eye-off",
    FolderClosed => "folder-closed",
    FolderOpen => "folder-open",
    Frame => "frame",
    GalleryVerticalEnd => "gallery-vertical-end",
    Info => "info",
    Keyboard => "keyboard",
    LayoutDashboard => "layout-dashboard",
    LayoutGrid => "layout-grid",
    Maximize => "maximize",
    Minus => "minus",
    MousePointer => "mouse-pointer",
    Palette => "palette",
    PanelLeftClose => "panel-left-close",
    PanelLeftOpen => "panel-left-open",
    PanelRight => "panel-right",
    PictureInPicture2 => "picture-in-picture-2",
    Pin => "pin",
    Plus => "plus",
    Search => "search",
    Settings => "settings",
}

/// Rasterized icons, white on transparent, tinted when painted.
#[derive(Default)]
pub struct Icons {
    tex: HashMap<(Icon, u32), Option<TextureHandle>>,
}

impl Icons {
    /// Paint `icon` centered in `rect` at `size` logical px.
    pub fn paint(&mut self, ui: &Ui, icon: Icon, rect: Rect, size: f32, tint: Color32) {
        let ppp = ui.ctx().pixels_per_point();
        let px = (size * ppp).round().max(1.) as u32;
        let tex = self
            .tex
            .entry((icon, px))
            .or_insert_with(|| rasterize(ui.ctx(), icon, px));
        if let Some(t) = tex {
            let r = Rect::from_center_size(rect.center(), Vec2::splat(size));
            ui.painter().image(
                t.id(),
                r,
                Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                tint,
            );
        }
    }

    /// Drop all rasterizations (after a scale-factor change they are the wrong size).
    pub fn clear(&mut self) {
        self.tex.clear();
    }
}

fn rasterize(ctx: &egui::Context, icon: Icon, px: u32) -> Option<TextureHandle> {
    let text = String::from_utf8_lossy(icon.svg()).replace("currentColor", "#ffffff");
    let tree = resvg::usvg::Tree::from_str(&text, &resvg::usvg::Options::default())
        .inspect_err(|e| log::warn!("icon {icon:?}: {e}"))
        .ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px)?;
    let s = px as f32 / tree.size().width();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(s, s),
        &mut pixmap.as_mut(),
    );
    // tiny-skia is premultiplied RGBA, as egui stores colors.
    let pixels = pixmap
        .pixels()
        .iter()
        .map(|p| Color32::from_rgba_premultiplied(p.red(), p.green(), p.blue(), p.alpha()))
        .collect();
    let img = egui::ColorImage::new([px as usize, px as usize], pixels);
    Some(ctx.load_texture(
        format!("icon-{icon:?}-{px}"),
        img,
        egui::TextureOptions::LINEAR,
    ))
}

/// Button emphasis levels (Material 3).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Emphasis {
    Text,
    Outlined,
    Tonal,
    Filled,
}

/// Fill and state layers of a button: resting fill, plus 8% (hover) / 12% (pressed) of the
/// foreground on top.
fn state_fill(resp: &Response, fill: Option<Color32>, fg: Color32) -> Color32 {
    let base = fill.unwrap_or(Color32::TRANSPARENT);
    let layer = if resp.is_pointer_button_down_on() {
        0.12
    } else if resp.hovered() {
        0.08
    } else {
        return base;
    };
    let l = fade(fg, layer);
    if fill.is_some() { blend(base, l) } else { l }
}

fn focus_ring(ui: &Ui, resp: &Response, radius: f32, p: &Palette) {
    if resp.has_focus() {
        ui.painter().rect_stroke(
            resp.rect.expand(1.),
            radius + 1.,
            Stroke::new(2., p.primary),
            egui::StrokeKind::Outside,
        );
    }
}

/// Default icon-button hit target, shared with fixed-width action groups.
pub(crate) const ICON_BUTTON_SIZE: Vec2 = vec2(36., 40.);

/// A 36 × 40 icon button with a tooltip; `selected` uses the tonal container.
pub fn icon_button(
    ui: &mut Ui,
    icons: &mut Icons,
    icon: Icon,
    label: &str,
    p: &Palette,
    selected: bool,
) -> Response {
    icon_button_sized(ui, icons, icon, label, p, selected, ICON_BUTTON_SIZE, true)
}

/// [`icon_button`] at another size; `enabled = false` greys it out and ignores clicks.
#[allow(clippy::too_many_arguments)]
pub fn icon_button_sized(
    ui: &mut Ui,
    icons: &mut Icons,
    icon: Icon,
    label: &str,
    p: &Palette,
    selected: bool,
    size: Vec2,
    enabled: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let (fill, fg) = if selected {
        (Some(p.secondary_container), p.on_secondary_container)
    } else {
        (None, p.on_surface_variant)
    };
    let fg = if enabled { fg } else { fade(fg, 0.38) };
    let r = size.y.min(size.x) / 2.;
    if ui.is_rect_visible(rect) {
        let f = if enabled {
            state_fill(&resp, fill, fg)
        } else {
            fill.unwrap_or_default()
        };
        ui.painter().rect_filled(rect, r, f);
        icons.paint(ui, icon, rect, 16., fg);
        focus_ring(ui, &resp, r, p);
    }
    let label_s = label.to_string();
    resp.widget_info(|| WidgetInfo::selected(egui::Role::Button, enabled, selected, &label_s));
    resp.on_hover_text(label)
}

pub(crate) fn control_height(text_height: f32) -> f32 {
    (text_height + 12.).max(40.)
}

pub(crate) fn button_height(ui: &Ui, t: Type) -> f32 {
    control_height(ui.fonts_mut(|f| f.row_height(&t.font(0.875, Weight::Medium))))
}

/// A labelled pill button (at least 40 px tall, 16 px side padding).
pub fn button(ui: &mut Ui, text: &str, t: Type, p: &Palette, emphasis: Emphasis) -> Response {
    let height = button_height(ui, t);
    button_sized(ui, text, t, p, emphasis, height, 16., None)
}

/// [`button`] with explicit height, padding and an optional maximum width (text is cut with
/// an ellipsis).
#[allow(clippy::too_many_arguments)]
pub fn button_sized(
    ui: &mut Ui,
    text: &str,
    t: Type,
    p: &Palette,
    emphasis: Emphasis,
    height: f32,
    pad: f32,
    max_w: Option<f32>,
) -> Response {
    let (fill, fg) = match emphasis {
        Emphasis::Text => (None, p.primary),
        Emphasis::Outlined => (None, p.on_surface_variant),
        Emphasis::Tonal => (Some(p.secondary_container), p.on_secondary_container),
        Emphasis::Filled => (Some(p.primary), p.on_primary),
    };
    let font = t.font(0.875, Weight::Medium);
    let wrap = max_w.map_or(f32::INFINITY, |w| (w - 2. * pad).max(8.));
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, fg);
    job.wrap.max_width = wrap;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let size = vec2(galley.size().x + 2. * pad, height);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let r = height / 2.;
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, r, state_fill(&resp, fill, fg));
        if emphasis == Emphasis::Outlined {
            ui.painter().rect_stroke(
                rect,
                r,
                Stroke::new(1., p.outline),
                egui::StrokeKind::Inside,
            );
        }
        let pos = rect.center() - galley.size() / 2.;
        ui.painter().galley(pos, galley, fg);
        focus_ring(ui, &resp, r, p);
    }
    let label = text.to_string();
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, &label));
    resp
}

pub(crate) fn expanded_rail_width<'a>(
    ui: &Ui,
    t: Type,
    labels: impl Iterator<Item = &'a str>,
) -> f32 {
    let font = t.font(0.75, Weight::Medium);
    ui.fonts_mut(|f| {
        labels.fold(80., |width: f32, label| {
            let galley = f.layout_no_wrap(label.into(), font.clone(), Color32::PLACEHOLDER);
            width.max(galley.size().x.ceil() + 16.)
        })
    })
}

/// A navigation-rail destination: a tonal indicator around the icon and, expanded, the label.
#[allow(clippy::too_many_arguments)]
pub fn rail_button(
    ui: &mut Ui,
    id: egui::Id,
    icons: &mut Icons,
    icon: Icon,
    label: &str,
    t: Type,
    p: &Palette,
    selected: bool,
    expanded_width: Option<f32>,
    focus_visible: bool,
) -> Response {
    let galley = expanded_width.map(|_| {
        ui.fonts_mut(|f| {
            f.layout_no_wrap(
                label.into(),
                t.font(0.75, Weight::Medium),
                Color32::PLACEHOLDER,
            )
        })
    });
    let label_h = galley.as_ref().map_or(0., |g| g.size().y + 4.);
    let size = expanded_width.map_or(vec2(56., 48.), |w| vec2(w, (40. + label_h).max(64.)));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let resp = ui.interact(rect, id, Sense::click());
    let ink = if selected {
        p.on_surface
    } else {
        p.on_surface_variant
    };
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, 14., state_fill(&resp, None, ink));
        let ind = Rect::from_center_size(
            pos2(rect.center().x, rect.center().y - label_h / 2.),
            vec2(56., 32.),
        );
        if selected {
            ui.painter().rect_filled(ind, 16., p.secondary_container);
        }
        let tint = if selected {
            p.on_secondary_container
        } else {
            ink
        };
        icons.paint(ui, icon, ind, 20., tint);
        if let Some(galley) = galley {
            ui.painter().galley(
                pos2(rect.center().x - galley.size().x / 2., ind.bottom() + 4.),
                galley,
                ink,
            );
        }
        if focus_visible {
            focus_ring(ui, &resp, 14., p);
        }
    }
    resp.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, selected, label));
    if expanded_width.is_none() {
        let tooltip = if focus_visible && resp.has_focus() && ui.clip_rect().contains(rect.center())
        {
            egui::Tooltip::for_widget(&resp)
        } else {
            egui::Tooltip::for_enabled(&resp)
        };
        tooltip.show(|ui| {
            ui.label(RichText::new(label).gpui(t.xs()));
        });
    }
    resp
}

/// M3 list subheader (title small, primary): Information sections and Settings groups.
pub fn section(ui: &mut Ui, title: &str, t: Type, p: &Palette) {
    ui.add_space(8.);
    ui.label(
        egui::RichText::new(title)
            .gpui(t.font(0.875, Weight::Medium))
            .color(p.primary),
    );
}

/// Tailwind `shadow-md`.
pub fn shadow_md() -> Shadow {
    Shadow {
        offset: [0, 4],
        blur: 8,
        spread: 0,
        color: Color32::from_black_alpha(40),
    }
}

/// Tailwind `shadow-lg`.
pub fn shadow_lg() -> Shadow {
    Shadow {
        offset: [0, 10],
        blur: 20,
        spread: 0,
        color: Color32::from_black_alpha(50),
    }
}

fn container(p: &Palette) -> Frame {
    Frame::new()
        .corner_radius(CornerRadius::same(28))
        .fill(p.surface_container_high)
}

/// Dialog surface (jump palette, settings).
pub fn dialog(p: &Palette) -> Frame {
    container(p)
        .inner_margin(Margin::same(24))
        .shadow(shadow_lg())
}

/// Floating toolbar surface.
pub fn toolbar(p: &Palette) -> Frame {
    container(p)
        .inner_margin(Margin::same(8))
        .shadow(shadow_md())
}

/// Status pill (edge feedback, errors, toasts).
pub fn pill(p: &Palette) -> Frame {
    Frame::new()
        .corner_radius(CornerRadius::same(255))
        .fill(p.surface_container_high)
        .shadow(shadow_md())
        .inner_margin(Margin::symmetric(16, 8))
}

/// A small rounded label; `strong` uses the tonal container.
pub fn badge(ui: &mut Ui, text: &str, t: Type, p: &Palette, strong: bool) {
    let (bg, fg) = if strong {
        (p.secondary_container, p.on_secondary_container)
    } else {
        (p.surface_container_highest, p.on_surface_variant)
    };
    Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(255))
        .inner_margin(Margin::symmetric(8, 0))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).gpui(t.xs()).color(fg));
        });
}
