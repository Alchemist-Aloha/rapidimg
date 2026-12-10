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

/// List `source` again, sorted, and find `current` in it (index 0 if gone). Used after a
/// launch with `scan_pending`. Blocking: run it on the decode pool.
pub fn rescan(
    source: Arc<dyn MediaSource>,
    cfg: &Config,
    current: &str,
) -> anyhow::Result<(Vec<MediaEntry>, usize)> {
    let mut entries = source.list_entries()?;
    sort_listing(&mut entries, cfg);
    let idx = entries.iter().position(|e| e.name == current).unwrap_or(0);
    Ok((entries, idx))
}

/// Headless canary for packaged builds (`--decode-check`): real files through the real
/// decoders, no GPU or display. Reports one line per decode; false if any failed.
pub fn decode_check(paths: &[PathBuf], mut report: impl FnMut(String)) -> bool {
    let cfg = Config::default();
    let mut ok = true;
    let mut check = |label: String, bytes: &[u8], name: &str, report: &mut dyn FnMut(String)| {
        let mut wants = vec![Want::Fast];
        if source::is_raw_name(name) {
            wants.push(Want::Full);
        }
        for want in wants {
            let t = std::time::Instant::now();
            match decode::decode(bytes, name, want, &cfg, None, None) {
                Ok(d) if d.width > 0 && d.pixels.len() == (d.width * d.height * 4) as usize => {
                    report(format!(
                        "ok    {label}  {}x{}  {} frame(s)  {:?}  {} ms",
                        d.width,
                        d.height,
                        1 + d.more.len(),
                        d.stage,
                        t.elapsed().as_millis()
                    ))
                }
                Ok(_) => {
                    ok = false;
                    report(format!("FAIL  {label}  empty or malformed pixel buffer"));
                }
                Err(e) => {
                    ok = false;
                    report(format!("FAIL  {label}  {e:#}"));
                }
            }
        }
    };
    let mut failed = false;
    for p in paths {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if source::is_archive_path(p) {
            let entries = source::ArchiveSource::open(p).and_then(|a| Ok((a.list_entries()?, a)));
            match entries {
                Ok((entries, a)) if !entries.is_empty() => {
                    for e in entries {
                        match a.read_bytes(&e) {
                            Ok(b) => check(format!("{name}!{}", e.name), &b, &e.name, &mut report),
                            Err(err) => {
                                failed = true;
                                report(format!("FAIL  {name}!{}  {err:#}", e.name));
                            }
                        }
                    }
                }
                Ok(_) => {
                    failed = true;
                    report(format!("FAIL  {name}  no images in archive"));
                }
                Err(e) => {
                    failed = true;
                    report(format!("FAIL  {name}  {e:#}"));
                }
            }
        } else {
            match std::fs::read(p) {
                Ok(b) => check(name.clone(), &b, &name, &mut report),
                Err(e) => {
                    failed = true;
                    report(format!("FAIL  {name}  {e}"));
                }
            }
        }
    }
    ok && !failed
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_image_decodes_first_then_rescan_finds_it() {
        let dir = std::env::temp_dir().join(format!("rapidimg-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/pngsuite-rgb8.png"
        );
        for name in ["a.png", "b.png", "c.png"] {
            std::fs::copy(png, dir.join(name)).unwrap();
        }
        let cfg = Config::default();
        let i = prepare(&dir.join("b.png"), &cfg).unwrap();
        assert!(i.scan_pending);
        assert_eq!(i.entries.len(), 1);
        let d = i.image.unwrap().unwrap();
        assert_eq!((d.width, d.height, d.pixels.len()), (32, 32, 32 * 32 * 4));
        let (entries, idx) = rescan(i.source, &cfg, "b.png").unwrap();
        assert_eq!((entries.len(), entries[idx].name.as_str()), (3, "b.png"));
        // A folder lists and sorts up front and decodes its first entry.
        let f = prepare(&dir, &cfg).unwrap();
        assert!(!f.scan_pending);
        assert_eq!(f.entries.len(), 3);
        assert!(f.image.unwrap().is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
