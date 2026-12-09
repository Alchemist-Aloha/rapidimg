//! rapidimg: a Wayland-only, GPU-accelerated image viewer built on GPUI and gpui-kit.
//!
//! `main` parses the CLI, starts logging, the decode pool and the GPUI app, or runs the headless
//! `--decode-check` canary used by CI and packaging.

mod cache;
mod config;
mod decode;
mod font;
mod keys;
mod material;
mod palette;
mod source;
mod viewer;

use gpui_kit::*;
use std::path::PathBuf;

const USAGE: &str = "usage: rapidimg [--gallery] [PATH]\n       rapidimg --decode-check FILE...\n\n  PATH  image, directory, or archive (.zip .cbz .tar[.gz|.zst|.xz] .7z .cb7)\n  --decode-check  decode every image (archives: every entry) without a window; exit 1 on failure\n";

/// Milliseconds since `main` started, for `debug!` startup timings.
pub fn since_start() -> u128 {
    START.get().map_or(0, |t| t.elapsed().as_millis())
}
static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Test harnesses (e.g. compositor workspace rules) can tag windows via `RAPIDIMG_TITLE_PREFIX`.
pub fn title_prefix() -> &'static str {
    static P: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    P.get_or_init(|| std::env::var("RAPIDIMG_TITLE_PREFIX").unwrap_or_default())
}

/// Headless canary for packaged builds: real files through the real decoders, no GPU or display.
fn decode_check(paths: &[PathBuf]) -> bool {
    use source::MediaSource;
    let cfg = config::Config::default();
    let ok = std::cell::Cell::new(true);
    let check = |label: String, bytes: &[u8], name: &str| {
        let mut wants = vec![decode::Want::Fast];
        if source::is_raw_name(name) {
            wants.push(decode::Want::Full);
        }
        for want in wants {
            let t = std::time::Instant::now();
            match decode::decode(bytes, name, want, &cfg, None, None) {
                Ok(d) if d.width > 0 && d.bgra.len() == (d.width * d.height * 4) as usize => {
                    println!(
                        "ok    {label}  {}x{}  {} frame(s)  {:?}  {} ms",
                        d.width,
                        d.height,
                        1 + d.more.len(),
                        d.stage,
                        t.elapsed().as_millis()
                    )
                }
                Ok(_) => {
                    ok.set(false);
                    println!("FAIL  {label}  empty or malformed pixel buffer");
                }
                Err(e) => {
                    ok.set(false);
                    println!("FAIL  {label}  {e:#}");
                }
            }
        }
    };
    for p in paths {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if source::is_archive_path(p) {
            let entries = source::ArchiveSource::open(p).and_then(|a| Ok((a.list_entries()?, a)));
            match entries {
                Ok((entries, a)) if !entries.is_empty() => {
                    for e in entries {
                        match a.read_bytes(&e) {
                            Ok(b) => check(format!("{name}!{}", e.name), &b, &e.name),
                            Err(err) => {
                                ok.set(false);
                                println!("FAIL  {name}!{}  {err:#}", e.name);
                            }
                        }
                    }
                }
                Ok(_) => {
                    ok.set(false);
                    println!("FAIL  {name}  no images in archive");
                }
                Err(e) => {
                    ok.set(false);
                    println!("FAIL  {name}  {e:#}");
                }
            }
        } else {
            match std::fs::read(p) {
                Ok(b) => check(name.clone(), &b, &name),
                Err(e) => {
                    ok.set(false);
                    println!("FAIL  {name}  {e}");
                }
            }
        }
    }
    ok.get()
}

fn main() {
    START.get_or_init(std::time::Instant::now);
    // RUST_LOG overrides, e.g. RUST_LOG=rapidimg=debug for per-image decode timings.
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("rapidimg=info,warn"),
    )
    .format_timestamp_millis()
    .init();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "--decode-check") {
        let paths: Vec<PathBuf> = args[1..].iter().map(PathBuf::from).collect();
        std::process::exit(if !paths.is_empty() && decode_check(&paths) {
            0
        } else {
            1
        });
    }
    let mut gallery = false;
    let mut path = None;
    for a in args {
        match a.to_str() {
            Some("--gallery" | "-g") => gallery = true,
            Some("--help" | "-h") => return print!("{USAGE}"),
            Some("--version" | "-V") => return println!("rapidimg {}", env!("CARGO_PKG_VERSION")),
            _ => path = Some(PathBuf::from(a)),
        }
    }
    let path = path.unwrap_or_else(|| PathBuf::from("."));
    if !path.exists() {
        eprintln!("rapidimg: {} not found\n\n{USAGE}", path.display());
        std::process::exit(1);
    }
    let cfg = std::sync::Arc::new(config::Config::load());
    // A folder or archive opens in `general.launch_view`; `--gallery` forces the grid.
    let container = path.is_dir() || source::is_archive_path(&path);
    let gallery = gallery || (container && cfg.general.launch_view == config::LaunchView::Gallery);
    // Decoding runs on its own pool so it never competes with GPUI's UI thread.
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(cfg.decode_threads())
        .thread_name(|i| format!("rapidimg-decode-{i}"))
        .build()
        .expect("failed to start decode thread pool");
    let pool = std::sync::Arc::new(pool);
    // Start decoding before GPUI initializes, then await the result without blocking its loop.
    let boot = viewer::boot(&cfg, &pool, path, gallery);
    log::debug!("startup: config and pool ready at {} ms", since_start());
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            log::debug!("startup: GPUI app running at {} ms", since_start());
            gpui_kit::init(cx);
            // Named before gpui-kit's deferred probe of `.SystemUIFont`, which then is skipped.
            let ui_font = font::resolve(&cfg.theme, None);
            if let Some(family) = &ui_font.family {
                component::theme::Theme::global_mut(cx).font_family = family.clone();
            }
            cx.set_global(ui_font);
            log::debug!("startup: gpui-kit initialised at {} ms", since_start());
            keys::bind(&cfg, cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.), px(840.)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some(format!("{}rapidimg", title_prefix()).into()),
                    ..Default::default()
                }),
                app_id: Some("rapidimg".into()),
                window_decorations: Some(if cfg.general.borderless {
                    WindowDecorations::Client
                } else {
                    WindowDecorations::Server
                }),
                window_min_size: Some(size(px(320.), px(240.))),
                ..Default::default()
            };
            let fullscreen = cfg.general.start_fullscreen;
            cx.spawn(async move |cx| {
                let boot = boot.await;
                let opened = cx.update(|cx| {
                    gpui_kit::open_window(options, cx, move |window, cx| {
                        if fullscreen {
                            window.toggle_fullscreen();
                        }
                        log::debug!("startup: window created at {} ms", since_start());
                        cx.new(|cx| viewer::Viewer::new(cfg, pool, boot, window, cx))
                    })
                });
                if let Err(e) = opened.await {
                    log::error!("could not open rapidimg window: {e:#}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
}
