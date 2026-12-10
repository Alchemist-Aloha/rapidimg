//! The launch path every frontend shares: resolve the CLI path to a source and decode the
//! first image, before any window exists. Also the per-entry decode with its timing log line
//! (`decoded … in N ms`, which `bench/` keys on) and the cache key format.

use crate::config::Config;
use crate::decode::{self, Decoded, Want};
use crate::source::{self, DirSource, MediaEntry, MediaSource};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Cache key of `name` in the source at `location`.
pub fn entry_key(location: &Path, name: &str) -> String {
    format!("{}\0{}", location.display(), name)
}

/// Sort a listing by the configured order.
pub fn sort_listing(entries: &mut [MediaEntry], cfg: &Config) {
    source::sort_entries(entries, cfg.general.sort_by, cfg.general.sort_descending);
}

/// For an image file (not an archive): its folder and its own entry, so it can be shown before
/// the folder scan. Blocking metadata calls.
pub fn priority_entry(path: &Path) -> Option<(PathBuf, MediaEntry)> {
    if !path.is_file() {
        return None;
    }
    let canon = std::fs::canonicalize(path)
        .inspect_err(|e| log::debug!("can't canonicalize {}: {e}", path.display()))
        .ok()?;
    if source::is_archive_path(&canon) {
        return None;
    }
    let name = canon.file_name()?.to_string_lossy().into_owned();
    let md = std::fs::metadata(&canon)
        .inspect_err(|e| log::debug!("no metadata for {}: {e}", canon.display()))
        .ok();
    let entry = MediaEntry {
        name,
        size: md.as_ref().map_or(0, |m| m.len()),
        modified: md.as_ref().and_then(|m| m.modified().ok()),
        created: md.and_then(|m| m.created().ok()),
    };
    Some((canon.parent().map(PathBuf::from).unwrap_or_default(), entry))
}

/// Read and decode one entry (RGBA). `Ok(None)` means a full RAW development was cancelled.
/// Logs the outcome. Blocking: run it on the decode pool.
pub fn decode_entry(
    src: &dyn MediaSource,
    entry: &MediaEntry,
    want: Want,
    cfg: &Config,
    cancel: Option<flashraw::CancelToken>,
    screen: Option<(u32, u32)>,
) -> Result<Option<Decoded>, String> {
    let t = std::time::Instant::now();
    let res = src
        .read_bytes(entry)
        .and_then(|b| decode::decode(&b, &entry.name, want, cfg, cancel, screen));
    match res {
        Ok(d) => {
            log::debug!(
                "decoded {} {}x{} {:?} in {} ms",
                entry.name,
                d.width,
                d.height,
                d.stage,
                t.elapsed().as_millis()
            );
            Ok(Some(d))
        }
        Err(e)
            if e.downcast_ref::<flashraw::Error>()
                .is_some_and(|e| matches!(e, flashraw::Error::Cancelled)) =>
        {
            log::debug!("cancelled full RAW development of {}", entry.name);
            Ok(None)
        }
        Err(e) => {
            log::warn!("decode failed: {}: {e:#}", entry.name);
            Err(format!("{}: {e:#}", entry.name))
        }
    }
}

/// What a frontend installs before its first frame.
pub struct Initial {
    pub source: Arc<dyn MediaSource>,
    /// The sorted listing, or only the opened file while `scan_pending`.
    pub entries: Vec<MediaEntry>,
    /// The first entry's decode (RGBA, source resolution), or its error.
    pub image: Option<Result<Decoded, String>>,
    /// The opened path was one image: list its folder (`source::Opened::list`) next.
    pub scan_pending: bool,
}

/// Resolve `path` (image, folder or archive) and decode its first image. Blocking: run it on
/// the decode pool while the frontend starts its window system.
pub fn prepare(path: &Path, cfg: &Config) -> anyhow::Result<Initial> {
    let (source, entries, scan_pending) = match priority_entry(path) {
        Some((dir, entry)) => (
            Arc::new(DirSource::new(dir)) as Arc<dyn MediaSource>,
            vec![entry],
            true,
        ),
        None => {
            let mut opened = source::open_location(path, cfg.general.include_archives)?;
            sort_listing(&mut opened.entries, cfg);
            (opened.source, opened.entries, false)
        }
    };
    let image = entries.first().map(|entry| {
        // shortcut: no window yet, so the first image decodes at source resolution; it is
        // still correct, just a larger texture. Persist the last screen size to shrink it too.
        decode_entry(source.as_ref(), entry, Want::Fast, cfg, None, None)
            .and_then(|d| d.ok_or_else(|| format!("{}: cancelled", entry.name)))
    });
    Ok(Initial {
        source,
        entries,
        image,
        scan_pending,
    })
}
