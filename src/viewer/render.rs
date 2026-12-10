//! One frame of the viewer: the canvas (image mesh with rotation/flip, checkerboard), the
//! gallery grid, the toolbar, Information (panel, floating card or corner card), the jump
//! palette, status pills, toast and loading indicator. Layout and sizes follow the GPUI
//! frontend's `render_*` functions (Tailwind spacing: `p_2` = 8 px, `rounded_xl` = 12 px).

use super::{Viewer, Workspace, corner_uvs, past_dead_zone};
use crate::material::{self, Emphasis, Icon};
use crate::theme::GpuiText;
use crate::theme::{Palette, Type, Weight, fade};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Frame, Id, LayerId, Layout, Margin, Mesh, Order,
    Pos2, Rect, RichText, Sense, Stroke, TextureOptions, Ui, UiBuilder, Vec2, pos2,
    text::LayoutJob, vec2,
};
use rapidimg_core::config::{self, CanvasBg, InfoStyle, OverlayTrigger, ScrollAction, ToolbarShow};
use rapidimg_core::decode::Stage;
use rapidimg_core::ui::{
    CHECKER_CELL, GRID_INSET, LOADING_DELAY_MS, PALETTE_ROWS, SORTS, base_name, grid, human_size,
    utc_minutes,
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
fn truncated(ui: &mut Ui, text: &str, font: egui::FontId, color: Color32) -> egui::Response {
    ui.add(
        egui::Label::new(RichText::new(text).gpui(font).color(color))
            .truncate()
            .selectable(false),
    )
}

/// The pointer is over an overlay (any layer above the window background).
pub(super) fn pointer_over_area(ctx: &egui::Context) -> bool {
    ctx.pointer_latest_pos()
        .and_then(|p| ctx.layer_id_at(p))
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
                                let inverse = Palette {
                                    on_surface_variant: p.surface,
                                    ..p
                                };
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
        let (pos, moved, middle, wheel, primary_down) = ctx.input(|i| {
            let wheel: Vec<(f32, bool)> = i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } => {
                        // GPUI on Wayland scales both kinds by 3 (`SCROLL_LINES` per notch,
                        // `3.0 *` touchpad pixels), then `pixel_delta(px(20.))`: a line is 20 px.
                        let dy = match unit {
                            egui::MouseWheelUnit::Point => delta.y * 3.,
                            egui::MouseWheelUnit::Line => delta.y * 3. * 20.,
                            egui::MouseWheelUnit::Page => delta.y * self.viewport.y,
                        };
                        Some((dy, modifiers.ctrl))
                    }
                    _ => None,
                })
                .collect();
            (
                i.pointer.latest_pos(),
                // Any motion event, as GPUI's on_mouse_move: `pointer.delta()` is zero for the
                // first move after the pointer enters, which would arm the dead zone late.
                i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::PointerMoved(_))),
                i.pointer.button_pressed(egui::PointerButton::Middle),
                wheel,
                i.pointer.primary_down(),
            )
        });
        let over_overlay = pointer_over_area(ctx);
        let modal = self.palette.is_some() || self.settings.is_some();
        if middle && !over_overlay && !modal {
            let g = !self.gallery;
            self.set_gallery(g);
        }
        if let Some(pos) = pos
            && moved
        {
            if self.drag_info(pos, primary_down) {
                return;
            }
            if ws.contains_canvas_point(pos) && !modal {
                if self.cfg.overlay.trigger == OverlayTrigger::Mouse {
                    self.poke_info();
                }
                // A shown toolbar stays up on any movement; a hidden one needs the dead zone.
                if self.cfg.toolbar.show == ToolbarShow::Mouse
                    && !self.gallery
                    && (self.timers.toolbar_mouse.is_some()
                        || past_dead_zone(&mut self.toolbar_anchor, pos))
                {
                    self.poke_toolbar();
                }
            }
            if let Some((start, pan0)) = self.drag {
                if primary_down {
                    self.pan = pan0 + (pos - start);
                } else {
                    // The release happened outside the window.
                    self.drag = None;
                }
            }
        }
        if !primary_down {
            self.drag = None;
            self.info_drag = None;
        }
        if self.gallery || modal || over_overlay {
            return;
        }
        for (dy, ctrl) in wheel {
            if ctrl || self.cfg.navigation.scroll_action == ScrollAction::Zoom {
                let at = pos.map(|p| ws.local(p));
                self.zoom_at(1.0015f32.powf(dy), at);
            } else {
                self.scroll_accum += dy;
                if self.scroll_accum.abs() >= 40. {
                    let d = if self.scroll_accum > 0. { -1 } else { 1 };
                    self.scroll_accum = 0.;
                    self.step(d);
                }
            }
        }
    }

    /// Move the floating Information card while its header is dragged; true while dragging.
    fn drag_info(&mut self, pos: Pos2, primary_down: bool) -> bool {
        let Some((start, pos0)) = self.info_drag else {
            return false;
        };
        if !primary_down {
            // The release happened outside any listener (e.g. off the window).
            self.info_drag = None;
            return false;
        }
        self.info_pos = Some(pos0 + (pos - start));
        true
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
        // Top bar.
        let bar = Frame::new()
            .fill(p.surface_container)
            .inner_margin(Margin::symmetric(16, 8))
            .show(ui, |ui| {
                ui.set_width(content.width() - 32.);
                // Top-aligned: a centred row would start the zero-height title column halfway
                // down its minimum height. The tools still centre on the title block's height.
                ui.horizontal_top(|ui| {
                    let tools_w = 4. * 36. + 2. * 36. + 6. * 4.;
                    let title = ui.allocate_ui_with_layout(
                        vec2((ui.available_width() - tools_w).max(40.), 0.),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 0.;
                            let font = t.font(1.125, Weight::Medium);
                            let label = middle_cut(
                                ui,
                                &self.source.source_label(),
                                &font,
                                ui.available_width(),
                            );
                            ui.label(RichText::new(label).gpui(font).color(p.on_surface));
                            ui.label(
                                RichText::new(format!("{} images", self.entries.len()))
                                    .gpui(t.xs())
                                    .color(p.on_surface_variant),
                            );
                        },
                    );
                    // Bounded to the title's height: unbounded, Center would use the page's.
                    let h = title.response.rect.height().max(36.);
                    let size = vec2(ui.available_width(), h);
                    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.;
                        self.viewer_tools(ui, p, true);
                        self.tile_size_popover(ui, p, t, tile, saved);
                        let (label, icon) = if self.tree.open {
                            ("Hide folders", Icon::PanelLeftClose)
                        } else {
                            ("Show folders", Icon::PanelLeftOpen)
                        };
                        if material::icon_button(
                            ui,
                            &mut self.icons,
                            icon,
                            label,
                            p,
                            self.tree.open,
                        )
                        .clicked()
                        {
                            self.tree.open = !self.tree.open;
                        }
                    });
                });
            });
        let below = Rect::from_min_max(
            pos2(content.left(), bar.response.rect.bottom()),
            content.max,
        );
        let tree_w = self.tree_width(content.width());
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
        let mut area = egui::ScrollArea::vertical()
            .id_salt("gallery")
            .auto_shrink([false, false]);
        if let Some(row) = self.gallery_scroll_to.take() {
            let off = row as f32 * row_h - (grid_rect.height() - row_h) / 2.;
            area = area.vertical_scroll_offset(off.max(0.));
        }
        let p = *p;
        let label_font = t.xs();
        area.show_rows(&mut gui, row_h, rows, |ui, range| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            self.gallery_visible = range.start * cols..range.end * cols;
            for row in range {
                let (row_rect, _) =
                    ui.allocate_exact_size(vec2(grid_rect.width(), row_h), Sense::hover());
                for (c, i) in (row * cols..((row + 1) * cols).min(self.entries.len())).enumerate() {
                    let x = row_rect.left() + GRID_INSET + c as f32 * (tile + gap);
                    // Centred in the row, as GPUI's `h_flex` rows placed the cards.
                    let y = row_rect.top() + GRID_INSET / 2.;
                    let cell = Rect::from_min_size(pos2(x, y), vec2(tile, tile_h));
                    self.gallery_cell(ui, &p, t, &label_font, i, cell);
                }
            }
            self.start_thumbs();
        });
    }

    fn gallery_cell(
        &mut self,
        ui: &mut Ui,
        p: &Palette,
        t: Type,
        font: &egui::FontId,
        i: usize,
        cell: Rect,
    ) {
        self.request_thumb(i);
        let selected = i == self.index;
        let resp = ui.interact(cell, Id::unique(("cell", i)), Sense::click());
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
        let label = base_name(&self.entries[i].name).to_string();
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
                ui.painter().image(
                    th.0.id(),
                    r,
                    Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                    Color32::WHITE,
                );
            }
            None => {
                ui.painter()
                    .rect_filled(img_rect, 8., p.surface_container_highest);
            }
        }
        // Cached per visible entry so scrolling doesn't re-measure labels every frame.
        let display = match self.gallery_labels.2.get(&i) {
            Some(d) => d.clone(),
            None => {
                let d = two_line_middle(ui, &label, font, cell.width() - 20.);
                self.gallery_labels.2.insert(i, d.clone());
                d
            }
        };
        let label_rect = Rect::from_min_size(
            pos2(inner.left(), inner.bottom() - label_h),
            vec2(inner.width(), label_h),
        );
        let mut lui = ui.new_child(UiBuilder::new().max_rect(label_rect));
        two_lines(&mut lui, &display, t, font.clone(), fg, inner.width());
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::GridCell, true, selected, &label)
        });
        if resp.clicked() {
            self.set_index(i);
            if resp.double_clicked() {
                self.set_gallery(false);
            }
        }
    }

    /// Top-bar icon button opening a card-size slider.
    fn tile_size_popover(&mut self, ui: &mut Ui, p: &Palette, t: Type, tile: f32, saved: f32) {
        let resp =
            material::icon_button(ui, &mut self.icons, Icon::LayoutGrid, "Card size", p, false);
        let p = *p;
        egui::Popup::from_toggle_button_response(&resp)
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
    }

    /// Gallery/canvas, jump, Information and Settings buttons (right-to-left when `rtl`).
    fn viewer_tools(&mut self, ui: &mut Ui, p: &Palette, rtl: bool) {
        let has_entry = self.entries.get(self.index).is_some();
        let info_on = self.info_visible();
        let mut order = [0, 1, 2, 3];
        if rtl {
            order.reverse();
        }
        for b in order {
            match b {
                0 => {
                    let (label, icon) = if self.gallery {
                        ("Canvas", Icon::Frame)
                    } else {
                        ("Gallery", Icon::GalleryVerticalEnd)
                    };
                    if material::icon_button(ui, &mut self.icons, icon, label, p, false).clicked() {
                        self.run("toggle_gallery");
                    }
                }
                1 => {
                    let r = material::icon_button(
                        ui,
                        &mut self.icons,
                        Icon::Search,
                        "Jump to file",
                        p,
                        false,
                    );
                    if r.clicked() {
                        self.run("palette");
                    }
                }
                2 => {
                    let r = material::icon_button_sized(
                        ui,
                        &mut self.icons,
                        Icon::Info,
                        "Information",
                        p,
                        info_on,
                        vec2(36., 40.),
                        has_entry,
                    );
                    if r.clicked() {
                        self.pin_info();
                    }
                }
                _ => {
                    let r = material::icon_button(
                        ui,
                        &mut self.icons,
                        Icon::Settings,
                        "Settings",
                        p,
                        false,
                    );
                    if r.clicked() {
                        self.run("settings");
                    }
                }
            }
        }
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
        let fill = fade(
            p.surface_container_high,
            config::alpha(self.cfg.toolbar.opacity),
        );
        let p = *p;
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
                        ui.add_space(8.);
                        let font = t.xs();
                        let right_w = 64.;
                        let mut fixed = right_w + 16.;
                        if archive.is_some() {
                            fixed += 108. + 8.;
                        }
                        if stage.is_some_and(|s| s != Stage::Final) {
                            fixed += 96.;
                        }
                        if loading {
                            fixed += 56.;
                        }
                        let name_w = (ui.available_width() - fixed).max(40.);
                        let cut = two_line_middle(ui, &name, &font, name_w);
                        two_lines(ui, &cut, t, font.clone(), p.on_surface, name_w);
                        if let Some(label) = &archive {
                            let cut = two_line_middle(ui, label, &font, 108.);
                            two_lines(ui, &cut, t, font.clone(), p.on_surface_variant, 108.);
                        }
                        match stage {
                            Some(Stage::RawPreview) => {
                                material::badge(ui, "RAW (Preview)", t, &p, false)
                            }
                            Some(Stage::RawFull) => material::badge(ui, "RAW", t, &p, true),
                            _ => {}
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
                            ui.label(
                                RichText::new(format!("{zoom}%"))
                                    .gpui(font.clone())
                                    .color(c),
                            );
                        });
                    });
                    // Buttons, centered.
                    ui.vertical_centered(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.;
                            // GPUI's `justify_center`: centre on the row's width as measured
                            // last frame (it varies with the tool set).
                            let lead = ((ui.available_width() - self.toolbar_row_w) / 2.).max(0.);
                            ui.add_space(lead);
                            let row_left = ui.cursor().left();
                            for (icon, label, action) in [
                                (Icon::Minus, "Zoom out", "zoom_out"),
                                (Icon::Maximize, "Fit to window", "fit"),
                                (Icon::Plus, "Zoom in", "zoom_in"),
                            ] {
                                if material::icon_button(
                                    ui,
                                    &mut self.icons,
                                    icon,
                                    label,
                                    &p,
                                    false,
                                )
                                .clicked()
                                {
                                    self.run(action);
                                }
                            }
                            self.viewer_tools(ui, &p, false);
                            let (label, icon) = match self.cfg.toolbar.show {
                                ToolbarShow::Mouse => {
                                    ("Toolbar: show on mouse movement", Icon::MousePointer)
                                }
                                ToolbarShow::Always => ("Toolbar: always shown", Icon::Pin),
                                ToolbarShow::Key => {
                                    ("Toolbar: hidden, toggle with key", Icon::EyeOff)
                                }
                            };
                            if material::icon_button(ui, &mut self.icons, icon, label, &p, false)
                                .clicked()
                            {
                                self.cycle_toolbar_show();
                            }
                            let w = ui.min_rect().right() - row_left;
                            if (w - self.toolbar_row_w).abs() > 0.5 {
                                self.toolbar_row_w = w;
                                ui.ctx().request_discard("toolbar row width");
                            }
                        });
                    });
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

    /// The info overlay: file name, position in the folder, folder totals, then image and EXIF
    /// details for the image on screen (the gallery shows only the file and folder parts).
    fn render_info(&mut self, ctx: &egui::Context, p: &Palette, t: Type, ws: &Workspace) {
        if self.entries.get(self.index).is_none() {
            return;
        }
        let p = *p;
        let vp = self.viewport;
        if let Some(dock) = ws.dock {
            egui::Area::new(Id::unique("info-panel"))
                .order(Order::Middle)
                .fixed_pos(dock.min)
                .show(ctx, |ui| {
                    ui.set_min_size(dock.size());
                    ui.set_max_size(dock.size());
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
                        self.info_header(ui, &p, t, dock.width(), None);
                        self.info_card(ui, &p, t, dock.width(), dock.height() - 44.);
                    });
                });
        } else if self.cfg.overlay.style == InfoStyle::Floating {
            let w = 300f32.min(vp.x - 24.).max(160.);
            let pos = self.info_pos.unwrap_or(pos2(vp.x - w - 12., 12.));
            // Keep the header reachable after a window resize.
            let pos = pos2(pos.x.min(vp.x - w).max(0.), pos.y.min(vp.y - 56.).max(0.));
            let max_h = (vp.y - pos.y - 12.).max(56.);
            let fill = fade(
                p.surface_container_high,
                config::alpha(self.cfg.overlay.floating_opacity),
            );
            egui::Area::new(Id::unique("info-floating"))
                .order(Order::Middle)
                .fixed_pos(pos)
                .show(ctx, |ui| {
                    Frame::new()
                        .fill(fill)
                        .corner_radius(CornerRadius::same(16))
                        .shadow(material::shadow_md())
                        .show(ui, |ui| {
                            ui.set_width(w);
                            ui.vertical(|ui| {
                                self.info_header(ui, &p, t, w, Some(pos));
                                self.info_card(ui, &p, t, w, max_h - 44.);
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
                            self.info_card(ui, &p, t, w, c.y * 0.56 - 12.);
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
        t: Type,
        width: f32,
        drag_from: Option<Pos2>,
    ) {
        let (rect, resp) = ui.allocate_exact_size(vec2(width, 44.), Sense::click_and_drag());
        if let Some(pos) = drag_from {
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
            if resp.drag_started_by(egui::PointerButton::Primary)
                && let Some(at) = resp.interact_pointer_pos()
            {
                self.info_drag = Some((at, pos));
            }
        }
        let mut hui = ui.new_child(
            UiBuilder::new()
                .max_rect(rect.shrink2(vec2(8., 4.)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        hui.spacing_mut().item_spacing.x = 4.;
        if material::icon_button(
            &mut hui,
            &mut self.icons,
            Icon::Close,
            "Close information",
            p,
            false,
        )
        .clicked()
        {
            self.show_info = false;
            self.info_held = false;
            self.timers.info_mouse = None;
        }
        let (label, icon) = match self.cfg.overlay.style {
            InfoStyle::Panel => ("Float as card", Icon::PictureInPicture2),
            InfoStyle::Floating => ("Dock as panel", Icon::PanelRight),
        };
        if material::icon_button(&mut hui, &mut self.icons, icon, label, p, false).clicked() {
            self.toggle_info_style();
        }
        hui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(8.);
            truncated(ui, "Information", t.font(1., Weight::Medium), p.on_surface);
        });
    }

    fn info_card(&mut self, ui: &mut Ui, p: &Palette, t: Type, width: f32, max_h: f32) {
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
            rows.push((None, "Modified".into(), utc_minutes(m)));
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
        let out = egui::ScrollArea::vertical()
            .id_salt(("info-details", self.index))
            .max_height(max_h.max(40.))
            .auto_shrink([false, true])
            .show(ui, |ui| {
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
        // The area sizes itself from last frame's content (stale after a dock/float switch or
        // a new image): lay out again when the details no longer fit but there is room.
        if out.inner_rect.height() + 0.5 < out.content_size.y.min(max_h.max(40.)) {
            ui.ctx().request_discard("info details grew");
        }
        // Scrolling the details keeps a mouse-triggered card up.
        if mouse
            && out
                .inner_rect
                .contains(ui.ctx().pointer_latest_pos().unwrap_or(Pos2::ZERO))
            && ui.ctx().input(|i| i.smooth_scroll_delta() != Vec2::ZERO)
        {
            self.poke_info();
        }
    }

    fn render_palette(&mut self, ctx: &egui::Context, p: &Palette, t: Type) {
        let Some(st) = &self.palette else { return };
        let sel = st.sel.min(st.matches.len().saturating_sub(1));
        let reveal = st.reveal;
        let query = st.query.clone();
        let rows: Vec<(usize, String)> = st
            .matches
            .iter()
            .take(PALETTE_ROWS)
            .enumerate()
            .filter_map(|(n, &i)| Some((n, self.entries.get(i)?.name.clone())))
            .collect();
        let p = *p;
        let w = 560f32.min(self.viewport.x - 24.);
        let id = Id::unique("jump-palette");
        let modal = egui::Modal::new(id)
            .area(
                egui::Modal::default_area(id)
                    .anchor(Align2::CENTER_TOP, vec2(0., 40.))
                    .order(Order::Foreground),
            )
            .backdrop_color(fade(p.shadow, 0.35))
            .frame(
                material::dialog(&p)
                    .inner_margin(Margin::same(12))
                    .fill(p.surface_container_high),
            )
            .show(ctx, |ui| {
                ui.set_width(w - 24.);
                ui.spacing_mut().item_spacing.y = 8.;
                let mut close = false;
                let mut pick = None;
                // Search field.
                Frame::new()
                    .fill(p.surface_container_highest)
                    .stroke(Stroke::new(2., p.primary))
                    .corner_radius(CornerRadius::same(255))
                    .inner_margin(Margin {
                        left: 16,
                        right: 4,
                        top: 4,
                        bottom: 4,
                    })
                    .show(ui, |ui| {
                        // The field spans the card, as GPUI's `w_full` input.
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.;
                            let (r, _) = ui.allocate_exact_size(vec2(16., 36.), Sense::hover());
                            self.icons
                                .paint(ui, Icon::Search, r, 16., p.on_surface_variant);
                            let avail = ui.available_width() - 48.;
                            let (text, color) = if query.is_empty() {
                                ("Jump to file…".to_string(), p.on_surface_variant)
                            } else {
                                (query.clone(), p.on_surface)
                            };
                            ui.allocate_ui_with_layout(
                                vec2(avail, 36.),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.set_min_width(avail);
                                    truncated(ui, &text, t.base(), color);
                                },
                            );
                            if material::icon_button(
                                ui,
                                &mut self.icons,
                                Icon::Close,
                                "Close search",
                                &p,
                                false,
                            )
                            .clicked()
                            {
                                close = true;
                            }
                        });
                    });
                let max_h = (self.viewport.y - 40. - 16. - 100.).max(60.);
                let list = egui::ScrollArea::vertical()
                    .id_salt("search-results")
                    .max_height(max_h)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.;
                        if rows.is_empty() {
                            Frame::new()
                                .inner_margin(Margin::symmetric(16, 12))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("No matching files")
                                            .gpui(t.sm())
                                            .color(p.on_surface_variant),
                                    );
                                });
                        }
                        for (n, name) in &rows {
                            let h = t.line(&t.base()) + 16.;
                            let (rect, resp) = ui
                                .allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
                            let (bg, fg) = if *n == sel {
                                (p.secondary_container, p.on_secondary_container)
                            } else if resp.hovered() {
                                (p.hover, p.on_hover)
                            } else {
                                (Color32::TRANSPARENT, p.on_surface)
                            };
                            ui.painter().rect_filled(rect, 12., bg);
                            let mut lui = ui.new_child(
                                UiBuilder::new()
                                    .max_rect(rect.shrink2(vec2(16., 0.)))
                                    .layout(Layout::left_to_right(Align::Center)),
                            );
                            truncated(&mut lui, name, t.base(), fg);
                            resp.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::Role::ListBoxOption,
                                    true,
                                    *n == sel,
                                    name,
                                )
                            });
                            if *n == sel && reveal {
                                resp.scroll_to_me(None);
                            }
                            if resp.clicked() {
                                pick = Some(*n);
                            }
                        }
                    });
                let grew = list.inner_rect.height() + 0.5 < list.content_size.y.min(max_h);
                (close, pick, grew)
            });
        if let Some(st) = &mut self.palette {
            st.reveal = false;
        }
        let (close, pick, grew) = modal.inner;
        // The dialog's area keeps last frame's size and caps the list with it, so more matches
        // (reopening after a filtered search, deleting query text) would stay clipped: give the
        // area room and lay this frame out again.
        if grew && let Some(mut a) = egui::AreaState::load(ctx, id) {
            a.size = a.size.map(|s| vec2(s.x, self.viewport.y));
            ctx.memory_mut(|m| {
                m.areas_mut()
                    .set_state(LayerId::new(Order::Foreground, id), a)
            });
            ctx.request_discard("palette results grew");
        }
        if let Some(n) = pick {
            if let Some(st) = &mut self.palette {
                st.sel = n;
            }
            self.confirm();
        } else if close || modal.backdrop_response.clicked() {
            self.palette = None;
        }
    }
}
