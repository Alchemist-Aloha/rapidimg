//! firstframe: spawn a viewer on a (headless) wlroots compositor and timestamp, from the
//! compositor's own screencopy frames, when its window first appears and when the centre of
//! that window first shows image content.
//!
//! usage: firstframe [--timeout-ms N] [--min-stdev S] [--dump FILE.ppm] -- CMD [ARGS...]
//!
//! `--dump` writes the detected frame, cropped to the window, as a binary PPM.
//!
//! Prints one JSON object. Times are ms from just before `spawn`, on CLOCK_MONOTONIC:
//! - `map`: first frame that differs from the desktop before launch (a window, even blank).
//! - `image`: first frame whose window-centre patch has luma stdev > `--min-stdev` (default 2),
//!   i.e. textured content instead of a flat background, and that patch differs from the desktop
//!   before launch in at least 90% of its pixels (so an overlay that was already there never
//!   counts). Viewers centre the fitted image, so this is "the image is on screen" without
//!   knowing any viewer's colours. Check with `--dump` that the frame really shows the image.
//!
//! Timestamps are the frames' presentation times from `zwlr_screencopy_frame_v1.ready` when
//! they are on CLOCK_MONOTONIC (checked against receipt), else the receipt time.
//! Frames are taken with `copy_with_damage`, so every damaged output frame is seen.
//! The output's refresh rate bounds the resolution: run the compositor at a high rate.

use std::fs::File;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::process::{Child, Command};
use std::time::Duration;
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, delegate_noop};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as mgr,
};

fn mono_ns() -> i128 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid, writable timespec for the duration of the call.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as i128 * 1_000_000_000 + ts.tv_nsec as i128
}

#[derive(Default)]
struct State {
    shm: Option<wl_shm::WlShm>,
    output: Option<wl_output::WlOutput>,
    mgr: Option<mgr::ZwlrScreencopyManagerV1>,
    /// format, width, height, stride of the shm buffer the compositor wants
    fmt: Option<(wl_shm::Format, u32, u32, u32)>,
    buffer_done: bool,
    ready: Option<i128>,
    failed: bool,
    y_invert: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        s: &mut Self,
        r: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = e
        {
            match interface.as_str() {
                "wl_shm" => s.shm = Some(r.bind(name, 1, qh, ())),
                "wl_output" if s.output.is_none() => s.output = Some(r.bind(name, 1, qh, ())),
                "zwlr_screencopy_manager_v1" => s.mgr = Some(r.bind(name, version.min(3), qh, ())),
                _ => {}
            }
        }
    }
}

impl Dispatch<frame::ZwlrScreencopyFrameV1, ()> for State {
    fn event(
        s: &mut Self,
        _: &frame::ZwlrScreencopyFrameV1,
        e: frame::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            frame::Event::Buffer {
                format: WEnum::Value(f),
                width,
                height,
                stride,
            } => s.fmt = Some((f, width, height, stride)),
            frame::Event::BufferDone => s.buffer_done = true,
            frame::Event::Flags {
                flags: WEnum::Value(f),
            } => s.y_invert = f.contains(frame::Flags::YInvert),
            frame::Event::Ready {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => {
                let sec = ((tv_sec_hi as i128) << 32) | tv_sec_lo as i128;
                s.ready = Some(sec * 1_000_000_000 + tv_nsec as i128);
            }
            frame::Event::Failed => s.failed = true,
            _ => {}
        }
    }
}

delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_output::WlOutput);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore mgr::ZwlrScreencopyManagerV1);

/// One captured output frame: 0xXXRRGGBB-ish little-endian 4-byte pixels (ARGB/XRGB8888).
struct Shot {
    w: usize,
    h: usize,
    stride: usize,
    px: Vec<u8>,
}

impl Shot {
    fn luma(&self, x: usize, y: usize) -> f64 {
        let i = y * self.stride + x * 4;
        let (b, g, r) = (self.px[i], self.px[i + 1], self.px[i + 2]);
        0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64
    }
    /// Bounding box of pixels that differ from `base` (the window plus its decorations).
    fn diff_box(&self, base: &Shot) -> Option<(usize, usize, usize, usize)> {
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        for y in (0..self.h).step_by(2) {
            let row = y * self.stride;
            for x in (0..self.w).step_by(2) {
                let i = row + x * 4;
                if self.px[i..i + 3] != base.px[i..i + 3] {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
            }
        }
        (x0 != usize::MAX).then_some((x0, y0, x1, y1))
    }
    fn write_ppm(&self, path: &str, b: (usize, usize, usize, usize)) -> std::io::Result<()> {
        let (w, h) = (b.2 - b.0 + 1, b.3 - b.1 + 1);
        let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
        for y in b.1..=b.3 {
            for x in b.0..=b.2 {
                let i = y * self.stride + x * 4;
                out.extend_from_slice(&[self.px[i + 2], self.px[i + 1], self.px[i]]);
            }
        }
        std::fs::write(path, out)
    }
    /// Luma standard deviation of a square patch around the centre of `b`, or 0 when under 90%
    /// of that patch differs from `base`.
    fn centre_stdev(&self, b: (usize, usize, usize, usize), base: &Shot) -> f64 {
        let (cx, cy) = ((b.0 + b.2) / 2, (b.1 + b.3) / 2);
        let half = 12.min((b.2 - b.0) / 4).min((b.3 - b.1) / 4).max(1);
        let (mut n, mut s, mut s2, mut changed) = (0.0, 0.0, 0.0, 0.0);
        for y in cy - half..cy + half {
            for x in cx - half..cx + half {
                let l = self.luma(x, y);
                let i = y * self.stride + x * 4;
                if self.px[i..i + 3] != base.px[i..i + 3] {
                    changed += 1.0;
                }
                n += 1.0;
                s += l;
                s2 += l * l;
            }
        }
        if changed < 0.9 * n {
            return 0.0;
        }
        (s2 / n - (s / n).powi(2)).max(0.0).sqrt()
    }
}

struct Capture {
    conn: Connection,
    q: wayland_client::EventQueue<State>,
    st: State,
    file: File,
    buf: Option<wl_buffer::WlBuffer>,
}

impl Capture {
    /// Next frame; with `damage`, waits until the output changes. Returns (ts_ns, receipt_ns, shot).
    fn grab(&mut self, damage: bool) -> Result<(i128, i128, Shot), String> {
        let qh = self.q.handle();
        let (m, out) = (self.st.mgr.clone(), self.st.output.clone());
        let fr = m.ok_or("no zwlr_screencopy_manager_v1")?.capture_output(
            0,
            out.as_ref().ok_or("no output")?,
            &qh,
            (),
        );
        self.st.buffer_done = false;
        self.st.ready = None;
        self.st.failed = false;
        while !self.st.buffer_done && !self.st.failed {
            self.q
                .blocking_dispatch(&mut self.st)
                .map_err(|e| e.to_string())?;
        }
        let (fmt, w, h, stride) = self.st.fmt.ok_or("no shm format offered")?;
        if self.buf.is_none() {
            let size = (stride * h) as u64;
            self.file.set_len(size).map_err(|e| e.to_string())?;
            let shm = self.st.shm.as_ref().ok_or("no wl_shm")?;
            let pool = shm.create_pool(self.file.as_fd(), size as i32, &qh, ());
            self.buf = Some(pool.create_buffer(0, w as i32, h as i32, stride as i32, fmt, &qh, ()));
            pool.destroy();
        }
        let buf = self.buf.as_ref().ok_or("no buffer")?;
        if damage {
            fr.copy_with_damage(buf);
        } else {
            fr.copy(buf);
        }
        while self.st.ready.is_none() && !self.st.failed {
            self.q
                .blocking_dispatch(&mut self.st)
                .map_err(|e| e.to_string())?;
        }
        let recv = mono_ns();
        fr.destroy();
        let _ = self.conn.flush();
        if self.st.failed {
            return Err("screencopy failed".into());
        }
        let mut px = vec![0; (stride * h) as usize];
        self.file
            .read_exact_at(&mut px, 0)
            .map_err(|e| e.to_string())?;
        let ts = self.st.ready.unwrap_or(recv);
        // Presentation clock is CLOCK_MONOTONIC on wlroots; fall back if it isn't.
        let ts = if (recv - ts).abs() < 1_000_000_000 {
            ts
        } else {
            recv
        };
        Ok((
            ts,
            recv,
            Shot {
                w: w as usize,
                h: h as usize,
                stride: stride as usize,
                px,
            },
        ))
    }
}

fn kill(child: &mut Child) {
    // SAFETY: plain signal to our own child's pid; SIGTERM lets toolkits exit cleanly.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    for _ in 0..100 {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut timeout_ms = 10_000u64;
    let mut min_stdev = 2.0;
    let mut dump: Option<String> = None;
    let sep = args.iter().position(|a| a == "--").unwrap_or_else(|| {
        eprintln!("usage: firstframe [--timeout-ms N] [--min-stdev S] -- CMD [ARGS...]");
        std::process::exit(2)
    });
    let mut it = args[..sep].iter();
    while let Some(a) = it.next() {
        let raw = it.next();
        if a == "--dump" {
            dump = raw.cloned();
            continue;
        }
        let v = raw.and_then(|v| v.parse::<f64>().ok());
        match (a.as_str(), v) {
            ("--timeout-ms", Some(v)) => timeout_ms = v as u64,
            ("--min-stdev", Some(v)) => min_stdev = v,
            _ => {
                eprintln!("bad option {a}");
                std::process::exit(2)
            }
        }
    }
    let cmd = &args[sep + 1..];
    let conn = Connection::connect_to_env().unwrap_or_else(|e| {
        eprintln!("wayland: {e}");
        std::process::exit(2)
    });
    let q = conn.new_event_queue();
    let _reg = conn.display().get_registry(&q.handle(), ());
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let path = format!("{dir}/firstframe-{}", std::process::id());
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap_or_else(|e| {
            eprintln!("{path}: {e}");
            std::process::exit(2)
        });
    let _ = std::fs::remove_file(&path);
    let mut cap = Capture {
        conn,
        q,
        st: State::default(),
        file,
        buf: None,
    };
    if let Err(e) = cap.q.roundtrip(&mut cap.st) {
        eprintln!("wayland roundtrip: {e}");
        std::process::exit(2);
    }
    let base = match cap.grab(false) {
        Ok((_, _, s)) => s,
        Err(e) => {
            eprintln!("baseline capture: {e}");
            std::process::exit(2)
        }
    };
    let t0 = mono_ns();
    let mut child = match Command::new(&cmd[0]).args(&cmd[1..]).spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("spawn {}: {e}", cmd[0]);
            std::process::exit(2)
        }
    };
    // `copy_with_damage` blocks until something changes, so a viewer that never draws is
    // caught by this watchdog rather than the loop's deadline.
    let pid = child.id() as i32;
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(timeout_ms + 2000));
        // SAFETY: signal to our own child's pid.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        println!("{{\"map\": null, \"image\": null, \"timeout\": true}}");
        std::process::exit(1);
    });
    let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms);
    let (mut t_map, mut t_image, mut frames, mut boxr) = (None, None, 0u32, None);
    let (mut stdev_last, mut lag_max) = (0.0f64, 0i128);
    let ms = |t: i128| ((t - t0) as f64 / 1e4).round() / 100.0;
    while std::time::Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            eprintln!("viewer exited early: {status}");
            break;
        }
        let (ts, recv, shot) = match cap.grab(true) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("{e}");
                break;
            }
        };
        frames += 1;
        lag_max = lag_max.max(recv - ts);
        let Some(b) = shot.diff_box(&base) else {
            continue;
        };
        if b.2 - b.0 < 32 || b.3 - b.1 < 32 {
            continue; // a cursor or a sliver of damage, not a window
        }
        t_map.get_or_insert(ts);
        boxr = Some(b);
        stdev_last = shot.centre_stdev(b, &base);
        if stdev_last > min_stdev {
            t_image = Some(ts);
            if let Some(p) = &dump
                && let Err(e) = shot.write_ppm(p, b)
            {
                eprintln!("{p}: {e}");
            }
            break;
        }
    }
    kill(&mut child);
    let opt = |t: Option<i128>| t.map_or("null".to_string(), |t| format!("{}", ms(t)));
    println!(
        "{{\"map\": {}, \"image\": {}, \"frames\": {frames}, \"box\": {}, \"centre_stdev\": {:.1}, \"max_copy_lag_ms\": {:.2}}}",
        opt(t_map),
        opt(t_image),
        boxr.map_or("null".into(), |b| format!(
            "[{}, {}, {}, {}]",
            b.0, b.1, b.2, b.3
        )),
        stdev_last,
        lag_max as f64 / 1e6
    );
    if t_image.is_none() {
        std::process::exit(1);
    }
}
