//! `~/.config/rapidimg/config.toml`: every key has a default, so a partial or missing file works.
//! The reference for users lives in `docs/configuration.md`; keep both in sync.

use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub navigation: Navigation,
    pub performance: Performance,
    pub raw: Raw,
    pub heif: Heif,
    pub theme: Theme,
    /// action name -> keystrokes, e.g. `next = ["right", "l"]`. Replaces that action's defaults.
    pub keys: HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    Natural,
    Name,
    Modified,
    Size,
    Random,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct General {
    pub start_fullscreen: bool,
    pub sort_by: SortBy,
    pub sort_descending: bool,
    pub include_archives: bool,
    pub borderless: bool,
}

impl Default for General {
    fn default() -> Self {
        Self {
            start_fullscreen: false,
            sort_by: SortBy::Natural,
            sort_descending: false,
            include_archives: true,
            borderless: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Boundary {
    Stop,
    Wrap,
    NextFolder,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScrollAction {
    Zoom,
    Navigate,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Navigation {
    pub folder_boundary: Boundary,
    pub scroll_action: ScrollAction,
    pub prefetch_ahead: usize,
    pub prefetch_behind: usize,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            folder_boundary: Boundary::NextFolder,
            scroll_action: ScrollAction::Zoom,
            prefetch_ahead: 2,
            prefetch_behind: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpscaleFilter {
    Linear,
    Nearest,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Performance {
    pub cache_limit_mb: usize,
    pub decode_threads: usize,
    pub upscale_filter: UpscaleFilter,
}

impl Default for Performance {
    fn default() -> Self {
        Self {
            cache_limit_mb: 512,
            decode_threads: 0,
            upscale_filter: UpscaleFilter::Linear,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RawMode {
    PreviewThenFull,
    FullOnly,
    PreviewOnly,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WhiteBalance {
    Camera,
    Auto,
    Daylight,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ColorSpace {
    Srgb,
    DisplayP3,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Raw {
    pub mode: RawMode,
    pub decode_delay_ms: u64,
    pub white_balance: WhiteBalance,
    pub color_space: ColorSpace,
    pub auto_decode_on_zoom: bool,
}

impl Default for Raw {
    fn default() -> Self {
        Self {
            mode: RawMode::PreviewThenFull,
            decode_delay_ms: 150,
            white_balance: WhiteBalance::Camera,
            color_space: ColorSpace::Srgb,
            auto_decode_on_zoom: true,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Heif {
    pub prefer_10bit: bool,
}

impl Default for Heif {
    fn default() -> Self {
        Self { prefer_10bit: true }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    Auto,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBg {
    Surface,
    PureBlack,
    Checkerboard,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Theme {
    /// noctalia | custom (custom = only `~/.config/rapidimg/colors.toml`)
    pub source: String,
    pub mode: ThemeMode,
    pub noctalia_config_dir: String,
    pub canvas_background: CanvasBg,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            source: "noctalia".into(),
            mode: ThemeMode::Auto,
            noctalia_config_dir: String::new(),
            canvas_background: CanvasBg::Surface,
        }
    }
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("~/.config"))
        .join("rapidimg")
}

impl Config {
    pub fn load() -> Config {
        let path = config_dir().join("config.toml");
        match std::fs::read_to_string(&path) {
            Ok(s) => toml::from_str(&s).unwrap_or_else(|e| {
                log::error!("ignoring invalid {}: {e}", path.display());
                Config::default()
            }),
            Err(_) => Config::default(),
        }
    }

    pub fn decode_threads(&self) -> usize {
        match self.performance.decode_threads {
            0 => {
                std::thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(1).max(1))
            }
            n => n,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_spec_example() {
        let c: Config = toml::from_str(
            r#"
[general]
sort_by = "modified"
[navigation]
folder_boundary = "wrap"
scroll_action = "navigate"
[raw]
mode = "preview_only"
color_space = "display_p3"
[theme]
canvas_background = "checkerboard"
[keys]
next = ["n"]
"#,
        )
        .unwrap();
        assert_eq!(c.general.sort_by, SortBy::Modified);
        assert_eq!(c.navigation.folder_boundary, Boundary::Wrap);
        assert_eq!(c.raw.mode, RawMode::PreviewOnly);
        assert_eq!(c.raw.decode_delay_ms, 150);
        assert_eq!(c.keys["next"], vec!["n"]);
        assert_eq!(c.theme.canvas_background, CanvasBg::Checkerboard);
    }
}
