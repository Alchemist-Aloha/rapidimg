//! The single GPUI view: navigation state, the decode/prefetch scheduler, the texture cache,
//! and rendering of the canvas, gallery grid and Material 3 overlays.
//!
//! Threading: decodes run on the dedicated rayon pool and report back through an unbounded
//! channel drained on the UI thread (`Msg`). Every job carries the source `epoch`, so results
//! from a folder the user already left are dropped. See `docs/architecture.md`.

use crate::cache::{ByteLru, Weigh};
use crate::config::{Boundary, CanvasBg, Config, RawMode, ScrollAction};
use crate::decode::{self, ImageInfo, Stage, Want};
use crate::keys::*;
use crate::palette::{self, Palette};
use crate::source::{self, DirSource, MediaEntry, MediaSource};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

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
}

#[derive(Clone)]
enum At {
    Name(String),
    First,
    Last,
}

#[derive(Clone, Copy, PartialEq)]
enum ViewMode {
    /// Shrink to fit, never upscale.
    Auto,
    Fit,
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
    show_info: bool,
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
}

impl Viewer {
    pub fn new(
        cfg: Config,
        pool: rayon::ThreadPool,
        path: PathBuf,
        gallery: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let cfg = Arc::new(cfg);
        let pool = Arc::new(pool);
        let (tx, mut rx) = unbounded::<Msg>();
        cx.spawn(async move |this, cx| {
            while let Some(msg) = rx.next().await {
                if this.update(cx, |v, cx| v.on_msg(msg, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        // Theme: Noctalia palette + live reload + portal color-scheme.
        let theme_watcher = {
            let tx = tx.clone();
            notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                if res.is_ok_and(|e| !e.kind.is_access()) {
                    let _ = tx.unbounded_send(Msg::Theme);
                }
            })
            .inspect_err(|e| log::warn!("theme live reload disabled: {e}"))
            .ok()
            .map(|mut w| {
                use notify::Watcher;
                for p in palette::watch_paths(&cfg.theme) {
                    // Missing dirs (no Noctalia, no Luciole) are normal; just skip them.
                    if let Err(e) = w.watch(&p, notify::RecursiveMode::Recursive) {
                        log::debug!("not watching {}: {e}", p.display());
                    }
                }
                w
            })
        };
        let appearance = cx.observe_window_appearance(window, |v, _, cx| v.reload_theme(cx));

        let mut this = Self {
            cache: ByteLru::new(cfg.performance.cache_limit_mb * 1024 * 1024),
            thumbs: ByteLru::new(128 * 1024 * 1024),
            cfg,
            focus,
            pool,
            tx,
            epoch: 0,
            epoch_atomic: Arc::new(AtomicU64::new(0)),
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
            mode: ViewMode::Auto,
            pan: Point::default(),
            rot: 0,
            flip_h: false,
            flip_v: false,
            transform_task: None,
            frame: 0,
            anim_task: None,
            title: String::new(),
            gallery,
            gallery_scroll: UniformListScrollHandle::new(),
            gallery_cols: 6,
            show_info: false,
            pill_pinned: false,
            pill_hover: false,
            drag: None,
            scroll_accum: 0.,
            palette: None,
            toast: None,
            edge: None,
            _dir_watcher: None,
            _theme_watcher: theme_watcher,
            _appearance: Some(appearance),
        };
        this.reload_theme(cx);
        this.open(path, None, cx);
        this
    }

    // ------------------------------------------------------------ sources

    fn key(&self, idx: usize) -> String {
        format!(
            "{}\0{}",
            self.source.location().display(),
            self.entries[idx].name
        )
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

        // Priority path: an image file is decoded before its folder is scanned.
        if path.is_file()
            && !source::is_archive_path(&path)
            && let Ok(canon) = std::fs::canonicalize(&path)
        {
            let name = canon
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let md = std::fs::metadata(&canon)
                .inspect_err(|e| log::debug!("no metadata for {}: {e}", canon.display()))
                .ok();
            self.source = Arc::new(DirSource::new(
                canon.parent().map(PathBuf::from).unwrap_or_default(),
            ));
            self.entries = vec![MediaEntry {
                name: name.clone(),
                size: md.as_ref().map_or(0, |m| m.len()),
                modified: md.and_then(|m| m.modified().ok()),
            }];
            self.set_index(0, cx);
            at = At::Name(name);
        }

        let (tx, epoch, cfg) = (self.tx.clone(), self.epoch, self.cfg.clone());
        self.pool.spawn(move || {
            let res = source::open_location(&path, cfg.general.include_archives).and_then(|o| {
                let mut entries = o.source.list_entries()?;
                source::sort_entries(
                    &mut entries,
                    cfg.general.sort_by,
                    cfg.general.sort_descending,
                );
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

    // ------------------------------------------------------------ loading

    fn on_msg(&mut self, msg: Msg, cx: &mut Context<Self>) {
        match msg {
            Msg::Opened {
                epoch,
                source,
                entries,
                at,
            } if epoch == self.epoch => {
                let same_source = source.location() == self.source.location();
                log::info!(
                    "opened {} ({} images{})",
                    source.location().display(),
                    entries.len(),
                    if source.is_archive() { ", archive" } else { "" }
                );
                self.source = source;
                if entries != self.entries {
                    // Thumbnails are keyed by index, which a new listing invalidates.
                    self.thumbs_inflight.clear();
                    let dropped = self.thumbs.drain();
                    self.pending_drop.extend(dropped.into_iter().map(|t| t.0));
                }
                self.entries = entries;
                self.loading_source = false;
                let idx = match at {
                    At::Name(n) => self.entries.iter().position(|e| e.name == n).unwrap_or(0),
                    At::First => 0,
                    At::Last => self.entries.len().saturating_sub(1),
                };
                if self.entries.is_empty() {
                    self.shown = None;
                    self.error = Some(format!("No images in {}", self.source.source_label()));
                } else {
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
            let t = std::time::Instant::now();
            let res = src
                .read_bytes(&entry)
                .and_then(|b| decode::decode(&b, &entry.name, want, &cfg, cancel));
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
                        Some(img) => done(
                            Some(Tex {
                                img,
                                info: Arc::new(d.info),
                                stage: d.stage,
                            }),
                            None,
                        ),
                        None => done(None, Some(format!("{}: bad pixel buffer", entry.name))),
                    }
                }
                Err(e)
                    if e.downcast_ref::<flashraw::Error>()
                        .is_some_and(|e| matches!(e, flashraw::Error::Cancelled)) =>
                {
                    log::debug!("cancelled full RAW development of {}", entry.name);
                    done(None, None)
                }
                Err(e) => {
                    log::warn!("decode failed: {}: {e:#}", entry.name);
                    done(None, Some(format!("{}: {e:#}", entry.name)))
                }
            }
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
            self.mode = ViewMode::Auto;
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
        let fit = (f32::from(vp.width) * sf / sz.width.0.max(1) as f32)
            .min(f32::from(vp.height) * sf / sz.height.0.max(1) as f32);
        match self.mode {
            ViewMode::Auto => fit.min(1.),
            ViewMode::Fit => fit,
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
        self.mode = ViewMode::Fit;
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
        self.show_info = !self.show_info;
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
        if self.palette.take().is_some() {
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
        let dark = palette::resolve_dark(&self.cfg.theme, system_dark);
        let p = palette::load(&self.cfg.theme, dark);
        // Appearance and file-watch events repeat; only repaint and log on a real change.
        if cx.try_global::<Palette>() == Some(&p) {
            return;
        }
        log::info!("theme applied ({})", if dark { "dark" } else { "light" });
        palette::apply(&p, dark, cx);
        cx.notify();
    }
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

    fn render_info(&self, p: &Palette) -> Option<Div> {
        if !self.show_info || self.gallery {
            return None;
        }
        let s = self.shown.as_ref()?;
        let i = &s.base.info;
        let row = |k: &str, v: String| {
            h_flex()
                .gap_4()
                .justify_between()
                .child(div().text_color(p.on_surface_variant).child(k.to_string()))
                .child(div().child(v))
        };
        let mut card = v_flex()
            .gap_1()
            .p_4()
            .min_w(px(260.))
            .rounded_xl()
            .bg(p.surface_container)
            .border_1()
            .border_color(p.outline_variant)
            .shadow_lg()
            .text_sm()
            .text_color(p.on_surface)
            .child(row("Resolution", format!("{} × {}", i.width, i.height)))
            .child(row("Format", i.format.to_string()))
            .child(row("File size", human_size(i.file_size)))
            .child(row("Color space", i.color_space.clone()));
        for (k, v) in &i.exif {
            card = card.child(row(k, v.clone()));
        }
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
        let p = *cx.global::<Palette>();
        let pure_black =
            window.is_fullscreen() || self.cfg.theme.canvas_background == CanvasBg::PureBlack;
        let bg = if pure_black && !self.gallery {
            gpui_kit::black()
        } else {
            p.surface
        };
        let title = self
            .entries
            .get(self.index)
            .map_or("rapidimg".to_string(), |e| {
                format!("{}{} — rapidimg", crate::title_prefix(), e.name)
            });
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
            .key_context(if self.palette.is_some() {
                PALETTE_CONTEXT
            } else {
                CONTEXT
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
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, _, cx| {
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    if v.gallery || v.palette.is_some() {
                        return;
                    }
                    if e.click_count == 2 {
                        v.mode = if matches!(v.mode, ViewMode::Zoom(z) if (z - 1.).abs() < 1e-3) {
                            ViewMode::Auto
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
                if v.gallery || v.palette.is_some() {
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
            .when_some(self.render_info(&p), |d, card| {
                d.child(div().absolute().top_4().left_4().child(card))
            })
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
    use super::{Viewer, fuzzy_score};

    #[test]
    fn fuzzy() {
        assert!(fuzzy_score("ch2", "ch02/001.jpg").is_some());
        assert!(fuzzy_score("zz", "ch02/001.jpg").is_none());
        assert!(fuzzy_score("001", "ch02/001.jpg") > fuzzy_score("001", "0a0b1.jpg"));
    }

    #[test]
    fn prefetch_window_wraps() {
        assert!(Viewer::in_window(0, 2, 10, 2, 1));
        assert!(!Viewer::in_window(0, 3, 10, 2, 1));
        assert!(Viewer::in_window(0, 9, 10, 2, 1)); // one behind, wrapped
        assert!(!Viewer::in_window(0, 8, 10, 2, 1));
    }
}
