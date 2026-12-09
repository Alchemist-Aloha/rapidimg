//! Default keybindings, overridable per action from `[keys]` in rapidimg.toml. [`bind`] can run
//! again after a config reload or a rebind on the settings page.

use crate::config::Config;
use gpui_kit::{Action, App, KeyBinding, actions};
use std::rc::Rc;

actions!(
    rapidimg,
    [
        Next,
        Prev,
        First,
        Last,
        NextFolder,
        PrevFolder,
        ZoomIn,
        ZoomOut,
        Fit,
        Actual,
        PanLeft,
        PanRight,
        PanUp,
        PanDown,
        RotateCw,
        RotateCcw,
        FlipH,
        FlipV,
        ToggleRaw,
        ToggleGallery,
        ToggleInfo,
        TogglePill,
        Fullscreen,
        Trash,
        Undo,
        Quit,
        Escape,
        OpenPalette,
        MoveUp,
        MoveDown,
        Confirm,
        PaletteBackspace,
        OpenSettings,
        FocusTree
    ]
);

pub const CONTEXT: &str = "RapidImg";
pub const PALETTE_CONTEXT: &str = "RapidImgPalette";
pub const SETTINGS_CONTEXT: &str = "RapidImgSettings";
/// Bound to nothing, so the next key reaches the settings page's key-down listener.
pub const CAPTURE_CONTEXT: &str = "RapidImgCapture";

fn defaults() -> Vec<(&'static str, Box<dyn Action>, &'static [&'static str])> {
    vec![
        ("next", Box::new(Next), &["right", "l", "space", "pagedown"]),
        (
            "prev",
            Box::new(Prev),
            &["left", "h", "backspace", "pageup"],
        ),
        ("first", Box::new(First), &["home", "g g"]),
        ("last", Box::new(Last), &["end", "shift-g"]),
        ("next_folder", Box::new(NextFolder), &["]", "shift-right"]),
        ("prev_folder", Box::new(PrevFolder), &["[", "shift-left"]),
        (
            "zoom_in",
            Box::new(ZoomIn),
            &["+", "shift-+", "=", "shift-="],
        ),
        (
            "zoom_out",
            Box::new(ZoomOut),
            &["-", "_", "shift-_", "shift--"],
        ),
        ("fit", Box::new(Fit), &["f"]),
        ("actual", Box::new(Actual), &["1", "0"]),
        ("pan_left", Box::new(PanLeft), &["a", "ctrl-left"]),
        ("pan_right", Box::new(PanRight), &["d", "ctrl-right"]),
        ("pan_up", Box::new(PanUp), &["w", "ctrl-up"]),
        ("pan_down", Box::new(PanDown), &["s", "ctrl-down"]),
        ("rotate_cw", Box::new(RotateCw), &["r"]),
        ("rotate_ccw", Box::new(RotateCcw), &["shift-r"]),
        ("flip_h", Box::new(FlipH), &["x"]),
        ("flip_v", Box::new(FlipV), &["y"]),
        ("toggle_raw", Box::new(ToggleRaw), &["shift-e"]),
        ("toggle_gallery", Box::new(ToggleGallery), &["g", "tab"]),
        ("toggle_info", Box::new(ToggleInfo), &["i"]),
        ("toggle_pill", Box::new(TogglePill), &["b"]),
        ("fullscreen", Box::new(Fullscreen), &["f11"]),
        ("trash", Box::new(Trash), &["delete"]),
        ("undo", Box::new(Undo), &["ctrl-z", "u"]),
        ("quit", Box::new(Quit), &["q"]),
        ("escape", Box::new(Escape), &["escape"]),
        ("palette", Box::new(OpenPalette), &["ctrl-p"]),
        ("move_up", Box::new(MoveUp), &["up", "k"]),
        ("move_down", Box::new(MoveDown), &["down", "j"]),
        ("confirm", Box::new(Confirm), &["enter"]),
        ("settings", Box::new(OpenSettings), &["ctrl-,"]),
        ("focus_tree", Box::new(FocusTree), &["f6", "shift-tab"]),
    ]
}

/// Action names and their default keystrokes, in display order (for the settings page).
pub fn default_keys() -> Vec<(&'static str, &'static [&'static str])> {
    defaults().into_iter().map(|(n, _, k)| (n, k)).collect()
}

/// The keystrokes `name` is bound to under `cfg`.
pub fn keys_for<'a>(cfg: &'a Config, name: &str) -> Vec<&'a str> {
    match cfg.keys.get(name) {
        Some(custom) => custom.iter().map(String::as_str).collect(),
        None => default_keys()
            .into_iter()
            .find(|d| d.0 == name)
            .map_or_else(Vec::new, |d| d.1.to_vec()),
    }
}

/// Replace all keybindings with the defaults plus `cfg.keys` overrides.
pub fn bind(cfg: &Config, cx: &mut App) {
    // Also drops gpui-kit's component bindings; the settings dropdown menus get theirs back below.
    cx.clear_key_bindings();
    let ctx = |s: &str| {
        gpui_kit::KeyBindingContextPredicate::parse(s)
            .inspect_err(|e| log::error!("invalid key context {s:?}: {e}"))
            .ok()
            .map(Rc::new)
    };
    let mut bindings = Vec::new();
    let mut push = |ks: &str, action: Box<dyn Action>, c: &str, cx: &App| match KeyBinding::load(
        ks,
        action,
        ctx(c),
        false,
        None,
        cx,
    ) {
        Ok(b) => bindings.push(b),
        Err(e) => log::error!("invalid keystroke {ks:?}: {e}"),
    };
    for (name, action, keys) in defaults() {
        match cfg.keys.get(name) {
            Some(custom) => custom
                .iter()
                .for_each(|k| push(k, action.boxed_clone(), CONTEXT, cx)),
            None => keys
                .iter()
                .for_each(|k| push(k, action.boxed_clone(), CONTEXT, cx)),
        }
    }
    // While the jump palette is open, only these keys are commands; everything else is typed.
    for (k, a) in [
        ("escape", Box::new(Escape) as Box<dyn Action>),
        ("enter", Box::new(Confirm)),
        ("up", Box::new(MoveUp)),
        ("down", Box::new(MoveDown)),
        ("backspace", Box::new(PaletteBackspace)),
        ("ctrl-p", Box::new(Escape)),
    ] {
        push(k, a, PALETTE_CONTEXT, cx);
    }
    // Tab and rail arrows are handled by the dialog; menu-local bindings take precedence.
    for k in ["escape", "ctrl-,"] {
        push(k, Box::new(Escape), SETTINGS_CONTEXT, cx);
    }
    // Restore the kit bindings removed by clear_key_bindings. Popover handles the
    // focused trigger; the deeper PopupMenu context handles the open menu.
    {
        use gpui_kit::base::actions as kit;
        for k in ["enter", "space"] {
            push(
                k,
                Box::new(kit::Confirm { secondary: false }),
                "Popover",
                cx,
            );
        }
        for (k, a) in [
            ("escape", Box::new(kit::Cancel) as Box<dyn Action>),
            ("tab", Box::new(kit::Cancel)),
            ("shift-tab", Box::new(kit::Cancel)),
            ("enter", Box::new(kit::Confirm { secondary: false })),
            ("up", Box::new(kit::SelectUp)),
            ("down", Box::new(kit::SelectDown)),
        ] {
            push(k, a, "PopupMenu", cx);
        }
    }
    cx.bind_keys(bindings);
}
