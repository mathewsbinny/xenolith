//! The player's Xbox 360 packages as recipe sources (round ONS-PORT-01b).
//!
//! - A **package set** pins, for a recipe set, which Xbox packages the player hands over and which inner files of
//!   them the recipes read: each package by its STFS header (title id, content type, content id, the display name),
//!   each inner file by `<package id>:<path inside>`, SHA-256 and length. It holds no bytes of the packages.
//! - [`identify`] reads a package file's header; [`XboxStore::extract`] takes the inner files the recipes name out of
//!   whatever the player gave (STFS package files, or folders the packages were extracted into), checks each against
//!   its pinned SHA-256 while it streams, and files it under its hash: `<store>/<sha256[..2]>/<sha256>`. A file whose
//!   hash differs is refused with the package and path named; nothing unchecked enters the store.
//! - A [`PortCache`] holds the outputs of a [`Porter`] (xenolith `port-fbrb`) keyed by the inner file's hash and the
//!   porter's id and stage versions, so a ported bundle is made once per input and converter revision.
//! - [`XboxSources`] resolves a recipe's `xbox` sources to the store and its `port` sources to the cache; every other
//!   kind to [`Roots`].
//!
//! Inner files are addressed by content, never the STFS container: two copies of one package differ in their
//! licence and signature blocks, and an extracted folder has no container at all.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use x360_containers::stfs;

use crate::assemble::{Roots, Sources};
use crate::hash::HashingWriter;
use crate::text::{Digest, HashAlgo, Recipe, Source, SourceKind};

/// The first line of a package-set file.
pub const SET_MAGIC: &str = "# xbox-set 1";

/// Lower-case hex of bytes.
fn hex(b: &[u8]) -> String {
    b.iter().fold(String::with_capacity(b.len() * 2), |mut s, x| {
        use std::fmt::Write as _;
        let _ = write!(s, "{x:02x}");
        s
    })
}

/// What a package file's STFS header says (the values Setup identifies a package by).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageInfo {
    /// `LIVE`, `PIRS` or `CON `.
    pub magic: String,
    /// The title id, 8 upper-case hex digits (`454108A8`).
    pub title_id: String,
    /// The content type, 8 upper-case hex digits (`00000002` Marketplace content, `000B0000` a title update).
    pub content_type: String,
    /// The content id: the SHA-1 of the header's signed part, 40 lower-case hex digits. It changes with any byte of
    /// the package's contents (the header carries the top hash table's hash), and not with the licence or signature
    /// blocks: one id is one revision of the package's files.
    pub content_id: String,
    /// The media id, 8 upper-case hex digits.
    pub media_id: String,
    /// The version and base version (a title update's).
    pub version: u32,
    /// The base version.
    pub base_version: u32,
    /// The display name.
    pub display_name: String,
    /// The title's name.
    pub title_name: String,
    /// The package file's length.
    pub len: u64,
    /// The number of files (not folders) in it.
    pub files: usize,
}

/// Reads a package file's header and file table.
///
/// # Errors
/// The file cannot be read or is not an STFS package.
pub fn identify(path: &Path) -> Result<(PackageInfo, Vec<stfs::Entry>), String> {
    open_package(path).map(|(i, _, e)| (i, e))
}

fn open_package(path: &Path) -> Result<(PackageInfo, stfs::Header, Vec<stfs::Entry>), String> {
    let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let len = f.metadata().map_err(|e| format!("{}: {e}", path.display()))?.len();
    let pkg = stfs::Package::open(BufReader::new(f)).map_err(|e| format!("{}: {e}", path.display()))?;
    let h = &pkg.header;
    if !matches!(h.magic.as_slice(), b"LIVE" | b"PIRS" | b"CON ") {
        return Err(format!(
            "{}: not an Xbox 360 package (no LIVE / PIRS / CON magic)",
            path.display()
        ));
    }
    let info = PackageInfo {
        magic: String::from_utf8_lossy(&h.magic).into_owned(),
        title_id: format!("{:08X}", h.title_id),
        content_type: format!("{:08X}", h.content_type),
        content_id: hex(&h.content_id),
        media_id: format!("{:08X}", h.media_id),
        version: h.version,
        base_version: h.base_version,
        display_name: h.name.clone(),
        title_name: h.title_name.clone(),
        len,
        files: pkg.entries.iter().filter(|e| !e.dir).count(),
    };
    Ok((info, pkg.header, pkg.entries))
}

/// One package of a set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedPackage {
    /// The id recipes use (`454108A800000003`: the file name the console stores it under).
    pub id: String,
    /// Title id, content type and content id as [`PackageInfo`] gives them.
    pub title_id: String,
    /// The content type.
    pub content_type: String,
    /// The content id (the revision).
    pub content_id: String,
    /// The package file's length (shown to the player; not checked: a copy with other licence blocks is the same
    /// revision).
    pub len: u64,
    /// The display name (shown to the player).
    pub display_name: String,
}

/// One inner file of a set.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PinnedFile {
    /// The package id.
    pub package: String,
    /// The path inside the package, `/`-separated, as the package's file table spells it.
    pub path: String,
    /// Its SHA-256.
    pub sha256: Digest,
    /// Its length.
    pub len: u64,
}

impl PinnedFile {
    /// `<package>:<path>`, an `xbox` source's path.
    #[must_use]
    pub fn source_path(&self) -> String {
        format!("{}:{}", self.package, self.path)
    }
}

/// A package set: the packages and the inner files a recipe set reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageSet {
    /// The set's id.
    pub id: String,
    /// Its packages, in file order.
    pub packages: Vec<PinnedPackage>,
    /// Its inner files, in file order.
    pub files: Vec<PinnedFile>,
}

fn upper_hex(s: &str, n: usize, what: &str) -> Result<String, String> {
    if s.len() != n || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{what} `{s}`: {n} hex digits"));
    }
    Ok(s.to_ascii_uppercase())
}

impl PackageSet {
    /// The package of this id.
    #[must_use]
    pub fn package(&self, id: &str) -> Option<&PinnedPackage> {
        self.packages.iter().find(|p| p.id.eq_ignore_ascii_case(id))
    }

    /// The pinned file at `<package>:<path>` (the path matched without case).
    #[must_use]
    pub fn file(&self, source_path: &str) -> Option<&PinnedFile> {
        let (pkg, path) = source_path.split_once(':')?;
        self.files
            .iter()
            .find(|f| f.package.eq_ignore_ascii_case(pkg) && f.path.eq_ignore_ascii_case(path))
    }

    /// The text form:
    ///
    /// ```text
    /// # xbox-set 1
    /// set <id>
    /// package <id> <title id> <content type> <content id> <length> <display name ...>
    /// file <package id>:<path> sha256:<hex> <length>
    /// ```
    #[must_use]
    pub fn to_text(&self) -> String {
        use std::fmt::Write as _;
        let mut s = format!("{SET_MAGIC}\nset {}\n", self.id);
        for p in &self.packages {
            let _ = writeln!(
                s,
                "package {} {} {} {} {} {}",
                p.id, p.title_id, p.content_type, p.content_id, p.len, p.display_name
            );
        }
        for f in &self.files {
            let _ = writeln!(s, "file {} {} {}", f.source_path(), f.sha256.text(), f.len);
        }
        s
    }

    /// Reads the text form (blank lines and `#` comments after the first line are skipped).
    ///
    /// # Errors
    /// The line (1-based) and what is wrong with it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines().enumerate();
        match lines.next() {
            Some((_, l)) if l.trim_end() == SET_MAGIC => {}
            _ => return Err(format!("line 1: not `{SET_MAGIC}`")),
        }
        let mut set = Self::default();
        for (i, raw) in lines {
            let n = i + 1;
            let l = raw.trim_end();
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            let err = |m: String| format!("line {n}: {m}");
            let (head, rest) = l.split_once(' ').unwrap_or((l, ""));
            match head {
                "set" if set.id.is_empty() && !rest.is_empty() && !rest.contains(' ') => rest.clone_into(&mut set.id),
                "package" => {
                    let t: Vec<&str> = rest.splitn(6, ' ').collect();
                    let [id, title, typ, cid, len, name] = t.as_slice() else {
                        return Err(err(
                            "package <id> <title id> <content type> <content id> <length> <name>".into(),
                        ));
                    };
                    let id = upper_hex(id, 16, "package id").map_err(err)?;
                    if set.package(&id).is_some() {
                        return Err(err(format!("package {id} twice")));
                    }
                    set.packages.push(PinnedPackage {
                        id,
                        title_id: upper_hex(title, 8, "title id").map_err(err)?,
                        content_type: upper_hex(typ, 8, "content type").map_err(err)?,
                        content_id: upper_hex(cid, 40, "content id").map_err(err)?.to_ascii_lowercase(),
                        len: len.parse().map_err(|_| err(format!("length `{len}`")))?,
                        display_name: (*name).to_owned(),
                    });
                }
                "file" => {
                    let t: Vec<&str> = rest.split(' ').collect();
                    let [sp, h, len] = t.as_slice() else {
                        return Err(err("file <package>:<path> sha256:<hex> <length>".into()));
                    };
                    let (pkg, path) = sp
                        .split_once(':')
                        .ok_or_else(|| err(format!("`{sp}`: <package>:<path>")))?;
                    let pkg = upper_hex(pkg, 16, "package id").map_err(err)?;
                    if set.package(&pkg).is_none() {
                        return Err(err(format!("file of package {pkg}, which no earlier line pins")));
                    }
                    crate::text::check_rel_path(path).map_err(err)?;
                    let sha256 = Digest::parse(h).map_err(err)?;
                    if sha256.algo != HashAlgo::Sha256 {
                        return Err(err("an inner file is named by SHA-256".into()));
                    }
                    if set.file(sp).is_some() {
                        return Err(err(format!("file {sp} twice")));
                    }
                    set.files.push(PinnedFile {
                        package: pkg,
                        path: (*path).to_owned(),
                        sha256,
                        len: len.parse().map_err(|_| err(format!("length `{len}`")))?,
                    });
                }
                _ => return Err(err(format!("`{l}`"))),
            }
        }
        if set.id.is_empty() {
            return Err("no `set <id>` line".into());
        }
        Ok(set)
    }
}

/// One input the player gave: a package file, or a folder a package was extracted into.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant, reason = "a handful of inputs per run")]
pub enum Input {
    /// An STFS package file and its header.
    Package {
        /// The file.
        path: PathBuf,
        /// What its header says.
        info: PackageInfo,
        /// Its header.
        header: stfs::Header,
        /// Its file table.
        entries: Vec<stfs::Entry>,
    },
    /// A folder holding a package's files (its root: the folder `levels/`, `ai/` ... are in).
    Folder(PathBuf),
}

impl Input {
    /// Reads a path the player gave: a file is read as a package, a folder taken as extracted files.
    ///
    /// # Errors
    /// A missing path, or a file that is not a package.
    pub fn open(path: &Path) -> Result<Self, String> {
        if path.is_dir() {
            return Ok(Self::Folder(path.to_path_buf()));
        }
        if !path.is_file() {
            return Err(format!("{}: no such file or folder", path.display()));
        }
        let (info, header, entries) = open_package(path)?;
        Ok(Self::Package {
            path: path.to_path_buf(),
            info,
            header,
            entries,
        })
    }

    /// The path the player gave.
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::Package { path, .. } | Self::Folder(path) => path,
        }
    }
}

/// `rel` (`/`-separated, matched without case) under `root`, as it is on disk.
fn find_in_folder(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut at = root.to_path_buf();
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        let exact = at.join(part);
        at = if exact.exists() {
            exact
        } else {
            fs::read_dir(&at)
                .ok()?
                .filter_map(Result::ok)
                .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(part))?
                .path()
        };
    }
    at.is_file().then_some(at)
}

/// Why a pinned file could not be taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// `<package>:<path>` (empty for a package-level refusal).
    pub file: String,
    /// The package id.
    pub package: String,
    /// What is wrong, in words for the player.
    pub what: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.file.is_empty() {
            write!(f, "{}: {}", self.package, self.what)
        } else {
            write!(f, "{}: {}", self.file, self.what)
        }
    }
}

/// What [`XboxStore::extract`] did.
#[derive(Debug, Default, Clone)]
pub struct ExtractReport {
    /// Files already in the store (their length matched; their hash was checked when they were filed).
    pub kept: usize,
    /// Files taken out of a package file.
    pub from_package: usize,
    /// Files taken from a folder.
    pub from_folder: usize,
    /// Bytes written to the store.
    pub bytes: u64,
    /// The inputs matched to each pinned package: (package id, input path).
    pub matched: Vec<(String, PathBuf)>,
    /// Package files given that belong to no pinned package (another title, or another revision), with the reason.
    pub unknown: Vec<(PathBuf, String)>,
    /// The files that could not be taken.
    pub refused: Vec<Refusal>,
}

impl ExtractReport {
    /// Whether every wanted file is in the store.
    #[must_use]
    pub fn ok(&self) -> bool {
        self.refused.is_empty()
    }
}

/// The content-addressed store of the inner files: `<root>/<sha256[..2]>/<sha256>`.
#[derive(Debug, Clone)]
pub struct XboxStore {
    /// The store folder.
    pub root: PathBuf,
}

impl XboxStore {
    /// A store at `root` (made when the first file is filed).
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    /// The file of an inner file by its hash.
    #[must_use]
    pub fn path_of(&self, sha256: &Digest) -> PathBuf {
        let h = &sha256.hex;
        self.root.join(h.get(..2).unwrap_or("00")).join(h)
    }

    /// Files `wanted` (pinned files of `set`) into the store from `inputs`, each checked against its SHA-256 and
    /// length as it streams; a file already in the store with its length is kept. Each package file is matched to a
    /// pinned package by its title id, content type and content id; a folder may serve any package's files (each is
    /// checked by its hash all the same).
    ///
    /// # Errors
    /// Only for what is not a check (the store cannot be written); every failed check is in
    /// [`ExtractReport::refused`].
    #[allow(clippy::too_many_lines, reason = "matching, then one loop over the wanted files")]
    pub fn extract(&self, set: &PackageSet, inputs: &[Input], wanted: &[PinnedFile]) -> Result<ExtractReport, String> {
        let mut rep = ExtractReport::default();
        // which inputs serve which package
        let mut by_pkg: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut folders = Vec::new();
        for (i, inp) in inputs.iter().enumerate() {
            match inp {
                Input::Folder(_) => folders.push(i),
                Input::Package { path, info, .. } => {
                    let same = set.packages.iter().find(|p| {
                        p.title_id == info.title_id
                            && p.content_type == info.content_type
                            && p.content_id == info.content_id
                    });
                    if let Some(p) = same {
                        by_pkg.entry(p.id.clone()).or_default().push(i);
                        rep.matched.push((p.id.clone(), path.clone()));
                    } else {
                        let like = set.packages.iter().find(|p| {
                            p.title_id == info.title_id
                                && p.content_type == info.content_type
                                && p.display_name == info.display_name
                        });
                        let why = if let Some(p) = like {
                            format!(
                                "package {} (\"{}\") is revision {}; this set needs {}",
                                p.id, info.display_name, info.content_id, p.content_id
                            )
                        } else {
                            let needed: Vec<String> = set
                                .packages
                                .iter()
                                .map(|p| format!("{} \"{}\"", p.id, p.display_name))
                                .collect();
                            format!(
                                "\"{}\" (title {}, type {}, content {}) is not a package this set reads; it reads {}",
                                info.display_name,
                                info.title_id,
                                info.content_type,
                                info.content_id,
                                needed.join(", ")
                            )
                        };
                        rep.unknown.push((path.clone(), why));
                    }
                }
            }
        }
        for f in wanted {
            let dst = self.path_of(&f.sha256);
            if fs::metadata(&dst).is_ok_and(|m| m.is_file() && m.len() == f.len) {
                rep.kept += 1;
                continue;
            }
            let mut tried: Vec<String> = Vec::new();
            let mut done = false;
            for &i in by_pkg.get(&f.package).map_or(&[][..], Vec::as_slice) {
                let Some(Input::Package {
                    path, header, entries, ..
                }) = inputs.get(i)
                else {
                    continue;
                };
                let Some(e) = entries
                    .iter()
                    .find(|e| !e.dir && String::from_utf8_lossy(&e.path).eq_ignore_ascii_case(&f.path))
                else {
                    tried.push(format!("{}: no such file", path.display()));
                    continue;
                };
                let e = e.clone();
                let r = self.file_checked(f, &dst, |w| {
                    let file = File::open(path).map_err(|x| format!("{}: {x}", path.display()))?;
                    let mut p = stfs::Package::from_header(BufReader::new(file), header.clone());
                    p.read_entry_to(&e, w)
                        .map_err(|x| format!("{}: {}: {x}", path.display(), f.path))?;
                    Ok(())
                })?;
                match r {
                    Ok(n) => {
                        rep.from_package += 1;
                        rep.bytes += n;
                        done = true;
                        break;
                    }
                    Err(why) => tried.push(format!("{}: {why}", path.display())),
                }
            }
            if !done {
                for &i in &folders {
                    let Some(root) = inputs.get(i).map(Input::path) else {
                        continue;
                    };
                    let Some(src) = find_in_folder(root, &f.path) else {
                        continue;
                    };
                    let r = self.file_checked(f, &dst, |w| {
                        let mut file = File::open(&src).map_err(|x| format!("{}: {x}", src.display()))?;
                        std::io::copy(&mut file, w).map_err(|x| format!("{}: {x}", src.display()))?;
                        Ok(())
                    })?;
                    match r {
                        Ok(n) => {
                            rep.from_folder += 1;
                            rep.bytes += n;
                            done = true;
                            break;
                        }
                        Err(why) => tried.push(format!("{}: {why}", src.display())),
                    }
                }
            }
            if !done {
                let pkg = set.package(&f.package);
                let what = if tried.is_empty() {
                    match pkg {
                        Some(p) => format!(
                            "not found: give package {} (\"{}\", content id {}) or a folder it was extracted into",
                            p.id, p.display_name, p.content_id
                        ),
                        None => format!("package {} is not pinned by set {}", f.package, set.id),
                    }
                } else {
                    tried.join("; ")
                };
                rep.refused.push(Refusal {
                    file: f.source_path(),
                    package: f.package.clone(),
                    what,
                });
            }
        }
        Ok(rep)
    }

    /// Writes one file through `fill` to `<dst>.part<pid>`, hashing it; renames it to `dst` when its SHA-256 and length
    /// are `f`'s. `Ok(Err(why))` for a mismatch or a read error of the input (the next input is tried), `Err` when
    /// the store cannot be written.
    fn file_checked(
        &self,
        f: &PinnedFile,
        dst: &Path,
        fill: impl FnOnce(&mut dyn Write) -> Result<(), String>,
    ) -> Result<Result<u64, String>, String> {
        let dir = dst.parent().unwrap_or(&self.root);
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let part = part_path(dst);
        let out = File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        let mut w = HashingWriter::new(BufWriter::new(out), HashAlgo::Sha256);
        let filled = fill(&mut w);
        let (buf, digest, len) = w.finish();
        let flushed = buf
            .into_inner()
            .map_err(|e| e.to_string())
            .and_then(|f| f.sync_all().map_err(|e| e.to_string()));
        if let Err(e) = filled {
            let _ = fs::remove_file(&part);
            return Ok(Err(e));
        }
        if let Err(e) = flushed {
            let _ = fs::remove_file(&part);
            return Err(format!("{}: {e}", part.display()));
        }
        if digest != f.sha256 || len != f.len {
            let _ = fs::remove_file(&part);
            return Ok(Err(format!(
                "{} {len} bytes, the set needs {} {} bytes (another revision?)",
                digest.text(),
                f.sha256.text(),
                f.len
            )));
        }
        fs::rename(&part, dst).map_err(|e| format!("{}: {e}", dst.display()))?;
        Ok(Ok(len))
    }
}

/// The temporary file `path` is written to before its hash is checked: `<path>.part<pid>`, so two processes filling
/// one store do not write into each other's file.
fn part_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(format!(".part{}", std::process::id()));
    PathBuf::from(s)
}

/// Converts one source file into another (xenolith `port-fbrb` of an Xbox bundle).
pub trait Porter {
    /// The converter's id (`port-fbrb bfbc2 x360`).
    fn id(&self) -> &str;

    /// What else the output depends on: the versions of the stages the converter runs, `id=version` joined by
    /// spaces in a fixed order. A stage bump that changes output changes this, so a cached output is not reused.
    fn versions(&self) -> &str;

    /// Converts `input` and writes the output to `out`.
    ///
    /// # Errors
    /// What stopped the conversion.
    fn port(&self, input: &Path, out: &mut dyn Write) -> Result<(), String>;
}

/// A cache of a [`Porter`]'s outputs: `<root>/<key[..2]>/<key>` (the output) and `<key>.txt` (what it was made from:
/// porter id, versions, input hash, output hash and length).
#[derive(Debug, Clone)]
pub struct PortCache {
    /// The cache folder.
    pub root: PathBuf,
}

/// One output of [`PortCache::ensure`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ported {
    /// The cached output.
    pub path: PathBuf,
    /// Its SHA-256 and length.
    pub sha256: Digest,
    /// Its length.
    pub len: u64,
    /// Whether it was in the cache already.
    pub hit: bool,
}

impl PortCache {
    /// A cache at `root`.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    /// The cache key of `input` (an inner file's SHA-256) through `porter`: the SHA-256 of the cache format, the
    /// porter's id and versions and the input hash.
    #[must_use]
    pub fn key(porter: &dyn Porter, input: &Digest) -> String {
        let mut h = xenolith_ledger::sha256::Sha256::default();
        h.update(
            format!(
                "xenolith port cache 1\n{}\n{}\n{}\n",
                porter.id(),
                porter.versions(),
                input.text()
            )
            .as_bytes(),
        );
        h.hexdigest()
    }

    /// The output's file for `input` through `porter` (whether or not it is made yet).
    #[must_use]
    pub fn path(&self, porter: &dyn Porter, input: &Digest) -> PathBuf {
        let k = Self::key(porter, input);
        self.root.join(k.get(..2).unwrap_or("00")).join(k)
    }

    /// The output for `input_file` (whose SHA-256 is `input`): from the cache when its record names the same key
    /// and the file's length matches the record, else made through `porter` into `<key>.part<pid>`, hashed on the way,
    /// and renamed into place with its record.
    ///
    /// # Errors
    /// The porter's error, or the cache cannot be written.
    pub fn ensure(&self, porter: &dyn Porter, input_file: &Path, input: &Digest) -> Result<Ported, String> {
        let path = self.path(porter, input);
        let rec = path.with_extension("txt");
        if let Some((sha256, len)) = Self::record(&rec, porter, input)
            && fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == len)
        {
            return Ok(Ported {
                path,
                sha256,
                len,
                hit: true,
            });
        }
        let dir = path.parent().unwrap_or(&self.root);
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let part = part_path(&path);
        let out = File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        let mut w = HashingWriter::new(BufWriter::new(out), HashAlgo::Sha256);
        let made = porter.port(input_file, &mut w);
        let (buf, sha256, len) = w.finish();
        let flushed = buf
            .into_inner()
            .map_err(|e| e.to_string())
            .and_then(|f| f.sync_all().map_err(|e| e.to_string()));
        if let Err(e) = made.and(flushed) {
            let _ = fs::remove_file(&part);
            return Err(format!("{} of {}: {e}", porter.id(), input_file.display()));
        }
        let _ = fs::remove_file(&rec);
        fs::rename(&part, &path).map_err(|e| format!("{}: {e}", path.display()))?;
        fs::write(
            &rec,
            format!(
                "porter {}\nversions {}\ninput {}\noutput {} {len}\n",
                porter.id(),
                porter.versions(),
                input.text(),
                sha256.text()
            ),
        )
        .map_err(|e| format!("{}: {e}", rec.display()))?;
        Ok(Ported {
            path,
            sha256,
            len,
            hit: false,
        })
    }

    /// A record's output hash and length when it is the record of this porter, versions and input.
    fn record(rec: &Path, porter: &dyn Porter, input: &Digest) -> Option<(Digest, u64)> {
        let t = fs::read_to_string(rec).ok()?;
        let mut lines = t.lines();
        if lines.next()? != format!("porter {}", porter.id())
            || lines.next()? != format!("versions {}", porter.versions())
            || lines.next()? != format!("input {}", input.text())
        {
            return None;
        }
        let (h, len) = lines.next()?.strip_prefix("output ")?.split_once(' ')?;
        Some((Digest::parse(h).ok()?, len.parse().ok()?))
    }
}

/// The inner files a set of recipes reads: each `xbox` source's pinned file, by its `<package>:<path>` (the source's
/// own hash must be the pin's).
///
/// # Errors
/// A source the set does not pin, or whose hash is not the pin's.
pub fn wanted_files(set: &PackageSet, recipes: &[&Recipe]) -> Result<Vec<PinnedFile>, String> {
    let mut out: BTreeSet<PinnedFile> = BTreeSet::new();
    for r in recipes {
        for s in r.sources.iter().filter(|s| s.kind == SourceKind::Xbox) {
            let f = set.file(&s.path).ok_or_else(|| {
                format!(
                    "{}: source `{}` ({}) is not in package set {}",
                    r.target, s.id, s.path, set.id
                )
            })?;
            if let Some(h) = &s.hash
                && h != &f.sha256
            {
                return Err(format!(
                    "{}: source `{}` ({}) is {}, package set {} pins {}",
                    r.target,
                    s.id,
                    s.path,
                    h.text(),
                    set.id,
                    f.sha256.text()
                ));
            }
            out.insert(f.clone());
        }
    }
    Ok(out.into_iter().collect())
}

/// What [`XboxSources::prepare`] did.
#[derive(Debug, Default, Clone)]
pub struct PrepareReport {
    /// The extraction.
    pub extract: ExtractReport,
    /// Ports made / taken from the cache.
    pub ported: usize,
    /// Cache hits.
    pub port_hits: usize,
    /// Ports whose output hash differs from the hash a recipe names for the `port` source (a converter revision the
    /// recipes were not derived with): (target, source id, what).
    pub port_mismatch: Vec<(String, String, String)>,
}

impl PrepareReport {
    /// Whether every source is ready.
    #[must_use]
    pub fn ok(&self) -> bool {
        self.extract.ok() && self.port_mismatch.is_empty()
    }
}

/// A [`Sources`] for Xbox recipes: `xbox` sources from the [`XboxStore`] by their pinned hash, `port` sources from
/// the [`PortCache`], every other kind from [`Roots`].
pub struct XboxSources<'a> {
    /// The other kinds' roots.
    pub roots: Roots,
    /// The package set.
    pub set: &'a PackageSet,
    /// The inner-file store.
    pub store: XboxStore,
    /// The port cache.
    pub cache: PortCache,
    /// The porter (`None`: recipes with `port` sources are refused).
    pub porter: Option<&'a dyn Porter>,
}

impl XboxSources<'_> {
    /// The pinned hash of an `xbox` source (its own hash when it names one, the pin's otherwise).
    fn xbox_hash(&self, src: &Source) -> Result<Digest, String> {
        if let Some(h) = &src.hash {
            return Ok(h.clone());
        }
        self.set.file(&src.path).map(|f| f.sha256.clone()).ok_or_else(|| {
            format!(
                "source `{}`: {} is not in package set {}",
                src.id, src.path, self.set.id
            )
        })
    }

    fn of_port<'r>(recipe: &'r Recipe, src: &Source) -> Result<&'r Source, String> {
        recipe
            .source_index(&src.path)
            .and_then(|i| recipe.sources.get(i))
            .filter(|s| s.kind == SourceKind::Xbox)
            .ok_or_else(|| format!("port source `{}`: `{}` is not an xbox source", src.id, src.path))
    }

    /// The extract and port steps for `recipes` (design 2.2 steps 2-3): their inner files into the store from
    /// `inputs`, then each `port` source made (or found) in the cache. Ports run only when every file was taken.
    ///
    /// # Errors
    /// A source the set does not pin, a store or cache that cannot be written, a porter error.
    pub fn prepare(&self, recipes: &[&Recipe], inputs: &[Input]) -> Result<PrepareReport, String> {
        let wanted = wanted_files(self.set, recipes)?;
        let mut rep = PrepareReport {
            extract: self.store.extract(self.set, inputs, &wanted)?,
            ..PrepareReport::default()
        };
        if !rep.extract.ok() {
            return Ok(rep);
        }
        let mut seen: BTreeMap<String, Ported> = BTreeMap::new();
        for r in recipes {
            for s in r.sources.iter().filter(|s| s.kind == SourceKind::Port) {
                let porter = self
                    .porter
                    .ok_or_else(|| format!("{}: port source `{}` and no porter in this build", r.target, s.id))?;
                let of = Self::of_port(r, s)?;
                let input = self.xbox_hash(of)?;
                let done = if let Some(p) = seen.get(&input.hex) {
                    p.clone()
                } else {
                    let p = self.cache.ensure(porter, &self.store.path_of(&input), &input)?;
                    if p.hit {
                        rep.port_hits += 1;
                    }
                    rep.ported += 1;
                    seen.insert(input.hex.clone(), p.clone());
                    p
                };
                if let Some(want) = &s.hash
                    && want != &done.sha256
                {
                    rep.port_mismatch.push((
                        r.target.clone(),
                        s.id.clone(),
                        format!(
                            "{} of {} is {}, the recipe was derived with {}",
                            porter.id(),
                            of.path,
                            done.sha256.text(),
                            want.text()
                        ),
                    ));
                }
            }
        }
        Ok(rep)
    }
}

impl Sources for XboxSources<'_> {
    fn path(&self, recipe: &Recipe, src: &Source) -> Result<PathBuf, String> {
        match src.kind {
            SourceKind::Xbox => Ok(self.store.path_of(&self.xbox_hash(src)?)),
            SourceKind::Port => {
                let porter = self
                    .porter
                    .ok_or_else(|| format!("port source `{}`: no porter in this build", src.id))?;
                let of = Self::of_port(recipe, src)?;
                Ok(self.cache.path(porter, &self.xbox_hash(of)?))
            }
            _ => self.roots.path(recipe, src),
        }
    }
}

/// The SHA-256 and length of every file of a package, or of those whose path starts with one of `prefixes`
/// (lower-case, `/`-separated; empty: every file), each streamed once. For pinning a set from the developer's
/// packages: `(path inside, sha256, length)` in file-table order.
///
/// # Errors
/// The package cannot be read.
pub fn hash_package_files(path: &Path, prefixes: &[&str]) -> Result<Vec<(String, Digest, u64)>, String> {
    let file = File::open(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let mut pkg = stfs::Package::open(BufReader::new(file)).map_err(|err| format!("{}: {err}", path.display()))?;
    let mut out = Vec::new();
    for ent in pkg.entries.clone() {
        if ent.dir {
            continue;
        }
        let name = String::from_utf8_lossy(&ent.path).into_owned();
        let low = name.to_ascii_lowercase();
        if !prefixes.is_empty() && !prefixes.iter().any(|x| low.starts_with(x)) {
            continue;
        }
        let mut hw = HashingWriter::new(std::io::sink(), HashAlgo::Sha256);
        pkg.read_entry_to(&ent, &mut hw)
            .map_err(|err| format!("{}: {name}: {err}", path.display()))?;
        let (_, digest, len) = hw.finish();
        out.push((name, digest, len));
    }
    Ok(out)
}
