//! Settings dialog: Material navigation rail, scrollable preference pages, and key capture.
//! Same pages, rows, labels and choices as the GPUI frontend's `viewer/settings.rs`.

use super::Viewer;
use crate::keys::Keystroke;
use crate::material::{self, Emphasis, Icon};
use crate::theme::GpuiText;
use crate::theme::{Palette, Type, Weight};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Frame, Id, Layout, Margin, Order, RichText, Sense,
    Stroke, Ui, UiBuilder, pos2, vec2,
};
use rapidimg_core::config::{
    self, Boundary, Config, InfoStyle, LaunchView, MemoryAggressiveness, OverlayTrigger,
    ScrollAction, ThemeMode, ToolbarShow,
};
use rapidimg_core::keymap::{DEFAULT_KEYS, action_label, keys_for};
use rapidimg_core::palette;
use rapidimg_core::ui::{FULL_RES_DELAYS, OPACITIES, SIDES, SIZES, SORTS, human_size};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Page {
    #[default]
    Viewing,
    Performance,
    Appearance,
    Interface,
    Shortcuts,
}

impl Page {
    const ALL: [Self; 5] = [
        Self::Viewing,
        Self::Performance,
        Self::Appearance,
        Self::Interface,
        Self::Shortcuts,
    ];

    fn destination(self) -> (&'static str, Icon) {
        match self {
            Self::Viewing => ("Viewing", Icon::Frame),
            Self::Performance => ("Performance", Icon::Cpu),
            Self::Appearance => ("Appearance", Icon::Palette),
            Self::Interface => ("Interface", Icon::LayoutDashboard),
            Self::Shortcuts => ("Shortcuts", Icon::Keyboard),
        }
    }
}

pub(super) struct SettingsState {
    page: Page,
    /// Action being rebound and the button to return focus to afterward.
    pub(super) capture: Option<(&'static str, Id)>,
    /// Focus to move on the next frame (a widget must exist to take focus).
    focus: Option<Id>,
}

fn rail_id(page: Page) -> Id {
    Id::unique(("settings-destination", page as usize))
}

/// A settings write: the file edit plus how to apply it to the config.
type Pick = (config::Edit, Box<dyn FnOnce(&mut Config)>);

struct Form<'a> {
    p: &'a Palette,
    t: Type,
    compact: bool,
    width: f32,
    picks: Vec<Pick>,
    icons: &'a mut material::Icons,
}

impl Form<'_> {
    /// Label and control side by side, or stacked when the window is narrow.
    fn row(&mut self, ui: &mut Ui, title: &str, control: impl FnOnce(&mut Self, &mut Ui)) {
        let label = |ui: &mut Ui, f: &Self| {
            ui.label(RichText::new(title).gpui(f.t.sm()).color(f.p.on_surface));
        };
        if self.compact {
            ui.vertical(|ui| {
                ui.add_space(4.);
                label(ui, self);
                control(self, ui);
                ui.add_space(4.);
            });
        } else {
            ui.allocate_ui_with_layout(
                vec2(self.width, 48.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_height(48.);
                    label(ui, self);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| control(self, ui));
                },
            );
        }
    }

    /// A settings row whose menu button lists mutually exclusive options; picking one writes
    /// `section.key`.
    #[allow(clippy::too_many_arguments)]
    fn choice_row<T: Copy + PartialEq + serde::Serialize + 'static>(
        &mut self,
        ui: &mut Ui,
        title: &'static str,
        path: [&'static str; 2],
        cur: T,
        opts: &'static [(T, &'static str)],
        set: fn(&mut Config, T),
    ) {
        // A value typed into the file that the menu doesn't offer.
        let current = opts.iter().find(|o| o.0 == cur).map_or("Custom", |o| o.1);
        self.row(ui, title, |f, ui| {
            let resp = dropdown(ui, f.icons, current, f.t, f.p, f.width * 0.6);
            let resp = resp.on_hover_text(format!("{title}: {current}"));
            let p = *f.p;
            let t = f.t;
            let align = if f.compact {
                egui::RectAlign::BOTTOM_START
            } else {
                egui::RectAlign::BOTTOM_END
            };
            let mut picked = None;
            egui::Popup::menu(&resp)
                .align(align)
                .frame(
                    Frame::new()
                        .fill(p.surface_container)
                        .stroke(Stroke::new(1., p.outline_variant))
                        .corner_radius(CornerRadius::same(12))
                        .shadow(material::shadow_md())
                        .inner_margin(Margin::same(4)),
                )
                .show(|ui| {
                    ui.set_min_width(200.);
                    for &(val, label) in opts {
                        if menu_item(ui, f.icons, label, val == cur, t, &p).clicked() {
                            picked = Some(val);
                            ui.close();
                        }
                    }
                });
            if let Some(val) = picked {
                f.picks.push((
                    (
                        vec![path[0].to_string(), path[1].to_string()],
                        config::item(&val),
                    ),
                    Box::new(move |c| set(c, val)),
                ));
            }
        });
    }

    fn heading(&self, ui: &mut Ui, title: &str) {
        material::section(ui, title, self.t, self.p);
        ui.add_space(4.);
    }

    fn detail(&self, ui: &mut Ui, text: &str) {
        ui.label(
            RichText::new(text)
                .gpui(self.t.xs())
                .color(self.p.on_surface_variant),
        );
    }
}

/// An outlined menu button: the current choice and a caret.
fn dropdown(
    ui: &mut Ui,
    icons: &mut material::Icons,
    text: &str,
    t: Type,
    p: &Palette,
    max_w: f32,
) -> egui::Response {
    let font = t.font(0.875, Weight::Medium);
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, p.on_surface_variant);
    job.wrap.max_width = (max_w - 56.).max(40.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let size = vec2(galley.size().x + 16. + 8. + 16. + 12., 40.);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if resp.is_pointer_button_down_on() {
        p.on_surface_variant.gamma_multiply(0.12)
    } else if resp.hovered() {
        p.on_surface_variant.gamma_multiply(0.08)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 20., fill);
    ui.painter().rect_stroke(
        rect,
        20.,
        Stroke::new(1., p.outline),
        egui::StrokeKind::Inside,
    );
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(1.),
            21.,
            Stroke::new(2., p.primary),
            egui::StrokeKind::Outside,
        );
    }
    ui.painter().galley(
        pos2(rect.left() + 16., rect.center().y - galley.size().y / 2.),
        galley,
        p.on_surface_variant,
    );
    let caret =
        egui::Rect::from_center_size(pos2(rect.right() - 20., rect.center().y), vec2(16., 16.));
    icons.paint(ui, Icon::ChevronDown, caret, 16., p.on_surface_variant);
    let label = text.to_string();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, &label));
    resp
}

/// One menu entry, with a check mark when it is the current choice.
fn menu_item(
    ui: &mut Ui,
    icons: &mut material::Icons,
    label: &str,
    checked: bool,
    t: Type,
    p: &Palette,
) -> egui::Response {
    let h = 32.;
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width().max(200.), h), Sense::click());
    let (bg, fg) = if resp.hovered() || resp.has_focus() {
        (p.hover, p.on_hover)
    } else {
        (Color32::TRANSPARENT, p.on_surface)
    };
    ui.painter().rect_filled(rect, 8., bg);
    if checked {
        let r =
            egui::Rect::from_center_size(pos2(rect.left() + 18., rect.center().y), vec2(16., 16.));
        icons.paint(ui, Icon::Check, r, 16., fg);
    }
    ui.painter().text(
        pos2(rect.left() + 36., rect.center().y),
        Align2::LEFT_CENTER,
        label,
        t.sm(),
        fg,
    );
    let l = label.to_string();
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::MenuItemCheckBox, true, checked, &l)
    });
    resp
}

impl Viewer {
    pub(super) fn open_settings(&mut self) {
        self.palette = None;
        self.tree.focused = false;
        self.settings = Some(SettingsState {
            page: Page::default(),
            capture: None,
            focus: Some(rail_id(Page::default())),
        });
    }

    /// Change one key binding (`None` resets it to the default) and persist it.
    fn rebind(&mut self, name: &'static str, keys: Option<Vec<String>>) {
        let edit = (
            vec!["keys".to_string(), name.to_string()],
            keys.as_ref().and_then(config::item),
        );
        self.save(vec![edit], |c| match keys {
            Some(k) => {
                c.keys.insert(name.to_string(), k);
            }
            None => {
                c.keys.remove(name);
            }
        });
    }

    /// Key capture and rail arrows; true when the key was consumed.
    pub(super) fn settings_key_down(&mut self, ks: &Keystroke) -> bool {
        let Some(st) = &mut self.settings else {
            return false;
        };
        if let Some((name, focus)) = st.capture.take() {
            st.focus = Some(focus);
            if ks.key != "escape" {
                self.rebind(name, Some(vec![ks.unparse()]));
            }
            return true;
        }
        if ks.ctrl || ks.alt || ks.platform || ks.shift {
            return false;
        }
        if !matches!(ks.key.as_str(), "up" | "down") {
            return false;
        }
        let focused = self.ctx.memory(|m| m.focused());
        let Some(index) = Page::ALL.iter().position(|&p| Some(rail_id(p)) == focused) else {
            return false;
        };
        let page = if ks.key == "up" {
            Page::ALL[index.saturating_sub(1)]
        } else {
            Page::ALL[(index + 1).min(Page::ALL.len() - 1)]
        };
        st.capture = None;
        st.page = page;
        st.focus = Some(rail_id(page));
        true
    }

    pub(super) fn render_settings(&mut self, ctx: &egui::Context, p: &Palette, t: Type) {
        let Some(st) = &mut self.settings else { return };
        // Keep asking until it sticks: a Modal's first frame is a disabled sizing pass, whose
        // widgets drop focus.
        if let Some(id) = st.focus {
            if ctx.memory(|m| m.has_focus(id)) {
                st.focus = None;
            } else {
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }
        let page = st.page;
        let capture = st.capture.map(|c| c.0);
        let compact = self.viewport.x < 600.;
        let pad = if compact { 8. } else { 24. };
        let w = 800f32.min(self.viewport.x - 2. * pad);
        let h = 640f32.min(self.viewport.y - 2. * pad);
        let collapsed = self.settings_rail_collapsed;
        let p = *p;
        let id = Id::unique("settings");
        let mut done = false;
        let mut select = None;
        let mut toggle_rail = false;
        let mut picks: Vec<Pick> = Vec::new();
        let mut rebinds: Vec<(&'static str, Option<Vec<String>>)> = Vec::new();
        let mut start_capture = None;
        let memory = self.memory;
        let cfg = self.cfg.clone();
        let icons = &mut self.icons;
        let modal = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).order(Order::Foreground))
            .backdrop_color(p.shadow.gamma_multiply(0.45))
            .frame(
                material::dialog(&p)
                    .inner_margin(Margin::ZERO)
                    .fill(p.surface_container_high),
            )
            .show(ctx, |ui| {
                ui.set_min_size(vec2(w, h));
                ui.set_max_size(vec2(w, h));
                ui.spacing_mut().item_spacing = vec2(0., 0.);
                let full = ui.max_rect();
                let header_h = 56.;
                let footer_h = 32.;
                // Header.
                let header = egui::Rect::from_min_size(full.min, vec2(w, header_h));
                let mut hui = ui.new_child(
                    UiBuilder::new()
                        .max_rect(header.shrink2(vec2(16., 8.)))
                        .layout(Layout::right_to_left(Align::Center)),
                );
                if material::button(&mut hui, "Done", t, &p, Emphasis::Filled).clicked() {
                    done = true;
                }
                hui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(
                        RichText::new("Settings")
                            .gpui(t.font(1.25, Weight::Medium))
                            .color(p.on_surface),
                    );
                });
                // Body: rail | page.
                let body = egui::Rect::from_min_max(
                    pos2(full.left(), header.bottom()),
                    pos2(full.right(), full.bottom() - footer_h),
                );
                let stroke = Stroke::new(1., p.outline_variant);
                ui.painter()
                    .line_segment([body.left_top(), body.right_top()], stroke);
                ui.painter()
                    .line_segment([body.left_bottom(), body.right_bottom()], stroke);
                let rail_w = if collapsed { 64. } else { 88. };
                let rail = egui::Rect::from_min_size(body.min, vec2(rail_w, body.height()));
                let mut rui = ui.new_child(
                    UiBuilder::new()
                        .max_rect(rail)
                        .layout(Layout::top_down(Align::Center)),
                );
                rui.set_clip_rect(rail);
                // GPUI: `pt_2` toggle row, then the `py_2` destination list, no gaps.
                rui.spacing_mut().item_spacing.y = 0.;
                rui.add_space(8.);
                let (label, icon) = if collapsed {
                    ("Expand navigation rail", Icon::PanelLeftOpen)
                } else {
                    ("Collapse navigation rail", Icon::PanelLeftClose)
                };
                if material::icon_button(&mut rui, icons, icon, label, &p, false).clicked() {
                    toggle_rail = true;
                }
                egui::ScrollArea::vertical()
                    .id_salt("settings-destinations")
                    .auto_shrink([false, false])
                    .show(&mut rui, |ui| {
                        ui.add_space(8.);
                        ui.spacing_mut().item_spacing.y = 0.;
                        ui.vertical_centered(|ui| {
                            for pg in Page::ALL {
                                let (label, icon) = pg.destination();
                                let resp = material::rail_button(
                                    ui,
                                    rail_id(pg),
                                    icons,
                                    icon,
                                    label,
                                    t,
                                    &p,
                                    pg == page,
                                    collapsed,
                                );
                                if resp.clicked() {
                                    select = Some(pg);
                                }
                                if resp.has_focus() {
                                    resp.scroll_to_me(None);
                                }
                            }
                        });
                    });
                let page_rect = egui::Rect::from_min_max(pos2(rail.right(), body.top()), body.max);
                ui.painter().rect_filled(page_rect, 0., p.surface_container);
                let side = if compact { 12. } else { 24. };
                let mut pui = ui.new_child(
                    UiBuilder::new()
                        .max_rect(page_rect.shrink2(vec2(side, 0.)))
                        .layout(Layout::top_down(Align::Min)),
                );
                pui.set_clip_rect(page_rect);
                pui.add_space(12.);
                pui.label(
                    RichText::new(page.destination().0)
                        .gpui(t.font(1.25, Weight::Medium))
                        .color(p.on_surface),
                );
                pui.add_space(8.);
                let form_w = page_rect.width() - 2. * side;
                let mut f = Form {
                    p: &p,
                    t,
                    compact,
                    width: form_w,
                    picks: Vec::new(),
                    icons,
                };
                egui::ScrollArea::vertical()
                    .id_salt(("settings-page", page as usize))
                    .auto_shrink([false, false])
                    .show(&mut pui, |ui| {
                        ui.set_width(form_w);
                        ui.spacing_mut().item_spacing.y = 0.;
                        match page {
                            Page::Viewing => viewing(&mut f, ui, &cfg),
                            Page::Performance => {
                                performance(&mut f, ui, &cfg);
                                f.detail(
                                    ui,
                                    &format!(
                                        "{} image cache · {} thumbnails · {} ahead / {} behind",
                                        human_size(memory.image_bytes as u64),
                                        human_size(memory.thumb_bytes as u64),
                                        memory.ahead,
                                        memory.behind,
                                    ),
                                );
                            }
                            Page::Appearance => appearance(&mut f, ui, &cfg),
                            Page::Interface => interface(&mut f, ui, &cfg),
                            Page::Shortcuts => shortcuts(
                                &mut f,
                                ui,
                                &cfg,
                                capture,
                                &mut rebinds,
                                &mut start_capture,
                            ),
                        }
                        ui.add_space(16.);
                    });
                picks = f.picks;
                // Footer.
                let footer = egui::Rect::from_min_max(pos2(full.left(), body.bottom()), full.max);
                let mut fui = ui.new_child(
                    UiBuilder::new()
                        .max_rect(footer.shrink2(vec2(16., 8.)))
                        .layout(Layout::left_to_right(Align::Center)),
                );
                fui.add(
                    egui::Label::new(
                        RichText::new(format!("Saved to {}", config::config_path().display()))
                            .gpui(t.xs())
                            .color(p.on_surface_variant),
                    )
                    .truncate(),
                );
            });
        if let Some(st) = &mut self.settings {
            if let Some(pg) = select {
                st.capture = None;
                st.page = pg;
                st.focus = Some(rail_id(pg));
            }
            if toggle_rail {
                st.capture = None;
                self.settings_rail_collapsed = !self.settings_rail_collapsed;
            }
            if let Some(c) = start_capture {
                st.capture = Some(c);
                ctx.memory_mut(|m| m.surrender_focus(c.1));
            }
        }
        for (edit, set) in picks {
            self.save(vec![edit], set);
        }
        for (name, keys) in rebinds {
            self.rebind(name, keys);
        }
        if done || modal.backdrop_response.clicked() {
            self.settings = None;
        }
    }
}

fn viewing(f: &mut Form, ui: &mut Ui, c: &Config) {
    f.choice_row(
        ui,
        "Default size",
        ["view", "default_size"],
        c.view.default_size,
        SIZES,
        |c, v| c.view.default_size = v,
    );
    f.choice_row(
        ui,
        "Open folders and archives in",
        ["general", "launch_view"],
        c.general.launch_view,
        &[
            (LaunchView::Image, "Image view"),
            (LaunchView::Gallery, "Gallery"),
        ],
        |c, v| c.general.launch_view = v,
    );
    f.choice_row(
        ui,
        "Full resolution",
        ["view", "full_resolution_delay_ms"],
        c.view.full_resolution_delay_ms,
        FULL_RES_DELAYS,
        |c, v| c.view.full_resolution_delay_ms = v,
    );
    f.choice_row(
        ui,
        "Mouse wheel",
        ["navigation", "scroll_action"],
        c.navigation.scroll_action,
        &[
            (ScrollAction::Zoom, "Zoom"),
            (ScrollAction::Navigate, "Next / previous"),
        ],
        |c, v| c.navigation.scroll_action = v,
    );
    f.choice_row(
        ui,
        "At folder end",
        ["navigation", "folder_boundary"],
        c.navigation.folder_boundary,
        &[
            (Boundary::NextFolder, "Go to next folder"),
            (Boundary::Wrap, "Repeat this folder"),
            (Boundary::Stop, "Stop"),
        ],
        |c, v| c.navigation.folder_boundary = v,
    );
    f.choice_row(
        ui,
        "Sort by",
        ["general", "sort_by"],
        c.general.sort_by,
        SORTS,
        |c, v| c.general.sort_by = v,
    );
    f.choice_row(
        ui,
        "Order",
        ["general", "sort_descending"],
        c.general.sort_descending,
        &[(false, "Ascending"), (true, "Descending")],
        |c, v| c.general.sort_descending = v,
    );
}

fn performance(f: &mut Form, ui: &mut Ui, c: &Config) {
    f.choice_row(
        ui,
        "Memory aggressiveness",
        ["performance", "memory_aggressiveness"],
        c.performance.memory_aggressiveness,
        &[
            (MemoryAggressiveness::Low, "Low — save RAM"),
            (MemoryAggressiveness::Balanced, "Balanced"),
            (MemoryAggressiveness::High, "High — preload more"),
        ],
        |c, v| c.performance.memory_aggressiveness = v,
    );
}

fn appearance(f: &mut Form, ui: &mut Ui, c: &Config) {
    let has_light = palette::has_light_variant(&c.theme.source);
    f.choice_row(
        ui,
        "Color scheme",
        ["theme", "source"],
        palette::SCHEMES
            .iter()
            .find(|s| s.0 == c.theme.source)
            .map_or("noctalia", |s| s.0),
        palette::SCHEMES,
        |c, v| c.theme.source = v.to_string(),
    );
    if has_light {
        f.choice_row(
            ui,
            "Mode",
            ["theme", "mode"],
            c.theme.mode,
            &[
                (ThemeMode::Auto, "Follow system"),
                (ThemeMode::Dark, "Dark"),
                (ThemeMode::Light, "Light"),
            ],
            |c, v| c.theme.mode = v,
        );
    } else {
        f.detail(ui, "This color scheme is dark-only.");
    }
}

fn interface(f: &mut Form, ui: &mut Ui, c: &Config) {
    f.heading(ui, "Toolbar");
    f.choice_row(
        ui,
        "Show",
        ["toolbar", "show"],
        c.toolbar.show,
        &[
            (ToolbarShow::Mouse, "When the mouse moves"),
            (ToolbarShow::Always, "Always"),
            (ToolbarShow::Key, "Hidden, toggle with key"),
        ],
        |c, v| c.toolbar.show = v,
    );
    f.choice_row(
        ui,
        "Opacity",
        ["toolbar", "opacity"],
        c.toolbar.opacity,
        OPACITIES,
        |c, v| c.toolbar.opacity = v,
    );
    ui.add_space(12.);
    let (r, _) = ui.allocate_exact_size(vec2(f.width, 1.), Sense::hover());
    ui.painter().line_segment(
        [r.left_center(), r.right_center()],
        Stroke::new(1., f.p.outline_variant),
    );
    ui.add_space(4.);
    f.heading(ui, "Information");
    f.choice_row(
        ui,
        "Show",
        ["overlay", "trigger"],
        c.overlay.trigger,
        &[
            (OverlayTrigger::Toggle, "Toggle with key"),
            (OverlayTrigger::Mouse, "On mouse movement"),
            (OverlayTrigger::Hold, "While key is held"),
        ],
        |c, v| c.overlay.trigger = v,
    );
    f.choice_row(
        ui,
        "Display as",
        ["overlay", "style"],
        c.overlay.style,
        &[
            (InfoStyle::Panel, "Side panel"),
            (InfoStyle::Floating, "Floating card"),
        ],
        |c, v| c.overlay.style = v,
    );
    if c.overlay.style == InfoStyle::Floating {
        f.choice_row(
            ui,
            "Card opacity",
            ["overlay", "floating_opacity"],
            c.overlay.floating_opacity,
            OPACITIES,
            |c, v| c.overlay.floating_opacity = v,
        );
    } else {
        f.choice_row(
            ui,
            "Panel in wide windows",
            ["overlay", "landscape_position"],
            c.overlay.landscape_position,
            SIDES,
            |c, v| c.overlay.landscape_position = v,
        );
        f.choice_row(
            ui,
            "Panel in tall windows",
            ["overlay", "portrait_position"],
            c.overlay.portrait_position,
            SIDES,
            |c, v| c.overlay.portrait_position = v,
        );
    }
}

fn shortcuts(
    f: &mut Form,
    ui: &mut Ui,
    c: &Config,
    capture: Option<&'static str>,
    rebinds: &mut Vec<(&'static str, Option<Vec<String>>)>,
    start_capture: &mut Option<(&'static str, Id)>,
) {
    f.detail(
        ui,
        "Select a binding, then press the new key. Reset restores the defaults.",
    );
    ui.add_space(8.);
    for (n, &(name, _)) in DEFAULT_KEYS.iter().enumerate() {
        let capturing = capture == Some(name);
        let bound = keys_for(c, name).join("  ");
        let label = if capturing {
            "Press a key… (Esc cancels)".to_string()
        } else if bound.is_empty() {
            "Unbound".to_string()
        } else {
            bound
        };
        let custom = c.keys.contains_key(name);
        let title = action_label(name);
        f.row(ui, &title, |f, ui| {
            ui.push_id(("binding", n), |ui| {
                let emphasis = if capturing {
                    Emphasis::Tonal
                } else {
                    Emphasis::Outlined
                };
                let b = material::button_sized(
                    ui,
                    &label,
                    f.t,
                    f.p,
                    emphasis,
                    40.,
                    16.,
                    Some(f.width * 0.6),
                )
                .on_hover_text(format!("{title}: {label}"));
                if b.clicked() {
                    *start_capture = Some((name, b.id));
                }
                if custom {
                    let r = material::button(ui, "Reset", f.t, f.p, Emphasis::Text)
                        .on_hover_text(format!("Reset {title}"));
                    if r.clicked() {
                        rebinds.push((name, None));
                    }
                }
            });
        });
    }
}
