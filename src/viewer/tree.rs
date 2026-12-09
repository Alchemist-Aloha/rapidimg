//! Gallery folder tree: a side panel listing folders and archives under
//! [`source::tree_root`], with the open location's ancestors expanded. Each folder is listed
//! on the decode pool when first expanded (`Msg::Tree`); collapsing drops the listing so the
//! next expand is fresh.

use super::{Msg, Viewer};
use crate::material;
use crate::palette::Palette;
use crate::source::{self, Node};
use gpui_kit::assets::IconName;
use gpui_kit::base::h_flex;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::*;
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
    focus: FocusHandle,
    cursor: Option<usize>,
    root: Option<PathBuf>,
    children: HashMap<PathBuf, Vec<Node>>,
    pending: HashSet<PathBuf>,
    expanded: HashSet<PathBuf>,
    /// The location last revealed; opening another one re-expands its ancestors.
    revealed: Option<PathBuf>,
    rows: Vec<Row>,
    scroll: UniformListScrollHandle,
    scroll_to_active: bool,
}

impl FolderTree {
    pub(super) fn new(cx: &mut Context<Viewer>) -> Self {
        Self {
            open: true,
            focus: cx.focus_handle(),
            cursor: None,
            root: None,
            children: HashMap::new(),
            pending: HashSet::new(),
            expanded: HashSet::new(),
            revealed: None,
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            scroll_to_active: false,
        }
    }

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
            self.scroll.scroll_to_item(i, ScrollStrategy::Center);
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
            let _ = tx.unbounded_send(Msg::Tree { dir, children });
        });
    }

    pub(super) fn tree_listed(
        &mut self,
        dir: PathBuf,
        children: Vec<Node>,
        cx: &mut Context<Self>,
    ) {
        // A collapse while listing dropped the request; keep the tree as the user left it.
        if !self.tree.pending.remove(&dir) {
            return;
        }
        self.tree.children.insert(dir, children);
        self.tree.rebuild(self.source.location());
        cx.notify();
    }

    fn toggle_tree(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.tree.expanded.remove(path) {
            self.tree.children.remove(path);
            self.tree.pending.remove(path);
        } else {
            self.tree.expanded.insert(path.to_path_buf());
            self.list_tree(path);
        }
        self.tree.rebuild(self.source.location());
        cx.notify();
    }

    fn tree_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.control
            || e.keystroke.modifiers.alt
            || e.keystroke.modifiers.platform
            || self.tree.rows.is_empty()
        {
            return;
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
        match e.keystroke.key.as_str() {
            "up" | "k" => {
                let next = cur.saturating_sub(1);
                self.tree.cursor = Some(next);
                self.tree.scroll.scroll_to_item(next, ScrollStrategy::Top);
            }
            "down" | "j" => {
                let next = (cur + 1).min(self.tree.rows.len() - 1);
                self.tree.cursor = Some(next);
                self.tree
                    .scroll
                    .scroll_to_item(next, ScrollStrategy::Bottom);
            }
            "right" | "l" => {
                let r = &self.tree.rows[cur];
                if r.expandable && !r.expanded {
                    let path = r.path.clone();
                    self.tree.cursor = Some(cur);
                    self.toggle_tree(&path, cx);
                } else if r.expanded
                    && self
                        .tree
                        .rows
                        .get(cur + 1)
                        .is_some_and(|next| next.depth > r.depth)
                {
                    self.tree.cursor = Some(cur + 1);
                    self.tree
                        .scroll
                        .scroll_to_item(cur + 1, ScrollStrategy::Bottom);
                }
            }
            "left" | "h" => {
                let r = &self.tree.rows[cur];
                if r.expanded {
                    let path = r.path.clone();
                    self.tree.cursor = Some(cur);
                    self.toggle_tree(&path, cx);
                } else if r.depth > 0
                    && let Some(parent) = self.tree.rows[..cur]
                        .iter()
                        .rposition(|row| row.depth < r.depth)
                {
                    self.tree.cursor = Some(parent);
                    self.tree.scroll.scroll_to_item(parent, ScrollStrategy::Top);
                }
            }
            "enter" | "space" => {
                let path = self.tree.rows[cur].path.clone();
                self.tree.cursor = Some(cur);
                if self.source.location() != path {
                    self.open(path, None, cx);
                }
            }
            "escape" => {
                window.focus(&self.focus, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Toggle keyboard focus between the gallery folder tree and the main viewer.
    pub(super) fn focus_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.gallery {
            return;
        }
        if self.tree.focus.is_focused(window) {
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        let width = self.workspace(window.viewport_size()).content.width;
        if width < px(480.) {
            return;
        }
        if !self.tree.open {
            self.tree.open = true;
        }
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
        window.focus(&self.tree.focus, cx);
        cx.notify();
    }

    /// Panel width for a gallery `width`; zero when closed or the window is too narrow.
    pub(super) fn tree_width(&self, width: Pixels) -> Pixels {
        if !self.tree.open || width < px(480.) {
            return px(0.);
        }
        (width * 0.3).clamp(px(180.), px(280.))
    }

    pub(super) fn render_tree(
        &self,
        p: &Palette,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = *p;
        let list = uniform_list(
            "folder-tree",
            self.tree.rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                let active = this.source.location();
                let tree_focused = this.tree.focus.is_focused(window);
                range
                    .map(|i| {
                        let r = &this.tree.rows[i];
                        let current = r.path == active;
                        let focused_row = tree_focused && this.tree.cursor == Some(i);
                        let icon = if r.archive {
                            IconName::Archive
                        } else if r.expanded {
                            IconName::FolderOpen
                        } else {
                            IconName::FolderClosed
                        };
                        let toggle = if r.expandable {
                            // Each handler owns its row's path.
                            let path = r.path.clone();
                            let (label, chevron) = if r.expanded {
                                ("Collapse folder", IconName::ChevronDown)
                            } else {
                                ("Expand folder", IconName::ChevronRight)
                            };
                            material::icon_button(("tree-toggle", i), label, chevron, &p, false, cx)
                                .aria_expanded(r.expanded)
                                .w(px(28.))
                                .h(px(28.))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    cx.stop_propagation();
                                    v.toggle_tree(&path, cx);
                                }))
                                .into_any_element()
                        } else {
                            div().w(px(28.)).flex_none().into_any_element()
                        };
                        // Moved into the click handler.
                        let path = r.path.clone();
                        h_flex()
                            .id(("tree-row", i))
                            .role(gpui_kit::accesskit::Role::TreeItem)
                            .aria_label(r.name.clone())
                            .aria_selected(current)
                            .aria_level(r.depth + 1)
                            .when(r.expandable, |d| d.aria_expanded(r.expanded))
                            .h(px(32.))
                            .w_full()
                            .pl(px(4. + 16. * r.depth as f32))
                            .pr_2()
                            .gap_1()
                            .rounded_full()
                            .border_2()
                            .border_color(if focused_row {
                                p.primary
                            } else {
                                gpui_kit::transparent_black()
                            })
                            .cursor_pointer()
                            .text_sm()
                            .when(current, |d| {
                                d.bg(p.secondary_container)
                                    .text_color(p.on_secondary_container)
                            })
                            .when(!current, |d| {
                                d.text_color(p.on_surface_variant)
                                    .hover(|s| s.bg(p.hover).text_color(p.on_hover))
                            })
                            .child(toggle)
                            .child(Icon::new(icon).size(px(18.)).flex_none())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_ellipsis_middle()
                                    .when(current, |d| d.font_weight(FontWeight::MEDIUM))
                                    .child(r.name.clone()),
                            )
                            .on_click(cx.listener(move |v, _, window, cx| {
                                v.tree.cursor = Some(i);
                                window.focus(&v.tree.focus, cx);
                                if v.source.location() != path {
                                    v.open(path.clone(), None, cx);
                                }
                            }))
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.tree.scroll)
        .size_full();
        div()
            .id("folder-tree-panel")
            .role(gpui_kit::accesskit::Role::Tree)
            .aria_label("Folders")
            .track_focus(&self.tree.focus)
            .on_key_down(cx.listener(Self::tree_key_down))
            .flex_none()
            .w(width)
            .h_full()
            .p_2()
            .bg(p.surface_container_low)
            .border_r_1()
            .border_color(p.outline_variant)
            .child(list)
    }
}
