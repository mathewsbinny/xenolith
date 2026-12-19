//! Hashing for the checks: entries by SHA-1, files and sources by SHA-256 (format 2) or SHA-1 (format 1), all
//! streamed, and a memo of source hashes keyed by path, length and modification time (never part of a cache key).

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use xenolith_ledger::sha256::Sha256;

use crate::text::{Digest, HashAlgo};

/// The read size of the hashing loops.
pub const CHUNK: usize = 1 << 20;

/// SHA-1 of bytes, lower-case hex.
#[must_use]
pub fn sha1_hex(data: &[u8]) -> String {
    sha1_smol::Sha1::from(data).digest().to_string()
}

/// An incremental hasher of either algorithm.
#[derive(Clone)]
pub enum Hasher {
    /// SHA-1.
    Sha1(sha1_smol::Sha1),
    /// SHA-256.
    Sha256(Sha256),
}

impl Hasher {
    /// A new hasher.
    #[must_use]
    pub fn new(algo: HashAlgo) -> Self {
        match algo {
            HashAlgo::Sha1 => Self::Sha1(sha1_smol::Sha1::new()),
            HashAlgo::Sha256 => Self::Sha256(Sha256::default()),
        }
    }

    /// More bytes.
    pub fn update(&mut self, d: &[u8]) {
        match self {
            Self::Sha1(h) => h.update(d),
            Self::Sha256(h) => h.update(d),
        }
    }

    /// The digest.
    #[must_use]
    pub fn finish(self) -> Digest {
        match self {
            Self::Sha1(h) => Digest::new(HashAlgo::Sha1, &h.digest().to_string()),
            Self::Sha256(h) => Digest::new(HashAlgo::Sha256, &h.hexdigest()),
        }
    }
}

/// A writer that hashes and counts what passes through it.
pub struct HashingWriter<W: Write> {
    inner: W,
    hasher: Hasher,
    len: u64,
}

impl<W: Write> HashingWriter<W> {
    /// Wraps `inner`.
    pub fn new(inner: W, algo: HashAlgo) -> Self {
        Self {
            inner,
            hasher: Hasher::new(algo),
            len: 0,
        }
    }

    /// The writer back, the digest and the length of what was written.
    pub fn finish(self) -> (W, Digest, u64) {
        (self.inner, self.hasher.finish(), self.len)
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        let done = buf.get(..n).unwrap_or_default();
        self.hasher.update(done);
        self.len += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// A whole file's digest and length, streamed.
///
/// # Errors
/// The file cannot be read.
pub fn file_digest(path: &Path, algo: HashAlgo) -> Result<(Digest, u64), String> {
    let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut h = Hasher::new(algo);
    let mut buf = vec![0u8; CHUNK];
    let mut len = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        len += n as u64;
        h.update(buf.get(..n).unwrap_or_default());
    }
    Ok((h.finish(), len))
}

/// Source hashes already computed in this process, keyed by (path, length, modification time): a source that has not
/// changed is not read twice (ISK-2's rule: the memo only saves reading, it is never part of a key).
#[derive(Debug, Default)]
pub struct HashMemo {
    map: HashMap<(PathBuf, HashAlgo), (u64, Option<SystemTime>, Digest)>,
    /// Files actually hashed (memo misses).
    pub hashed: usize,
    /// Memo hits.
    pub hits: usize,
}

impl HashMemo {
    /// The file's digest, from the memo when its length and modification time are unchanged.
    ///
    /// # Errors
    /// The file cannot be read.
    pub fn digest(&mut self, path: &Path, algo: HashAlgo) -> Result<Digest, String> {
        let m = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let key = (path.to_path_buf(), algo);
        let mtime = m.modified().ok();
        if let Some((len, t, d)) = self.map.get(&key)
            && *len == m.len()
            && *t == mtime
            && mtime.is_some()
        {
            self.hits += 1;
            return Ok(d.clone());
        }
        let (d, len) = file_digest(path, algo)?;
        self.hashed += 1;
        self.map.insert(key, (len, mtime, d.clone()));
        Ok(d)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn known_digests() {
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        let mut w = HashingWriter::new(Vec::new(), HashAlgo::Sha256);
        w.write_all(b"ab").unwrap();
        w.write_all(b"c").unwrap();
        let (v, d, n) = w.finish();
        assert_eq!(v, b"abc");
        assert_eq!(n, 3);
        assert_eq!(
            d.hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    #[allow(clippy::many_single_char_names, reason = "a short test")]
    fn memo_reads_a_file_once_until_it_changes() {
        let d = std::env::temp_dir().join(format!("xrecipe-memo-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("a.bin");
        std::fs::write(&p, b"one").unwrap();
        let mut m = HashMemo::default();
        let a = m.digest(&p, HashAlgo::Sha256).unwrap();
        let b = m.digest(&p, HashAlgo::Sha256).unwrap();
        assert_eq!(a, b);
        assert_eq!((m.hashed, m.hits), (1, 1));
        std::fs::write(&p, b"other bytes").unwrap();
        let c = m.digest(&p, HashAlgo::Sha256).unwrap();
        assert_ne!(a, c);
        assert_eq!(m.hashed, 2);
        let _ = std::fs::remove_dir_all(&d);
    }
}
