//! rapidimg-nsh: a minimal Native Shell (NSH) frontend over `rapidimg-core`, on NSH's GTK 4
//! backend as a Rust-only app (no JavaScript VM).
//!
//! Shows one image fitted to the window (never upscaled) and steps through its folder or
//! archive with the arrow keys. It exists to measure launch-to-first-image against the GPUI
//! frontend and as the smallest reference for porting. No gallery, zoom, prefetch or theming.
//!
//! Launch order: the first decode starts on the pool before GTK starts. The root component
//! declares the window at once with no image, and a task sets the image when the decode
//! replies, so window setup and decoding overlap.

use nsh_core::element::ImageSrc;
use nsh_core::element::desktop::window as app_window;
use nsh_core::prelude::*;
use rapidimg_core::config::Config;
use rapidimg_core::decode::{Decoded, Want};
use rapidimg_core::launch::{self, Initial};
use rapidimg_core::source::{MediaEntry, MediaSource};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, OnceLock};

/// What `main` hands the root component (which takes no props).
struct Boot {
    cfg: Arc<Config>,
    pool: Arc<rayon::ThreadPool>,
    first: Mutex<Option<Receiver<anyhow::Result<Initial>>>>,
}
static BOOT: OnceLock<Boot> = OnceLock::new();

/// Listing state, shared between key handlers and tasks on the engine thread.
#[derive(Clone)]
struct Nav {
    source: Option<Arc<dyn MediaSource>>,
    entries: Arc<Vec<MediaEntry>>,
    idx: usize,
}

fn title_of(entry: Option<&MediaEntry>, err: Option<&str>) -> String {
    let prefix = std::env::var("RAPIDIMG_TITLE_PREFIX").unwrap_or_default();
    match (entry, err) {
        (_, Some(e)) => format!("{prefix}rapidimg-nsh — {e}"),
        (Some(e), None) => format!("{prefix}{} — rapidimg-nsh", e.name),
        (None, None) => format!("{prefix}rapidimg-nsh"),
    }
}

/// RGBA decode -> an NSH pixel-buffer source; the pixels move, no copy.
fn src_of(d: Decoded) -> ImageSrc {
    ImageSrc::rgba(d.width, d.height, d.pixels)
}

#[component]
pub fn App() -> impl IntoElement {
    let src = signal(ImageSrc::from(""));
    let title = signal(title_of(None, None));
    // Not reactive: nothing renders from it.
    let nav = stored(Nav {
        source: None,
        entries: Arc::new(Vec::new()),
        idx: 0,
    });
    // Bumped per navigation; replies for an older `seq` are dropped.
    let seq = stored(0u64);
    let Some(boot) = BOOT.get() else {
        log::error!("rapidimg-nsh: started without a boot state");
        return app_window().id("main").content(view);
    };
    let first = boot.first.lock().ok().and_then(|mut f| f.take());

    // Install the launch result: image, title, listing. Returns what still needs a folder scan.
    let install = move |r: anyhow::Result<Initial>| -> Option<(Arc<dyn MediaSource>, String)> {
        let initial = match r {
            Ok(i) => i,
            Err(e) => {
                log::error!("could not open: {e:#}");
                title.set(title_of(None, Some(&format!("{e:#}"))));
                return None;
            }
        };
        let scan = initial
            .scan_pending
            .then(|| initial.entries[0].name.clone());
        match initial.image {
            Some(Ok(d)) => {
                src.set(src_of(d));
                log::debug!("startup: image set at {} ms", rapidimg_core::since_start());
                title.set(title_of(initial.entries.first(), None));
            }
            Some(Err(e)) => title.set(title_of(None, Some(&e))),
            None => {}
        }
        let source = initial.source;
        nav.replace(Nav {
            source: Some(source.clone()),
            entries: Arc::new(initial.entries),
            idx: 0,
        });
        scan.map(|name| (source, name))
    };
    let cfg = boot.cfg.clone();
    let rescan = move |(source, name): (Arc<dyn MediaSource>, String)| async move {
        match blocking(move || launch::rescan(source, &cfg, &name)).await {
            Ok(Ok((entries, idx))) => nav.with(|n| {
                n.entries = Arc::new(entries);
                n.idx = idx;
            }),
            Ok(Err(e)) => log::warn!("folder scan failed: {e:#}"),
            Err(e) => log::warn!("folder scan did not finish: {e}"),
        }
    };
    if let Some(rx) = first {
        // Not awaited here: the window mounts at once and the image follows (waiting in the
        // body for a fast decode measured no faster; docs/benchmarks.md).
        spawn(async move {
            let Ok(Ok(r)) = blocking(move || rx.recv()).await else {
                return log::error!("startup decode did not finish");
            };
            if let Some(scan) = install(r) {
                rescan(scan).await;
            }
        });
    }

    let go = move |step: isize| {
        // shortcut: one MediaEntry clone per navigation (small: name + metadata).
        let Some((source, entry)) = nav.with(|n| {
            let len = n.entries.len();
            let source = n.source.clone().filter(|_| len > 1)?;
            n.idx = (n.idx as isize + step).rem_euclid(len as isize) as usize;
            Some((source, n.entries[n.idx].clone()))
        }) else {
            return;
        };
        let my = seq.with(|s| {
            *s += 1;
            *s
        });
        let (cfg, pool) = (boot.cfg.clone(), boot.pool.clone());
        spawn(async move {
            // shortcut: decodes cover 2560x1440 (no monitor size from NSH here), so a larger
            // monitor shows a slightly upscaled screen copy. Ask the surface once NSH exposes it.
            let name = entry.name.clone();
            let res = blocking(move || {
                pool.install(|| {
                    launch::decode_entry(
                        source.as_ref(),
                        &entry,
                        Want::Fast,
                        &cfg,
                        None,
                        Some((2560, 1440)),
                    )
                })
            })
            .await;
            if seq.get() != my {
                return;
            }
            match res {
                Ok(Ok(Some(d))) => {
                    src.set(src_of(d));
                    title.set(format!("{}{name} — rapidimg-nsh", prefix()));
                }
                Ok(Ok(None)) => {}
                Ok(Err(e)) => title.set(title_of(None, Some(&e))),
                Err(e) => log::warn!("decode did not finish: {e}"),
            }
        });
    };
    for key in ["right", "space", "pagedown"] {
        on_key(key, move |_| go(1));
    }
    for key in ["left", "backspace", "pageup"] {
        on_key(key, move |_| go(-1));
    }
    on_key("escape", |_| nsh_core::element::desktop::quit());
    on_key("q", |_| nsh_core::element::desktop::quit());

    app_window()
        .id("main")
        .title(move || title.get())
        .content(move || {
            view()
                .flex_1()
                .bg(rgb(0x121212))
                .items_center()
                .justify_center()
                .child(
                    image(move || src.get())
                        .w_full()
                        .h_full()
                        .object_fit(ResizeMode::ScaleDown),
                )
        })
}

fn prefix() -> String {
    std::env::var("RAPIDIMG_TITLE_PREFIX").unwrap_or_default()
}

fn main() -> impl std::process::Termination {
    rapidimg_core::mark_start();
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("rapidimg=info,warn"),
    )
    .format_timestamp_millis()
    .init();
    let path = std::env::args_os()
        .nth(1)
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    if !path.exists() {
        eprintln!(
            "rapidimg-nsh: {} not found\nusage: rapidimg-nsh [PATH]",
            path.display()
        );
        std::process::exit(1);
    }
    let cfg = Arc::new(Config::load());
    let pool = Arc::new(
        rayon::ThreadPoolBuilder::new()
            .num_threads(cfg.decode_threads())
            .thread_name(|i| format!("rapidimg-decode-{i}"))
            .build()
            .expect("failed to start decode thread pool"),
    );
    // Start the first decode before GTK starts.
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let cfg = cfg.clone();
        pool.spawn(move || {
            let r = launch::prepare(&path, &cfg);
            log::debug!(
                "startup: first image ready at {} ms",
                rapidimg_core::since_start()
            );
            let _ = tx.send(r);
        });
    }
    let _ = BOOT.set(Boot {
        cfg,
        pool,
        first: Mutex::new(Some(rx)),
    });
    log::debug!(
        "startup: NSH starting at {} ms",
        rapidimg_core::since_start()
    );
    nsh_platform_linux::run_app(
        nsh_platform_linux::AppSource::Rust(nsh_platform_linux::Root::of::<App>()),
        nsh_platform_linux::AppOptions {
            title: title_of(None, None),
            app_id: "io.github.alchemist_aloha.rapidimg".to_owned(),
            size: (1280, 840),
            ..Default::default()
        },
    )
}
