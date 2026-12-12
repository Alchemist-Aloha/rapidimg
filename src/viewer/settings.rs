//! Settings dialog: Material navigation rail, scrollable preference pages, and key capture.
//! Same pages, rows, labels and choices as the GPUI frontend's `viewer/settings.rs`.

use super::Viewer;
use crate::keys::Keystroke;
use crate::material::{self, Emphasis, Icon};
use crate::theme::GpuiText;
use crate::theme::{Palette, Type, Weight};
use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Id, Layout, Margin, Order, RichText, Sense, Stroke,
    Ui, UiBuilder, pos2, vec2,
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
    pub(super) rail_focus_visible: bool,
    menu: Option<MenuFocus>,
}

fn rail_id(page: Page) -> Id {
    Id::unique(("settings-destination", page as usize))
}

#[derive(Clone, Copy)]
struct MenuFocus {
    popup: Id,
    trigger: Id,
}

const MENU_LEADING: f32 = 32.;
const MENU_TRAILING: f32 = 12.;
const MENU_MARGIN: i8 = 4;
const TRIGGER_PADDING: f32 = 52.; // Leading inset, label-to-caret gap, caret, trailing inset.
const FORM_COLUMN_GAP: f32 = 12.;

/// A settings write: the file edit plus how to apply it to the config.
type Pick = (config::Edit, Box<dyn FnOnce(&mut Config)>);

struct Form<'a> {
    p: &'a Palette,
    t: Type,
    width: f32,
    picks: Vec<Pick>,
    icons: &'a mut material::Icons,
    menu: Option<MenuFocus>,
}

impl Form<'_> {
    /// Label and control side by side, or stacked when the window is narrow.
    fn row(&mut self, ui: &mut Ui, title: &str, control: impl FnOnce(&mut Self, &mut Ui, bool)) {
        let font = self.t.sm();
        // Leave enough room for a useful value column before attempting a two-column row.
        let stacked = self.width < 20. * self.t.rem
            || ui.fonts_mut(|f| {
                f.layout_no_wrap(title.into(), font.clone(), Color32::PLACEHOLDER)
                    .size()
                    .x
            }) + FORM_COLUMN_GAP
                > self.width * 0.4;
        let height = (self.t.line(&font) + 8.).max(48.);
        let label = |ui: &mut Ui, f: &Self| {
            ui.label(RichText::new(title).gpui(font).color(f.p.on_surface));
        };
        if stacked {
            ui.vertical(|ui| {
                ui.add_space(4.);
                label(ui, self);
                control(self, ui, stacked);
                ui.add_space(4.);
            });
        } else {
            ui.allocate_ui_with_layout(
                vec2(self.width, height),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_height(height);
                    label(ui, self);
                    ui.add_space(FORM_COLUMN_GAP);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        control(self, ui, stacked);
                    });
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
        let checked = opts.iter().position(|o| o.0 == cur);
        let current = checked.map_or("Custom", |i| opts[i].1);
        self.row(ui, title, |f, ui, stacked| {
            let max_w = if stacked { f.width } else { f.width * 0.6 };
            let trigger = Id::unique(("settings-choice", path));
            let resp = dropdown(ui, trigger, f.icons, current, f.t, f.p, max_w);
            let label = format!("{title}: {current}");
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, &label));
            if resp.gained_focus() {
                resp.scroll_to_me(None);
            }
            let resp = resp.on_hover_text(RichText::new(label).gpui(f.t.xs()));
            let popup = egui::Popup::menu(&resp).align(if stacked {
                egui::RectAlign::BOTTOM_START
            } else {
                egui::RectAlign::BOTTOM_END
            });
            if !popup.is_open() && !resp.clicked() {
                return;
            }
            if resp.clicked() && !popup.is_open() {
                resp.request_focus();
            }
            let popup_id = egui::Popup::default_response_id(&resp);
            let p = *f.p;
            let font = f.t.sm();
            let screen = ui.ctx().content_rect();
            let width = ui.fonts_mut(|fonts| {
                opts.iter()
                    .map(|(_, label)| {
                        fonts
                            .layout_no_wrap((*label).into(), font.clone(), Color32::PLACEHOLDER)
                            .size()
                            .x
                    })
                    .fold(0., f32::max)
            }) + MENU_LEADING
                + MENU_TRAILING;
            let width = width.ceil().min(screen.width() - 24.);
            let height =
                (screen.bottom() - resp.rect.bottom()).max(resp.rect.top() - screen.top()) - 16.;
            let mut picked = None;
            popup
                .width(width + 2. * f32::from(MENU_MARGIN) + 2.)
                .gap(4.)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .frame(
                    Frame::new()
                        .fill(p.surface_container)
                        .stroke(Stroke::new(1., p.outline_variant))
                        .corner_radius(CornerRadius::same(12))
                        .shadow(material::shadow_md())
                        .inner_margin(Margin::same(MENU_MARGIN)),
                )
                .show(|ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 0.;
                    egui::ScrollArea::vertical()
                        .max_height(height)
                        .show(ui, |ui| {
                            for (i, &(val, label)) in opts.iter().enumerate() {
                                let r = menu_item(
                                    ui,
                                    f.icons,
                                    label,
                                    checked == Some(i),
                                    &font,
                                    &p,
                                    width,
                                );
                                if r.gained_focus() {
                                    r.scroll_to_me(None);
                                }
                                if r.clicked() {
                                    picked = Some(val);
                                    ui.close();
                                }
                            }
                        });
                });
            if egui::Popup::is_id_open(ui.ctx(), popup_id) {
                f.menu = Some(MenuFocus {
                    popup: popup_id,
                    trigger,
                });
            }
            if let Some(val) = picked {
                resp.request_focus();
                if val != cur {
                    f.picks.push((
                        (
                            vec![path[0].to_string(), path[1].to_string()],
                            config::item(&val),
                        ),
                        Box::new(move |c| set(c, val)),
                    ));
                }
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
    id: Id,
    icons: &mut material::Icons,
    text: &str,
    t: Type,
    p: &Palette,
    max_w: f32,
) -> egui::Response {
    let font = t.font(0.875, Weight::Medium);
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, p.on_surface_variant);
    job.wrap.max_width = max_w - TRIGGER_PADDING;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let size = vec2(
        galley.size().x + TRIGGER_PADDING,
        material::control_height(galley.size().y),
    );
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let resp = ui.interact(rect, id, Sense::click());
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
    resp
}

/// One menu entry, with a check mark when it is the current choice.
fn menu_item(
    ui: &mut Ui,
    icons: &mut material::Icons,
    label: &str,
    checked: bool,
    font: &egui::FontId,
    p: &Palette,
    width: f32,
) -> egui::Response {
    let galley = ui.fonts_mut(|f| {
        f.layout(
            label.into(),
            font.clone(),
            Color32::PLACEHOLDER,
            width - MENU_LEADING - MENU_TRAILING,
        )
    });
    let height = (galley.size().y + 8.).max(32.);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let (bg, fg) = if resp.hovered() || resp.has_focus() {
        (p.hover, p.on_hover)
    } else {
        (Color32::TRANSPARENT, p.on_surface)
    };
    ui.painter().rect_filled(rect, 8., bg);
    if checked {
        let r =
            egui::Rect::from_center_size(pos2(rect.left() + 16., rect.center().y), vec2(16., 16.));
        icons.paint(ui, Icon::Check, r, 16., fg);
    }
    ui.painter().galley(
        pos2(
            rect.left() + MENU_LEADING,
            rect.center().y - galley.size().y / 2.,
        ),
        galley,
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
        self.matcher.reset();
        self.leave_controls();
        self.close_tile_size();
        self.palette = None;
        self.tree.focused = false;
        self.settings = Some(SettingsState {
            page: Page::default(),
            capture: None,
            focus: Some(rail_id(Page::default())),
            rail_focus_visible: false,
            menu: None,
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
        st.rail_focus_visible = true;
        if !ks.ctrl
            && !ks.alt
            && !ks.platform
            && (ks.key == "tab" || (ks.key == "escape" && !ks.shift))
            && let Some(menu) = st.menu.take()
        {
            egui::Popup::close_id(&self.ctx, menu.popup);
            st.focus = Some(menu.trigger);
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
        let requested_focus = st.focus;
        if let Some(id) = requested_focus {
            if ctx.memory(|m| m.has_focus(id)) {
                st.focus = None;
            } else {
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }
        let page = st.page;
        let capture = st.capture.map(|c| c.0);
        let rail_focus_visible = st.rail_focus_visible;
        let compact = self.viewport.x < 600.;
        let pad = if compact { 8. } else { 24. };
        let w = 800f32.min(self.viewport.x - 2. * pad);
        let h = 640f32.min(self.viewport.y - 2. * pad);
        let rail_preference = self.settings_rail_collapsed;
        let p = *p;
        let id = Id::unique("settings");
        let mut done = false;
        let mut select = None;
        let mut toggle_rail = false;
        let mut picks: Vec<Pick> = Vec::new();
        let mut rebinds: Vec<(&'static str, Option<Vec<String>>)> = Vec::new();
        let mut start_capture = None;
        let mut menu = None;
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
                let title_font = t.font(1.25, Weight::Medium);
                let title_h = ui.fonts_mut(|f| f.row_height(&title_font));
                let button_h = material::button_height(ui, t);
                let header_h = title_h.max(button_h) + 16.;
                let footer_h = t.line(&t.xs()) + 16.;
                // Dock the save location only if the page can still fit a heading and a full
                // stacked row, with enough room to show there is more content to scroll to.
                let dock_footer =
                    h - header_h - footer_h >= title_h + t.line(&t.sm()) + button_h + 40.;
                // Header.
                let header = egui::Rect::from_min_size(full.min, vec2(w, header_h));
                let mut hui = ui.new_child(
                    UiBuilder::new()
                        .max_rect(header.shrink2(vec2(16., 8.)))
                        .layout(Layout::right_to_left(Align::Center)),
                );
                hui.set_clip_rect(hui.clip_rect().intersect(header));
                if material::button_sized(
                    &mut hui,
                    "Done",
                    t,
                    &p,
                    Emphasis::Filled,
                    button_h,
                    16.,
                    None,
                )
                .clicked()
                {
                    done = true;
                }
                hui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new("Settings")
                                .font(title_font.clone())
                                .color(p.on_surface),
                        )
                        .truncate(),
                    );
                });
                // Body: rail | page.
                let body = egui::Rect::from_min_max(
                    pos2(full.left(), header.bottom()),
                    pos2(
                        full.right(),
                        full.bottom() - if dock_footer { footer_h } else { 0. },
                    ),
                );
                let stroke = Stroke::new(1., p.outline_variant);
                ui.painter()
                    .line_segment([body.left_top(), body.right_top()], stroke);
                ui.painter()
                    .line_segment([body.left_bottom(), body.right_bottom()], stroke);
                let side = if compact { 12_i8 } else { 24_i8 };
                let scroll = egui::style::ScrollStyle::solid();
                let scroll_w = scroll.allocated_width();
                let natural_width = material::expanded_rail_width(
                    ui,
                    t,
                    Page::ALL.into_iter().map(|pg| pg.destination().0),
                );
                // An expanded rail must leave enough width for large-text form controls.
                // This layout fallback never changes the user's session preference.
                let rail_gutter = 8. + scroll_w;
                let form_gutter = 2. * f32::from(side) + scroll_w;
                let can_expand =
                    w - natural_width - rail_gutter - form_gutter >= (7.5 * t.rem).max(160.);
                let expanded_width = (can_expand && !rail_preference).then_some(natural_width);
                let rail_w = expanded_width.unwrap_or(56.) + rail_gutter;
                let rail = egui::Rect::from_min_size(body.min, vec2(rail_w, body.height()));
                let mut rui = ui.new_child(
                    UiBuilder::new()
                        .max_rect(rail)
                        .layout(Layout::top_down(Align::Center)),
                );
                rui.set_clip_rect(rui.clip_rect().intersect(rail));
                // GPUI: `pt_2` toggle row, then the `py_2` destination list, no gaps.
                rui.spacing_mut().item_spacing.y = 0.;
                rui.add_space(8.);
                // When expanded doesn't fit, use the space for destinations instead of a
                // toggle that would have no effect. Destinations keep their names and tooltips.
                if can_expand {
                    let (label, icon) = if rail_preference {
                        ("Expand navigation rail", Icon::PanelLeftOpen)
                    } else {
                        ("Collapse navigation rail", Icon::PanelLeftClose)
                    };
                    toggle_rail =
                        material::icon_button(&mut rui, icons, icon, label, &p, false).clicked();
                    rui.add_space(8.);
                }
                rui.spacing_mut().scroll = scroll;
                egui::ScrollArea::vertical()
                    .id_salt("settings-destinations")
                    .auto_shrink([false, false])
                    .animated(false)
                    .show(&mut rui, |ui| {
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
                                    expanded_width,
                                    rail_focus_visible,
                                );
                                if resp.clicked() {
                                    select = Some(pg);
                                }
                                if rail_focus_visible
                                    && (resp.gained_focus() || requested_focus == Some(resp.id))
                                    && !resp.interact_rect.contains_rect(resp.rect)
                                {
                                    resp.scroll_to_me(Some(Align::Center));
                                }
                            }
                        });
                        ui.add_space(4.);
                    });
                let page_rect = egui::Rect::from_min_max(pos2(rail.right(), body.top()), body.max);
                ui.painter().rect_filled(page_rect, 0., p.surface_container);
                let mut pui = ui.new_child(
                    UiBuilder::new()
                        .max_rect(page_rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                pui.set_clip_rect(pui.clip_rect().intersect(page_rect));
                pui.spacing_mut().scroll = scroll;
                let output = egui::ScrollArea::vertical()
                    .id_salt(("settings-page", page as usize))
                    .auto_shrink([false, false])
                    .content_margin(Margin::symmetric(side, 0))
                    .show(&mut pui, |ui| {
                        let width = ui.available_width();
                        ui.set_width(width);
                        let mut f = Form {
                            p: &p,
                            t,
                            width,
                            picks: Vec::new(),
                            icons,
                            menu: None,
                        };
                        ui.spacing_mut().item_spacing.y = 0.;
                        ui.add_space(12.);
                        ui.label(
                            RichText::new(page.destination().0)
                                .font(title_font)
                                .color(p.on_surface),
                        );
                        ui.add_space(8.);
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
                        if !dock_footer {
                            saved_to(ui, t, &p);
                            ui.add_space(12.);
                        }
                        (f.picks, f.menu)
                    });
                (picks, menu) = output.inner;
                // More rows below: fade the last 24 px into the page so the cut reads as scroll.
                let view = output.inner_rect;
                if output.state.clamped_offset().y + view.height() < output.content_size.y - 1. {
                    let fade_rect = egui::Rect::from_min_max(
                        pos2(page_rect.left(), view.bottom() - 24.),
                        pos2(view.right() - scroll_w, view.bottom()),
                    );
                    let mut mesh = egui::Mesh::default();
                    let clear = p.surface_container.gamma_multiply(0.);
                    mesh.colored_vertex(fade_rect.left_top(), clear);
                    mesh.colored_vertex(fade_rect.right_top(), clear);
                    mesh.colored_vertex(fade_rect.right_bottom(), p.surface_container);
                    mesh.colored_vertex(fade_rect.left_bottom(), p.surface_container);
                    mesh.add_triangle(0, 1, 2);
                    mesh.add_triangle(0, 2, 3);
                    ui.painter().add(mesh);
                }
                if dock_footer {
                    let footer =
                        egui::Rect::from_min_max(pos2(full.left(), body.bottom()), full.max);
                    let mut fui = ui.new_child(
                        UiBuilder::new()
                            .max_rect(footer.shrink2(vec2(16., 8.)))
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    saved_to(&mut fui, t, &p);
                }
            });
        if let Some(st) = &mut self.settings {
            st.menu = menu;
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

fn saved_to(ui: &mut Ui, t: Type, p: &Palette) {
    ui.add(
        egui::Label::new(
            RichText::new(format!(
                "Settings file: {}",
                config::config_path().display()
            ))
            .gpui(t.xs())
            .color(p.on_surface_variant),
        )
        .truncate(),
    );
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
    let button_h = material::button_height(ui, f.t);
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
        f.row(ui, &title, |f, ui, stacked| {
            ui.push_id(("binding", n), |ui| {
                let emphasis = if capturing {
                    Emphasis::Tonal
                } else {
                    Emphasis::Outlined
                };
                let button_w = if stacked {
                    f.width
                } else if custom {
                    f.width * 0.36 // Reserve the rest of the value column for Reset.
                } else {
                    f.width * 0.6
                };
                let b = material::button_sized(
                    ui,
                    &label,
                    f.t,
                    f.p,
                    emphasis,
                    button_h,
                    16.,
                    Some(button_w),
                )
                .on_hover_text(format!("{title}: {label}"));
                if b.gained_focus() {
                    b.scroll_to_me(None);
                }
                if b.clicked() {
                    *start_capture = Some((name, b.id));
                }
                if custom {
                    if stacked {
                        ui.add_space(4.);
                    }
                    let r = material::button(ui, "Reset", f.t, f.p, Emphasis::Text)
                        .on_hover_text(format!("Reset {title}"));
                    if r.gained_focus() {
                        r.scroll_to_me(None);
                    }
                    if r.clicked() {
                        rebinds.push((name, None));
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewer::tests::Gui;

    #[test]
    fn rail_focus_is_visible_for_keys_and_not_for_pointer_navigation() {
        let mut gui = Gui::new(vec2(800., 600.), false);
        gui.viewer.open_settings();
        gui.frame(vec![]);
        let out = gui.frame(vec![]);
        let viewing = Gui::control(&out, "Viewing");
        let ring = |out: &egui::FullOutput, center: egui::Pos2| {
            out.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Rect(r)
                    if r.stroke.width == 2. && r.rect.contains(center))
            })
        };
        assert!(!ring(&out, viewing));
        let out = gui.tap(egui::Key::ArrowDown);
        let perf = Gui::control(&out, "Performance");
        assert!(ring(&out, perf));
        assert!(gui.viewer.settings.as_ref().unwrap().page == Page::Performance);
        let out = gui.click(viewing);
        assert!(!ring(&out, viewing));
        assert!(gui.viewer.settings.as_ref().unwrap().page == Page::Viewing);
    }

    #[test]
    fn option_menu_fits_its_labels_and_escape_closes_only_the_menu() {
        for size in [vec2(1280., 840.), vec2(320., 240.)] {
            let mut gui = Gui::new(size, false);
            gui.viewer.open_settings();
            gui.frame(vec![]);
            let out = gui.frame(vec![]);
            let trigger = Gui::control(&out, "Default size: Fit (no upscale)");
            gui.click(trigger);
            let out = gui.frame(vec![]);
            let menu = gui.viewer.settings.as_ref().unwrap().menu.unwrap();
            let ctx = &gui.viewer.ctx;
            let rect = ctx.read_response(menu.popup).unwrap().rect;
            assert!(rect.width() < 200., "{rect:?}");
            assert!(ctx.content_rect().contains_rect(rect), "{rect:?}");
            assert!(rect.contains(Gui::control(&out, "Fit (no upscale)")));
            gui.tap(egui::Key::Escape);
            assert!(gui.viewer.settings.as_ref().unwrap().menu.is_none());
            assert!(gui.viewer.ctx.memory(|m| m.has_focus(menu.trigger)));
            gui.tap(egui::Key::Enter);
            gui.frame(vec![]);
            gui.tap(egui::Key::ArrowDown);
            let out = gui.frame(vec![]);
            let axs = out.platform_output.accesskit_update.unwrap();
            let focused = axs.nodes.iter().find(|(id, _)| *id == axs.focus).unwrap();
            assert_eq!(focused.1.label(), Some("Fit (no upscale)"));
            // The first menu option is already selected. Enter closes the menu
            // and returns focus without writing the same value to disk.
            gui.tap(egui::Key::Enter);
            assert!(gui.viewer.settings.as_ref().unwrap().menu.is_none());
            assert!(gui.viewer.ctx.memory(|m| m.has_focus(menu.trigger)));
            gui.tap(egui::Key::Escape);
            assert!(gui.viewer.settings.is_none());
        }
    }

    fn visible_text(out: &egui::FullOutput, text: &str) -> Option<egui::Rect> {
        out.shapes.iter().find_map(|clipped| {
            let egui::Shape::Text(shape) = &clipped.shape else {
                return None;
            };
            let rect = shape.visual_bounding_rect();
            (shape.galley.text() == text
                && !shape.galley.elided
                && clipped.clip_rect.contains_rect(rect))
            .then_some(rect)
        })
    }

    #[test]
    fn settings_controls_remain_reachable_at_minimum_size_and_large_text() {
        let size = vec2(320., 240.);
        let screen = egui::Rect::from_min_size(pos2(0., 0.), size);
        let mut gui = Gui::new(size, false);
        gui.viewer.font.rem = Some(32.);
        gui.viewer.open_settings();
        gui.frame(vec![]);
        let out = gui.frame(vec![]);
        let title = visible_text(&out, "Settings").unwrap();
        let done = visible_text(&out, "Done").unwrap();
        assert!(screen.contains_rect(title));
        assert!(screen.contains_rect(done));
        assert!(title.right() < done.left());
        assert!(visible_text(&out, "Performance").is_none());
        assert!(screen.contains(Gui::control(&out, "Performance")));
        let trigger = Gui::control(&out, "Default size: Fit (no upscale)");
        assert!(trigger.y > visible_text(&out, "Default size").unwrap().bottom());

        // The bottom preference has to scroll into view, then respond to a click.
        gui.frame(vec![
            egui::Event::PointerMoved(trigger),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Page,
                delta: vec2(0., -6.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        for _ in 0..8 {
            gui.frame(vec![]);
        }
        let out = gui.frame(vec![]);
        let order = Gui::control(&out, "Order: Ascending");
        assert!(screen.contains(order));
        gui.click(order);
        gui.frame(vec![]);
        let menu = gui.viewer.settings.as_ref().unwrap().menu.unwrap();
        let popup = gui.viewer.ctx.read_response(menu.popup).unwrap();
        assert!(screen.contains_rect(popup.rect));
        gui.tap(egui::Key::Escape);
        assert!(gui.viewer.ctx.memory(|m| m.has_focus(menu.trigger)));

        let viewing = gui
            .viewer
            .ctx
            .read_response(rail_id(Page::Viewing))
            .unwrap();
        gui.click(viewing.rect.center());
        for _ in 1..Page::ALL.len() {
            gui.tap(egui::Key::ArrowDown);
        }
        let out = gui.frame(vec![]);
        assert_eq!(gui.viewer.settings.as_ref().unwrap().page, Page::Shortcuts);
        let last = gui
            .viewer
            .ctx
            .read_response(rail_id(Page::Shortcuts))
            .unwrap();
        assert!(last.interact_rect.contains(last.rect.center()), "{last:?}");
        assert!(last.has_focus());
        gui.click(Gui::control(&out, "Done"));
        assert!(gui.viewer.settings.is_none());
    }

    #[test]
    fn automatic_rail_collapse_preserves_both_explicit_preferences() {
        let mut gui = Gui::new(vec2(400., 420.), false);
        gui.viewer.open_settings();
        gui.frame(vec![]);
        let out = gui.frame(vec![]);
        assert!(visible_text(&out, "Performance").is_some());

        gui.viewer.font.rem = Some(32.);
        let out = gui.frame(vec![]);
        assert!(visible_text(&out, "Performance").is_none());
        assert!(!gui.viewer.settings_rail_collapsed);

        gui.viewer.font.rem = None;
        let out = gui.frame(vec![]);
        assert!(visible_text(&out, "Performance").is_some());
        gui.click(Gui::control(&out, "Collapse navigation rail"));

        gui.viewer.font.rem = Some(32.);
        gui.frame(vec![]);
        gui.viewer.font.rem = None;
        let out = gui.frame(vec![]);
        assert!(visible_text(&out, "Performance").is_none());
        gui.click(Gui::control(&out, "Expand navigation rail"));
        let out = gui.frame(vec![]);
        assert!(visible_text(&out, "Performance").is_some());
    }
}
