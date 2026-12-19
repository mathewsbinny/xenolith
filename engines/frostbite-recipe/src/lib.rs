//! The `FbRB` container of `xenolith-recipe` (round ONS-PORT-01a), moved out of bfo's BF1943 recipes
//! (`crates/opfor-cli/src/games/bf1943/recipe.rs`, round BF43-SETUP-01) so BF1943 and Onslaught share one reader,
//! assembler and packer.
//!
//! - The recipe's `layout` line holds FbrbTool's manifest tokens (`zipped=1`, `layout=align4096 hdr=4096
//!   plen=size2 size2=minus64` ...) and each entry's columns after the name are `type|flags hex|size2|size`, as
//!   format 1 had them.
//! - Sources are read once, front to back, through the payload's gzip member: an entry's bytes are handed on as they
//!   stream past, so a source of any size holds about one 1 MiB read chunk plus the inflater's window.
//! - Targets are packed by `frostbite_core::fbrb::stream::pack_rows_stream` (FbrbTool's packer, byte for byte; the
//!   files read as the payload reaches them).
//! - [`derive_copies`] is format 1's derivation (each entry from a source holding it under its own name, else under
//!   another name, else `made`): the fixture builder of the tests and the first step of ONS-PORT-01e's derive.
//! - [`dbx`] is the `dbx` op (round ONS-PORT-01c): a DBX partition as a delta against a base partition, derived from
//!   the reference and applied byte for byte ([`dbx::DbxDelta`] is its handler).

pub mod dbx;

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use frostbite_core::fbrb::stream::{CHUNK, Member, StreamError, pack_rows_stream_gzip, read_full};
use frostbite_core::fbrb::{DELETED, Gzip, Header, Layout, Manifest, ManifestLine, Padding, SourceRow, read_header};
use xenolith_recipe::text::{Entry as RecipeEntry, HashAlgo, Op, Recipe, Source, SourceKind};
use xenolith_recipe::{ByteSink, Container, ContainerFile, DoneSink};

/// The container id in a recipe's `container` line.
pub const ID: &str = "fbrb";

/// The layout of DICE's on-demand bundles (`async/ondemand_*`, Dist and Package alike): stored, not zipped; the
/// header padded to 4096 bytes, each entry at a 4096-byte boundary, the payload length the last entry's offset +
/// size2, every size2 the size less 64 (spec FBRB-HDR-10, FBRB-LAY-2). The engine streams these bundles; a zipped
/// repack of one drew every picture in it as a white box (bfo's BF43-UI-02), so the container refuses one.
#[must_use]
pub const fn ondemand_layout() -> Layout {
    Layout {
        zipped: false,
        padding: Some(Padding::Align4096),
        header_align: 4096,
        plen_size2: true,
        size2_minus64: true,
    }
}

/// A layout's recipe tokens (format 1's text, kept).
#[must_use]
pub fn layout_text(l: &Layout) -> String {
    let mut t = vec![format!("zipped={}", u8::from(l.zipped))];
    match l.padding {
        Some(Padding::Align4096) => t.push("layout=align4096".into()),
        Some(Padding::Gap64) => t.push("layout=gap64".into()),
        None => {}
    }
    if l.header_align != 1 {
        t.push(format!("hdr={}", l.header_align));
    }
    if l.plen_size2 {
        t.push("plen=size2".into());
    }
    if l.size2_minus64 {
        t.push("size2=minus64".into());
    }
    t.join(" ")
}

/// The largest header alignment a recipe's layout may name (`hdr=`): FbrbTool writes 1 or 4096, and the writer pads
/// the header with up to this many zeros, so a larger value is refused rather than allocated.
pub const MAX_HEADER_ALIGN: i32 = 4096;

/// Parses a layout's recipe tokens.
///
/// # Errors
/// An unknown token; `hdr=` outside 1 to [`MAX_HEADER_ALIGN`].
pub fn parse_layout(s: &str) -> Result<Layout, String> {
    let mut l = Layout {
        zipped: false,
        padding: None,
        header_align: 1,
        plen_size2: false,
        size2_minus64: false,
    };
    for tok in s.split_whitespace() {
        match tok.split_once('=') {
            Some(("zipped", v)) => l.zipped = v == "1",
            Some(("layout", "align4096")) => l.padding = Some(Padding::Align4096),
            Some(("layout", "gap64")) => l.padding = Some(Padding::Gap64),
            Some(("hdr", v)) => {
                l.header_align = v.parse().map_err(|_| format!("layout hdr={v}"))?;
                if !(1..=MAX_HEADER_ALIGN).contains(&l.header_align) {
                    return Err(format!("layout hdr={v}: 1 to {MAX_HEADER_ALIGN}"));
                }
            }
            Some(("plen", "size2")) => l.plen_size2 = true,
            Some(("size2", "minus64")) => l.size2_minus64 = true,
            Some(("gzip", "net" | "zlib9")) => {} // the gzip writer: `gzip_of`
            _ => return Err(format!("layout token `{tok}`")),
        }
    }
    Ok(l)
}

/// The gzip writer a layout's tokens name: `gzip=zlib9` (round ONS-PORT-01e: a bundle `flate2`'s best compression
/// zipped, header extra flags 2, OS 255), else FbrbTool's `.NET` `GZipStream` (`gzip=net`, the default, left out).
#[must_use]
pub fn gzip_of(layout: &str) -> Gzip {
    if layout.split_whitespace().any(|t| t == "gzip=zlib9") {
        Gzip::Zlib9
    } else {
        Gzip::Net
    }
}

/// The gzip writer of a zipped bundle's header member, from its gzip header's extra-flags and OS bytes:
/// `02 FF` is [`Gzip::Zlib9`]; anything else (DICE's, FbrbTool's) [`Gzip::Net`].
///
/// # Errors
/// The file cannot be read.
pub fn detect_gzip(path: &Path) -> Result<Gzip, String> {
    let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut head = [0u8; 18];
    f.read_exact(&mut head)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(match head.get(8..18) {
        Some([0x1F, 0x8B, 8, _, _, _, _, _, 2, 0xFF]) => Gzip::Zlib9,
        _ => Gzip::Net,
    })
}

/// An entry's `FbRB` columns (`type|flags hex|size2|size`) as a manifest line.
///
/// # Errors
/// Columns that are not of that form.
pub fn manifest_line(e: &RecipeEntry) -> Result<ManifestLine, String> {
    let p: Vec<&str> = e.meta.split('|').collect();
    let [type_name, flags, size2, size] = p.as_slice() else {
        return Err(format!("{}: columns `{}` (type|flags|size2|size)", e.name, e.meta));
    };
    let bad = |what: &str| format!("{}: {what}", e.name);
    Ok(ManifestLine {
        name: e.name.clone(),
        type_name: if e.op == Op::Deleted {
            DELETED.to_owned()
        } else {
            (*type_name).to_owned()
        },
        flags: u32::from_str_radix(flags, 16).map_err(|_| bad("flags"))?,
        size2: size2.parse().map_err(|_| bad("size2"))?,
        size: Some(size.parse().map_err(|_| bad("size"))?),
    })
}

/// An entry's `FbRB` columns from a bundle's header entry.
#[must_use]
pub fn meta_of(e: &frostbite_core::fbrb::Entry) -> String {
    format!("{}|{:08X}|{}|{}", e.type_name, e.flags, e.size2, e.size)
}

/// The `FbRB` container.
#[derive(Debug, Default, Clone, Copy)]
pub struct Fbrb;

/// An open source bundle.
pub struct FbrbFile {
    file: File,
    header: Header,
    names: HashMap<String, usize>,
}

impl FbrbFile {
    /// Opens a bundle and reads its header.
    ///
    /// # Errors
    /// The file cannot be read or is not a bundle.
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let header = read_header(&mut file).map_err(|e| format!("{}: {e}", path.display()))?;
        // `FbRB`'s name rule (`fbrb.names`): lower-case, *deleted* markers left out, the later of two entries wins
        let names = header
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.is_deleted())
            .map(|(i, e)| (e.name.to_ascii_lowercase(), i))
            .collect();
        Ok(Self { file, header, names })
    }

    /// The bundle's header.
    #[must_use]
    pub fn header(&self) -> &Header {
        &self.header
    }
}

impl ContainerFile for FbrbFile {
    fn find(&self, name: &str) -> Option<usize> {
        self.names.get(&name.to_ascii_lowercase()).copied()
    }

    fn stream(&mut self, wanted: &[usize], sink: &mut ByteSink<'_>, done: &mut DoneSink<'_>) -> Result<(), String> {
        stream_entries(&mut self.file, &self.header, wanted, sink, done)
    }
}

impl Container for Fbrb {
    fn id(&self) -> &str {
        ID
    }

    fn check(&self, recipe: &Recipe) -> Result<(), String> {
        let layout = parse_layout(&recipe.layout)?;
        if recipe.target.starts_with("async/ondemand_") && layout != ondemand_layout() {
            return Err(format!(
                "an on-demand bundle is streamed by the engine and must have DICE's on-demand layout ({}), not {}",
                layout_text(&ondemand_layout()),
                recipe.layout
            ));
        }
        for e in &recipe.entries {
            manifest_line(e)?;
        }
        Ok(())
    }

    fn open(&self, path: &Path) -> Result<Box<dyn ContainerFile>, String> {
        Ok(Box::new(FbrbFile::open(path)?))
    }

    fn entry_size(&self, entry: &RecipeEntry) -> Option<u64> {
        manifest_line(entry).ok()?.size.map(u64::from)
    }

    fn write(&self, recipe: &Recipe, staged: &[Option<(PathBuf, u64)>], out: &mut dyn Write) -> Result<(), String> {
        let layout = parse_layout(&recipe.layout)?;
        let mut lines = Vec::with_capacity(recipe.entries.len());
        let mut rows = Vec::with_capacity(recipe.entries.len());
        for (e, s) in recipe.entries.iter().zip(staged) {
            let m = manifest_line(e)?;
            let row = match (&e.op, s) {
                (Op::Deleted, _) => SourceRow {
                    src: None,
                    len: 0,
                    size2: m.size2,
                },
                (_, Some((p, len))) => {
                    let len = usize::try_from(*len).map_err(|_| format!("{}: entry too large", e.name))?;
                    SourceRow {
                        src: Some(p.clone()),
                        len,
                        size2: m.size2_for(len, &layout).map_err(|err| format!("{}: {err}", e.name))?,
                    }
                }
                (_, None) => return Err(format!("{}: not staged", e.name)),
            };
            rows.push(row);
            lines.push(m);
        }
        let manifest = Manifest { layout, lines };
        pack_rows_stream_gzip(&manifest, &rows, gzip_of(&recipe.layout), out).map_err(|e| match e {
            StreamError::Pack(e) => e.to_string(),
            StreamError::Write(e) => e.to_string(),
        })?;
        Ok(())
    }
}

/// Streams the payload of a bundle (its `header` read), giving the bytes of each wanted entry (indexes into
/// `header.entries`) to `sink` in payload order; `done(i)` once an entry's last byte was given. Holds about one
/// chunk. (bfo's `stream_entries`, moved.)
///
/// # Errors
/// A read error, a payload that ends before the entries' last bytes, a `sink` / `done` error.
#[allow(clippy::many_single_char_names, reason = "moved as it was from bfo")]
pub fn stream_entries<R: Read + Seek>(
    r: &mut R,
    header: &Header,
    wanted: &[usize],
    sink: &mut ByteSink<'_>,
    done: &mut DoneSink<'_>,
) -> Result<(), String> {
    let mut order: Vec<usize> = wanted
        .iter()
        .copied()
        .filter(|&i| header.entries.get(i).is_some_and(|e| e.size > 0))
        .collect();
    order.sort_by_key(|&i| header.entries.get(i).map_or(0, |e| e.offset));
    order.dedup();
    for &i in wanted {
        if header.entries.get(i).is_some_and(|e| e.size == 0) {
            done(i)?;
        }
    }
    let end = order
        .iter()
        .filter_map(|&i| header.entries.get(i))
        .map(frostbite_core::fbrb::Entry::end)
        .max()
        .unwrap_or(0);
    if end == 0 {
        return Ok(());
    }
    let mut next = 0usize;
    let mut active: Vec<usize> = Vec::new();
    let mut pos: u64 = 0;
    let mut err: Option<String> = None;
    let mut take = |d: &[u8], pos: &mut u64, next: &mut usize, active: &mut Vec<usize>| -> Result<(), String> {
        let start = *pos;
        let stop = start + d.len() as u64;
        while let Some(&i) = order.get(*next) {
            let e = header.entries.get(i).ok_or("entry index")?;
            if u64::from(e.offset) >= stop {
                break;
            }
            active.push(i);
            *next += 1;
        }
        let mut finished = Vec::new();
        for &i in active.iter() {
            let e = header.entries.get(i).ok_or("entry index")?;
            let (a, b) = (u64::from(e.offset).max(start), e.end().min(stop));
            if a < b {
                let s = d
                    .get(usize::try_from(a - start).unwrap_or(0)..usize::try_from(b - start).unwrap_or(0))
                    .ok_or("slice")?;
                sink(i, s)?;
            }
            if e.end() <= stop {
                finished.push(i);
            }
        }
        if !finished.is_empty() {
            active.retain(|i| !finished.contains(i));
            for i in finished {
                done(i)?;
            }
        }
        *pos = stop;
        Ok(())
    };
    r.seek(SeekFrom::Start(header.payload_start))
        .map_err(|e| e.to_string())?;
    let mut member = header.zipped.then(Member::new);
    let mut buf = vec![0u8; CHUNK];
    while pos < end {
        let n = read_full(r, &mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        let chunk = buf.get(..n).unwrap_or_default();
        match member.as_mut() {
            Some(m) => {
                m.feed(chunk, &mut |d: &[u8]| {
                    if err.is_none()
                        && let Err(e) = take(d, &mut pos, &mut next, &mut active)
                    {
                        err = Some(e);
                    }
                })
                .map_err(|e| e.to_string())?;
                if let Some(e) = err.take() {
                    return Err(e);
                }
                if m.done() {
                    break;
                }
            }
            None => take(chunk, &mut pos, &mut next, &mut active)?,
        }
    }
    if next < order.len() || !active.is_empty() {
        return Err(format!(
            "payload ended at {pos} before the entries' last bytes ({end}): truncated"
        ));
    }
    Ok(())
}

/// Every live entry of the bundle at `path` with its SHA-1, in archive order; *deleted* markers with an empty hash.
///
/// # Errors
/// The bundle cannot be read.
pub fn entry_hashes(path: &Path) -> Result<(Header, Vec<String>), String> {
    let mut f = FbrbFile::open(path)?;
    let n = f.header.entries.len();
    let mut hashers: Vec<Option<sha1_smol::Sha1>> = (0..n).map(|_| Some(sha1_smol::Sha1::new())).collect();
    let mut out = vec![String::new(); n];
    let wanted: Vec<usize> = (0..n)
        .filter(|&i| f.header.entries.get(i).is_some_and(|e| !e.is_deleted()))
        .collect();
    let cell = std::cell::RefCell::new(&mut hashers);
    stream_entries(
        &mut f.file,
        &f.header,
        &wanted,
        &mut |i, d| {
            if let Some(Some(h)) = cell.borrow_mut().get_mut(i) {
                h.update(d);
            }
            Ok(())
        },
        &mut |i| {
            if let (Some(slot), Some(o)) = (cell.borrow_mut().get_mut(i), out.get_mut(i)) {
                *o = slot.take().map_or_else(String::new, |h| h.digest().to_string());
            }
            Ok(())
        },
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((f.header, out))
}

/// The candidate source bundles of a derivation, by entry.
#[derive(Default)]
pub struct SourceIndex {
    /// The candidate bundles (ids are their indexes until a recipe renames them).
    pub sources: Vec<Source>,
    /// (lower-case name, sha1) -> the sources holding that entry.
    by_name: HashMap<(String, String), Vec<usize>>,
    /// sha1 -> (source, the entry's name there).
    by_hash: HashMap<String, Vec<(usize, String)>>,
}

impl SourceIndex {
    /// Adds every readable `.fbrb` under `root` as sources of `kind`, in path order; unreadable ones (the on-demand
    /// wrappers) are listed in `report`.
    pub fn add_tree(&mut self, root: &Path, kind: SourceKind, report: &mut Vec<String>) {
        let mut files = Vec::new();
        walk(root, &mut files);
        files.sort();
        for f in files {
            if !f.extension().is_some_and(|e| e.eq_ignore_ascii_case("fbrb")) {
                continue;
            }
            let rel = f
                .strip_prefix(root)
                .map_or_else(|_| String::new(), |p| p.to_string_lossy().replace('\\', "/"));
            if let Err(e) = self.add_file(root, &rel, kind) {
                report.push(format!("skipped {}: {e}", f.display()));
            }
        }
    }

    /// Adds one bundle, `<root>/<rel>`, as a source of `kind` (once: a second add of the same file is ignored).
    ///
    /// # Errors
    /// The bundle cannot be read.
    pub fn add_file(&mut self, root: &Path, rel: &str, kind: SourceKind) -> Result<(), String> {
        if self.sources.iter().any(|s| s.kind == kind && s.path == rel) {
            return Ok(());
        }
        let (header, hashes) = entry_hashes(&root.join(rel))?;
        let idx = self.sources.len();
        self.sources.push(Source {
            id: idx.to_string(),
            kind,
            path: rel.to_owned(),
            hash: None,
        });
        for (e, h) in header.entries.iter().zip(hashes) {
            if h.is_empty() {
                continue;
            }
            self.by_name
                .entry((e.name.to_ascii_lowercase(), h.clone()))
                .or_default()
                .push(idx);
            self.by_hash.entry(h).or_default().push((idx, e.name.clone()));
        }
        Ok(())
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// The copy-only recipe of the bundle at `reference` (`target` under its module): each entry from the source that
/// holds it under its own name (the source supplying most of the bundle first), else under another name, else
/// `made <made_group(name)>`. The file digest is `file_algo` (SHA-1 for format 1, SHA-256 for format 2); sources are
/// numbered `0`, `1` ... in first-use order (format 1's ids).
///
/// # Errors
/// The reference cannot be read.
pub fn derive_copies(
    reference: &Path,
    family: &str,
    target: &str,
    index: &SourceIndex,
    file_algo: HashAlgo,
    made_group: &dyn Fn(&str) -> String,
) -> Result<Recipe, String> {
    let (header, hashes) = entry_hashes(reference)?;
    let layout = if header.zipped {
        Layout::default()
    } else {
        let raw = fs::read(reference).map_err(|e| format!("{}: {e}", reference.display()))?;
        let start = usize::try_from(header.payload_start).unwrap_or(usize::MAX);
        frostbite_core::fbrb::detect_layout(
            &header.entries,
            raw.get(start..).unwrap_or_default(),
            header.payload_start,
            header.payload_len,
        )
    };
    let mut cover: HashMap<usize, usize> = HashMap::new();
    for (e, h) in header.entries.iter().zip(&hashes) {
        if let Some(v) = index.by_name.get(&(e.name.to_ascii_lowercase(), h.clone())) {
            let mut seen = v.clone();
            seen.sort_unstable();
            seen.dedup();
            for s in seen {
                *cover.entry(s).or_insert(0) += 1;
            }
        }
    }
    let rank = |s: usize| (std::cmp::Reverse(cover.get(&s).copied().unwrap_or(0)), s);
    let mut used: Vec<usize> = Vec::new();
    let pick = |s: usize, used: &mut Vec<usize>| -> usize {
        if let Some(p) = used.iter().position(|&u| u == s) {
            p
        } else {
            used.push(s);
            used.len() - 1
        }
    };
    let mut entries = Vec::with_capacity(header.entries.len());
    for (e, h) in header.entries.iter().zip(&hashes) {
        let op = if e.is_deleted() {
            Op::Deleted
        } else if let Some(v) = index.by_name.get(&(e.name.to_ascii_lowercase(), h.clone())) {
            let best = v.iter().copied().min_by_key(|&s| rank(s)).unwrap_or(0);
            Op::Copy {
                src: pick(best, &mut used),
                name: None,
            }
        } else if let Some(v) = index.by_hash.get(h) {
            let (best, name) = v
                .iter()
                .min_by_key(|(s, _)| rank(*s))
                .cloned()
                .unwrap_or((0, String::new()));
            Op::Copy {
                src: pick(best, &mut used),
                name: Some(name),
            }
        } else {
            Op::Made {
                group: made_group(&e.name),
            }
        };
        entries.push(RecipeEntry {
            sha1: if e.is_deleted() { String::new() } else { h.clone() },
            op,
            name: e.name.clone(),
            meta: meta_of(e),
        });
    }
    let (file, file_len) = xenolith_recipe::hash::file_digest(reference, file_algo)?;
    let mut r = Recipe::new(family, target, file, file_len, &layout_text(&layout));
    r.sources = used
        .iter()
        .enumerate()
        .filter_map(|(i, &s)| {
            index.sources.get(s).map(|src| Source {
                id: i.to_string(),
                ..src.clone()
            })
        })
        .collect();
    r.entries = entries;
    Ok(r)
}
