mod cache;
mod config;
mod decode;
mod keys;
mod palette;
mod source;
mod viewer;

use gpui_kit::*;
use std::path::PathBuf;

const USAGE: &str = "usage: rapidimg [--gallery] [PATH]\n\n  PATH  image, directory, or archive (.zip .cbz .tar[.gz|.zst|.xz] .7z .cb7)\n";

/// Test harnesses (e.g. compositor workspace rules) can tag windows via `RAPIDIMG_TITLE_PREFIX`.
pub fn title_prefix() -> &'static str {
    static P: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    P.get_or_init(|| std::env::var("RAPIDIMG_TITLE_PREFIX").unwrap_or_default())
}

fn main() {
    let mut gallery = false;
    let mut path = None;
    for a in std::env::args_os().skip(1) {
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
    // A bare directory starts in the grid, per the spec.
    let gallery = gallery || path.is_dir();

    let cfg = config::Config::load();
    // Decoding runs on its own pool so it never competes with GPUI's UI thread.
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(cfg.decode_threads())
        .thread_name(|i| format!("rapidimg-decode-{i}"))
        .build()
        .expect("failed to start decode thread pool");
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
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
            let cfg = cfg.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                if fullscreen {
                    window.toggle_fullscreen();
                }
                cx.new(|cx| viewer::Viewer::new(cfg, pool, path, gallery, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
