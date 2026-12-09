//! Settings dialog: Material navigation rail, scrollable preference pages, and key capture.

use super::{SORTS, Viewer, human_size};
use crate::config::{
    self, Boundary, Config, DisplaySize, DockSide, InfoStyle, LaunchView, MemoryAggressiveness,
    OverlayTrigger, ScrollAction, ThemeMode, ToolbarShow,
};
use crate::keys::{self, OpenSettings};
use crate::material::{self, Emphasis};
use crate::palette::{self, Palette};
use gpui_kit::assets::IconName;
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// Background opacity choices in percent (toolbar and floating Information).
const OPACITIES: &[(u8, &str)] = &[(100, "Opaque"), (90, "90%"), (80, "80%"), (70, "70%")];

const FULL_RES_DELAYS: &[(u64, &str)] = &[
    (0, "Only when zooming in"),
    (500, "After 0.5 s on an image"),
    (1000, "After 1 s on an image"),
    (2000, "After 2 s on an image"),
    (5000, "After 5 s on an image"),
];

const SIDES: &[(DockSide, &str)] = &[
    (DockSide::Right, "Right"),
    (DockSide::Left, "Left"),
    (DockSide::Top, "Top"),
    (DockSide::Bottom, "Bottom"),
];

const SIZES: &[(DisplaySize, &str)] = &[
    (DisplaySize::Shrink, "Fit (no upscale)"),
    (DisplaySize::Fit, "Fit"),
    (DisplaySize::FitWidth, "Fit width"),
    (DisplaySize::FitHeight, "Fit height"),
    (DisplaySize::Fill, "Fill"),
    (DisplaySize::Actual, "100%"),
];

/// `toggle_info` -> `Toggle info`
pub(super) fn action_label(name: &str) -> String {
    let s = name.replace('_', " ");
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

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

    fn destination(self) -> (&'static str, IconName) {
        match self {
            Self::Viewing => ("Viewing", IconName::Frame),
            Self::Performance => ("Performance", IconName::Cpu),
            Self::Appearance => ("Appearance", IconName::Palette),
            Self::Interface => ("Interface", IconName::LayoutDashboard),
            Self::Shortcuts => ("Shortcuts", IconName::Keyboard),
        }
    }
}

pub(super) struct SettingsState {
    page: Page,
    /// Action being rebound and the button to return focus to afterward.
    pub(super) capture: Option<(&'static str, FocusHandle)>,
    focus: FocusHandle,
    done_focus: FocusHandle,
    rail_toggle_focus: FocusHandle,
    rail_focus: [FocusHandle; Page::ALL.len()],
    rail_scroll: ScrollHandle,
    scroll: ScrollHandle,
}

impl SettingsState {
    fn select(&mut self, page: Page, window: &mut Window, cx: &mut Context<Viewer>) {
        self.capture = None;
        if self.page != page {
            self.page = page;
            self.scroll = ScrollHandle::new();
        }
        self.rail_scroll.scroll_to_item(page as usize);
        window.focus(&self.rail_focus[page as usize], cx);
        cx.notify();
    }
}

/// Stack the label above controls when the rail leaves less room for a two-column row.
fn settings_row(title: &str, p: &Palette, compact: bool) -> Div {
    let label = div().text_color(p.on_surface).child(title.to_owned());
    if compact {
        v_flex().items_start().gap_1().py_1().child(label)
    } else {
        h_flex()
            .min_h(px(48.))
            .gap_4()
            .flex_wrap()
            .justify_between()
            .items_center()
            .child(label.flex_1().min_w(px(140.)))
    }
}

struct Form<'a> {
    p: &'a Palette,
    window: &'a mut Window,
    scroll: &'a ScrollHandle,
    compact: bool,
}

impl Form<'_> {
    /// A settings row whose menu button lists mutually exclusive options; picking one writes
    /// `section.key`.
    fn choice_row<T: Copy + PartialEq + serde::Serialize + 'static>(
        &mut self,
        title: &'static str,
        path: [&'static str; 2],
        cur: T,
        opts: &'static [(T, &'static str)],
        set: fn(&mut Config, T),
        cx: &mut Context<Viewer>,
    ) -> Div {
        // A value typed into the file that the menu doesn't offer.
        let current = opts.iter().find(|o| o.0 == cur).map_or("Custom", |o| o.1);
        let viewer = cx.entity();
        let id = SharedString::from(format!("{}.{}", path[0], path[1]));
        let focus = self.focus((ElementId::from("setting-focus"), id.clone()), cx);
        let trigger = material::button(id, self.p, Emphasis::Outlined, cx)
            .track_focus(&focus)
            .max_w_full()
            .label(current)
            .dropdown_caret(true)
            .accessibility_label(format!("{title}: {current}"));
        let anchor = if self.compact {
            Anchor::TopLeft
        } else {
            Anchor::TopRight
        };
        let row = settings_row(title, self.p, self.compact).child(
            trigger.dropdown_menu_with_anchor(anchor, move |menu, _, _| {
                opts.iter()
                    .fold(menu.min_w(px(200.)), |menu, &(val, label)| {
                        // Entity handles are cheap refcounts; each item's handler owns one.
                        let viewer = viewer.clone();
                        menu.item(PopupMenuItem::new(label).checked(val == cur).on_click(
                            move |_, _, cx| {
                                let edit = (
                                    vec![path[0].to_string(), path[1].to_string()],
                                    config::item(&val),
                                );
                                viewer.update(cx, |v, cx| v.save(vec![edit], |c| set(c, val), cx));
                            },
                        ))
                    })
            }),
        );
        self.reveal_focused_row(row, focus.is_focused(self.window))
    }

    fn focus(&mut self, id: impl Into<ElementId>, cx: &mut App) -> FocusHandle {
        self.window
            .use_keyed_state(id, cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone()
    }

    fn reveal_focused_row(&self, row: Div, focused: bool) -> Div {
        if !focused || !self.window.last_input_was_keyboard() {
            return row;
        }
        // Row bounds are only known after layout. Reveal a Tab target without altering
        // pointer scrolling or capturing bounds for every other row.
        let scroll = self.scroll.clone();
        row.on_children_prepainted(move |children, window, _| {
            let Some(first) = children.first() else {
                return;
            };
            let (top, bottom) = children
                .iter()
                .fold((first.top(), first.bottom()), |(top, bottom), child| {
                    (top.min(child.top()), bottom.max(child.bottom()))
                });
            let viewport = scroll.bounds();
            if viewport.size.height <= px(0.) {
                return;
            }
            let delta = if top < viewport.top() || bottom - top > viewport.size.height {
                viewport.top() - top
            } else if bottom > viewport.bottom() {
                viewport.bottom() - bottom
            } else {
                return;
            };
            let mut offset = scroll.offset();
            offset.y += delta;
            if delta.abs() > px(0.5) {
                scroll.set_offset(offset);
                window.refresh();
            }
        })
    }

    fn heading(&self, title: &'static str) -> Div {
        material::section(title, self.p).pb_1()
    }

    fn detail(&self, text: impl Into<SharedString>) -> Div {
        div()
            .text_xs()
            .text_color(self.p.on_surface_variant)
            .child(text.into())
    }
}

impl Viewer {
    pub(super) fn on_open_settings(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette = None;
        let mut settings = SettingsState {
            page: Page::default(),
            capture: None,
            focus: cx.focus_handle(),
            rail_toggle_focus: cx.focus_handle(),
            done_focus: cx.focus_handle(),
            rail_focus: std::array::from_fn(|_| cx.focus_handle()),
            rail_scroll: ScrollHandle::new(),
            scroll: ScrollHandle::new(),
        };
        settings.select(Page::default(), window, cx);
        self.settings = Some(settings);
    }

    /// Change one key binding (`None` resets it to the default) and persist it.
    fn rebind(&mut self, name: &'static str, keys: Option<Vec<String>>, cx: &mut Context<Self>) {
        let edit = (
            vec!["keys".to_string(), name.to_string()],
            keys.as_ref().and_then(config::item),
        );
        self.save(
            vec![edit],
            |c| match keys {
                Some(k) => {
                    c.keys.insert(name.to_string(), k);
                }
                None => {
                    c.keys.remove(name);
                }
            },
            cx,
        );
    }

    /// Keep tab traversal in the dialog; arrow keys move between rail destinations.
    pub(super) fn settings_key_down(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(st) = &mut self.settings else {
            return false;
        };
        let ks = &e.keystroke;
        if let Some((name, focus)) = st.capture.take() {
            if ks.key != "escape" {
                self.rebind(name, Some(vec![ks.unparse(OperatingSystem::Linux)]), cx);
            }
            window.focus(&focus, cx);
            cx.stop_propagation();
            cx.notify();
            return true;
        }
        if ks.modifiers.control || ks.modifiers.alt || ks.modifiers.platform {
            return true;
        }
        match ks.key.as_str() {
            "tab" => {
                if ks.modifiers.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                if !st.focus.contains_focused(window, cx) {
                    let target = if ks.modifiers.shift {
                        &st.done_focus
                    } else {
                        &st.rail_toggle_focus
                    };
                    window.focus(target, cx);
                }
                if let Some(index) = st.rail_focus.iter().position(|f| f.is_focused(window)) {
                    st.rail_scroll.scroll_to_item(index);
                    cx.notify();
                } else if st.rail_toggle_focus.is_focused(window) {
                    st.rail_scroll.set_offset(Point::default());
                    cx.notify();
                }
                window.prevent_default();
                cx.stop_propagation();
            }
            "up" | "down" if !ks.modifiers.shift => {
                if let Some(index) = st.rail_focus.iter().position(|f| f.is_focused(window)) {
                    let page = if ks.key == "up" {
                        Page::ALL[index.saturating_sub(1)]
                    } else {
                        Page::ALL[(index + 1).min(Page::ALL.len() - 1)]
                    };
                    st.select(page, window, cx);
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
        true
    }

    pub(super) fn render_settings(
        &self,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let st = self.settings.as_ref()?;
        let compact = window.viewport_size().width < px(600.);
        let collapsed = self.settings_rail_collapsed;
        let (toggle_label, toggle_icon) = if collapsed {
            ("Expand navigation rail", IconName::PanelLeftOpen)
        } else {
            ("Collapse navigation rail", IconName::PanelLeftClose)
        };
        let toggle = material::icon_button(
            "settings-rail-toggle",
            toggle_label,
            toggle_icon,
            p,
            false,
            cx,
        )
        .aria_expanded(!collapsed)
        .track_focus(&st.rail_toggle_focus)
        .on_click(cx.listener(|v, _, window, cx| {
            if let Some(st) = &mut v.settings {
                st.capture = None;
                v.settings_rail_collapsed = !v.settings_rail_collapsed;
                st.rail_scroll.scroll_to_item(st.page as usize);
                window.focus(&st.rail_toggle_focus, cx);
                cx.notify();
            }
        }));
        let (title, _) = st.page.destination();
        let rail = v_flex()
            .id("settings-rail")
            .role(gpui_kit::accesskit::Role::Navigation)
            .aria_label("Settings pages")
            .flex_none()
            .w(if collapsed { px(64.) } else { px(88.) })
            .min_h_0()
            .child(h_flex().flex_none().justify_center().pt_2().child(toggle))
            .child(
                v_flex()
                    .id("settings-destinations")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&st.rail_scroll)
                    .px_1()
                    .py_2()
                    .children(Page::ALL.map(|page| {
                        let (label, icon) = page.destination();
                        material::rail_button(
                            ("settings-destination", page as usize),
                            label,
                            icon,
                            p,
                            page == st.page,
                            collapsed,
                            cx,
                        )
                        .track_focus(&st.rail_focus[page as usize])
                        .on_click(cx.listener(move |v, _, window, cx| {
                            if let Some(st) = &mut v.settings {
                                st.select(page, window, cx);
                            }
                        }))
                    })),
            );
        let mut form = Form {
            p,
            compact,
            window,
            scroll: &st.scroll,
        };
        let content = match st.page {
            Page::Viewing => self.viewing_settings(&mut form, cx),
            Page::Performance => self.performance_settings(&mut form, cx),
            Page::Appearance => self.appearance_settings(&mut form, cx),
            Page::Interface => self.interface_settings(&mut form, cx),
            Page::Shortcuts => self.shortcut_settings(&mut form, st, cx),
        };
        let card = material::dialog(p)
            .id("settings")
            .role(gpui_kit::accesskit::Role::Dialog)
            .aria_label("Settings")
            .track_focus(&st.focus)
            .tab_stop(false)
            .flex()
            .flex_col()
            .w(px(800.))
            .h(px(640.))
            .max_w_full()
            .max_h_full()
            .p_0()
            .text_sm()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .justify_between()
                    .px_4()
                    .py_2()
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Settings"),
                    )
                    .child(
                        material::button("done-settings", p, Emphasis::Filled, cx)
                            .label("Done")
                            .track_focus(&st.done_focus)
                            .tab_index(1)
                            .on_click(cx.listener(|v, _, window, cx| {
                                v.settings = None;
                                window.focus(&v.focus, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .border_y_1()
                    .border_color(p.outline_variant)
                    .child(rail)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .bg(p.surface_container)
                            .child(
                                div()
                                    .flex_none()
                                    .px(if compact { px(12.) } else { px(24.) })
                                    .pt_3()
                                    .pb_2()
                                    .text_xl()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(title),
                            )
                            .child(
                                v_flex()
                                    .id(("settings-page", st.page as usize))
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .track_scroll(&st.scroll)
                                    .px(if compact { px(12.) } else { px(24.) })
                                    .pb_4()
                                    .child(content),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .px_4()
                    .py_2()
                    .text_xs()
                    .text_color(p.on_surface_variant)
                    .truncate()
                    .child(format!("Saved to {}", config::config_path().display())),
            );
        Some(
            div()
                .id("settings-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .bg(p.shadow.opacity(0.45))
                .flex()
                .justify_center()
                .items_center()
                .p(if compact { px(8.) } else { px(24.) })
                .on_click(cx.listener(|v, _, window, cx| {
                    v.settings = None;
                    window.focus(&v.focus, cx);
                    cx.notify();
                }))
                .child(card),
        )
    }

    fn viewing_settings(&self, f: &mut Form<'_>, cx: &mut Context<Self>) -> Div {
        let c = &self.cfg;
        v_flex()
            .child(f.choice_row(
                "Default size",
                ["view", "default_size"],
                c.view.default_size,
                SIZES,
                |c, v| c.view.default_size = v,
                cx,
            ))
            .child(f.choice_row(
                "Open folders and archives in",
                ["general", "launch_view"],
                c.general.launch_view,
                &[
                    (LaunchView::Image, "Image view"),
                    (LaunchView::Gallery, "Gallery"),
                ],
                |c, v| c.general.launch_view = v,
                cx,
            ))
            .child(f.choice_row(
                "Full resolution",
                ["view", "full_resolution_delay_ms"],
                c.view.full_resolution_delay_ms,
                FULL_RES_DELAYS,
                |c, v| c.view.full_resolution_delay_ms = v,
                cx,
            ))
            .child(f.choice_row(
                "Mouse wheel",
                ["navigation", "scroll_action"],
                c.navigation.scroll_action,
                &[
                    (ScrollAction::Zoom, "Zoom"),
                    (ScrollAction::Navigate, "Next / previous"),
                ],
                |c, v| c.navigation.scroll_action = v,
                cx,
            ))
            .child(f.choice_row(
                "At folder end",
                ["navigation", "folder_boundary"],
                c.navigation.folder_boundary,
                &[
                    (Boundary::NextFolder, "Go to next folder"),
                    (Boundary::Wrap, "Repeat this folder"),
                    (Boundary::Stop, "Stop"),
                ],
                |c, v| c.navigation.folder_boundary = v,
                cx,
            ))
            .child(f.choice_row(
                "Sort by",
                ["general", "sort_by"],
                c.general.sort_by,
                SORTS,
                |c, v| c.general.sort_by = v,
                cx,
            ))
            .child(f.choice_row(
                "Order",
                ["general", "sort_descending"],
                c.general.sort_descending,
                &[(false, "Ascending"), (true, "Descending")],
                |c, v| c.general.sort_descending = v,
                cx,
            ))
    }

    fn performance_settings(&self, f: &mut Form<'_>, cx: &mut Context<Self>) -> Div {
        let c = &self.cfg;
        v_flex()
            .child(f.choice_row(
                "Memory aggressiveness",
                ["performance", "memory_aggressiveness"],
                c.performance.memory_aggressiveness,
                &[
                    (MemoryAggressiveness::Low, "Low — save RAM"),
                    (MemoryAggressiveness::Balanced, "Balanced"),
                    (MemoryAggressiveness::High, "High — preload more"),
                ],
                |c, v| c.performance.memory_aggressiveness = v,
                cx,
            ))
            .child(f.detail(format!(
                "{} image cache · {} thumbnails · {} ahead / {} behind",
                human_size(self.memory.image_bytes as u64),
                human_size(self.memory.thumb_bytes as u64),
                self.memory.ahead,
                self.memory.behind,
            )))
    }

    fn appearance_settings(&self, f: &mut Form<'_>, cx: &mut Context<Self>) -> Div {
        let c = &self.cfg;
        let has_light = palette::has_light_variant(&c.theme.source);
        v_flex()
            .child(
                f.choice_row(
                    "Color scheme",
                    ["theme", "source"],
                    palette::SCHEMES
                        .iter()
                        .find(|s| s.0 == c.theme.source)
                        .map_or("noctalia", |s| s.0),
                    palette::SCHEMES,
                    |c, v| c.theme.source = v.to_string(),
                    cx,
                ),
            )
            .when(has_light, |d| {
                d.child(f.choice_row(
                    "Mode",
                    ["theme", "mode"],
                    c.theme.mode,
                    &[
                        (ThemeMode::Auto, "Follow system"),
                        (ThemeMode::Dark, "Dark"),
                        (ThemeMode::Light, "Light"),
                    ],
                    |c, v| c.theme.mode = v,
                    cx,
                ))
            })
            .when(!has_light, |d| {
                d.child(f.detail("This color scheme is dark-only."))
            })
    }

    fn interface_settings(&self, f: &mut Form<'_>, cx: &mut Context<Self>) -> Div {
        let c = &self.cfg;
        v_flex()
            .child(f.heading("Toolbar"))
            .child(f.choice_row(
                "Show",
                ["toolbar", "show"],
                c.toolbar.show,
                &[
                    (ToolbarShow::Mouse, "When the mouse moves"),
                    (ToolbarShow::Always, "Always"),
                    (ToolbarShow::Key, "Hidden, toggle with key"),
                ],
                |c, v| c.toolbar.show = v,
                cx,
            ))
            .child(f.choice_row(
                "Opacity",
                ["toolbar", "opacity"],
                c.toolbar.opacity,
                OPACITIES,
                |c, v| c.toolbar.opacity = v,
                cx,
            ))
            .child(
                f.heading("Information")
                    .mt_3()
                    .pt_3()
                    .border_t_1()
                    .border_color(f.p.outline_variant),
            )
            .child(f.choice_row(
                "Show",
                ["overlay", "trigger"],
                c.overlay.trigger,
                &[
                    (OverlayTrigger::Toggle, "Toggle with key"),
                    (OverlayTrigger::Mouse, "On mouse movement"),
                    (OverlayTrigger::Hold, "While key is held"),
                ],
                |c, v| c.overlay.trigger = v,
                cx,
            ))
            .child(f.choice_row(
                "Display as",
                ["overlay", "style"],
                c.overlay.style,
                &[
                    (InfoStyle::Panel, "Side panel"),
                    (InfoStyle::Floating, "Floating card"),
                ],
                |c, v| c.overlay.style = v,
                cx,
            ))
            .when(c.overlay.style == InfoStyle::Floating, |d| {
                d.child(f.choice_row(
                    "Card opacity",
                    ["overlay", "floating_opacity"],
                    c.overlay.floating_opacity,
                    OPACITIES,
                    |c, v| c.overlay.floating_opacity = v,
                    cx,
                ))
            })
            .when(c.overlay.style == InfoStyle::Panel, |d| {
                d.child(f.choice_row(
                    "Panel in wide windows",
                    ["overlay", "landscape_position"],
                    c.overlay.landscape_position,
                    SIDES,
                    |c, v| c.overlay.landscape_position = v,
                    cx,
                ))
                .child(f.choice_row(
                    "Panel in tall windows",
                    ["overlay", "portrait_position"],
                    c.overlay.portrait_position,
                    SIDES,
                    |c, v| c.overlay.portrait_position = v,
                    cx,
                ))
            })
    }

    fn shortcut_settings(
        &self,
        f: &mut Form<'_>,
        st: &SettingsState,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut rows = v_flex().child(
            f.detail("Select a binding, then press the new key. Reset restores the defaults.")
                .pb_2(),
        );
        for (n, (name, _)) in keys::default_keys().into_iter().enumerate() {
            let capturing = st
                .capture
                .as_ref()
                .is_some_and(|(action, _)| *action == name);
            let bound = keys::keys_for(&self.cfg, name).join("  ");
            let label = if capturing {
                "Press a key… (Esc cancels)".into()
            } else if bound.is_empty() {
                "Unbound".into()
            } else {
                bound
            };
            let reset_focus = self
                .cfg
                .keys
                .contains_key(name)
                .then(|| f.focus(("reset-focus", n), cx));
            let reset = reset_focus.as_ref().map(|focus| {
                material::button(("reset", n), f.p, Emphasis::Text, cx)
                    .track_focus(focus)
                    .label("Reset")
                    .accessibility_label(format!("Reset {}", action_label(name)))
                    .on_click(cx.listener(move |v, _, _, cx| v.rebind(name, None, cx)))
            });
            let focus = f.focus(("binding-focus", n), cx);
            let focused = focus.is_focused(f.window)
                || reset_focus
                    .as_ref()
                    .is_some_and(|focus| focus.is_focused(f.window));
            let bind = material::button(
                ("bind", n),
                f.p,
                if capturing {
                    Emphasis::Tonal
                } else {
                    Emphasis::Outlined
                },
                cx,
            )
            .track_focus(&focus)
            .accessibility_label(format!("{}: {label}", action_label(name)))
            .max_w_full()
            .label(label)
            .on_click(cx.listener(move |v, _, window, cx| {
                if let Some(st) = &mut v.settings {
                    st.capture = Some((name, focus.clone()));
                    window.focus(&st.focus, cx);
                    cx.notify();
                }
            }));
            let row = settings_row(&action_label(name), f.p, f.compact).child(
                h_flex()
                    .flex_wrap()
                    .max_w_full()
                    .gap_1()
                    .children(reset)
                    .child(bind),
            );
            rows = rows.child(f.reveal_focused_row(row, focused));
        }
        rows
    }
}
