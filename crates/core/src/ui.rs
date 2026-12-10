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
/// Jump palette: matches kept, and rows shown.
pub const PALETTE_MATCHES: usize = 50;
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

/// `2026-12-08 20:27 UTC`, without a date-time dependency.
pub fn utc_minutes(t: SystemTime) -> String {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60
    )
}

/// Fuzzy match score of the lowercase query `q` against `s` (`None`: no match). Subsequence
/// match; consecutive and word-start hits score higher.
pub fn fuzzy_score(q: &str, s: &str) -> Option<i64> {
    if q.is_empty() {
        return Some(0);
    }
    let s_l = s.to_lowercase();
    let mut score = 0i64;
    let mut last: Option<usize> = None;
    let mut it = s_l.char_indices().peekable();
    for qc in q.chars() {
        loop {
            let (i, c) = it.next()?;
            if c == qc {
                score += 1;
                if last.is_some_and(|l| l + c.len_utf8() >= i) {
                    score += 5;
                }
                if i == 0 || matches!(s_l.as_bytes()[i - 1], b'/' | b'_' | b'-' | b' ' | b'.') {
                    score += 3;
                }
                last = Some(i);
                break;
            }
        }
    }
    // Contiguous substring hits beat scattered subsequence hits.
    if s_l.contains(q) {
        score += 50;
    }
    Some(score * 100 - s.len() as i64)
}

/// Entry indices matching the query `q`, best first, at most [`PALETTE_MATCHES`].
pub fn palette_matches<'a>(q: &str, names: impl Iterator<Item = &'a str>) -> Vec<usize> {
    let q = q.to_lowercase();
    let mut scored: Vec<(i64, usize)> = names
        .enumerate()
        .filter_map(|(i, n)| fuzzy_score(&q, n).map(|s| (s, i)))
        .collect();
    // Only the best are shown; a partial select avoids sorting every match.
    let key = |&(s, i): &(i64, usize)| (-s, i);
    if scored.len() > PALETTE_MATCHES {
        scored.select_nth_unstable_by_key(PALETTE_MATCHES - 1, key);
        scored.truncate(PALETTE_MATCHES);
    }
    scored.sort_unstable_by_key(key);
    scored.into_iter().map(|(_, i)| i).collect()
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
        assert!(fuzzy_score("ch2", "ch02/001.jpg").is_some());
        assert!(fuzzy_score("zz", "ch02/001.jpg").is_none());
        assert!(fuzzy_score("001", "ch02/001.jpg") > fuzzy_score("001", "0a0b1.jpg"));
        let names = ["b.jpg", "a.jpg", "zz.png"];
        assert_eq!(palette_matches("JPG", names.into_iter()), [0, 1]);
    }

    #[test]
    fn dates_sizes_delays() {
        assert_eq!(
            utc_minutes(UNIX_EPOCH + Duration::from_secs(1_796_761_622)),
            "2026-12-08 20:27 UTC"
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
