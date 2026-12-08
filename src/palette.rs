//! Noctalia palette discovery and Material 3 role mapping.

use crate::config::{self, ThemeMode};
use gpui_kit::Hsla;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub surface: Hsla,
    pub surface_container: Hsla,
    pub outline_variant: Hsla,
    pub shadow: Hsla,
    pub on_surface: Hsla,
    pub on_surface_variant: Hsla,
    pub primary: Hsla,
    pub on_primary: Hsla,
    pub hover: Hsla,
    pub on_hover: Hsla,
    pub error: Hsla,
}

impl gpui_kit::Global for Palette {}

fn hex(s: &str) -> Option<Hsla> {
    let s = s.trim().trim_start_matches('#');
    let v = u32::from_str_radix(s, 16).ok()?;
    let rgba = match s.len() {
        6 => (v << 8) | 0xff,
        8 => v,
        _ => return None,
    };
    Some(gpui_kit::rgba(rgba).into())
}

impl Palette {
    pub fn fallback(dark: bool) -> Self {
        let h = |c: u32| Hsla::from(gpui_kit::rgb(c));
        if dark {
            Palette {
                surface: h(0x121318),
                surface_container: h(0x1e1f25),
                outline_variant: h(0x44464f),
                shadow: h(0x000000),
                on_surface: h(0xe3e2e9),
                on_surface_variant: h(0xc5c6d0),
                primary: h(0xb0c6ff),
                on_primary: h(0x152e60),
                hover: h(0x33353b),
                on_hover: h(0xe3e2e9),
                error: h(0xffb4ab),
            }
        } else {
            Palette {
                surface: h(0xfaf8ff),
                surface_container: h(0xeeedf4),
                outline_variant: h(0xc5c6d0),
                shadow: h(0x000000),
                on_surface: h(0x1a1b21),
                on_surface_variant: h(0x44464f),
                primary: h(0x475d92),
                on_primary: h(0xffffff),
                hover: h(0xe2e2e9),
                on_hover: h(0x1a1b21),
                error: h(0xba1a1a),
            }
        }
    }

    /// Build from a role lookup; missing roles keep the fallback value.
    fn from_lookup(dark: bool, get: impl Fn(&str) -> Option<Hsla>) -> Option<Self> {
        let mut p = Self::fallback(dark);
        let mut found = 0;
        for (role, slot) in [
            ("surface", &mut p.surface),
            ("surface_container", &mut p.surface_container),
            ("outline_variant", &mut p.outline_variant),
            ("shadow", &mut p.shadow),
            ("on_surface", &mut p.on_surface),
            ("on_surface_variant", &mut p.on_surface_variant),
            ("primary", &mut p.primary),
            ("on_primary", &mut p.on_primary),
            ("hover", &mut p.hover),
            ("on_hover", &mut p.on_hover),
            ("error", &mut p.error),
        ] {
            // snake_case first, then legacy `mOnSurface` style.
            if let Some(c) = get(role).or_else(|| get(&camel(role))) {
                *slot = c;
                found += 1;
            }
        }
        (found >= 3).then_some(p)
    }
}

/// `on_surface_variant` -> `mOnSurfaceVariant`
fn camel(role: &str) -> String {
    let mut s = String::from("m");
    for part in role.split('_') {
        let mut c = part.chars();
        if let Some(f) = c.next() {
            s.extend(f.to_uppercase());
            s.push_str(c.as_str());
        }
    }
    s
}

pub fn noctalia_dir(cfg: &config::Theme) -> PathBuf {
    if !cfg.noctalia_config_dir.is_empty() {
        return PathBuf::from(&cfg.noctalia_config_dir);
    }
    if let Some(d) = std::env::var_os("NOCTALIA_CONFIG_HOME").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    dirs::config_dir().unwrap_or_default().join("noctalia")
}

/// Files whose changes should repaint the theme.
pub fn watch_paths(cfg: &config::Theme) -> Vec<PathBuf> {
    vec![
        noctalia_dir(cfg),
        config::config_dir(),
        dirs::config_dir().unwrap_or_default().join("luciole"),
    ]
}

fn parse_json(text: &str, dark: bool) -> Option<Palette> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    // v5 palettes nest a `dark`/`light` object; some put roles under `colors`.
    let mode = if dark { "dark" } else { "light" };
    let obj = v
        .get(mode)
        .or_else(|| v.get("colors").and_then(|c| c.get(mode)))
        .or_else(|| v.get("colors"))
        .unwrap_or(&v);
    Palette::from_lookup(dark, |k| obj.get(k).and_then(|x| x.as_str()).and_then(hex))
}

fn parse_toml(text: &str, dark: bool) -> Option<Palette> {
    let v: toml::Table = toml::from_str(text).ok()?;
    let obj = v.get("colors").and_then(|c| c.as_table()).unwrap_or(&v);
    Palette::from_lookup(dark, |k| obj.get(k).and_then(|x| x.as_str()).and_then(hex))
}

/// Name of the palette Noctalia's config selects, if any.
fn active_palette_name(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("config.toml")).ok()?;
    let t: toml::Table = toml::from_str(&text).ok()?;
    let theme = t.get("theme")?.as_table()?;
    ["palette", "builtin", "scheme", "name", "predefined_scheme"]
        .iter()
        .find_map(|k| theme.get(*k).and_then(|v| v.as_str()).map(str::to_string))
}

pub fn noctalia_dark_hint(cfg: &config::Theme) -> Option<bool> {
    let text = std::fs::read_to_string(noctalia_dir(cfg).join("config.toml")).ok()?;
    let t: toml::Table = toml::from_str(&text).ok()?;
    match t.get("theme")?.get("mode")?.as_str()? {
        "dark" => Some(true),
        "light" => Some(false),
        _ => None,
    }
}

/// Resolve the palette: Noctalia `palettes/<Name>.json` (v5), legacy `colorschemes/`, then a
/// Noctalia template output (`~/.config/rapidimg/colors.toml`, or Luciole's), then built-ins.
pub fn load(cfg: &config::Theme, dark: bool) -> Palette {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg.source == "noctalia" {
        let dir = noctalia_dir(cfg);
        if let Some(name) = active_palette_name(&dir) {
            candidates.push(dir.join("palettes").join(format!("{name}.json")));
            candidates.push(
                dir.join("colorschemes")
                    .join(&name)
                    .join(format!("{name}.json")),
            );
            candidates.push(dir.join("colorschemes").join(format!("{name}.json")));
        }
        candidates.push(dir.join("colors.json"));
    }
    candidates.push(config::config_dir().join("colors.toml"));
    if cfg.source == "noctalia" {
        candidates.push(
            dirs::config_dir()
                .unwrap_or_default()
                .join("luciole/colors.toml"),
        );
    }
    for p in candidates {
        let Ok(text) = std::fs::read_to_string(&p) else {
            continue;
        };
        let parsed = if p.extension().is_some_and(|e| e == "json") {
            parse_json(&text, dark)
        } else {
            parse_toml(&text, dark)
        };
        match parsed {
            Some(pal) => {
                log::debug!(
                    "palette from {} ({})",
                    p.display(),
                    if dark { "dark" } else { "light" }
                );
                return pal;
            }
            None => log::warn!("{} has no usable Material 3 roles; skipping", p.display()),
        }
    }
    log::debug!(
        "no Noctalia palette found; using built-in {}",
        if dark { "dark" } else { "light" }
    );
    Palette::fallback(dark)
}

pub fn resolve_dark(cfg: &config::Theme, system_dark: bool) -> bool {
    match cfg.mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::Auto => noctalia_dark_hint(cfg).unwrap_or(system_dark),
    }
}

/// Push the palette into gpui-kit's theme so kit components match.
pub fn apply(p: &Palette, dark: bool, cx: &mut gpui_kit::App) {
    use gpui_kit::component::theme::{Theme, ThemeMode as KitMode};
    Theme::change(if dark { KitMode::Dark } else { KitMode::Light }, None, cx);
    let t = Theme::global_mut(cx);
    t.colors.background = p.surface;
    t.colors.foreground = p.on_surface;
    t.colors.muted_foreground = p.on_surface_variant;
    t.colors.border = p.outline_variant;
    t.colors.popover = p.surface_container;
    t.colors.popover_foreground = p.on_surface;
    t.colors.primary = p.primary;
    t.colors.primary_foreground = p.on_primary;
    t.colors.ring = p.primary;
    t.colors.progress_bar = p.primary;
    t.colors.list_hover = p.hover;
    t.colors.danger = p.error;
    cx.set_global(*p);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v5_and_v4_and_template() {
        let v5 = r##"{"dark":{"primary":"#ff0000","surface":"#000000","on_surface":"#ffffff"},"light":{"primary":"#00ff00","surface":"#ffffff","on_surface":"#000000"}}"##;
        let p = parse_json(v5, true).unwrap();
        assert_eq!(p.primary, hex("#ff0000").unwrap());
        let p = parse_json(v5, false).unwrap();
        assert_eq!(p.primary, hex("#00ff00").unwrap());

        let v4 = r##"{"dark":{"mPrimary":"#123456","mSurface":"#000000","mOnSurface":"#ffffff","mOnSurfaceVariant":"#888888"}}"##;
        let p = parse_json(v4, true).unwrap();
        assert_eq!(p.on_surface_variant, hex("#888888").unwrap());

        let tpl =
            "[colors]\nprimary = \"#ebbcba\"\nsurface = \"#191724\"\non_surface = \"#e0def4\"\n";
        assert_eq!(
            parse_toml(tpl, true).unwrap().surface,
            hex("#191724").unwrap()
        );
        assert_eq!(camel("on_surface_variant"), "mOnSurfaceVariant");
    }
}
