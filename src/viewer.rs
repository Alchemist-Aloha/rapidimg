//! The single GPUI view: navigation state, the decode/prefetch scheduler, the texture cache,
//! and rendering of the canvas, gallery grid, settings page and Material 3 overlays.
//!
//! Threading: decodes run on the dedicated rayon pool and report back through an unbounded
//! channel drained on the UI thread (`Msg`). Every job carries the source `epoch`, so results
//! from a folder the user already left are dropped. See `docs/architecture.md`.

use crate::cache::{ByteLru, Weigh};
use crate::config::{
    self, Boundary, CanvasBg, Config, DisplaySize, Edit, OverlayTrigger, RawMode, ScrollAction,
    SortBy, ThemeMode,
};
use crate::decode::{self, ImageInfo, Stage, Want};
use crate::keys::{self, *};
use crate::palette::{self, Palette};
use crate::source::{self, DirSource, MediaEntry, MediaSource};
use anyhow::Context as _;
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use futures::channel::oneshot;
use futures::future::{Either, ready};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, SystemTime};

const THUMB: u32 = 256;
const CELL: f32 = 180.;

type Key = (String, bool); // (location + entry name, is full RAW development)

#[derive(Clone)]
struct Tex {
    img: Arc<RenderImage>,
    info: Arc<ImageInfo>,
    stage: Stage,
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
        tex: Option<Tex>,
        err: Option<String>,
    },
    Thumb {
        epoch: u64,
        idx: usize,
        img: Option<Arc<RenderImage>>,
    },
    Rescan {
        epoch: u64,
    },
    Theme,
    /// `rapidimg.toml` changed on disk (read on the watcher thread).
    Config(Result<Config, String>),
    /// A settings-page write finished.
    Saved(Option<String>),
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
    sel: usize,
}

struct SettingsState {
    /// Action whose next keystroke becomes its binding.
    capture: Option<&'static str>,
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
    index: usize,
    loading_source: bool,
    error: Option<String>,

    cache: ByteLru<Key, Tex>,
    inflight: HashSet<Key>,
    thumbs: ByteLru<usize, Thumb>,
    thumbs_inflight: HashSet<usize>,
    pending_drop: Vec<Arc<RenderImage>>,
    raw_cancel: Option<flashraw::CancelToken>,
    raw_timer: Option<Task<()>>,
    /// Shift+E pins the embedded RAW preview instead of the full development.
    raw_prefer_preview: bool,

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
    /// Info overlay pinned by the key (toggle and mouse triggers).
    show_info: bool,
    /// Hold trigger: the key is down.
    info_held: bool,
    /// Mouse trigger: shown until this hide timer fires.
    info_mouse: Option<Task<()>>,
    settings: Option<SettingsState>,
    /// Portal accent color, used by the GNOME scheme.
    accent: Option<Hsla>,
    /// The watcher covers `rapidimg.toml` (its directory existed when armed).
    watching_config: bool,
    /// Last parse error of `rapidimg.toml`; one save fires several events, report it once.
    config_err: Option<String>,
    pill_pinned: bool,
    pill_hover: bool,
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    scroll_accum: f32,
    palette: Option<PaletteState>,
    toast: Option<Toast>,
    edge: Option<(String, Task<()>)>,

    _dir_watcher: Option<notify::RecommendedWatcher>,
    _theme_watcher: Option<notify::RecommendedWatcher>,
    _appearance: Option<Subscription>,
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
            if let Ok(mut changes) = settings.receive_accent_color_changed().await {
                while let Some(c) = changes.next().await {
                    if !set(c, cx) {
                        break;
                    }
                }
            }
        });

        let mut this = Self {
            cache: ByteLru::new(cfg.performance.cache_limit_mb * 1024 * 1024),
            thumbs: ByteLru::new(128 * 1024 * 1024),
            cfg,
            focus,
            pool,
            tx,
            epoch: 1,
            epoch_atomic: Arc::new(AtomicU64::new(1)),
            cur_atomic: Arc::new(AtomicUsize::new(0)),
            source: Arc::new(DirSource::new(PathBuf::from("."))),
            entries: Vec::new(),
            index: 0,
            loading_source: true,
            error: None,
            inflight: HashSet::new(),
            thumbs_inflight: HashSet::new(),
            pending_drop: Vec::new(),
            raw_cancel: None,
            raw_timer: None,
            raw_prefer_preview: false,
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
            show_info: false,
            info_held: false,
            info_mouse: None,
            settings: None,
            accent: None,
            watching_config: false,
            config_err: None,
            pill_pinned: false,
            pill_hover: false,
            drag: None,
            scroll_accum: 0.,
            palette: None,
            toast: None,
            edge: None,
            _dir_watcher: None,
            _theme_watcher: None,
            _appearance: Some(appearance),
            _accent: accent,
        };
        this.arm_watcher();
        this.reload_theme(cx);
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
        if let Some((tex, err)) = initial.image {
            self.on_msg(
                Msg::Image {
                    epoch,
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
            self.queue_listing(at, move |_| {
                Ok(source::Opened {
                    source,
                    select: None,
                })
            });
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
        self.epoch += 1;
        self.epoch_atomic.store(self.epoch, Relaxed);
        self.loading_source = true;
        self.error = None;
        if let Some(t) = self.raw_cancel.take() {
            t.cancel()
        }
        self.inflight.clear();
        self.thumbs_inflight.clear();
        let dropped = self.thumbs.drain();
        self.pending_drop.extend(dropped.into_iter().map(|t| t.0));
        let mut at = at.unwrap_or(At::First);

        // An explicitly opened image can decode before its directory is scanned.
        if !self.gallery
            && let Some((dir, entry)) = priority_entry(&path)
        {
            let name = entry.name.clone();
            self.source = Arc::new(DirSource::new(dir));
            self.entries = vec![entry];
            self.set_index(0, cx);
            at = At::Name(name);
        }

        self.queue_listing(at, move |cfg| {
            source::open_location(&path, cfg.general.include_archives)
        });
    }

    fn queue_listing(
        &self,
        at: At,
        open: impl FnOnce(&Config) -> anyhow::Result<source::Opened> + Send + 'static,
    ) {
        let (tx, epoch, cfg) = (self.tx.clone(), self.epoch, self.cfg.clone());
        self.pool.spawn(move || {
            let res = open(&cfg).and_then(|o| {
                let entries = sorted_entries(o.source.as_ref(), &cfg)?;
                let at = o.select.map(At::Name).unwrap_or(at);
                Ok((o.source, entries, at))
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
        self.pool.spawn(move || {
            if let Ok(mut entries) = src.list_entries() {
                source::sort_entries(
                    &mut entries,
                    cfg.general.sort_by,
                    cfg.general.sort_descending,
                );
                let _ = tx.unbounded_send(Msg::Opened {
                    epoch,
                    source: src,
                    entries,
                    at,
                });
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
                || e.paths
                    .iter()
                    .any(|p| p.parent() != Some(cfg_root.as_path()))
            {
                // Other files directly in ~/.config only matter for the KDE scheme.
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
        if old.view != c.view {
            self.mode = ViewMode::Preset(c.view.default_size);
            self.pan = Point::default();
        }
        if old.overlay.trigger != c.overlay.trigger {
            self.info_held = false;
            self.info_mouse = None;
        }
        if old.performance != c.performance
            || (old.general.start_fullscreen, old.general.borderless)
                != (c.general.start_fullscreen, c.general.borderless)
        {
            log::info!("performance and window settings take effect after a restart");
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
        self.loading_source = false;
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
        if self.entries.is_empty() {
            self.shown = None;
            self.error = Some(format!("No images in {}", self.source.source_label()));
        }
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
                    // Thumbnails are keyed by index, which a new listing invalidates.
                    self.thumbs_inflight.clear();
                    let dropped = self.thumbs.drain();
                    self.pending_drop.extend(dropped.into_iter().map(|t| t.0));
                }
                self.entries = entries;
                self.source_ready();
                if keep_current {
                    self.index = idx;
                    self.cur_atomic.store(idx, Relaxed);
                    self.schedule_raw_full(cx);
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
                tex,
                err,
            } => {
                self.inflight.remove(&key);
                // Match by key, not index: a folder scan can land after the priority decode
                // and move the opened file to a different index.
                let cur = (epoch == self.epoch && self.index < self.entries.len())
                    .then(|| self.key(self.index));
                let is_current = cur.as_ref() == Some(&key.0);
                let Some(tex) = tex else {
                    match err {
                        Some(err) if is_current => {
                            self.shown = None;
                            self.error = Some(err);
                        }
                        // Skipped as out of window under a stale index, yet it's on screen now.
                        None if is_current && !self.gallery && !key.1 => {
                            self.request(self.index, Want::Fast)
                        }
                        _ => {}
                    }
                    cx.notify();
                    return;
                };
                let evicted = self
                    .cache
                    .insert(key.clone(), tex.clone(), |k| Some(&k.0) == cur.as_ref());
                self.pending_drop.extend(evicted.into_iter().map(|t| t.img));
                if is_current && !self.gallery {
                    let want_full = !self.raw_prefer_preview;
                    let showing_full = self
                        .shown
                        .as_ref()
                        .is_some_and(|s| s.key.0 == key.0 && s.base.stage == Stage::RawFull);
                    // A late preview must not replace a full development that already landed.
                    if !(showing_full && tex.stage == Stage::RawPreview && want_full) {
                        self.display(key, tex, cx);
                    }
                }
            }
            Msg::Thumb { epoch, idx, img } if epoch == self.epoch => {
                self.thumbs_inflight.remove(&idx);
                if let Some(img) = img {
                    let ev = self.thumbs.insert(idx, Thumb(img), |_| false);
                    self.pending_drop.extend(ev.into_iter().map(|t| t.0));
                }
            }
            Msg::Rescan { epoch } if epoch == self.epoch => self.rescan(),
            Msg::Theme => self.reload_theme(cx),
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
            _ => {}
        }
        cx.notify();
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
            self.raw_timer = None;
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
        let n = self.entries.len();
        let (a, b) = (
            self.cfg.navigation.prefetch_ahead,
            self.cfg.navigation.prefetch_behind,
        );
        let wrap = self.cfg.navigation.folder_boundary == Boundary::Wrap;
        let mut order: Vec<isize> = (1..=a as isize).collect();
        order.extend((1..=b as isize).map(|d| -d));
        for d in order {
            let j = self.index as isize + d;
            let j = if wrap { j.rem_euclid(n as isize) } else { j };
            if (0..n as isize).contains(&j) {
                let k = self.key(j as usize);
                if !self.cache.contains(&(k.clone(), false)) && !self.cache.contains(&(k, true)) {
                    self.request(j as usize, Want::Fast);
                }
            }
        }
    }

    fn in_window(cur: usize, idx: usize, n: usize, ahead: usize, behind: usize) -> bool {
        let fwd = (idx + n - cur) % n.max(1);
        let back = (cur + n - idx) % n.max(1);
        fwd <= ahead || back <= behind
    }

    fn request(&mut self, idx: usize, want: Want) {
        let Some(entry) = self.entries.get(idx).cloned() else {
            return;
        };
        let full = want == Want::RawFull;
        let key = (self.key(idx), full);
        if !self.inflight.insert(key.clone()) {
            return;
        }
        let cancel = full.then(flashraw::CancelToken::new);
        if let Some(t) = &cancel
            && let Some(old) = self.raw_cancel.replace(t.clone())
        {
            old.cancel()
        }
        let (src, cfg, tx, epoch) = (
            self.source.clone(),
            self.cfg.clone(),
            self.tx.clone(),
            self.epoch,
        );
        let (epoch_a, cur_a, n) = (
            self.epoch_atomic.clone(),
            self.cur_atomic.clone(),
            self.entries.len(),
        );
        let (ahead, behind) = (
            self.cfg.navigation.prefetch_ahead,
            self.cfg.navigation.prefetch_behind,
        );
        self.pool.spawn(move || {
            let done = |tex, err| {
                let _ = tx.unbounded_send(Msg::Image {
                    key: key.clone(),
                    epoch,
                    tex,
                    err,
                });
            };
            // Skipped while flipping fast: the user is no longer anywhere near this index.
            if epoch_a.load(Relaxed) != epoch
                || !Self::in_window(cur_a.load(Relaxed), idx, n, ahead, behind)
            {
                return done(None, None);
            }
            let (tex, err) = decode_entry(src.as_ref(), &entry, want, &cfg, cancel);
            done(tex, err)
        });
    }

    fn request_thumb(&mut self, idx: usize) {
        if self.thumbs.contains(&idx) || !self.thumbs_inflight.insert(idx) {
            return;
        }
        let Some(entry) = self.entries.get(idx).cloned() else {
            return;
        };
        let (src, tx, epoch, epoch_a) = (
            self.source.clone(),
            self.tx.clone(),
            self.epoch,
            self.epoch_atomic.clone(),
        );
        self.pool.spawn(move || {
            if epoch_a.load(Relaxed) != epoch {
                return;
            }
            let img = src
                .read_bytes(&entry)
                .and_then(|b| decode::thumbnail(&b, &entry.name, THUMB))
                .inspect_err(|e| log::warn!("thumbnail failed: {}: {e:#}", entry.name))
                .ok()
                .and_then(|mut d| to_render(d.width, d.height, d.take_frames()));
            let _ = tx.unbounded_send(Msg::Thumb { epoch, idx, img });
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
        self.schedule_raw_full(cx);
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

    fn schedule_raw_full(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.shown else { return };
        if s.base.stage != Stage::RawPreview
            || self.cfg.raw.mode != RawMode::PreviewThenFull
            || self.raw_prefer_preview
        {
            return;
        }
        let k = (s.key.0.clone(), true);
        if let Some(t) = self.cache.get(&k).cloned() {
            return self.display(k, t, cx);
        }
        let (idx, epoch) = (self.index, self.epoch);
        let delay = Duration::from_millis(self.cfg.raw.decode_delay_ms);
        self.raw_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |v, _| {
                if v.epoch == epoch && v.index == idx && !v.gallery {
                    v.request(idx, Want::RawFull);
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
        let loc = self.source.location().to_path_buf();
        match source::sibling_container(&loc, forward, self.cfg.general.include_archives) {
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

    fn effective_zoom(&self, window: &Window) -> f32 {
        let Some(s) = &self.shown else { return 1. };
        let sz = s.view.size(0);
        let vp = window.viewport_size();
        let sf = window.scale_factor();
        let fw = f32::from(vp.width) * sf / sz.width.0.max(1) as f32;
        let fh = f32::from(vp.height) * sf / sz.height.0.max(1) as f32;
        match self.mode {
            ViewMode::Preset(DisplaySize::Shrink) => fw.min(fh).min(1.),
            ViewMode::Preset(DisplaySize::Fit) => fw.min(fh),
            ViewMode::Preset(DisplaySize::FitWidth) => fw,
            ViewMode::Preset(DisplaySize::FitHeight) => fh,
            ViewMode::Preset(DisplaySize::Fill) => fw.max(fh),
            ViewMode::Preset(DisplaySize::Actual) => 1.,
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
        let vp = window.viewport_size();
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
            self.raw_timer = None;
            self.request(self.index, Want::RawFull);
        }
    }

    fn pan_by(&mut self, dx: f32, dy: f32, window: &Window, cx: &mut Context<Self>) {
        let vp = window.viewport_size();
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
        self.mode = ViewMode::Zoom(1.);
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
            self.raw_timer = None;
            self.request(self.index, Want::RawFull);
        }
        cx.notify();
    }
    fn on_toggle_gallery(&mut self, _: &ToggleGallery, _: &mut Window, cx: &mut Context<Self>) {
        self.set_gallery(!self.gallery, cx);
    }
    fn set_gallery(&mut self, on: bool, cx: &mut Context<Self>) {
        self.gallery = on;
        if on {
            self.anim_task = None;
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
    fn info_visible(&self) -> bool {
        match self.cfg.overlay.trigger {
            OverlayTrigger::Toggle => self.show_info,
            OverlayTrigger::Mouse => self.show_info || self.info_mouse.is_some(),
            OverlayTrigger::Hold => self.info_held,
        }
    }
    /// Mouse trigger: show the overlay and restart its hide timer.
    fn poke_info(&mut self, cx: &mut Context<Self>) {
        let delay = Duration::from_millis(self.cfg.overlay.hide_delay_ms);
        let was = self.info_mouse.is_some();
        self.info_mouse = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |v, cx| {
                v.info_mouse = None;
                cx.notify();
            });
        }));
        if !was {
            cx.notify();
        }
    }
    fn on_open_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.settings = Some(SettingsState {
            capture: None,
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }
    fn on_toggle_pill(&mut self, _: &TogglePill, _: &mut Window, cx: &mut Context<Self>) {
        self.pill_pinned = !self.pill_pinned;
        cx.notify();
    }
    fn on_fullscreen(&mut self, _: &Fullscreen, w: &mut Window, _: &mut Context<Self>) {
        w.toggle_fullscreen();
    }
    fn on_trash(&mut self, _: &Trash, _: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(self.index).cloned() else {
            return;
        };
        let Some(path) = self.source.file_path(&entry) else {
            return self.toast("Can't delete inside an archive".into(), None, cx);
        };
        match trash::delete(&path) {
            Ok(()) => {
                self.entries.remove(self.index);
                self.shown = None;
                if self.entries.is_empty() {
                    self.error = Some("Folder is empty".into());
                } else {
                    let i = self.index.min(self.entries.len() - 1);
                    self.index = usize::MAX; // force refresh
                    self.set_index(i, cx);
                }
                log::info!("trashed {}", path.display());
                self.toast(format!("Moved {} to trash", entry.name), Some(path), cx);
            }
            Err(e) => {
                log::error!("trash failed for {}: {e}", path.display());
                self.toast(format!("Trash failed: {e}"), None, cx)
            }
        }
    }
    fn on_undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.undo_trash(cx);
    }
    fn undo_trash(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.toast.as_mut().and_then(|t| t.undo.take()) else {
            return;
        };
        let item = trash::os_limited::list().ok().and_then(|items| {
            items
                .into_iter()
                .filter(|i| i.original_path() == path)
                .max_by_key(|i| i.time_deleted)
        });
        match item.map(|i| trash::os_limited::restore_all([i])) {
            Some(Ok(())) => {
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
            other => {
                log::error!("restore of {} failed: {other:?}", path.display());
                self.toast("Couldn't restore from trash".into(), None, cx)
            }
        }
    }
    fn on_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        cx.quit();
    }
    fn on_escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        if self.settings.take().is_some() || self.palette.take().is_some() {
            cx.notify();
        } else if self.gallery {
            self.set_gallery(false, cx);
        } else {
            cx.quit();
        }
    }
    fn on_open_palette(&mut self, _: &OpenPalette, _: &mut Window, cx: &mut Context<Self>) {
        self.palette = Some(PaletteState {
            query: String::new(),
            sel: 0,
        });
        cx.notify();
    }
    fn on_move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.palette {
            p.sel = p.sel.saturating_sub(1);
            cx.notify();
        } else if self.gallery {
            self.set_index(self.index.saturating_sub(self.gallery_cols), cx);
        }
    }
    fn on_move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        let len = self
            .palette
            .as_ref()
            .map(|p| self.palette_matches(&p.query).len().min(12));
        if let (Some(p), Some(len)) = (&mut self.palette, len) {
            p.sel = (p.sel + 1).min(len.saturating_sub(1));
            cx.notify();
        } else if self.gallery {
            let j = self.index + self.gallery_cols;
            if j < self.entries.len() {
                self.set_index(j, cx);
            }
        }
    }
    fn on_confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.palette.take() {
            if let Some(&i) = self.palette_matches(&p.query).get(p.sel) {
                self.gallery = false;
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
            cx.notify();
        }
    }

    fn palette_matches(&self, q: &str) -> Vec<usize> {
        let mut scored: Vec<(i64, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| fuzzy_score(q, &e.name).map(|s| (s, i)))
            .collect();
        scored.sort_by_key(|&(s, i)| (-s, i));
        scored.into_iter().map(|(_, i)| i).take(50).collect()
    }

    fn reload_theme(&mut self, cx: &mut Context<Self>) {
        let system_dark = matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let (p, dark) = palette::resolve(&self.cfg.theme, system_dark, self.accent);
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
) -> (Option<Tex>, Option<String>) {
    let t = std::time::Instant::now();
    let res = src
        .read_bytes(entry)
        .and_then(|b| decode::decode(&b, &entry.name, want, cfg, cancel));
    match res {
        Ok(mut d) => {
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

fn sorted_entries(source: &dyn MediaSource, cfg: &Config) -> anyhow::Result<Vec<MediaEntry>> {
    let mut entries = source.list_entries()?;
    source::sort_entries(
        &mut entries,
        cfg.general.sort_by,
        cfg.general.sort_descending,
    );
    Ok(entries)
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
            let opened = source::open_location(path, cfg.general.include_archives)?;
            let entries = sorted_entries(opened.source.as_ref(), cfg)?;
            (opened.source, entries, false)
        }
    };
    let image = entries
        .first()
        .map(|entry| decode_entry(source.as_ref(), entry, Want::Fast, cfg, None));
    Ok(Initial {
        source,
        entries,
        image,
        scan_pending,
    })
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
fn fuzzy_score(q: &str, s: &str) -> Option<i64> {
    if q.is_empty() {
        return Some(0);
    }
    let s_l = s.to_lowercase();
    let mut score = 0i64;
    let mut last: Option<usize> = None;
    let mut it = s_l.char_indices().peekable();
    for qc in q.to_lowercase().chars() {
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
    if s_l.contains(&q.to_lowercase()) {
        score += 50;
    }
    Some(score * 100 - s.len() as i64)
}

// ---------------------------------------------------------------- rendering

fn pill(p: &Palette) -> Div {
    h_flex()
        .gap_3()
        .px_4()
        .py_2()
        .rounded_full()
        .bg(p.surface_container)
        .border_1()
        .border_color(p.outline_variant)
        .shadow_md()
        .text_color(p.on_surface)
        .text_sm()
}

fn badge(text: impl Into<SharedString>, p: &Palette, strong: bool) -> Div {
    div()
        .px_2()
        .rounded_full()
        .text_xs()
        .when(strong, |d| d.bg(p.primary).text_color(p.on_primary))
        .when(!strong, |d| {
            d.border_1()
                .border_color(p.outline_variant)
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

const SIZES: &[(DisplaySize, &str)] = &[
    (DisplaySize::Shrink, "Fit (no upscale)"),
    (DisplaySize::Fit, "Fit"),
    (DisplaySize::FitWidth, "Fit width"),
    (DisplaySize::FitHeight, "Fit height"),
    (DisplaySize::Fill, "Fill"),
    (DisplaySize::Actual, "100%"),
];

/// `toggle_info` -> `Toggle info`
fn action_label(name: &str) -> String {
    let s = name.replace('_', " ");
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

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

fn chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    p: &Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_full()
        .border_1()
        .cursor_pointer()
        .when(on, |d| {
            d.bg(p.primary)
                .border_color(p.primary)
                .text_color(p.on_primary)
        })
        .when(!on, |d| {
            d.border_color(p.outline_variant).hover(|s| s.bg(p.hover))
        })
        .child(label.into())
}

fn settings_heading(t: &str, p: &Palette) -> Div {
    div()
        .pt_2()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.primary)
        .child(t.to_string())
}

fn settings_row(title: &str, p: &Palette) -> Div {
    h_flex().gap_4().items_start().child(
        div()
            .w(px(130.))
            .flex_none()
            .pt_1()
            .text_color(p.on_surface_variant)
            .child(title.to_string()),
    )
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
        let checker = self.cfg.theme.canvas_background == CanvasBg::Checkerboard;
        let (c1, c2) = (p.surface_container, p.hover);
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
                if checker {
                    let vis = bounds.intersect(&ib);
                    let step = px(12.);
                    let (mut y, mut row) = (vis.origin.y, 0);
                    while y < vis.bottom() {
                        let mut x = vis.origin.x;
                        let mut col = row;
                        while x < vis.right() {
                            let cell = Bounds::new(point(x, y), size(step, step)).intersect(&vis);
                            window.paint_quad(fill(cell, if col % 2 == 0 { c1 } else { c2 }));
                            x += step;
                            col += 1;
                        }
                        y += step;
                        row += 1;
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cols = ((f32::from(window.viewport_size().width) - 16.) / CELL)
            .floor()
            .max(1.) as usize;
        self.gallery_cols = cols;
        let rows = self.entries.len().div_ceil(cols);
        let p = *p;
        uniform_list(
            "gallery",
            rows,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                range
                    .map(|row| {
                        let cells = (row * cols..((row + 1) * cols).min(this.entries.len()))
                            .map(|i| {
                                this.request_thumb(i);
                                let thumb = this.thumbs.get(&i).map(|t| t.0.clone());
                                let selected = i == this.index;
                                let name = this.entries[i].name.clone();
                                v_flex()
                                    .id(("cell", i))
                                    .w(px(CELL - 12.))
                                    .h(px(CELL - 12.))
                                    .p_1()
                                    .gap_1()
                                    .rounded_lg()
                                    .border_2()
                                    .border_color(if selected {
                                        p.primary
                                    } else {
                                        gpui_kit::transparent_black()
                                    })
                                    .hover(|s| s.bg(p.hover))
                                    .child(
                                        div()
                                            .flex_1()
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
                                                    .size_8()
                                                    .rounded_full()
                                                    .bg(p.surface_container)
                                                    .into_any_element(),
                                            }),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .text_xs()
                                            .text_color(p.on_surface_variant)
                                            .truncate()
                                            .child(name),
                                    )
                                    .on_click(cx.listener(move |v, e: &ClickEvent, _, cx| {
                                        v.set_index(i, cx);
                                        if e.click_count() >= 2 {
                                            v.set_gallery(false, cx);
                                        }
                                    }))
                            })
                            .collect::<Vec<_>>();
                        h_flex().h(px(CELL)).px_2().gap_3().children(cells)
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.gallery_scroll)
        .size_full()
        .pt_2()
        .into_any_element()
    }

    fn render_pill(&self, p: &Palette, window: &Window) -> Option<Div> {
        if !(self.pill_pinned || self.pill_hover) {
            return None;
        }
        let e = self.entries.get(self.index)?;
        let zoom = (self.effective_zoom(window) * 100.).round();
        let mut pill = pill(p)
            .child(div().max_w(px(420.)).truncate().child(e.name.clone()))
            .child(div().text_color(p.on_surface_variant).child(format!(
                "{} / {}",
                self.index + 1,
                self.entries.len()
            )));
        if !self.gallery {
            pill = pill.child(
                div()
                    .text_color(p.on_surface_variant)
                    .child(format!("{zoom}%")),
            );
        }
        if self.source.is_archive() {
            pill = pill.child(badge(self.source.source_label(), p, false));
        }
        match self.shown.as_ref().map(|s| s.base.stage) {
            Some(Stage::RawPreview) => pill = pill.child(badge("RAW (Preview)", p, false)),
            Some(Stage::RawFull) => pill = pill.child(badge("RAW", p, true)),
            _ => {}
        }
        if self
            .shown
            .as_ref()
            .is_none_or(|s| s.key.0 != self.key(self.index))
            && self.error.is_none()
            && !self.gallery
        {
            pill = pill.child(div().text_color(p.primary).child("Loading…"));
        }
        Some(pill)
    }

    /// The info overlay: file name, position in the folder, folder totals, then image and EXIF
    /// details for the image on screen (the gallery shows only the file and folder parts).
    fn render_info(&self, p: &Palette) -> Option<Div> {
        let e = self.entries.get(self.index)?;
        let row = |k: &str, v: String| {
            h_flex()
                .gap_4()
                .justify_between()
                .child(div().text_color(p.on_surface_variant).child(k.to_string()))
                .child(div().text_right().child(v))
        };
        let section = |t: &str| {
            div()
                .pt_2()
                .text_xs()
                .text_color(p.primary)
                .child(t.to_string())
        };
        let n = self.entries.len();
        let total: u64 = self.entries.iter().map(|e| e.size).sum();
        let order = SORTS
            .iter()
            .find(|s| s.0 == self.cfg.general.sort_by)
            .map_or("", |s| s.1);
        let mut card = v_flex()
            .gap_1()
            .p_4()
            .w(px(340.))
            .max_h_full()
            .rounded_xl()
            .bg(p.surface_container.opacity(0.94))
            .border_1()
            .border_color(p.outline_variant)
            .shadow_lg()
            .text_sm()
            .text_color(p.on_surface)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(e.name.clone()),
            )
            .child(
                div()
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
        Some(card)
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

    /// A row of mutually exclusive chips that writes `section.key` when one is clicked.
    fn choice_row<T: Copy + PartialEq + serde::Serialize + 'static>(
        title: &'static str,
        path: [&'static str; 2],
        cur: T,
        opts: &[(T, &'static str)],
        set: fn(&mut Config, T),
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let chips = opts.iter().enumerate().map(|(n, &(val, label))| {
            chip(
                (SharedString::from(format!("{}.{}", path[0], path[1])), n),
                label,
                val == cur,
                p,
            )
            .on_click(cx.listener(move |v, _, _, cx| {
                let edit = (
                    vec![path[0].to_string(), path[1].to_string()],
                    config::item(&val),
                );
                v.save(vec![edit], |c| set(c, val), cx);
            }))
        });
        settings_row(title, p).child(h_flex().flex_wrap().gap_1().children(chips))
    }

    fn render_settings(&self, p: &Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let st = self.settings.as_ref()?;
        let c = &self.cfg;
        let schemes: Vec<(&'static str, &'static str)> = palette::SCHEMES.to_vec();
        let mut keys_list = v_flex().gap_1();
        for (n, (name, _)) in keys::default_keys().into_iter().enumerate() {
            let capturing = st.capture == Some(name);
            let bound = keys::keys_for(c, name).join("  ");
            let label = if capturing {
                "Press a key… (Esc cancels)".to_string()
            } else if bound.is_empty() {
                "Unbound".to_string()
            } else {
                bound
            };
            let mut r =
                h_flex()
                    .gap_2()
                    .justify_between()
                    .child(
                        div()
                            .text_color(p.on_surface_variant)
                            .child(action_label(name)),
                    )
                    .child(h_flex().gap_1().child(
                        chip(("bind", n), label, capturing, p).on_click(cx.listener(
                            move |v, _, _, cx| {
                                if let Some(s) = &mut v.settings {
                                    s.capture = Some(name);
                                }
                                cx.notify();
                            },
                        )),
                    ));
            if c.keys.contains_key(name) {
                r = r.child(
                    chip(("reset", n), "Reset", false, p)
                        .on_click(cx.listener(move |v, _, _, cx| v.rebind(name, None, cx))),
                );
            }
            keys_list = keys_list.child(r);
        }
        let card = v_flex()
            .id("settings")
            .track_scroll(&st.scroll)
            .overflow_y_scroll()
            .w(px(720.))
            .max_w_full()
            .max_h_full()
            .gap_3()
            .p_5()
            .rounded_xl()
            .bg(p.surface_container)
            .border_1()
            .border_color(p.outline_variant)
            .shadow_lg()
            .text_sm()
            .text_color(p.on_surface)
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Settings"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.on_surface_variant)
                            .child(format!("Saved to {}", config::config_path().display())),
                    ),
            )
            .child(settings_heading("Viewing", p))
            .child(Self::choice_row(
                "Default size",
                ["view", "default_size"],
                c.view.default_size,
                SIZES,
                |c, v| c.view.default_size = v,
                p,
                cx,
            ))
            .child(Self::choice_row(
                "Mouse wheel",
                ["navigation", "scroll_action"],
                c.navigation.scroll_action,
                &[
                    (ScrollAction::Zoom, "Zoom"),
                    (ScrollAction::Navigate, "Next / previous"),
                ],
                |c, v| c.navigation.scroll_action = v,
                p,
                cx,
            ))
            .child(Self::choice_row(
                "At folder end",
                ["navigation", "folder_boundary"],
                c.navigation.folder_boundary,
                &[
                    (Boundary::NextFolder, "Go to next folder"),
                    (Boundary::Wrap, "Repeat this folder"),
                    (Boundary::Stop, "Stop"),
                ],
                |c, v| c.navigation.folder_boundary = v,
                p,
                cx,
            ))
            .child(Self::choice_row(
                "Sort by",
                ["general", "sort_by"],
                c.general.sort_by,
                SORTS,
                |c, v| c.general.sort_by = v,
                p,
                cx,
            ))
            .child(Self::choice_row(
                "Order",
                ["general", "sort_descending"],
                c.general.sort_descending,
                &[(false, "Ascending"), (true, "Descending")],
                |c, v| c.general.sort_descending = v,
                p,
                cx,
            ))
            .child(settings_heading("Info overlay", p))
            .child(Self::choice_row(
                "Show",
                ["overlay", "trigger"],
                c.overlay.trigger,
                &[
                    (OverlayTrigger::Toggle, "Toggle with key"),
                    (OverlayTrigger::Mouse, "On mouse movement"),
                    (OverlayTrigger::Hold, "While key is held"),
                ],
                |c, v| c.overlay.trigger = v,
                p,
                cx,
            ))
            .child(settings_heading("Appearance", p))
            .child(Self::choice_row(
                "Color scheme",
                ["theme", "source"],
                palette::SCHEMES
                    .iter()
                    .find(|s| s.0 == c.theme.source)
                    .map_or("noctalia", |s| s.0),
                &schemes,
                |c, v| c.theme.source = v.to_string(),
                p,
                cx,
            ))
            .child(Self::choice_row(
                "Mode",
                ["theme", "mode"],
                c.theme.mode,
                &[
                    (ThemeMode::Auto, "Follow system"),
                    (ThemeMode::Dark, "Dark"),
                    (ThemeMode::Light, "Light"),
                ],
                |c, v| c.theme.mode = v,
                p,
                cx,
            ))
            .child(settings_heading("Key bindings", p))
            .child(
                div()
                    .text_xs()
                    .text_color(p.on_surface_variant)
                    .child("Click a binding, then press the new key. Reset restores the defaults."),
            )
            .child(keys_list);
        Some(card)
    }

    fn render_palette(&self, p: &Palette) -> Option<Div> {
        let st = self.palette.as_ref()?;
        let matches = self.palette_matches(&st.query);
        let sel = st.sel.min(matches.len().saturating_sub(1));
        let list = matches.iter().take(12).enumerate().map(|(n, &i)| {
            div()
                .px_3()
                .py_1()
                .rounded_lg()
                .truncate()
                .when(n == sel, |d| d.bg(p.primary).text_color(p.on_primary))
                .child(self.entries[i].name.clone())
        });
        Some(
            v_flex()
                .w(px(560.))
                .max_w_full()
                .gap_1()
                .p_3()
                .rounded_xl()
                .bg(p.surface_container)
                .border_1()
                .border_color(p.outline_variant)
                .shadow_lg()
                .text_color(p.on_surface)
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(p.primary)
                        .child(if st.query.is_empty() {
                            "Jump to file…".to_string()
                        } else {
                            st.query.clone()
                        })
                        .when(st.query.is_empty(), |d| d.text_color(p.on_surface_variant)),
                )
                .children(list),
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
        let p = *cx.global::<Palette>();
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
            self.render_gallery(&p, window, cx)
        } else {
            self.render_canvas(&p, window)
        };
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
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, _, cx| {
                if let Some(name) = v.settings.as_mut().and_then(|s| s.capture.take()) {
                    cx.stop_propagation();
                    if e.keystroke.key != "escape" {
                        let ks = e.keystroke.unparse(OperatingSystem::Linux);
                        v.rebind(name, Some(vec![ks]), cx);
                    }
                    cx.notify();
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
                        v.mode = if matches!(v.mode, ViewMode::Zoom(z) if (z - 1.).abs() < 1e-3) {
                            ViewMode::Preset(v.cfg.view.default_size)
                        } else {
                            ViewMode::Zoom(1.)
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
                cx.listener(|v, _: &MouseUpEvent, _, _| v.drag = None),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|v, _: &MouseDownEvent, _, cx| {
                    let g = !v.gallery;
                    v.set_gallery(g, cx);
                }),
            )
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, window, cx| {
                if v.cfg.overlay.trigger == OverlayTrigger::Mouse && v.settings.is_none() {
                    v.poke_info(cx);
                }
                let near = e.position.y > window.viewport_size().height - px(96.);
                if near != v.pill_hover {
                    v.pill_hover = near;
                    cx.notify();
                }
                if let (Some((start, pan0)), Some(MouseButton::Left)) = (v.drag, e.pressed_button) {
                    v.pan = pan0 + (e.position - start);
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|v, e: &ScrollEvent, window, cx| {
                if v.gallery || v.palette.is_some() || v.settings.is_some() {
                    return;
                }
                let dy = f32::from(e.delta.pixel_delta(px(20.)).y);
                if e.modifiers.control || v.cfg.navigation.scroll_action == ScrollAction::Zoom {
                    v.zoom_at(1.0015f32.powf(dy), Some(e.position), window, cx);
                } else {
                    v.scroll_accum += dy;
                    if v.scroll_accum.abs() >= 40. {
                        let d = if v.scroll_accum > 0. { -1 } else { 1 };
                        v.scroll_accum = 0.;
                        v.step(d, cx);
                    }
                }
            }))
            .child(body)
            .when_some(message, |d, m| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(pill(&p).child(m)),
                )
            })
            .when_some(
                self.info_visible().then(|| self.render_info(&p)).flatten(),
                |d, card| d.child(div().absolute().top_4().left_4().child(card)),
            )
            .when_some(self.render_pill(&p, window), |d, pill| {
                d.child(
                    h_flex()
                        .absolute()
                        .bottom_4()
                        .left_0()
                        .right_0()
                        .justify_center()
                        .child(pill),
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
                        .child(pill(&p).child(text)),
                )
            })
            .when_some(
                self.toast
                    .as_ref()
                    .map(|t| (t.text.clone(), t.undo.is_some())),
                |d, (text, undo)| {
                    d.child(
                        h_flex()
                            .absolute()
                            .bottom_20()
                            .left_0()
                            .right_0()
                            .justify_center()
                            .child(
                                pill(&p)
                                    .bg(p.on_surface)
                                    .text_color(p.surface)
                                    .child(text)
                                    .when(undo, |d| {
                                        d.child(
                                            div()
                                                .id("undo")
                                                .px_2()
                                                .rounded_full()
                                                .text_color(p.primary)
                                                .cursor_pointer()
                                                .child("Undo")
                                                .on_click(
                                                    cx.listener(|v, _, _, cx| v.undo_trash(cx)),
                                                ),
                                        )
                                    }),
                            ),
                    )
                },
            )
            .when_some(self.render_settings(&p, cx), |d, page| {
                d.child(
                    div()
                        .id("settings-backdrop")
                        .absolute()
                        .inset_0()
                        .bg(p.shadow.opacity(0.45))
                        .flex()
                        .justify_center()
                        .items_center()
                        .p_6()
                        // Clicks on the dimmed area close the page; the card stops propagation.
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.settings = None;
                            cx.notify();
                        }))
                        .child(page),
                )
            })
            .when_some(self.render_palette(&p), |d, pal| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(p.shadow.opacity(0.35))
                        .flex()
                        .justify_center()
                        .pt(px(80.))
                        .child(pal),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Viewer, action_label, fuzzy_score, is_bound, utc_minutes};
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn fuzzy() {
        assert!(fuzzy_score("ch2", "ch02/001.jpg").is_some());
        assert!(fuzzy_score("zz", "ch02/001.jpg").is_none());
        assert!(fuzzy_score("001", "ch02/001.jpg") > fuzzy_score("001", "0a0b1.jpg"));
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
    fn prefetch_window_wraps() {
        assert!(Viewer::in_window(0, 2, 10, 2, 1));
        assert!(!Viewer::in_window(0, 3, 10, 2, 1));
        assert!(Viewer::in_window(0, 9, 10, 2, 1)); // one behind, wrapped
        assert!(!Viewer::in_window(0, 8, 10, 2, 1));
    }
}
