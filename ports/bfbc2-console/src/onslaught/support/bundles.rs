//! The bundle reads and the pack the restored stages and their tools use (the suite's `bc2_gamefs::bundles`): the
//! same bytes and errors as [`fbrb::read_path_uncached`] / [`fbrb::entries_path`], and FbrbTool's pack written beside
//! its target and moved over it.
//!
//! A zipped payload is one gzip stream, so reading one entry decompresses the payload up to it. Stage 10 reads
//! thousands of partitions one by one from the stock level bundles; the suite had a payload cache for that, and so
//! does this: once [`set_cache_dir`] names a folder, a zipped bundle's payload is decompressed there once (keyed by
//! the bundle's path, size and time) and its entries are read from that stored copy. Without it, or when the copy
//! cannot be made or read, the read is [`fbrb::read_path_uncached`]'s.

use std::fs::{self, File};
use std::io::{self, BufWriter, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use frostbite_core::fbrb::{self, FbrbError, Header, PackError, PackResult, PackStats, Result};

static CACHE_DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

/// The folder of the payload cache (`None`: no cache). The driver puts it in its scratch root.
pub fn set_cache_dir(dir: Option<PathBuf>) {
    if let Ok(mut d) = CACHE_DIR.write() {
        *d = dir;
    }
}

fn cache_dir() -> Option<PathBuf> {
    CACHE_DIR.read().ok().and_then(|d| d.clone())
}

fn fnv64(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The stored copy of `path`'s zipped payload, made when missing (`None` when it cannot be).
fn stored_payload(dir: &Path, path: &Path, header: &Header) -> Option<PathBuf> {
    let meta = fs::metadata(path).ok()?;
    let time = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let key = format!("{}|{}|{time}", path.to_string_lossy().to_lowercase(), meta.len());
    let out = dir.join(format!("{:016x}.payload", fnv64(&key)));
    if out.is_file() {
        return Some(out);
    }
    super::guard::check(&out).ok()?;
    fs::create_dir_all(dir).ok()?;
    let tmp = dir.join(format!("{:016x}.{:?}.tmp", fnv64(&key), std::thread::current().id()).replace(['(', ')'], ""));
    let made = (|| -> Option<()> {
        let mut r = File::open(path).ok()?;
        r.seek(SeekFrom::Start(header.payload_start)).ok()?;
        let mut w = BufWriter::with_capacity(1 << 20, File::create(&tmp).ok()?);
        let mut member = fbrb::stream::Member::new();
        let mut buf = vec![0; fbrb::stream::CHUNK];
        let mut failed = false;
        loop {
            let n = fbrb::stream::read_full(&mut r, &mut buf).ok()?;
            if n == 0 {
                break;
            }
            member
                .feed(buf.get(..n)?, &mut |d: &[u8]| failed |= w.write_all(d).is_err())
                .ok()?;
            if failed {
                return None;
            }
            if member.done() {
                break;
            }
        }
        w.flush().ok()?;
        drop(w);
        if fs::rename(&tmp, &out).is_err() && !out.is_file() {
            return None;
        }
        Some(())
    })();
    let _ = fs::remove_file(&tmp);
    made.and(out.is_file().then_some(out))
}

/// [`fbrb::read`] of the named entries from the bundle at `path` (through the payload cache when it is on).
///
/// # Errors
/// As [`fbrb::read`].
pub fn read_path<S: AsRef<str>>(path: impl AsRef<Path>, names: &[S]) -> Result<Vec<Vec<u8>>> {
    let path = path.as_ref();
    let Some(dir) = cache_dir() else {
        return fbrb::read_path_uncached(path, names);
    };
    let header = fbrb::entries_path(path)?;
    if !header.zipped {
        return fbrb::read_path_uncached(path, names);
    }
    let by = header.names();
    let wanted = names
        .iter()
        .enumerate()
        .map(|(index, n)| {
            by.get(&n.as_ref().to_ascii_lowercase())
                .copied()
                .ok_or(FbrbError::MissingEntry { index })
        })
        .collect::<Result<Vec<_>>>()?;
    if let Some(stored) = stored_payload(&dir, path, &header) {
        let flat = Header {
            version: header.version,
            entries: Vec::new(),
            zipped: false,
            payload_len: None,
            payload_start: 0,
        };
        if let Ok(data) = File::open(&stored)
            .map_err(FbrbError::from)
            .and_then(|mut f| fbrb::read_payload(&mut f, &flat, &wanted))
        {
            return Ok(data);
        }
    }
    fbrb::read_path_uncached(path, names)
}

/// The header of the bundle at `path` (only the header is read).
///
/// # Errors
/// As [`fbrb::read_header`].
pub fn entries_path(path: impl AsRef<Path>) -> Result<Header> {
    fbrb::entries_path(path)
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> PackError + '_ {
    move |source| PackError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The bundle FbrbTool's `pack` makes of `dir`, written to `out` through a temporary file beside it (flushed, then
/// moved over `out`). Streamed: the payload is never held.
///
/// # Errors
/// As [`fbrb::pack_dir`], and [`PackError::Io`] when the bundle cannot be written (or `out` is outside the roots
/// the driver allows: [`super::guard`]).
pub fn pack_path(dir: impl AsRef<Path>, out: impl AsRef<Path>) -> PackResult<PackStats> {
    let out = out.as_ref();
    super::guard::check(out).map_err(io_err(out))?;
    let (manifest, rows) = fbrb::stream::dir_rows(dir.as_ref())?;
    let tmp = xenolith_ledger::atomic::temp_name(out);
    let written = File::create(&tmp)
        .map_err(io_err(out))
        .and_then(|f| {
            let mut w = BufWriter::with_capacity(1 << 20, f);
            let stats = fbrb::pack_rows_into(&manifest, &rows, &mut w, out)?;
            w.flush().map_err(io_err(out))?;
            w.get_ref().sync_all().map_err(io_err(out))?;
            Ok(stats)
        })
        .and_then(|stats| {
            xenolith_ledger::atomic::replace(&tmp, out)
                .map_err(io_err(out))
                .map(|()| stats)
        });
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}
