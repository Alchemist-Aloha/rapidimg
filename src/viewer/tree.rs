//! Gallery folder tree: a side panel listing folders and archives under
//! [`source::tree_root`], with the open location's ancestors expanded. Each folder is listed
//! on the decode pool when first expanded (`Msg::Tree`); collapsing drops the listing so the
//! next expand is fresh. Same behavior as the GPUI frontend's `viewer/tree.rs`.

use super::{Msg, Viewer};
use crate::keys::Keystroke;
use crate::material::{self, Icon};
use crate::theme::{Palette, Type, Weight};
use eframe::egui::{
    self, Align, Color32, CursorIcon, Id, Layout, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2,
};
use rapidimg_core::source::{self, Node};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub(super) fn folders_fit(width: f32) -> bool {
    width >= 480.
}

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

enum RowAction {
    Toggle(usize),
    Open(usize),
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
        if let Some(cur) = self.cursor {
            // Async expansion can insert rows above the focused folder. Keep its path, or
            // fall back to a visible ancestor if that branch was collapsed.
            self.cursor = self
                .rows
                .get(cur)
                .and_then(|old| rows.iter().rposition(|row| old.path.starts_with(&row.path)))
                .or_else(|| (!rows.is_empty()).then(|| cur.min(rows.len() - 1)));
            if self.focused && self.cursor != Some(cur) {
                self.scroll_to = self.cursor.map(|i| (i, false));
            }
        }
        self.rows = rows;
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
            || self.tree_width(self.workspace().content.x) == 0.
            || ks.ctrl
            || ks.alt
            || ks.platform
            || ks.shift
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
        if !folders_fit(self.workspace().content.x) {
            self.tree.focused = false;
            return;
        }
        if self.tree.focused {
            self.tree.focused = false;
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
        self.tree.scroll_to = self.tree.cursor.map(|i| (i, false));
    }

    /// Panel width for a gallery `width`; zero when closed or the window is too narrow.
    pub(super) fn tree_width(&self, width: f32) -> f32 {
        if !self.tree.open || !folders_fit(width) {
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
        lui.spacing_mut().item_spacing.y = 0.;
        lui.ctx().accesskit_node_builder(lui.unique_id(), |node| {
            node.set_role(egui::Role::Tree);
            node.set_label("Folders");
        });
        // A click in the panel focuses the tree.
        if ui.ctx().input(|i| i.pointer.primary_pressed())
            && ui.ctx().pointer_latest_pos().is_some_and(|pos| {
                rect.contains(pos) && !super::render::pointer_over_area(ui.ctx(), pos)
            })
        {
            self.tree.focused = true;
        }
        let row_h = (t.line(&t.font(0.875, Weight::Regular)) + 8.).max(32.);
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
            let mut action = None;
            let width = ui.available_width();
            for i in range {
                if let Some(clicked) = self.tree_row(ui, &p, t, i, width, row_h) {
                    action = Some(clicked);
                }
            }
            action
        });
        lui.ctx().data_mut(|d| {
            d.insert_temp(
                Id::unique("folder-tree-offset"),
                out.state.clamped_offset().y,
            )
        });
        // Applying a click can rebuild the flattened rows. Do it after the virtual list
        // finishes rendering the range it calculated from the original rows.
        match out.inner {
            Some(RowAction::Toggle(i)) => {
                let path = self.tree.rows[i].path.clone();
                self.tree.cursor = Some(i);
                self.toggle_tree(&path);
            }
            Some(RowAction::Open(i)) => {
                self.tree.cursor = Some(i);
                self.tree.focused = true;
                if self.source.location() != self.tree.rows[i].path {
                    self.open(self.tree.rows[i].path.clone(), None);
                }
            }
            None => {}
        }
    }

    fn tree_row(
        &mut self,
        ui: &mut Ui,
        p: &Palette,
        t: Type,
        i: usize,
        width: f32,
        h: f32,
    ) -> Option<RowAction> {
        let (_, rect) = ui.allocate_space(vec2(width, h));
        let active = self.source.location();
        let r = &self.tree.rows[i];
        let resp = ui
            .interact(rect, Id::unique(("folder-row", &r.path)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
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
        let (expandable, expanded, name) = (r.expandable, r.expanded, &r.name);
        let depth = r.depth;
        // Indentation yields to the label on deep branches.
        let name_width = (3. * t.rem).min(width / 2.);
        let indent = (16. * depth as f32).min((width - 66. - name_width).max(0.));
        let mut row = ui.new_child(
            UiBuilder::new()
                .id_salt(&r.path)
                .max_rect(Rect::from_min_max(
                    pos2(rect.left() + 4. + indent, rect.top()),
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
                p,
                false,
                vec2(28., 28.),
                true,
            )
            .on_hover_cursor(CursorIcon::PointingHand)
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
        let cut = super::render::middle_cut(&row, name, &font, row.available_width());
        super::render::truncated(&mut row, &cut, font, fg);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::TreeItem, true, current, name));
        ui.ctx().accesskit_node_builder(resp.id, |node| {
            node.set_level(depth + 1);
            if expandable {
                node.set_expanded(expanded);
            }
        });
        if toggled {
            Some(RowAction::Toggle(i))
        } else if resp.clicked() {
            Some(RowAction::Open(i))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewer::tests::Gui;

    #[test]
    fn collapsing_a_rendered_subtree_and_hiding_the_rail_leave_gallery_keys_active() {
        let mut gui = Gui::new(vec2(800., 600.), true);
        let path = PathBuf::from("/photos");
        let tree = &mut gui.viewer.tree;
        tree.root = Some(path.clone());
        tree.expanded.insert(path.clone());
        tree.children.insert(
            path.clone(),
            vec![Node {
                path: path.join("trip"),
                archive: false,
            }],
        );
        tree.rebuild(&path);
        let out = gui.frame(vec![]);
        gui.click(Gui::control(&out, "Collapse folder"));
        assert_eq!(gui.viewer.tree.rows.len(), 1);
        let out = gui.frame(vec![]);
        gui.click(Gui::control(&out, "Hide folders"));
        gui.tap(egui::Key::Escape);
        assert!(!gui.viewer.gallery);
    }

    #[test]
    fn folder_name_and_chevron_have_a_hand_cursor_at_large_text_scale() {
        let mut gui = Gui::new(vec2(500., 440.), true);
        gui.viewer.font.rem = Some(32.);
        let path = gui.viewer.source.location().to_path_buf();
        let tree = &mut gui.viewer.tree;
        let name = "Trip";
        tree.rows.push(Row {
            path,
            name: name.into(),
            depth: 12,
            archive: false,
            expanded: false,
            expandable: true,
        });
        let out = gui.frame(vec![]);
        let chevron = Gui::control(&out, "Expand folder");
        let text = out
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == name => {
                    Some(Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => None,
            })
            .unwrap();
        assert!(text.right() <= gui.viewer.tree_width(500.) - 8.);
        assert!((text.center().y - chevron.y).abs() <= 1.);
        for pos in [text.center(), chevron] {
            let out = gui.frame(vec![egui::Event::PointerMoved(pos)]);
            assert_eq!(out.platform_output.cursor_icon, CursorIcon::PointingHand);
        }
        gui.click(text.center());
        assert!(gui.viewer.tree.focused);
        assert_eq!(gui.viewer.tree.cursor, Some(0));
    }

    #[test]
    fn loading_an_earlier_branch_keeps_keyboard_navigation_on_the_same_folder() {
        let path = PathBuf::from("/photos");
        let first = path.join("early");
        let second = path.join("later");
        let last = path.join("last");
        let node = |p: &Path| Node {
            path: p.to_path_buf(),
            archive: false,
        };
        let mut gui = Gui::new(vec2(800., 600.), true);
        let tree = &mut gui.viewer.tree;
        tree.root = Some(path.clone());
        tree.children
            .insert(path.clone(), vec![node(&first), node(&second), node(&last)]);
        tree.expanded.extend([path.clone(), first.clone()]);
        tree.pending.insert(first.clone());
        tree.rebuild(&path);
        gui.tap(egui::Key::F6);
        gui.tap(egui::Key::ArrowDown);
        gui.tap(egui::Key::ArrowDown);

        let subfolder = first.join("subfolder");
        gui.viewer.tree_listed(first, vec![node(&subfolder)]);
        gui.tap(egui::Key::ArrowDown);
        let tree = &gui.viewer.tree;
        assert_eq!(tree.rows[tree.cursor.unwrap()].path, last);
    }
}
