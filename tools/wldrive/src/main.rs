//! Scripted input for GUI tests on a **private headless compositor** (see
//! `tools/guitest/run.sh`) through the virtual-keyboard and virtual-pointer protocols. Never
//! point `WAYLAND_DISPLAY` at a real session: the events go to whatever window has focus there.
//!
//! Start it before the app (so the seat has a keyboard and pointer when the window maps); it
//! reads one command per line on stdin and answers `ok` or `err: …` on stdout:
//!
//! ```text
//! key ctrl-shift-r     # GPUI keystroke syntax; several keys = a sequence (`key g g`)
//! type hello           # lowercase letters, digits, space, `.`, `-`, `_`
//! hold ctrl            # modifier held for the following pointer commands; `hold none`
//! move 960 540         # absolute, output pixels (1920x1080)
//! click [left|right|middle] [X Y]
//! drag X1 Y1 X2 Y2    # all in one burst; for a drag over frames: press X Y; sleep; move; release
//! press [X Y] / release [X Y]
//! scroll DY            # wheel steps, positive = down
//! shot out.png         # screencopy of the first output
//! ```

use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::time::{SystemTime, UNIX_EPOCH};
use wayland_client::protocol::{
    wl_buffer, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1 as kbm, zwp_virtual_keyboard_v1 as kb,
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as scm,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1 as ptm, zwlr_virtual_pointer_v1 as pt,
};

const W: u32 = 1920;
const H: u32 = 1080;

#[derive(Default)]
struct State {
    seat: Option<wl_seat::WlSeat>,
    kbm: Option<kbm::ZwpVirtualKeyboardManagerV1>,
    ptm: Option<ptm::ZwlrVirtualPointerManagerV1>,
    shm: Option<wl_shm::WlShm>,
    output: Option<wl_output::WlOutput>,
    scm: Option<scm::ZwlrScreencopyManagerV1>,
    /// Screencopy buffer: format, width, height, stride.
    fmt: Option<(wl_shm::Format, u32, u32, u32)>,
    buffer_done: bool,
    ready: bool,
    failed: bool,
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
            name, interface, ..
        } = e
        {
            match interface.as_str() {
                "wl_seat" => s.seat = Some(r.bind(name, 1, qh, ())),
                "zwp_virtual_keyboard_manager_v1" => s.kbm = Some(r.bind(name, 1, qh, ())),
                "zwlr_virtual_pointer_manager_v1" => s.ptm = Some(r.bind(name, 1, qh, ())),
                "wl_shm" => s.shm = Some(r.bind(name, 1, qh, ())),
                "wl_output" if s.output.is_none() => s.output = Some(r.bind(name, 1, qh, ())),
                "zwlr_screencopy_manager_v1" => s.scm = Some(r.bind(name, 3, qh, ())),
                _ => {}
            }
        }
    }
}
wayland_client::delegate_noop!(State: ignore wl_seat::WlSeat);
wayland_client::delegate_noop!(State: ignore wl_shm::WlShm);
wayland_client::delegate_noop!(State: ignore wl_output::WlOutput);
wayland_client::delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
wayland_client::delegate_noop!(State: ignore wl_buffer::WlBuffer);
wayland_client::delegate_noop!(State: ignore scm::ZwlrScreencopyManagerV1);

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
            frame::Event::Ready { .. } => s.ready = true,
            frame::Event::Failed => s.failed = true,
            _ => {}
        }
    }
}

/// Capture the first output into `path` as an RGB PNG.
fn shot(
    conn: &Connection,
    q: &mut wayland_client::EventQueue<State>,
    s: &mut State,
    path: &str,
) -> Result<(), String> {
    let qh = q.handle();
    (s.buffer_done, s.ready, s.failed) = (false, false, false);
    let fr = s.scm.as_ref().ok_or("no screencopy")?.capture_output(
        0,
        s.output.as_ref().ok_or("no output")?,
        &qh,
        (),
    );
    while !s.buffer_done && !s.failed {
        q.blocking_dispatch(s).map_err(|e| e.to_string())?;
    }
    let (fmt, w, h, stride) = s.fmt.ok_or("no shm format offered")?;
    let tmp = std::env::temp_dir().join(format!("wldrive-shot-{}", std::process::id()));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&tmp);
    let size = (stride * h) as u64;
    file.set_len(size).map_err(|e| e.to_string())?;
    let pool = s
        .shm
        .as_ref()
        .ok_or("no wl_shm")?
        .create_pool(file.as_fd(), size as i32, &qh, ());
    let buf = pool.create_buffer(0, w as i32, h as i32, stride as i32, fmt, &qh, ());
    fr.copy(&buf);
    while !s.ready && !s.failed {
        q.blocking_dispatch(s).map_err(|e| e.to_string())?;
    }
    if s.failed {
        return Err("screencopy failed".into());
    }
    let mut px = vec![0; size as usize];
    file.read_exact_at(&mut px, 0).map_err(|e| e.to_string())?;
    let _ = conn.flush();
    // ARGB/XRGB8888 little-endian = B, G, R, X bytes.
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h as usize {
        for p in px[y * stride as usize..][..w as usize * 4]
            .as_chunks::<4>()
            .0
        {
            rgb.extend_from_slice(&[p[2], p[1], p[0]]);
        }
    }
    let out = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(out), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.write_header()
        .and_then(|mut wr| wr.write_image_data(&rgb))
        .map_err(|e| e.to_string())?;
    buf.destroy();
    pool.destroy();
    Ok(())
}
wayland_client::delegate_noop!(State: kbm::ZwpVirtualKeyboardManagerV1);
wayland_client::delegate_noop!(State: kb::ZwpVirtualKeyboardV1);
wayland_client::delegate_noop!(State: ptm::ZwlrVirtualPointerManagerV1);
wayland_client::delegate_noop!(State: pt::ZwlrVirtualPointerV1);

fn now() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u32)
}

/// Evdev code and whether shift is needed, for a key name in GPUI syntax (US layout).
fn code(k: &str) -> Option<(u32, bool)> {
    const LETTERS: &str = "qwertyuiop asdfghjkl zxcvbnm";
    let row = |s: &str, base: u32, c: char| s.find(c).map(|i| base + i as u32);
    let c = if k.chars().count() == 1 {
        k.chars().next()
    } else {
        None
    };
    if let Some(c) = c {
        if c.is_ascii_lowercase() {
            let (a, b) = LETTERS.split_at(11);
            let (b, z) = b.split_at(10);
            return row(a, 16, c)
                .or(row(b, 30, c))
                .or(row(z, 44, c))
                .map(|n| (n, false));
        }
        if c.is_ascii_uppercase() {
            return code(&c.to_ascii_lowercase().to_string()).map(|(n, _)| (n, true));
        }
        return Some(match c {
            '1'..='9' => (c as u32 - '1' as u32 + 2, false),
            '0' => (11, false),
            '-' => (12, false),
            '_' => (12, true),
            '=' => (13, false),
            '+' => (13, true),
            '[' => (26, false),
            ']' => (27, false),
            ',' => (51, false),
            '.' => (52, false),
            '/' => (53, false),
            ' ' => (57, false),
            _ => return None,
        });
    }
    Some((
        match k {
            "escape" => 1,
            "backspace" => 14,
            "tab" => 15,
            "enter" => 28,
            "space" => 57,
            "home" => 102,
            "up" => 103,
            "pageup" => 104,
            "left" => 105,
            "right" => 106,
            "end" => 107,
            "down" => 108,
            "pagedown" => 109,
            "delete" => 111,
            f if f.starts_with('f') => match f[1..].parse::<u32>().ok()? {
                n @ 1..=10 => 58 + n,
                11 => 87,
                12 => 88,
                _ => return None,
            },
            _ => return None,
        },
        false,
    ))
}

/// One GPUI keystroke (`ctrl-shift-r`, `shift--`) as (modifier mask, evdev code).
fn stroke(s: &str) -> Result<(u32, u32), String> {
    let (mut mods, mut rest) = (0u32, s);
    // xkb real-modifier bits of the compiled `us` keymap.
    for (p, bit) in [("ctrl-", 4), ("alt-", 8), ("super-", 64), ("shift-", 1)] {
        while let Some(r) = rest.strip_prefix(p).filter(|r| !r.is_empty()) {
            mods |= bit;
            rest = r;
        }
    }
    let (c, shift) = code(rest).ok_or_else(|| format!("unknown key {rest:?}"))?;
    Ok((if shift { mods | 1 } else { mods }, c))
}

fn keymap() -> Result<std::fs::File, String> {
    let out = std::process::Command::new("xkbcli")
        .args(["compile-keymap", "--layout", "us"])
        .output()
        .map_err(|e| format!("xkbcli: {e}"))?;
    let path = std::env::temp_dir().join(format!("wldrive-keymap-{}", std::process::id()));
    let mut f = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    f.write_all(&out.stdout).map_err(|e| e.to_string())?;
    f.write_all(b"\0").map_err(|e| e.to_string())?;
    let f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&path);
    Ok(f)
}

/// The persistent devices and connection.
struct Drive {
    conn: Connection,
    q: wayland_client::EventQueue<State>,
    s: State,
    k: kb::ZwpVirtualKeyboardV1,
    p: pt::ZwlrVirtualPointerV1,
    mods: u32,
}

impl Drive {
    fn new() -> Result<Self, String> {
        let conn = Connection::connect_to_env().map_err(|e| e.to_string())?;
        let mut q = conn.new_event_queue();
        let qh = q.handle();
        conn.display().get_registry(&qh, ());
        let mut s = State::default();
        q.roundtrip(&mut s).map_err(|e| e.to_string())?;
        let seat = s.seat.clone().ok_or("no wl_seat")?;
        let k = s
            .kbm
            .as_ref()
            .ok_or("no virtual keyboard")?
            .create_virtual_keyboard(&seat, &qh, ());
        let map = keymap()?;
        let len = map.metadata().map_err(|e| e.to_string())?.len() as u32;
        k.keymap(1, map.as_fd(), len);
        let p = s
            .ptm
            .as_ref()
            .ok_or("no virtual pointer")?
            .create_virtual_pointer(Some(&seat), &qh, ());
        q.roundtrip(&mut s).map_err(|e| e.to_string())?;
        Ok(Self {
            conn,
            q,
            s,
            k,
            p,
            mods: 0,
        })
    }

    fn sync(&mut self) -> Result<(), String> {
        self.q
            .roundtrip(&mut self.s)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn tap(&mut self, mods: u32, c: u32) -> Result<(), String> {
        self.k.modifiers(mods | self.mods, 0, 0, 0);
        self.k.key(now(), c, 1);
        self.sync()?;
        self.k.key(now(), c, 0);
        self.k.modifiers(self.mods, 0, 0, 0);
        self.sync()
    }

    fn to(&mut self, x: f64, y: f64) {
        self.p.motion_absolute(now(), x as u32, y as u32, W, H);
        self.p.frame();
    }

    fn btn(&mut self, b: u32, down: bool) {
        let st = if down {
            wl_pointer::ButtonState::Pressed
        } else {
            wl_pointer::ButtonState::Released
        };
        self.p.button(now(), b, st);
        self.p.frame();
    }

    fn run(&mut self, args: &[&str]) -> Result<(), String> {
        let num = |i: usize| -> Result<f64, String> {
            args.get(i)
                .ok_or("missing number")?
                .parse::<f64>()
                .map_err(|e| e.to_string())
        };
        match args.first().copied() {
            Some("shot") => {
                return shot(
                    &self.conn,
                    &mut self.q,
                    &mut self.s,
                    args.get(1).ok_or("shot needs a path")?,
                );
            }
            Some("key") => {
                for a in &args[1..] {
                    let (m, c) = stroke(a)?;
                    self.tap(m, c)?;
                }
            }
            Some("type") => {
                for ch in args[1..].join(" ").chars() {
                    let (c, sh) = code(&ch.to_string()).ok_or(format!("can't type {ch:?}"))?;
                    self.tap(sh as u32, c)?;
                }
            }
            // Held modifiers for pointer commands: `hold ctrl` ... `hold none`.
            Some("hold") => {
                self.mods = match args.get(1).copied() {
                    Some("ctrl") => 4,
                    Some("shift") => 1,
                    _ => 0,
                };
                self.k.modifiers(self.mods, 0, 0, 0);
            }
            Some("move") => self.to(num(1)?, num(2)?),
            Some("click") => {
                let (b, at) = match args.get(1).copied() {
                    Some("right") => (0x111, 2),
                    Some("middle") => (0x112, 2),
                    Some("left") => (0x110, 2),
                    _ => (0x110, 1),
                };
                if args.len() > at {
                    self.to(num(at)?, num(at + 1)?);
                    self.sync()?;
                }
                self.btn(b, true);
                self.sync()?;
                self.btn(b, false);
            }
            Some(cmd @ ("press" | "release")) => {
                if args.len() > 2 {
                    self.to(num(1)?, num(2)?);
                    self.sync()?;
                }
                self.btn(0x110, cmd == "press");
            }
            Some("drag") => {
                let (x1, y1, x2, y2) = (num(1)?, num(2)?, num(3)?, num(4)?);
                self.to(x1, y1);
                self.sync()?;
                self.btn(0x110, true);
                self.sync()?;
                for i in 1..=10 {
                    let t = i as f64 / 10.;
                    self.to(x1 + (x2 - x1) * t, y1 + (y2 - y1) * t);
                    self.sync()?;
                }
                self.btn(0x110, false);
            }
            Some("scroll") => {
                let dy = num(1)?;
                for _ in 0..dy.abs().round() as i32 {
                    let v = dy.signum();
                    self.p.axis_source(wl_pointer::AxisSource::Wheel);
                    self.p.axis_discrete(
                        now(),
                        wl_pointer::Axis::VerticalScroll,
                        15. * v,
                        v as i32,
                    );
                    self.p.frame();
                    self.sync()?;
                }
            }
            _ => {
                return Err(
                    "commands: key|type|hold|move|click|press|release|drag|scroll|shot".into(),
                );
            }
        }
        self.sync()
    }
}

fn main() {
    let mut d = match Drive::new() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("wldrive: {e}");
            std::process::exit(1);
        }
    };
    println!("ready");
    for line in std::io::stdin().lines() {
        let Ok(line) = line else { break };
        let args: Vec<&str> = line.split_whitespace().collect();
        if args.is_empty() {
            continue;
        }
        match d.run(&args) {
            Ok(()) => println!("ok"),
            Err(e) => println!("err: {e}"),
        }
    }
}
