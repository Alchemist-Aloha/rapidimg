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
    pub toolbar: Toolbar,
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
    /// Pause on a screen-size copy before its source resolution loads; 0 = only on zoom.
    pub full_resolution_delay_ms: u64,
    /// Gallery thumbnail card edge in logical px; use through [`tile_size`].
    pub gallery_tile_size: u32,
}

impl Default for View {
    fn default() -> Self {
        Self {
            default_size: DisplaySize::Shrink,
            full_resolution_delay_ms: 0,
            gallery_tile_size: 168,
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

/// How Information is displayed.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InfoStyle {
    /// A pane beside the image; the image area shrinks to make room.
    Panel,
    /// A draggable card over the image.
    Floating,
}

/// Window edge for the Information panel.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DockSide {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Overlay {
    pub trigger: OverlayTrigger,
    /// Idle time before the mouse-triggered Information card and toolbar hide.
    pub hide_delay_ms: u64,
    pub style: InfoStyle,
    /// Panel edge while the window is at least as wide as it is tall.
    pub landscape_position: DockSide,
    /// Panel edge while the window is taller than it is wide.
    pub portrait_position: DockSide,
    /// Floating card background opacity in percent (10–100).
    pub floating_opacity: u8,
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            trigger: OverlayTrigger::Toggle,
            hide_delay_ms: 2500,
            style: InfoStyle::Panel,
            landscape_position: DockSide::Right,
            portrait_position: DockSide::Top,
            floating_opacity: 100,
        }
    }
}

/// When the floating toolbar (bottom navigation panel) is visible.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolbarShow {
    /// Pointer movement over the image shows it; it hides after `overlay.hide_delay_ms` idle.
    /// The `toggle_pill` key pins it.
    Mouse,
    /// Always shown; the `toggle_pill` key hides it.
    Always,
    /// Hidden until the `toggle_pill` key shows it.
    Key,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Toolbar {
    pub show: ToolbarShow,
    /// Background opacity in percent (10–100).
    pub opacity: u8,
}

impl Default for Toolbar {
    fn default() -> Self {
        Self {
            show: ToolbarShow::Mouse,
            opacity: 100,
        }
    }
}

/// Gallery card size range offered by the slider; thumbnails decode at 256 px.
pub const TILE_SIZES: std::ops::RangeInclusive<u32> = 96..=256;

/// `view.gallery_tile_size` clamped to [`TILE_SIZES`].
pub fn tile_size(px: u32) -> f32 {
    px.clamp(*TILE_SIZES.start(), *TILE_SIZES.end()) as f32
}

/// Percent opacity setting (clamped to 10–100) as an alpha factor.
pub fn alpha(percent: u8) -> f32 {
    f32::from(percent.clamp(10, 100)) / 100.
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct General {
    pub start_fullscreen: bool,
    pub sort_by: SortBy,
    pub sort_descending: bool,
    pub include_archives: bool,
    pub borderless: bool,
    /// View a folder or archive opens in at launch (`--gallery` always opens the grid).
    pub launch_view: LaunchView,
}

/// Which view a folder or archive given on the command line opens in.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LaunchView {
    /// The first image, full window.
    Image,
    /// The thumbnail grid.
    Gallery,
}

impl Default for General {
    fn default() -> Self {
        Self {
            start_fullscreen: false,
            sort_by: SortBy::Natural,
            sort_descending: false,
            include_archives: true,
            borderless: false,
            launch_view: LaunchView::Image,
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
    pub prefetch_ahead: Option<usize>,
    pub prefetch_behind: Option<usize>,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            folder_boundary: Boundary::NextFolder,
            scroll_action: ScrollAction::Zoom,
            prefetch_ahead: None,
            prefetch_behind: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpscaleFilter {
    Linear,
    Nearest,
}

/// How much work and decoded pixel data to keep ahead of the current image.
#[derive(Debug, Default, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MemoryAggressiveness {
    /// Keep the smallest caches; don't speculatively load neighboring images by default.
    Low,
    /// Keep nearby images ready without starting many decodes at once.
    #[default]
    Balanced,
    /// Keep a wider set of images ready and allow more background work.
    High,
}

/// Effective byte budgets and speculative-work limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryPolicy {
    /// Decoded image cache budget in bytes.
    pub image_bytes: usize,
    /// Gallery thumbnail cache budget in bytes.
    pub thumb_bytes: usize,
    /// Maximum number of neighboring images to consider ahead.
    pub ahead: usize,
    /// Maximum number of neighboring images to consider behind.
    pub behind: usize,
    /// Concurrent speculative image decodes.
    pub preload_jobs: usize,
    /// Concurrent gallery thumbnail decodes.
    pub thumb_jobs: usize,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Performance {
    pub memory_aggressiveness: MemoryAggressiveness,
    pub cache_limit_mb: Option<usize>,
    pub decode_threads: usize,
    pub upscale_filter: UpscaleFilter,
}

impl Default for Performance {
    fn default() -> Self {
        Self {
            memory_aggressiveness: MemoryAggressiveness::Balanced,
            cache_limit_mb: None,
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
    /// No effect: 10-bit HEIF always decodes straight to rounded 8 bits (see decisions.md).
    /// Kept so existing config files still parse.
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
    /// UI font: `noctalia` | `kde` | `gnome` (the desktop's font) | `system` (GPUI default) |
    /// a family name.
    pub font: String,
    /// UI font size in points (body text); `0` takes the size from `font`'s source.
    pub font_size: f32,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            source: "noctalia".into(),
            mode: ThemeMode::Auto,
            noctalia_config_dir: String::new(),
            canvas_background: CanvasBg::Surface,
            font: "noctalia".into(),
            font_size: 0.,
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

    /// Resolve the preset, retaining explicit TOML cache and read-ahead overrides.
    pub fn memory_policy(&self) -> MemoryPolicy {
        let (images, thumbs, ahead, behind, preload_jobs, thumb_jobs) =
            match self.performance.memory_aggressiveness {
                MemoryAggressiveness::Low => (128usize, 32, 0, 0, 1, 1),
                MemoryAggressiveness::Balanced => (512, 128, 2, 1, 1, 8),
                MemoryAggressiveness::High => (1024, 256, 4, 2, 2, 16),
            };
        MemoryPolicy {
            image_bytes: self
                .performance
                .cache_limit_mb
                .unwrap_or(images)
                .saturating_mul(1 << 20),
            thumb_bytes: thumbs << 20,
            ahead: self.navigation.prefetch_ahead.unwrap_or(ahead),
            behind: self.navigation.prefetch_behind.unwrap_or(behind),
            preload_jobs,
            thumb_jobs,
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
        serde_json::Value::Number(n) => n.as_i64().map(toml_edit::value),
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
launch_view = "gallery"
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
gallery_tile_size = 9000
[overlay]
trigger = "hold"
style = "floating"
portrait_position = "bottom"
floating_opacity = 80
[toolbar]
show = "always"
[keys]
next = ["n"]
"#,
        )
        .unwrap();
        assert_eq!(c.general.sort_by, SortBy::Modified);
        assert_eq!(c.general.launch_view, LaunchView::Gallery);
        assert_eq!(Config::default().general.launch_view, LaunchView::Image);
        assert_eq!(c.navigation.folder_boundary, Boundary::Wrap);
        assert_eq!(c.raw.mode, RawMode::PreviewOnly);
        assert_eq!(c.raw.decode_delay_ms, 150);
        assert_eq!(c.keys["next"], vec!["n"]);
        assert_eq!(c.theme.canvas_background, CanvasBg::Checkerboard);
        assert_eq!(c.view.default_size, DisplaySize::FitWidth);
        assert_eq!(c.view.full_resolution_delay_ms, 0);
        assert_eq!(c.overlay.trigger, OverlayTrigger::Hold);
        assert_eq!(item(&SortBy::Created).unwrap().as_str(), Some("created"));
        assert_eq!(item(&true).unwrap().as_bool(), Some(true));
        assert_eq!(item(&80u8).unwrap().as_integer(), Some(80));
        assert_eq!(c.overlay.style, InfoStyle::Floating);
        assert_eq!(c.overlay.landscape_position, DockSide::Right);
        assert_eq!(c.overlay.portrait_position, DockSide::Bottom);
        assert_eq!(c.overlay.floating_opacity, 80);
        assert_eq!(c.toolbar.show, ToolbarShow::Always);
        assert_eq!(c.toolbar.opacity, 100);
        assert_eq!((alpha(0), alpha(80), alpha(255)), (0.1, 0.8, 1.));
        assert_eq!(Config::default().view.gallery_tile_size, 168);
        assert_eq!(
            (tile_size(c.view.gallery_tile_size), tile_size(0)),
            (256., 96.)
        );
    }

    #[test]
    fn memory_presets_and_explicit_overrides() {
        let low: Config = toml::from_str("[performance]\nmemory_aggressiveness = 'low'").unwrap();
        let balanced = Config::default();
        let high: Config = toml::from_str("[performance]\nmemory_aggressiveness = 'high'").unwrap();
        let [l, b, h] = [low, balanced, high].map(|c| c.memory_policy());
        assert_eq!(
            [l.image_bytes, b.image_bytes, h.image_bytes].map(|n| n >> 20),
            [128, 512, 1024]
        );
        assert_eq!(
            [l.thumb_bytes, b.thumb_bytes, h.thumb_bytes].map(|n| n >> 20),
            [32, 128, 256]
        );
        assert_eq!(
            [
                (l.ahead, l.behind),
                (b.ahead, b.behind),
                (h.ahead, h.behind)
            ],
            [(0, 0), (2, 1), (4, 2)]
        );
        let custom: Config = toml::from_str(
            "[performance]\nmemory_aggressiveness = 'high'\ncache_limit_mb = 0\n[navigation]\nprefetch_ahead = 0\nprefetch_behind = 3",
        )
        .unwrap();
        let c = custom.memory_policy();
        assert_eq!((c.image_bytes, c.ahead, c.behind), (0, 0, 3));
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
