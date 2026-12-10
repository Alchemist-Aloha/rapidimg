//! Gallery folder tree: a side panel listing folders and archives under
//! [`source::tree_root`], with the open location's ancestors expanded. Each folder is listed
//! on the decode pool when first expanded (`Msg::Tree`); collapsing drops the listing so the
//! next expand is fresh. Same behavior as the GPUI frontend's `viewer/tree.rs`.

use super::{Msg, Viewer};
use crate::keys::Keystroke;
use crate::material::{self, Icon};
use crate::theme::GpuiText;
use crate::theme::{Palette, Type, Weight};
use eframe::egui::{
    self, Align, Color32, Id, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder, pos2, vec2,
};
use rapidimg_core::source::{self, Node};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// One visible line of the tree.
struct Row {
    path: PathBuf,
    name: String,
    depth: usize,
    archive: bool,
    expanded: bool,
    /// Not known to be empty (an unlisted folder may still have children).
    expandable: bool,
}

/// Folder tree state; rows are rebuilt only when a listing or expansion changes.
pub(super) struct FolderTree {
    /// Panel shown in the gallery (this session only).
    pub(super) open: bool,
    /// Keyboard focus is in the tree (GPUI's tree focus handle).
    pub(super) focused: bool,
    cursor: Option<usize>,
    root: Option<PathBuf>,
    children: HashMap<PathBuf, Vec<Node>>,
    pending: HashSet<PathBuf>,
    expanded: HashSet<PathBuf>,
    /// The location last revealed; opening another one re-expands its ancestors.
    revealed: Option<PathBuf>,
    rows: Vec<Row>,
    /// Row to scroll to and how (`true`: center, as for the active location).
    scroll_to: Option<(usize, bool)>,
    scroll_to_active: bool,
}

impl Default for FolderTree {
    fn default() -> Self {
        Self {
            open: true,
            focused: false,
            cursor: None,
            root: None,
            children: HashMap::new(),
            pending: HashSet::new(),
            expanded: HashSet::new(),
            revealed: None,
            rows: Vec::new(),
            scroll_to: None,
            scroll_to_active: false,
        }
    }
}

impl FolderTree {
    fn rebuild(&mut self, active: &Path) {
        let mut rows = Vec::new();
        if let Some(root) = &self.root {
            let name = root.file_name().map_or_else(
                || root.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            self.walk(root, name, 0, false, &mut rows);
        }
        self.rows = rows;
        if let Some(cur) = self.cursor {
            self.cursor = (!self.rows.is_empty()).then(|| cur.min(self.rows.len() - 1));
        }
        if self.scroll_to_active
            && let Some(i) = self.rows.iter().position(|r| r.path == active)
        {
            self.scroll_to_active = false;
            self.scroll_to = Some((i, true));
        }
    }

    fn walk(&self, path: &Path, name: String, depth: usize, archive: bool, rows: &mut Vec<Row>) {
        let expanded = !archive && self.expanded.contains(path);
        let kids = self.children.get(path);
        rows.push(Row {
            path: path.to_path_buf(),
            name,
            depth,
            archive,
            expanded,
            expandable: !archive && kids.is_none_or(|k| !k.is_empty()),
        });
        if expanded && let Some(kids) = kids {
            for k in kids {
                let name = k
                    .path
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                self.walk(&k.path, name, depth + 1, k.archive, rows);
            }
        }
    }
}

impl Viewer {
    /// Expand the open location's ancestors (and the location itself, unless it is an
    /// archive) once per newly opened location, and scroll it into view.
    pub(super) fn reveal_in_tree(&mut self) {
        let loc = self.source.location().to_path_buf();
        if self.tree.revealed.as_ref() == Some(&loc) {
            return;
        }
        let root = source::tree_root(&loc);
        let archive = self.source.is_archive();
        for a in loc.ancestors().take_while(|a| a.starts_with(&root)) {
            if a != loc || !archive {
                self.tree.expanded.insert(a.to_path_buf());
                self.list_tree(a);
            }
        }
        self.tree.root = Some(root);
        self.tree.revealed = Some(loc);
        self.tree.scroll_to_active = true;
        self.tree.rebuild(self.source.location());
    }

    /// Forget every listing (e.g. archives were switched on or off) and reveal again.
    pub(super) fn reset_tree(&mut self) {
        self.tree.cursor = None;
        self.tree.root = None;
        self.tree.children.clear();
        self.tree.pending.clear();
        self.tree.expanded.clear();
        self.tree.revealed = None;
        self.tree.rows.clear();
        self.tree.scroll_to_active = false;
        self.reveal_in_tree();
    }

    fn list_tree(&mut self, dir: &Path) {
        if self.tree.children.contains_key(dir) || !self.tree.pending.insert(dir.to_path_buf()) {
            return;
        }
        let (tx, dir) = (self.tx.clone(), dir.to_path_buf());
        let archives = self.cfg.general.include_archives;
        self.pool.spawn(move || {
            let children = source::tree_children(&dir, archives).unwrap_or_else(|e| {
                log::warn!("listing folder {} for the tree: {e}", dir.display());
                Vec::new()
            });
            tx.send(Msg::Tree { dir, children });
        });
    }

    pub(super) fn tree_listed(&mut self, dir: PathBuf, children: Vec<Node>) {
        // A collapse while listing dropped the request; keep the tree as the user left it.
        if !self.tree.pending.remove(&dir) {
            return;
        }
        self.tree.children.insert(dir, children);
        self.tree.rebuild(self.source.location());
    }

    fn toggle_tree(&mut self, path: &Path) {
        if self.tree.expanded.remove(path) {
            self.tree.children.remove(path);
            self.tree.pending.remove(path);
        } else {
            self.tree.expanded.insert(path.to_path_buf());
            self.list_tree(path);
        }
        self.tree.rebuild(self.source.location());
    }

    /// Keys while the tree has focus; true when handled (GPUI's `stop_propagation`).
    pub(super) fn tree_key_down(&mut self, ks: &Keystroke) -> bool {
        if !self.tree.focused
            || !self.gallery
            || self.settings.is_some()
            || self.palette.is_some()
            || ks.ctrl
            || ks.alt
            || ks.platform
            || self.tree.rows.is_empty()
        {
            return false;
        }
        let cur = self
            .tree
            .cursor
            .or_else(|| {
                let active = self.source.location();
                self.tree.rows.iter().position(|r| r.path == active)
            })
            .unwrap_or(0)
            .min(self.tree.rows.len() - 1);
        match ks.key.as_str() {
            "up" | "k" => {
                let next = cur.saturating_sub(1);
                self.tree.cursor = Some(next);
                self.tree.scroll_to = Some((next, false));
            }
            "down" | "j" => {
                let next = (cur + 1).min(self.tree.rows.len() - 1);
                self.tree.cursor = Some(next);
                self.tree.scroll_to = Some((next, false));
            }
            "right" | "l" => {
                let r = &self.tree.rows[cur];
                if r.expandable && !r.expanded {
                    let path = r.path.clone();
                    self.tree.cursor = Some(cur);
                    self.toggle_tree(&path);
                } else if r.expanded
                    && self
                        .tree
                        .rows
                        .get(cur + 1)
                        .is_some_and(|next| next.depth > r.depth)
                {
                    self.tree.cursor = Some(cur + 1);
                    self.tree.scroll_to = Some((cur + 1, false));
                }
            }
            "left" | "h" => {
                let r = &self.tree.rows[cur];
                if r.expanded {
                    let path = r.path.clone();
                    self.tree.cursor = Some(cur);
                    self.toggle_tree(&path);
                } else if r.depth > 0
                    && let Some(parent) = self.tree.rows[..cur]
                        .iter()
                        .rposition(|row| row.depth < r.depth)
                {
                    self.tree.cursor = Some(parent);
                    self.tree.scroll_to = Some((parent, false));
                }
            }
            "enter" | "space" => {
                let path = self.tree.rows[cur].path.clone();
                self.tree.cursor = Some(cur);
                if self.source.location() != path {
                    self.open(path, None);
                }
            }
            "escape" => self.tree.focused = false,
            _ => return false,
        }
        true
    }

    /// Toggle keyboard focus between the gallery folder tree and the main viewer.
    pub(super) fn focus_tree(&mut self) {
        if !self.gallery {
            return;
        }
        if self.tree.focused {
            self.tree.focused = false;
            return;
        }
        if self.workspace().content.x < 480. {
            return;
        }
        self.tree.open = true;
        if self.tree.cursor.is_none() && !self.tree.rows.is_empty() {
            let active = self.source.location();
            self.tree.cursor = Some(
                self.tree
                    .rows
                    .iter()
                    .position(|r| r.path == active)
                    .unwrap_or(0),
            );
        }
        self.tree.focused = true;
    }

    /// Panel width for a gallery `width`; zero when closed or the window is too narrow.
    pub(super) fn tree_width(&self, width: f32) -> f32 {
        if !self.tree.open || width < 480. {
            return 0.;
        }
        (width * 0.3).clamp(180., 280.)
    }

    pub(super) fn render_tree(&mut self, ui: &mut Ui, p: &Palette, t: Type, rect: Rect) {
        ui.painter().rect_filled(rect, 0., p.surface_container_low);
        // GPUI's `border_r_1`: inside the panel, so the grid never paints over it.
        let x = rect.right() - 0.5;
        ui.painter().line_segment(
            [pos2(x, rect.top()), pos2(x, rect.bottom())],
            Stroke::new(1., p.outline_variant),
        );
        let inner = rect.shrink(8.);
        let mut lui = ui.new_child(UiBuilder::new().max_rect(inner));
        lui.set_clip_rect(inner);
        // A click in the panel focuses the tree.
        if ui.ctx().input(|i| i.pointer.primary_pressed())
            && ui
                .ctx()
                .pointer_latest_pos()
                .is_some_and(|pos| rect.contains(pos))
            && !super::render::pointer_over_area(ui.ctx())
        {
            self.tree.focused = true;
        }
        let row_h = 32.;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("folder-tree")
            .auto_shrink([false, false]);
        if let Some((i, center)) = self.tree.scroll_to.take() {
            let top = i as f32 * row_h;
            let cur = lui
                .ctx()
                .data(|d| d.get_temp::<f32>(Id::unique("folder-tree-offset")))
                .unwrap_or(0.);
            let h = inner.height();
            let off = if center {
                top - (h - row_h) / 2.
            } else if top < cur {
                top
            } else if top + row_h > cur + h {
                top + row_h - h
            } else {
                cur
            };
            area = area.vertical_scroll_offset(off.max(0.));
        }
        let p = *p;
        let out = area.show_rows(&mut lui, row_h, self.tree.rows.len(), |ui, range| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            for i in range {
                self.tree_row(ui, &p, t, i, inner.width(), row_h);
            }
        });
        lui.ctx().data_mut(|d| {
            d.insert_temp(
                Id::unique("folder-tree-offset"),
                out.state.clamped_offset().y,
            )
        });
    }

    fn tree_row(&mut self, ui: &mut Ui, p: &Palette, t: Type, i: usize, width: f32, h: f32) {
        let (rect, resp) = ui.allocate_exact_size(vec2(width, h), Sense::click());
        let active = self.source.location();
        let r = &self.tree.rows[i];
        let current = r.path == active;
        let focused_row = self.tree.focused && self.tree.cursor == Some(i);
        let (bg, fg) = if current {
            (p.secondary_container, p.on_secondary_container)
        } else if resp.hovered() {
            (p.hover, p.on_hover)
        } else {
            (Color32::TRANSPARENT, p.on_surface_variant)
        };
        ui.painter().rect_filled(rect, 16., bg);
        if focused_row {
            ui.painter().rect_stroke(
                rect,
                16.,
                Stroke::new(2., p.primary),
                egui::StrokeKind::Inside,
            );
        }
        let icon = if r.archive {
            Icon::Archive
        } else if r.expanded {
            Icon::FolderOpen
        } else {
            Icon::FolderClosed
        };
        let (expandable, expanded, name, path) =
            (r.expandable, r.expanded, r.name.clone(), r.path.clone());
        let depth = r.depth;
        let mut row = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    pos2(rect.left() + 4. + 16. * depth as f32, rect.top()),
                    pos2(rect.right() - 8., rect.bottom()),
                ))
                .layout(Layout::left_to_right(Align::Center)),
        );
        row.spacing_mut().item_spacing.x = 4.;
        let mut toggled = false;
        if expandable {
            let (label, chevron) = if expanded {
                ("Collapse folder", Icon::ChevronDown)
            } else {
                ("Expand folder", Icon::ChevronRight)
            };
            if material::icon_button_sized(
                &mut row,
                &mut self.icons,
                chevron,
                label,
                &p.clone(),
                false,
                vec2(28., 28.),
                true,
            )
            .clicked()
            {
                toggled = true;
            }
        } else {
            row.add_space(28.);
        }
        let (ir, _) = row.allocate_exact_size(vec2(18., 18.), Sense::hover());
        self.icons.paint(&row, icon, ir, 18., fg);
        let weight = if current {
            Weight::Medium
        } else {
            Weight::Regular
        };
        let font = t.font(0.875, weight);
        let cut = super::render::middle_cut(&row, &name, &font, row.available_width());
        row.label(RichText::new(cut).gpui(font).color(fg));
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::TreeItem, true, current, &name));
        if toggled {
            self.toggle_tree(&path);
        } else if resp.clicked() {
            self.tree.cursor = Some(i);
            self.tree.focused = true;
            if self.source.location() != path {
                self.open(path, None);
            }
        }
    }
}
