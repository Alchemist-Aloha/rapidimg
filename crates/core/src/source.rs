//! Virtual sources: directories and archives behave identically everywhere in the app.

use crate::config::SortBy;
use anyhow::{Context as _, Result, anyhow, bail};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaEntry {
    /// Path relative to the source root (archive-internal path for archives).
    pub name: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Birth time where the filesystem reports it (directories only).
    pub created: Option<SystemTime>,
}

pub trait MediaSource: Send + Sync {
    fn list_entries(&self) -> Result<Vec<MediaEntry>>;
    fn read_bytes(&self, entry: &MediaEntry) -> Result<Vec<u8>>;
    fn source_label(&self) -> String;
    /// The directory or archive file this source reads.
    fn location(&self) -> &Path;
    fn is_archive(&self) -> bool {
        false
    }
    /// Real on-disk file for an entry (only directories have one).
    fn file_path(&self, _entry: &MediaEntry) -> Option<PathBuf> {
        None
    }
}

const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "apng", "gif", "bmp", "tif", "tiff", "ico", "webp", "jxl",
    "avif", "heic", "heif", "hif", "qoi", "psd", "hdr", "svg", "svgz",
];
pub const RAW_EXTS: &[&str] = &[
    "raf", "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "rw2", "orf", "pef",
    "x3f", "srw", "rwl", "3fr", "fff", "iiq", "mos", "mef", "mrw", "erf", "kdc", "dcr", "raw",
    "dcs", "ari", "cap", "gpr",
];

fn ext_of(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub fn is_raw_name(name: &str) -> bool {
    RAW_EXTS.contains(&ext_of(name).as_str())
}

pub fn is_image_name(name: &str) -> bool {
    let e = ext_of(name);
    IMAGE_EXTS.contains(&e.as_str()) || RAW_EXTS.contains(&e.as_str())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveKind {
    Zip,
    Tar,
    TarGz,
    TarZst,
    TarXz,
    SevenZ,
    #[cfg_attr(not(feature = "unrar"), allow(dead_code))]
    Rar,
}

fn archive_kind(path: &Path) -> Option<ArchiveKind> {
    let n = path.file_name()?.to_str()?.to_ascii_lowercase();
    let k = if n.ends_with(".zip") || n.ends_with(".cbz") {
        ArchiveKind::Zip
    } else if n.ends_with(".tar") || n.ends_with(".cbt") {
        ArchiveKind::Tar
    } else if n.ends_with(".tar.gz") || n.ends_with(".tgz") {
        ArchiveKind::TarGz
    } else if n.ends_with(".tar.zst") || n.ends_with(".tzst") {
        ArchiveKind::TarZst
    } else if n.ends_with(".tar.xz") || n.ends_with(".txz") {
        ArchiveKind::TarXz
    } else if n.ends_with(".7z") || n.ends_with(".cb7") {
        ArchiveKind::SevenZ
    } else if cfg!(feature = "unrar") && (n.ends_with(".rar") || n.ends_with(".cbr")) {
        ArchiveKind::Rar
    } else {
        return None;
    };
    Some(k)
}

pub fn is_archive_path(path: &Path) -> bool {
    archive_kind(path).is_some()
}

pub fn sort_entries(v: &mut [MediaEntry], by: SortBy, descending: bool) {
    match by {
        SortBy::Natural => v.sort_by(|a, b| natord::compare_ignore_case(&a.name, &b.name)),
        SortBy::Name => v.sort_by(|a, b| a.name.cmp(&b.name)),
        SortBy::Modified => v.sort_by_key(|e| e.modified),
        // Archives and filesystems without birth time fall back to mtime.
        SortBy::Created => v.sort_by_key(|e| e.created.or(e.modified)),
        SortBy::Size => v.sort_by_key(|e| e.size),
        SortBy::Random => {
            // xorshift seeded from the clock: no need for a rand dependency.
            let mut s = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(1, |d| d.as_nanos() as u64)
                | 1;
            for i in (1..v.len()).rev() {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                v.swap(i, (s % (i as u64 + 1)) as usize);
            }
        }
    }
    if descending {
        v.reverse();
    }
}

// ---------------------------------------------------------------- directories

pub struct DirSource {
    dir: PathBuf,
}

impl DirSource {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }
}

impl MediaSource for DirSource {
    fn list_entries(&self) -> Result<Vec<MediaEntry>> {
        let mut out = Vec::new();
        for de in std::fs::read_dir(&self.dir)
            .with_context(|| format!("reading {}", self.dir.display()))?
        {
            let Ok(de) = de else { continue };
            let Ok(name) = de.file_name().into_string() else {
                continue;
            };
            if !is_image_name(&name) {
                continue;
            }
            let Ok(md) = std::fs::metadata(de.path()) else {
                continue;
            };
            if md.is_file() {
                out.push(MediaEntry {
                    name,
                    size: md.len(),
                    modified: md.modified().ok(),
                    created: md.created().ok(),
                });
            }
        }
        Ok(out)
    }

    fn read_bytes(&self, entry: &MediaEntry) -> Result<Vec<u8>> {
        let p = self.dir.join(&entry.name);
        std::fs::read(&p).with_context(|| format!("reading {}", p.display()))
    }

    fn source_label(&self) -> String {
        self.dir.file_name().map_or_else(
            || self.dir.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    }

    fn location(&self) -> &Path {
        &self.dir
    }

    fn file_path(&self, entry: &MediaEntry) -> Option<PathBuf> {
        Some(self.dir.join(&entry.name))
    }
}

// ---------------------------------------------------------------- archives

enum Backend {
    Zip(Mutex<zip::ZipArchive<BufReader<File>>>),
    /// Uncompressed tar: entry -> (data offset, size), read by seeking.
    Tar(Mutex<File>, HashMap<String, (u64, u64)>),
    /// Compressed tar streams have no random access, so image entries are kept in memory.
    /// shortcut: holds the whole decompressed image set in RAM; switch to an offset index
    /// over a seekable zstd/xz frame format if multi-GB compressed tars become common.
    TarMem(HashMap<String, Vec<u8>>),
    SevenZ(Box<SevenZ>),
    #[cfg(feature = "unrar")]
    Rar,
}

type PageMap = HashMap<String, Vec<u8>>;

/// Buffer for an archive entry whose header claims `size` bytes. Headers are untrusted: a lying
/// size must not become a huge allocation (an allocation failure aborts, it can't be caught),
/// so only up to 64 MiB is reserved and the read grows the rest.
fn entry_buf(size: u64) -> Vec<u8> {
    Vec::with_capacity(size.min(64 << 20) as usize)
}

struct SevenZ {
    archive: sevenz_rust2::Archive,
    file: Mutex<File>,
    /// Solid-block cache: the most recently decoded block's image entries.
    block: Mutex<Option<(usize, PageMap)>>,
}

pub struct ArchiveSource {
    path: PathBuf,
    entries: Vec<MediaEntry>,
    backend: Backend,
}

impl ArchiveSource {
    pub fn open(path: &Path) -> Result<Self> {
        let kind =
            archive_kind(path).ok_or_else(|| anyhow!("unsupported archive {}", path.display()))?;
        let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let mtime = file.metadata().ok().and_then(|m| m.modified().ok());
        let mut entries = Vec::new();
        let backend = match kind {
            ArchiveKind::Zip => {
                let mut z = zip::ZipArchive::new(BufReader::new(file))?;
                for i in 0..z.len() {
                    let f = z.by_index_raw(i)?;
                    let name = f.name()?.into_owned();
                    if f.is_file() && is_image_name(&name) {
                        entries.push(MediaEntry {
                            name,
                            size: f.size(),
                            modified: mtime,
                            created: None,
                        });
                    }
                }
                Backend::Zip(Mutex::new(z))
            }
            ArchiveKind::Tar => {
                let mut index = HashMap::new();
                let mut ar = tar::Archive::new(BufReader::new(file));
                for e in ar.entries()? {
                    let e = e?;
                    let name = e.path()?.to_string_lossy().into_owned();
                    if e.header().entry_type().is_file() && is_image_name(&name) {
                        index.insert(name.clone(), (e.raw_file_position(), e.size()));
                        entries.push(MediaEntry {
                            name,
                            size: e.size(),
                            modified: mtime,
                            created: None,
                        });
                    }
                }
                Backend::Tar(Mutex::new(File::open(path)?), index)
            }
            ArchiveKind::TarGz | ArchiveKind::TarZst | ArchiveKind::TarXz => {
                let r = BufReader::new(file);
                let stream: Box<dyn Read> = match kind {
                    ArchiveKind::TarGz => Box::new(flate2::read::MultiGzDecoder::new(r)),
                    ArchiveKind::TarZst => Box::new(zstd::Decoder::with_buffer(r)?),
                    _ => Box::new(xz2::read::XzDecoder::new(r)),
                };
                let mut map = HashMap::new();
                let mut ar = tar::Archive::new(stream);
                for e in ar.entries()? {
                    let mut e = e?;
                    let name = e.path()?.to_string_lossy().into_owned();
                    if e.header().entry_type().is_file() && is_image_name(&name) {
                        let mut buf = entry_buf(e.size());
                        e.read_to_end(&mut buf)?;
                        entries.push(MediaEntry {
                            name: name.clone(),
                            size: buf.len() as u64,
                            modified: mtime,
                            created: None,
                        });
                        map.insert(name, buf);
                    }
                }
                Backend::TarMem(map)
            }
            ArchiveKind::SevenZ => {
                let mut file = file;
                let archive =
                    sevenz_rust2::Archive::read(&mut file, &sevenz_rust2::Password::empty())?;
                for f in &archive.files {
                    if f.has_stream && !f.is_directory && is_image_name(&f.name) {
                        entries.push(MediaEntry {
                            name: f.name.clone(),
                            size: f.size,
                            modified: mtime,
                            created: None,
                        });
                    }
                }
                Backend::SevenZ(Box::new(SevenZ {
                    archive,
                    file: Mutex::new(file),
                    block: Mutex::new(None),
                }))
            }
            #[cfg(feature = "unrar")]
            ArchiveKind::Rar => {
                for h in unrar::Archive::new(path).open_for_listing()? {
                    let h = h?;
                    let name = h.filename.to_string_lossy().into_owned();
                    if h.is_file() && is_image_name(&name) {
                        entries.push(MediaEntry {
                            name,
                            size: h.unpacked_size,
                            modified: mtime,
                            created: None,
                        });
                    }
                }
                Backend::Rar
            }
            #[cfg(not(feature = "unrar"))]
            ArchiveKind::Rar => unreachable!("rar is only detected with the unrar feature"),
        };
        Ok(Self {
            path: path.to_path_buf(),
            entries,
            backend,
        })
    }
}

impl MediaSource for ArchiveSource {
    fn list_entries(&self) -> Result<Vec<MediaEntry>> {
        Ok(self.entries.clone())
    }

    fn read_bytes(&self, entry: &MediaEntry) -> Result<Vec<u8>> {
        match &self.backend {
            Backend::Zip(z) => {
                let mut z = z.lock().unwrap_or_else(|e| e.into_inner());
                let mut f = z.by_name(&entry.name)?;
                let mut buf = entry_buf(f.size());
                f.read_to_end(&mut buf)?;
                Ok(buf)
            }
            Backend::Tar(file, index) => {
                let &(off, len) = index
                    .get(&entry.name)
                    .ok_or_else(|| anyhow!("missing {}", entry.name))?;
                let mut f = file.lock().unwrap_or_else(|e| e.into_inner());
                f.seek(SeekFrom::Start(off))?;
                let mut buf = entry_buf(len);
                (&mut *f).take(len).read_to_end(&mut buf)?;
                if buf.len() as u64 != len {
                    bail!("{}: truncated archive entry", entry.name);
                }
                Ok(buf)
            }
            Backend::TarMem(map) => map
                .get(&entry.name)
                .cloned()
                .ok_or_else(|| anyhow!("missing {}", entry.name)),
            Backend::SevenZ(s) => s.read(&entry.name),
            #[cfg(feature = "unrar")]
            Backend::Rar => {
                let mut ar = unrar::Archive::new(&self.path).open_for_processing()?;
                while let Some(h) = ar.read_header()? {
                    if h.entry().filename.to_string_lossy() == entry.name {
                        return Ok(h.read()?.0);
                    }
                    ar = h.skip()?;
                }
                Err(anyhow!("missing {}", entry.name))
            }
        }
    }

    fn source_label(&self) -> String {
        self.path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }

    fn location(&self) -> &Path {
        &self.path
    }

    fn is_archive(&self) -> bool {
        true
    }
}

impl SevenZ {
    fn read(&self, name: &str) -> Result<Vec<u8>> {
        let fi = self
            .archive
            .files
            .iter()
            .position(|f| f.name == name)
            .ok_or_else(|| anyhow!("missing {name}"))?;
        let Some(block) = self
            .archive
            .stream_map
            .file_block_index
            .get(fi)
            .copied()
            .flatten()
        else {
            return Ok(Vec::new());
        };
        let mut cache = self.block.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((b, map)) = cache.as_ref()
            && *b == block
        {
            return map
                .get(name)
                .cloned()
                .ok_or_else(|| anyhow!("missing {name}"));
        }
        // Decode the whole solid block once; later pages from it come from memory.
        let mut map = HashMap::new();
        let pw = sevenz_rust2::Password::empty();
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        sevenz_rust2::BlockDecoder::new(1, block, &self.archive, &pw, &mut *file)
            .for_each_entries(&mut |e, r| {
                if e.has_stream && is_image_name(e.name()) {
                    let mut buf = entry_buf(e.size());
                    r.read_to_end(&mut buf)?;
                    map.insert(e.name().to_string(), buf);
                } else {
                    std::io::copy(r, &mut std::io::sink())?;
                }
                Ok(true)
            })?;
        let out = map
            .get(name)
            .cloned()
            .ok_or_else(|| anyhow!("missing {name}"));
        *cache = Some((block, map));
        out
    }
}

// ---------------------------------------------------------------- locations

/// A resolved source and its unsorted listing from the same scan.
pub struct Opened {
    pub source: std::sync::Arc<dyn MediaSource>,
    pub entries: Vec<MediaEntry>,
    /// Entry to show first (when an image file was given).
    pub select: Option<String>,
}

impl Opened {
    /// List an already-resolved source without resolving its path again.
    pub fn list(source: std::sync::Arc<dyn MediaSource>, select: Option<String>) -> Result<Self> {
        let entries = source.list_entries()?;
        Ok(Self {
            source,
            entries,
            select,
        })
    }
}

/// Open and list an image's directory, a directory, or an archive.
pub fn open_location(path: &Path, include_archives: bool) -> Result<Opened> {
    open_location_with(path, include_archives, false)
}

/// Open a neighbor without eagerly loading a streamed tar or decoding a solid archive.
pub fn preload_location(path: &Path, include_archives: bool) -> Result<Opened> {
    open_location_with(path, include_archives, true)
}

fn open_location_with(path: &Path, include_archives: bool, preload: bool) -> Result<Opened> {
    let path =
        std::fs::canonicalize(path).with_context(|| format!("{} not found", path.display()))?;
    if path.is_dir() {
        let src = DirSource::new(path);
        let entries = src.list_entries()?;
        // A folder holding only archives (e.g. a comic series) opens its first archive.
        if include_archives
            && entries.is_empty()
            && let Some(first) = child_containers(src.location(), include_archives)
                .into_iter()
                .find(|p| p.is_file())
        {
            return open_location_with(&first, include_archives, preload);
        }
        return Ok(Opened {
            source: std::sync::Arc::new(src),
            entries,
            select: None,
        });
    }
    if let Some(kind) = archive_kind(&path) {
        if preload && !matches!(kind, ArchiveKind::Zip | ArchiveKind::Tar) {
            bail!("{} requires opening on demand", path.display());
        }
        return Opened::list(std::sync::Arc::new(ArchiveSource::open(&path)?), None);
    }
    let dir = path
        .parent()
        .ok_or_else(|| anyhow!("no parent directory"))?
        .to_path_buf();
    let select = path.file_name().map(|n| n.to_string_lossy().into_owned());
    Opened::list(std::sync::Arc::new(DirSource::new(dir)), select)
}

fn has_images(dir: &Path, include_archives: bool) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| {
        rd.flatten().any(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            is_image_name(&n) || (include_archives && is_archive_path(Path::new(&*n)))
        })
    })
}

/// Sub-directories (and archives) of `dir` that hold images, in natural order.
fn child_containers(dir: &Path, include_archives: bool) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.retain(|p| {
        let hidden = p
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'));
        !hidden
            && ((p.is_dir() && has_images(p, include_archives))
                || (include_archives && p.is_file() && is_archive_path(p)))
    });
    v.sort_by(|a, b| natord::compare_ignore_case(&a.to_string_lossy(), &b.to_string_lossy()));
    v
}

/// A folder-tree node: a sub-directory, or an archive (always a leaf).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub path: PathBuf,
    pub archive: bool,
}

/// Non-hidden sub-directories of `dir`, and its archives when `include_archives`, in natural
/// order. Shared by the gallery folder tree and folder jumps so both use one order.
pub fn tree_children(dir: &Path, include_archives: bool) -> std::io::Result<Vec<Node>> {
    let mut v: Vec<Node> = std::fs::read_dir(dir)?
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| {
            let path = e.path();
            if path.is_dir() {
                Some(Node {
                    path,
                    archive: false,
                })
            } else if include_archives && is_archive_path(&path) && path.is_file() {
                Some(Node {
                    path,
                    archive: true,
                })
            } else {
                None
            }
        })
        .collect();
    v.sort_by(|a, b| {
        natord::compare_ignore_case(&a.path.to_string_lossy(), &b.path.to_string_lossy())
    });
    Ok(v)
}

/// Where folder jumps and the gallery tree stop climbing: the home directory for locations
/// inside it, otherwise the location's second-level ancestor (e.g. `/mnt/disk`).
pub fn tree_root(location: &Path) -> PathBuf {
    if let Some(home) = dirs::home_dir().filter(|h| location.starts_with(h)) {
        return home;
    }
    location
        .ancestors()
        .filter(|a| a.components().count() <= 3)
        .find(|a| a != &location)
        .unwrap_or(Path::new("/"))
        .to_path_buf()
}

/// Most directories one folder jump lists before giving up; bounds walks through large
/// image-less trees and symlink loops.
const JUMP_BUDGET: usize = 2048;

/// The next (`forward`) or previous folder or archive holding images, in the folder tree's
/// pre-order under `root`: a folder's own images come before its sub-folders and archives,
/// which are visited like folders.
pub fn neighbor_container(
    location: &Path,
    forward: bool,
    include_archives: bool,
    root: &Path,
) -> Option<PathBuf> {
    // Outside the root, walk only the location's own folder.
    let root = if location.starts_with(root) && location != root {
        root
    } else {
        location.parent()?
    };
    let mut budget = JUMP_BUDGET;
    // Once the budget is spent every folder looks empty, so the walk only climbs and ends.
    let mut kids = |dir: &Path| {
        if budget == 0 {
            return Vec::new();
        }
        budget -= 1;
        tree_children(dir, include_archives).unwrap_or_default()
    };
    let after = |sibs: Vec<Node>, cur: &Path, forward: bool| -> Option<Node> {
        let ord = |n: &Node| {
            natord::compare_ignore_case(&n.path.to_string_lossy(), &cur.to_string_lossy())
        };
        match (sibs.iter().position(|n| n.path == cur), forward) {
            (Some(i), true) => sibs.get(i + 1).cloned(),
            (Some(i), false) => i.checked_sub(1).map(|j| sibs[j].clone()),
            // The location vanished or is hidden: its place by name.
            (None, true) => sibs.into_iter().find(|n| ord(n).is_gt()),
            (None, false) => sibs.into_iter().rev().find(|n| ord(n).is_lt()),
        }
    };
    let mut node = Node {
        path: location.to_path_buf(),
        archive: is_archive_path(location) && location.is_file(),
    };
    loop {
        node = if forward {
            let first = if node.archive {
                None
            } else {
                kids(&node.path).into_iter().next()
            };
            match first {
                Some(n) => n,
                None => {
                    let mut cur = node.path.clone();
                    loop {
                        if cur == root {
                            return None;
                        }
                        let parent = cur.parent()?.to_path_buf();
                        if let Some(n) = after(kids(&parent), &cur, true) {
                            break n;
                        }
                        cur = parent;
                    }
                }
            }
        } else {
            if node.path == root {
                return None;
            }
            let parent = node.path.parent()?.to_path_buf();
            match after(kids(&parent), &node.path, false) {
                // The previous sibling's last descendant precedes us in pre-order.
                Some(mut n) => {
                    while !n.archive {
                        match kids(&n.path).pop() {
                            Some(c) => n = c,
                            None => break,
                        }
                    }
                    n
                }
                None => Node {
                    path: parent,
                    archive: false,
                },
            }
        };
        if node.archive || has_images(&node.path, false) {
            return Some(node.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rapidimg-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn natural_order() {
        let mut v: Vec<MediaEntry> = ["ch02/001.jpg", "ch01/010.jpg", "ch01/002.jpg"]
            .iter()
            .map(|n| MediaEntry {
                name: n.to_string(),
                size: 0,
                modified: None,
                created: None,
            })
            .collect();
        sort_entries(&mut v, SortBy::Natural, false);
        let names: Vec<_> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["ch01/002.jpg", "ch01/010.jpg", "ch02/001.jpg"]);
    }

    #[test]
    fn zip_and_tar_roundtrip() {
        let d = tmpdir("arch");
        let zp = d.join("a.cbz");
        let mut w = zip::ZipWriter::new(File::create(&zp).unwrap());
        for n in ["ch01/1.png", "ch01/notes.txt", "ch02/1.png"] {
            w.start_file(n, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(n.as_bytes()).unwrap();
        }
        w.finish().unwrap();
        let s = ArchiveSource::open(&zp).unwrap();
        let e = s.list_entries().unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(s.read_bytes(&e[1]).unwrap(), b"ch02/1.png");

        for (name, wrap) in [("b.tar", 0), ("b.tar.gz", 1), ("b.tar.zst", 2)] {
            let tp = d.join(name);
            let f = File::create(&tp).unwrap();
            let w: Box<dyn Write> = match wrap {
                0 => Box::new(f),
                1 => Box::new(flate2::write::GzEncoder::new(f, Default::default())),
                _ => Box::new(zstd::Encoder::new(f, 3).unwrap().auto_finish()),
            };
            let mut b = tar::Builder::new(w);
            let data = b"pixels";
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_cksum();
            b.append_data(&mut h, "x/01.jpg", &data[..]).unwrap();
            b.into_inner().unwrap().flush().unwrap();
            let s = ArchiveSource::open(&tp).unwrap();
            let e = s.list_entries().unwrap();
            assert_eq!(s.read_bytes(&e[0]).unwrap(), b"pixels", "{name}");
        }
    }

    #[test]
    fn lying_entry_size_is_an_error_not_an_abort() {
        // A tar.gz whose header claims 1 PiB for a 6-byte entry.
        let d = tmpdir("lying");
        let tp = d.join("lie.tar.gz");
        let mut gz = flate2::write::GzEncoder::new(File::create(&tp).unwrap(), Default::default());
        let mut h = tar::Header::new_gnu();
        h.set_path("x/01.jpg").unwrap();
        h.set_size(1 << 50);
        h.set_mode(0o644);
        h.set_cksum();
        gz.write_all(h.as_bytes()).unwrap();
        gz.write_all(b"pixels").unwrap();
        gz.finish().unwrap();
        assert!(ArchiveSource::open(&tp).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn opens_archive_only_directory_without_hiding_loose_images() {
        let dir = tmpdir("open-location");
        let archive = dir.join("book.cbz");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file("page.png", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"page").unwrap();
        zip.finish().unwrap();

        let opened = open_location(&dir, true).unwrap();
        assert!(opened.source.is_archive());
        assert_eq!(opened.entries[0].name, "page.png");
        assert!(open_location(&dir, false).unwrap().entries.is_empty());

        let image = dir.join("loose.png");
        std::fs::write(&image, b"loose").unwrap();
        let opened = open_location(&dir, true).unwrap();
        assert!(!opened.source.is_archive());
        assert_eq!(opened.entries[0].name, "loose.png");
        let selected = open_location(&image, true).unwrap();
        assert_eq!(selected.select.as_deref(), Some("loose.png"));
        assert_eq!(selected.entries, opened.entries);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn siblings() {
        let d = tmpdir("sib");
        for sub in ["a", "b", "c", "empty"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        for sub in ["a", "c"] {
            std::fs::write(d.join(sub).join("1.png"), b"").unwrap();
        }
        std::fs::write(d.join("b/readme.txt"), b"").unwrap();
        std::fs::write(d.join("z.cbz"), b"").unwrap();
        let next = |from: &str, fwd, ar| neighbor_container(&d.join(from), fwd, ar, &d);
        assert_eq!(next("a", true, false), Some(d.join("c")));
        assert_eq!(next("c", true, true), Some(d.join("z.cbz")));
        assert_eq!(next("c", false, true), Some(d.join("a")));
        assert_eq!(next("a", false, true), None);
        assert_eq!(next("z.cbz", true, true), None);

        // Archives and sub-folders inside a folder come right after the folder's own images,
        // and before its next sibling; going back returns through them to the folder.
        std::fs::create_dir_all(d.join("a/sub")).unwrap();
        std::fs::write(d.join("a/sub/1.png"), b"").unwrap();
        std::fs::write(d.join("a/vol.cbz"), b"").unwrap();
        assert_eq!(next("a", true, true), Some(d.join("a/sub")));
        assert_eq!(next("a/sub", true, true), Some(d.join("a/vol.cbz")));
        assert_eq!(next("a/vol.cbz", true, true), Some(d.join("c")));
        assert_eq!(next("c", false, true), Some(d.join("a/vol.cbz")));
        assert_eq!(next("a/sub", false, true), Some(d.join("a")));
        assert_eq!(next("a", true, false), Some(d.join("a/sub")));
        assert_eq!(next("a/sub", true, false), Some(d.join("c")));

        let kids = tree_children(&d, true).unwrap();
        let names: Vec<_> = kids
            .iter()
            .map(|n| (n.path.file_name().unwrap(), n.archive))
            .collect();
        assert_eq!(names.len(), 5);
        assert_eq!(names[4], (std::ffi::OsStr::new("z.cbz"), true));
        assert!(tree_children(&d, false).unwrap().iter().all(|n| !n.archive));
    }

    #[test]
    fn sevenz_solid_block() {
        let d = tmpdir("7z");
        let src = d.join("src");
        std::fs::create_dir_all(src.join("ch01")).unwrap();
        for n in ["ch01/1.png", "ch01/2.png", "ch01/notes.txt"] {
            std::fs::write(src.join(n), n.repeat(100)).unwrap();
        }
        let ar = d.join("book.cb7");
        sevenz_rust2::compress_to_path(&src, &ar).unwrap();
        let s = ArchiveSource::open(&ar).unwrap();
        let mut e = s.list_entries().unwrap();
        sort_entries(&mut e, SortBy::Natural, false);
        assert_eq!(e.len(), 2);
        // Second read is served from the cached solid block.
        assert_eq!(
            s.read_bytes(&e[0]).unwrap(),
            "ch01/1.png".repeat(100).as_bytes()
        );
        assert_eq!(
            s.read_bytes(&e[1]).unwrap(),
            "ch01/2.png".repeat(100).as_bytes()
        );
    }
}
