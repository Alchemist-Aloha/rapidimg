//! `~/.config/rapidimg/rapidimg.toml`: every key has a default, so a partial or missing file
//! works. The file is watched and re-read live; the settings page writes single keys back with
//! `toml_edit` so user comments and layout survive.
//! The reference for users lives in `docs/configuration.md`; keep both in sync.

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// File name inside [`config_dir`].
pub const FILE_NAME: &str = "rapidimg.toml";

#[derive(Debug, Clone, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub view: View,
    pub overlay: Overlay,
    pub navigation: Navigation,
    pub performance: Performance,
    pub raw: Raw,
    pub heif: Heif,
    pub theme: Theme,
    /// action name -> keystrokes, e.g. `next = ["right", "l"]`. Replaces that action's defaults.
    pub keys: HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    Natural,
    Name,
    Modified,
    Created,
    Size,
    Random,
}

/// How a newly shown image is sized.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DisplaySize {
    /// Fit to the window, but never upscale small images.
    Shrink,
    Fit,
    FitWidth,
    FitHeight,
    /// Cover the whole window (crops the overflow).
    Fill,
    /// 100%: one image pixel per device pixel.
    Actual,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct View {
    pub default_size: DisplaySize,
}

impl Default for View {
    fn default() -> Self {
        Self {
            default_size: DisplaySize::Shrink,
        }
    }
}

/// When the info overlay (file name, folder position, EXIF) is visible.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OverlayTrigger {
    /// The `toggle_info` key turns it on and off.
    Toggle,
    /// Shown while the mouse moves, hidden after `hide_delay_ms` idle; the key pins it.
    Mouse,
    /// Shown only while the `toggle_info` key is held down.
    Hold,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Overlay {
    pub trigger: OverlayTrigger,
    pub hide_delay_ms: u64,
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            trigger: OverlayTrigger::Toggle,
            hide_delay_ms: 2500,
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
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

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Boundary {
    Stop,
    Wrap,
    NextFolder,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScrollAction {
    Zoom,
    Navigate,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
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

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpscaleFilter {
    Linear,
    Nearest,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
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

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RawMode {
    PreviewThenFull,
    FullOnly,
    PreviewOnly,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WhiteBalance {
    Camera,
    Auto,
    Daylight,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ColorSpace {
    Srgb,
    DisplayP3,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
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

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Heif {
    pub prefer_10bit: bool,
}

impl Default for Heif {
    fn default() -> Self {
        Self { prefer_10bit: true }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    Auto,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBg {
    Surface,
    PureBlack,
    Checkerboard,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Theme {
    /// `noctalia` | `kde` | `gnome` | `custom` (only `~/.config/rapidimg/colors.toml`) | a
    /// built-in scheme name from `palette::BUILTIN`.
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

pub fn config_path() -> PathBuf {
    config_dir().join(FILE_NAME)
}

/// Serializes read-modify-write of the file so concurrent settings clicks don't interleave.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

impl Config {
    /// Startup load: a missing file is the defaults; an invalid one is logged and ignored.
    pub fn load() -> Config {
        Self::read().unwrap_or_else(|e| {
            log::error!("ignoring invalid config: {e:#}");
            Config::default()
        })
    }

    /// Read and parse the file; missing means defaults. Blocking: call off the UI thread.
    pub fn read() -> Result<Config> {
        let path = config_path();
        match std::fs::read_to_string(&path) {
            Ok(s) => toml::from_str(&s).with_context(|| format!("parsing {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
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

/// A setting value as TOML, using serde's names (snake_case for enums). `None` for shapes the
/// settings page never writes.
pub fn item<T: Serialize>(v: &T) -> Option<toml_edit::Item> {
    match serde_json::to_value(v).ok()? {
        serde_json::Value::String(s) => Some(toml_edit::value(s)),
        serde_json::Value::Bool(b) => Some(toml_edit::value(b)),
        serde_json::Value::Array(a) => Some(toml_edit::value(
            a.iter()
                .filter_map(|x| x.as_str())
                .collect::<toml_edit::Array>(),
        )),
        _ => None,
    }
}

/// One edit from the settings page: `None` removes the key (back to its default).
pub type Edit = (Vec<String>, Option<toml_edit::Item>);

/// Apply edits to `rapidimg.toml`, keeping comments and unrelated keys. Blocking.
pub fn write(edits: &[Edit]) -> Result<()> {
    write_at(&config_path(), edits)
}

fn write_at(path: &std::path::Path, edits: &[Edit]) -> Result<()> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .with_context(|| format!("parsing {}", path.display()))?;
    for (keys, value) in edits {
        let Some((last, parents)) = keys.split_last() else {
            continue;
        };
        let mut table = doc.as_table_mut();
        for k in parents {
            table = table
                .entry(k)
                .or_insert_with(toml_edit::table)
                .as_table_mut()
                .with_context(|| format!("`{k}` in {} is not a table", path.display()))?;
        }
        match value {
            Some(v) => {
                table.insert(last, v.clone());
            }
            None => {
                table.remove(last);
            }
        }
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    // Write-then-rename so the watcher never reads a half-written file.
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, doc.to_string()).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))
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
[view]
default_size = "fit_width"
[overlay]
trigger = "hold"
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
        assert_eq!(c.view.default_size, DisplaySize::FitWidth);
        assert_eq!(c.overlay.trigger, OverlayTrigger::Hold);
        assert_eq!(item(&SortBy::Created).unwrap().as_str(), Some("created"));
        assert_eq!(item(&true).unwrap().as_bool(), Some(true));
    }

    #[test]
    fn write_keeps_comments() {
        let dir = std::env::temp_dir().join(format!("rapidimg-cfg-{}", std::process::id()));
        let path = dir.join(FILE_NAME);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "# mine\n[general]\nsort_by = \"name\" # why\n").unwrap();
        let k = |a: &str, b: &str| vec![a.to_string(), b.to_string()];
        write_at(
            &path,
            &[
                (k("view", "default_size"), item(&DisplaySize::Fit)),
                (k("general", "sort_by"), None),
            ],
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(text.contains("# mine"));
        let c: Config = toml::from_str(&text).unwrap();
        assert_eq!(c.view.default_size, DisplaySize::Fit);
        assert_eq!(c.general.sort_by, SortBy::Natural);
    }
}
