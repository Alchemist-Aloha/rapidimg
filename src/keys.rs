//! GPUI keybindings: the shared defaults of [`rapidimg_core::keymap`] plus `[keys]` overrides
//! from rapidimg.toml. [`bind`] can run again after a config reload or a rebind on the
//! settings page.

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

/// The GPUI action for a [`rapidimg_core::keymap::DEFAULT_KEYS`] name.
fn action(name: &str) -> Option<Box<dyn Action>> {
    Some(match name {
        "next" => Box::new(Next),
        "prev" => Box::new(Prev),
        "first" => Box::new(First),
        "last" => Box::new(Last),
        "next_folder" => Box::new(NextFolder),
        "prev_folder" => Box::new(PrevFolder),
        "zoom_in" => Box::new(ZoomIn),
        "zoom_out" => Box::new(ZoomOut),
        "fit" => Box::new(Fit),
        "actual" => Box::new(Actual),
        "pan_left" => Box::new(PanLeft),
        "pan_right" => Box::new(PanRight),
        "pan_up" => Box::new(PanUp),
        "pan_down" => Box::new(PanDown),
        "rotate_cw" => Box::new(RotateCw),
        "rotate_ccw" => Box::new(RotateCcw),
        "flip_h" => Box::new(FlipH),
        "flip_v" => Box::new(FlipV),
        "toggle_raw" => Box::new(ToggleRaw),
        "toggle_gallery" => Box::new(ToggleGallery),
        "toggle_info" => Box::new(ToggleInfo),
        "toggle_pill" => Box::new(TogglePill),
        "fullscreen" => Box::new(Fullscreen),
        "trash" => Box::new(Trash),
        "undo" => Box::new(Undo),
        "quit" => Box::new(Quit),
        "escape" => Box::new(Escape),
        "palette" => Box::new(OpenPalette),
        "move_up" => Box::new(MoveUp),
        "move_down" => Box::new(MoveDown),
        "confirm" => Box::new(Confirm),
        "settings" => Box::new(OpenSettings),
        "focus_tree" => Box::new(FocusTree),
        _ => return None,
    })
}

pub use rapidimg_core::keymap::keys_for;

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
    for &(name, _) in rapidimg_core::keymap::DEFAULT_KEYS {
        let Some(action) = action(name) else {
            continue;
        };
        for k in keys_for(cfg, name) {
            push(k, action.boxed_clone(), CONTEXT, cx);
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
