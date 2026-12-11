//! Action names and their default keystrokes (GPUI keystroke syntax: `ctrl-left`, `shift-g`,
//! the sequence `g g`), overridable per action from `[keys]` in rapidimg.toml. Frontends map
//! each name to their own action type; the order here is the settings page's order.

use crate::config::Config;

/// Every action with its default keystrokes, in display order.
pub const DEFAULT_KEYS: &[(&str, &[&str])] = &[
    ("next", &["right", "l", "space", "pagedown"]),
    ("prev", &["left", "h", "backspace", "pageup"]),
    ("first", &["home", "g g"]),
    ("last", &["end", "shift-g"]),
    ("next_folder", &["]", "shift-right"]),
    ("prev_folder", &["[", "shift-left"]),
    ("zoom_in", &["+", "shift-+", "=", "shift-="]),
    ("zoom_out", &["-", "_", "shift-_", "shift--"]),
    ("fit", &["f"]),
    ("actual", &["1", "0"]),
    ("pan_left", &["a", "ctrl-left"]),
    ("pan_right", &["d", "ctrl-right"]),
    ("pan_up", &["w", "ctrl-up"]),
    ("pan_down", &["s", "ctrl-down"]),
    ("rotate_cw", &["r"]),
    ("rotate_ccw", &["shift-r"]),
    ("flip_h", &["x"]),
    ("flip_v", &["y"]),
    ("toggle_raw", &["shift-e"]),
    ("toggle_gallery", &["g", "tab"]),
    ("toggle_info", &["i"]),
    ("toggle_pill", &["b"]),
    ("fullscreen", &["f11"]),
    ("trash", &["delete"]),
    ("undo", &["ctrl-z", "u"]),
    ("quit", &["q"]),
    ("escape", &["escape"]),
    ("palette", &["ctrl-p"]),
    ("move_up", &["up", "k"]),
    ("move_down", &["down", "j"]),
    ("confirm", &["enter"]),
    ("settings", &["ctrl-,"]),
    ("focus_tree", &["f6", "shift-tab"]),
    ("focus_controls", &["f10"]),
];

/// The keystrokes `name` is bound to under `cfg`.
pub fn keys_for<'a>(cfg: &'a Config, name: &str) -> Vec<&'a str> {
    match cfg.keys.get(name) {
        Some(custom) => custom.iter().map(String::as_str).collect(),
        None => DEFAULT_KEYS
            .iter()
            .find(|d| d.0 == name)
            .map_or_else(Vec::new, |d| d.1.to_vec()),
    }
}

/// Whether a released key is the last key of one of these bindings (`ctrl-i`, `g g`, `i`).
pub fn is_bound(bindings: &[&str], key: &str) -> bool {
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

/// `toggle_info` -> `Toggle info`
pub fn action_label(name: &str) -> String {
    let s = name.replace('_', " ");
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_bindings() {
        assert!(is_bound(&["i"], "i"));
        assert!(is_bound(&["ctrl-i", "shift--"], "-"));
        assert!(!is_bound(&["g g"], "i"));
        assert_eq!(action_label("toggle_info"), "Toggle info");
        let mut cfg = Config::default();
        assert_eq!(keys_for(&cfg, "first"), ["home", "g g"]);
        cfg.keys.insert("first".into(), vec!["x".into()]);
        assert_eq!(keys_for(&cfg, "first"), ["x"]);
        assert!(keys_for(&cfg, "nope").is_empty());
    }
}
