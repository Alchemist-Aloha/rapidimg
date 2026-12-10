//! rapidimg-egui: a minimal egui (eframe) frontend over `rapidimg-core`.
//!
//! Shows one image fitted to the window (never upscaled) and steps through its folder or
//! archive with the arrow keys. It exists to measure launch-to-first-image against the GPUI
//! frontend and as the smallest reference for porting. No gallery, zoom, prefetch, theming
//! or settings.
//!
//! Launch order, as in the GPUI frontend: the first decode starts on the pool before eframe
//! creates the window and GL context; the app creator then waits for it, so the window's
//! first buffer already contains the image.

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use rapidimg_core::config::Config;
use rapidimg_core::decode::{Decoded, Want};
use rapidimg_core::launch::{self, Initial};
use rapidimg_core::source::{MediaEntry, MediaSource};
use rayon::prelude::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

/// Results from pool jobs. Each job sends exactly one.
enum Msg {
    Image {
        seq: u64,
        img: Result<Option<ColorImage>, String>,
    },
    Listing(anyhow::Result<(Vec<MediaEntry>, usize)>),
}

struct App {
    cfg: Arc<Config>,
    pool: Arc<rayon::ThreadPool>,
    source: Arc<dyn MediaSource>,
    entries: Vec<MediaEntry>,
    idx: usize,
    /// Bumped per navigation; replies for an older `seq` are dropped.
    seq: u64,
    tex: Option<TextureHandle>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

/// Straight RGBA -> egui's premultiplied `Color32`, in one parallel pass.
fn to_color_image(d: &Decoded) -> ColorImage {
    let mut px = Vec::new();
    d.pixels
        .par_chunks_exact(4)
        .map(|p| Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]))
        .collect_into_vec(&mut px);
    ColorImage::new([d.width as usize, d.height as usize], px)
}

fn title(entry: Option<&MediaEntry>) -> String {
    let prefix = std::env::var("RAPIDIMG_TITLE_PREFIX").unwrap_or_default();
    match entry {
        Some(e) => format!("{prefix}{} — rapidimg-egui", e.name),
        None => format!("{prefix}rapidimg-egui"),
    }
}

impl App {
    fn new(
        cc: &eframe::CreationContext<'_>,
        cfg: Arc<Config>,
        pool: Arc<rayon::ThreadPool>,
        boot: Receiver<anyhow::Result<(Initial, Option<ColorImage>)>>,
    ) -> Result<Self, String> {
        log::debug!(
            "startup: window and GL ready at {} ms",
            rapidimg_core::since_start()
        );
        // Blocks only until the decode that started before the window finishes.
        let (initial, img) = boot.recv().map_err(|e| e.to_string())?.map_err(|e| {
            log::error!("could not open: {e:#}");
            format!("{e:#}")
        })?;
        let (tx, rx) = channel();
        let mut app = App {
            cfg,
            pool,
            source: initial.source,
            entries: initial.entries,
            idx: 0,
            seq: 0,
            tex: None,
            tx,
            rx,
        };
        match (img, initial.image) {
            (Some(img), _) => app.set_image(&cc.egui_ctx, img),
            (None, Some(Err(e))) => {
                cc.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Title(format!(
                        "{} — {e}",
                        title(None)
                    )))
            }
            (None, _) => {}
        }
        if initial.scan_pending && !app.entries.is_empty() {
            let (src, cfg, tx, ctx) = (
                app.source.clone(),
                app.cfg.clone(),
                app.tx.clone(),
                cc.egui_ctx.clone(),
            );
            let name = app.entries[0].name.clone();
            app.pool.spawn(move || {
                let _ = tx.send(Msg::Listing(launch::rescan(src, &cfg, &name)));
                ctx.request_repaint();
            });
        }
        Ok(app)
    }

    fn set_image(&mut self, ctx: &egui::Context, img: ColorImage) {
        // Replacing the handle frees the previous texture.
        self.tex = Some(ctx.load_texture("image", img, TextureOptions::LINEAR));
        log::debug!(
            "startup: texture queued at {} ms",
            rapidimg_core::since_start()
        );
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title(
            self.entries.get(self.idx),
        )));
    }

    fn go(&mut self, ctx: &egui::Context, step: isize) {
        let n = self.entries.len();
        if n < 2 {
            return;
        }
        self.idx = (self.idx as isize + step).rem_euclid(n as isize) as usize;
        self.seq += 1;
        let (seq, src, cfg, tx, ctx2) = (
            self.seq,
            self.source.clone(),
            self.cfg.clone(),
            self.tx.clone(),
            ctx.clone(),
        );
        // shortcut: one MediaEntry clone per navigation (small: name + metadata).
        let entry = self.entries[self.idx].clone();
        let screen = ctx.input(|i| {
            let ppp = i.pixels_per_point;
            i.viewport()
                .monitor_size
                .map(|s| ((s.x * ppp) as u32, (s.y * ppp) as u32))
        });
        self.pool.spawn(move || {
            let img = launch::decode_entry(src.as_ref(), &entry, Want::Fast, &cfg, None, screen)
                .map(|d| d.as_ref().map(to_color_image));
            let _ = tx.send(Msg::Image { seq, img });
            ctx2.request_repaint();
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Image { seq, img } if seq == self.seq => match img {
                    Ok(Some(img)) => self.set_image(&ctx, img),
                    Ok(None) => {}
                    Err(e) => ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                        "{} — {e}",
                        title(None)
                    ))),
                },
                Msg::Image { .. } => {}
                Msg::Listing(Ok((entries, idx))) => {
                    self.entries = entries;
                    self.idx = idx;
                }
                Msg::Listing(Err(e)) => log::warn!("folder scan failed: {e:#}"),
            }
        }
        let (next, prev, quit) = ctx.input(|i| {
            use egui::Key::*;
            (
                i.key_pressed(ArrowRight) || i.key_pressed(Space) || i.key_pressed(PageDown),
                i.key_pressed(ArrowLeft) || i.key_pressed(Backspace) || i.key_pressed(PageUp),
                i.key_pressed(Escape) || i.key_pressed(Q),
            )
        });
        if quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if next || prev {
            self.go(&ctx, if next { 1 } else { -1 });
        }
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, Color32::from_gray(18));
        if let Some(tex) = &self.tex {
            // Fit, never upscale: texture pixels -> points.
            let px = tex.resolution_vec2() / ctx.pixels_per_point();
            let scale = (rect.width() / px.x).min(rect.height() / px.y).min(1.0);
            let r = egui::Rect::from_center_size(rect.center(), px * scale);
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter().image(tex.id(), r, uv, Color32::WHITE);
        }
    }
}

fn main() -> eframe::Result {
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
            "rapidimg-egui: {} not found\nusage: rapidimg-egui [PATH]",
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
    // Start the first decode before eframe creates the window and GL context.
    let (boot_tx, boot_rx) = channel();
    {
        let cfg = cfg.clone();
        pool.spawn(move || {
            let r = launch::prepare(&path, &cfg).map(|mut i| {
                let img = match &i.image {
                    Some(Ok(d)) => Some(to_color_image(d)),
                    _ => None,
                };
                // The pixels now live in `img`; drop the RGBA copy on this thread.
                if let Some(Ok(d)) = &mut i.image {
                    d.pixels = Vec::new();
                }
                (i, img)
            });
            log::debug!(
                "startup: first image ready at {} ms",
                rapidimg_core::since_start()
            );
            let _ = boot_tx.send(r);
        });
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title(None))
            .with_app_id("rapidimg")
            .with_inner_size([1280.0, 840.0])
            .with_min_inner_size([320.0, 240.0]),
        ..Default::default()
    };
    log::debug!(
        "startup: eframe starting at {} ms",
        rapidimg_core::since_start()
    );
    eframe::run_native(
        "rapidimg-egui",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, cfg, pool, boot_rx)?))),
    )
}
