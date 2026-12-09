//! UI font: the family and size rapidimg draws its own text with, taken from Noctalia, KDE,
//! GNOME or `theme.font` / `theme.font_size`.

use crate::config;
use gpui_kit::{Pixels, SharedString, px};
use std::path::{Path, PathBuf};

/// GPUI's default rem size; every `text_*` size is a multiple of it.
const DEFAULT_REM: f32 = 16.;

/// The resolved UI font. `None` keeps GPUI's defaults (`.SystemUIFont`, 16 px rem).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiFont {
    pub family: Option<SharedString>,
    pub rem: Option<Pixels>,
}

impl gpui_kit::Global for UiFont {}

/// Rem size that draws body text (`text_sm`, 0.875 rem) at `pt` points (96 dpi).
fn rem_for_pt(pt: f32) -> Pixels {
    px(pt * 4. / 3. / 0.875)
}

/// Resolve `theme.font` / `theme.font_size`. `gnome` is the portal's
/// `org.gnome.desktop.interface font-name`, read asynchronously (`None` until it arrives).
pub fn resolve(cfg: &config::Theme, gnome: Option<&str>) -> UiFont {
    let (family, rem) = match cfg.font.as_str() {
        "noctalia" => noctalia(&noctalia_files(cfg)),
        "kde" => std::fs::read_to_string(kdeglobals())
            .ok()
            .map_or((None, None), |t| parse_kde(&t)),
        "gnome" => gnome.map_or((None, None), parse_pango),
        "" | "system" => (None, None),
        name => (Some(name.to_string()), None),
    };
    let rem = if cfg.font_size > 0. {
        Some(rem_for_pt(cfg.font_size))
    } else {
        rem
    };
    UiFont {
        family: family.map(SharedString::from),
        rem,
    }
}

fn kdeglobals() -> PathBuf {
    dirs::config_dir().unwrap_or_default().join("kdeglobals")
}

/// Noctalia's state directory, where its settings UI saves `settings.toml`.
pub fn noctalia_state_dir() -> PathBuf {
    std::env::var_os("NOCTALIA_STATE_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::state_dir().unwrap_or_default().join("noctalia"))
}

/// Noctalia's config stack in merge order: every `*.toml` of the config dir, then the
/// state-dir `settings.toml` overrides (as `noctalia config export` documents).
fn noctalia_files(cfg: &config::Theme) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(crate::palette::noctalia_dir(cfg))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .collect();
    files.sort();
    files.push(noctalia_state_dir().join("settings.toml"));
    files
}

/// `[shell] font_family` and `[accessibility] font_scale`; later files win.
fn noctalia(files: &[PathBuf]) -> (Option<String>, Option<Pixels>) {
    let (mut family, mut scale) = (None, None);
    for path in files {
        let Some(table) = read_toml(path) else {
            continue;
        };
        if let Some(f) = table
            .get("shell")
            .and_then(|s| s.get("font_family"))
            .and_then(|f| f.as_str())
            .filter(|f| !f.trim().is_empty())
        {
            family = Some(base_family(f));
        }
        if let Some(s) = table
            .get("accessibility")
            .and_then(|a| a.get("font_scale"))
            .and_then(|s| s.as_float().or_else(|| s.as_integer().map(|i| i as f64)))
            .filter(|s| s.is_finite() && *s > 0.)
        {
            scale = Some(s as f32);
        }
    }
    (family, scale.map(|s| px(DEFAULT_REM * s)))
}

fn read_toml(path: &Path) -> Option<toml::Table> {
    let text = std::fs::read_to_string(path).ok()?;
    text.parse()
        .map_err(|e| log::warn!("ignoring unreadable {}: {e}", path.display()))
        .ok()
}

/// `[General] font=Family,pointSize,...` (Qt `QFont::toString`).
fn parse_kde(text: &str) -> (Option<String>, Option<Pixels>) {
    let mut general = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            general = line == "[General]";
        } else if let Some(v) = line.strip_prefix("font=").filter(|_| general) {
            let mut parts = v.split(',');
            let family = parts.next().map(str::trim).filter(|f| !f.is_empty());
            let pt = parts.next().and_then(|p| p.trim().parse::<f32>().ok());
            return (
                family.map(str::to_string),
                pt.filter(|p| *p > 0.).map(rem_for_pt),
            );
        }
    }
    (None, None)
}

/// Pango description, e.g. `Cantarell 11` or `Fira Sans Medium 11`.
fn parse_pango(desc: &str) -> (Option<String>, Option<Pixels>) {
    let desc = desc.trim();
    let (name, pt) = match desc.rsplit_once(' ') {
        Some((name, size)) => match size.parse::<f32>() {
            Ok(pt) if pt > 0. => (name, Some(pt)),
            _ => (desc, None),
        },
        None => (desc, None),
    };
    let family = base_family(name);
    ((!family.is_empty()).then_some(family), pt.map(rem_for_pt))
}

/// The family GPUI knows a desktop font name by. Noctalia and Pango go through fontconfig,
/// which also accepts legacy per-style names such as `FiraCode Nerd Font Med`; GPUI only
/// matches the base family (`FiraCode Nerd Font`), so trailing style words are dropped.
/// shortcut: a word list, not a fontconfig lookup (an `fc-match` costs ~19 ms per start);
/// a family whose real name ends in a style word (`Archivo Black`) loses it and falls back
/// to GPUI's default font. Ask fontconfig if users report one.
fn base_family(name: &str) -> String {
    const STYLES: &[&str] = &[
        "thin",
        "hairline",
        "light",
        "lt",
        "book",
        "regular",
        "reg",
        "rg",
        "normal",
        "medium",
        "med",
        "md",
        "retina",
        "ret",
        "semibold",
        "sembd",
        "semibd",
        "sb",
        "demibold",
        "bold",
        "bd",
        "heavy",
        "black",
        "italic",
        "it",
        "oblique",
        "condensed",
        "semilight",
        "extralight",
        "ultralight",
        "extrabold",
        "ultrabold",
        "xlight",
        "xbold",
    ];
    let mut words: Vec<&str> = name.split_whitespace().collect();
    while words.len() > 1
        && words.last().is_some_and(|w| {
            let w = w.to_ascii_lowercase().replace('-', "");
            STYLES.contains(&w.as_str())
        })
    {
        words.pop();
    }
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kde_font_line() {
        let text = "[Colors:View]\nfont=Wrong,9\n[General]\nfont=Fira Sans,11,-1,5,500,0,0,0,0,0,0,0,0,0,0,1,Medium,0,0\n";
        assert_eq!(
            parse_kde(text),
            (Some("Fira Sans".into()), Some(rem_for_pt(11.)))
        );
    }

    #[test]
    fn pango_description() {
        assert_eq!(
            parse_pango("Fira Sans Medium 11"),
            (Some("Fira Sans".into()), Some(rem_for_pt(11.)))
        );
        assert_eq!(parse_pango("Cantarell"), (Some("Cantarell".into()), None));
        assert_eq!(base_family("FiraCode Nerd Font Med"), "FiraCode Nerd Font");
        assert_eq!(
            base_family("Source Sans Pro Semi-Bold Italic"),
            "Source Sans Pro"
        );
        assert_eq!(base_family("Bold"), "Bold");
    }

    #[test]
    fn noctalia_state_overrides_config() {
        let dir = std::env::temp_dir().join(format!("rapidimg-font-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("config.toml"), dir.join("settings.toml"));
        std::fs::write(
            &a,
            "[shell]\nfont_family = \"Noto Sans\"\n[accessibility]\nfont_scale = 1.25\n",
        )
        .unwrap();
        std::fs::write(&b, "[shell]\nfont_family = \"FiraCode Nerd Font Med\"\n").unwrap();
        let got = noctalia(&[a, b, dir.join("missing.toml")]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(got, (Some("FiraCode Nerd Font".into()), Some(px(20.))));
    }

    #[test]
    fn explicit_family_and_size() {
        let cfg = config::Theme {
            font: "Inter".into(),
            font_size: 12.,
            ..Default::default()
        };
        assert_eq!(
            resolve(&cfg, None),
            UiFont {
                family: Some("Inter".into()),
                rem: Some(rem_for_pt(12.))
            }
        );
    }
}
