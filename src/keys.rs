//! Keybindings for egui with GPUI's semantics: the shared defaults of
//! [`rapidimg_core::keymap`] plus `[keys]` overrides, written in GPUI keystroke syntax
//! (`ctrl-shift-x`, `g g`). Modifiers must match exactly. A key that is also a complete
//! binding (like `g`) waits only for a quick second press; other sequence prefixes can wait
//! longer.

use eframe::egui::{Key, Modifiers};
use rapidimg_core::config::Config;
use rapidimg_core::keymap::{DEFAULT_KEYS, keys_for};
use std::time::{Duration, Instant};

const SEQUENCE_TIMEOUT: Duration = Duration::from_secs(1);
const AMBIGUOUS_TIMEOUT: Duration = Duration::from_millis(350);

/// One key press in GPUI terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keystroke {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
    /// GPUI key name: `a`, `5`, `+`, `space`, `pagedown`, `f11`, …
    pub key: String,
}

impl Keystroke {
    /// Parse one keystroke (`ctrl-shift-a`, `shift--`, `+`).
    pub fn parse(s: &str) -> Option<Self> {
        let mut k = Keystroke {
            ctrl: false,
            alt: false,
            shift: false,
            platform: false,
            key: String::new(),
        };
        let mut rest = s;
        while let Some((m, tail)) = rest.split_once('-') {
            // `-` itself, or `shift--`: the key is a dash.
            if tail.is_empty() {
                break;
            }
            match m {
                "ctrl" | "control" => k.ctrl = true,
                "alt" | "option" => k.alt = true,
                "shift" => k.shift = true,
                "super" | "cmd" | "win" | "platform" => k.platform = true,
                "fn" => {}
                _ => break,
            }
            rest = tail;
        }
        (!rest.is_empty()).then(|| {
            k.key = rest.to_ascii_lowercase();
            k
        })
    }

    /// The keystroke of an egui key event.
    pub fn from_event(key: Key, m: Modifiers) -> Option<Self> {
        Some(Keystroke {
            ctrl: m.ctrl,
            alt: m.alt,
            shift: m.shift,
            platform: m.mac_cmd,
            key: key_name(key)?.to_string(),
        })
    }

    /// GPUI's `Keystroke::unparse` on Linux.
    pub fn unparse(&self) -> String {
        let mut s = String::new();
        for (on, m) in [
            (self.ctrl, "ctrl-"),
            (self.alt, "alt-"),
            (self.platform, "super-"),
            (self.shift, "shift-"),
        ] {
            if on {
                s.push_str(m);
            }
        }
        s.push_str(&self.key);
        s
    }
}

/// GPUI's name for an egui key; `None` for keys GPUI bindings can't name (modifiers, media).
pub fn key_name(key: Key) -> Option<&'static str> {
    use Key::*;
    Some(match key {
        ArrowDown => "down",
        ArrowLeft => "left",
        ArrowRight => "right",
        ArrowUp => "up",
        Escape => "escape",
        Tab => "tab",
        Backspace => "backspace",
        Enter => "enter",
        Space => "space",
        Insert => "insert",
        Delete => "delete",
        Home => "home",
        End => "end",
        PageUp => "pageup",
        PageDown => "pagedown",
        F1 => "f1",
        F2 => "f2",
        F3 => "f3",
        F4 => "f4",
        F5 => "f5",
        F6 => "f6",
        F7 => "f7",
        F8 => "f8",
        F9 => "f9",
        F10 => "f10",
        F11 => "f11",
        F12 => "f12",
        ShiftLeft | ShiftRight | ControlLeft | ControlRight | AltLeft | AltRight | SuperLeft
        | SuperRight => return None,
        k => {
            let s = k.symbol_or_name();
            // Letters, digits and punctuation are single characters in both schemes.
            if s.chars().count() != 1 {
                return None;
            }
            return Some(match s {
                "A" => "a",
                "B" => "b",
                "C" => "c",
                "D" => "d",
                "E" => "e",
                "F" => "f",
                "G" => "g",
                "H" => "h",
                "I" => "i",
                "J" => "j",
                "K" => "k",
                "L" => "l",
                "M" => "m",
                "N" => "n",
                "O" => "o",
                "P" => "p",
                "Q" => "q",
                "R" => "r",
                "S" => "s",
                "T" => "t",
                "U" => "u",
                "V" => "v",
                "W" => "w",
                "X" => "x",
                "Y" => "y",
                "Z" => "z",
                other => other,
            });
        }
    })
}

/// Which bindings apply: GPUI's key contexts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    /// The viewer: every action.
    Main,
    /// Jump palette open: only its commands; other keys are typed.
    Palette,
    /// Settings open: Escape / `ctrl-,` close it.
    Settings,
    /// Settings waiting for a key to bind: nothing is bound.
    Capture,
}

/// The bindings for each context, rebuilt when `[keys]` changes.
pub struct Keymap {
    main: Vec<(Vec<Keystroke>, &'static str)>,
    palette: Vec<(Vec<Keystroke>, &'static str)>,
    settings: Vec<(Vec<Keystroke>, &'static str)>,
}

fn sequence(s: &str) -> Option<Vec<Keystroke>> {
    let v: Option<Vec<_>> = s.split_whitespace().map(Keystroke::parse).collect();
    v.filter(|v| !v.is_empty())
}

impl Keymap {
    /// Defaults plus `cfg.keys` overrides. Invalid keystrokes are logged and skipped.
    pub fn new(cfg: &Config) -> Self {
        let mut main = Vec::new();
        for &(name, _) in DEFAULT_KEYS {
            for k in keys_for(cfg, name) {
                match sequence(k) {
                    Some(seq) => main.push((seq, name)),
                    None => log::error!("invalid keystroke {k:?} for {name}"),
                }
            }
        }
        let fixed = |list: &[(&str, &'static str)]| {
            list.iter()
                .filter_map(|(k, a)| Some((sequence(k)?, *a)))
                .collect()
        };
        Self {
            main,
            // While the jump palette is open, only these keys are commands.
            palette: fixed(&[("escape", "escape"), ("ctrl-p", "escape")]),
            settings: fixed(&[("escape", "escape"), ("ctrl-,", "escape")]),
        }
    }

    fn bindings(&self, cx: Context) -> &[(Vec<Keystroke>, &'static str)] {
        match cx {
            Context::Main => &self.main,
            Context::Palette => &self.palette,
            Context::Settings => &self.settings,
            Context::Capture => &[],
        }
    }
}

/// Multi-keystroke matching state.
#[derive(Default)]
pub struct Matcher {
    pending: Vec<Keystroke>,
    deadline: Option<Instant>,
}

/// What a key press resolved to.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Run these actions in order (a flushed pending key may add one before the new one).
    Actions(Vec<&'static str>),
    /// Part of a longer binding, or an auto-repeat suppressed while matching a sequence.
    Pending,
    /// Not bound: let the key through.
    Unbound,
}

impl Matcher {
    /// When the pending keystrokes give up waiting, if any are pending.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// The timeout passed: run what the pending keys alone are bound to.
    pub fn expire(&mut self, map: &Keymap, cx: Context, now: Instant) -> Vec<&'static str> {
        if self.deadline.is_none_or(|d| now < d) {
            return Vec::new();
        }
        self.flush(map, cx)
    }

    fn flush(&mut self, map: &Keymap, cx: Context) -> Vec<&'static str> {
        self.deadline = None;
        let pending = std::mem::take(&mut self.pending);
        map.bindings(cx)
            .iter()
            .find(|(seq, _)| *seq == pending)
            .map(|(_, a)| *a)
            .into_iter()
            .collect()
    }

    /// Feed a key press. Only distinct presses advance a sequence.
    pub fn press(
        &mut self,
        map: &Keymap,
        cx: Context,
        ks: Keystroke,
        now: Instant,
        repeat: bool,
    ) -> Outcome {
        let mut actions = self.expire(map, cx, now);
        let bindings = map.bindings(cx);
        if repeat
            && (!self.pending.is_empty()
                || bindings.iter().any(|(seq, action)| {
                    seq[0] == ks
                        && (seq.len() > 1 || matches!(*action, "toggle_gallery" | "focus_controls"))
                }))
        {
            return if actions.is_empty() {
                Outcome::Pending
            } else {
                Outcome::Actions(actions)
            };
        }
        let matching = |typed: &[Keystroke]| {
            let mut exact = None;
            let mut longer = false;
            for (seq, action) in bindings {
                if seq.starts_with(typed) {
                    if seq.len() == typed.len() {
                        exact.get_or_insert(*action);
                    } else {
                        longer = true;
                    }
                }
            }
            (exact, longer)
        };
        self.pending.push(ks);
        let (mut exact, mut longer) = matching(&self.pending);
        if self.pending.len() > 1 && exact.is_none() && !longer {
            let key = self.pending.pop();
            actions.extend(self.flush(map, cx));
            self.pending.extend(key);
            (exact, longer) = matching(&self.pending);
        }
        if longer {
            let timeout = if exact.is_some() {
                AMBIGUOUS_TIMEOUT
            } else {
                SEQUENCE_TIMEOUT
            };
            self.deadline = Some(now + timeout);
        } else {
            self.reset();
            actions.extend(exact);
        }
        if !actions.is_empty() {
            Outcome::Actions(actions)
        } else if longer {
            Outcome::Pending
        } else {
            Outcome::Unbound
        }
    }

    /// Drop pending keys (context changed).
    pub fn reset(&mut self) {
        self.pending.clear();
        self.deadline = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &str) -> Keystroke {
        Keystroke::parse(s).unwrap()
    }

    #[test]
    fn parse_and_unparse() {
        let k = ks("shift--");
        assert!(k.shift && k.key == "-");
        assert_eq!(ks("-").key, "-");
        assert_eq!(ks("ctrl-,").unparse(), "ctrl-,");
        assert_eq!(ks("shift-ctrl-a").unparse(), "ctrl-shift-a");
        assert_eq!(ks("f11").key, "f11");
        assert_eq!(key_name(Key::G), Some("g"));
        assert_eq!(key_name(Key::Plus), Some("+"));
        assert_eq!(key_name(Key::ArrowLeft), Some("left"));
        assert_eq!(key_name(Key::ShiftLeft), None);
    }

    #[test]
    fn sequences_wait_then_fall_back() {
        let map = Keymap::new(&Config::default());
        let mut m = Matcher::default();
        let t = Instant::now();
        let press = |m: &mut Matcher, key| m.press(&map, Context::Main, ks(key), t, false);
        assert_eq!(press(&mut m, "g"), Outcome::Pending);
        assert_eq!(press(&mut m, "g"), Outcome::Actions(vec!["first"]));
        assert_eq!(press(&mut m, "g"), Outcome::Pending);
        assert!(m.expire(&map, Context::Main, t).is_empty());
        assert_eq!(
            m.expire(&map, Context::Main, t + AMBIGUOUS_TIMEOUT),
            ["toggle_gallery"]
        );
        // Another key after `g`: `g` fires, then the new key.
        press(&mut m, "g");
        assert_eq!(
            press(&mut m, "right"),
            Outcome::Actions(vec!["toggle_gallery", "next"])
        );
        // Exact modifiers: shift-g is `last`, ctrl-g is unbound.
        assert_eq!(press(&mut m, "shift-g"), Outcome::Actions(vec!["last"]));
        assert_eq!(press(&mut m, "ctrl-g"), Outcome::Unbound);
        // The palette context only has its own commands.
        assert_eq!(
            m.press(&map, Context::Palette, ks("g"), t, false),
            Outcome::Unbound
        );
        assert_eq!(
            m.press(&map, Context::Palette, ks("ctrl-p"), t, false),
            Outcome::Actions(vec!["escape"])
        );
        assert_eq!(
            m.press(&map, Context::Capture, ks("ctrl-p"), t, false),
            Outcome::Unbound
        );
    }

    #[test]
    fn gallery_toggle_ignores_key_repeat_and_late_second_taps() {
        let map = Keymap::new(&Config::default());
        let mut m = Matcher::default();
        let t = Instant::now();
        let cx = Context::Main;
        assert_eq!(m.press(&map, cx, ks("g"), t, false), Outcome::Pending);
        assert_eq!(m.press(&map, cx, ks("g"), t, true), Outcome::Pending);
        let late = t + AMBIGUOUS_TIMEOUT;
        assert_eq!(
            m.press(&map, cx, ks("g"), late, false),
            Outcome::Actions(vec!["toggle_gallery"])
        );
        assert_eq!(
            m.expire(&map, cx, late + AMBIGUOUS_TIMEOUT),
            ["toggle_gallery"]
        );
        assert_eq!(m.press(&map, cx, ks("g"), late, true), Outcome::Pending);
        assert_eq!(m.deadline(), None);
        assert_eq!(m.press(&map, cx, ks("tab"), late, true), Outcome::Pending);
        assert_eq!(
            m.press(&map, cx, ks("right"), late, true),
            Outcome::Actions(vec!["next"])
        );
    }
}
