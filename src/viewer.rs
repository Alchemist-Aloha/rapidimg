//! The single GPUI view: navigation state, the decode/prefetch scheduler, the texture cache,
//! and rendering of the canvas, gallery grid, settings page and Material 3 overlays.
//!
//! Threading: decodes run on the dedicated rayon pool and report back through an unbounded
//! channel drained on the UI thread (`Msg`). Every job carries the source `epoch`, so results
//! from a folder the user already left are dropped. See `docs/architecture.md`.

mod settings;
mod tree;

use crate::cache::{ByteLru, Weigh};
use crate::config::{
    self, Boundary, CanvasBg, Config, DisplaySize, DockSide, Edit, InfoStyle, MemoryPolicy,
    OverlayTrigger, RawMode, ScrollAction, SortBy, ToolbarShow,
};
use crate::decode::{self, ImageInfo, Stage, Want};
use crate::keys::{self, *};
use crate::material;
use crate::palette::{self, Palette};
use crate::source::{self, DirSource, MediaEntry, MediaSource};
use anyhow::Context as _;
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use futures::channel::oneshot;
use futures::future::{Either, ready};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, h_flex, v_flex};
use gpui_kit::component::Sizable;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use settings::SettingsState;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, SystemTime};

const THUMB: u32 = 256;
/// Folder-watcher events within this window share one rescan (a copy fires one per file).
const RESCAN_DEBOUNCE_MS: u64 = 300;
/// A canvas wait shorter than this shows no loading indicator (cache hits and fast decodes).
const LOADING_DELAY_MS: u64 = 150;
/// Gallery grid side inset and the smallest gap between cards (logical px).
const GRID_INSET: f32 = 12.;
const GRID_MIN_GAP: f32 = 8.;
/// Logical pixels the pointer must travel before it shows a hidden toolbar (ignores jitter).
const TOOLBAR_DEAD_ZONE: f32 = 8.;

/// Logical size (width and height) of one cached checkerboard tile (20 × 12 px cells).
const CHECKER_TILE: u32 = 240;
const CHECKER_CELL: u32 = 12;

/// The window split into the image region and the optional Information panel.
struct Workspace {
    /// Top-left of the image region in window coordinates.
    origin: Point<Pixels>,
    content: Size<Pixels>,
    dock: Option<Bounds<Pixels>>,
}

impl Workspace {
    fn new(viewport: Size<Pixels>, dock: Option<DockSide>) -> Self {
        let Some(side) = dock else {
            return Self {
                origin: Point::default(),
                content: viewport,
                dock: None,
            };
        };
        // Side docks need room for the header and metadata rows; fall back to bottom on narrow windows.
        let side = match side {
            DockSide::Left | DockSide::Right if viewport.width < px(600.) => DockSide::Bottom,
            other => other,
        };
        let w = (viewport.width * 0.33).clamp(px(220.), px(344.));
        let h = (viewport.height * 0.44).min(px(300.));
        let (origin, content, pane) = match side {
            DockSide::Right => (
                Point::default(),
                size(viewport.width - w, viewport.height),
                Bounds::new(point(viewport.width - w, px(0.)), size(w, viewport.height)),
            ),
            DockSide::Left => (
                point(w, px(0.)),
                size(viewport.width - w, viewport.height),
                Bounds::new(Point::default(), size(w, viewport.height)),
            ),
            DockSide::Bottom => (
                Point::default(),
                size(viewport.width, viewport.height - h),
                Bounds::new(point(px(0.), viewport.height - h), size(viewport.width, h)),
            ),
            DockSide::Top => (
                point(px(0.), h),
                size(viewport.width, viewport.height - h),
                Bounds::new(Point::default(), size(viewport.width, h)),
            ),
        };
        Self {
            origin,
            content,
            dock: Some(pane),
        }
    }

    /// Window point -> image-region point.
    fn local(&self, p: Point<Pixels>) -> Point<Pixels> {
        p - self.origin
    }

    fn contains_canvas_point(&self, p: Point<Pixels>) -> bool {
        let p = self.local(p);
        p.x >= px(0.) && p.y >= px(0.) && p.x < self.content.width && p.y < self.content.height
    }
}

type Key = (String, bool); // (location + entry name, is full RAW development)

#[derive(Clone)]
struct Tex {
    img: Arc<RenderImage>,
    info: Arc<ImageInfo>,
    stage: Stage,
    /// Width of this decode before the screen copy shrank it (`img` width when not shrunk).
    source_w: u32,
}

impl Tex {
    /// Texture pixels per source pixel: below 1 for a screen copy.
    fn scale(&self) -> f32 {
        self.img.size(0).width.0 as f32 / self.source_w.max(1) as f32
    }
}

impl Weigh for Tex {
    fn bytes(&self) -> usize {
        let s = self.img.size(0);
        (s.width.0 * s.height.0 * 4) as usize * self.img.frame_count()
    }
}

#[derive(Clone)]
struct Thumb(Arc<RenderImage>);

impl Weigh for Thumb {
    fn bytes(&self) -> usize {
        let s = self.0.size(0);
        (s.width.0 * s.height.0 * 4) as usize
    }
}

enum Msg {
    Opened {
        epoch: u64,
        source: Arc<dyn MediaSource>,
        entries: Vec<MediaEntry>,
        at: At,
    },
    OpenFailed {
        epoch: u64,
        err: String,
    },
    Image {
        key: Key,
        epoch: u64,
        preload_revision: Option<u64>,
        tex: Option<Tex>,
        err: Option<String>,
    },
    Thumb {
        generation: u64,
        idx: usize,
        img: Option<Arc<RenderImage>>,
    },
    Rescan {
        epoch: u64,
    },
    /// A trash job finished (`err`: why it failed).
    Trashed {
        epoch: u64,
        name: String,
        path: PathBuf,
        err: Option<String>,
    },
    /// A restore-from-trash job finished.
    Restored {
        path: PathBuf,
        err: Option<String>,
    },
    Theme,
    /// Theme and UI font resolved off the UI thread.
    ThemeResolved {
        font: crate::font::UiFont,
        palette: Palette,
        dark: bool,
    },
    /// `rapidimg.toml` changed on disk (read on the watcher thread).
    Config(Result<Config, String>),
    /// A settings-page write finished.
    Saved(Option<String>),
    /// The target of a folder jump that had no preloaded listing (`None`: no such folder).
    Jump {
        epoch: u64,
        forward: bool,
        target: Option<PathBuf>,
    },
    /// One folder of the gallery tree listed (see `viewer::tree`).
    Tree {
        dir: PathBuf,
        children: Vec<source::Node>,
    },
    /// A sibling folder preloaded near a folder boundary (see `Viewer::preload_folder`).
    Folder {
        epoch: u64,
        revision: u64,
        forward: bool,
        listing: Option<(Arc<dyn MediaSource>, Vec<MediaEntry>)>,
    },
}

/// A sibling folder listed ahead of time, so crossing a folder boundary skips the scan.
struct Preload {
    /// The location whose neighbour this is.
    from: PathBuf,
    /// `None` while listing, or when there is no such folder (the jump then scans as usual).
    listing: Option<(Arc<dyn MediaSource>, Vec<MediaEntry>)>,
    arrival_pending: bool,
}

#[derive(Clone)]
enum At {
    Name(String),
    First,
    Last,
}

#[derive(Clone, Copy, PartialEq)]
enum ViewMode {
    /// Recomputed from the window size on every frame.
    Preset(DisplaySize),
    /// Device pixels per image pixel.
    Zoom(f32),
}

struct Shown {
    key: Key,
    base: Tex,
    /// `base` after user rotate/flip (same as base when untransformed).
    view: Arc<RenderImage>,
}

struct Toast {
    text: String,
    undo: Option<PathBuf>,
    _hide: Task<()>,
}

struct PaletteState {
    query: String,
    /// Entry indices matching `query`, best first; recomputed only when the query or the
    /// listing changes (scoring every entry per frame stalls large folders).
    matches: Vec<usize>,
    sel: usize,
    scroll: ScrollHandle,
}

pub struct Viewer {
    cfg: Arc<Config>,
    focus: FocusHandle,
    pool: Arc<rayon::ThreadPool>,
    tx: UnboundedSender<Msg>,

    epoch: u64,
    epoch_atomic: Arc<AtomicU64>,
    cur_atomic: Arc<AtomicUsize>,
    source: Arc<dyn MediaSource>,
    entries: Vec<MediaEntry>,
    /// Cached sum of `entry.size` across `entries`, updated when the listing changes.
    total_bytes: u64,
    index: usize,
    loading_source: bool,
    error: Option<String>,

    memory: MemoryPolicy,
    preload_revision: Arc<AtomicU64>,
    preload_running: usize,
    preload_queue: VecDeque<usize>,
    cache: ByteLru<Key, Tex>,
    inflight: HashSet<Key>,
    thumbs: ByteLru<usize, Thumb>,
    thumbs_inflight: HashSet<usize>,
    thumbs_generation: u64,
    thumbs_running: usize,
    /// Thumbnails wanted by the grid, in reading order, not yet started (see `start_thumbs`).
    thumbs_queue: VecDeque<usize>,
    /// Entry indices of the gallery rows laid out in the last frame.
    gallery_visible: std::ops::Range<usize>,
    pending_drop: Vec<Arc<RenderImage>>,
    raw_cancel: Option<flashraw::CancelToken>,
    /// Pause timer before the shown entry's full decode (RAW development or source resolution).
    full_timer: Option<Task<()>>,
    /// Shift+E pins the embedded RAW preview instead of the full development.
    raw_prefer_preview: bool,
    /// Preloaded sibling folders, indexed by `forward as usize` (`next_folder` boundary only).
    folders: [Option<Preload>; 2],
    /// Neighbour prefetch waits until the first image (or its error) has been presented, so
    /// it never competes with GPU setup and the first decode. Set once, from `on_next_frame`.
    prefetch_open: bool,
    /// The `on_next_frame` that opens `prefetch_open` is registered.
    prefetch_armed: bool,
    /// Device pixels a screen copy must cover (monitor, else window); `None` before a window.
    screen: Option<(u32, u32)>,

    shown: Option<Shown>,
    mode: ViewMode,
    pan: Point<Pixels>,
    rot: u8,
    flip_h: bool,
    flip_v: bool,
    transform_task: Option<Task<()>>,
    /// Current animation frame and the timer advancing it.
    frame: usize,
    anim_task: Option<Task<()>>,

    title: String,
    gallery: bool,
    gallery_scroll: UniformListScrollHandle,
    gallery_cols: usize,
    /// Memoized middle-truncated gallery labels for `(tile, rem_size)`, cleared on listing change.
    gallery_labels: (f32, f32, HashMap<usize, SharedString>),
    /// Canvas loading indicator: the entry key being waited for, and its show delay. The
    /// indicator appears once the timer has run (`None`), so fast decodes never flash it.
    wait: Option<(String, Option<Task<()>>)>,
    /// Gallery folder tree panel.
    tree: tree::FolderTree,
    /// Gallery card size slider (top bar popover).
    tile_slider: Entity<SliderState>,
    /// Card size while the slider is dragged; saved to `view.gallery_tile_size` on release.
    tile_drag: Option<f32>,
    /// Info overlay pinned by the key (toggle and mouse triggers).
    show_info: bool,
    /// Hold trigger: the key is down.
    info_held: bool,
    /// Mouse trigger: shown until this hide timer fires.
    info_mouse: Option<Task<()>>,
    settings: Option<SettingsState>,
    /// Icon-only Settings rail preference for this app session.
    settings_rail_collapsed: bool,
    /// Cached checkerboard texture keyed by `(surface_container, hover)` so transparent
    /// images paint a handful of tiles instead of tens of thousands of quads per frame.
    checker_tex: Option<(Hsla, Hsla, Arc<RenderImage>)>,
    /// Portal accent color, used by the GNOME scheme.
    accent: Option<Hsla>,
    /// Portal `org.gnome.desktop.interface font-name`, used by `theme.font = "gnome"`.
    gnome_font: Option<String>,
    /// Portal `org.gnome.desktop.interface enable-animations == false` (prefers reduced motion).
    reduced_motion: bool,
    /// The watcher covers `rapidimg.toml` (its directory existed when armed).
    watching_config: bool,
    /// Last parse error of `rapidimg.toml`; one save fires several events, report it once.
    config_err: Option<String>,
    /// The `toggle_pill` key flipped the toolbar from its `toolbar.show` default.
    pill_toggled: bool,
    /// Coalesces folder-watcher events into one rescan per `RESCAN_DEBOUNCE_MS`.
    rescan_timer: Option<Task<()>>,
    /// A trash or restore job is running; further presses wait for it.
    trash_busy: bool,
    /// The pointer is over the toolbar (keeps a mouse-shown toolbar up).
    pill_hover: bool,
    /// Mouse mode: toolbar shown until this hide timer fires.
    toolbar_mouse: Option<Task<()>>,
    /// Toolbar filename column width from the last layout, for two-line middle truncation.
    toolbar_name_w: std::rc::Rc<std::cell::Cell<Pixels>>,
    /// Where the pointer was first seen while the toolbar was hidden (dead-zone origin).
    toolbar_anchor: Option<Point<Pixels>>,
    /// Floating Information card position (window coordinates); `None` = top-right default.
    /// shortcut: not persisted across restarts; save it to the config if users ask.
    info_pos: Option<Point<Pixels>>,
    /// Card drag in progress: (pointer at press, card position at press).
    info_drag: Option<(Point<Pixels>, Point<Pixels>)>,
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    scroll_accum: f32,
    palette: Option<PaletteState>,
    toast: Option<Toast>,
    edge: Option<(String, Task<()>)>,

    _dir_watcher: Option<notify::RecommendedWatcher>,
    _theme_watcher: Option<notify::RecommendedWatcher>,
    _appearance: Option<Subscription>,
    _tile_slider: Subscription,
    _accent: Task<()>,
}

impl Viewer {
    /// Create the startup view, with the initial image (or error) already available.
    pub fn new(
        cfg: Arc<Config>,
        pool: Arc<rayon::ThreadPool>,
        boot: Boot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let default_size = cfg.view.default_size;
        let (tx, mut rx) = unbounded();

        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        let appearance = cx.observe_window_appearance(window, |v, _, cx| v.reload_theme(cx));
        let tile_slider = cx.new(|_| {
            SliderState::new()
                .min(*config::TILE_SIZES.start() as f32)
                .max(*config::TILE_SIZES.end() as f32)
                .step(8.)
                .default_value(config::tile_size(cfg.view.gallery_tile_size))
        });
        let tile_sub = cx.subscribe(&tile_slider, |v, _, e: &SliderEvent, cx| match e {
            SliderEvent::Change(s) => {
                v.tile_drag = Some(s.end());
                cx.notify();
            }
            SliderEvent::Release(s) => {
                let size = s.end().round() as u32;
                v.tile_drag = None;
                let edit = (
                    vec!["view".to_string(), "gallery_tile_size".to_string()],
                    config::item(&size),
                );
                v.save(vec![edit], |c| c.view.gallery_tile_size = size, cx);
            }
        });
        // The portal accent (GNOME scheme): read once, then follow changes.
        let accent = cx.spawn(async move |this, cx| {
            use ashpd::desktop::settings::Settings;
            let settings = match Settings::new().await {
                Ok(s) => s,
                Err(e) => return log::debug!("no settings portal: {e}"),
            };
            let set = |c: ashpd::desktop::Color, cx: &mut AsyncApp| {
                let rgb = [c.red(), c.green(), c.blue()];
                // Out-of-range components mean "no accent set".
                let accent = rgb.iter().all(|v| (0.0..=1.0).contains(v)).then(|| {
                    Hsla::from(Rgba {
                        r: rgb[0] as f32,
                        g: rgb[1] as f32,
                        b: rgb[2] as f32,
                        a: 1.,
                    })
                });
                this.update(cx, |v, cx| {
                    if v.accent != accent {
                        v.accent = accent;
                        v.reload_theme(cx);
                    }
                })
                .is_ok()
            };
            match settings.accent_color().await {
                Ok(c) if !set(c, cx) => return,
                Ok(_) => {}
                Err(e) => log::debug!("no portal accent color: {e}"),
            }
            // shortcut: read once; a GNOME font change applies on the next start.
            match settings
                .read::<String>("org.gnome.desktop.interface", "font-name")
                .await
            {
                Ok(f) => {
                    let ok = this.update(cx, |v, cx| {
                        v.gnome_font = Some(f);
                        v.reload_theme(cx);
                    });
                    if ok.is_err() {
                        return;
                    }
                }
                Err(e) => log::debug!("no portal GNOME font: {e}"),
            }
            match settings
                .read::<bool>("org.gnome.desktop.interface", "enable-animations")
                .await
            {
                Ok(enable) => {
                    let ok = this.update(cx, |v, cx| {
                        let reduced = !enable;
                        if v.reduced_motion != reduced {
                            v.reduced_motion = reduced;
                            cx.notify();
                        }
                    });
                    if ok.is_err() {
                        return;
                    }
                }
                Err(e) => log::debug!("no portal animation preference: {e}"),
            }
            if let Ok(mut changes) = settings.receive_accent_color_changed().await {
                while let Some(c) = changes.next().await {
                    if !set(c, cx) {
                        break;
                    }
                }
            }
        });

        let memory = cfg.memory_policy();
        let mut this = Self {
            memory,
            preload_revision: Arc::new(AtomicU64::new(0)),
            preload_running: 0,
            preload_queue: VecDeque::new(),
            cache: ByteLru::new(memory.image_bytes),
            thumbs: ByteLru::new(memory.thumb_bytes),
            cfg,
            focus,
            pool,
            tx,
            epoch: 1,
            epoch_atomic: Arc::new(AtomicU64::new(1)),
            cur_atomic: Arc::new(AtomicUsize::new(0)),
            source: Arc::new(DirSource::new(PathBuf::from("."))),
            entries: Vec::new(),
            total_bytes: 0,
            index: 0,
            loading_source: true,
            error: None,
            inflight: HashSet::new(),
            thumbs_inflight: HashSet::new(),
            thumbs_generation: 0,
            thumbs_running: 0,
            thumbs_queue: VecDeque::new(),
            gallery_visible: 0..0,
            pending_drop: Vec::new(),
            raw_cancel: None,
            full_timer: None,
            raw_prefer_preview: false,
            folders: [None, None],
            prefetch_open: false,
            prefetch_armed: false,
            screen: screen_px(window, cx),
            shown: None,
            mode: ViewMode::Preset(default_size),
            pan: Point::default(),
            rot: 0,
            flip_h: false,
            flip_v: false,
            transform_task: None,
            frame: 0,
            anim_task: None,
            title: String::new(),
            gallery: matches!(&boot.0, Launch::Gallery(_)),
            gallery_scroll: UniformListScrollHandle::new(),
            gallery_cols: 6,
            gallery_labels: (0., 0., HashMap::new()),
            wait: None,
            tree: tree::FolderTree::new(cx),
            tile_slider,
            tile_drag: None,
            show_info: false,
            info_held: false,
            info_mouse: None,
            settings: None,
            settings_rail_collapsed: false,
            checker_tex: None,
            accent: None,
            gnome_font: None,
            reduced_motion: false,
            watching_config: false,
            config_err: None,
            pill_toggled: false,
            rescan_timer: None,
            trash_busy: false,
            pill_hover: false,
            toolbar_mouse: None,
            toolbar_name_w: Default::default(),
            toolbar_anchor: None,
            info_pos: None,
            info_drag: None,
            drag: None,
            scroll_accum: 0.,
            palette: None,
            toast: None,
            edge: None,
            _dir_watcher: None,
            _theme_watcher: None,
            _appearance: Some(appearance),
            _tile_slider: tile_sub,
            _accent: accent,
        };
        this.arm_watcher();
        this.reload_theme_sync(cx);
        log::debug!("startup: theme applied at {} ms", crate::since_start());
        this.start(boot.0, cx);
        cx.spawn(async move |this, cx| {
            while let Some(msg) = rx.next().await {
                if this.update(cx, |v, cx| v.on_msg(msg, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        this
    }

    // ------------------------------------------------------------ sources

    fn start(&mut self, launch: Launch, cx: &mut Context<Self>) {
        let epoch = self.epoch;
        let initial = match launch {
            Launch::Gallery(path) => {
                self.queue_listing(At::First, move |cfg| {
                    source::open_location(&path, cfg.general.include_archives)
                });
                return;
            }
            Launch::Image(Ok(initial)) => initial,
            Launch::Image(Err(e)) => {
                self.on_msg(
                    Msg::OpenFailed {
                        epoch,
                        err: format!("{e:#}"),
                    },
                    cx,
                );
                return;
            }
        };
        self.source = initial.source;
        self.entries = initial.entries;
        self.gallery_labels.2.clear();
        self.total_bytes = self.entries.iter().map(|e| e.size).sum();
        if let Some((tex, err)) = initial.image {
            self.on_msg(
                Msg::Image {
                    epoch,
                    preload_revision: None,
                    key: (self.key(0), false),
                    tex,
                    err,
                },
                cx,
            );
        }
        if initial.scan_pending {
            let at = At::Name(self.entries[0].name.clone());
            let source = self.source.clone();
            self.queue_listing(at, move |_| source::Opened::list(source, None));
        } else {
            self.source_ready();
            self.watch_dir();
            if !self.entries.is_empty() {
                self.prefetch();
            }
        }
    }

    fn key(&self, idx: usize) -> String {
        entry_key(self.source.location(), &self.entries[idx].name)
    }

    /// Open a file, directory or archive. `at` overrides which entry is shown first.
    fn open(&mut self, path: PathBuf, at: Option<At>, cx: &mut Context<Self>) {
        self.leave_source();
        let mut at = at.unwrap_or(At::First);

        // An explicitly opened image can decode before its directory is scanned.
        if !self.gallery
            && let Some((dir, entry)) = priority_entry(&path)
        {
            let name = entry.name.clone();
            self.source = Arc::new(DirSource::new(dir));
            self.total_bytes = entry.size;
            self.entries = vec![entry];
            self.gallery_labels.2.clear();
            self.set_index(0, cx);
            at = At::Name(name);
        }

        self.queue_listing(at, move |cfg| {
            source::open_location(&path, cfg.general.include_archives)
        });
    }

    /// Invalidate everything tied to the current source before switching to another one.
    fn leave_source(&mut self) {
        self.epoch += 1;
        self.epoch_atomic.store(self.epoch, Relaxed);
        self.loading_source = true;
        self.error = None;
        if let Some(t) = self.raw_cancel.take() {
            t.cancel()
        }
        self.inflight.clear();
        self.invalidate_thumbs();
        self.preload_queue.clear();
        self.folders = [None, None];
    }

    fn invalidate_thumbs(&mut self) {
        self.rekey_thumbs(|_| None);
    }

    /// Thumbnails are keyed by index: after the listing changed, move each to its new index
    /// (`f`, `None` drops it). The generation bump discards in-flight jobs for old indices.
    fn rekey_thumbs(&mut self, f: impl Fn(&usize) -> Option<usize>) {
        self.thumbs_generation += 1;
        self.thumbs_inflight.clear();
        self.thumbs_queue.clear();
        self.gallery_visible = 0..0;
        let dropped = self.thumbs.rekey(f);
        self.pending_drop.extend(dropped.into_iter().map(|t| t.0));
    }

    fn queue_listing(
        &self,
        at: At,
        open: impl FnOnce(&Config) -> anyhow::Result<source::Opened> + Send + 'static,
    ) {
        let (tx, epoch, cfg) = (self.tx.clone(), self.epoch, self.cfg.clone());
        self.pool.spawn(move || {
            let res = open(&cfg).map(|mut o| {
                sort_listing(&mut o.entries, &cfg);
                let at = o.select.map(At::Name).unwrap_or(at);
                (o.source, o.entries, at)
            });
            let _ = tx.unbounded_send(match res {
                Ok((source, entries, at)) => Msg::Opened {
                    epoch,
                    source,
                    entries,
                    at,
                },
                Err(e) => Msg::OpenFailed {
                    epoch,
                    err: format!("{e:#}"),
                },
            });
        });
    }

    fn rescan(&mut self) {
        let (tx, epoch, src, cfg) = (
            self.tx.clone(),
            self.epoch,
            self.source.clone(),
            self.cfg.clone(),
        );
        let at = self
            .entries
            .get(self.index)
            .map_or(At::First, |e| At::Name(e.name.clone()));
        log::debug!("rescanning {}", src.location().display());
        self.pool.spawn(move || {
            match src.list_entries() {
                Ok(mut entries) => {
                    sort_listing(&mut entries, &cfg);
                    let _ = tx.unbounded_send(Msg::Opened {
                        epoch,
                        source: src,
                        entries,
                        at,
                    });
                }
                // The current listing stays; the next watcher event retries.
                Err(e) => log::warn!("rescan of {} failed: {e:#}", src.location().display()),
            }
        });
    }

    fn watch_dir(&mut self) {
        self._dir_watcher = None;
        if self.source.is_archive() {
            return;
        }
        let (tx, epoch) = (self.tx.clone(), self.epoch);
        self._dir_watcher =
            notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                if res.is_ok_and(|e| {
                    e.kind.is_create()
                        || e.kind.is_remove()
                        || matches!(
                            e.kind,
                            notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
                        )
                }) {
                    let _ = tx.unbounded_send(Msg::Rescan { epoch });
                }
            })
            .inspect_err(|e| log::warn!("folder live watch disabled: {e}"))
            .ok()
            .and_then(|mut w| {
                use notify::Watcher;
                w.watch(self.source.location(), notify::RecursiveMode::NonRecursive)
                    .inspect_err(|e| {
                        log::warn!("can't watch {}: {e}", self.source.location().display())
                    })
                    .ok()
                    .map(|_| w)
            });
    }

    /// (Re)build the watcher for `rapidimg.toml` and the active color scheme's files.
    fn arm_watcher(&mut self) {
        let tx = self.tx.clone();
        let cfg_root = dirs::config_dir().unwrap_or_default();
        let state = crate::font::noctalia_state_dir();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(e) = res else { return };
            if e.kind.is_access() {
                return;
            }
            let named = |n: &str| {
                e.paths
                    .iter()
                    .any(|p| p.file_name().is_some_and(|f| f == n))
            };
            if named(config::FILE_NAME) {
                // Read here, on the watcher thread, so the UI thread does no file I/O.
                let cfg = Config::read().map_err(|e| format!("{e:#}"));
                let _ = tx.unbounded_send(Msg::Config(cfg));
            } else if named("kdeglobals")
                || e.paths.iter().any(|p| match p.parent() {
                    Some(d) if d == cfg_root => false,
                    Some(d) if d == state => p.file_name().is_some_and(|f| f == "settings.toml"),
                    _ => true,
                })
            {
                // Other files directly in ~/.config only matter for the KDE scheme; of
                // Noctalia's state dir only `settings.toml` (its font) matters.
                let _ = tx.unbounded_send(Msg::Theme);
            }
        });
        self._theme_watcher = watcher
            .inspect_err(|e| log::warn!("config and theme live reload disabled: {e}"))
            .ok()
            .map(|mut w| {
                use notify::Watcher;
                self.watching_config = false;
                for (p, recursive) in palette::watch_paths(&self.cfg.theme) {
                    let mode = if recursive {
                        notify::RecursiveMode::Recursive
                    } else {
                        notify::RecursiveMode::NonRecursive
                    };
                    // Missing dirs (no Noctalia, no Luciole, no config yet) are normal.
                    match w.watch(&p, mode) {
                        Ok(()) => self.watching_config |= p == config::config_dir(),
                        Err(e) => log::debug!("not watching {}: {e}", p.display()),
                    }
                }
                w
            });
    }

    /// Switch to a new configuration (file reload or settings page). Only what changed is redone.
    fn apply_config(&mut self, new: Config, cx: &mut Context<Self>) {
        if *self.cfg == new {
            return;
        }
        let old = std::mem::replace(&mut self.cfg, Arc::new(new));
        let c = self.cfg.clone();
        let memory = c.memory_policy();
        let reset_preload = self.memory != memory
            || old.navigation.folder_boundary != c.navigation.folder_boundary
            || old.general.sort_by != c.general.sort_by
            || old.general.sort_descending != c.general.sort_descending
            || old.general.include_archives != c.general.include_archives;
        if self.memory != memory {
            self.memory = memory;
            let shown = self.shown.as_ref().map(|s| &s.key);
            let evicted = self
                .cache
                .set_limit(memory.image_bytes, |k| Some(k) == shown);
            self.pending_drop.extend(evicted.into_iter().map(|t| t.img));
            let visible = &self.gallery_visible;
            let evicted = self
                .thumbs
                .set_limit(memory.thumb_bytes, |i| visible.contains(i));
            self.pending_drop.extend(evicted.into_iter().map(|t| t.0));
            self.start_thumbs();
        }
        if old.general.include_archives != c.general.include_archives {
            self.reset_tree();
        }
        if reset_preload {
            self.preload_revision.fetch_add(1, Relaxed);
            self.folders = [None, None];
            self.prefetch();
        }
        if old.keys != c.keys {
            keys::bind(&c, cx);
        }
        if (
            old.general.sort_by,
            old.general.sort_descending,
            old.general.include_archives,
        ) != (
            c.general.sort_by,
            c.general.sort_descending,
            c.general.include_archives,
        ) {
            self.rescan();
        }
        if old.theme != c.theme {
            self.arm_watcher();
            self.reload_theme(cx);
        }
        if old.view.default_size != c.view.default_size {
            self.mode = ViewMode::Preset(c.view.default_size);
            self.pan = Point::default();
        }
        if old.overlay.trigger != c.overlay.trigger {
            self.info_held = false;
            self.info_mouse = None;
        }
        if old.toolbar.show != c.toolbar.show {
            // The key toggle means "opposite of the default", so it restarts with the mode.
            self.pill_toggled = false;
            self.toolbar_mouse = None;
        }
        if old.performance.decode_threads != c.performance.decode_threads
            || (old.general.start_fullscreen, old.general.borderless)
                != (c.general.start_fullscreen, c.general.borderless)
        {
            log::info!("decode thread count and window settings take effect after a restart");
        }
        log::info!("configuration applied");
        cx.notify();
    }

    /// Settings page: apply `update` now and write `edits` to `rapidimg.toml` on the pool.
    fn save(&mut self, edits: Vec<Edit>, update: impl FnOnce(&mut Config), cx: &mut Context<Self>) {
        // The config is shared with pool jobs through the Arc; a change needs a new value.
        let mut new = (*self.cfg).clone();
        update(&mut new);
        self.apply_config(new, cx);
        let tx = self.tx.clone();
        self.pool.spawn(move || {
            let err = config::write(&edits).err().map(|e| format!("{e:#}"));
            let _ = tx.unbounded_send(Msg::Saved(err));
        });
    }

    // ------------------------------------------------------------ loading

    fn source_ready(&mut self) {
        // Rescans of the open source (watcher, after a preloaded jump) stay quiet.
        if std::mem::replace(&mut self.loading_source, false) {
            log::info!(
                "opened {} ({} images{})",
                self.source.location().display(),
                self.entries.len(),
                if self.source.is_archive() {
                    ", archive"
                } else {
                    ""
                }
            );
        }
        if self.entries.is_empty() {
            self.shown = None;
            self.error = Some(format!("No images in {}", self.source.source_label()));
        }
        self.reveal_in_tree();
    }

    fn on_msg(&mut self, msg: Msg, cx: &mut Context<Self>) {
        match msg {
            Msg::Opened {
                epoch,
                source,
                entries,
                at,
            } if epoch == self.epoch => {
                let same_source = source.location() == self.source.location();
                let idx = match at {
                    At::Name(n) => entries.iter().position(|e| e.name == n).unwrap_or(0),
                    At::First => 0,
                    At::Last => entries.len().saturating_sub(1),
                };
                // The priority image (or its decode error) is already current. A folder scan
                // only moves its index; it must not clear the error and retry the decode.
                let keep_current = self.loading_source
                    && same_source
                    && !self.gallery
                    && self
                        .entries
                        .get(self.index)
                        .zip(entries.get(idx))
                        .is_some_and(|(old, new)| old.name == new.name)
                    && (self.error.is_some()
                        || self
                            .shown
                            .as_ref()
                            .is_some_and(|s| s.key.0 == self.key(self.index)));
                self.source = source;
                if entries != self.entries {
                    if same_source {
                        // Keep thumbnails of unchanged files (same name, size and time).
                        let pos: HashMap<&str, (usize, &MediaEntry)> = entries
                            .iter()
                            .enumerate()
                            .map(|(i, e)| (e.name.as_str(), (i, e)))
                            .collect();
                        let moved: Vec<Option<usize>> = self
                            .entries
                            .iter()
                            .map(|e| {
                                pos.get(e.name.as_str())
                                    .filter(|(_, n)| *n == e)
                                    .map(|(i, _)| *i)
                            })
                            .collect();
                        self.rekey_thumbs(|i| moved.get(*i).copied().flatten());
                    } else {
                        self.invalidate_thumbs();
                    }
                }
                self.entries = entries;
                self.gallery_labels.2.clear();
                self.total_bytes = self.entries.iter().map(|e| e.size).sum();
                self.refresh_palette();
                self.source_ready();
                if keep_current {
                    self.index = idx;
                    self.cur_atomic.store(idx, Relaxed);
                    self.schedule_full(cx);
                    self.prefetch();
                } else if !self.entries.is_empty() {
                    self.set_index(idx, cx);
                }
                if !same_source || self._dir_watcher.is_none() {
                    self.watch_dir();
                }
            }
            Msg::OpenFailed { epoch, err } if epoch == self.epoch => {
                log::error!("open failed: {err}");
                self.loading_source = false;
                self.error = Some(err);
            }
            Msg::Image {
                key,
                epoch,
                preload_revision,
                tex,
                err,
            } => {
                if preload_revision.is_some() {
                    self.preload_running -= 1;
                }
                if epoch == self.epoch {
                    self.inflight.remove(&key);
                    self.finish_image(key, preload_revision, tex, err, cx);
                } else if let Some(t) = tex {
                    self.pending_drop.push(t.img);
                }
                self.start_preloads();
            }
            Msg::Thumb {
                generation,
                idx,
                img,
            } => {
                self.thumbs_running -= 1;
                if generation == self.thumbs_generation {
                    self.thumbs_inflight.remove(&idx);
                    if let Some(img) = img {
                        let visible = &self.gallery_visible;
                        let ev = self.thumbs.insert(idx, Thumb(img), |i| visible.contains(i));
                        self.pending_drop.extend(ev.into_iter().map(|t| t.0));
                    }
                } else if let Some(img) = img {
                    self.pending_drop.push(img);
                }
                self.start_thumbs();
            }
            Msg::Rescan { epoch } if epoch == self.epoch => {
                // shortcut: a scan slower than the debounce can overlap the next; add an
                // in-flight flag if huge network folders show it.
                if self.rescan_timer.is_none() {
                    self.rescan_timer = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(RESCAN_DEBOUNCE_MS))
                            .await;
                        let _ = this.update(cx, |v, _| {
                            v.rescan_timer = None;
                            if v.epoch == epoch {
                                v.rescan();
                            }
                        });
                    }));
                }
            }
            Msg::Trashed {
                epoch,
                name,
                path,
                err,
            } => self.trashed(epoch, name, path, err, cx),
            Msg::Restored { path, err } => self.restored(path, err, cx),
            Msg::Theme => self.reload_theme(cx),
            Msg::ThemeResolved {
                font,
                palette,
                dark,
            } => self.apply_theme(font, palette, dark, cx),
            Msg::Config(Ok(c)) => {
                self.config_err = None;
                self.apply_config(c, cx)
            }
            Msg::Config(Err(e)) if self.config_err.as_ref() != Some(&e) => {
                log::error!("keeping current settings: {e}");
                self.toast(
                    format!("{} is invalid; settings unchanged", config::FILE_NAME),
                    None,
                    cx,
                );
                self.config_err = Some(e);
            }
            Msg::Saved(None) => {
                // First save created the directory: start watching it for outside edits.
                if !self.watching_config {
                    self.arm_watcher();
                }
            }
            Msg::Saved(Some(e)) => {
                log::error!("saving settings failed: {e}");
                self.toast("Couldn't save settings".into(), None, cx);
            }
            Msg::Jump {
                epoch,
                forward,
                target,
            } => {
                if epoch == self.epoch {
                    self.finish_jump(forward, target, cx);
                }
            }
            Msg::Tree { dir, children } => self.tree_listed(dir, children, cx),
            Msg::Folder {
                epoch,
                revision,
                forward,
                listing,
            } if epoch == self.epoch && revision == self.preload_revision.load(Relaxed) => {
                if let Some(p) = &mut self.folders[forward as usize] {
                    p.arrival_pending = listing.is_some();
                    p.listing = listing;
                }
                self.start_preloads();
            }
            _ => {}
        }
        cx.notify();
    }

    fn finish_image(
        &mut self,
        key: Key,
        preload_revision: Option<u64>,
        tex: Option<Tex>,
        err: Option<String>,
        cx: &mut Context<Self>,
    ) {
        // A startup listing can move the current index after a job was queued.
        let cur = self.entries.get(self.index).map(|_| self.key(self.index));
        let is_current = cur.as_ref() == Some(&key.0);
        let Some(tex) = tex else {
            match err {
                Some(err) if is_current && !self.gallery => {
                    self.drop_view(None);
                    self.shown = None;
                    self.error = Some(err);
                }
                None if is_current && !self.gallery && !key.1 => {
                    self.request(self.index, Want::Fast)
                }
                _ => {}
            }
            return;
        };
        if !is_current && preload_revision.is_some_and(|r| r != self.preload_revision.load(Relaxed))
        {
            self.pending_drop.push(tex.img);
            return;
        }
        let showing_full = self
            .shown
            .as_ref()
            .is_some_and(|s| s.key.0 == key.0 && s.key.1);
        let show =
            is_current && !self.gallery && !(showing_full && !key.1 && !self.raw_prefer_preview);
        let display = show.then(|| {
            // Separate owners for the cache and the display share the texture's pixels.
            (key.clone(), tex.clone())
        });
        let pinned = display
            .as_ref()
            .map(|(k, _)| k)
            .or_else(|| self.shown.as_ref().map(|s| &s.key));
        let evicted = self.cache.insert(key, tex, |k| Some(k) == pinned);
        self.pending_drop.extend(evicted.into_iter().map(|t| t.img));
        if let Some((key, tex)) = display {
            self.display(key, tex, cx);
        }
    }

    fn set_index(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            return;
        }
        let idx = idx.min(self.entries.len() - 1);
        let changed =
            idx != self.index || self.shown.as_ref().is_none_or(|s| s.key.0 != self.key(idx));
        self.index = idx;
        self.cur_atomic.store(idx, Relaxed);
        if changed {
            if let Some(t) = self.raw_cancel.take() {
                t.cancel()
            }
            self.full_timer = None;
            self.raw_prefer_preview = false;
            self.error = None;
        }
        if self.gallery {
            self.gallery_scroll
                .scroll_to_item(idx / self.gallery_cols.max(1), ScrollStrategy::Center);
            cx.notify();
            return;
        }
        let k = self.key(idx);
        let cached = [(k.clone(), true), (k.clone(), false)]
            .into_iter()
            .find_map(|key| self.cache.get(&key).cloned().map(|t| (key, t)));
        match cached {
            Some((key, tex)) => self.display(key, tex, cx),
            None => self.request(idx, Want::Fast),
        }
        self.prefetch();
        cx.notify();
    }

    fn prefetch(&mut self) {
        self.preload_queue.clear();
        if !self.prefetch_open
            || self.gallery
            || self.memory.image_bytes == 0
            || self.entries.len() <= self.index
        {
            return;
        }
        let n = self.entries.len();
        let a = self.memory.ahead.min(n - 1);
        let b = self.memory.behind.min(n - 1);
        let wrap = self.cfg.navigation.folder_boundary == Boundary::Wrap;
        for d in 1..=a.max(b) {
            if d <= a && (wrap || d < n - self.index) {
                self.preload_queue.push_back((self.index + d) % n);
            }
            if d <= b && (wrap || d <= self.index) {
                self.preload_queue.push_back((self.index + n - d) % n);
            }
        }
        for forward in [true, false] {
            if self.near_sibling(forward) {
                self.preload_folder(forward);
            }
        }
        self.start_preloads();
    }

    fn near_sibling(&self, forward: bool) -> bool {
        if self.cfg.navigation.folder_boundary != Boundary::NextFolder {
            return false;
        }
        if forward {
            self.memory.ahead != 0
                && self.entries.len().saturating_sub(self.index + 1) <= self.memory.ahead
        } else {
            self.memory.behind != 0 && self.index <= self.memory.behind
        }
    }

    fn start_preloads(&mut self) {
        if !self.prefetch_open || self.gallery || self.memory.image_bytes == 0 {
            return;
        }
        let limit = self
            .memory
            .preload_jobs
            .min(self.pool.current_num_threads().saturating_sub(1).max(1));
        while self.preload_running < limit {
            if let Some(idx) = self.preload_queue.pop_front() {
                self.request_index(idx, Want::Fast, true);
                continue;
            }
            let Some((src, entry)) = [true, false].into_iter().find_map(|forward| {
                if !self.near_sibling(forward) {
                    return None;
                }
                let p = self.folders[forward as usize].as_mut()?;
                if !std::mem::take(&mut p.arrival_pending) {
                    return None;
                }
                let (src, entries) = p.listing.as_ref()?;
                let arrival = if forward {
                    entries.first()
                } else {
                    entries.last()
                }?;
                Some((src.clone(), arrival.clone()))
            }) else {
                break;
            };
            self.spawn_image(src, entry, None, Want::Fast, true);
        }
    }

    /// List the next (`forward`) or previous sibling folder on the pool; on arrival the image
    /// shown first there is decoded into the cache. At most one job per direction and location.
    fn preload_folder(&mut self, forward: bool) {
        let from = self.source.location();
        let slot = &mut self.folders[forward as usize];
        if slot.as_ref().is_some_and(|p| p.from == from) {
            return;
        }
        *slot = Some(Preload {
            from: from.to_path_buf(),
            listing: None,
            arrival_pending: false,
        });
        let (tx, epoch, epoch_a, revision_a, cfg) = (
            self.tx.clone(),
            self.epoch,
            self.epoch_atomic.clone(),
            self.preload_revision.clone(),
            self.cfg.clone(),
        );
        let from = from.to_path_buf();
        let revision = revision_a.load(Relaxed);
        self.pool.spawn(move || {
            let done = |listing| {
                let _ = tx.unbounded_send(Msg::Folder {
                    epoch,
                    revision,
                    forward,
                    listing,
                });
            };
            if epoch_a.load(Relaxed) != epoch || revision_a.load(Relaxed) != revision {
                return done(None);
            }
            let archives = cfg.general.include_archives;
            let root = source::tree_root(&from);
            let Some(path) = source::neighbor_container(&from, forward, archives, &root) else {
                return done(None);
            };
            let mut opened = match source::preload_location(&path, archives) {
                Ok(o) => o,
                Err(e) => {
                    // The jump itself retries and reports it.
                    log::debug!("preloading {} failed: {e:#}", path.display());
                    return done(None);
                }
            };
            sort_listing(&mut opened.entries, &cfg);
            log::debug!(
                "preloaded {} ({} images)",
                path.display(),
                opened.entries.len()
            );
            done(Some((opened.source, opened.entries)))
        });
    }

    fn in_window(
        cur: usize,
        idx: usize,
        n: usize,
        ahead: usize,
        behind: usize,
        wrap: bool,
    ) -> bool {
        if cur >= n || idx >= n {
            return false;
        }
        if idx >= cur {
            idx - cur <= ahead || wrap && n - (idx - cur) <= behind
        } else {
            cur - idx <= behind || wrap && n - (cur - idx) <= ahead
        }
    }

    fn request(&mut self, idx: usize, want: Want) {
        self.request_index(idx, want, false);
    }

    fn request_index(&mut self, idx: usize, want: Want, speculative: bool) {
        if let Some(entry) = self.entries.get(idx).cloned() {
            self.spawn_image(self.source.clone(), entry, Some(idx), want, speculative);
        }
    }

    fn spawn_image(
        &mut self,
        src: Arc<dyn MediaSource>,
        entry: MediaEntry,
        idx: Option<usize>,
        want: Want,
        speculative: bool,
    ) {
        let full = want == Want::Full;
        let mut key = (entry_key(src.location(), &entry.name), full);
        if speculative {
            let has_screen = self.cache.contains(&key);
            key.1 = true;
            let has_full = self.cache.contains(&key);
            key.1 = full;
            if has_screen || has_full {
                return;
            }
        }
        if !self.inflight.insert(key.clone()) {
            return;
        }
        let cancel = full.then(flashraw::CancelToken::new);
        if let Some(t) = &cancel
            && let Some(old) = self.raw_cancel.replace(t.clone())
        {
            old.cancel()
        }
        let (cfg, tx, epoch) = (self.cfg.clone(), self.tx.clone(), self.epoch);
        let (epoch_a, cur_a, revision_a, n) = (
            self.epoch_atomic.clone(),
            self.cur_atomic.clone(),
            self.preload_revision.clone(),
            self.entries.len(),
        );
        let revision = speculative.then(|| {
            self.preload_running += 1;
            revision_a.load(Relaxed)
        });
        let (ahead, behind, wrap) = (
            if speculative { self.memory.ahead } else { 0 },
            if speculative { self.memory.behind } else { 0 },
            self.cfg.navigation.folder_boundary == Boundary::Wrap,
        );
        let screen = self.screen.filter(|_| want == Want::Fast);
        self.pool.spawn(move || {
            let needed = || {
                let cur = cur_a.load(Relaxed);
                epoch_a.load(Relaxed) == epoch
                    && (idx == Some(cur)
                        || revision.is_some_and(|r| revision_a.load(Relaxed) == r)
                            && idx.is_none_or(|idx| {
                                Self::in_window(cur, idx, n, ahead, behind, wrap)
                            }))
            };
            let (tex, err) = if needed() {
                let result = decode_entry(src.as_ref(), &entry, want, &cfg, cancel, screen);
                if speculative && !needed() {
                    (None, None)
                } else {
                    result
                }
            } else {
                (None, None)
            };
            let _ = tx.unbounded_send(Msg::Image {
                key,
                epoch,
                preload_revision: revision,
                tex,
                err,
            });
        });
    }

    /// Queue a grid cell's thumbnail; `start_thumbs` decodes it while it stays visible.
    fn request_thumb(&mut self, idx: usize) {
        if !self.thumbs.contains(&idx)
            && !self.thumbs_inflight.contains(&idx)
            && !self.thumbs_queue.contains(&idx)
        {
            self.thumbs_queue.push_back(idx);
        }
    }

    /// Keep costly temporary decoder buffers bounded, including jobs from a departed gallery.
    fn start_thumbs(&mut self) {
        let limit = self.memory.thumb_jobs.min(self.pool.current_num_threads());
        while self.thumbs_running < limit
            && let Some(idx) = self.thumbs_queue.pop_front()
        {
            if self.gallery && self.gallery_visible.contains(&idx) {
                self.spawn_thumb(idx);
            }
        }
    }

    fn spawn_thumb(&mut self, idx: usize) {
        let Some(entry) = self.entries.get(idx).cloned() else {
            return;
        };
        // Released by the job's `Msg::Thumb`; a leaked slot would stall the grid.
        self.thumbs_inflight.insert(idx);
        self.thumbs_running += 1;
        let (src, tx, epoch, epoch_a, generation) = (
            self.source.clone(),
            self.tx.clone(),
            self.epoch,
            self.epoch_atomic.clone(),
            self.thumbs_generation,
        );
        self.pool.spawn(move || {
            if epoch_a.load(Relaxed) != epoch {
                let _ = tx.unbounded_send(Msg::Thumb {
                    generation,
                    idx,
                    img: None,
                });
                return;
            }
            let img = src
                .read_bytes(&entry)
                .and_then(|b| decode::thumbnail(&b, &entry.name, THUMB))
                .inspect_err(|e| log::warn!("thumbnail failed: {}: {e:#}", entry.name))
                .ok()
                .and_then(|mut d| to_render(d.width, d.height, d.take_frames()));
            let _ = tx.unbounded_send(Msg::Thumb {
                generation,
                idx,
                img,
            });
        });
    }

    /// Put a decoded texture on screen. Same entry (RAW preview -> full) hot-swaps in place.
    fn display(&mut self, key: Key, tex: Tex, cx: &mut Context<Self>) {
        self.error = None;
        let same_entry = self.shown.as_ref().is_some_and(|s| s.key.0 == key.0);
        if same_entry {
            let old_w = self
                .shown
                .as_ref()
                .map_or(1, |s| s.base.img.size(0).width.0.max(1));
            if let ViewMode::Zoom(z) = self.mode {
                self.mode =
                    ViewMode::Zoom(z * old_w as f32 / tex.img.size(0).width.0.max(1) as f32);
            }
        } else {
            self.mode = ViewMode::Preset(self.cfg.view.default_size);
            self.pan = Point::default();
            (self.rot, self.flip_h, self.flip_v) = (0, false, false);
            self.transform_task = None;
            self.frame = 0;
        }
        let view = self
            .shown
            .take()
            .filter(|_| same_entry && self.transformed())
            .map(|s| s.view);
        self.drop_view(view.clone());
        self.shown = Some(Shown {
            key,
            view: view.unwrap_or_else(|| tex.img.clone()),
            base: tex.clone(),
        });
        if self.transformed() {
            self.retransform(cx);
        }
        self.schedule_full(cx);
        self.start_animation(cx);
        cx.notify();
    }

    /// Advance animation frames on their own delays while this entry stays on screen.
    fn start_animation(&mut self, cx: &mut Context<Self>) {
        self.anim_task = None;
        let Some(s) = &self.shown else { return };
        let n = s.view.frame_count();
        if n <= 1 || self.gallery {
            return;
        }
        let key = s.key.0.clone();
        self.anim_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let delay = this.update(cx, |v, _| {
                    v.shown
                        .as_ref()
                        .filter(|s| s.key.0 == key)
                        .map(|s| frame_delay(&s.view, v.frame.min(n - 1)))
                });
                let Ok(Some(delay)) = delay else { break };
                cx.background_executor().timer(delay).await;
                let alive = this.update(cx, |v, cx| {
                    v.frame = (v.frame + 1) % n;
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// After a pause on the shown entry, replace a RAW preview with the full development
    /// (`raw.decode_delay_ms`) or a screen copy with source resolution
    /// (`view.full_resolution_delay_ms`, 0 = off). A cached full decode shows at once.
    fn schedule_full(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.shown else { return };
        let delay_ms = match s.base.stage {
            Stage::RawPreview
                if self.cfg.raw.mode == RawMode::PreviewThenFull && !self.raw_prefer_preview =>
            {
                self.cfg.raw.decode_delay_ms
            }
            Stage::Final
                if !s.key.1
                    && s.base.scale() < 1.
                    && self.cfg.view.full_resolution_delay_ms > 0 =>
            {
                self.cfg.view.full_resolution_delay_ms
            }
            _ => return,
        };
        let k = (s.key.0.clone(), true);
        if let Some(t) = self.cache.get(&k).cloned() {
            return self.display(k, t, cx);
        }
        let (idx, epoch) = (self.index, self.epoch);
        let delay = Duration::from_millis(delay_ms);
        self.full_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |v, _| {
                if v.epoch == epoch && v.index == idx && !v.gallery {
                    v.request(idx, Want::Full);
                }
            });
        }));
    }

    fn transformed(&self) -> bool {
        self.rot != 0 || self.flip_h || self.flip_v
    }

    fn drop_view(&mut self, keep: Option<Arc<RenderImage>>) {
        if let Some(s) = &self.shown
            && !Arc::ptr_eq(&s.view, &s.base.img)
            && keep.as_ref().is_none_or(|k| !Arc::ptr_eq(k, &s.view))
        {
            self.pending_drop.push(s.view.clone());
        }
    }

    /// Recompute the rotated/flipped texture off the UI thread.
    fn retransform(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.shown else { return };
        if !self.transformed() {
            self.drop_view(None);
            if let Some(s) = &mut self.shown {
                s.view = s.base.img.clone();
            }
            cx.notify();
            return;
        }
        let (base, key) = (s.base.img.clone(), s.key.clone());
        let (rot, fh, fv) = (self.rot, self.flip_h, self.flip_v);
        let job = cx.background_spawn(async move {
            let sz = base.size(0);
            let ops: Vec<u32> = [(fh, 2), (fv, 4)]
                .into_iter()
                .filter(|o| o.0)
                .map(|o| o.1)
                .chain(match rot {
                    1 => Some(6),
                    2 => Some(3),
                    3 => Some(8),
                    _ => None,
                })
                .collect();
            let (mut out_w, mut out_h) = (sz.width.0 as u32, sz.height.0 as u32);
            let mut frames = Vec::with_capacity(base.frame_count());
            for i in 0..base.frame_count() {
                let (mut px, mut w, mut h) = (
                    base.as_bytes(i).unwrap_or_default().to_vec(),
                    sz.width.0 as u32,
                    sz.height.0 as u32,
                );
                for &o in &ops {
                    (px, w, h) = decode::orient(&px, w, h, o);
                }
                (out_w, out_h) = (w, h);
                frames.push((px, frame_delay(&base, i).as_millis() as u32));
            }
            to_render(out_w, out_h, frames)
        });
        self.transform_task = Some(cx.spawn(async move |this, cx| {
            let Some(img) = job.await else { return };
            let _ = this.update(cx, |v, cx| {
                if v.shown.as_ref().is_some_and(|s| s.key == key)
                    && (v.rot, v.flip_h, v.flip_v) == (rot, fh, fv)
                {
                    v.drop_view(None);
                    if let Some(s) = &mut v.shown {
                        s.view = img;
                    }
                    cx.notify();
                }
            });
        }));
    }

    // ------------------------------------------------------------ navigation

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.entries.len() as isize;
        if n == 0 {
            return;
        }
        let j = self.index as isize + delta;
        if (0..n).contains(&j) {
            return self.set_index(j as usize, cx);
        }
        match self.cfg.navigation.folder_boundary {
            Boundary::Stop => self.flash_edge(
                if delta > 0 {
                    "Last image"
                } else {
                    "First image"
                },
                cx,
            ),
            Boundary::Wrap => self.set_index(j.rem_euclid(n) as usize, cx),
            Boundary::NextFolder => self.jump_folder(delta > 0, cx),
        }
    }

    fn jump_folder(&mut self, forward: bool, cx: &mut Context<Self>) {
        let from = self.source.location();
        if let Some((source, entries)) = self.folders[forward as usize]
            .take()
            .filter(|p| p.from == from)
            .and_then(|p| p.listing)
        {
            let label = source
                .location()
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.leave_source();
            let at = if forward { At::First } else { At::Last };
            let epoch = self.epoch;
            self.on_msg(
                Msg::Opened {
                    epoch,
                    source,
                    entries,
                    at,
                },
                cx,
            );
            // shortcut: the listing may be minutes old; this rescan catches changes since.
            // Random order would reshuffle on a rescan, so it keeps the preloaded listing.
            if self.cfg.general.sort_by != SortBy::Random {
                self.rescan();
            }
            return self.flash_edge(&label, cx);
        }
        // The tree walk can list many folders; find the target on the pool.
        let (tx, epoch, from) = (self.tx.clone(), self.epoch, from.to_path_buf());
        let archives = self.cfg.general.include_archives;
        self.pool.spawn(move || {
            let root = source::tree_root(&from);
            let target = source::neighbor_container(&from, forward, archives, &root);
            let _ = tx.unbounded_send(Msg::Jump {
                epoch,
                forward,
                target,
            });
        });
    }

    /// The pool found (or did not find) the folder a jump goes to.
    fn finish_jump(&mut self, forward: bool, target: Option<PathBuf>, cx: &mut Context<Self>) {
        match target {
            Some(next) => {
                let label = next
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.open(next, Some(if forward { At::First } else { At::Last }), cx);
                self.flash_edge(&label, cx);
            }
            None => self.flash_edge(
                if forward {
                    "No next folder"
                } else {
                    "No previous folder"
                },
                cx,
            ),
        }
    }

    fn flash_edge(&mut self, text: &str, cx: &mut Context<Self>) {
        let hide = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1200))
                .await;
            let _ = this.update(cx, |v, cx| {
                v.edge = None;
                cx.notify();
            });
        });
        self.edge = Some((text.to_string(), hide));
        cx.notify();
    }

    fn toast(&mut self, text: String, undo: Option<PathBuf>, cx: &mut Context<Self>) {
        let hide = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |v, cx| {
                v.toast = None;
                cx.notify();
            });
        });
        self.toast = Some(Toast {
            text,
            undo,
            _hide: hide,
        });
        cx.notify();
    }

    // ------------------------------------------------------------ view math

    fn workspace(&self, viewport: Size<Pixels>) -> Workspace {
        let o = &self.cfg.overlay;
        let docked = o.style == InfoStyle::Panel
            && self.entries.get(self.index).is_some()
            && (self.show_info || self.info_held);
        Workspace::new(
            viewport,
            docked.then_some(if viewport.width >= viewport.height {
                o.landscape_position
            } else {
                o.portrait_position
            }),
        )
    }

    /// Texture pixels per source pixel of the image on screen (below 1 for a screen copy).
    fn shown_scale(&self) -> f32 {
        self.shown.as_ref().map_or(1., |s| s.base.scale())
    }

    /// Swap a screen copy for the source-resolution decode once it would be magnified
    /// (zooming in, 100%, a window larger than the copy). RAW previews keep their own rules.
    fn ensure_resolution(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(s) = &self.shown else { return };
        if self.gallery
            || s.key.1
            || s.base.stage != Stage::Final
            || s.base.scale() >= 1.
            || self.effective_zoom(window) <= 1.001
        {
            return;
        }
        let full = (s.key.0.clone(), true);
        match self.cache.get(&full).cloned() {
            Some(t) => self.display(full, t, cx),
            None => self.request(self.index, Want::Full),
        }
    }

    fn effective_zoom(&self, window: &Window) -> f32 {
        let Some(s) = &self.shown else { return 1. };
        let sz = s.view.size(0);
        let vp = self.workspace(window.viewport_size()).content;
        let sf = window.scale_factor();
        let fw = f32::from(vp.width) * sf / sz.width.0.max(1) as f32;
        let fh = f32::from(vp.height) * sf / sz.height.0.max(1) as f32;
        match self.mode {
            ViewMode::Preset(DisplaySize::Shrink) => fw.min(fh).min(1. / s.base.scale()),
            ViewMode::Preset(DisplaySize::Fit) => fw.min(fh),
            ViewMode::Preset(DisplaySize::FitWidth) => fw,
            ViewMode::Preset(DisplaySize::FitHeight) => fh,
            ViewMode::Preset(DisplaySize::Fill) => fw.max(fh),
            ViewMode::Preset(DisplaySize::Actual) => 1. / s.base.scale(),
            ViewMode::Zoom(z) => z,
        }
    }

    fn zoom_at(
        &mut self,
        factor: f32,
        anchor: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old = self.effective_zoom(window);
        let new = (old * factor).clamp(0.01, 64.);
        let vp = self.workspace(window.viewport_size()).content;
        let center = point(vp.width / 2., vp.height / 2.);
        let a = anchor.unwrap_or(center);
        // Keep the image point under the anchor fixed.
        let rel = a - center - self.pan;
        self.pan = a - center - rel * (new / old);
        self.mode = ViewMode::Zoom(new);
        self.maybe_full_on_zoom(new);
        cx.notify();
    }

    fn maybe_full_on_zoom(&mut self, zoom: f32) {
        let is_preview = self
            .shown
            .as_ref()
            .is_some_and(|s| s.base.stage == Stage::RawPreview);
        if is_preview
            && zoom > 1.
            && self.cfg.raw.auto_decode_on_zoom
            && self.cfg.raw.mode != RawMode::PreviewOnly
            && !self.raw_prefer_preview
        {
            self.full_timer = None;
            self.request(self.index, Want::Full);
        }
    }

    fn pan_by(&mut self, dx: f32, dy: f32, window: &Window, cx: &mut Context<Self>) {
        let vp = self.workspace(window.viewport_size()).content;
        self.pan.x += vp.width * dx;
        self.pan.y += vp.height * dy;
        cx.notify();
    }

    // ------------------------------------------------------------ actions

    fn on_next(&mut self, _: &Next, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, cx);
    }
    fn on_prev(&mut self, _: &Prev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, cx);
    }
    fn on_first(&mut self, _: &First, _: &mut Window, cx: &mut Context<Self>) {
        self.set_index(0, cx);
    }
    fn on_last(&mut self, _: &Last, _: &mut Window, cx: &mut Context<Self>) {
        self.set_index(self.entries.len().saturating_sub(1), cx);
    }
    fn on_next_folder(&mut self, _: &NextFolder, _: &mut Window, cx: &mut Context<Self>) {
        self.jump_folder(true, cx);
    }
    fn on_prev_folder(&mut self, _: &PrevFolder, _: &mut Window, cx: &mut Context<Self>) {
        self.jump_folder(false, cx);
    }
    fn on_zoom_in(&mut self, _: &ZoomIn, w: &mut Window, cx: &mut Context<Self>) {
        self.zoom_at(1.25, None, w, cx);
    }
    fn on_zoom_out(&mut self, _: &ZoomOut, w: &mut Window, cx: &mut Context<Self>) {
        self.zoom_at(0.8, None, w, cx);
    }
    fn on_fit(&mut self, _: &Fit, _: &mut Window, cx: &mut Context<Self>) {
        self.mode = ViewMode::Preset(DisplaySize::Fit);
        self.pan = Point::default();
        cx.notify();
    }
    fn on_actual(&mut self, _: &Actual, _: &mut Window, cx: &mut Context<Self>) {
        self.mode = ViewMode::Zoom(1. / self.shown_scale());
        self.pan = Point::default();
        cx.notify();
    }
    fn on_pan_left(&mut self, _: &PanLeft, w: &mut Window, cx: &mut Context<Self>) {
        self.pan_by(0.15, 0., w, cx);
    }
    fn on_pan_right(&mut self, _: &PanRight, w: &mut Window, cx: &mut Context<Self>) {
        self.pan_by(-0.15, 0., w, cx);
    }
    fn on_pan_up(&mut self, _: &PanUp, w: &mut Window, cx: &mut Context<Self>) {
        self.pan_by(0., 0.15, w, cx);
    }
    fn on_pan_down(&mut self, _: &PanDown, w: &mut Window, cx: &mut Context<Self>) {
        self.pan_by(0., -0.15, w, cx);
    }
    fn on_rotate_cw(&mut self, _: &RotateCw, _: &mut Window, cx: &mut Context<Self>) {
        self.rot = (self.rot + 1) % 4;
        self.retransform(cx);
    }
    fn on_rotate_ccw(&mut self, _: &RotateCcw, _: &mut Window, cx: &mut Context<Self>) {
        self.rot = (self.rot + 3) % 4;
        self.retransform(cx);
    }
    fn on_flip_h(&mut self, _: &FlipH, _: &mut Window, cx: &mut Context<Self>) {
        // Flips apply before rotation, so mirror the axis the user sees.
        if self.rot % 2 == 1 {
            self.flip_v = !self.flip_v
        } else {
            self.flip_h = !self.flip_h
        }
        self.retransform(cx);
    }
    fn on_flip_v(&mut self, _: &FlipV, _: &mut Window, cx: &mut Context<Self>) {
        if self.rot % 2 == 1 {
            self.flip_h = !self.flip_h
        } else {
            self.flip_v = !self.flip_v
        }
        self.retransform(cx);
    }
    fn on_toggle_raw(&mut self, _: &ToggleRaw, _: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &self.shown else { return };
        if s.base.stage == Stage::Final {
            return;
        }
        let k = s.key.0.clone();
        self.raw_prefer_preview = s.base.stage == Stage::RawFull;
        let want = (k.clone(), !self.raw_prefer_preview);
        if let Some(t) = self.cache.get(&want).cloned() {
            self.display(want, t, cx);
        } else if self.raw_prefer_preview {
            self.request(self.index, Want::Fast);
        } else {
            self.full_timer = None;
            self.request(self.index, Want::Full);
        }
        cx.notify();
    }
    fn on_toggle_gallery(&mut self, _: &ToggleGallery, _: &mut Window, cx: &mut Context<Self>) {
        self.set_gallery(!self.gallery, cx);
    }
    fn on_focus_tree(&mut self, _: &FocusTree, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_tree(window, cx);
    }
    fn set_gallery(&mut self, on: bool, cx: &mut Context<Self>) {
        self.gallery = on;
        if on {
            self.anim_task = None;
            self.preload_queue.clear();
            self.preload_revision.fetch_add(1, Relaxed);
            self.folders = [None, None];
        }
        if !on {
            self.gallery_visible = 0..0;
            let evicted = self.thumbs.set_limit(self.memory.thumb_bytes, |_| false);
            self.pending_drop.extend(evicted.into_iter().map(|t| t.0));
        }
        if on && let Some(t) = self.raw_cancel.take() {
            t.cancel()
        }
        self.set_index(self.index, cx);
    }
    fn on_toggle_info(&mut self, _: &ToggleInfo, _: &mut Window, cx: &mut Context<Self>) {
        match self.cfg.overlay.trigger {
            // Key repeat re-fires this while held; the key-up listener clears it.
            OverlayTrigger::Hold => self.info_held = true,
            OverlayTrigger::Toggle | OverlayTrigger::Mouse => self.show_info = !self.show_info,
        }
        cx.notify();
    }
    fn pin_info(&mut self, cx: &mut Context<Self>) {
        self.show_info = !self.show_info;
        self.info_held = false;
        self.info_mouse = None;
        cx.notify();
    }

    fn info_visible(&self) -> bool {
        self.show_info
            || match self.cfg.overlay.trigger {
                OverlayTrigger::Toggle => false,
                OverlayTrigger::Mouse => self.info_mouse.is_some(),
                OverlayTrigger::Hold => self.info_held,
            }
    }
    /// A task that runs `clear` and repaints after `overlay.hide_delay_ms` (replacing the task
    /// restarts the countdown).
    fn hide_later(&self, clear: fn(&mut Self), cx: &mut Context<Self>) -> Task<()> {
        let delay = Duration::from_millis(self.cfg.overlay.hide_delay_ms);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |v, cx| {
                clear(v);
                cx.notify();
            });
        })
    }
    /// Mouse trigger: show the overlay and restart its hide timer.
    fn poke_info(&mut self, cx: &mut Context<Self>) {
        let was = self
            .info_mouse
            .replace(self.hide_later(|v| v.info_mouse = None, cx));
        if was.is_none() {
            cx.notify();
        }
    }
    /// Mouse toolbar mode: show the toolbar and restart its hide timer.
    fn poke_toolbar(&mut self, cx: &mut Context<Self>) {
        let was = self
            .toolbar_mouse
            .replace(self.hide_later(|v| v.toolbar_mouse = None, cx));
        if was.is_none() {
            cx.notify();
        }
    }
    fn toolbar_visible(&self) -> bool {
        match self.cfg.toolbar.show {
            ToolbarShow::Mouse => {
                self.pill_toggled || self.pill_hover || self.toolbar_mouse.is_some()
            }
            ToolbarShow::Always => !self.pill_toggled,
            ToolbarShow::Key => self.pill_toggled,
        }
    }
    fn on_toggle_pill(&mut self, _: &TogglePill, _: &mut Window, cx: &mut Context<Self>) {
        self.pill_toggled = !self.pill_toggled;
        cx.notify();
    }
    /// Toolbar button: cycle `toolbar.show` (mouse → always → key) and save it.
    fn cycle_toolbar_show(&mut self, cx: &mut Context<Self>) {
        let next = match self.cfg.toolbar.show {
            ToolbarShow::Mouse => ToolbarShow::Always,
            ToolbarShow::Always => ToolbarShow::Key,
            ToolbarShow::Key => ToolbarShow::Mouse,
        };
        let edit = (
            vec!["toolbar".to_string(), "show".to_string()],
            config::item(&next),
        );
        self.save(vec![edit], |c| c.toolbar.show = next, cx);
        let text = match next {
            ToolbarShow::Mouse => "Toolbar shows when the mouse moves".to_string(),
            ToolbarShow::Always => "Toolbar always shown".to_string(),
            ToolbarShow::Key => match keys::keys_for(&self.cfg, "toggle_pill").first() {
                Some(k) => format!("Toolbar hidden — press {} to show", k.to_uppercase()),
                None => "Toolbar hidden".to_string(),
            },
        };
        self.flash_edge(&text, cx);
    }
    /// Information header button: switch `overlay.style` between panel and floating card.
    fn toggle_info_style(&mut self, cx: &mut Context<Self>) {
        let next = match self.cfg.overlay.style {
            InfoStyle::Panel => InfoStyle::Floating,
            InfoStyle::Floating => InfoStyle::Panel,
        };
        let edit = (
            vec!["overlay".to_string(), "style".to_string()],
            config::item(&next),
        );
        self.info_drag = None;
        self.save(vec![edit], |c| c.overlay.style = next, cx);
    }
    fn on_fullscreen(&mut self, _: &Fullscreen, w: &mut Window, _: &mut Context<Self>) {
        w.toggle_fullscreen();
    }
    fn on_trash(&mut self, _: &Trash, _: &mut Window, cx: &mut Context<Self>) {
        if self.trash_busy {
            return;
        }
        let Some(entry) = self.entries.get(self.index) else {
            return;
        };
        let Some(path) = self.source.file_path(entry) else {
            return self.toast("Can't delete inside an archive".into(), None, cx);
        };
        // Moving to trash can copy across filesystems; never on the UI thread.
        self.trash_busy = true;
        let (tx, epoch, name) = (self.tx.clone(), self.epoch, entry.name.clone());
        self.pool.spawn(move || {
            let err = trash::delete(&path).err().map(|e| e.to_string());
            let _ = tx.unbounded_send(Msg::Trashed {
                epoch,
                name,
                path,
                err,
            });
        });
    }
    fn trashed(
        &mut self,
        epoch: u64,
        name: String,
        path: PathBuf,
        err: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.trash_busy = false;
        if let Some(e) = err {
            log::error!("trash failed for {}: {e}", path.display());
            return self.toast(format!("Trash failed: {e}"), None, cx);
        }
        log::info!("trashed {}", path.display());
        let gone = (epoch == self.epoch)
            .then(|| self.entries.iter().position(|e| e.name == name))
            .flatten();
        if let Some(i) = gone {
            let removed = self.entries.remove(i);
            self.gallery_labels.2.clear();
            self.total_bytes = self.total_bytes.saturating_sub(removed.size);
            self.rekey_thumbs(|&j| match j.cmp(&i) {
                std::cmp::Ordering::Less => Some(j),
                std::cmp::Ordering::Equal => None,
                std::cmp::Ordering::Greater => Some(j - 1),
            });
            self.refresh_palette();
            if self.entries.is_empty() {
                self.shown = None;
                self.error = Some("Folder is empty".into());
            } else if i <= self.index {
                let next = if i < self.index {
                    self.index - 1
                } else {
                    self.index
                };
                self.shown = self.shown.take().filter(|_| i < self.index);
                self.index = usize::MAX; // force refresh
                self.set_index(next.min(self.entries.len() - 1), cx);
            }
        }
        self.toast(format!("Moved {name} to trash"), Some(path), cx);
    }
    fn on_undo(&mut self, _: &Undo, _: &mut Window, _: &mut Context<Self>) {
        self.undo_trash();
    }
    fn undo_trash(&mut self) {
        if self.trash_busy {
            return;
        }
        let Some(path) = self.toast.as_mut().and_then(|t| t.undo.take()) else {
            return;
        };
        // Listing the trash probes every mount (tens of ms, longer on network mounts).
        self.trash_busy = true;
        let tx = self.tx.clone();
        self.pool.spawn(move || {
            let item = trash::os_limited::list()
                .map_err(|e| e.to_string())
                .and_then(|items| {
                    items
                        .into_iter()
                        .filter(|i| i.original_path() == path)
                        .max_by_key(|i| i.time_deleted)
                        .ok_or_else(|| "not in the trash any more".to_string())
                });
            let err = item
                .and_then(|i| trash::os_limited::restore_all([i]).map_err(|e| e.to_string()))
                .err();
            let _ = tx.unbounded_send(Msg::Restored { path, err });
        });
    }
    fn restored(&mut self, path: PathBuf, err: Option<String>, cx: &mut Context<Self>) {
        self.trash_busy = false;
        if let Some(e) = err {
            log::error!("restore of {} failed: {e}", path.display());
            return self.toast("Couldn't restore from trash".into(), None, cx);
        }
        log::info!("restored {}", path.display());
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.toast = None;
        self.open(
            path.parent().map(PathBuf::from).unwrap_or_default(),
            Some(At::Name(name)),
            cx,
        );
    }
    fn on_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        cx.quit();
    }
    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.take().is_some() || self.palette.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        } else if self.gallery {
            self.set_gallery(false, cx);
        } else {
            cx.quit();
        }
    }
    fn on_open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = Some(PaletteState {
            query: String::new(),
            matches: Vec::new(),
            sel: 0,
            scroll: ScrollHandle::new(),
        });
        self.refresh_palette();
        window.focus(&self.focus, cx);
        cx.notify();
    }
    fn on_move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.palette {
            p.sel = p.sel.saturating_sub(1);
            p.scroll.scroll_to_item(p.sel);
            cx.notify();
        } else if self.gallery {
            self.set_index(self.index.saturating_sub(self.gallery_cols), cx);
        }
    }
    fn on_move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.palette {
            p.sel = (p.sel + 1).min(p.matches.len().min(12).saturating_sub(1));
            p.scroll.scroll_to_item(p.sel);
            cx.notify();
        } else if self.gallery {
            let j = self.index + self.gallery_cols;
            if j < self.entries.len() {
                self.set_index(j, cx);
            }
        }
    }
    fn on_confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.palette.take() {
            window.focus(&self.focus, cx);
            if let Some(&i) = p.matches.get(p.sel) {
                if self.gallery {
                    self.set_gallery(false, cx);
                }
                self.set_index(i, cx);
            }
            cx.notify();
        } else if self.gallery {
            self.set_gallery(false, cx);
        }
    }
    fn on_palette_backspace(
        &mut self,
        _: &PaletteBackspace,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(p) = &mut self.palette {
            p.query.pop();
            p.sel = 0;
            p.scroll.set_offset(Point::default());
            self.refresh_palette();
            cx.notify();
        }
    }

    /// Re-score the open palette's query against the listing.
    fn refresh_palette(&mut self) {
        let Some(st) = &mut self.palette else { return };
        let q = st.query.to_lowercase();
        let mut scored: Vec<(i64, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| fuzzy_score(&q, &e.name).map(|s| (s, i)))
            .collect();
        // Only the best 50 are shown; a partial select avoids sorting every match.
        let key = |&(s, i): &(i64, usize)| (-s, i);
        if scored.len() > 50 {
            scored.select_nth_unstable_by_key(49, key);
            scored.truncate(50);
        }
        scored.sort_unstable_by_key(key);
        st.matches = scored.into_iter().map(|(_, i)| i).collect();
        st.sel = st.sel.min(st.matches.len().saturating_sub(1));
    }

    fn reload_theme_sync(&mut self, cx: &mut Context<Self>) {
        let system_dark = matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let font = crate::font::resolve(&self.cfg.theme, self.gnome_font.as_deref());
        let (p, dark) = palette::resolve(&self.cfg.theme, system_dark, self.accent);
        self.apply_theme(font, p, dark, cx);
    }

    fn reload_theme(&mut self, cx: &mut Context<Self>) {
        let system_dark = matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        // Cloned to move into the decode pool so file I/O stays off the UI thread.
        let theme_cfg = self.cfg.theme.clone();
        let gnome_font = self.gnome_font.clone();
        let accent = self.accent;
        let tx = self.tx.clone();
        self.pool.spawn(move || {
            let font = crate::font::resolve(&theme_cfg, gnome_font.as_deref());
            let (palette, dark) = palette::resolve(&theme_cfg, system_dark, accent);
            let _ = tx.unbounded_send(Msg::ThemeResolved {
                font,
                palette,
                dark,
            });
        });
    }

    fn apply_theme(
        &mut self,
        font: crate::font::UiFont,
        p: Palette,
        dark: bool,
        cx: &mut Context<Self>,
    ) {
        if cx.try_global::<crate::font::UiFont>() != Some(&font) {
            log::info!("UI font: {:?}", font.family.as_deref().unwrap_or("default"));
            // Restore gpui-kit's default family when switching back to `system`, and use
            // `Theme::update` so kit paint tokens stay in step.
            let family = font
                .family
                .clone()
                .unwrap_or_else(|| SharedString::from(".SystemUIFont"));
            gpui_kit::component::theme::Theme::update(cx, |t| t.font_family = family);
            cx.set_global(font);
            cx.notify();
        }
        // Appearance and file-watch events repeat; only repaint and log on a real change.
        if cx.try_global::<Palette>() == Some(&p) {
            return;
        }
        log::info!("theme applied ({})", if dark { "dark" } else { "light" });
        palette::apply(&p, dark, cx);
        cx.notify();
    }
}

/// Read and decode one entry into a texture. `(None, None)` means cancelled. Runs on the pool.
fn decode_entry(
    src: &dyn MediaSource,
    entry: &MediaEntry,
    want: Want,
    cfg: &Config,
    cancel: Option<flashraw::CancelToken>,
    screen: Option<(u32, u32)>,
) -> (Option<Tex>, Option<String>) {
    let t = std::time::Instant::now();
    let res = src
        .read_bytes(entry)
        .and_then(|b| decode::decode(&b, &entry.name, want, cfg, cancel, screen));
    match res {
        Ok(mut d) => {
            let source_w = d.full_width.unwrap_or(d.width);
            log::debug!(
                "decoded {} {}x{} {:?} in {} ms",
                entry.name,
                d.width,
                d.height,
                d.stage,
                t.elapsed().as_millis()
            );
            match to_render(d.width, d.height, d.take_frames()) {
                Some(img) => (
                    Some(Tex {
                        img,
                        info: Arc::new(d.info),
                        stage: d.stage,
                        source_w,
                    }),
                    None,
                ),
                None => (None, Some(format!("{}: bad pixel buffer", entry.name))),
            }
        }
        Err(e)
            if e.downcast_ref::<flashraw::Error>()
                .is_some_and(|e| matches!(e, flashraw::Error::Cancelled)) =>
        {
            log::debug!("cancelled full RAW development of {}", entry.name);
            (None, None)
        }
        Err(e) => {
            log::warn!("decode failed: {}: {e:#}", entry.name);
            (None, Some(format!("{}: {e:#}", entry.name)))
        }
    }
}

/// True once `pos` is more than `TOOLBAR_DEAD_ZONE` from `anchor`, which the first call sets.
/// Resets the anchor when it fires, so the next hidden period measures afresh.
fn past_dead_zone(anchor: &mut Option<Point<Pixels>>, pos: Point<Pixels>) -> bool {
    let d = pos - *anchor.get_or_insert(pos);
    let past = f32::from(d.x).hypot(f32::from(d.y)) > TOOLBAR_DEAD_ZONE;
    if past {
        *anchor = None;
    }
    past
}

/// Cache key of `name` in the source at `location` (see `Viewer::key`).
fn entry_key(location: &std::path::Path, name: &str) -> String {
    format!("{}\0{}", location.display(), name)
}

/// For an image file (not an archive): its folder and its own entry, so it can be shown before
/// the folder scan. Blocking metadata calls.
fn priority_entry(path: &Path) -> Option<(PathBuf, MediaEntry)> {
    if !path.is_file() {
        return None;
    }
    let canon = std::fs::canonicalize(path)
        .inspect_err(|e| log::debug!("can't canonicalize {}: {e}", path.display()))
        .ok()?;
    if source::is_archive_path(&canon) {
        return None;
    }
    let name = canon.file_name()?.to_string_lossy().into_owned();
    let md = std::fs::metadata(&canon)
        .inspect_err(|e| log::debug!("no metadata for {}: {e}", canon.display()))
        .ok();
    let entry = MediaEntry {
        name,
        size: md.as_ref().map_or(0, |m| m.len()),
        modified: md.as_ref().and_then(|m| m.modified().ok()),
        created: md.and_then(|m| m.created().ok()),
    };
    Some((canon.parent().map(PathBuf::from).unwrap_or_default(), entry))
}

fn sort_listing(entries: &mut [MediaEntry], cfg: &Config) {
    source::sort_entries(entries, cfg.general.sort_by, cfg.general.sort_descending);
}

struct Initial {
    source: Arc<dyn MediaSource>,
    entries: Vec<MediaEntry>,
    image: Option<(Option<Tex>, Option<String>)>,
    scan_pending: bool,
}

enum Launch {
    Gallery(PathBuf),
    Image(anyhow::Result<Initial>),
}

/// Initial view state to install before the first Wayland frame.
pub struct Boot(Launch);

/// Start resolving and decoding the initial image on the pool. Gallery launches don't wait
/// for a full-size decode. The caller awaits this before requesting a GPUI window.
pub fn boot(
    cfg: &Arc<Config>,
    pool: &rayon::ThreadPool,
    path: PathBuf,
    gallery: bool,
) -> impl Future<Output = Boot> + use<> {
    if gallery {
        return Either::Left(ready(Boot(Launch::Gallery(path))));
    }
    let (tx, rx) = oneshot::channel();
    let cfg = cfg.clone();
    pool.spawn(move || {
        let _ = tx.send(prepare_image(&path, &cfg));
    });
    Either::Right(async move {
        Boot(Launch::Image(
            rx.await
                .context("startup decode did not finish")
                .and_then(|r| r),
        ))
    })
}

fn prepare_image(path: &Path, cfg: &Config) -> anyhow::Result<Initial> {
    let (source, entries, scan_pending) = match priority_entry(path) {
        Some((dir, entry)) => (
            Arc::new(DirSource::new(dir)) as Arc<dyn MediaSource>,
            vec![entry],
            true,
        ),
        None => {
            let mut opened = source::open_location(path, cfg.general.include_archives)?;
            sort_listing(&mut opened.entries, cfg);
            (opened.source, opened.entries, false)
        }
    };
    let image = entries
        .first()
        // shortcut: no window yet, so the first image decodes at source resolution; it is
        // still correct, just a larger texture. Persist the last screen size to shrink it too.
        .map(|entry| decode_entry(source.as_ref(), entry, Want::Fast, cfg, None, None));
    Ok(Initial {
        source,
        entries,
        image,
        scan_pending,
    })
}

/// Device-pixel size a screen copy must cover: the window's monitor, else the window itself.
fn screen_px(window: &Window, cx: &App) -> Option<(u32, u32)> {
    let logical = window
        .display(cx)
        .map(|d| d.bounds().size)
        .filter(|s| s.width > px(0.) && s.height > px(0.))
        .unwrap_or_else(|| window.viewport_size());
    let sf = window.scale_factor();
    let (w, h) = (
        (f32::from(logical.width) * sf).round() as u32,
        (f32::from(logical.height) * sf).round() as u32,
    );
    (w > 0 && h > 0).then_some((w, h))
}

/// BGRA pixels -> GPU-uploadable image (`None` if the buffer doesn't match the size).
fn to_render(w: u32, h: u32, frames: Vec<(Vec<u8>, u32)>) -> Option<Arc<RenderImage>> {
    let frames = frames
        .into_iter()
        .map(|(px, ms)| {
            let delay = image::Delay::from_numer_denom_ms(ms, 1);
            Some(image::Frame::from_parts(
                image::RgbaImage::from_raw(w, h, px)?,
                0,
                0,
                delay,
            ))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Arc::new(RenderImage::new(frames)))
}

/// How long frame `i` stays up. Browsers treat delays under 20 ms as 100 ms; so do we.
fn frame_delay(img: &RenderImage, i: usize) -> Duration {
    let (n, d) = img.delay(i).numer_denom_ms();
    match n / d.max(1) {
        ms if ms < 20 => Duration::from_millis(100),
        ms => Duration::from_millis(ms as u64),
    }
}

/// Subsequence match; consecutive and word-start hits score higher. `None` when not a match.
/// Fuzzy match score of the lowercase query `q` against `s` (`None`: no match).
fn fuzzy_score(q: &str, s: &str) -> Option<i64> {
    if q.is_empty() {
        return Some(0);
    }
    let s_l = s.to_lowercase();
    let mut score = 0i64;
    let mut last: Option<usize> = None;
    let mut it = s_l.char_indices().peekable();
    for qc in q.chars() {
        loop {
            let (i, c) = it.next()?;
            if c == qc {
                score += 1;
                if last.is_some_and(|l| l + c.len_utf8() >= i) {
                    score += 5;
                }
                if i == 0 || matches!(s_l.as_bytes()[i - 1], b'/' | b'_' | b'-' | b' ' | b'.') {
                    score += 3;
                }
                last = Some(i);
                break;
            }
        }
    }
    // Contiguous substring hits beat scattered subsequence hits.
    if s_l.contains(q) {
        score += 50;
    }
    Some(score * 100 - s.len() as i64)
}

// ---------------------------------------------------------------- rendering

/// Gallery columns and gap between cards: as many `tile`-wide cards as fit `width` with at
/// least `GRID_MIN_GAP` between them, the leftover width spread evenly into the gaps.
fn grid(width: f32, tile: f32) -> (usize, f32) {
    let avail = (width - 2. * GRID_INSET).max(tile);
    let cols = ((avail + GRID_MIN_GAP) / (tile + GRID_MIN_GAP))
        .floor()
        .max(1.) as usize;
    let gap = if cols > 1 {
        (avail - cols as f32 * tile) / (cols - 1) as f32
    } else {
        0.
    };
    (cols, gap)
}

/// Two lines of small text, height reserved so rows of tiles stay aligned; the end is cut
/// if wrapping still needs a third line.
fn two_lines(d: Div) -> Div {
    d.text_xs()
        .h(rems(0.75 * 1.618 * 2.))
        .line_clamp(2)
        .text_ellipsis()
}

/// `text` with its middle replaced by `…` so it fills at most two lines of `width`.
/// shortcut: measured on one unwrapped line with a 10% allowance for word-wrap slack; a name
/// that still wraps to three lines loses its end to the clamp. Shape per line if that shows.
fn two_line_middle(text: &str, width: Pixels, window: &Window, cx: &App) -> SharedString {
    let size = window.rem_size() * 0.75;
    let mut font = window.text_style().font();
    if let Some(family) = &cx.global::<crate::font::UiFont>().family {
        // SharedString: an Arc clone.
        font.family = family.clone();
    }
    let runs = [TextRun {
        len: text.len(),
        font: font.clone(),
        ..Default::default()
    }];
    let mut wrapper = cx.text_system().line_wrapper(font, size);
    let (cut, _) = wrapper.truncate_line(
        SharedString::from(text.to_string()),
        width * 1.8,
        "…",
        &runs,
        TruncateFrom::Middle,
    );
    cut
}

/// The last path component of an entry name (entries are relative paths in recursive
/// folders and archives).
fn base_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

fn pill(p: &Palette) -> Div {
    h_flex()
        .gap_3()
        .px_4()
        .py_2()
        .rounded_full()
        .bg(p.surface_container_high)
        .shadow_md()
        .text_color(p.on_surface)
        .text_sm()
}

fn badge(text: impl Into<SharedString>, p: &Palette, strong: bool) -> Div {
    div()
        .px_2()
        .rounded_full()
        .text_xs()
        .when(strong, |d| {
            d.bg(p.secondary_container)
                .text_color(p.on_secondary_container)
        })
        .when(!strong, |d| {
            d.bg(p.surface_container_highest)
                .text_color(p.on_surface_variant)
        })
        .child(text.into())
}

fn human_size(b: u64) -> String {
    match b {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.0} KB", b as f64 / 1024.),
        b => format!("{b} B"),
    }
}

/// Sort choices with their display names (settings page and info overlay).
const SORTS: &[(SortBy, &str)] = &[
    (SortBy::Natural, "Name (natural)"),
    (SortBy::Name, "Name"),
    (SortBy::Modified, "Modified"),
    (SortBy::Created, "Created"),
    (SortBy::Size, "Size"),
    (SortBy::Random, "Random"),
];

/// Whether a released key is the last key of one of these bindings (`ctrl-i`, `g g`, `i`).
fn is_bound(bindings: &[&str], key: &str) -> bool {
    bindings.iter().any(|b| {
        let last = b.split_whitespace().last().unwrap_or("");
        // `shift--` ends in the `-` key itself.
        let k = match last.rsplit_once('-') {
            Some((_, "")) => "-",
            Some((_, k)) => k,
            None => last,
        };
        k == key
    })
}

/// `2026-12-08 20:27 UTC`, without a date-time dependency.
fn utc_minutes(t: SystemTime) -> String {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60
    )
}

fn icon_action<A: Action + Clone>(
    id: &'static str,
    label: &'static str,
    icon: IconName,
    action: A,
    p: &Palette,
    cx: &App,
) -> gpui_kit::component::button::Button {
    material::icon_button(id, label, icon, p, false, cx)
        .on_click(move |_, window, cx| window.dispatch_action(Box::new(action.clone()), cx))
}

/// Build a cached `CHECKER_TILE × CHECKER_TILE` BGRA checkerboard texture for transparent images.
fn build_checker_tile(c1: Hsla, c2: Hsla) -> Option<Arc<RenderImage>> {
    let to_bgra = |c: Hsla| {
        let rgb = c.to_rgb();
        [
            (rgb.b * 255.).round() as u8,
            (rgb.g * 255.).round() as u8,
            (rgb.r * 255.).round() as u8,
            (rgb.a * 255.).round() as u8,
        ]
    };
    let (b1, b2) = (to_bgra(c1), to_bgra(c2));
    let n = CHECKER_TILE as usize;
    let cell = CHECKER_CELL as usize;
    let mut buf = vec![0u8; n * n * 4];
    for y in 0..n {
        let row_parity = (y / cell) & 1;
        let row_off = y * n * 4;
        for x in 0..n {
            let px_bytes = if ((x / cell) & 1) == row_parity {
                b1
            } else {
                b2
            };
            let off = row_off + x * 4;
            buf[off..off + 4].copy_from_slice(&px_bytes);
        }
    }
    to_render(CHECKER_TILE, CHECKER_TILE, vec![(buf, 0)])
}

impl Viewer {
    fn render_canvas(&mut self, p: &Palette, window: &mut Window) -> AnyElement {
        let img = self.shown.as_ref().map(|s| s.view.clone());
        let frame = img
            .as_ref()
            .map_or(0, |i| self.frame.min(i.frame_count().saturating_sub(1)));
        let zoom = self.effective_zoom(window);
        let sf = window.scale_factor();
        let pan = self.pan;
        let checker = if self.cfg.theme.canvas_background == CanvasBg::Checkerboard {
            let (c1, c2) = (p.surface_container, p.hover);
            if !matches!(&self.checker_tex, Some((a, b, _)) if *a == c1 && *b == c2) {
                if let Some((_, _, old)) = self.checker_tex.take() {
                    self.pending_drop.push(old);
                }
                self.checker_tex = build_checker_tile(c1, c2).map(|t| (c1, c2, t));
            }
            self.checker_tex.as_ref().map(|(_, _, t)| t.clone())
        } else {
            None
        };
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let Some(img) = img else { return };
                let sz = img.size(0);
                let isz = size(
                    px(sz.width.0 as f32 * zoom / sf),
                    px(sz.height.0 as f32 * zoom / sf),
                );
                let origin = bounds.center() + pan - point(isz.width / 2., isz.height / 2.);
                let ib = Bounds { origin, size: isz };
                if let Some(tile) = checker {
                    let vis = bounds.intersect(&ib);
                    let step = px(CHECKER_TILE as f32);
                    let mut y = vis.origin.y;
                    while y < vis.bottom() {
                        let mut x = vis.origin.x;
                        while x < vis.right() {
                            let tb = Bounds::new(point(x, y), size(step, step));
                            let clip = tb.intersect(&vis);
                            // Arc clone of the cached 240×240 checkerboard tile.
                            let _ = window.paint_image(
                                clip,
                                tb,
                                Corners::default(),
                                tile.clone(),
                                0,
                                false,
                            );
                            x += step;
                        }
                        y += step;
                    }
                }
                let _ = window.paint_image(bounds, ib, Corners::default(), img, frame, false);
            },
        )
        .size_full()
        .into_any_element()
    }

    fn render_gallery(
        &mut self,
        p: &Palette,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let saved = config::tile_size(self.cfg.view.gallery_tile_size);
        let tile = self.tile_drag.unwrap_or(saved);
        // Follow a file reload; a drag in progress owns the slider.
        if self.tile_drag.is_none() && self.tile_slider.read(cx).value().end() != saved {
            self.tile_slider
                .update(cx, |s, cx| s.set_value(saved, window, cx));
        }
        let tree_w = self.tree_width(width);
        let (cols, gap) = grid(f32::from(width - tree_w), tile);
        if self.gallery_cols != cols {
            self.gallery_cols = cols;
            self.gallery_scroll
                .scroll_to_item(self.index / cols, ScrollStrategy::Center);
        }
        let rows = self.entries.len().div_ceil(cols);
        // Grow tile height when desktop font scale exceeds 16 px rem so labels never crush thumbnails.
        let rem = f32::from(window.rem_size());
        let extra_label = (rem - 16.).max(0.) * (0.75 * 1.618 * 2.);
        let tile_h = tile + extra_label;
        if (self.gallery_labels.0 - tile).abs() > 0.5 || (self.gallery_labels.1 - rem).abs() > 0.1 {
            self.gallery_labels = (tile, rem, HashMap::new());
        }
        let p = *p;
        let list = uniform_list(
            "gallery",
            rows,
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                this.gallery_visible = range.start * cols..range.end * cols;
                let rows = range
                    .map(|row| {
                        let cells = (row * cols..((row + 1) * cols).min(this.entries.len()))
                            .map(|i| {
                                this.request_thumb(i);
                                let thumb = this.thumbs.get(&i).map(|t| t.0.clone());
                                let selected = i == this.index;
                                let label = base_name(&this.entries[i].name);
                                // Cached SharedString (Arc clone) per visible entry so scrolling
                                // doesn't re-shape labels on every frame.
                                let display = this
                                    .gallery_labels
                                    .2
                                    .entry(i)
                                    .or_insert_with(|| {
                                        two_line_middle(label, px(tile - 20.), window, cx)
                                    })
                                    .clone();
                                v_flex()
                                    .id(("cell", i))
                                    .role(gpui_kit::accesskit::Role::GridCell)
                                    .aria_label(label.to_string())
                                    .aria_selected(selected)
                                    .flex_none()
                                    .w(px(tile))
                                    .h(px(tile_h))
                                    .p_2()
                                    .gap_1()
                                    .rounded_xl()
                                    .bg(if selected {
                                        p.secondary_container
                                    } else {
                                        p.surface_container_low
                                    })
                                    .text_color(if selected {
                                        p.on_secondary_container
                                    } else {
                                        p.on_surface_variant
                                    })
                                    .border_2()
                                    .border_color(if selected {
                                        p.primary
                                    } else {
                                        gpui_kit::transparent_black()
                                    })
                                    .hover(|s| {
                                        if selected {
                                            s.bg(p.secondary_container)
                                        } else {
                                            s.bg(p.hover).text_color(p.on_hover)
                                        }
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_h_0()
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .overflow_hidden()
                                            .child(match thumb {
                                                Some(t) => img(ImageSource::Render(t))
                                                    .size_full()
                                                    .object_fit(ObjectFit::Contain)
                                                    .into_any_element(),
                                                None => div()
                                                    .size_full()
                                                    .rounded_lg()
                                                    .bg(p.surface_container_highest)
                                                    .into_any_element(),
                                            }),
                                    )
                                    .child(two_lines(div().flex_none().w_full()).child(display))
                                    .on_click(cx.listener(move |v, e: &ClickEvent, _, cx| {
                                        v.set_index(i, cx);
                                        if e.click_count() >= 2 {
                                            v.set_gallery(false, cx);
                                        }
                                    }))
                            })
                            .collect::<Vec<_>>();
                        h_flex()
                            .h(px(tile_h + GRID_INSET))
                            .px(px(GRID_INSET))
                            .gap(px(gap))
                            .children(cells)
                    })
                    .collect();
                this.start_thumbs();
                rows
            }),
        )
        .track_scroll(&self.gallery_scroll)
        .flex_1()
        .min_w_0()
        .h_full();
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_2()
                    .gap_2()
                    .flex_wrap()
                    .justify_between()
                    .bg(p.surface_container)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .text_ellipsis_middle()
                                    .child(self.source.source_label()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.on_surface_variant)
                                    .child(format!("{} images", self.entries.len())),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                material::icon_button(
                                    "folder-tree-toggle",
                                    if self.tree.open {
                                        "Hide folders"
                                    } else {
                                        "Show folders"
                                    },
                                    if self.tree.open {
                                        IconName::PanelLeftClose
                                    } else {
                                        IconName::PanelLeftOpen
                                    },
                                    &p,
                                    self.tree.open,
                                    cx,
                                )
                                .on_click(cx.listener(
                                    |v, _, _, cx| {
                                        v.tree.open = !v.tree.open;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(self.tile_size_popover(&p, tile, cx))
                            .child(self.viewer_tools(&p, cx)),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(tree_w > px(0.), |d| {
                        d.child(self.render_tree(&p, tree_w, cx))
                    })
                    .child(list),
            )
            .into_any_element()
    }

    /// Top-bar icon button opening a card-size slider.
    fn tile_size_popover(&self, p: &Palette, tile: f32, cx: &Context<Self>) -> Popover {
        let slider = self.tile_slider.clone();
        let p = *p;
        Popover::new("tile-size")
            .anchor(Anchor::TopRight)
            .trigger(material::icon_button(
                "tile-size-trigger",
                "Card size",
                IconName::LayoutGrid,
                &p,
                false,
                cx,
            ))
            .content(move |_, _, _| {
                v_flex()
                    .w(px(240.))
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .text_sm()
                            .child(div().text_color(p.on_surface).child("Card size"))
                            .child(
                                div()
                                    .text_color(p.on_surface_variant)
                                    .child(format!("{tile:.0} px")),
                            ),
                    )
                    .child(Slider::new(&slider).accessibility_label("Card size"))
            })
    }

    fn viewer_tools(&self, p: &Palette, cx: &Context<Self>) -> Div {
        h_flex()
            .gap_1()
            .child(icon_action(
                "view-mode",
                if self.gallery { "Canvas" } else { "Gallery" },
                if self.gallery {
                    IconName::Frame
                } else {
                    IconName::GalleryVerticalEnd
                },
                ToggleGallery,
                p,
                cx,
            ))
            .child(icon_action(
                "find-file",
                "Jump to file",
                IconName::Search,
                OpenPalette,
                p,
                cx,
            ))
            .child(
                material::icon_button(
                    "inspect-file",
                    "Information",
                    IconName::Info,
                    p,
                    self.info_visible(),
                    cx,
                )
                .disabled(self.entries.get(self.index).is_none())
                .on_click(cx.listener(|v, _, _, cx| v.pin_info(cx))),
            )
            .child(icon_action(
                "open-settings",
                "Settings",
                IconName::Settings,
                OpenSettings,
                p,
                cx,
            ))
    }

    fn render_toolbar(
        &self,
        p: &Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        if self.gallery || !self.toolbar_visible() {
            return None;
        }
        let e = self.entries.get(self.index)?;
        let zoom = (self.effective_zoom(window) * self.shown_scale() * 100.).round();
        // The name column's width is only known after layout; use last frame's.
        let measured = self.toolbar_name_w.clone();
        let name_w = measured.get();
        let name = base_name(&e.name);
        let status = h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .px_2()
            .text_xs()
            .text_color(p.on_surface_variant)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(two_lines(div().w_full()).text_color(p.on_surface).child(
                        if name_w > px(0.) {
                            two_line_middle(name, name_w, window, cx)
                        } else {
                            SharedString::from(name.to_string())
                        },
                    ))
                    .on_children_prepainted(move |b, window, _| {
                        if let Some(b) = b.first()
                            && (b.size.width - measured.get()).abs() > px(0.5)
                        {
                            measured.set(b.size.width);
                            window.refresh();
                        }
                    }),
            )
            .when(self.source.is_archive(), |d| {
                d.child(
                    two_lines(div().flex_none().max_w(px(108.)))
                        .text_color(p.on_surface_variant)
                        .child(two_line_middle(
                            &self.source.source_label(),
                            px(108.),
                            window,
                            cx,
                        )),
                )
            });
        let status = match self.shown.as_ref().map(|s| s.base.stage) {
            Some(Stage::RawPreview) => status.child(badge("RAW (Preview)", p, false).flex_none()),
            Some(Stage::RawFull) => status.child(badge("RAW", p, true).flex_none()),
            _ => status,
        };
        let status = status.when(
            self.error.is_none()
                && self
                    .shown
                    .as_ref()
                    .is_none_or(|s| s.key.0 != self.key(self.index)),
            |d| d.child(div().flex_none().text_color(p.primary).child("Loading…")),
        );
        let status = status.child(
            v_flex()
                .flex_none()
                .items_end()
                .child(format!("{} / {}", self.index + 1, self.entries.len()))
                .child(format!("{zoom}%")),
        );
        Some(
            material::toolbar(p)
                .id("toolbar")
                .bg(p
                    .surface_container_high
                    .opacity(config::alpha(self.cfg.toolbar.opacity)))
                .occlude()
                .on_hover(cx.listener(|v, hovered: &bool, _, cx| {
                    v.pill_hover = *hovered;
                    // Leaving it starts the idle countdown afresh.
                    if !*hovered && v.cfg.toolbar.show == ToolbarShow::Mouse {
                        v.poke_toolbar(cx);
                    }
                    cx.notify();
                }))
                .flex()
                .flex_col()
                .gap_1()
                .w_full()
                .max_w(px(440.))
                .child(status)
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap_1()
                        .justify_center()
                        .child(
                            h_flex()
                                .gap_1()
                                .child(icon_action(
                                    "zoom-out",
                                    "Zoom out",
                                    IconName::Minus,
                                    ZoomOut,
                                    p,
                                    cx,
                                ))
                                .child(icon_action(
                                    "fit-image",
                                    "Fit to window",
                                    IconName::Maximize,
                                    Fit,
                                    p,
                                    cx,
                                ))
                                .child(icon_action(
                                    "zoom-in",
                                    "Zoom in",
                                    IconName::Plus,
                                    ZoomIn,
                                    p,
                                    cx,
                                )),
                        )
                        .child(self.viewer_tools(p, cx).child({
                            let (label, icon) = match self.cfg.toolbar.show {
                                ToolbarShow::Mouse => {
                                    ("Toolbar: show on mouse movement", IconName::MousePointer)
                                }
                                ToolbarShow::Always => ("Toolbar: always shown", IconName::Pin),
                                ToolbarShow::Key => {
                                    ("Toolbar: hidden, toggle with key", IconName::EyeOff)
                                }
                            };
                            material::icon_button("toolbar-show", label, icon, p, false, cx)
                                .on_click(cx.listener(|v, _, _, cx| v.cycle_toolbar_show(cx)))
                        })),
                ),
        )
    }

    /// The info overlay: file name, position in the folder, folder totals, then image and EXIF
    /// details for the image on screen (the gallery shows only the file and folder parts).
    fn render_info(
        &self,
        p: &Palette,
        workspace: &Workspace,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let e = self.entries.get(self.index)?;
        let row = |k: &str, v: String| {
            h_flex()
                .flex_none()
                .gap_3()
                .items_start()
                .justify_between()
                .child(
                    div()
                        .min_w_0()
                        .text_color(p.on_surface_variant)
                        .child(k.to_string()),
                )
                .child(div().min_w_0().text_right().child(v))
        };
        let section = |t: &str| material::section(t.to_string(), p);
        let n = self.entries.len();
        let total = self.total_bytes;
        let order = SORTS
            .iter()
            .find(|s| s.0 == self.cfg.general.sort_by)
            .map_or("", |s| s.1);
        let mut card = v_flex()
            .id(("info-details", self.index))
            .min_h_0()
            .overflow_y_scroll()
            .gap_1()
            .px_4()
            .pb_4()
            .text_sm()
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(2)
                    .child(e.name.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(p.on_surface_variant)
                    .child(self.source.source_label()),
            )
            .child(section("Folder"))
            .child(row(
                "Position",
                format!(
                    "{} of {n} ({}%)",
                    self.index + 1,
                    (self.index + 1) * 100 / n.max(1)
                ),
            ))
            .child(row("Images", n.to_string()))
            .child(row("Total size", human_size(total)))
            .child(row(
                "Sorted by",
                format!(
                    "{order} {}",
                    if self.cfg.general.sort_descending {
                        "↓"
                    } else {
                        "↑"
                    }
                ),
            ));
        if let Some(t) = e.modified {
            card = card.child(row("Modified", utc_minutes(t)));
        }
        let shown = self
            .shown
            .as_ref()
            .filter(|s| !self.gallery && s.key.0 == self.key(self.index));
        if let Some(s) = shown {
            let i = &s.base.info;
            card = card
                .child(section("Image"))
                .child(row("Resolution", format!("{} × {}", i.width, i.height)))
                .child(row("Format", i.format.to_string()))
                .child(row("File size", human_size(i.file_size)))
                .child(row("Color space", i.color_space.clone()));
            if !i.exif.is_empty() {
                card = card.child(section("EXIF"));
            }
            for (k, v) in &i.exif {
                card = card.child(row(k, v.clone()));
            }
        }
        let outer = v_flex()
            .id("info-panel")
            .role(gpui_kit::accesskit::Role::Complementary)
            .aria_label("Information")
            .absolute()
            .occlude()
            .overflow_hidden()
            .text_color(p.on_surface)
            .on_scroll(cx.listener(|v, _, _, cx| {
                if v.cfg.overlay.trigger == OverlayTrigger::Mouse {
                    v.poke_info(cx);
                }
                cx.stop_propagation();
            }));
        let header = h_flex()
            .flex_none()
            .justify_between()
            .gap_2()
            .pl_4()
            .pr_2()
            .py_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_base()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Information"),
            )
            .child({
                let (label, icon) = match self.cfg.overlay.style {
                    InfoStyle::Panel => ("Float as card", IconName::PictureInPicture2),
                    InfoStyle::Floating => ("Dock as panel", IconName::PanelRight),
                };
                h_flex()
                    .gap_1()
                    .child(
                        material::icon_button("info-style", label, icon, p, false, cx)
                            .on_click(cx.listener(|v, _, _, cx| v.toggle_info_style(cx))),
                    )
                    .child(
                        material::icon_button(
                            "close-info",
                            "Close information",
                            IconName::Close,
                            p,
                            false,
                            cx,
                        )
                        .on_click(cx.listener(|v, _, window, cx| {
                            v.show_info = false;
                            v.info_held = false;
                            v.info_mouse = None;
                            window.focus(&v.focus, cx);
                            cx.notify();
                        })),
                    )
            });
        Some(if let Some(dock) = workspace.dock {
            // M3 side/bottom sheet: one divider on the edge that faces the image.
            let divided = if dock.left() > px(0.) {
                outer.border_l_1()
            } else if dock.top() > px(0.) {
                outer.border_t_1()
            } else if workspace.origin.x > px(0.) {
                outer.border_r_1()
            } else {
                outer.border_b_1()
            };
            divided
                .left(dock.left())
                .top(dock.top())
                .w(dock.size.width)
                .h(dock.size.height)
                .bg(p.surface_container)
                .border_color(p.outline_variant)
                .child(header)
                .child(card.flex_1())
        } else if self.cfg.overlay.style == InfoStyle::Floating {
            // Never docked in this style, so the image region is the whole window.
            let vp = workspace.content;
            let w = px(300.).min(vp.width - px(24.)).max(px(160.));
            let pos = self
                .info_pos
                .unwrap_or(point(vp.width - w - px(12.), px(12.)));
            // Keep the header reachable after a window resize.
            let pos = point(
                pos.x.min(vp.width - w).max(px(0.)),
                pos.y.min(vp.height - px(56.)).max(px(0.)),
            );
            outer
                .left(pos.x)
                .top(pos.y)
                .w(w)
                .max_h((vp.height - pos.y - px(12.)).max(px(56.)))
                .rounded_2xl()
                .bg(p
                    .surface_container_high
                    .opacity(config::alpha(self.cfg.overlay.floating_opacity)))
                .shadow_md()
                .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                    v.drag_info(e, cx);
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|v, _: &MouseUpEvent, _, _| v.info_drag = None),
                )
                .child(header.cursor(CursorStyle::OpenHand).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        v.info_drag = Some((e.position, pos));
                        cx.stop_propagation();
                    }),
                ))
                .child(card)
        } else {
            outer
                .top_3()
                .right_3()
                .w((workspace.content.width * 0.64).min(px(256.)))
                .max_h(workspace.content.height * 0.56)
                .pt_3()
                .rounded_2xl()
                .bg(p.surface_container_high)
                .shadow_md()
                .child(card)
        })
    }

    /// Move the floating Information card while its header is dragged; true while dragging.
    fn drag_info(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some((start, pos0)) = self.info_drag else {
            return false;
        };
        if e.pressed_button != Some(MouseButton::Left) {
            // The release happened outside any listener (e.g. off the window).
            self.info_drag = None;
            return false;
        }
        self.info_pos = Some(pos0 + (e.position - start));
        cx.notify();
        true
    }

    fn render_palette(&self, p: &Palette, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let st = self.palette.as_ref()?;
        let matches = &st.matches;
        let sel = st.sel.min(matches.len().saturating_sub(1));
        let list = matches.iter().take(12).enumerate().filter_map(|(n, &i)| {
            let name = self.entries.get(i)?.name.clone();
            Some(
                div()
                    .id(("jump-result", n))
                    .role(gpui_kit::accesskit::Role::ListBoxOption)
                    .aria_label(name.clone())
                    .aria_selected(n == sel)
                    .cursor_pointer()
                    .px_4()
                    .py_2()
                    .rounded_xl()
                    .when(n == sel, |d| {
                        d.bg(p.secondary_container)
                            .text_color(p.on_secondary_container)
                    })
                    .when(n != sel, |d| {
                        d.hover(|s| s.bg(p.hover).text_color(p.on_hover))
                    })
                    .child(div().truncate().child(name))
                    .on_click(cx.listener(move |v, _, window, cx| {
                        if let Some(state) = &mut v.palette {
                            state.sel = n;
                        }
                        v.on_confirm(&Confirm, window, cx);
                    })),
            )
        });
        Some(
            material::dialog(p)
                .id("jump-palette")
                .role(gpui_kit::accesskit::Role::Dialog)
                .aria_label("Jump to file")
                .flex()
                .flex_col()
                .w(px(560.))
                .max_w_full()
                .max_h_full()
                .gap_2()
                .p_3()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .id("jump-query")
                        .role(gpui_kit::accesskit::Role::SearchInput)
                        .aria_label("Jump to file")
                        .aria_placeholder("Jump to file…")
                        .aria_value(st.query.clone())
                        .flex_none()
                        .gap_3()
                        .min_w_0()
                        .pl_4()
                        .pr_1()
                        .py_1()
                        .rounded_full()
                        .border_2()
                        .border_color(p.primary)
                        .bg(p.surface_container_highest)
                        .child(
                            gpui_kit::component::Icon::new(IconName::Search)
                                .text_color(p.on_surface_variant),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .when(st.query.is_empty(), |d| d.text_color(p.on_surface_variant))
                                .child(if st.query.is_empty() {
                                    "Jump to file…".to_string()
                                } else {
                                    st.query.clone()
                                }),
                        )
                        .child(
                            material::icon_button(
                                "close-search",
                                "Close search",
                                IconName::Close,
                                p,
                                false,
                                cx,
                            )
                            .on_click(cx.listener(
                                |v, _, window, cx| {
                                    v.palette = None;
                                    window.focus(&v.focus, cx);
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .child(
                    v_flex()
                        .id("search-results")
                        .role(gpui_kit::accesskit::Role::ListBox)
                        .aria_label("Matching files")
                        .track_scroll(&st.scroll)
                        .min_h_0()
                        .overflow_y_scroll()
                        .gap_1()
                        .when(matches.is_empty(), |d| {
                            d.child(
                                div()
                                    .px_4()
                                    .py_3()
                                    .text_sm()
                                    .text_color(p.on_surface_variant)
                                    .child("No matching files"),
                            )
                        })
                        .children(list),
                ),
        )
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for img in self.pending_drop.drain(..) {
            let _ = window.drop_image(img);
        }
        if self.title.is_empty() {
            log::debug!("startup: first frame at {} ms", crate::since_start());
        }
        if self.shown.is_some() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                log::debug!("startup: image rendered at {} ms", crate::since_start())
            });
        }
        if !self.prefetch_armed && (self.shown.is_some() || self.error.is_some()) {
            self.prefetch_armed = true;
            // Runs at the frame after this one, i.e. once this frame has been presented.
            let view = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = view.update(cx, |v, _| {
                    log::debug!("startup: prefetch opened at {} ms", crate::since_start());
                    v.prefetch_open = true;
                    v.prefetch();
                });
            });
        }
        self.screen = screen_px(window, cx).or(self.screen);
        self.ensure_resolution(window, cx);
        let p = *cx.global::<Palette>();
        let font = cx.global::<crate::font::UiFont>();
        window.set_rem_size(font.rem.unwrap_or(px(16.)));
        // SharedString: an Arc clone per frame.
        let family = font.family.clone();
        let workspace = self.workspace(window.viewport_size());
        let pure_black =
            window.is_fullscreen() || self.cfg.theme.canvas_background == CanvasBg::PureBlack;
        let bg = if pure_black && !self.gallery {
            gpui_kit::black()
        } else {
            p.surface
        };
        let title = self.entries.get(self.index).map_or_else(
            || format!("{}rapidimg", crate::title_prefix()),
            |e| format!("{}{} — rapidimg", crate::title_prefix(), e.name),
        );
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }

        let body = if self.gallery {
            self.render_gallery(&p, workspace.content.width, window, cx)
        } else {
            self.render_canvas(&p, window)
        };
        let waiting = (!self.gallery && self.error.is_none() && !self.entries.is_empty())
            .then(|| self.key(self.index))
            .filter(|k| self.shown.as_ref().is_none_or(|s| &s.key.0 != k));
        match waiting {
            Some(k) if self.wait.as_ref().is_none_or(|w| w.0 != k) => {
                let delay = cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(LOADING_DELAY_MS))
                        .await;
                    let _ = this.update(cx, |v, cx| {
                        if let Some(w) = &mut v.wait {
                            w.1 = None;
                        }
                        cx.notify();
                    });
                });
                self.wait = Some((k, Some(delay)));
            }
            Some(_) => {}
            None => self.wait = None,
        }
        let spinner = self.wait.as_ref().is_some_and(|w| w.1.is_none());
        let message = self.error.clone().or_else(|| {
            (self.loading_source && self.entries.is_empty()).then(|| "Loading…".into())
        });

        div()
            .id("rapidimg")
            .key_context(match &self.settings {
                Some(SettingsState {
                    capture: Some(_), ..
                }) => CAPTURE_CONTEXT,
                Some(_) => SETTINGS_CONTEXT,
                None if self.palette.is_some() => PALETTE_CONTEXT,
                None => CONTEXT,
            })
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(bg)
            .text_color(p.on_surface)
            .when_some(family, |d, f| d.font_family(f))
            .on_action(cx.listener(Self::on_next))
            .on_action(cx.listener(Self::on_prev))
            .on_action(cx.listener(Self::on_first))
            .on_action(cx.listener(Self::on_last))
            .on_action(cx.listener(Self::on_next_folder))
            .on_action(cx.listener(Self::on_prev_folder))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_fit))
            .on_action(cx.listener(Self::on_actual))
            .on_action(cx.listener(Self::on_pan_left))
            .on_action(cx.listener(Self::on_pan_right))
            .on_action(cx.listener(Self::on_pan_up))
            .on_action(cx.listener(Self::on_pan_down))
            .on_action(cx.listener(Self::on_rotate_cw))
            .on_action(cx.listener(Self::on_rotate_ccw))
            .on_action(cx.listener(Self::on_flip_h))
            .on_action(cx.listener(Self::on_flip_v))
            .on_action(cx.listener(Self::on_toggle_raw))
            .on_action(cx.listener(Self::on_toggle_gallery))
            .on_action(cx.listener(Self::on_toggle_info))
            .on_action(cx.listener(Self::on_toggle_pill))
            .on_action(cx.listener(Self::on_fullscreen))
            .on_action(cx.listener(Self::on_trash))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_open_palette))
            .on_action(cx.listener(Self::on_move_up))
            .on_action(cx.listener(Self::on_move_down))
            .on_action(cx.listener(Self::on_confirm))
            .on_action(cx.listener(Self::on_palette_backspace))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_focus_tree))
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, window, cx| {
                if v.settings_key_down(e, window, cx) {
                    return;
                }
                let Some(p) = &mut v.palette else { return };
                let ks = &e.keystroke;
                if ks.modifiers.control || ks.modifiers.alt || ks.modifiers.platform {
                    return;
                }
                if let Some(ch) = ks
                    .key_char
                    .as_ref()
                    .filter(|c| !c.chars().any(char::is_control))
                {
                    p.query.push_str(ch);
                    p.sel = 0;
                    p.scroll.set_offset(Point::default());
                    v.refresh_palette();
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_key_up(cx.listener(|v, e: &KeyUpEvent, _, cx| {
                if v.info_held && is_bound(&keys::keys_for(&v.cfg, "toggle_info"), &e.keystroke.key)
                {
                    v.info_held = false;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    if v.gallery || v.palette.is_some() || v.settings.is_some() {
                        return;
                    }
                    if e.click_count == 2 {
                        let actual = 1. / v.shown_scale();
                        v.mode = if matches!(v.mode, ViewMode::Zoom(z) if (z - actual).abs() < 1e-3 * actual) {
                            ViewMode::Preset(v.cfg.view.default_size)
                        } else {
                            ViewMode::Zoom(actual)
                        };
                        v.pan = Point::default();
                        v.maybe_full_on_zoom(1.01);
                        cx.notify();
                    } else {
                        v.drag = Some((e.position, v.pan));
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _: &MouseUpEvent, _, _| {
                    v.drag = None;
                    v.info_drag = None;
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|v, _: &MouseDownEvent, _, cx| {
                    let g = !v.gallery;
                    v.set_gallery(g, cx);
                }),
            )
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, window, cx| {
                if v.drag_info(e, cx) {
                    return;
                }
                let workspace = v.workspace(window.viewport_size());
                let inside = workspace.contains_canvas_point(e.position);
                if inside && v.settings.is_none() && v.palette.is_none() {
                    if v.cfg.overlay.trigger == OverlayTrigger::Mouse {
                        v.poke_info(cx);
                    }
                    // A shown toolbar stays up on any movement; a hidden one needs the dead zone.
                    if v.cfg.toolbar.show == ToolbarShow::Mouse
                        && !v.gallery
                        && (v.toolbar_mouse.is_some()
                            || past_dead_zone(&mut v.toolbar_anchor, e.position))
                    {
                        v.poke_toolbar(cx);
                    }
                }
                if let Some((start, pan0)) = v.drag {
                    if e.pressed_button == Some(MouseButton::Left) {
                        v.pan = pan0 + (e.position - start);
                        cx.notify();
                    } else {
                        // The release happened outside the window.
                        v.drag = None;
                    }
                }
            }))
            .on_scroll(cx.listener(|v, e: &ScrollEvent, window, cx| {
                if v.gallery || v.palette.is_some() || v.settings.is_some() {
                    return;
                }
                let dy = f32::from(e.delta.pixel_delta(px(20.)).y);
                if e.modifiers.control || v.cfg.navigation.scroll_action == ScrollAction::Zoom {
                    let at = v.workspace(window.viewport_size()).local(e.position);
                    v.zoom_at(1.0015f32.powf(dy), Some(at), window, cx);
                } else {
                    v.scroll_accum += dy;
                    if v.scroll_accum.abs() >= 40. {
                        let d = if v.scroll_accum > 0. { -1 } else { 1 };
                        v.scroll_accum = 0.;
                        v.step(d, cx);
                    }
                }
            }))
            .child(
                div()
                    .absolute()
                    .left(workspace.origin.x)
                    .top(workspace.origin.y)
                    .w(workspace.content.width)
                    .h(workspace.content.height)
                    .overflow_hidden()
                    .child(body)
                    .when_some(message, |d, m| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(if self.error.is_some() {
                                    pill(&p)
                                        .id("canvas-status")
                                        .role(gpui_kit::accesskit::Role::Alert)
                                        .bg(p.error_container)
                                        .text_color(p.on_error_container)
                                        .child(m)
                                } else {
                                    pill(&p)
                                        .id("canvas-status")
                                        .role(gpui_kit::accesskit::Role::Status)
                                        .child(m)
                                }),
                        )
                    })
                    .when(spinner, |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(if self.reduced_motion {
                                    pill(&p)
                                        .id("canvas-loading")
                                        .role(gpui_kit::accesskit::Role::Status)
                                        .child("Loading…")
                                        .into_any_element()
                                } else {
                                    // M3 contained loading indicator: readable over any photo.
                                    div()
                                        .size(px(56.))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(p.surface_container_high)
                                        .shadow_md()
                                        .child(
                                            ProgressCircle::new("canvas-loading")
                                                .loading(true)
                                                .color(p.primary)
                                                .with_size(gpui_kit::component::Size::Size(px(
                                                    36.,
                                                )))
                                                .accessibility_label("Loading image"),
                                        )
                                        .into_any_element()
                                }),
                        )
                    })
                    .when_some(self.render_toolbar(&p, window, cx), |d, toolbar| {
                        d.child(
                            h_flex()
                                .absolute()
                                .bottom_4()
                                .left_2()
                                .right_2()
                                .justify_center()
                                .child(toolbar),
                        )
                    })
                    .when_some(self.edge.as_ref().map(|e| e.0.clone()), |d, text| {
                        d.child(
                            h_flex()
                                .absolute()
                                .top_4()
                                .left_0()
                                .right_0()
                                .justify_center()
                                .child(
                                    pill(&p)
                                        .id("edge-feedback")
                                        .role(gpui_kit::accesskit::Role::Status)
                                        .child(text),
                                ),
                        )
                    })
                    .when_some(
                        self.toast
                            .as_ref()
                            .map(|t| (t.text.clone(), t.undo.is_some())),
                        |d, (text, undo)| {
                            let bottom = if !self.gallery && self.toolbar_visible() {
                                px(136.)
                            } else {
                                px(24.)
                            };
                            d.child(
                                h_flex()
                                    .absolute()
                                    .bottom(bottom)
                                    .left_0()
                                    .right_0()
                                    .justify_center()
                                    .child(
                                        pill(&p)
                                            .id("viewer-toast")
                                            .role(gpui_kit::accesskit::Role::Alert)
                                            .bg(p.on_surface)
                                            .text_color(p.surface)
                                            .child(text)
                                            .when(undo, |d| {
                                                d.child(
                                                    material::inverse_text_button("undo", &p, cx)
                                                        .label("Undo")
                                                        .on_click(cx.listener(|v, _, _, _| {
                                                            v.undo_trash()
                                                        })),
                                                )
                                            }),
                                    ),
                            )
                        },
                    ),
            )
            .when_some(
                self.info_visible()
                    .then(|| self.render_info(&p, &workspace, cx))
                    .flatten(),
                |d, info| d.child(info),
            )
            .children(self.render_settings(&p, window, cx))
            .when_some(self.render_palette(&p, cx), |d, pal| {
                d.child(
                    div()
                        .id("jump-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(p.shadow.opacity(0.35))
                        // The palette stops its own clicks, so this fires only outside it.
                        .on_click(cx.listener(|v, _, window, cx| {
                            v.palette = None;
                            window.focus(&v.focus, cx);
                            cx.notify();
                        }))
                        .flex()
                        .justify_center()
                        .items_start()
                        .pt(px(40.))
                        .pb_4()
                        .px_3()
                        .child(pal),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DockSide, Viewer, Workspace, base_name, fuzzy_score, grid, is_bound, past_dead_zone,
        settings::action_label, utc_minutes,
    };
    use gpui_kit::{Bounds, Pixels, Size, point, px, size};
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn gallery_grid_fills_width() {
        // 1000 px: old 180 px pitch gave 5 columns and a ragged right edge.
        let (cols, gap) = grid(1000., 168.);
        assert_eq!(cols, 5);
        assert!((5. * 168. + 4. * gap + 24. - 1000.).abs() < 1e-3);
        assert_eq!(grid(1100., 168.).0, 6);
        assert_eq!(grid(100., 168.), (1, 0.));
        assert_eq!(base_name("a/b/c.jpg"), "c.jpg");
        assert_eq!(base_name("c.jpg"), "c.jpg");
    }

    #[test]
    fn fuzzy() {
        assert!(fuzzy_score("ch2", "ch02/001.jpg").is_some());
        assert!(fuzzy_score("zz", "ch02/001.jpg").is_none());
        assert!(fuzzy_score("001", "ch02/001.jpg") > fuzzy_score("001", "0a0b1.jpg"));
    }

    #[test]
    fn info_pane_stays_outside_the_media_region() {
        let vp = size(px(1280.), px(840.));
        for side in [
            DockSide::Left,
            DockSide::Right,
            DockSide::Top,
            DockSide::Bottom,
        ] {
            let ws = Workspace::new(vp, Some(side));
            let pane = ws.dock.unwrap();
            let media = Bounds::new(ws.origin, ws.content);
            assert!(!media.intersects(&pane), "{side:?}");
            // Together they tile the viewport.
            let area = |s: Size<Pixels>| f32::from(s.width) * f32::from(s.height);
            assert_eq!(area(ws.content) + area(pane.size), area(vp), "{side:?}");
            assert!(ws.contains_canvas_point(ws.origin));
            assert!(!ws.contains_canvas_point(pane.center()));
        }
        let top = Workspace::new(vp, Some(DockSide::Top));
        assert_eq!(
            top.local(point(px(10.), top.origin.y)),
            point(px(10.), px(0.))
        );

        let hidden = Workspace::new(vp, None);
        assert_eq!(hidden.content, vp);
        assert!(hidden.dock.is_none());

        // Narrow windows fall back from side docks to a bottom dock so the header never clips.
        let narrow = Workspace::new(size(px(360.), px(280.)), Some(DockSide::Right));
        let pane = narrow.dock.unwrap();
        assert_eq!(pane.size.width, px(360.));
        assert_eq!(pane.origin.y, narrow.content.height);
    }

    #[test]
    fn overlay_helpers() {
        assert!(is_bound(&["i"], "i"));
        assert!(is_bound(&["ctrl-i", "shift--"], "-"));
        assert!(!is_bound(&["g g"], "i"));
        assert_eq!(
            utc_minutes(UNIX_EPOCH + Duration::from_secs(1_796_761_622)),
            "2026-12-08 20:27 UTC"
        );
        assert_eq!(action_label("toggle_info"), "Toggle info");
    }

    #[test]
    fn dead_zone_ignores_jitter() {
        let mut a = None;
        assert!(!past_dead_zone(&mut a, point(px(100.), px(100.))));
        assert!(!past_dead_zone(&mut a, point(px(105.), px(104.))));
        assert!(past_dead_zone(&mut a, point(px(109.), px(100.))));
        assert_eq!(a, None);
    }

    #[test]
    fn prefetch_window_wraps() {
        assert!(Viewer::in_window(0, 2, 10, 2, 1, true));
        assert!(!Viewer::in_window(0, 3, 10, 2, 1, true));
        assert!(Viewer::in_window(0, 9, 10, 2, 1, true));
        assert!(!Viewer::in_window(0, 9, 10, 2, 1, false));
        assert!(!Viewer::in_window(0, 8, 10, 2, 1, true));
        assert!(!Viewer::in_window(0, 0, 0, 2, 1, true));
    }
}
