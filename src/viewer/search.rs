//! Editable Jump to file. The UI owns focus and selection; a single pool job ranks an
//! immutable listing, reusing its normalized names until that listing changes.

use super::{Msg, Viewer};
use crate::material::{self, Icon};
use crate::theme::{GpuiText, Palette, Type, fade};
use eframe::egui::{
    self, Align, Align2, CornerRadius, Frame, Id, Key, LayerId, Layout, Margin, Modifiers, Order,
    RichText, Sense, Stroke, UiBuilder, vec2,
};
use rapidimg_core::ui::{PALETTE_ROWS, SearchIndex};
use std::sync::Arc;

fn editor_id() -> Id {
    Id::unique("jump-editor")
}

#[derive(Default, PartialEq, Eq)]
enum Ranking {
    #[default]
    Ready,
    Queued,
    Running,
}

pub(super) struct Search {
    session: u64,
    query: String,
    matches: Vec<usize>,
    selected: usize,
    reveal: bool,
    focus_editor: bool,
    pub(super) composing: bool,
    ranking: Ranking,
}

impl Viewer {
    pub(super) fn open_palette(&mut self) {
        self.matcher.reset();
        self.leave_controls();
        self.close_tile_size();
        self.tree.focused = false;
        egui::text_edit::TextEditState::default().store(&self.ctx, editor_id());
        self.palette = Some(Search {
            session: self.search_revision.wrapping_add(1),
            query: String::new(),
            matches: Vec::new(),
            selected: 0,
            reveal: true,
            focus_editor: true,
            composing: false,
            ranking: Ranking::Ready,
        });
        self.refresh_search();
    }

    /// The active editor's clipboard destination. A reply for a closed search is discarded.
    pub(crate) fn search_clipboard_session(&self) -> Option<u64> {
        self.palette.as_ref().and_then(|s| {
            (s.focus_editor || self.ctx.memory(|m| m.has_focus(editor_id()))).then_some(s.session)
        })
    }

    pub(super) fn search_listing_changed(&mut self) {
        self.search_index = None;
        self.refresh_search();
    }

    fn refresh_search(&mut self) {
        let Some(search) = &mut self.palette else {
            return;
        };
        self.search_revision = self.search_revision.wrapping_add(1);
        search.matches.clear();
        search.selected = 0;
        search.reveal = true;
        if search.query.is_empty() {
            search
                .matches
                .extend(0..self.entries.len().min(PALETTE_ROWS));
            search.ranking = Ranking::Ready;
        } else {
            search.ranking = Ranking::Queued;
            self.start_search();
        }
        self.ctx.request_repaint();
    }

    fn start_search(&mut self) {
        let Some(search) = &mut self.palette else {
            return;
        };
        if self.search_busy || search.ranking != Ranking::Queued {
            return;
        }
        self.search_busy = true;
        search.ranking = Ranking::Running;
        let revision = self.search_revision;
        let entries = Arc::clone(&self.entries);
        let index = Arc::clone(self.search_index.get_or_insert_with(Arc::default));
        // The query snapshot must outlive this UI frame while the pool ranks it.
        let query = search.query.clone();
        let tx = self.tx.clone();
        self.pool.spawn(move || {
            let index =
                index.get_or_init(|| SearchIndex::new(entries.iter().map(|e| e.name.as_str())));
            tx.send(Msg::Search {
                revision,
                matches: index.matches(&query),
            });
        });
    }

    pub(super) fn search_ranked(&mut self, revision: u64, matches: Vec<usize>) {
        self.search_busy = false;
        if revision == self.search_revision
            && let Some(search) = &mut self.palette
        {
            search.matches = matches;
            search.ranking = Ranking::Ready;
            search.reveal = true;
        }
        // Only the latest queued query runs; typing does not saturate the decode pool.
        self.start_search();
    }

    pub(super) fn render_palette(&mut self, ctx: &egui::Context, p: &Palette, t: Type) {
        let Some(search) = &mut self.palette else {
            return;
        };
        let width = 560f32.min(self.viewport.x - 24.);
        let id = Id::unique("jump-palette");
        let editor = editor_id();
        let entry_h = t.line(&t.base()).max(40.);
        let modal = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0., 40.)))
            .backdrop_color(fade(p.shadow, 0.35))
            .frame(material::dialog(p).inner_margin(Margin::same(12)))
            .show(ctx, |ui| {
                ui.set_width(width - 24.);
                ui.spacing_mut().item_spacing.y = 8.;
                if search.focus_editor && ui.is_enabled() && !ui.is_sizing_pass() {
                    ui.memory_mut(|m| m.request_focus(editor));
                    search.focus_editor = false;
                }
                let (up, down, enter) = if ui.memory(|m| m.has_focus(editor)) && !search.composing {
                    ui.input_mut(|i| {
                        // The same Enter may have committed IME text; it must not open a result.
                        let commit = i
                            .events
                            .iter()
                            .any(|e| matches!(e, egui::Event::Ime(egui::ImeEvent::Commit(_))));
                        (
                            i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp),
                            i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown),
                            i.consume_key(Modifiers::NONE, Key::Enter) && !commit,
                        )
                    })
                } else {
                    (0, 0, false)
                };
                let mut close = false;
                let mut changed = false;
                Frame::new()
                    .fill(p.surface_container_highest)
                    .corner_radius(CornerRadius::same(255))
                    .stroke(Stroke::new(
                        2.,
                        if ui.memory(|m| m.has_focus(editor)) {
                            p.primary
                        } else {
                            p.outline_variant
                        },
                    ))
                    .inner_margin(Margin {
                        left: 16,
                        right: 4,
                        top: 4,
                        bottom: 4,
                    })
                    .show(ui, |ui| {
                        let size = ui.available_width();
                        ui.allocate_ui_with_layout(
                            vec2(size, entry_h),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 8.;
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(16., entry_h), Sense::hover());
                                self.icons
                                    .paint(ui, Icon::Search, r, 16., p.on_surface_variant);
                                let input_w = ui.available_width() - 36. - 8.;
                                let r = ui.add(
                                    egui::TextEdit::singleline(&mut search.query)
                                        .id(editor)
                                        .hint_text(
                                            RichText::new("Jump to file…")
                                                .gpui(t.base())
                                                .color(p.on_surface_variant),
                                        )
                                        .font(t.base())
                                        .align(egui::Align2::LEFT_CENTER)
                                        .desired_width(input_w)
                                        .min_size(vec2(input_w, entry_h))
                                        .margin(Margin::ZERO)
                                        .frame(Frame::NONE)
                                        .return_key(None),
                                );
                                changed = r.changed();
                                if r.has_focus() {
                                    ui.memory_mut(|m| {
                                        m.set_focus_lock_filter(
                                            editor,
                                            egui::EventFilter {
                                                horizontal_arrows: true,
                                                vertical_arrows: true,
                                                escape: true,
                                                ..Default::default()
                                            },
                                        )
                                    });
                                }
                                ui.ctx().accesskit_node_builder(editor, |node| {
                                    node.set_role(egui::Role::SearchInput);
                                    node.set_label("Jump to file");
                                });
                                close = material::icon_button(
                                    ui,
                                    &mut self.icons,
                                    Icon::Close,
                                    "Close search",
                                    p,
                                    false,
                                )
                                .clicked();
                            },
                        );
                    });
                if !changed && (up > 0 || down > 0) {
                    search.selected = search
                        .selected
                        .saturating_sub(up)
                        .saturating_add(down)
                        .min(search.matches.len().saturating_sub(1));
                    search.reveal = true;
                }
                let max_h = (self.viewport.y - 40. - 16. - 60. - entry_h).max(32.);
                let mut list = egui::ScrollArea::vertical()
                    .id_salt("search-results")
                    .max_height(max_h)
                    .min_scrolled_height(max_h.min(64.));
                if changed || (search.reveal && search.selected == 0) {
                    list = list.vertical_scroll_offset(0.);
                }
                let mut pick = (!changed && enter)
                    .then(|| search.matches.get(search.selected).copied())
                    .flatten();
                let list = list.show(ui, |ui| {
                    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
                        node.set_role(egui::Role::ListBox);
                        node.set_label("Matching files");
                    });
                    ui.spacing_mut().item_spacing.y = 4.;
                    if changed || search.matches.is_empty() {
                        let status = if changed || search.ranking != Ranking::Ready {
                            "Searching…"
                        } else if self.entries.is_empty() {
                            "No files in this source"
                        } else {
                            "No matching files"
                        };
                        Frame::new()
                            .inner_margin(Margin::symmetric(16, 12))
                            .show(ui, |ui| {
                                let label = ui.label(
                                    RichText::new(status)
                                        .gpui(t.sm())
                                        .color(p.on_surface_variant),
                                );
                                ui.ctx().accesskit_node_builder(label.id, |node| {
                                    node.set_role(egui::Role::Status)
                                });
                            });
                        return;
                    }
                    for (row, &index) in search.matches.iter().enumerate() {
                        let name = &self.entries[index].name;
                        // The editor owns keyboard focus; arrows move a single active result.
                        let (rect, r) = ui.allocate_exact_size(
                            vec2(ui.available_width(), t.line(&t.base()) + 16.),
                            Sense::CLICK,
                        );
                        let selected = row == search.selected;
                        let (bg, fg) = if selected {
                            (p.secondary_container, p.on_secondary_container)
                        } else if r.hovered() {
                            (p.hover, p.on_hover)
                        } else {
                            (egui::Color32::TRANSPARENT, p.on_surface)
                        };
                        ui.painter().rect_filled(rect, 12., bg);
                        let mut label = ui.new_child(
                            UiBuilder::new()
                                .max_rect(rect.shrink2(vec2(16., 0.)))
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        super::render::truncated(&mut label, name, t.base(), fg);
                        r.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::Role::ListBoxOption,
                                true,
                                selected,
                                name,
                            )
                        });
                        if selected {
                            if search.reveal && row != 0 {
                                r.scroll_to_me(None);
                            }
                            ui.ctx().accesskit_node_builder(editor, |node| {
                                node.set_active_descendant(r.id.accesskit_id())
                            });
                        }
                        if r.clicked() {
                            pick = Some(index);
                        }
                    }
                });
                search.reveal = false;
                let grew = list.inner_rect.height() + 0.5 < list.content_size.y.min(max_h);
                (close, pick, changed, grew)
            });
        let (close, pick, changed, grew) = modal.inner;
        if grew && let Some(mut area) = egui::AreaState::load(ctx, id) {
            area.size = area.size.map(|s| vec2(s.x, self.viewport.y));
            ctx.memory_mut(|m| {
                m.areas_mut()
                    .set_state(LayerId::new(Order::Foreground, id), area)
            });
            ctx.request_discard("search results grew");
        }
        if let Some(index) = pick {
            self.palette = None;
            if self.gallery {
                self.set_gallery(false);
            }
            self.set_index(index);
            ctx.request_repaint();
        } else if close || modal.backdrop_response.clicked() {
            self.palette = None;
            ctx.request_repaint();
        } else if changed {
            self.refresh_search();
        }
    }
}
