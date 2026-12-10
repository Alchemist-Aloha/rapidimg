//! The egui viewer: navigation state, the decode/prefetch scheduler, the texture cache and
//! every action, ported from the GPUI frontend's `viewer.rs` with the same behavior.
//! Rendering lives in [`render`], the settings dialog in [`settings`], the gallery folder
//! tree in [`tree`].
//!
//! Threading: decodes run on the dedicated rayon pool and report back through a channel
//! drained at the start of each frame (`Msg`); each send also requests a repaint. Every job
//! carries the source `epoch`, so results from a folder the user already left are dropped.
//! GPUI's timer tasks are deadlines here (`Timers`), checked every frame; the frame loop
//! sleeps until the nearest one with `request_repaint_after`. Textures are created on the
//! pool (`Context::load_texture` is thread-safe) and freed when their last handle drops.

mod render;
mod settings;
mod tree;

use crate::keys::{self, Keymap, Keystroke, Matcher, Outcome};
use crate::material::Icons;
use crate::portal::Portal;
use crate::theme::{self, Faces, Palette, Type};
use eframe::egui::{self, Color32, ColorImage, Pos2, Rect, TextureHandle, Vec2, pos2, vec2};
use rapidimg_core::cache::{ByteLru, Weigh};
use rapidimg_core::config::{
    self, Boundary, Config, DisplaySize, DockSide, Edit, InfoStyle, MemoryPolicy, OverlayTrigger,
    RawMode, SortBy, ToolbarShow,
};
use rapidimg_core::decode::{self, ImageInfo, Stage, Want};
use rapidimg_core::launch::{self, entry_key, priority_entry, sort_listing};
use rapidimg_core::source::{self, DirSource, MediaEntry, MediaSource};
use rapidimg_core::ui::{RESCAN_DEBOUNCE_MS, THUMB, TOOLBAR_DEAD_ZONE, in_window};
use rapidimg_core::{font, keymap, palette as core_palette};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// The window split into the image region and the optional Information panel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Workspace {
    /// Top-left of the image region in window coordinates.
    pub origin: Pos2,
    pub content: Vec2,
    pub dock: Option<Rect>,
}

impl Workspace {
    pub fn new(viewport: Vec2, dock: Option<DockSide>) -> Self {
        let Some(side) = dock else {
            return Self {
                origin: Pos2::ZERO,
                content: viewport,
                dock: None,
            };
        };
        // Side docks need room for the header and metadata rows; fall back to bottom on narrow windows.
        let side = match side {
            DockSide::Left | DockSide::Right if viewport.x < 600. => DockSide::Bottom,
            other => other,
        };
        let w = (viewport.x * 0.33).clamp(220., 344.);
        let h = (viewport.y * 0.44).min(300.);
        let (origin, content, pane) = match side {
            DockSide::Right => (
                Pos2::ZERO,
                vec2(viewport.x - w, viewport.y),
                Rect::from_min_size(pos2(viewport.x - w, 0.), vec2(w, viewport.y)),
            ),
            DockSide::Left => (
                pos2(w, 0.),
                vec2(viewport.x - w, viewport.y),
                Rect::from_min_size(Pos2::ZERO, vec2(w, viewport.y)),
            ),
            DockSide::Bottom => (
                Pos2::ZERO,
                vec2(viewport.x, viewport.y - h),
                Rect::from_min_size(pos2(0., viewport.y - h), vec2(viewport.x, h)),
            ),
            DockSide::Top => (
                pos2(0., h),
                vec2(viewport.x, viewport.y - h),
                Rect::from_min_size(Pos2::ZERO, vec2(viewport.x, h)),
            ),
        };
        Self {
            origin,
            content,
            dock: Some(pane),
        }
    }

    /// The image region in window coordinates.
    pub fn rect(&self) -> Rect {
        Rect::from_min_size(self.origin, self.content)
    }

    /// Window point -> image-region point.
    pub fn local(&self, p: Pos2) -> Pos2 {
        (p - self.origin).to_pos2()
    }

    pub fn contains_canvas_point(&self, p: Pos2) -> bool {
        let p = self.local(p);
        p.x >= 0. && p.y >= 0. && p.x < self.content.x && p.y < self.content.y
    }
}

type Key = (String, bool); // (location + entry name, is full RAW development)

/// A decoded image on the GPU: one texture per animation frame.
#[derive(Clone)]
pub(crate) struct Tex {
    frames: Arc<[(TextureHandle, u32)]>,
    size: [u32; 2],
    info: Arc<ImageInfo>,
    stage: Stage,
    /// Width of this decode before the screen copy shrank it (texture width when not shrunk).
    source_w: u32,
}

impl Tex {
    /// Texture pixels per source pixel: below 1 for a screen copy.
    fn scale(&self) -> f32 {
        self.size[0] as f32 / self.source_w.max(1) as f32
    }
}

impl Weigh for Tex {
    fn bytes(&self) -> usize {
        self.size[0] as usize * self.size[1] as usize * 4 * self.frames.len()
    }
}

#[derive(Clone)]
struct Thumb(TextureHandle);

impl Weigh for Thumb {
    fn bytes(&self) -> usize {
        let [w, h] = self.0.resolution();
        w * h * 4
    }
}

pub(crate) enum Msg {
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
        img: Option<TextureHandle>,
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
        font: font::UiFont,
        faces: Option<Faces>,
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
    /// A desktop setting from the portal.
    Portal(Portal),
}

/// Sends a `Msg` and wakes the frame loop.
#[derive(Clone)]
pub(crate) struct Tx {
    tx: Sender<Msg>,
    ctx: egui::Context,
}

impl Tx {
    fn send(&self, msg: Msg) {
        // The receiver is gone only while the app shuts down.
        let _ = self.tx.send(msg);
        self.ctx.request_repaint();
    }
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
pub(crate) enum At {
    Name(String),
    First,
    Last,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum ViewMode {
    /// Recomputed from the window size on every frame.
    Preset(DisplaySize),
    /// Device pixels per image pixel.
    Zoom(f32),
}

struct Shown {
    key: Key,
    base: Tex,
}

struct Toast {
    text: String,
    undo: Option<PathBuf>,
    until: Instant,
}

struct PaletteState {
    query: String,
    /// Entry indices matching `query`, best first; recomputed only when the query or the
    /// listing changes (scoring every entry per frame stalls large folders).
    matches: Vec<usize>,
    sel: usize,
    /// Scroll the selected row into view on the next frame.
    reveal: bool,
}

/// What the startup path hands the viewer before its first frame.
pub(crate) enum Launch {
    Gallery(PathBuf),
    Image(anyhow::Result<Initial>),
}

/// The launch decode, as textures.
pub(crate) struct Initial {
    pub source: Arc<dyn MediaSource>,
    pub entries: Vec<MediaEntry>,
    pub image: Option<(Option<Tex>, Option<String>)>,
    pub scan_pending: bool,
}

/// Everything the startup thread prepared before the window opened.
pub(crate) struct Boot {
    pub launch: Launch,
    pub faces: Option<Faces>,
}

/// GPUI timer tasks as deadlines (see the module docs).
#[derive(Default)]
struct Timers {
    /// Folder-watcher debounce for this epoch.
    rescan: Option<(Instant, u64)>,
    /// Full decode of `(idx, epoch)` after a pause (RAW development or source resolution).
    full: Option<(Instant, usize, u64)>,
    /// Next animation frame of the entry with this key.
    anim: Option<(Instant, String)>,
    /// Mouse-trigger Information hide.
    info_mouse: Option<Instant>,
    /// Mouse-mode toolbar hide.
    toolbar_mouse: Option<Instant>,
}

pub struct Viewer {
    cfg: Arc<Config>,
    pool: Arc<rayon::ThreadPool>,
    tx: Tx,
    rx: Receiver<Msg>,
    ctx: egui::Context,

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
    raw_cancel: Option<flashraw::CancelToken>,
    /// Shift+E pins the embedded RAW preview instead of the full development.
    raw_prefer_preview: bool,
    /// Preloaded sibling folders, indexed by `forward as usize` (`next_folder` boundary only).
    folders: [Option<Preload>; 2],
    /// Neighbour prefetch waits until the first image (or its error) has been presented.
    prefetch_open: bool,
    /// The frame that presents the first image (or error) ran; the next one opens prefetch.
    prefetch_armed: bool,
    /// Device pixels a screen copy must cover (monitor, else window); `None` before a window.
    screen: Option<(u32, u32)>,
    /// Largest texture side the GPU takes.
    max_texture: usize,

    shown: Option<Shown>,
    mode: ViewMode,
    pan: Vec2,
    rot: u8,
    flip_h: bool,
    flip_v: bool,
    /// Current animation frame.
    frame: usize,
    timers: Timers,

    /// Window size in logical px, scale factor and fullscreen state from the last frame.
    viewport: Vec2,
    ppp: f32,
    fullscreen: bool,

    title: String,
    gallery: bool,
    /// Gallery row to center on the next frame.
    gallery_scroll_to: Option<usize>,
    gallery_cols: usize,
    /// Memoized middle-truncated gallery labels for `(tile, rem)`, cleared on listing change.
    gallery_labels: (f32, f32, HashMap<usize, String>),
    /// Canvas loading indicator: the entry key being waited for, and when the indicator
    /// shows (`None`: showing), so fast decodes never flash it.
    wait: Option<(String, Option<Instant>)>,
    /// Gallery folder tree panel.
    tree: tree::FolderTree,
    /// Card size while the slider is dragged; saved to `view.gallery_tile_size` on release.
    tile_drag: Option<f32>,
    /// Info overlay pinned by the key (toggle and mouse triggers).
    show_info: bool,
    /// Hold trigger: the key is down.
    info_held: bool,
    settings: Option<settings::SettingsState>,
    /// Icon-only Settings rail preference for this app session.
    settings_rail_collapsed: bool,
    /// Checkerboard texture (two cells, repeated) and the colors it was built from.
    checker: Option<(Color32, Color32, TextureHandle)>,
    /// Portal accent color, used by the GNOME scheme.
    accent: Option<core_palette::Rgba>,
    /// Portal color scheme (GPUI's window appearance).
    system_dark: bool,
    /// Portal `org.gnome.desktop.interface font-name`, used by `theme.font = "gnome"`.
    gnome_font: Option<String>,
    /// Portal `enable-animations == false` (prefers reduced motion).
    reduced_motion: bool,
    /// The watcher covers `rapidimg.toml` (its directory existed when armed).
    watching_config: bool,
    /// Last parse error of `rapidimg.toml`; one save fires several events, report it once.
    config_err: Option<String>,
    /// The `toggle_pill` key flipped the toolbar from its `toolbar.show` default.
    pill_toggled: bool,
    /// A trash or restore job is running; further presses wait for it.
    trash_busy: bool,
    /// The pointer is over the toolbar (keeps a mouse-shown toolbar up).
    pill_hover: bool,
    /// Width of the toolbar's button row last frame, to centre it (GPUI `justify_center`).
    toolbar_row_w: f32,
    /// Where the pointer was first seen while the toolbar was hidden (dead-zone origin).
    toolbar_anchor: Option<Pos2>,
    /// Floating Information card position (window coordinates); `None` = top-right default.
    /// shortcut: not persisted across restarts; save it to the config if users ask.
    info_pos: Option<Pos2>,
    /// Card drag in progress: (pointer at press, card position at press).
    info_drag: Option<(Pos2, Pos2)>,
    /// Image drag in progress: (pointer at press, pan at press).
    drag: Option<(Pos2, Vec2)>,
    scroll_accum: f32,
    palette: Option<PaletteState>,
    toast: Option<Toast>,
    edge: Option<(String, Instant)>,

    /// Theme.
    pal: Palette,
    dark: bool,
    font: font::UiFont,
    faces: Option<Faces>,
    icons: Icons,

    keymap: Keymap,
    matcher: Matcher,
    /// The viewer asked the window to close.
    quit: bool,

    _dir_watcher: Option<notify::RecommendedWatcher>,
    _theme_watcher: Option<notify::RecommendedWatcher>,
}

impl Viewer {
    /// Create the startup view, with the initial image (or error) already available.
    pub fn new(
        ctx: &egui::Context,
        cfg: Arc<Config>,
        pool: Arc<rayon::ThreadPool>,
        boot: Boot,
    ) -> Self {
        let (tx, rx) = channel();
        let tx = Tx {
            tx,
            ctx: ctx.clone(),
        };
        let portal_tx = tx.clone();
        crate::portal::spawn(move |p| {
            portal_tx.tx.send(Msg::Portal(p)).is_ok() && {
                portal_tx.ctx.request_repaint();
                true
            }
        });
        // Text zoom and keyboard zoom are the viewer's own (ctrl-scroll zooms the image).
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let memory = cfg.memory_policy();
        let keymap = Keymap::new(&cfg);
        let default_size = cfg.view.default_size;
        let mut this = Self {
            memory,
            preload_revision: Arc::new(AtomicU64::new(0)),
            preload_running: 0,
            preload_queue: VecDeque::new(),
            cache: ByteLru::new(memory.image_bytes),
            thumbs: ByteLru::new(memory.thumb_bytes),
            keymap,
            matcher: Matcher::default(),
            cfg,
            pool,
            tx,
            rx,
            ctx: ctx.clone(),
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
            raw_cancel: None,
            raw_prefer_preview: false,
            folders: [None, None],
            prefetch_open: false,
            prefetch_armed: false,
            screen: None,
            max_texture: ctx.input(|i| i.max_texture_side),
            shown: None,
            mode: ViewMode::Preset(default_size),
            pan: Vec2::ZERO,
            rot: 0,
            flip_h: false,
            flip_v: false,
            frame: 0,
            timers: Timers::default(),
            viewport: vec2(1280., 840.),
            ppp: ctx.pixels_per_point(),
            fullscreen: false,
            title: String::new(),
            gallery: matches!(&boot.launch, Launch::Gallery(_)),
            gallery_scroll_to: None,
            gallery_cols: 6,
            gallery_labels: (0., 0., HashMap::new()),
            wait: None,
            tree: tree::FolderTree::default(),
            tile_drag: None,
            show_info: false,
            info_held: false,
            settings: None,
            settings_rail_collapsed: false,
            checker: None,
            accent: None,
            system_dark: true,
            gnome_font: None,
            reduced_motion: false,
            watching_config: false,
            config_err: None,
            pill_toggled: false,
            trash_busy: false,
            pill_hover: false,
            toolbar_row_w: 0.,
            toolbar_anchor: None,
            info_pos: None,
            info_drag: None,
            drag: None,
            scroll_accum: 0.,
            palette: None,
            toast: None,
            edge: None,
            pal: core_palette::resolve(&Default::default(), true, None)
                .0
                .into(),
            dark: true,
            font: font::UiFont::default(),
            faces: None,
            icons: Icons::default(),
            quit: false,
            _dir_watcher: None,
            _theme_watcher: None,
        };
        this.arm_watcher();
        this.reload_theme_sync(boot.faces);
        log::debug!(
            "startup: theme applied at {} ms",
            rapidimg_core::since_start()
        );
        this.start(boot.launch);
        this
    }

    fn type_scale(&self) -> Type {
        Type {
            rem: self.font.rem.unwrap_or(theme::DEFAULT_REM),
        }
    }

    // ------------------------------------------------------------ sources

    fn start(&mut self, launch: Launch) {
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
                self.on_msg(Msg::OpenFailed {
                    epoch,
                    err: format!("{e:#}"),
                });
                return;
            }
        };
        self.source = initial.source;
        self.entries = initial.entries;
        self.gallery_labels.2.clear();
        self.total_bytes = self.entries.iter().map(|e| e.size).sum();
        if let Some((tex, err)) = initial.image {
            self.on_msg(Msg::Image {
                epoch,
                preload_revision: None,
                key: (self.key(0), false),
                tex,
                err,
            });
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
    fn open(&mut self, path: PathBuf, at: Option<At>) {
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
            self.set_index(0);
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
        // Dropped handles free their textures.
        self.thumbs.rekey(f);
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
            tx.send(match res {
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
                    tx.send(Msg::Opened {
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
                    tx.send(Msg::Rescan { epoch });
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
        let state = font::noctalia_state_dir();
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
                tx.send(Msg::Config(cfg));
            } else if named("kdeglobals")
                || e.paths.iter().any(|p| match p.parent() {
                    Some(d) if d == cfg_root => false,
                    Some(d) if d == state => p.file_name().is_some_and(|f| f == "settings.toml"),
                    _ => true,
                })
            {
                // Other files directly in ~/.config only matter for the KDE scheme; of
                // Noctalia's state dir only `settings.toml` (its font) matters.
                tx.send(Msg::Theme);
            }
        });
        self._theme_watcher = watcher
            .inspect_err(|e| log::warn!("config and theme live reload disabled: {e}"))
            .ok()
            .map(|mut w| {
                use notify::Watcher;
                self.watching_config = false;
                for (p, recursive) in core_palette::watch_paths(&self.cfg.theme) {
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
    fn apply_config(&mut self, new: Config) {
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
            self.cache
                .set_limit(memory.image_bytes, |k| Some(k) == shown);
            let visible = &self.gallery_visible;
            self.thumbs
                .set_limit(memory.thumb_bytes, |i| visible.contains(i));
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
            self.keymap = Keymap::new(&c);
            self.matcher.reset();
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
            self.reload_theme();
        }
        if old.view.default_size != c.view.default_size {
            self.mode = ViewMode::Preset(c.view.default_size);
            self.pan = Vec2::ZERO;
        }
        if old.overlay.trigger != c.overlay.trigger {
            self.info_held = false;
            self.timers.info_mouse = None;
        }
        if old.toolbar.show != c.toolbar.show {
            // The key toggle means "opposite of the default", so it restarts with the mode.
            self.pill_toggled = false;
            self.timers.toolbar_mouse = None;
        }
        if old.performance.decode_threads != c.performance.decode_threads
            || (old.general.start_fullscreen, old.general.borderless)
                != (c.general.start_fullscreen, c.general.borderless)
        {
            log::info!("decode thread count and window settings take effect after a restart");
        }
        log::info!("configuration applied");
    }

    /// Settings page: apply `update` now and write `edits` to `rapidimg.toml` on the pool.
    fn save(&mut self, edits: Vec<Edit>, update: impl FnOnce(&mut Config)) {
        // The config is shared with pool jobs through the Arc; a change needs a new value.
        let mut new = (*self.cfg).clone();
        update(&mut new);
        self.apply_config(new);
        let tx = self.tx.clone();
        self.pool.spawn(move || {
            let err = config::write(&edits).err().map(|e| format!("{e:#}"));
            tx.send(Msg::Saved(err));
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

    fn drain(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            self.on_msg(msg);
        }
    }

    fn on_msg(&mut self, msg: Msg) {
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
                    self.schedule_full();
                    self.prefetch();
                } else if !self.entries.is_empty() {
                    self.set_index(idx);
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
                    self.finish_image(key, preload_revision, tex, err);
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
                        self.thumbs.insert(idx, Thumb(img), |i| visible.contains(i));
                    }
                }
                self.start_thumbs();
            }
            Msg::Rescan { epoch } if epoch == self.epoch => {
                // shortcut: a scan slower than the debounce can overlap the next; add an
                // in-flight flag if huge network folders show it.
                if self.timers.rescan.is_none() {
                    self.timers.rescan = Some((
                        Instant::now() + Duration::from_millis(RESCAN_DEBOUNCE_MS),
                        epoch,
                    ));
                }
            }
            Msg::Trashed {
                epoch,
                name,
                path,
                err,
            } => self.trashed(epoch, name, path, err),
            Msg::Restored { path, err } => self.restored(path, err),
            Msg::Theme => self.reload_theme(),
            Msg::ThemeResolved {
                font,
                faces,
                palette,
                dark,
            } => self.apply_theme(font, faces, palette, dark),
            Msg::Config(Ok(c)) => {
                self.config_err = None;
                self.apply_config(c)
            }
            Msg::Config(Err(e)) if self.config_err.as_ref() != Some(&e) => {
                log::error!("keeping current settings: {e}");
                self.toast(
                    format!("{} is invalid; settings unchanged", config::FILE_NAME),
                    None,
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
                self.toast("Couldn't save settings".into(), None);
            }
            Msg::Jump {
                epoch,
                forward,
                target,
            } => {
                if epoch == self.epoch {
                    self.finish_jump(forward, target);
                }
            }
            Msg::Tree { dir, children } => self.tree_listed(dir, children),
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
            Msg::Portal(p) => self.on_portal(p),
            _ => {}
        }
    }

    fn on_portal(&mut self, p: Portal) {
        match p {
            Portal::Dark(d) if d != self.system_dark => {
                self.system_dark = d;
                self.reload_theme();
            }
            Portal::Accent(a) if a != self.accent => {
                self.accent = a;
                self.reload_theme();
            }
            Portal::Font(f) => {
                self.gnome_font = Some(f);
                self.reload_theme();
            }
            Portal::ReducedMotion(r) => self.reduced_motion = r,
            _ => {}
        }
    }

    fn finish_image(
        &mut self,
        key: Key,
        preload_revision: Option<u64>,
        tex: Option<Tex>,
        err: Option<String>,
    ) {
        // A startup listing can move the current index after a job was queued.
        let cur = self.entries.get(self.index).map(|_| self.key(self.index));
        let is_current = cur.as_ref() == Some(&key.0);
        let Some(tex) = tex else {
            match err {
                Some(err) if is_current && !self.gallery => {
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
            return;
        }
        let showing_full = self
            .shown
            .as_ref()
            .is_some_and(|s| s.key.0 == key.0 && s.key.1);
        let show =
            is_current && !self.gallery && !(showing_full && !key.1 && !self.raw_prefer_preview);
        // Separate owners for the cache and the display share the textures.
        let display = show.then(|| (key.clone(), tex.clone()));
        let pinned = display
            .as_ref()
            .map(|(k, _)| k)
            .or_else(|| self.shown.as_ref().map(|s| &s.key));
        self.cache.insert(key, tex, |k| Some(k) == pinned);
        if let Some((key, tex)) = display {
            self.display(key, tex);
        }
    }

    fn set_index(&mut self, idx: usize) {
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
            self.timers.full = None;
            self.raw_prefer_preview = false;
            self.error = None;
        }
        if self.gallery {
            self.gallery_scroll_to = Some(idx / self.gallery_cols.max(1));
            return;
        }
        let k = self.key(idx);
        let cached = [(k.clone(), true), (k.clone(), false)]
            .into_iter()
            .find_map(|key| self.cache.get(&key).cloned().map(|t| (key, t)));
        match cached {
            Some((key, tex)) => self.display(key, tex),
            None => self.request(idx, Want::Fast),
        }
        self.prefetch();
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
                tx.send(Msg::Folder {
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
        let max_texture = self.max_texture;
        self.pool.spawn(move || {
            let needed = || {
                let cur = cur_a.load(Relaxed);
                epoch_a.load(Relaxed) == epoch
                    && (idx == Some(cur)
                        || revision.is_some_and(|r| revision_a.load(Relaxed) == r)
                            && idx.is_none_or(|idx| in_window(cur, idx, n, ahead, behind, wrap)))
            };
            let (tex, err) = if needed() {
                let result = decode_entry(
                    src.as_ref(),
                    &entry,
                    want,
                    &cfg,
                    cancel,
                    screen,
                    &tx.ctx,
                    max_texture,
                );
                if speculative && !needed() {
                    (None, None)
                } else {
                    result
                }
            } else {
                (None, None)
            };
            tx.send(Msg::Image {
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
                tx.send(Msg::Thumb {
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
                .map(|mut d| {
                    let pixels = std::mem::take(&mut d.pixels);
                    tx.ctx.load_texture(
                        "thumb",
                        color_image(d.width, d.height, &pixels),
                        egui::TextureOptions::LINEAR,
                    )
                });
            tx.send(Msg::Thumb {
                generation,
                idx,
                img,
            });
        });
    }

    /// Put a decoded texture on screen. Same entry (RAW preview -> full) hot-swaps in place.
    fn display(&mut self, key: Key, tex: Tex) {
        self.error = None;
        let same_entry = self.shown.as_ref().is_some_and(|s| s.key.0 == key.0);
        if same_entry {
            let old_w = self.shown.as_ref().map_or(1, |s| s.base.size[0].max(1));
            if let ViewMode::Zoom(z) = self.mode {
                self.mode = ViewMode::Zoom(z * old_w as f32 / tex.size[0].max(1) as f32);
            }
        } else {
            self.mode = ViewMode::Preset(self.cfg.view.default_size);
            self.pan = Vec2::ZERO;
            (self.rot, self.flip_h, self.flip_v) = (0, false, false);
            self.frame = 0;
        }
        self.shown = Some(Shown { key, base: tex });
        self.schedule_full();
        self.start_animation();
    }

    /// Advance animation frames on their own delays while this entry stays on screen.
    fn start_animation(&mut self) {
        self.timers.anim = None;
        let Some(s) = &self.shown else { return };
        let n = s.base.frames.len();
        if n <= 1 || self.gallery {
            return;
        }
        let delay = frame_delay(&s.base, self.frame.min(n - 1));
        self.timers.anim = Some((Instant::now() + delay, s.key.0.clone()));
    }

    /// After a pause on the shown entry, replace a RAW preview with the full development
    /// (`raw.decode_delay_ms`) or a screen copy with source resolution
    /// (`view.full_resolution_delay_ms`, 0 = off). A cached full decode shows at once.
    fn schedule_full(&mut self) {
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
            return self.display(k, t);
        }
        self.timers.full = Some((
            Instant::now() + Duration::from_millis(delay_ms),
            self.index,
            self.epoch,
        ));
    }

    // ------------------------------------------------------------ timers

    /// Fire due deadlines; returns the next one.
    fn tick(&mut self, now: Instant) -> Option<Instant> {
        if let Some((at, epoch)) = self.timers.rescan
            && now >= at
        {
            self.timers.rescan = None;
            if self.epoch == epoch {
                self.rescan();
            }
        }
        if let Some((at, idx, epoch)) = self.timers.full
            && now >= at
        {
            self.timers.full = None;
            if self.epoch == epoch && self.index == idx && !self.gallery {
                self.request(idx, Want::Full);
            }
        }
        if let Some((at, key)) = &self.timers.anim
            && now >= *at
        {
            let alive = self
                .shown
                .as_ref()
                .filter(|s| &s.key.0 == key)
                .map(|s| s.base.frames.len());
            self.timers.anim = None;
            if let Some(n) = alive.filter(|n| *n > 1) {
                self.frame = (self.frame + 1) % n;
                self.start_animation();
            }
        }
        if self.timers.info_mouse.is_some_and(|t| now >= t) {
            self.timers.info_mouse = None;
        }
        if self.timers.toolbar_mouse.is_some_and(|t| now >= t) {
            self.timers.toolbar_mouse = None;
        }
        if self.edge.as_ref().is_some_and(|e| now >= e.1) {
            self.edge = None;
        }
        if self.toast.as_ref().is_some_and(|t| now >= t.until) {
            self.toast = None;
        }
        if let Some((_, show)) = &mut self.wait
            && show.is_some_and(|t| now >= t)
        {
            *show = None;
        }
        let pending = self.matcher.expire(&self.keymap, self.key_context(), now);
        for a in pending {
            self.run(a);
        }
        [
            self.timers.rescan.as_ref().map(|t| t.0),
            self.timers.full.as_ref().map(|t| t.0),
            self.timers.anim.as_ref().map(|t| t.0),
            self.timers.info_mouse,
            self.timers.toolbar_mouse,
            self.edge.as_ref().map(|e| e.1),
            self.toast.as_ref().map(|t| t.until),
            self.wait.as_ref().and_then(|w| w.1),
            self.matcher.deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    // ------------------------------------------------------------ navigation

    fn step(&mut self, delta: isize) {
        let n = self.entries.len() as isize;
        if n == 0 {
            return;
        }
        let j = self.index as isize + delta;
        if (0..n).contains(&j) {
            return self.set_index(j as usize);
        }
        match self.cfg.navigation.folder_boundary {
            Boundary::Stop => self.flash_edge(if delta > 0 {
                "Last image"
            } else {
                "First image"
            }),
            Boundary::Wrap => self.set_index(j.rem_euclid(n) as usize),
            Boundary::NextFolder => self.jump_folder(delta > 0),
        }
    }

    fn jump_folder(&mut self, forward: bool) {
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
            self.on_msg(Msg::Opened {
                epoch,
                source,
                entries,
                at,
            });
            // shortcut: the listing may be minutes old; this rescan catches changes since.
            // Random order would reshuffle on a rescan, so it keeps the preloaded listing.
            if self.cfg.general.sort_by != SortBy::Random {
                self.rescan();
            }
            return self.flash_edge(&label);
        }
        // The tree walk can list many folders; find the target on the pool.
        let (tx, epoch, from) = (self.tx.clone(), self.epoch, from.to_path_buf());
        let archives = self.cfg.general.include_archives;
        self.pool.spawn(move || {
            let root = source::tree_root(&from);
            let target = source::neighbor_container(&from, forward, archives, &root);
            tx.send(Msg::Jump {
                epoch,
                forward,
                target,
            });
        });
    }

    /// The pool found (or did not find) the folder a jump goes to.
    fn finish_jump(&mut self, forward: bool, target: Option<PathBuf>) {
        match target {
            Some(next) => {
                let label = next
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.open(next, Some(if forward { At::First } else { At::Last }));
                self.flash_edge(&label);
            }
            None => self.flash_edge(if forward {
                "No next folder"
            } else {
                "No previous folder"
            }),
        }
    }

    fn flash_edge(&mut self, text: &str) {
        let until = Instant::now() + Duration::from_millis(rapidimg_core::ui::EDGE_MS);
        self.edge = Some((text.to_string(), until));
    }

    fn toast(&mut self, text: String, undo: Option<PathBuf>) {
        self.toast = Some(Toast {
            text,
            undo,
            until: Instant::now() + Duration::from_millis(rapidimg_core::ui::TOAST_MS),
        });
    }

    // ------------------------------------------------------------ view math

    fn workspace(&self) -> Workspace {
        let o = &self.cfg.overlay;
        let docked = o.style == InfoStyle::Panel
            && self.entries.get(self.index).is_some()
            && (self.show_info || self.info_held);
        let vp = self.viewport;
        Workspace::new(
            vp,
            docked.then_some(if vp.x >= vp.y {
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

    /// Size of the shown image after rotation, in texture pixels.
    fn view_size(&self) -> Option<Vec2> {
        let s = self.shown.as_ref()?;
        let (w, h) = (s.base.size[0] as f32, s.base.size[1] as f32);
        Some(if self.rot % 2 == 1 {
            vec2(h, w)
        } else {
            vec2(w, h)
        })
    }

    /// Swap a screen copy for the source-resolution decode once it would be magnified
    /// (zooming in, 100%, a window larger than the copy). RAW previews keep their own rules.
    fn ensure_resolution(&mut self) {
        let Some(s) = &self.shown else { return };
        if self.gallery
            || s.key.1
            || s.base.stage != Stage::Final
            || s.base.scale() >= 1.
            || self.effective_zoom() <= 1.001
        {
            return;
        }
        let full = (s.key.0.clone(), true);
        match self.cache.get(&full).cloned() {
            Some(t) => self.display(full, t),
            None => self.request(self.index, Want::Full),
        }
    }

    fn effective_zoom(&self) -> f32 {
        let (Some(s), Some(sz)) = (&self.shown, self.view_size()) else {
            return 1.;
        };
        let vp = self.workspace().content;
        let sf = self.ppp;
        let fw = vp.x * sf / sz.x.max(1.);
        let fh = vp.y * sf / sz.y.max(1.);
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

    /// Zoom by `factor` keeping the image point under `anchor` (image-region coordinates;
    /// the center when `None`) fixed.
    fn zoom_at(&mut self, factor: f32, anchor: Option<Pos2>) {
        let old = self.effective_zoom();
        let new = (old * factor).clamp(0.01, 64.);
        let vp = self.workspace().content;
        let center = (vp / 2.).to_pos2();
        let a = anchor.unwrap_or(center);
        // Keep the image point under the anchor fixed.
        let rel = a - center - self.pan;
        self.pan = a - center - rel * (new / old);
        self.mode = ViewMode::Zoom(new);
        self.maybe_full_on_zoom(new);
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
            self.timers.full = None;
            self.request(self.index, Want::Full);
        }
    }

    fn pan_by(&mut self, dx: f32, dy: f32) {
        let vp = self.workspace().content;
        self.pan.x += vp.x * dx;
        self.pan.y += vp.y * dy;
    }

    /// Double click: 100% ↔ the default size.
    fn toggle_actual(&mut self) {
        let actual = 1. / self.shown_scale();
        self.mode = if matches!(self.mode, ViewMode::Zoom(z) if (z - actual).abs() < 1e-3 * actual)
        {
            ViewMode::Preset(self.cfg.view.default_size)
        } else {
            ViewMode::Zoom(actual)
        };
        self.pan = Vec2::ZERO;
        self.maybe_full_on_zoom(1.01);
    }

    // ------------------------------------------------------------ actions

    /// The key context GPUI would be in.
    fn key_context(&self) -> keys::Context {
        match &self.settings {
            Some(s) if s.capture.is_some() => keys::Context::Capture,
            Some(_) => keys::Context::Settings,
            None if self.palette.is_some() => keys::Context::Palette,
            None => keys::Context::Main,
        }
    }

    /// Run a named action (keybindings and buttons).
    pub(crate) fn run(&mut self, action: &str) {
        match action {
            "next" => self.step(1),
            "prev" => self.step(-1),
            "first" => self.set_index(0),
            "last" => self.set_index(self.entries.len().saturating_sub(1)),
            "next_folder" => self.jump_folder(true),
            "prev_folder" => self.jump_folder(false),
            "zoom_in" => self.zoom_at(1.25, None),
            "zoom_out" => self.zoom_at(0.8, None),
            "fit" => {
                self.mode = ViewMode::Preset(DisplaySize::Fit);
                self.pan = Vec2::ZERO;
            }
            "actual" => {
                self.mode = ViewMode::Zoom(1. / self.shown_scale());
                self.pan = Vec2::ZERO;
            }
            "pan_left" => self.pan_by(0.15, 0.),
            "pan_right" => self.pan_by(-0.15, 0.),
            "pan_up" => self.pan_by(0., 0.15),
            "pan_down" => self.pan_by(0., -0.15),
            "rotate_cw" => self.rot = (self.rot + 1) % 4,
            "rotate_ccw" => self.rot = (self.rot + 3) % 4,
            // Flips apply before rotation, so mirror the axis the user sees.
            "flip_h" if self.rot % 2 == 1 => self.flip_v = !self.flip_v,
            "flip_h" => self.flip_h = !self.flip_h,
            "flip_v" if self.rot % 2 == 1 => self.flip_h = !self.flip_h,
            "flip_v" => self.flip_v = !self.flip_v,
            "toggle_raw" => self.toggle_raw(),
            "toggle_gallery" => self.set_gallery(!self.gallery),
            "toggle_info" => match self.cfg.overlay.trigger {
                // Key repeat re-fires this while held; the key-up handler clears it.
                OverlayTrigger::Hold => self.info_held = true,
                OverlayTrigger::Toggle | OverlayTrigger::Mouse => self.show_info = !self.show_info,
            },
            "toggle_pill" => self.pill_toggled = !self.pill_toggled,
            "fullscreen" => self
                .ctx
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!self.fullscreen)),
            "trash" => self.on_trash(),
            "undo" => self.undo_trash(),
            "quit" => self.quit = true,
            "escape" => self.on_escape(),
            "palette" => self.open_palette(),
            "move_up" => self.move_up(),
            "move_down" => self.move_down(),
            "confirm" => self.confirm(),
            "palette_backspace" => {
                if let Some(p) = &mut self.palette {
                    p.query.pop();
                    p.sel = 0;
                    p.reveal = true;
                    self.refresh_palette();
                }
            }
            "settings" => self.open_settings(),
            "focus_tree" => self.focus_tree(),
            other => log::debug!("unknown action {other}"),
        }
    }

    fn toggle_raw(&mut self) {
        let Some(s) = &self.shown else { return };
        if s.base.stage == Stage::Final {
            return;
        }
        let k = s.key.0.clone();
        self.raw_prefer_preview = s.base.stage == Stage::RawFull;
        let want = (k, !self.raw_prefer_preview);
        if let Some(t) = self.cache.get(&want).cloned() {
            self.display(want, t);
        } else if self.raw_prefer_preview {
            self.request(self.index, Want::Fast);
        } else {
            self.timers.full = None;
            self.request(self.index, Want::Full);
        }
    }

    fn set_gallery(&mut self, on: bool) {
        self.gallery = on;
        if on {
            self.timers.anim = None;
            self.preload_queue.clear();
            self.preload_revision.fetch_add(1, Relaxed);
            self.folders = [None, None];
        }
        if !on {
            self.gallery_visible = 0..0;
            self.thumbs.set_limit(self.memory.thumb_bytes, |_| false);
            self.tree.focused = false;
        }
        if on && let Some(t) = self.raw_cancel.take() {
            t.cancel()
        }
        self.set_index(self.index);
    }

    fn pin_info(&mut self) {
        self.show_info = !self.show_info;
        self.info_held = false;
        self.timers.info_mouse = None;
    }

    fn info_visible(&self) -> bool {
        self.show_info
            || match self.cfg.overlay.trigger {
                OverlayTrigger::Toggle => false,
                OverlayTrigger::Mouse => self.timers.info_mouse.is_some(),
                OverlayTrigger::Hold => self.info_held,
            }
    }

    /// When a hide timer started now fires (`overlay.hide_delay_ms`).
    fn hide_at(&self) -> Instant {
        Instant::now() + Duration::from_millis(self.cfg.overlay.hide_delay_ms)
    }

    /// Mouse trigger: show the overlay and restart its hide timer.
    fn poke_info(&mut self) {
        self.timers.info_mouse = Some(self.hide_at());
    }

    /// Mouse toolbar mode: show the toolbar and restart its hide timer.
    fn poke_toolbar(&mut self) {
        self.timers.toolbar_mouse = Some(self.hide_at());
    }

    fn toolbar_visible(&self) -> bool {
        match self.cfg.toolbar.show {
            ToolbarShow::Mouse => {
                self.pill_toggled || self.pill_hover || self.timers.toolbar_mouse.is_some()
            }
            ToolbarShow::Always => !self.pill_toggled,
            ToolbarShow::Key => self.pill_toggled,
        }
    }

    /// Toolbar button: cycle `toolbar.show` (mouse → always → key) and save it.
    fn cycle_toolbar_show(&mut self) {
        let next = match self.cfg.toolbar.show {
            ToolbarShow::Mouse => ToolbarShow::Always,
            ToolbarShow::Always => ToolbarShow::Key,
            ToolbarShow::Key => ToolbarShow::Mouse,
        };
        let edit = (
            vec!["toolbar".to_string(), "show".to_string()],
            config::item(&next),
        );
        self.save(vec![edit], |c| c.toolbar.show = next);
        let text = match next {
            ToolbarShow::Mouse => "Toolbar shows when the mouse moves".to_string(),
            ToolbarShow::Always => "Toolbar always shown".to_string(),
            ToolbarShow::Key => match keymap::keys_for(&self.cfg, "toggle_pill").first() {
                Some(k) => format!("Toolbar hidden — press {} to show", k.to_uppercase()),
                None => "Toolbar hidden".to_string(),
            },
        };
        self.flash_edge(&text);
    }

    /// Information header button: switch `overlay.style` between panel and floating card.
    fn toggle_info_style(&mut self) {
        let next = match self.cfg.overlay.style {
            InfoStyle::Panel => InfoStyle::Floating,
            InfoStyle::Floating => InfoStyle::Panel,
        };
        let edit = (
            vec!["overlay".to_string(), "style".to_string()],
            config::item(&next),
        );
        self.info_drag = None;
        self.save(vec![edit], |c| c.overlay.style = next);
    }

    fn on_trash(&mut self) {
        if self.trash_busy {
            return;
        }
        let Some(entry) = self.entries.get(self.index) else {
            return;
        };
        let Some(path) = self.source.file_path(entry) else {
            return self.toast("Can't delete inside an archive".into(), None);
        };
        // Moving to trash can copy across filesystems; never on the UI thread.
        self.trash_busy = true;
        let (tx, epoch, name) = (self.tx.clone(), self.epoch, entry.name.clone());
        self.pool.spawn(move || {
            let err = trash::delete(&path).err().map(|e| e.to_string());
            tx.send(Msg::Trashed {
                epoch,
                name,
                path,
                err,
            });
        });
    }

    fn trashed(&mut self, epoch: u64, name: String, path: PathBuf, err: Option<String>) {
        self.trash_busy = false;
        if let Some(e) = err {
            log::error!("trash failed for {}: {e}", path.display());
            return self.toast(format!("Trash failed: {e}"), None);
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
                self.set_index(next.min(self.entries.len() - 1));
            }
        }
        self.toast(format!("Moved {name} to trash"), Some(path));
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
            tx.send(Msg::Restored { path, err });
        });
    }

    fn restored(&mut self, path: PathBuf, err: Option<String>) {
        self.trash_busy = false;
        if let Some(e) = err {
            log::error!("restore of {} failed: {e}", path.display());
            return self.toast("Couldn't restore from trash".into(), None);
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
        );
    }

    fn on_escape(&mut self) {
        if self.settings.take().is_some() || self.palette.take().is_some() {
            self.tree.focused = false;
        } else if self.gallery {
            self.set_gallery(false);
        } else {
            self.quit = true;
        }
    }

    fn open_palette(&mut self) {
        self.palette = Some(PaletteState {
            query: String::new(),
            matches: Vec::new(),
            sel: 0,
            reveal: true,
        });
        self.tree.focused = false;
        self.refresh_palette();
    }

    fn move_up(&mut self) {
        if let Some(p) = &mut self.palette {
            p.sel = p.sel.saturating_sub(1);
            p.reveal = true;
        } else if self.gallery {
            self.set_index(self.index.saturating_sub(self.gallery_cols));
        }
    }

    fn move_down(&mut self) {
        if let Some(p) = &mut self.palette {
            p.sel = (p.sel + 1).min(
                p.matches
                    .len()
                    .min(rapidimg_core::ui::PALETTE_ROWS)
                    .saturating_sub(1),
            );
            p.reveal = true;
        } else if self.gallery {
            let j = self.index + self.gallery_cols;
            if j < self.entries.len() {
                self.set_index(j);
            }
        }
    }

    fn confirm(&mut self) {
        if let Some(p) = self.palette.take() {
            if let Some(&i) = p.matches.get(p.sel) {
                if self.gallery {
                    self.set_gallery(false);
                }
                self.set_index(i);
            }
        } else if self.gallery {
            self.set_gallery(false);
        }
    }

    /// Re-score the open palette's query against the listing.
    fn refresh_palette(&mut self) {
        let Some(st) = &mut self.palette else { return };
        st.matches = rapidimg_core::ui::palette_matches(
            &st.query,
            self.entries.iter().map(|e| e.name.as_str()),
        );
        st.sel = st.sel.min(st.matches.len().saturating_sub(1));
    }

    // ------------------------------------------------------------ input

    /// Keyboard input before egui sees it: bound keys run their action and are removed, so
    /// widgets only get keys the viewer leaves alone (GPUI's `stop_propagation`).
    pub fn filter_input(&mut self, raw: &mut egui::RawInput) {
        let now = Instant::now();
        let events = std::mem::take(&mut raw.events);
        let mut kept = Vec::with_capacity(events.len());
        for ev in events {
            if !self.key_event(&ev, now) {
                kept.push(ev);
            }
        }
        raw.events = kept;
    }

    /// Handle one input event; true when it was consumed.
    fn key_event(&mut self, ev: &egui::Event, now: Instant) -> bool {
        match ev {
            egui::Event::Key {
                key,
                pressed: false,
                ..
            } => {
                if self.info_held
                    && let Some(name) = keys::key_name(*key)
                    && keymap::is_bound(&keymap::keys_for(&self.cfg, "toggle_info"), name)
                {
                    self.info_held = false;
                }
                false
            }
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                let Some(ks) = Keystroke::from_event(*key, *modifiers) else {
                    return false;
                };
                // Key-down listeners first: settings capture, the tree, palette typing.
                if self.settings_key_down(&ks) {
                    return true;
                }
                if self.tree_key_down(&ks) {
                    return true;
                }
                let cx = self.key_context();
                match self.matcher.press(&self.keymap, cx, ks, now) {
                    Outcome::Actions(actions) => {
                        for a in actions {
                            self.run(a);
                        }
                        true
                    }
                    Outcome::Pending => true,
                    // Settings: unbound keys drive the dialog's own widgets.
                    Outcome::Unbound => {
                        cx == keys::Context::Palette && key_types_text(*key, *modifiers)
                    }
                }
            }
            egui::Event::Text(t) if self.palette.is_some() && self.settings.is_none() => {
                if let Some(p) = &mut self.palette
                    && !t.chars().any(char::is_control)
                {
                    p.query.push_str(t);
                    p.sel = 0;
                    p.reveal = true;
                    self.refresh_palette();
                }
                true
            }
            // Typed text only feeds the palette; egui never needs it here otherwise.
            egui::Event::Text(_) => self.settings.is_none(),
            _ => false,
        }
    }

    // ------------------------------------------------------------ theme

    fn reload_theme_sync(&mut self, faces: Option<Faces>) {
        let font = font::resolve(&self.cfg.theme, self.gnome_font.as_deref());
        let (p, dark) = core_palette::resolve(&self.cfg.theme, self.system_dark, self.accent);
        self.apply_theme(font, faces, p.into(), dark);
    }

    fn reload_theme(&mut self) {
        // Cloned to move into the decode pool so file I/O stays off the UI thread.
        let theme_cfg = self.cfg.theme.clone();
        let gnome_font = self.gnome_font.clone();
        let (accent, system_dark) = (self.accent, self.system_dark);
        let loaded = self.faces.clone();
        let tx = self.tx.clone();
        self.pool.spawn(move || {
            let font = font::resolve(&theme_cfg, gnome_font.as_deref());
            let faces = match &font.family {
                Some(f) if loaded.as_ref().is_some_and(|l| &l.family == f) => loaded,
                family => theme::find_faces(family.as_deref()),
            };
            let (palette, dark) = core_palette::resolve(&theme_cfg, system_dark, accent);
            tx.send(Msg::ThemeResolved {
                font,
                faces,
                palette: palette.into(),
                dark,
            });
        });
    }

    fn apply_theme(&mut self, font: font::UiFont, faces: Option<Faces>, p: Palette, dark: bool) {
        if self.font != font || self.faces != faces {
            log::info!("UI font: {:?}", font.family.as_deref().unwrap_or("default"));
            theme::install_fonts(&self.ctx, faces.as_ref());
            self.font = font;
            self.faces = faces;
            self.gallery_labels.2.clear();
        }
        // Appearance and file-watch events repeat; only repaint and log on a real change.
        if self.title.is_empty() || self.pal != p || self.dark != dark {
            if !self.title.is_empty() {
                log::info!("theme applied ({})", if dark { "dark" } else { "light" });
            }
            theme::apply(&self.ctx, &p, dark);
            self.pal = p;
            self.dark = dark;
        }
    }

    /// The window should close (quit action or Escape with nothing open).
    pub fn wants_quit(&self) -> bool {
        self.quit
    }
}

/// Keys that type into the palette query (their `Text` event follows).
fn key_types_text(key: egui::Key, m: egui::Modifiers) -> bool {
    !m.ctrl && !m.alt && !m.mac_cmd && keys::key_name(key).is_some_and(|k| k.chars().count() == 1)
        || key == egui::Key::Space
}

/// How long frame `i` stays up (see [`rapidimg_core::ui::frame_delay_ms`]).
fn frame_delay(t: &Tex, i: usize) -> Duration {
    Duration::from_millis(rapidimg_core::ui::frame_delay_ms(t.frames[i].1))
}

/// Straight RGBA -> egui's premultiplied `Color32`, in one parallel pass.
fn color_image(w: u32, h: u32, rgba: &[u8]) -> ColorImage {
    let mut px = Vec::new();
    rgba.par_chunks_exact(4)
        .map(|p| Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]))
        .collect_into_vec(&mut px);
    ColorImage::new([w as usize, h as usize], px)
}

/// Read and decode one entry into textures. `(None, None)` means cancelled. Runs on the pool.
#[allow(clippy::too_many_arguments)]
fn decode_entry(
    src: &dyn MediaSource,
    entry: &MediaEntry,
    want: Want,
    cfg: &Config,
    cancel: Option<flashraw::CancelToken>,
    screen: Option<(u32, u32)>,
    ctx: &egui::Context,
    max_texture: usize,
) -> (Option<Tex>, Option<String>) {
    match launch::decode_entry(src, entry, want, cfg, cancel, screen) {
        Ok(Some(d)) => tex_of(d, &entry.name, ctx, max_texture),
        Ok(None) => (None, None),
        Err(e) => (None, Some(e)),
    }
}

/// A decode converted to egui pixels, not yet on the GPU (the launch decode runs before
/// the window and its GL context exist).
pub(crate) struct Prepared {
    frames: Vec<(ColorImage, u32)>,
    size: [u32; 2],
    info: ImageInfo,
    stage: Stage,
    source_w: u32,
}

impl Prepared {
    /// Queue the frames for upload. Cheap; callable from any thread.
    pub fn upload(self, ctx: &egui::Context, name: &str) -> Tex {
        let frames: Arc<[(TextureHandle, u32)]> = self
            .frames
            .into_iter()
            .map(|(img, ms)| {
                (
                    ctx.load_texture(name, img, egui::TextureOptions::LINEAR),
                    ms,
                )
            })
            .collect();
        Tex {
            frames,
            size: self.size,
            info: Arc::new(self.info),
            stage: self.stage,
            source_w: self.source_w,
        }
    }
}

/// RGBA decode -> egui pixels (one image per frame). Images larger than the GPU's texture
/// limit are shrunk to fit, like a screen copy (`source_w` keeps the real width). Pool only.
pub(crate) fn prepare(
    mut d: decode::Decoded,
    name: &str,
    max_texture: usize,
) -> Result<Prepared, String> {
    let source_w = d.full_width.unwrap_or(d.width);
    let (mut w, mut h) = (d.width, d.height);
    let max = max_texture.max(1) as u32;
    let mut frames = d.take_frames();
    if w > max || h > max {
        let s = max as f32 / w.max(h) as f32;
        let (nw, nh) = (
            ((w as f32 * s) as u32).max(1),
            ((h as f32 * s) as u32).max(1),
        );
        for f in &mut frames {
            f.0 =
                decode::resize(&f.0, w, h, nw, nh, false).map_err(|e| format!("{name}: {e:#}"))?;
        }
        log::debug!("{name}: {w}x{h} exceeds the {max} px texture limit; shown at {nw}x{nh}");
        (w, h) = (nw, nh);
    }
    if frames
        .iter()
        .any(|f| f.0.len() != w as usize * h as usize * 4)
    {
        return Err(format!("{name}: bad pixel buffer"));
    }
    Ok(Prepared {
        frames: frames
            .into_iter()
            .map(|(px, ms)| (color_image(w, h, &px), ms))
            .collect(),
        size: [w, h],
        info: std::mem::take(&mut d.info),
        stage: d.stage,
        source_w,
    })
}

/// [`prepare`] and upload. Runs on the pool.
fn tex_of(
    d: decode::Decoded,
    name: &str,
    ctx: &egui::Context,
    max_texture: usize,
) -> (Option<Tex>, Option<String>) {
    match prepare(d, name, max_texture) {
        Ok(p) => (Some(p.upload(ctx, name)), None),
        Err(e) => (None, Some(e)),
    }
}

/// True once `pos` is more than `TOOLBAR_DEAD_ZONE` from `anchor`, which the first call sets.
/// Resets the anchor when it fires, so the next hidden period measures afresh.
fn past_dead_zone(anchor: &mut Option<Pos2>, pos: Pos2) -> bool {
    let d = pos - *anchor.get_or_insert(pos);
    let past = d.length() > TOOLBAR_DEAD_ZONE;
    if past {
        *anchor = None;
    }
    past
}

/// Texture coordinates of the displayed image's corners (top-left, top-right, bottom-right,
/// bottom-left) for `rot` quarter turns clockwise after the flips, as `decode::orient` would
/// lay the pixels out.
fn corner_uvs(rot: u8, flip_h: bool, flip_v: bool) -> [Pos2; 4] {
    [(0., 0.), (1., 0.), (1., 1.), (0., 1.)].map(|(x, y): (f32, f32)| {
        // Undo the rotation: display (x, y) -> the flipped image's (s, t).
        let (s, t) = match rot % 4 {
            1 => (y, 1. - x),
            2 => (1. - x, 1. - y),
            3 => (1. - y, x),
            _ => (x, y),
        };
        pos2(
            if flip_h { 1. - s } else { s },
            if flip_v { 1. - t } else { t },
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_pane_stays_outside_the_media_region() {
        let vp = vec2(1280., 840.);
        for side in [
            DockSide::Left,
            DockSide::Right,
            DockSide::Top,
            DockSide::Bottom,
        ] {
            let ws = Workspace::new(vp, Some(side));
            let pane = ws.dock.unwrap();
            let media = ws.rect();
            assert!(!media.intersects(pane.shrink(0.5)), "{side:?}");
            // Together they tile the viewport.
            assert_eq!(media.area() + pane.area(), vp.x * vp.y, "{side:?}");
            assert!(ws.contains_canvas_point(ws.origin));
            assert!(!ws.contains_canvas_point(pane.center()));
        }
        let top = Workspace::new(vp, Some(DockSide::Top));
        assert_eq!(top.local(pos2(10., top.origin.y)), pos2(10., 0.));
        let hidden = Workspace::new(vp, None);
        assert_eq!(hidden.content, vp);
        assert!(hidden.dock.is_none());
        // Narrow windows fall back from side docks to a bottom dock so the header never clips.
        let narrow = Workspace::new(vec2(360., 280.), Some(DockSide::Right));
        let pane = narrow.dock.unwrap();
        assert_eq!(pane.width(), 360.);
        assert_eq!(pane.min.y, narrow.content.y);
    }

    #[test]
    fn dead_zone_ignores_jitter() {
        let mut a = None;
        assert!(!past_dead_zone(&mut a, pos2(100., 100.)));
        assert!(!past_dead_zone(&mut a, pos2(105., 104.)));
        assert!(past_dead_zone(&mut a, pos2(109., 100.)));
        assert_eq!(a, None);
    }

    /// The mesh UVs show the same pixels `decode::orient` produces (the GPUI path).
    #[test]
    fn corner_uvs_match_orient() {
        // 2x1 image: red, green.
        let px = [255u8, 0, 0, 255, 0, 255, 0, 255];
        let sample = |uv: Pos2| if uv.x < 0.5 { 0 } else { 1 };
        for rot in 0..4u8 {
            for (fh, fv) in [(false, false), (true, false), (false, true), (true, true)] {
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
                let (mut p, mut w, mut h) = (px.to_vec(), 2u32, 1u32);
                for &o in &ops {
                    (p, w, h) = decode::orient(&p, w, h, o);
                }
                let uvs = corner_uvs(rot, fh, fv);
                // Top-left output pixel.
                let red_first = p[0] == 255;
                let tl = sample(pos2(
                    uvs[0].x * 0.75 + uvs[2].x * 0.25,
                    uvs[0].y * 0.75 + uvs[2].y * 0.25,
                ));
                assert_eq!(tl == 0, red_first, "rot {rot} fh {fh} fv {fv} ({w}x{h})");
            }
        }
    }
}
