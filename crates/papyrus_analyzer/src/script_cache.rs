//! The texts of the scripts of large directories, kept in one file between runs.
//!
//! Opening a file costs far more than indexing it, above all on Windows, where
//! the virus scanner looks at each one: the first read of the 14,000 scripts of
//! the game takes 14 s, parsing them 0.1 s. So the server reads the texts from
//! one file, and opens only the scripts whose size or modification time changed.
//! The indexes themselves are not stored: building them is fast, and the format
//! of the cache does not follow theirs.
//!
//! There is one cache per indexed directory, so that projects importing the same
//! game scripts share it. A missing or damaged cache only means reading the
//! scripts again.

use std::{
    borrow::Cow,
    hash::{Hash as _, Hasher as _},
    io::{self, Write as _},
    ops::Range,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use stdx::num::to_u64;

/// Directories with fewer scripts are read fast enough.
pub(crate) const MIN_SCRIPTS: usize = 500;

/// Caches not used for this long are deleted.
const MAX_AGE: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// Starts the file; the number changes with the format.
const MAGIC: &[u8; 8] = b"PSCTEXT1";

/// The numbers before the path and the text of an entry: five `u64`.
const ENTRY_HEADER: usize = 40;

/// What tells that a file changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    /// Since the Unix epoch.
    modified: Duration,
    len: u64,
}

impl Stamp {
    /// Asks the file itself: the listing of its directory is out of date for
    /// hard links on Windows, which mod managers use.
    pub(crate) fn of(path: &Path) -> Option<Stamp> {
        let meta = std::fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(Stamp { modified, len: meta.len() })
    }
}

/// A script to save: its path, its [`Stamp`] from before it was read, its text.
pub(crate) type Entry<'a> = (&'a Path, Stamp, Cow<'a, str>);

/// A script of a loaded cache: its path and its text are ranges of the file.
struct Saved {
    path: Range<usize>,
    stamp: Stamp,
    text: Range<usize>,
}

/// The cache of a directory, as loaded: one allocation for all of the scripts.
#[derive(Default)]
pub(crate) struct ScriptCache {
    bytes: Vec<u8>,
    /// Sorted by path.
    entries: Vec<Saved>,
}

impl ScriptCache {
    /// Loads a cache; empty when there is none, or a damaged one.
    pub(crate) fn load(file: &Path) -> ScriptCache {
        let Ok(bytes) = std::fs::read(file) else { return ScriptCache::default() };
        let Some(entries) = parse(&bytes) else {
            log::warn!("ignoring the damaged cache {}", file.display());
            return ScriptCache::default();
        };
        // Used: not to be deleted by `prune`.
        if let Ok(f) = std::fs::File::options().write(true).open(file) {
            let _ = f.set_modified(SystemTime::now());
        }
        ScriptCache { bytes, entries }
    }

    /// The text of `path`, unless it changed since.
    pub(crate) fn get(&self, path: &Path, stamp: Stamp) -> Option<&str> {
        let path = path.to_str()?.as_bytes();
        let saved_path = |e: &Saved| self.bytes.get(e.path.clone()).unwrap_or_default();
        let i = self.entries.binary_search_by(|e| saved_path(e).cmp(path)).ok()?;
        let saved = self.entries.get(i).filter(|e| e.stamp == stamp)?;
        std::str::from_utf8(self.bytes.get(saved.text.clone())?).ok()
    }
}

/// Reads the entries of a cache file; `None` if it is damaged.
fn parse(bytes: &[u8]) -> Option<Vec<Saved>> {
    struct Reader<'a> {
        bytes: &'a [u8],
        at: usize,
    }
    impl Reader<'_> {
        fn range(&mut self, len: u64) -> Option<Range<usize>> {
            let end = self.at.checked_add(usize::try_from(len).ok()?)?;
            let range = self.at..end;
            self.bytes.get(range.clone())?;
            self.at = end;
            Some(range)
        }
        fn u64(&mut self) -> Option<u64> {
            let range = self.range(8)?;
            Some(u64::from_le_bytes(self.bytes.get(range)?.try_into().ok()?))
        }
    }

    let mut r = Reader { bytes, at: 0 };
    let magic = r.range(to_u64(MAGIC.len()))?;
    if bytes.get(magic)? != MAGIC {
        return None;
    }
    let count = r.u64()?;
    // A damaged count must not reserve more than the file can hold.
    let most = bytes.len() / ENTRY_HEADER;
    let mut entries = Vec::with_capacity(usize::try_from(count).ok()?.min(most));
    for _ in 0..count {
        let modified = Duration::new(r.u64()?, u32::try_from(r.u64()?).ok()?);
        let stamp = Stamp { modified, len: r.u64()? };
        let (path_len, text_len) = (r.u64()?, r.u64()?);
        let path = r.range(path_len)?;
        let text = r.range(text_len)?;
        entries.push(Saved { path, stamp, text });
    }
    // `save` sorts them.
    let sorted = entries.is_sorted_by_key(|e| bytes.get(e.path.clone()));
    (sorted && r.at == bytes.len()).then_some(entries)
}

/// Writes the cache `file`, replacing it at once: another server may read it.
pub(crate) fn save(file: &Path, entries: &[Entry<'_>]) -> io::Result<()> {
    let mut entries: Vec<_> =
        entries.iter().filter_map(|(p, stamp, text)| Some((p.to_str()?, stamp, text))).collect();
    // `ScriptCache::get` searches them by path.
    entries.sort_unstable_by_key(|(path, ..)| *path);
    let dir = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    // A restarted server may save while the old one still does.
    let temp = file.with_extension(format!("{}.tmp", std::process::id()));
    let written = (|| {
        let mut out = io::BufWriter::new(std::fs::File::create(&temp)?);
        out.write_all(MAGIC)?;
        out.write_all(&to_u64(entries.len()).to_le_bytes())?;
        for (path, stamp, text) in &entries {
            for n in [
                stamp.modified.as_secs(),
                u64::from(stamp.modified.subsec_nanos()),
                stamp.len,
                to_u64(path.len()),
                to_u64(text.len()),
            ] {
                out.write_all(&n.to_le_bytes())?;
            }
            out.write_all(path.as_bytes())?;
            out.write_all(text.as_bytes())?;
        }
        out.into_inner().map_err(io::IntoInnerError::into_error)?;
        std::fs::rename(&temp, file)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// The cache file of the indexed directory `dir`.
pub(crate) fn file_of(dir: &Path) -> Option<PathBuf> {
    let mut key = dir.to_str()?.replace('\\', "/");
    if cfg!(windows) {
        key = key.to_lowercase();
    }
    let mut hasher = rustc_hash::FxHasher::default();
    key.trim_end_matches('/').hash(&mut hasher);
    Some(cache_dir()?.join(format!("{:016x}.bin", hasher.finish())))
}

/// Where the user keeps caches, by platform.
pub(crate) fn cache_dir() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Caches"))
    } else {
        var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|h| h.join(".cache")))
    };
    Some(base?.join("papyrus_analyzer").join("scripts"))
}

/// The files of the cache directory `dir`: only ours, whatever else is there.
fn cache_files(dir: &Path) -> impl Iterator<Item = std::fs::DirEntry> {
    let entries = std::fs::read_dir(dir).ok().into_iter().flatten().flatten();
    entries.filter(|e| e.path().extension().is_some_and(|e| e == "bin" || e == "tmp"))
}

/// Deletes the caches of directories not indexed for [`MAX_AGE`].
pub(crate) fn prune() {
    let Some(dir) = cache_dir() else { return };
    for entry in cache_files(&dir) {
        let modified = entry.metadata().and_then(|m| m.modified()).ok();
        if modified.and_then(|m| m.elapsed().ok()).is_some_and(|age| age > MAX_AGE) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// What [`clean`] did.
#[derive(Debug, Default)]
pub(crate) struct Cleaned {
    pub(crate) files: usize,
    pub(crate) bytes: u64,
    pub(crate) errors: Vec<String>,
}

/// Deletes every cache of the cache directory `dir`.
pub(crate) fn clean(dir: &Path) -> Cleaned {
    let mut out = Cleaned::default();
    for entry in cache_files(dir) {
        let len = entry.metadata().map_or(0, |m| m.len());
        match std::fs::remove_file(entry.path()) {
            Ok(()) => {
                out.files = out.files.saturating_add(1);
                out.bytes = out.bytes.saturating_add(len);
            }
            Err(e) => out.errors.push(format!("{}: {e}", entry.path().display())),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of its own for a test, deleted at the end.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> TempDir {
            let dir = std::env::temp_dir()
                .join(format!("papyrus_script_cache-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn returns_unchanged_texts_only() {
        let dir = TempDir::new("roundtrip");
        let (a, b) = (dir.0.join("A.psc"), dir.0.join("日本語.psc"));
        std::fs::write(&a, "Scriptname A").unwrap();
        std::fs::write(&b, "").unwrap();
        let (sa, sb) = (Stamp::of(&a).unwrap(), Stamp::of(&b).unwrap());
        let file = dir.0.join("cache.bin");
        let entries = [(a.as_path(), sa, "Scriptname A".into()), (b.as_path(), sb, "".into())];
        save(&file, &entries).unwrap();
        // Replaces the existing one.
        save(&file, &entries).unwrap();

        let cache = ScriptCache::load(&file);
        assert_eq!(cache.get(&a, sa), Some("Scriptname A"));
        assert_eq!(cache.get(&b, sb), Some(""));
        assert_eq!(cache.get(&dir.0.join("C.psc"), sa), None);

        std::fs::write(&a, "Scriptname A extends B").unwrap();
        assert_eq!(cache.get(&a, Stamp::of(&a).unwrap()), None, "the size changed");
        let later = Stamp { modified: sa.modified + Duration::from_nanos(100), ..sa };
        assert_eq!(cache.get(&a, later), None, "the time changed");
    }

    #[test]
    fn cleans_only_the_caches() {
        let dir = TempDir::new("clean");
        for name in ["a.bin", "b.1.tmp", "notes.txt"] {
            std::fs::write(dir.0.join(name), "1234").unwrap();
        }
        let cleaned = clean(&dir.0);
        assert_eq!((cleaned.files, cleaned.bytes, cleaned.errors.len()), (2, 8, 0));
        assert!(dir.0.join("notes.txt").exists());
        assert_eq!(clean(&dir.0.join("missing")).files, 0);
    }

    #[test]
    fn ignores_damaged_files() {
        let dir = TempDir::new("damaged");
        let file = dir.0.join("cache.bin");
        assert!(ScriptCache::load(&file).entries.is_empty(), "missing");
        let stamp = Stamp { modified: Duration::from_secs(1), len: 3 };
        save(&file, &[(Path::new("a.psc"), stamp, "abc".into())]).unwrap();
        let bytes = std::fs::read(&file).unwrap();
        assert!(parse(&bytes).is_some());
        for len in 0..bytes.len() {
            assert!(parse(&bytes[..len]).is_none(), "cut at {len}");
        }
        // A huge length must not overflow.
        let mut huge = bytes.clone();
        huge[MAGIC.len() + 8 + 24..][..8].fill(0xFF);
        assert!(parse(&huge).is_none());
    }
}
