//! Color schemes and Material 3 role mapping: Noctalia palettes (default), the KDE color
//! scheme (`kdeglobals`), GNOME/libadwaita with the portal accent color, and built-in schemes.
//! Colors are toolkit-free sRGB [`Rgba`]; each frontend converts the resolved [`Palette`].

use crate::config::{self, ThemeMode};
use std::path::{Path, PathBuf};

/// An sRGB color with straight alpha, channels in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const BLACK: Self = Self::rgb(0x000000);
    pub const WHITE: Self = Self::rgb(0xffffff);

    /// Opaque color from `0xRRGGBB`.
    pub const fn rgb(v: u32) -> Self {
        Self {
            r: ((v >> 16) & 0xff) as f32 / 255.,
            g: ((v >> 8) & 0xff) as f32 / 255.,
            b: (v & 0xff) as f32 / 255.,
            a: 1.,
        }
    }

    /// Color from `0xRRGGBBAA`.
    pub fn from_rgba_u32(v: u32) -> Self {
        Self {
            a: (v & 0xff) as f32 / 255.,
            ..Self::rgb(v >> 8)
        }
    }

    /// `other` painted over `self` (source-over in sRGB); keeps `self`'s alpha.
    pub fn blend(self, other: Self) -> Self {
        if other.a >= 1. {
            other
        } else if other.a <= 0. {
            self
        } else {
            let t = other.a;
            Self {
                r: self.r * (1. - t) + other.r * t,
                g: self.g * (1. - t) + other.g * t,
                b: self.b * (1. - t) + other.b * t,
                a: self.a,
            }
        }
    }

    /// The same color with alpha multiplied by `factor`.
    pub fn opacity(self, factor: f32) -> Self {
        Self {
            a: self.a * factor,
            ..self
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub surface: Rgba,
    pub surface_container: Rgba,
    /// Low-emphasis neutral container.
    pub surface_container_low: Rgba,
    /// Raised neutral container.
    pub surface_container_high: Rgba,
    /// Highest-emphasis neutral container.
    pub surface_container_highest: Rgba,
    /// Visible neutral stroke for outlined controls.
    pub outline: Rgba,
    pub outline_variant: Rgba,
    pub shadow: Rgba,
    pub on_surface: Rgba,
    pub on_surface_variant: Rgba,
    pub primary: Rgba,
    pub on_primary: Rgba,
    /// Tonal fill for secondary and selected controls.
    pub secondary_container: Rgba,
    /// Text and icons on `secondary_container`.
    pub on_secondary_container: Rgba,
    pub hover: Rgba,
    pub on_hover: Rgba,
    pub error: Rgba,
    /// Tonal fill for error messages.
    pub error_container: Rgba,
    /// Text and icons on `error_container`.
    pub on_error_container: Rgba,
}

fn hex(s: &str) -> Option<Rgba> {
    let s = s.trim().trim_start_matches('#');
    let v = u32::from_str_radix(s, 16).ok()?;
    let rgba = match s.len() {
        6 => (v << 8) | 0xff,
        8 => v,
        _ => return None,
    };
    Some(Rgba::from_rgba_u32(rgba))
}

/// Unfinished scheme: base colors can still be replaced by file roles or the portal accent.
struct Scheme {
    surface: Rgba,
    surface_container: Rgba,
    outline_variant: Rgba,
    shadow: Rgba,
    on_surface: Rgba,
    on_surface_variant: Rgba,
    primary: Rgba,
    on_primary: Rgba,
    hover: Rgba,
    on_hover: Rgba,
    error: Rgba,
    material: MaterialOverrides,
}

#[derive(Default)]
struct MaterialOverrides {
    surface_container_low: Option<Rgba>,
    surface_container_high: Option<Rgba>,
    surface_container_highest: Option<Rgba>,
    outline: Option<Rgba>,
    secondary_container: Option<Rgba>,
    on_secondary_container: Option<Rgba>,
    error_container: Option<Rgba>,
    on_error_container: Option<Rgba>,
}

impl Scheme {
    fn fallback(dark: bool) -> Self {
        from_roles(if dark { &FALLBACK.0 } else { &FALLBACK.1 })
    }

    fn from_lookup(dark: bool, get: impl Fn(&str) -> Option<Rgba>) -> Option<Self> {
        let mut p = Self::fallback(dark);
        let color = |role| {
            get(role).or_else(|| {
                let mut key = camel(role);
                get(&key).or_else(|| {
                    // Material Theme Builder uses camelCase without the Noctalia `m`.
                    let canonical = &mut key[1..];
                    canonical[..1].make_ascii_lowercase();
                    get(canonical)
                })
            })
        };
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
            if let Some(c) = color(role) {
                *slot = c;
                found += 1;
            }
        }
        let mut has_material_overrides = false;
        let mut material = |role| {
            let c = color(role);
            has_material_overrides |= c.is_some();
            c
        };
        p.material = MaterialOverrides {
            surface_container_low: material("surface_container_low"),
            surface_container_high: material("surface_container_high"),
            surface_container_highest: material("surface_container_highest"),
            outline: material("outline"),
            secondary_container: material("secondary_container"),
            on_secondary_container: material("on_secondary_container"),
            error_container: material("error_container"),
            on_error_container: material("on_error_container"),
        };
        // Keep the legacy threshold for detecting a scheme; named new roles can also be
        // supplied on their own as overrides to the mode's fallback.
        (found >= 3 || has_material_overrides).then_some(p)
    }

    fn finish(self) -> Palette {
        let m = self.material;
        let surface_container_high = m
            .surface_container_high
            .unwrap_or_else(|| tone(self.surface_container, self.on_surface, 0.04));
        let secondary_container = m
            .secondary_container
            .unwrap_or_else(|| tone(self.surface_container, self.primary, 0.26));
        let error_container = m
            .error_container
            .unwrap_or_else(|| tone(self.surface_container, self.error, 0.26));
        Palette {
            surface: self.surface,
            surface_container: self.surface_container,
            surface_container_low: m
                .surface_container_low
                .unwrap_or_else(|| tone(self.surface, self.surface_container, 0.5)),
            surface_container_high,
            surface_container_highest: m
                .surface_container_highest
                .unwrap_or_else(|| tone(self.surface_container, self.on_surface, 0.09)),
            outline: m.outline.unwrap_or_else(|| {
                readable_on(
                    surface_container_high,
                    self.surface,
                    &[
                        tone(self.outline_variant, self.on_surface_variant, 0.6),
                        self.on_surface_variant,
                        self.on_surface,
                    ],
                    3.0,
                )
            }),
            outline_variant: self.outline_variant,
            shadow: self.shadow,
            on_surface: self.on_surface,
            on_surface_variant: self.on_surface_variant,
            primary: self.primary,
            on_primary: readable_on(
                self.primary,
                surface_container_high,
                &[self.on_primary],
                4.5,
            ),
            secondary_container,
            on_secondary_container: m.on_secondary_container.unwrap_or_else(|| {
                readable_on(
                    secondary_container,
                    self.surface_container,
                    &[tone(self.on_surface, self.primary, 0.15), self.on_surface],
                    4.5,
                )
            }),
            hover: self.hover,
            on_hover: self.on_hover,
            error: self.error,
            error_container,
            on_error_container: m.on_error_container.unwrap_or_else(|| {
                readable_on(
                    error_container,
                    self.surface_container,
                    &[self.error, self.on_surface],
                    4.5,
                )
            }),
        }
    }
}

// Interpolate sRGB channels into an opaque tone rather than introducing transparency
// over the image. Explicit colors (including their alpha) are left untouched.
fn tone(base: Rgba, tint: Rgba, amount: f32) -> Rgba {
    Rgba { a: 1.0, ..base }.blend(Rgba { a: amount, ..tint })
}

fn luminance(color: Rgba) -> f32 {
    let rgb = color;
    let linear = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(rgb.r) + 0.7152 * linear(rgb.g) + 0.0722 * linear(rgb.b)
}

fn contrast(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn readable_on(background: Rgba, underlay: Rgba, preferred: &[Rgba], minimum: f32) -> Rgba {
    // Translucent overrides are measured over a nominal scheme surface, not the photo.
    let bg = Rgba { a: 1.0, ..underlay }.blend(background);
    let bg_luminance = luminance(bg);
    preferred
        .iter()
        .copied()
        .find(|&color| contrast(bg_luminance, luminance(bg.blend(color))) >= minimum)
        .unwrap_or_else(|| {
            if contrast(bg_luminance, 0.0) >= contrast(bg_luminance, 1.0) {
                Rgba::BLACK
            } else {
                Rgba::WHITE
            }
        })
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

/// Directories whose changes should repaint the theme (watched recursively), plus the KDE
/// config root when that scheme is active (watched flat; only `kdeglobals` matters there).
pub fn watch_paths(cfg: &config::Theme) -> Vec<(PathBuf, bool)> {
    let mut v = vec![
        (noctalia_dir(cfg), true),
        (config::config_dir(), true),
        (dirs::config_dir().unwrap_or_default().join("luciole"), true),
    ];
    if cfg.source == "kde" || cfg.font == "kde" {
        v.push((dirs::config_dir().unwrap_or_default(), false));
    }
    // Noctalia's settings UI saves its font to the state dir (watched flat: `settings.toml`).
    if cfg.font == "noctalia" {
        v.push((crate::font::noctalia_state_dir(), false));
    }
    v
}

/// Every selectable `theme.source`: (config value, label shown in settings).
pub const SCHEMES: &[(&str, &str)] = &[
    ("noctalia", "Noctalia (system)"),
    ("kde", "KDE"),
    ("gnome", "GNOME"),
    ("custom", "Custom colors.toml"),
    ("dracula", "Dracula"),
    ("tokyo_night", "Tokyo Night"),
    ("github", "GitHub"),
    ("nord", "Nord"),
    ("gruvbox", "Gruvbox"),
    ("catppuccin", "Catppuccin"),
    ("solarized", "Solarized"),
    ("one", "One Dark / Light"),
    ("rose_pine", "Rosé Pine"),
];

/// Whether `source` offers a distinct light variant (used by Settings to disable Mode on dark-only schemes).
pub fn has_light_variant(source: &str) -> bool {
    BUILTIN
        .iter()
        .find(|b| b.0 == source)
        .is_none_or(|(_, _, light)| light.is_some())
}

/// surface, surface_container, outline_variant, on_surface, on_surface_variant, primary,
/// on_primary, hover, error.
type Roles = [u32; 9];

const FALLBACK: (Roles, Roles) = (
    [
        0x121318, 0x1e1f25, 0x44464f, 0xe3e2e9, 0xc5c6d0, 0xb0c6ff, 0x152e60, 0x33353b, 0xffb4ab,
    ],
    [
        0xfaf8ff, 0xeeedf4, 0xc5c6d0, 0x1a1b21, 0x44464f, 0x475d92, 0xffffff, 0xe2e2e9, 0xba1a1a,
    ],
);

/// Built-in schemes: (name, dark, light). A scheme without a light variant is always dark.
const BUILTIN: &[(&str, Roles, Option<Roles>)] = &[
    (
        "dracula",
        [
            0x282a36, 0x21222c, 0x44475a, 0xf8f8f2, 0xa9acc6, 0xbd93f9, 0x282a36, 0x44475a,
            0xff5555,
        ],
        None,
    ),
    (
        "tokyo_night",
        [
            0x1a1b26, 0x24283b, 0x414868, 0xc0caf5, 0xa9b1d6, 0x7aa2f7, 0x1a1b26, 0x292e42,
            0xf7768e,
        ],
        Some([
            0xe1e2e7, 0xd0d5e3, 0xa8aecb, 0x24428a, 0x3f4e7c, 0x1b52a8, 0xffffff, 0xc4c8da,
            0xf52a65,
        ]),
    ),
    (
        "github",
        [
            0x0d1117, 0x161b22, 0x30363d, 0xe6edf3, 0x9198a1, 0x58a6ff, 0x0d1117, 0x21262d,
            0xf85149,
        ],
        Some([
            0xffffff, 0xf6f8fa, 0xd0d7de, 0x1f2328, 0x59636e, 0x0969da, 0xffffff, 0xeaeef2,
            0xcf222e,
        ]),
    ),
    (
        "nord",
        [
            0x2e3440, 0x3b4252, 0x4c566a, 0xeceff4, 0xd8dee9, 0x88c0d0, 0x2e3440, 0x434c5e,
            0xbf616a,
        ],
        Some([
            0xeceff4, 0xe5e9f0, 0xd8dee9, 0x2e3440, 0x434c5e, 0x3d5c82, 0xeceff4, 0xd8dee9,
            0xbf616a,
        ]),
    ),
    (
        "gruvbox",
        [
            0x282828, 0x3c3836, 0x504945, 0xebdbb2, 0xc9ba9f, 0x8ec07c, 0x282828, 0x504945,
            0xfb4934,
        ],
        Some([
            0xfbf1c7, 0xebdbb2, 0xd5c4a1, 0x3c3836, 0x5c5249, 0x076678, 0xfbf1c7, 0xd5c4a1,
            0x9d0006,
        ]),
    ),
    (
        "catppuccin",
        [
            0x1e1e2e, 0x313244, 0x45475a, 0xcdd6f4, 0xa6adc8, 0xcba6f7, 0x1e1e2e, 0x45475a,
            0xf38ba8,
        ],
        Some([
            0xeff1f5, 0xe6e9ef, 0xccd0da, 0x4c4f69, 0x555870, 0x722ad4, 0xeff1f5, 0xccd0da,
            0xd20f39,
        ]),
    ),
    (
        "solarized",
        [
            0x002b36, 0x073642, 0x586e75, 0xa8b7b7, 0x9eb0b0, 0x55ace6, 0x002b36, 0x0a4555,
            0xdc322f,
        ],
        Some([
            0xfdf6e3, 0xeee8d5, 0x93a1a1, 0x43565c, 0x4d6066, 0x1565a3, 0xfdf6e3, 0xe4ddc8,
            0xdc322f,
        ]),
    ),
    (
        "one",
        [
            0x282c34, 0x21252b, 0x3e4451, 0xabb2bf, 0x9399a6, 0x61afef, 0x282c34, 0x2c313a,
            0xe06c75,
        ],
        Some([
            0xfafafa, 0xf0f0f1, 0xd4d4d5, 0x383a42, 0x5c5f6a, 0x265fd4, 0xffffff, 0xe5e5e6,
            0xe45649,
        ]),
    ),
    (
        "rose_pine",
        [
            0x191724, 0x1f1d2e, 0x403d52, 0xe0def4, 0x9d99b8, 0xc4a7e7, 0x191724, 0x26233a,
            0xeb6f92,
        ],
        Some([
            0xfaf4ed, 0xfffaf3, 0xdfdad9, 0x575279, 0x676282, 0x735b8e, 0xfaf4ed, 0xf2e9e1,
            0xb4637a,
        ]),
    ),
];

/// libadwaita 1.6 window colors; `primary` is replaced by the portal accent when known.
const GNOME: (Roles, Roles) = (
    [
        0x222226, 0x2e2e32, 0x3d3d42, 0xffffff, 0xc0c0c2, 0x78aeed, 0x101820, 0x3a3a3e, 0xff7b63,
    ],
    [
        0xfafafb, 0xffffff, 0xd8d8dc, 0x323234, 0x636368, 0x1a67c7, 0xffffff, 0xe8e8eb, 0xe01b24,
    ],
);

fn from_roles(r: &Roles) -> Scheme {
    let h = Rgba::rgb;
    Scheme {
        surface: h(r[0]),
        surface_container: h(r[1]),
        outline_variant: h(r[2]),
        shadow: h(0x000000),
        on_surface: h(r[3]),
        on_surface_variant: h(r[4]),
        primary: h(r[5]),
        on_primary: h(r[6]),
        hover: h(r[7]),
        on_hover: h(r[3]),
        error: h(r[8]),
        material: MaterialOverrides::default(),
    }
}

fn rgb_u32([r, g, b]: [u8; 3]) -> u32 {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8)
}

/// Parse a KDE color scheme (`kdeglobals`). Returns the base scheme and whether it is dark.
fn parse_kde(text: &str) -> Option<(Scheme, bool)> {
    let mut section = "";
    let mut colors: std::collections::HashMap<(String, String), [u8; 3]> = Default::default();
    for line in text.lines().map(str::trim) {
        if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = s;
        } else if let Some((k, v)) = line.split_once('=')
            && section.starts_with("Colors:")
        {
            let c: Vec<u8> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if c.len() >= 3 {
                colors.insert(
                    (section.to_string(), k.trim().to_string()),
                    [c[0], c[1], c[2]],
                );
            }
        }
    }
    let get = |s: &str, k: &str| colors.get(&(format!("Colors:{s}"), k.to_string())).copied();
    let bg = get("Window", "BackgroundNormal")?;
    let fg = get("Window", "ForegroundNormal")?;
    let lum = 0.2126 * bg[0] as f32 + 0.7152 * bg[1] as f32 + 0.0722 * bg[2] as f32;
    let dark = lum < 128.;
    let roles: Roles = [
        bg,
        get("Button", "BackgroundNormal").unwrap_or(mix(bg, fg, 0.06)),
        mix(bg, fg, 0.2),
        fg,
        get("Window", "ForegroundInactive").unwrap_or(mix(fg, bg, 0.3)),
        get("Selection", "BackgroundNormal").unwrap_or([0x3d, 0xae, 0xe9]),
        get("Selection", "ForegroundNormal").unwrap_or([0xff, 0xff, 0xff]),
        mix(bg, fg, 0.12),
        get("Window", "ForegroundNegative").unwrap_or([0xda, 0x44, 0x53]),
    ]
    .map(rgb_u32);
    Some((from_roles(&roles), dark))
}

fn kde_palette() -> Option<(Scheme, bool)> {
    let path = dirs::config_dir()?.join("kdeglobals");
    let text = std::fs::read_to_string(&path)
        .inspect_err(|e| log::warn!("KDE scheme unavailable ({}): {e}", path.display()))
        .ok()?;
    let p = parse_kde(&text);
    if p.is_none() {
        log::warn!("{} has no [Colors:Window] scheme", path.display());
    }
    p
}

/// Resolve the active scheme to a palette and whether it is dark. `accent` is the portal accent
/// color (used by the GNOME scheme). Reads small files; cheap enough for theme events.
pub fn resolve(cfg: &config::Theme, system_dark: bool, accent: Option<Rgba>) -> (Palette, bool) {
    let want_dark = |auto: bool| match cfg.mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::Auto => auto,
    };
    let (scheme, dark) = match cfg.source.as_str() {
        "noctalia" | "custom" => {
            let dark = resolve_dark(cfg, system_dark);
            (load(cfg, dark), dark)
        }
        "kde" => kde_palette().unwrap_or_else(|| {
            let dark = want_dark(system_dark);
            (Scheme::fallback(dark), dark)
        }),
        "gnome" => {
            let dark = want_dark(system_dark);
            let mut p = from_roles(if dark { &GNOME.0 } else { &GNOME.1 });
            if let Some(a) = accent {
                p.primary = a;
            }
            (p, dark)
        }
        name => match BUILTIN.iter().find(|b| b.0 == name) {
            Some((_, d, l)) => {
                let dark = want_dark(system_dark) || l.is_none();
                (
                    from_roles(if dark { d } else { l.as_ref().unwrap_or(d) }),
                    dark,
                )
            }
            None => {
                log::warn!("unknown theme.source {name:?}; using Noctalia");
                let dark = resolve_dark(cfg, system_dark);
                (load(cfg, dark), dark)
            }
        },
    };
    (scheme.finish(), dark)
}

fn parse_json(text: &str, dark: bool) -> Option<Scheme> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    // v5 palettes nest a `dark`/`light` object; some put roles under `colors`.
    let mode = if dark { "dark" } else { "light" };
    let obj = v
        .get(mode)
        .or_else(|| v.get("colors").and_then(|c| c.get(mode)))
        .or_else(|| v.get("colors"))
        .unwrap_or(&v);
    Scheme::from_lookup(dark, |k| obj.get(k).and_then(|x| x.as_str()).and_then(hex))
}

fn parse_toml(text: &str, dark: bool) -> Option<Scheme> {
    let v: toml::Table = toml::from_str(text).ok()?;
    let obj = v.get("colors").and_then(|c| c.as_table()).unwrap_or(&v);
    Scheme::from_lookup(dark, |k| obj.get(k).and_then(|x| x.as_str()).and_then(hex))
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

fn noctalia_dark_hint(cfg: &config::Theme) -> Option<bool> {
    let text = std::fs::read_to_string(noctalia_dir(cfg).join("config.toml")).ok()?;
    let t: toml::Table = toml::from_str(&text).ok()?;
    match t.get("theme")?.get("mode")?.as_str()? {
        "dark" => Some(true),
        "light" => Some(false),
        _ => None,
    }
}

/// Resolve the base scheme: Noctalia `palettes/<Name>.json` (v5), legacy `colorschemes/`, then
/// a Noctalia template output (`~/.config/rapidimg/colors.toml`, or Luciole's), then built-ins.
fn load(cfg: &config::Theme, dark: bool) -> Scheme {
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
    Scheme::fallback(dark)
}

fn resolve_dark(cfg: &config::Theme, system_dark: bool) -> bool {
    match cfg.mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::Auto => noctalia_dark_hint(cfg).unwrap_or(system_dark),
    }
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

    #[test]
    fn material_roles_keep_partial_overrides_and_follow_the_active_accent() {
        let noctalia = r##"{"colors":{"dark":{
            "surfaceContainerLow":"#15181c",
            "mOnSecondaryContainer":"#e6efd9"
        }}}"##;
        let p = parse_json(noctalia, true).unwrap().finish();
        assert_eq!(p.surface_container_low, hex("#15181c").unwrap());
        assert_eq!(p.on_secondary_container, hex("#e6efd9").unwrap());

        let custom = "[colors]\nerror_container = \"#ffff00\"\n";
        let p = parse_toml(custom, true).unwrap().finish();
        assert_eq!(p.error_container, hex("#ffff00").unwrap());
        assert_eq!(p.on_error_container, Rgba::BLACK);

        let cfg = config::Theme {
            source: "gnome".into(),
            mode: ThemeMode::Dark,
            ..Default::default()
        };
        let (red, _) = resolve(&cfg, true, hex("#ff0000"));
        let (green, _) = resolve(&cfg, true, hex("#00ff00"));
        let red_fill = red.secondary_container;
        let green_fill = green.secondary_container;
        assert!(red_fill.r > red_fill.g && green_fill.g > green_fill.r);
        for p in [red, green] {
            assert!(
                contrast(
                    luminance(p.secondary_container),
                    luminance(p.on_secondary_container),
                ) >= 4.5
            );
        }
        let (default, _) = resolve(&cfg, true, None);
        assert_eq!(default.primary, hex("#78aeed").unwrap());
        assert!(contrast(luminance(default.primary), luminance(default.on_primary)) >= 4.5);
    }

    #[test]
    fn builtin_and_gnome_schemes_meet_wcag_aa() {
        let mut cases: Vec<(&str, Palette)> = vec![
            ("fallback_dark", from_roles(&FALLBACK.0).finish()),
            ("fallback_light", from_roles(&FALLBACK.1).finish()),
            ("gnome_dark", from_roles(&GNOME.0).finish()),
            ("gnome_light", from_roles(&GNOME.1).finish()),
        ];
        for &(name, ref dark, ref light) in BUILTIN {
            cases.push((name, from_roles(dark).finish()));
            if let Some(light) = light {
                cases.push((name, from_roles(light).finish()));
            }
        }
        for (name, p) in cases {
            for (pair, fg, bg) in [
                ("on_surface/surface", p.on_surface, p.surface),
                ("on_surface/container", p.on_surface, p.surface_container),
                ("on_surface/high", p.on_surface, p.surface_container_high),
                (
                    "on_surface_variant/container",
                    p.on_surface_variant,
                    p.surface_container,
                ),
                (
                    "on_surface_variant/high",
                    p.on_surface_variant,
                    p.surface_container_high,
                ),
                (
                    "on_surface_variant/highest",
                    p.on_surface_variant,
                    p.surface_container_highest,
                ),
                ("primary/container", p.primary, p.surface_container),
                ("primary/high", p.primary, p.surface_container_high),
                ("on_primary/primary", p.on_primary, p.primary),
                (
                    "on_secondary_container/secondary_container",
                    p.on_secondary_container,
                    p.secondary_container,
                ),
                (
                    "on_error_container/error_container",
                    p.on_error_container,
                    p.error_container,
                ),
            ] {
                let ratio = contrast(luminance(fg), luminance(bg));
                assert!(ratio >= 4.5, "{name} {pair} contrast {ratio:.2} < 4.5");
            }
        }
        assert!(!has_light_variant("dracula"));
        assert!(has_light_variant("nord"));
    }

    #[test]
    fn kde_and_builtins() {
        let kde = "[Colors:Window]\nBackgroundNormal=32,35,38\nForegroundNormal=252,252,252\n\
                   [Colors:Selection]\nBackgroundNormal=61,174,233\n";
        let (p, dark) = parse_kde(kde).unwrap();
        assert!(dark);
        assert_eq!(p.primary, hex("#3daee9").unwrap());
        assert!(parse_kde("[General]\nName=x\n").is_none());
        // Every listed scheme resolves without falling back to Noctalia.
        for (name, _) in SCHEMES.iter().skip(4) {
            assert!(BUILTIN.iter().any(|b| b.0 == *name), "{name}");
        }
        let cfg = config::Theme {
            source: "dracula".into(),
            mode: ThemeMode::Light,
            ..Default::default()
        };
        assert!(resolve(&cfg, false, None).1, "dracula has no light variant");
    }
}
