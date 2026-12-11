//! rapidimg: a Wayland image viewer on egui (eframe, glow renderer) over the shared
//! `rapidimg-core`.
//!
//! `main` parses the CLI, starts logging and the decode pool, and
//! starts the first decode and the UI font lookup on the pool before eframe creates the
//! window and GL context; the app creator then waits for them, so the window's first frame
//! already shows the image.

mod clipboard;
mod keys;
mod material;
mod portal;
mod theme;
mod viewer;

use eframe::egui;
use rapidimg_core::config::{self, Config};
use rapidimg_core::{decode, launch, source};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::channel;

const USAGE: &str = "usage: rapidimg [--gallery] [PATH]\n       rapidimg --decode-check FILE...\n\n  PATH  image, directory, or archive (.zip .cbz .tar[.gz|.zst|.xz] .7z .cb7)\n  --decode-check  decode every image (archives: every entry) without a window; exit 1 on failure\n";

/// Test harnesses (e.g. compositor workspace rules) can tag windows via `RAPIDIMG_TITLE_PREFIX`.
pub fn title_prefix() -> &'static str {
    static P: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    P.get_or_init(|| std::env::var("RAPIDIMG_TITLE_PREFIX").unwrap_or_default())
}

/// The launch listing and first image (or its error) before textures exist.
type Prepared = anyhow::Result<(launch::Initial, Option<Result<viewer::Prepared, String>>)>;

/// The launch decode before textures exist.
enum Started {
    Gallery(PathBuf),
    Image(Box<Prepared>),
}

struct App {
    viewer: viewer::Viewer,
    clipboard: clipboard::Clipboard,
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.viewer.filter_input(raw_input);
        self.clipboard
            .input(ctx, raw_input, self.viewer.search_clipboard_session());
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.viewer.frame(ui);
        self.clipboard.output(ui.ctx());
        if self.viewer.wants_quit() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

fn main() -> eframe::Result {
    rapidimg_core::mark_start();
    // RUST_LOG overrides, e.g. RUST_LOG=rapidimg=debug for per-image decode timings.
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("rapidimg=info,warn"),
    )
    .format_timestamp_millis()
    .init();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "--decode-check") {
        let paths: Vec<PathBuf> = args[1..].iter().map(PathBuf::from).collect();
        let ok = !paths.is_empty() && launch::decode_check(&paths, |line| println!("{line}"));
        std::process::exit(if ok { 0 } else { 1 });
    }
    let mut gallery = false;
    let mut path = None;
    for a in args {
        match a.to_str() {
            Some("--gallery" | "-g") => gallery = true,
            Some("--help" | "-h") => {
                print!("{USAGE}");
                return Ok(());
            }
            Some("--version" | "-V") => {
                println!("rapidimg {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            _ => path = Some(PathBuf::from(a)),
        }
    }
    let path = path.unwrap_or_else(|| PathBuf::from("."));
    if !path.exists() {
        eprintln!("rapidimg: {} not found\n\n{USAGE}", path.display());
        std::process::exit(1);
    }
    let cfg = Arc::new(Config::load());
    // A folder or archive opens in `general.launch_view`; `--gallery` forces the grid.
    let container = path.is_dir() || source::is_archive_path(&path);
    let gallery = gallery || (container && cfg.general.launch_view == config::LaunchView::Gallery);
    // Decoding runs on its own pool so it never competes with the UI thread.
    let pool = Arc::new(
        rayon::ThreadPoolBuilder::new()
            .num_threads(cfg.decode_threads())
            .thread_name(|i| format!("rapidimg-decode-{i}"))
            .build()
            .expect("failed to start decode thread pool"),
    );
    // Start the first decode and the font lookup before eframe creates the window.
    let (boot_tx, boot_rx) = channel();
    if gallery {
        let _ = boot_tx.send(Started::Gallery(path));
    } else {
        let cfg = cfg.clone();
        pool.spawn(move || {
            let r = launch::prepare(&path, &cfg).map(|mut i| {
                let name = i
                    .entries
                    .first()
                    .map(|e| e.name.clone())
                    .unwrap_or_default();
                // shortcut: the GL limit is unknown before the window; 16384 px (the decoder
                // cap) fits current desktop GPUs. Later decodes use the real limit.
                let img = i.image.take().map(|r| {
                    r.and_then(|d| viewer::prepare(d, &name, decode::MAX_TEXTURE as usize))
                });
                (i, img)
            });
            log::debug!(
                "startup: first image ready at {} ms",
                rapidimg_core::since_start()
            );
            let _ = boot_tx.send(Started::Image(Box::new(r)));
        });
    }
    let (theme_tx, theme_rx) = channel();
    {
        let theme = cfg.theme.clone();
        pool.spawn(move || {
            let _ = theme_tx.send(viewer::ResolvedTheme::initial(&theme));
        });
    }
    let viewport = egui::ViewportBuilder::default()
        .with_title(format!("{}rapidimg", title_prefix()))
        .with_app_id("rapidimg")
        .with_inner_size([1280.0, 840.0])
        .with_min_inner_size([320.0, 240.0])
        .with_decorations(!cfg.general.borderless)
        .with_fullscreen(cfg.general.start_fullscreen);
    let options = eframe::NativeOptions {
        viewport,
        clipboard_shortcuts: false,
        ..Default::default()
    };
    log::debug!(
        "startup: eframe starting at {} ms",
        rapidimg_core::since_start()
    );
    let result = eframe::run_native(
        "rapidimg",
        options,
        Box::new(move |cc| {
            log::debug!(
                "startup: window and GL ready at {} ms",
                rapidimg_core::since_start()
            );
            // Blocks only until the work that started before the window finishes.
            let started = boot_rx.recv().map_err(|e| e.to_string())?;
            let theme = theme_rx.recv().map_err(|e| e.to_string())?;
            let ctx = &cc.egui_ctx;
            let launch = match started {
                Started::Gallery(p) => viewer::Launch::Gallery(p),
                Started::Image(r) => viewer::Launch::Image((*r).map(|(i, img)| {
                    let name = i
                        .entries
                        .first()
                        .map(|e| e.name.clone())
                        .unwrap_or_default();
                    viewer::Initial {
                        source: i.source,
                        entries: i.entries,
                        image: img.map(|r| match r {
                            Ok(p) => (Some(p.upload(ctx, &name)), None),
                            Err(e) => (None, Some(e)),
                        }),
                        scan_pending: i.scan_pending,
                    }
                })),
            };
            let viewer = viewer::Viewer::new(ctx, cfg, pool, viewer::Boot { launch, theme });
            Ok(Box::new(App {
                viewer,
                clipboard: clipboard::Clipboard::new(cc),
            }))
        }),
    );
    viewer::finish_saving_preferences();
    result
}
