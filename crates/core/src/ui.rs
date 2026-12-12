//! Presentation rules every frontend shares, so they lay out, label and schedule alike:
//! gallery grid math, palette fuzzy matching, the prefetch window, human-readable sizes and
//! dates, and the labelled choices of the settings page.

use crate::config::{DisplaySize, DockSide, SortBy};
use std::time::SystemTime;

/// Thumbnail decode size (longest side, px).
pub const THUMB: u32 = 256;
/// Folder-watcher events within this window share one rescan (a copy fires one per file).
pub const RESCAN_DEBOUNCE_MS: u64 = 300;
/// A canvas wait shorter than this shows no loading indicator (cache hits and fast decodes).
pub const LOADING_DELAY_MS: u64 = 150;
/// Gallery grid side inset and the smallest gap between cards (logical px).
pub const GRID_INSET: f32 = 12.;
pub const GRID_MIN_GAP: f32 = 8.;
/// Logical pixels the pointer must travel before it shows a hidden toolbar (ignores jitter).
pub const TOOLBAR_DEAD_ZONE: f32 = 8.;
/// Logical size of one checkerboard cell behind transparent images.
pub const CHECKER_CELL: f32 = 12.;
/// How long a folder-edge or status pill stays up.
pub const EDGE_MS: u64 = 1200;
/// How long a toast stays up.
pub const TOAST_MS: u64 = 5000;
/// Maximum number of Jump to file results presented to the user.
pub const PALETTE_ROWS: usize = 12;

/// Sort choices with their display names (settings page and info overlay).
pub const SORTS: &[(SortBy, &str)] = &[
    (SortBy::Natural, "Name (natural)"),
    (SortBy::Name, "Name"),
    (SortBy::Modified, "Modified"),
    (SortBy::Created, "Created"),
    (SortBy::Size, "Size"),
    (SortBy::Random, "Random"),
];

/// Background opacity choices in percent (toolbar and floating Information).
pub const OPACITIES: &[(u8, &str)] = &[(100, "Opaque"), (90, "90%"), (80, "80%"), (70, "70%")];

pub const FULL_RES_DELAYS: &[(u64, &str)] = &[
    (0, "Only when zooming in"),
    (500, "After 0.5 s on an image"),
    (1000, "After 1 s on an image"),
    (2000, "After 2 s on an image"),
    (5000, "After 5 s on an image"),
];

pub const SIDES: &[(DockSide, &str)] = &[
    (DockSide::Right, "Right"),
    (DockSide::Left, "Left"),
    (DockSide::Top, "Top"),
    (DockSide::Bottom, "Bottom"),
];

pub const SIZES: &[(DisplaySize, &str)] = &[
    (DisplaySize::Shrink, "Fit (no upscale)"),
    (DisplaySize::Fit, "Fit"),
    (DisplaySize::FitWidth, "Fit width"),
    (DisplaySize::FitHeight, "Fit height"),
    (DisplaySize::Fill, "Fill"),
    (DisplaySize::Actual, "100%"),
];

/// Gallery columns and gap between cards: as many `tile`-wide cards as fit `width` with at
/// least `GRID_MIN_GAP` between them, the leftover width spread evenly into the gaps.
pub fn grid(width: f32, tile: f32) -> (usize, f32) {
    let avail = (width - 2. * GRID_INSET).max(tile);
    let cols = ((avail + GRID_MIN_GAP) / (tile + GRID_MIN_GAP))
        .floor()
        .max(1.) as usize;
    let gap = if cols > 1 {
        (avail - cols as f32 * tile) / (cols - 1) as f32
    } else {
        0.
    };
    (cols, gap)
}

/// The last path component of an entry name (entries are relative paths in recursive
/// folders and archives).
pub fn base_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

pub fn human_size(b: u64) -> String {
    match b {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.0} KB", b as f64 / 1024.),
        b => format!("{b} B"),
    }
}

/// `2026-12-08 15:27 EST`: minutes in the system time zone.
pub fn local_minutes(t: SystemTime) -> String {
    zoned_minutes(t, jiff::tz::TimeZone::system())
}

fn zoned_minutes(t: SystemTime, tz: jiff::tz::TimeZone) -> String {
    match jiff::Timestamp::try_from(t) {
        Ok(ts) => ts
            .to_zoned_datetime(tz)
            .strftime("%Y-%m-%d %H:%M %Z")
            .to_string(),
        // Outside jiff's range (year ±9999): nothing meaningful to show.
        Err(_) => "?".into(),
    }
}

/// Fuzzy match score against the normalized filename; contiguous and word-start hits win.
fn fuzzy_score(q: &str, s_l: &str, name_len: usize) -> Option<i64> {
    let mut score = 0i64;
    let mut last_end = None;
    let mut it = s_l.char_indices();
    for qc in q.chars() {
        loop {
            let (i, c) = it.next()?;
            if c == qc {
                score += 1;
                if last_end == Some(i) {
                    score += 5;
                }
                if i == 0 || matches!(s_l.as_bytes()[i - 1], b'/' | b'_' | b'-' | b' ' | b'.') {
                    score += 3;
                }
                last_end = Some(i + c.len_utf8());
                break;
            }
        }
    }
    // Contiguous substring hits beat scattered subsequence hits.
    if s_l.contains(q) {
        score += 50;
    }
    Some(score * 100 - name_len as i64)
}

/// A listing's case-folded names, shared by successive Jump to file queries.
pub struct SearchIndex(Vec<(String, usize)>);

impl SearchIndex {
    /// Normalize each name once, retaining its original length for ranking.
    pub fn new<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        Self(names.map(|n| (n.to_lowercase(), n.len())).collect())
    }

    /// At most [`PALETTE_ROWS`] matching indices, best first.
    pub fn matches(&self, query: &str) -> Vec<usize> {
        if query.is_empty() {
            return (0..self.0.len().min(PALETTE_ROWS)).collect();
        }
        let query = query.to_lowercase();
        let mut best = std::collections::BinaryHeap::with_capacity(PALETTE_ROWS);
        for (i, (name, len)) in self.0.iter().enumerate() {
            if let Some(score) = fuzzy_score(&query, name, *len) {
                let hit = (-score, i);
                if best.len() < PALETTE_ROWS {
                    best.push(hit);
                } else if let Some(mut worst) = best.peek_mut()
                    && hit < *worst
                {
                    *worst = hit;
                }
            }
        }
        best.into_sorted_vec().into_iter().map(|(_, i)| i).collect()
    }
}

/// Whether entry `idx` is within `ahead`/`behind` of `cur` in a listing of `n` (`wrap`: the
/// listing is circular). Pool jobs use it to drop speculative decodes the user moved away from.
pub fn in_window(
    cur: usize,
    idx: usize,
    n: usize,
    ahead: usize,
    behind: usize,
    wrap: bool,
) -> bool {
    if cur >= n || idx >= n {
        return false;
    }
    if idx >= cur {
        idx - cur <= ahead || wrap && n - (idx - cur) <= behind
    } else {
        cur - idx <= behind || wrap && n - (cur - idx) <= ahead
    }
}

/// Browsers treat animation frame delays under 20 ms as 100 ms; so do we.
pub fn frame_delay_ms(ms: u32) -> u64 {
    if ms < 20 { 100 } else { u64::from(ms) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn gallery_grid_fills_width() {
        // 1000 px: old 180 px pitch gave 5 columns and a ragged right edge.
        let (cols, gap) = grid(1000., 168.);
        assert_eq!(cols, 5);
        assert!((5. * 168. + 4. * gap + 24. - 1000.).abs() < 1e-3);
        assert_eq!(grid(1100., 168.).0, 6);
        assert_eq!(grid(100., 168.), (1, 0.));
        assert_eq!(base_name("a/b/c.jpg"), "c.jpg");
        assert_eq!(base_name("c.jpg"), "c.jpg");
    }

    #[test]
    fn fuzzy() {
        let names = ["ch02/001.jpg", "0a0b1.jpg", "a.jpg", "zz.png", "写真🌄.JPG"];
        let index = SearchIndex::new(names.into_iter());
        assert_eq!(index.matches("ch2"), [0]);
        assert_eq!(index.matches("zz"), [3]);
        assert_eq!(index.matches("001"), [0, 1]);
        assert_eq!(index.matches("写真🌄"), [4]);
        assert_eq!(index.matches("JPG"), [2, 1, 0, 4]);
        let many = ["image.jpg"; 256];
        assert_eq!(
            SearchIndex::new(many.into_iter()).matches("jpg"),
            (0..PALETTE_ROWS).collect::<Vec<_>>()
        );
    }

    #[test]
    fn dates_sizes_delays() {
        assert_eq!(
            zoned_minutes(
                UNIX_EPOCH + Duration::from_secs(1_796_761_622),
                jiff::tz::TimeZone::UTC
            ),
            "2026-12-08 20:27 UTC"
        );
        // Fixed offset: no dependency on the test machine's zoneinfo.
        let tz = jiff::tz::TimeZone::fixed(jiff::tz::offset(-5));
        assert!(
            zoned_minutes(UNIX_EPOCH + Duration::from_secs(1_796_761_622), tz)
                .starts_with("2026-12-08 15:27 ")
        );
        assert_eq!(human_size(1536), "2 KB");
        assert_eq!((frame_delay_ms(0), frame_delay_ms(40)), (100, 40));
    }

    #[test]
    fn prefetch_window_wraps() {
        assert!(in_window(0, 2, 10, 2, 1, true));
        assert!(!in_window(0, 3, 10, 2, 1, true));
        assert!(in_window(0, 9, 10, 2, 1, true));
        assert!(!in_window(0, 9, 10, 2, 1, false));
        assert!(!in_window(0, 8, 10, 2, 1, true));
        assert!(!in_window(0, 0, 0, 2, 1, true));
    }
}
