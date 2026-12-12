//! One frame of the viewer: the canvas (image mesh with rotation/flip, checkerboard), the
//! gallery grid, the toolbar, Information (panel, floating card or corner card), the jump
//! palette, status pills, toast and loading indicator. Layout and sizes follow the GPUI
//! frontend's `render_*` functions (Tailwind spacing: `p_2` = 8 px, `rounded_xl` = 12 px).

use super::{Viewer, Workspace, corner_uvs, past_dead_zone};
use crate::material::{self, Emphasis, Icon};
use crate::theme::GpuiText;
use crate::theme::{Palette, Type, Weight, blend, fade};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Frame, Id, Layout, Margin, Mesh, Order, Pos2, Rect,
    RichText, Sense, Stroke, TextureOptions, Ui, UiBuilder, Vec2, pos2, text::LayoutJob, vec2,
};
use rapidimg_core::config::{self, CanvasBg, InfoStyle, OverlayTrigger, ScrollAction, ToolbarShow};
use rapidimg_core::decode::Stage;
use rapidimg_core::ui::{
    CHECKER_CELL, GRID_INSET, LOADING_DELAY_MS, SORTS, base_name, grid, human_size, local_minutes,
};
use std::time::{Duration, Instant};

/// `text` with its middle replaced by `…` so it fits `max_w` on one line.
pub(super) fn middle_cut(ui: &Ui, text: &str, font: &egui::FontId, max_w: f32) -> String {
    let width = |s: &str| {
        ui.fonts_mut(|f| {
            f.layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE)
                .size()
                .x
        })
    };
    if width(text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let cut = |k: usize| {
        let head: String = chars[..k.div_ceil(2)].iter().collect();
        let tail: String = chars[chars.len() - k / 2..].iter().collect();
        format!("{head}…{tail}")
    };
    // Largest number of kept characters that fits.
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if width(&cut(mid)) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    cut(lo)
}

/// `text` with its middle replaced by `…` so it fills at most two lines of `width`.
/// shortcut: measured on one unwrapped line with a 10% allowance for word-wrap slack (as the
/// GPUI frontend); a name that still wraps to three lines loses its end to the clamp.
fn two_line_middle(ui: &Ui, text: &str, font: &egui::FontId, width: f32) -> String {
    middle_cut(ui, text, font, width * 1.8)
}

/// Two lines of text at `font`, height reserved so rows stay aligned; the end is cut if
/// wrapping still needs a third line.
fn two_lines(ui: &mut Ui, text: &str, t: Type, font: egui::FontId, color: Color32, width: f32) {
    let line = t.line(&font);
    let mut job = LayoutJob::single_section(
        text.to_string(),
        egui::TextFormat {
            font_id: font,
            color,
            line_height: Some(line),
            ..Default::default()
        },
    );
    job.wrap.max_width = width;
    job.wrap.max_rows = 2;
    job.wrap.break_anywhere = false;
    job.wrap.overflow_character = Some('…');
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let (rect, _) = ui.allocate_exact_size(vec2(width, line * 2.), Sense::hover());
    ui.painter().galley(rect.min, galley, color);
}

/// One line, truncated with `…` at the end.
pub(super) fn truncated(
    ui: &mut Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
) -> egui::Response {
    ui.add(
        egui::Label::new(RichText::new(text).gpui(font).color(color))
            .truncate()
            .selectable(false),
    )
}

pub(super) fn tile_size_popup_id() -> Id {
    Id::unique("gallery-card-size")
}

/// The pointer is over an overlay (any layer above the window background).
pub(super) fn pointer_over_area(ctx: &egui::Context, pos: Pos2) -> bool {
    ctx.layer_id_at(pos)
        .is_some_and(|l| l.order != Order::Background)
}

fn pill_text(ui: &mut Ui, text: &str, t: Type, color: Color32) {
    ui.label(RichText::new(text).gpui(t.sm()).color(color));
}

impl Viewer {
    /// Draw one frame. `ui` is the root (window-sized) ui.
    pub fn frame(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.drain();
        if let Some(focus) = &mut self.controls {
            focus.buttons.clear();
        }
        let now = Instant::now();
        let mut next = self.tick(now);

        let screen = ctx.content_rect();
        let ppp = ctx.pixels_per_point();
        if (ppp - self.ppp).abs() > f32::EPSILON {
            self.icons.clear();
        }
        self.ppp = ppp;
        self.viewport = screen.size();
        let (fullscreen, monitor) = ctx.input(|i| {
            let v = i.viewport();
            (v.fullscreen.unwrap_or(false), v.monitor_size)
        });
        self.fullscreen = fullscreen;
        let logical = monitor
            .filter(|m| m.x > 0. && m.y > 0.)
            .unwrap_or(self.viewport);
        let (w, h) = (
            (logical.x * ppp).round() as u32,
            (logical.y * ppp).round() as u32,
        );
        if w > 0 && h > 0 {
            self.screen = Some((w, h));
        }

        if self.title.is_empty() {
            log::debug!(
                "startup: first frame at {} ms",
                rapidimg_core::since_start()
            );
        }
        // The previous frame presented the first image (or its error): open prefetch now,
        // as GPUI's `on_next_frame` does.
        if self.prefetch_armed && !self.prefetch_open {
            log::debug!(
                "startup: prefetch opened at {} ms",
                rapidimg_core::since_start()
            );
            self.prefetch_open = true;
            self.prefetch();
        }
        if self.shown.is_some() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                log::debug!(
                    "startup: image rendered at {} ms",
                    rapidimg_core::since_start()
                )
            });
        }
        if !self.prefetch_armed && (self.shown.is_some() || self.error.is_some()) {
            self.prefetch_armed = true;
            ctx.request_repaint();
        }
        self.ensure_resolution();

        let title = self.entries.get(self.index).map_or_else(
            || format!("{}rapidimg", crate::title_prefix()),
            |e| format!("{}{} — rapidimg", crate::title_prefix(), e.name),
        );
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        let p = self.pal;
        let t = self.type_scale();
        let workspace = self.workspace();
        let pure_black = self.fullscreen || self.cfg.theme.canvas_background == CanvasBg::PureBlack;
        let bg = if pure_black && !self.gallery {
            Color32::BLACK
        } else {
            p.surface
        };
        ui.painter().rect_filled(screen, 0., bg);

        let content = workspace.rect();
        let mut body = ui.new_child(
            UiBuilder::new()
                .max_rect(content)
                .layout(Layout::top_down(Align::Min)),
        );
        body.set_clip_rect(content);
        if self.gallery {
            self.render_gallery(&mut body, &p, t, content);
        } else {
            self.render_canvas(&mut body, &p, &workspace);
        }

        // Canvas loading indicator after `LOADING_DELAY_MS`.
        let waiting = (!self.gallery && self.error.is_none() && !self.entries.is_empty())
            .then(|| self.key(self.index))
            .filter(|k| self.shown.as_ref().is_none_or(|s| &s.key.0 != k));
        match waiting {
            Some(k) if self.wait.as_ref().is_none_or(|w| w.0 != k) => {
                let show = now + Duration::from_millis(LOADING_DELAY_MS);
                self.wait = Some((k, Some(show)));
                next = Some(next.map_or(show, |n| n.min(show)));
            }
            Some(_) => {}
            None => self.wait = None,
        }
        let spinner = self.wait.as_ref().is_some_and(|w| w.1.is_none());
        let message = self.error.clone().or_else(|| {
            (self.loading_source && self.entries.is_empty()).then(|| "Loading…".into())
        });
        if let Some(m) = message {
            let error = self.error.is_some();
            egui::Area::new(Id::unique("canvas-status"))
                .order(Order::Middle)
                .fixed_pos(content.center())
                .pivot(Align2::CENTER_CENTER)
                .interactable(false)
                .show(&ctx, |ui| {
                    let (fill, fg) = if error {
                        (p.error_container, p.on_error_container)
                    } else {
                        (p.surface_container_high, p.on_surface)
                    };
                    material::pill(&p).fill(fill).show(ui, |ui| {
                        ui.set_max_width(content.width() - 32.);
                        pill_text(ui, &m, t, fg);
                    });
                });
        }
        if spinner {
            egui::Area::new(Id::unique("canvas-loading"))
                .order(Order::Middle)
                .fixed_pos(content.center())
                .pivot(Align2::CENTER_CENTER)
                .interactable(false)
                .show(&ctx, |ui| {
                    if self.reduced_motion {
                        material::pill(&p)
                            .show(ui, |ui| pill_text(ui, "Loading…", t, p.on_surface));
                    } else {
                        // M3 contained loading indicator: readable over any photo.
                        Frame::new()
                            .fill(p.surface_container_high)
                            .corner_radius(CornerRadius::same(28))
                            .shadow(material::shadow_md())
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.add(egui::Spinner::new().size(36.).color(p.primary))
                                    .on_hover_text("Loading image");
                            });
                    }
                });
        }
        self.render_toolbar(&ctx, &p, t, &workspace);
        if let Some((text, _)) = &self.edge {
            let text = text.clone();
            egui::Area::new(Id::unique("edge-feedback"))
                .order(Order::Middle)
                .fixed_pos(pos2(content.center().x, content.top() + 16.))
                .pivot(Align2::CENTER_TOP)
                .interactable(false)
                .show(&ctx, |ui| {
                    material::pill(&p).show(ui, |ui| pill_text(ui, &text, t, p.on_surface));
                });
        }
        if let Some((text, undo)) = self
            .toast
            .as_ref()
            .map(|t| (t.text.clone(), t.undo.is_some()))
        {
            let bottom = if !self.gallery && self.toolbar_visible() {
                136.
            } else {
                24.
            };
            egui::Area::new(Id::unique("viewer-toast"))
                .order(Order::Middle)
                .fixed_pos(pos2(content.center().x, content.bottom() - bottom))
                .pivot(Align2::CENTER_BOTTOM)
                .show(&ctx, |ui| {
                    material::pill(&p).fill(p.on_surface).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.;
                            pill_text(ui, &text, t, p.surface);
                            if undo {
                                // The snackbar's own ink: the palette has no inverse primary.
                                let mut inverse = p;
                                inverse.on_surface_variant = p.surface;
                                let b = material::button_sized(
                                    ui,
                                    "Undo",
                                    t,
                                    &inverse,
                                    Emphasis::Outlined,
                                    32.,
                                    12.,
                                    None,
                                );
                                if b.clicked() {
                                    self.undo_trash();
                                }
                            }
                        });
                    });
                });
        }
        if self.info_visible() {
            self.render_info(&ctx, &p, t, &workspace);
        }
        if let Some(focus) = &mut self.controls {
            if focus.buttons.is_empty() {
                self.leave_controls();
            } else if focus.index >= focus.buttons.len() {
                focus.index = focus.buttons.len() - 1;
                ctx.request_repaint();
            }
        }
        self.render_settings(&ctx, &p, t);
        self.render_palette(&ctx, &p, t);
        self.pointer(&ctx, &workspace);
        if let Some(next) = self.tick(Instant::now()).into_iter().chain(next).min() {
            ctx.request_repaint_after(next.saturating_duration_since(Instant::now()));
        }
    }

    /// Pointer input on the window (GPUI's root listeners): canvas drag, double click,
    /// wheel zoom / navigation, middle click, and pointer movement for the auto-hiding
    /// toolbar and Information.
    fn pointer(&mut self, ctx: &egui::Context, ws: &Workspace) {
        let count = ctx.input(|i| i.events.len());
        let modal = self.palette.is_some() || self.settings.is_some();
        for index in 0..count {
            // Read only pointer events, and release the input lock before running any action.
            let event = ctx.input(|i| match &i.events[index] {
                e @ (egui::Event::PointerMoved(_)
                | egui::Event::PointerButton { .. }
                | egui::Event::PointerGone
                | egui::Event::MouseWheel { .. }) => Some(e.clone()),
                _ => None,
            });
            match event {
                Some(egui::Event::PointerMoved(pos)) => {
                    self.pointer_pos = Some(pos);
                    if let Some((start, pos0)) = self.info_drag {
                        self.info_pos = Some(pos0 + (pos - start));
                        ctx.request_repaint();
                        continue;
                    }
                    if let Some((start, pan0)) = self.drag {
                        self.pan = pan0 + (pos - start);
                        ctx.request_repaint();
                    }
                    if ws.contains_canvas_point(pos) && !modal {
                        if self.cfg.overlay.trigger == OverlayTrigger::Mouse {
                            self.poke_info();
                        }
                        if self.cfg.toolbar.show == ToolbarShow::Mouse
                            && !self.gallery
                            && (self.timers.toolbar_mouse.is_some()
                                || past_dead_zone(&mut self.toolbar_anchor, pos))
                        {
                            self.poke_toolbar();
                        }
                    }
                }
                Some(egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                }) => {
                    self.pointer_pos = Some(pos);
                    if button == egui::PointerButton::Primary && !pressed {
                        if let Some((start, pan0)) = self.drag.take() {
                            self.pan = pan0 + (pos - start);
                            ctx.request_repaint();
                        }
                        if let Some((start, pos0)) = self.info_drag.take() {
                            self.info_pos = Some(pos0 + (pos - start));
                            ctx.request_repaint();
                        }
                    } else if button == egui::PointerButton::Middle
                        && pressed
                        && !modal
                        && ws.contains_canvas_point(pos)
                        && !pointer_over_area(ctx, pos)
                    {
                        self.set_gallery(!self.gallery);
                        ctx.request_repaint();
                    }
                }
                Some(egui::Event::PointerGone) => self.pointer_pos = None,
                Some(egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                }) => {
                    let Some(pos) = self
                        .pointer_pos
                        .filter(|&pos| ws.contains_canvas_point(pos))
                    else {
                        continue;
                    };
                    if self.gallery || modal || pointer_over_area(ctx, pos) {
                        continue;
                    }
                    // GPUI on Wayland scales notches and touchpad pixels by three.
                    let dy = match unit {
                        egui::MouseWheelUnit::Point => delta.y * 3.,
                        egui::MouseWheelUnit::Line => delta.y * 60.,
                        egui::MouseWheelUnit::Page => delta.y * self.viewport.y,
                    };
                    if modifiers.ctrl || self.cfg.navigation.scroll_action == ScrollAction::Zoom {
                        self.zoom_at(1.0015f32.powf(dy), Some(ws.local(pos)));
                        ctx.request_repaint();
                    } else {
                        self.scroll_accum += dy;
                        if self.scroll_accum.abs() >= 40. {
                            let d = if self.scroll_accum > 0. { -1 } else { 1 };
                            self.scroll_accum = 0.;
                            self.step(d);
                            ctx.request_repaint();
                        }
                    }
                }
                _ => {}
            }
        }
        if !ctx.input(|i| i.pointer.primary_down()) {
            self.drag = None;
            self.info_drag = None;
        }
    }

    fn checker_texture(
        &mut self,
        ctx: &egui::Context,
        c1: Color32,
        c2: Color32,
    ) -> egui::TextureId {
        if !matches!(&self.checker, Some((a, b, _)) if *a == c1 && *b == c2) {
            // Two cells each way, repeated: the first cell is `c1`.
            let img = egui::ColorImage::new([2, 2], vec![c1, c2, c2, c1]);
            let opts = TextureOptions {
                wrap_mode: egui::TextureWrapMode::Repeat,
                ..TextureOptions::NEAREST
            };
            self.checker = Some((c1, c2, ctx.load_texture("checker", img, opts)));
        }
        self.checker
            .as_ref()
            .map_or(egui::TextureId::default(), |c| c.2.id())
    }

    fn render_canvas(&mut self, ui: &mut Ui, p: &Palette, ws: &Workspace) {
        let rect = ws.rect();
        let resp = ui.interact(rect, Id::unique("canvas"), Sense::click_and_drag());
        let modal = self.palette.is_some() || self.settings.is_some();
        if !modal {
            if resp.double_clicked() {
                self.toggle_actual();
            } else if resp.drag_started_by(egui::PointerButton::Primary)
                && let Some(pos) = ui.ctx().input(|i| i.pointer.press_origin())
            {
                // From the press, as GPUI's mouse-down: egui reports the drag only after the
                // pointer passes its threshold, which would drop that first stretch of motion.
                self.drag = Some((pos, self.pan));
            }
        }
        let (Some(s), Some(view)) = (&self.shown, self.view_size()) else {
            return;
        };
        let frame = self.frame.min(s.base.frames.len().saturating_sub(1));
        let tex = s.base.frames[frame].0.id();
        let zoom = self.effective_zoom();
        let isz = view * zoom / self.ppp;
        let ib = Rect::from_center_size(rect.center() + self.pan, isz);
        let painter = ui.painter_at(rect);
        if self.cfg.theme.canvas_background == CanvasBg::Checkerboard {
            let vis = ib.intersect(rect);
            if vis.is_positive() {
                let id = self.checker_texture(ui.ctx(), p.surface_container, p.hover);
                let uv = Rect::from_min_size(Pos2::ZERO, vis.size() / (2. * CHECKER_CELL));
                painter.image(id, vis, uv, Color32::WHITE);
            }
        }
        let uvs = corner_uvs(self.rot, self.flip_h, self.flip_v);
        let mut mesh = Mesh::with_texture(tex);
        let corners = [
            ib.left_top(),
            ib.right_top(),
            ib.right_bottom(),
            ib.left_bottom(),
        ];
        for (pos, uv) in corners.into_iter().zip(uvs) {
            mesh.vertices.push(egui::epaint::Vertex {
                pos,
                uv,
                color: Color32::WHITE,
            });
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        painter.add(egui::Shape::mesh(mesh));
    }

    fn render_gallery(&mut self, ui: &mut Ui, p: &Palette, t: Type, content: Rect) {
        let saved = config::tile_size(self.cfg.view.gallery_tile_size);
        let tile = self.tile_drag.unwrap_or(saved);
        let bottom = self.gallery_header(ui, p, t, tile, saved, content.width());
        if !self.gallery {
            return;
        }
        let below = Rect::from_min_max(pos2(content.left(), bottom), content.max);
        let tree_w = self.tree_width(content.width());
        if tree_w == 0. {
            self.tree.focused = false;
        }
        if tree_w > 0. {
            let r = Rect::from_min_size(below.min, vec2(tree_w, below.height()));
            let mut tui = ui.new_child(UiBuilder::new().max_rect(r));
            tui.set_clip_rect(r);
            self.render_tree(&mut tui, p, t, r);
        }
        let grid_rect = Rect::from_min_max(pos2(below.left() + tree_w, below.top()), below.max);
        let (cols, gap) = grid(grid_rect.width(), tile);
        if self.gallery_cols != cols {
            self.gallery_cols = cols;
            self.gallery_scroll_to = Some(self.index / cols);
        }
        let rows = self.entries.len().div_ceil(cols);
        // Grow tile height when desktop font scale exceeds 16 px rem so labels never crush thumbnails.
        let rem = t.rem;
        let extra_label = (rem - 16.).max(0.) * (0.75 * 1.618 * 2.);
        let tile_h = tile + extra_label;
        if (self.gallery_labels.0 - tile).abs() > 0.5 || (self.gallery_labels.1 - rem).abs() > 0.1 {
            self.gallery_labels = (tile, rem, Default::default());
        }
        let row_h = tile_h + GRID_INSET;
        let mut gui = ui.new_child(UiBuilder::new().max_rect(grid_rect));
        gui.set_clip_rect(grid_rect);
        gui.spacing_mut().item_spacing.y = 0.;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("gallery")
            .auto_shrink([false, false]);
        if let Some(row) = self.gallery_scroll_to.take() {
            let off = row as f32 * row_h - (grid_rect.height() - row_h) / 2.;
            area = area.vertical_scroll_offset(off.max(0.));
        }
        let p = *p;
        let label_font = t.xs();
        let click = area.show_rows(&mut gui, row_h, rows, |ui, range| {
            self.gallery_visible = range.start * cols..range.end * cols;
            let mut click = None;
            for row in range {
                let (row_rect, _) =
                    ui.allocate_exact_size(vec2(grid_rect.width(), row_h), Sense::hover());
                for (c, i) in (row * cols..((row + 1) * cols).min(self.entries.len())).enumerate() {
                    let x = row_rect.left() + GRID_INSET + c as f32 * (tile + gap);
                    // Centred in the row, as GPUI's `h_flex` rows placed the cards.
                    let y = row_rect.top() + GRID_INSET / 2.;
                    let cell = Rect::from_min_size(pos2(x, y), vec2(tile, tile_h));
                    if let Some(open) = self.gallery_cell(ui, &p, t, &label_font, i, cell) {
                        click = Some((i, open));
                    }
                }
            }
            self.start_thumbs();
            click
        });
        if let Some((index, open)) = click.inner {
            self.tree.focused = false;
            self.set_index(index);
            // The clicked card is already visible. Keep it under the pointer for a double-click.
            self.gallery_scroll_to = None;
            if open {
                self.set_gallery(false);
            }
        }
    }

    fn gallery_header(
        &mut self,
        ui: &mut Ui,
        p: &Palette,
        t: Type,
        tile: f32,
        saved: f32,
        width: f32,
    ) -> f32 {
        const INSET: i8 = 16;
        const GAP: f32 = 4.;
        let button = material::ICON_BUTTON_SIZE;
        let tools_w = 6. * button.x + 5. * GAP;
        let inner_w = width - 2. * f32::from(INSET);
        let title_font = t.font(1.125, Weight::Medium);
        let count_font = t.xs();
        let title_h = t.line(&title_font) + t.line(&count_font);
        let wrap = inner_w - tools_w - 2. * GAP < 6. * t.rem;
        let height = if wrap {
            title_h + GAP + button.y
        } else {
            title_h.max(button.y)
        };
        Frame::new()
            .fill(p.surface_container)
            .inner_margin(Margin::symmetric(INSET, 8))
            .show(ui, |ui| {
                let (bar, _) = ui.allocate_exact_size(vec2(inner_w, height), Sense::hover());
                let tools = Rect::from_min_size(
                    pos2(
                        bar.right() - tools_w,
                        if wrap {
                            bar.bottom() - button.y
                        } else {
                            bar.center().y - button.y / 2.
                        },
                    ),
                    vec2(tools_w, button.y),
                );
                let title = Rect::from_min_size(
                    pos2(
                        bar.left(),
                        if wrap {
                            bar.top()
                        } else {
                            bar.center().y - title_h / 2.
                        },
                    ),
                    vec2(
                        if wrap {
                            inner_w
                        } else {
                            tools.left() - bar.left() - 2. * GAP
                        },
                        title_h,
                    ),
                );
                let mut title_ui = ui.new_child(
                    UiBuilder::new()
                        .max_rect(title)
                        .layout(Layout::top_down(Align::Min)),
                );
                title_ui.spacing_mut().item_spacing.y = 0.;
                let source = self.source.source_label();
                let label = middle_cut(&title_ui, &source, &title_font, title.width());
                let heading = truncated(&mut title_ui, &label, title_font, p.on_surface);
                heading
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, &source));
                if label != source {
                    heading.on_hover_text(source);
                }
                let count = self.entries.len();
                let caption = if count == 1 {
                    "1 image".into()
                } else {
                    format!("{count} images")
                };
                truncated(&mut title_ui, &caption, count_font, p.on_surface_variant);

                let mut actions = ui.new_child(
                    UiBuilder::new()
                        .max_rect(tools)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                actions.spacing_mut().item_spacing.x = GAP;
                let enabled = super::tree::folders_fit(width);
                let (label, icon) = if !enabled {
                    ("Widen the gallery to show folders", Icon::PanelLeftOpen)
                } else if self.tree.open {
                    ("Hide folders", Icon::PanelLeftClose)
                } else {
                    ("Show folders", Icon::PanelLeftOpen)
                };
                let response = material::icon_button_sized(
                    &mut actions,
                    &mut self.icons,
                    icon,
                    label,
                    p,
                    enabled && self.tree.open,
                    button,
                    enabled,
                );
                if enabled {
                    self.control(&response);
                    if response.clicked() {
                        self.tree.open = !self.tree.open;
                    }
                }
                self.tile_size_popover(&mut actions, p, t, tile, saved);
                self.viewer_tools(&mut actions, p);
            })
            .response
            .rect
            .bottom()
    }

    fn gallery_cell(
        &mut self,
        ui: &mut Ui,
        p: &Palette,
        t: Type,
        font: &egui::FontId,
        i: usize,
        cell: Rect,
    ) -> Option<bool> {
        self.request_thumb(i);
        let unavailable = self.thumbs_failed.contains(&i);
        let selected = i == self.index;
        let resp = ui
            .interact(cell, Id::unique(("cell", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let hovered = resp.hovered();
        let (bg, fg) = match (selected, hovered) {
            (true, _) => (p.secondary_container, p.on_secondary_container),
            (false, true) => (p.hover, p.on_hover),
            (false, false) => (p.surface_container_low, p.on_surface_variant),
        };
        let painter = ui.painter();
        painter.rect_filled(cell, 12., bg);
        if selected {
            painter.rect_stroke(
                cell,
                12.,
                Stroke::new(2., p.primary),
                egui::StrokeKind::Inside,
            );
        }
        // Mid-tone cells under every thumbnail (opaque ones cover them), so dark and light
        // content of transparent images both stay visible on the tile.
        let base = p.surface_container_low;
        let checker = self.checker_texture(
            ui.ctx(),
            blend(base, fade(p.on_surface, 0.25)),
            blend(base, fade(p.on_surface, 0.4)),
        );
        let label = base_name(&self.entries[i].name);
        let line = t.line(font);
        let inner = cell.shrink(8.);
        let label_h = line * 2.;
        let img_rect = Rect::from_min_max(
            inner.min,
            pos2(inner.right(), inner.bottom() - label_h - 4.),
        );
        match self.thumbs.get(&i) {
            Some(th) => {
                let [w, h] = th.0.resolution();
                let (w, h) = (w as f32, h as f32);
                let s = (img_rect.width() / w).min(img_rect.height() / h);
                let r = Rect::from_center_size(img_rect.center(), vec2(w * s, h * s));
                let tex = th.0.id();
                let uv = Rect::from_min_size(Pos2::ZERO, r.size() / CHECKER_CELL);
                ui.painter().image(checker, r, uv, Color32::WHITE);
                ui.painter().image(
                    tex,
                    r,
                    Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                    Color32::WHITE,
                );
            }
            None if unavailable => {
                self.icons
                    .paint(ui, Icon::Info, img_rect, 20., p.on_surface_variant);
            }
            None => {
                ui.painter()
                    .rect_filled(img_rect, 8., p.surface_container_highest);
            }
        }
        // Cached per visible entry so scrolling doesn't re-measure labels every frame.
        let display = self
            .gallery_labels
            .2
            .entry(i)
            .or_insert_with(|| two_line_middle(ui, label, font, cell.width() - 20.));
        let label_rect = Rect::from_min_size(
            pos2(inner.left(), inner.bottom() - label_h),
            vec2(inner.width(), label_h),
        );
        let mut lui = ui.new_child(UiBuilder::new().max_rect(label_rect));
        two_lines(&mut lui, display, t, font.clone(), fg, inner.width());
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::GridCell, true, selected, label)
        });
        let click = resp.clicked().then(|| resp.double_clicked());
        if unavailable {
            ui.ctx().accesskit_node_builder(resp.id, |node| {
                node.set_description("Thumbnail unavailable")
            });
            resp.on_hover_text("Thumbnail unavailable");
        }
        click
    }

    /// Top-bar icon button opening a card-size slider.
    fn tile_size_popover(&mut self, ui: &mut Ui, p: &Palette, t: Type, tile: f32, saved: f32) {
        let resp =
            material::icon_button(ui, &mut self.icons, Icon::LayoutGrid, "Card size", p, false);
        self.control(&resp);
        let entering = self.tile_size_trigger.is_none();
        let p = *p;
        egui::Popup::from_toggle_button_response(&resp)
            .id(tile_size_popup_id())
            .align(egui::RectAlign::BOTTOM_END)
            .frame(
                Frame::new()
                    .fill(p.surface_container)
                    .stroke(Stroke::new(1., p.outline_variant))
                    .corner_radius(CornerRadius::same(12))
                    .shadow(material::shadow_md())
                    .inner_margin(Margin::same(12)),
            )
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(240.);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Card size").gpui(t.sm()).color(p.on_surface));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{tile:.0} px"))
                                .gpui(t.sm())
                                .color(p.on_surface_variant),
                        );
                    });
                });
                let mut v = self.tile_drag.unwrap_or(saved);
                ui.style_mut().spacing.slider_width = 240.;
                let r = ui.add(
                    egui::Slider::new(
                        &mut v,
                        *config::TILE_SIZES.start() as f32..=*config::TILE_SIZES.end() as f32,
                    )
                    .step_by(8.)
                    .show_value(false),
                );
                if entering && r.enabled() {
                    r.request_focus();
                    self.tile_size_trigger = Some(resp.id);
                }
                let r = r.on_hover_text("Card size");
                if r.changed() {
                    self.tile_drag = Some(v);
                }
                // Saved on release (drag) or at once (keyboard), as the GPUI slider.
                if r.drag_stopped() || (r.changed() && !r.dragged()) {
                    let size = v.round() as u32;
                    self.tile_drag = None;
                    let edit = (
                        vec!["view".to_string(), "gallery_tile_size".to_string()],
                        config::item(&size),
                    );
                    self.save(vec![edit], |c| c.view.gallery_tile_size = size);
                }
            });
        if !egui::Popup::is_id_open(ui.ctx(), tile_size_popup_id())
            && self.tile_size_trigger.take().is_some()
        {
            self.tile_drag = None;
        }
    }

    /// Gallery/canvas, jump, Information and Settings, in visual and keyboard order.
    fn viewer_tools(&mut self, ui: &mut Ui, p: &Palette) {
        let (label, icon) = if self.gallery {
            ("Canvas", Icon::Frame)
        } else {
            ("Gallery", Icon::GalleryVerticalEnd)
        };
        if self.control_button(ui, p, icon, label) {
            self.run("toggle_gallery");
        }
        if self.control_button(ui, p, Icon::Search, "Jump to file") {
            self.run("palette");
        }
        let has_entry = self.entries.get(self.index).is_some();
        let info_on = self.info_visible();
        let r = material::icon_button_sized(
            ui,
            &mut self.icons,
            Icon::Info,
            "Information",
            p,
            info_on,
            material::ICON_BUTTON_SIZE,
            has_entry,
        );
        if has_entry {
            self.control(&r);
            if r.clicked() {
                self.pin_info();
            }
        }
        if self.control_button(ui, p, Icon::Settings, "Settings") {
            self.run("settings");
        }
    }

    fn control_button(&mut self, ui: &mut Ui, p: &Palette, icon: Icon, label: &str) -> bool {
        let response = material::icon_button(ui, &mut self.icons, icon, label, p, false);
        self.control(&response);
        response.clicked()
    }

    fn control(&mut self, response: &egui::Response) {
        let Some(focus) = &mut self.controls else {
            return;
        };
        if focus.buttons.len() == focus.index
            && !egui::Popup::is_id_open(&self.ctx, tile_size_popup_id())
            && !response.has_focus()
        {
            response.request_focus();
            self.ctx.request_repaint();
        }
        focus.buttons.push(response.id);
    }

    fn render_toolbar(&mut self, ctx: &egui::Context, p: &Palette, t: Type, ws: &Workspace) {
        if self.gallery || !self.toolbar_visible() {
            self.pill_hover = false;
            return;
        }
        let Some(e) = self.entries.get(self.index) else {
            return;
        };
        let name = base_name(&e.name).to_string();
        let zoom = (self.effective_zoom() * self.shown_scale() * 100.).round();
        let content = ws.rect();
        let width = (content.width() - 16.).min(440.);
        let stage = self.shown.as_ref().map(|s| s.base.stage);
        let loading = self.error.is_none()
            && self
                .shown
                .as_ref()
                .is_none_or(|s| s.key.0 != self.key(self.index));
        let archive = self.source.is_archive().then(|| self.source.source_label());
        let counter = format!("{} / {}", self.index + 1, self.entries.len());
        let (p, fill) = p.photo_overlay(config::alpha(self.cfg.toolbar.opacity));
        let resp = egui::Area::new(Id::unique("toolbar"))
            .order(Order::Middle)
            .fixed_pos(pos2(content.center().x, content.bottom() - 16.))
            .pivot(Align2::CENTER_BOTTOM)
            .show(ctx, |ui| {
                material::toolbar(&p).fill(fill).show(ui, |ui| {
                    ui.set_width(width - 16.);
                    ui.spacing_mut().item_spacing = vec2(8., 4.);
                    // Status line.
                    ui.horizontal(|ui| {
                        let font = t.xs();
                        let zoom = format!("{zoom}%");
                        let raw = match stage {
                            Some(Stage::RawPreview) => Some(("RAW (Preview)", false)),
                            Some(Stage::RawFull) => Some(("RAW", true)),
                            _ => None,
                        };
                        let measure = |text: &str| {
                            ui.fonts_mut(|f| {
                                f.layout_no_wrap(text.into(), font.clone(), Color32::PLACEHOLDER)
                                    .size()
                                    .x
                            })
                        };
                        let right_w = measure(&counter).max(measure(&zoom)) + 8.;
                        let raw_w = raw.map_or(0., |(text, _)| measure(text) + 24.);
                        let loading_w = if loading {
                            measure("Loading…") + 8.
                        } else {
                            0.
                        };
                        let text_w = (ui.available_width() - right_w - raw_w - loading_w).max(0.);
                        let archive_w = if archive.is_some() {
                            (text_w * 0.4).min(108.)
                        } else {
                            0.
                        };
                        let name_w =
                            (text_w - archive_w - if archive.is_some() { 8. } else { 0. }).max(0.);
                        let cut = two_line_middle(ui, &name, &font, name_w);
                        two_lines(ui, &cut, t, font.clone(), p.on_surface, name_w);
                        if let Some(label) = &archive {
                            let cut = two_line_middle(ui, label, &font, archive_w);
                            two_lines(ui, &cut, t, font.clone(), p.on_surface_variant, archive_w);
                        }
                        if let Some((text, strong)) = raw {
                            material::badge(ui, text, t, &p, strong);
                        }
                        if loading {
                            ui.label(
                                RichText::new("Loading…")
                                    .gpui(font.clone())
                                    .color(p.primary),
                            );
                        }
                        ui.with_layout(Layout::top_down(Align::Max), |ui| {
                            ui.spacing_mut().item_spacing.y = 0.;
                            let c = p.on_surface_variant;
                            ui.label(RichText::new(&counter).gpui(font.clone()).color(c));
                            ui.label(RichText::new(zoom).gpui(font.clone()).color(c));
                        });
                    });
                    self.toolbar_actions(ui, &p);
                });
            });
        let hovered = resp.response.contains_pointer();
        if hovered != self.pill_hover {
            self.pill_hover = hovered;
            // Leaving it starts the idle countdown afresh.
            if !hovered && self.cfg.toolbar.show == ToolbarShow::Mouse {
                self.poke_toolbar();
            }
        }
    }

    fn toolbar_actions(&mut self, ui: &mut Ui, p: &Palette) {
        // Center intact groups; only wrap at the split between zoom and viewer controls.
        // Groups: zoom | gallery, jump, Information, Settings | toolbar mode, split by dividers.
        let zoom_width = 3. * 36. + 2. * 4.;
        let viewer_width = 5. * 36. + 5. * 4. + DIVIDER_W;
        let width = zoom_width + 2. * 4. + DIVIDER_W + viewer_width;
        let together = ui.available_width() >= width;
        let layout = Layout::left_to_right(Align::Center);
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            let zoom = |ui: &mut Ui, viewer: &mut Self| {
                for (icon, label, action) in [
                    (Icon::Minus, "Zoom out", "zoom_out"),
                    (Icon::Maximize, "Fit to window", "fit"),
                    (Icon::Plus, "Zoom in", "zoom_in"),
                ] {
                    if viewer.control_button(ui, p, icon, label) {
                        viewer.run(action);
                    }
                }
            };
            let tools = |ui: &mut Ui, viewer: &mut Self| {
                viewer.viewer_tools(ui, p);
                toolbar_divider(ui, p);
                let (label, icon) = match viewer.cfg.toolbar.show {
                    ToolbarShow::Mouse => ("Toolbar: show on mouse movement", Icon::Mouse),
                    ToolbarShow::Always => ("Toolbar: always shown", Icon::Pin),
                    ToolbarShow::Key => ("Toolbar: hidden, toggle with key", Icon::EyeOff),
                };
                if viewer.control_button(ui, p, icon, label) {
                    viewer.cycle_toolbar_show();
                }
            };
            if together {
                ui.allocate_ui_with_layout(vec2(width, 40.), layout, |ui| {
                    zoom(ui, self);
                    toolbar_divider(ui, p);
                    tools(ui, self);
                });
            } else {
                ui.allocate_ui_with_layout(vec2(zoom_width, 40.), layout, |ui| zoom(ui, self));
                ui.allocate_ui_with_layout(vec2(viewer_width, 40.), layout, |ui| tools(ui, self));
            }
        });
    }

    /// The info overlay: file name, position in the folder, folder totals, then image and EXIF
    /// details for the image on screen (the gallery shows only the file and folder parts).
    fn render_info(&mut self, ctx: &egui::Context, p: &Palette, t: Type, ws: &Workspace) {
        if self.entries.get(self.index).is_none() {
            return;
        }
        let p = *p;
        let vp = self.viewport;
        let title_font = t.font(1.125, Weight::Medium);
        let header_h = (t.line(&title_font) + 8.).max(48.);
        if let Some(dock) = ws.dock {
            egui::Area::new(Id::unique("info-panel"))
                .order(Order::Middle)
                .fixed_pos(dock.min)
                .default_size(dock.size())
                .constrain(false)
                .show(ctx, |ui| {
                    ui.set_min_size(dock.size());
                    ui.set_max_size(dock.size());
                    ui.set_clip_rect(dock);
                    ui.painter().rect_filled(dock, 0., p.surface_container);
                    // M3 side/bottom sheet: one divider on the edge that faces the image.
                    let stroke = Stroke::new(1., p.outline_variant);
                    let edge = if dock.left() > 0. {
                        [dock.left_top(), dock.left_bottom()]
                    } else if dock.top() > 0. {
                        [dock.left_top(), dock.right_top()]
                    } else if ws.origin.x > 0. {
                        [dock.right_top(), dock.right_bottom()]
                    } else {
                        [dock.left_bottom(), dock.right_bottom()]
                    };
                    ui.painter().line_segment(edge, stroke);
                    ui.vertical(|ui| {
                        self.info_header(ui, &p, &title_font, vec2(dock.width(), header_h), None);
                        self.info_card(ui, &p, t, dock.width(), dock.bottom());
                    });
                });
        } else if self.cfg.overlay.style == InfoStyle::Floating {
            let w = 300f32.min(vp.x - 24.).max(160.);
            let pos = self.info_pos.unwrap_or(pos2(vp.x - w - 12., 12.));
            // Keep the header reachable after a window resize.
            let pos = pos2(
                pos.x.clamp(0., vp.x - w),
                pos.y.clamp(0., (vp.y - header_h - 12.).max(0.)),
            );
            let bottom = vp.y - 12.;
            let (p, fill) = p.photo_overlay(config::alpha(self.cfg.overlay.floating_opacity));
            egui::Area::new(Id::unique("info-floating"))
                .order(Order::Middle)
                .fixed_pos(pos)
                .default_width(w)
                .constrain(false)
                .show(ctx, |ui| {
                    Frame::new()
                        .fill(fill)
                        .corner_radius(CornerRadius::same(16))
                        .shadow(material::shadow_md())
                        .show(ui, |ui| {
                            ui.set_width(w);
                            ui.vertical(|ui| {
                                self.info_header(ui, &p, &title_font, vec2(w, header_h), Some(pos));
                                self.info_card(ui, &p, t, w, bottom);
                            });
                        });
                });
        } else {
            let c = ws.content;
            let w = (c.x * 0.64).min(256.);
            egui::Area::new(Id::unique("info-card"))
                .order(Order::Middle)
                .fixed_pos(pos2(vp.x - 12., 12.))
                .pivot(Align2::RIGHT_TOP)
                .default_width(w)
                .show(ctx, |ui| {
                    Frame::new()
                        .fill(p.surface_container_high)
                        .corner_radius(CornerRadius::same(16))
                        .shadow(material::shadow_md())
                        .inner_margin(Margin {
                            top: 12,
                            ..Default::default()
                        })
                        .show(ui, |ui| {
                            ui.set_width(w);
                            self.info_card(ui, &p, t, w, 12. + c.y * 0.56);
                        });
                });
        }
    }

    /// "Information" header with the style toggle and close buttons; `drag_from` makes it
    /// the floating card's drag handle (card position at press).
    fn info_header(
        &mut self,
        ui: &mut Ui,
        p: &Palette,
        font: &egui::FontId,
        size: Vec2,
        drag_from: Option<Pos2>,
    ) {
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let right = rect.right() - 8.;
        let controls_left = right - (2. * 36. + 4.);
        let title_rect = Rect::from_min_max(
            pos2(rect.left() + 16., rect.top()),
            pos2(controls_left - 8., rect.bottom()),
        );
        let layout = Layout::left_to_right(Align::Center);
        let mut title = ui.new_child(UiBuilder::new().max_rect(title_rect).layout(layout));
        let heading = truncated(&mut title, "Information", font.clone(), p.on_surface);
        heading.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, "Information"));

        if let Some(pos) = drag_from {
            let handle = Rect::from_min_max(rect.min, pos2(controls_left - 4., rect.bottom()));
            let resp = ui.interact(handle, Id::unique("floating-info-handle"), Sense::drag());
            if resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
            if resp.drag_started_by(egui::PointerButton::Primary)
                && let Some(at) = ui.input(|i| i.pointer.press_origin())
            {
                self.info_drag = Some((at, pos));
            }
        }
        let controls_rect =
            Rect::from_min_max(pos2(controls_left, rect.top()), pos2(right, rect.bottom()));
        let mut controls = ui.new_child(UiBuilder::new().max_rect(controls_rect).layout(layout));
        controls.spacing_mut().item_spacing.x = 4.;
        let (label, icon) = match self.cfg.overlay.style {
            InfoStyle::Panel => ("Float information", Icon::PictureInPicture2),
            InfoStyle::Floating => ("Dock information", Icon::PanelRight),
        };
        if self.control_button(&mut controls, p, icon, label) {
            self.toggle_info_style();
        }
        if self.control_button(&mut controls, p, Icon::Close, "Close information") {
            self.show_info = false;
            self.info_held = false;
            self.timers.info_mouse = None;
        }
    }

    fn info_card(&mut self, ui: &mut Ui, p: &Palette, t: Type, width: f32, bottom: f32) {
        let Some(e) = self.entries.get(self.index) else {
            return;
        };
        let n = self.entries.len();
        let order = SORTS
            .iter()
            .find(|s| s.0 == self.cfg.general.sort_by)
            .map_or("", |s| s.1);
        let mut rows: Vec<(Option<&str>, String, String)> = vec![
            (
                Some("Folder"),
                "Position".into(),
                format!(
                    "{} of {n} ({}%)",
                    self.index + 1,
                    (self.index + 1) * 100 / n.max(1)
                ),
            ),
            (None, "Images".into(), n.to_string()),
            (None, "Total size".into(), human_size(self.total_bytes)),
            (
                None,
                "Sorted by".into(),
                format!(
                    "{order} {}",
                    if self.cfg.general.sort_descending {
                        "↓"
                    } else {
                        "↑"
                    }
                ),
            ),
        ];
        if let Some(m) = e.modified {
            rows.push((None, "Modified".into(), local_minutes(m)));
        }
        let shown = self
            .shown
            .as_ref()
            .filter(|s| !self.gallery && s.key.0 == self.key(self.index));
        if let Some(s) = shown {
            let i = &s.base.info;
            rows.push((
                Some("Image"),
                "Resolution".into(),
                format!("{} × {}", i.width, i.height),
            ));
            rows.push((None, "Format".into(), i.format.to_string()));
            rows.push((None, "File size".into(), human_size(i.file_size)));
            rows.push((None, "Color space".into(), i.color_space.clone()));
            for (n, (k, v)) in i.exif.iter().enumerate() {
                rows.push(((n == 0).then_some("EXIF"), k.to_string(), v.clone()));
            }
        }
        let name = e.name.clone();
        let label = self.source.source_label();
        let mouse = self.cfg.overlay.trigger == OverlayTrigger::Mouse;
        // Give the scroll area its own rectangle: resizing the parent UI here would
        // reset its cursor and lay the metadata over the header.
        let top = ui.next_widget_position();
        let max_h = (bottom - top.y).max(0.);
        let mut details =
            ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(top, vec2(width, max_h))));
        let wheel = mouse && ui.input(|i| i.smooth_scroll_delta() != Vec2::ZERO);
        let out = egui::ScrollArea::vertical()
            .id_salt(("info-details", self.index))
            .max_height(max_h)
            .min_scrolled_height(max_h.min(64.))
            .auto_shrink([false, true])
            .show(&mut details, |ui| {
                Frame::new()
                    .inner_margin(Margin {
                        left: 16,
                        right: 16,
                        top: 0,
                        bottom: 16,
                    })
                    .show(ui, |ui| {
                        ui.set_width(width - 32.);
                        ui.spacing_mut().item_spacing.y = 4.;
                        let mut job = LayoutJob::single_section(
                            name,
                            egui::TextFormat {
                                font_id: t.font(0.875, Weight::Semibold),
                                color: p.on_surface,
                                line_height: Some(t.line(&t.font(0.875, Weight::Semibold))),
                                ..Default::default()
                            },
                        );
                        job.wrap.max_width = width - 32.;
                        job.wrap.max_rows = 2;
                        job.wrap.break_anywhere = true;
                        job.wrap.overflow_character = Some('…');
                        ui.label(job);
                        ui.label(
                            RichText::new(label)
                                .gpui(t.xs())
                                .color(p.on_surface_variant),
                        );
                        for (section, k, v) in rows {
                            if let Some(s) = section {
                                material::section(ui, s, t, p);
                            }
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 12.;
                                let kw = ui
                                    .label(
                                        RichText::new(&k).gpui(t.sm()).color(p.on_surface_variant),
                                    )
                                    .rect
                                    .width();
                                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                                    ui.set_max_width(width - 32. - kw - 12.);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&v).gpui(t.sm()).color(p.on_surface),
                                        )
                                        .wrap()
                                        .halign(Align::Max),
                                    );
                                });
                            });
                        }
                    });
            });
        ui.advance_cursor_after_rect(details.min_rect());
        // Scrolling the details keeps a mouse-triggered card up.
        if wheel
            && out
                .inner_rect
                .contains(ui.ctx().pointer_latest_pos().unwrap_or(Pos2::ZERO))
        {
            self.poke_info();
        }
    }
}

/// Width of [`toolbar_divider`], including its side space.
const DIVIDER_W: f32 = 9.;

/// A short vertical rule between toolbar groups.
fn toolbar_divider(ui: &mut Ui, p: &Palette) {
    let (r, _) = ui.allocate_exact_size(vec2(DIVIDER_W, 40.), Sense::hover());
    ui.painter().vline(
        r.center().x,
        r.center().y - 10.0..=r.center().y + 10.,
        Stroke::new(1., p.outline_variant),
    );
}
