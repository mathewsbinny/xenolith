//! The streaming assembler (generalised from bfo's BF1943 `recipe::assemble`, round BF43-SETUP-01).
//!
//! Per target:
//! 1. the container checks the recipe's layout and entry columns, and every made entry and extension op is checked
//!    for its store file / handler, before any source is read;
//! 2. each source named by a hash is hashed (memoized) and compared;
//! 3. each source used by `copy` ops is read once, front to back, its wanted entries streamed to a stage folder and
//!    SHA-1-checked on the way (about one read chunk held, whatever the entry sizes);
//! 4. each extension op runs through its handler into the stage, SHA-1-checked;
//! 5. the container writes the target from the staged files to `<out>.assembling` through a hashing writer; the
//!    file's digest and length are compared, and only then is it renamed to `<out>`.
//!
//! Nothing is written when any check fails; the outcome names the target, entry, op and source of every failure.

use std::collections::hash_map::Entry as MapEntry;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::hash::{HashMemo, HashingWriter, file_digest};
use crate::text::{Digest, Entry, HashAlgo, Op, Recipe, Source, SourceKind};

/// Takes an entry's bytes as they stream past (entry index, bytes).
pub type ByteSink<'a> = dyn FnMut(usize, &[u8]) -> Result<(), String> + 'a;
/// Told when an entry's last byte has streamed past.
pub type DoneSink<'a> = dyn FnMut(usize) -> Result<(), String> + 'a;

/// A container format (FbRB): reads source files entry by entry and writes a target from staged entries. Its own
/// columns (the recipe's `layout` line and each entry's columns after the name) are opaque to this crate.
pub trait Container {
    /// The id in the recipe's `container` line.
    fn id(&self) -> &str;

    /// Checks the recipe's layout and every entry's columns (no file is read).
    ///
    /// # Errors
    /// What the container cannot write.
    fn check(&self, recipe: &Recipe) -> Result<(), String>;

    /// Opens a source file.
    ///
    /// # Errors
    /// The file cannot be read as this container.
    fn open(&self, path: &Path) -> Result<Box<dyn ContainerFile>, String>;

    /// Writes the target: `staged[i]` is entry `i`'s file and length (`None` for a *deleted* marker).
    ///
    /// # Errors
    /// A staged file that cannot be read, a write error.
    fn write(&self, recipe: &Recipe, staged: &[Option<(PathBuf, u64)>], out: &mut dyn Write) -> Result<(), String>;
}

/// An open source file of a container.
pub trait ContainerFile {
    /// The index of the live entry of this name (the container's own name matching rules: `FbRB`'s is
    /// case-insensitive, the later of two entries winning).
    fn find(&self, name: &str) -> Option<usize>;

    /// Streams the bytes of the `wanted` entries (indexes) to `sink`, in any order and in pieces; `done(i)` once
    /// entry `i`'s last byte was given (also for an empty entry). Holds a bounded amount of memory.
    ///
    /// # Errors
    /// A read error or a truncated file; an error of `sink` or `done`.
    fn stream(&mut self, wanted: &[usize], sink: &mut ByteSink<'_>, done: &mut DoneSink<'_>) -> Result<(), String>;
}

/// Finds source files.
pub trait Sources {
    /// The file of `src`.
    ///
    /// # Errors
    /// A source kind this resolver cannot find (the message says which round adds it).
    fn path(&self, recipe: &Recipe, src: &Source) -> Result<PathBuf, String>;
}

/// A [`Sources`] by root folder per source kind: the file is `<root>/<path>`. A `port` source needs the port cache
/// (round ONS-PORT-01b) and an `xbox` source the extracted inner files: give their roots once those exist.
#[derive(Debug, Default, Clone)]
pub struct Roots {
    roots: BTreeMap<SourceKind, PathBuf>,
}

impl Roots {
    /// No roots.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a root.
    #[must_use]
    pub fn with(mut self, kind: SourceKind, root: &Path) -> Self {
        self.roots.insert(kind, root.to_path_buf());
        self
    }
}

impl Sources for Roots {
    fn path(&self, _recipe: &Recipe, src: &Source) -> Result<PathBuf, String> {
        let root = self.roots.get(&src.kind).ok_or_else(|| {
            let more = match src.kind {
                SourceKind::Port => " (the port cache: round ONS-PORT-01b)",
                SourceKind::Xbox => " (the extracted Xbox inner files: round ONS-PORT-01b)",
                _ => "",
            };
            format!("source `{}`: no root for `{}` sources{more}", src.id, src.kind.name())
        })?;
        // an xbox source is `<package id>:<path inside>`: found at `<root>/<package id>/<path inside>`
        let rel = match (src.kind, src.path.split_once(':')) {
            (SourceKind::Xbox, Some((pkg, inner))) => format!("{pkg}/{inner}"),
            _ => src.path.clone(),
        };
        if rel.split('/').any(|p| p == ".." || p == "." || p.is_empty()) || rel.contains(':') {
            return Err(format!("source `{}`: path `{}` leaves its root", src.id, src.path));
        }
        Ok(root.join(rel))
    }
}

/// What a handler of an extension op sees.
pub struct OpCx<'a> {
    /// The recipe.
    pub recipe: &'a Recipe,
    /// The recipe's sources.
    pub sources: &'a dyn Sources,
    /// The container.
    pub container: &'a dyn Container,
    staged: &'a HashMap<String, PathBuf>,
    /// Source entries staged for handlers ([`OpHandler::reads`]): (source id, lower-case name) -> file.
    read: &'a HashMap<(String, String), PathBuf>,
}

impl OpCx<'_> {
    /// An op body by id.
    #[must_use]
    pub fn body(&self, id: &str) -> Option<&crate::text::Body> {
        self.recipe.body(id)
    }

    /// The file of the source with this id.
    ///
    /// # Errors
    /// No such source, or [`Sources::path`]'s error.
    pub fn source_path(&self, id: &str) -> Result<PathBuf, String> {
        let s = self
            .recipe
            .source_index(id)
            .and_then(|i| self.recipe.sources.get(i))
            .ok_or_else(|| format!("no source `{id}`"))?;
        self.sources.path(self.recipe, s)
    }

    /// The staged file of an entry of this target already made (copies, and extension ops earlier in the recipe), by
    /// name (case-insensitive): a delta's base can be an entry made before it.
    #[must_use]
    pub fn staged(&self, name: &str) -> Option<&Path> {
        self.staged.get(&name.to_ascii_lowercase()).map(PathBuf::as_path)
    }

    /// Streams one entry of a source file to `out`.
    ///
    /// # Errors
    /// The source cannot be read or has no such entry.
    pub fn read_source_entry(&self, src_id: &str, name: &str, out: &mut dyn Write) -> Result<(), String> {
        // staged while the assembler read the source once (the handler declared it in `reads`)
        if let Some(p) = self.read.get(&(src_id.to_owned(), name.to_ascii_lowercase())) {
            let mut f = File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
            std::io::copy(&mut f, &mut WriteRef(out)).map_err(|e| format!("{}: {e}", p.display()))?;
            return Ok(());
        }
        let path = self.source_path(src_id)?;
        let mut f = self.container.open(&path)?;
        let i = f
            .find(name)
            .ok_or_else(|| format!("{}: no entry {name}", path.display()))?;
        f.stream(
            &[i],
            &mut |_, d| out.write_all(d).map_err(|e| e.to_string()),
            &mut |_| Ok(()),
        )
    }
}

/// `&mut dyn Write` as a sized writer (for `io::copy`).
struct WriteRef<'w>(&'w mut dyn Write);

impl Write for WriteRef<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// Produces the bytes of one kind of extension op (`dbx`, `shdb`, `apt`, `conv`, `run`).
pub trait OpHandler {
    /// The op kind it handles.
    fn kind(&self) -> &str;

    /// The source entries [`OpHandler::produce`] reads for `entry` through [`OpCx::read_source_entry`], as
    /// `(source id, entry name)`. The assembler stages them while it reads each source once, front to back, with the
    /// `copy` entries: without this, each read streams its source from the start (a zipped bundle inflates everything
    /// before the entry), once per op. Default: none.
    fn reads(&self, _recipe: &Recipe, _entry: &Entry) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Writes the entry's bytes to `out` (the assembler checks their SHA-1).
    ///
    /// # Errors
    /// What stopped it.
    fn produce(&self, cx: &OpCx<'_>, entry: &Entry, out: &mut dyn Write) -> Result<(), String>;
}

/// How the assembled file's digest is treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCheck {
    /// A file whose digest or length differs is not installed (format 2's rule).
    Require,
    /// The file is installed and the outcome says whether it matched (format 1's rule: BF1943's tests and
    /// hand-made recipes carry placeholder file hashes).
    Report,
}

/// The assembler's settings. The caller states what it installs (the recipe family, the oldest format it accepts,
/// the file check): nothing here is chosen by the recipe file.
pub struct Options<'a> {
    /// A scratch folder for the staged entries: each process stages in its own `p<pid>` folder inside it, emptied
    /// before and after (the folder itself is removed when that leaves it empty).
    pub stage: &'a Path,
    /// The made store (`<store>/<sha1[..2]>/<sha1>`), for `made` ops.
    pub made: Option<&'a Path>,
    /// The handlers of the extension ops.
    pub handlers: &'a [&'a dyn OpHandler],
    /// Whether sources named by a hash are hashed and compared before use.
    pub verify_sources: bool,
    /// The file check.
    pub file_check: FileCheck,
    /// The recipe family the caller installs (`ons`, `bf1943`): a recipe of another family is refused.
    pub family: &'a str,
    /// The oldest format version the caller accepts: an older recipe is refused.
    pub min_version: u32,
}

impl<'a> Options<'a> {
    /// The caller's settings: recipes of `family` in format `min_version` or newer, the file checked by `file_check`,
    /// sources verified, no made store, no handlers.
    #[must_use]
    pub fn new(family: &'a str, min_version: u32, file_check: FileCheck, stage: &'a Path) -> Self {
        Self {
            stage,
            made: None,
            handlers: &[],
            verify_sources: true,
            file_check,
            family,
            min_version,
        }
    }
}

/// One failed check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The entry's name (empty for a source or the whole file).
    pub entry: String,
    /// The op kind (`copy`, `made`, `dbx` ...; `source` or `file` for those checks).
    pub op: String,
    /// The source id involved, if any.
    pub source: Option<String>,
    /// What was wrong.
    pub what: String,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = if self.entry.is_empty() { "-" } else { &self.entry };
        write!(f, "{name} [{}", self.op)?;
        if let Some(s) = &self.source {
            write!(f, " {s}")?;
        }
        write!(f, "]: {}", self.what)
    }
}

/// What [`assemble`] did.
#[derive(Debug, Default, Clone)]
pub struct Outcome {
    /// The target.
    pub target: String,
    /// Entries staged, by op kind (`copy stock`, `copy ported`, `made`, `dbx` ...).
    pub staged: BTreeMap<String, usize>,
    /// Made entries the store lacks, by producer group.
    pub missing_made: BTreeMap<String, usize>,
    /// The failed checks.
    pub failures: Vec<Failure>,
    /// Whether `out` was written.
    pub written: bool,
    /// Whether the assembled file's digest and length are the recipe's.
    pub file_identical: bool,
    /// The assembled file's digest (in the recipe's algorithm) and length, when it was assembled.
    pub file: Option<(Digest, u64)>,
    /// The bytes staged at the peak (the scratch disk the target needed).
    pub stage_bytes: u64,
    /// Sources hashed / memo hits.
    pub sources_hashed: usize,
}

impl Outcome {
    /// Whether every check passed and the file was written with the recipe's digest and length (under
    /// [`FileCheck::Report`] a written file that differs is not ok).
    #[must_use]
    pub fn ok(&self) -> bool {
        self.written && self.file_identical && self.failures.is_empty() && self.missing_made.is_empty()
    }

    fn fail(&mut self, entry: &str, op: &str, source: Option<&str>, what: String) {
        self.failures.push(Failure {
            entry: entry.to_owned(),
            op: op.to_owned(),
            source: source.map(str::to_owned),
            what,
        });
    }
}

/// A made entry's file in the store: `<store>/<first two hex digits>/<sha1>`.
#[must_use]
pub fn made_path(made: &Path, sha1: &str) -> PathBuf {
    made.join(sha1.get(..2).unwrap_or("00")).join(sha1)
}

/// The source entries the handlers declare for the recipe's extension ops ([`OpHandler::reads`]): source index ->
/// lower-case name -> the name as written. An unknown source id is left to the handler to report.
fn handler_reads(recipe: &Recipe, handlers: &[&dyn OpHandler]) -> BTreeMap<usize, BTreeMap<String, String>> {
    let mut out: BTreeMap<usize, BTreeMap<String, String>> = BTreeMap::new();
    for e in &recipe.entries {
        let Op::Ext { kind, .. } = &e.op else { continue };
        let Some(h) = handlers.iter().find(|h| h.kind() == kind.as_str()) else {
            continue;
        };
        for (src, name) in h.reads(recipe, e) {
            if let Some(si) = recipe.source_index(&src) {
                out.entry(si)
                    .or_default()
                    .entry(name.to_ascii_lowercase())
                    .or_insert(name);
            }
        }
    }
    out
}

fn clear(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
}

/// Assembles `recipe` into `<out_root>/<target>` ([`Recipe::out_path`]: a target that would leave `out_root` is
/// refused before anything is read). Returns `Err` only for what is not a check (a recipe of another family or an
/// older format than [`Options`] accepts, a target outside the root, an unreadable source, a write error, a recipe
/// the container refuses); every failed check is in [`Outcome::failures`] / [`Outcome::missing_made`], and then
/// nothing is written.
///
/// # Errors
/// As above.
#[allow(clippy::too_many_lines, reason = "the steps read in order, each short")]
pub fn assemble(
    recipe: &Recipe,
    container: &dyn Container,
    sources: &dyn Sources,
    opts: &Options<'_>,
    memo: &mut HashMemo,
    out_root: &Path,
) -> Result<Outcome, String> {
    let mut o = Outcome {
        target: recipe.target.clone(),
        ..Outcome::default()
    };
    if recipe.family != opts.family {
        return Err(format!(
            "{}: a `{}` recipe, this install takes `{}` recipes",
            recipe.target, recipe.family, opts.family
        ));
    }
    if recipe.version < opts.min_version {
        return Err(format!(
            "{}: recipe format {}, this install takes format {} or newer",
            recipe.target, recipe.version, opts.min_version
        ));
    }
    let out = recipe.out_path(out_root)?;
    let out = out.as_path();
    if recipe.container != container.id() {
        return Err(format!(
            "{}: a `{}` recipe given to the `{}` container",
            recipe.target,
            recipe.container,
            container.id()
        ));
    }
    container.check(recipe).map_err(|e| format!("{}: {e}", recipe.target))?;
    let mut staged: Vec<Option<(PathBuf, u64)>> = vec![None; recipe.entries.len()];

    // 1. made entries and extension handlers, before any source is read
    let handlers: HashMap<&str, &dyn OpHandler> = opts.handlers.iter().map(|h| (h.kind(), *h)).collect();
    let mut no_handler: BTreeSet<&str> = BTreeSet::new();
    for (i, e) in recipe.entries.iter().enumerate() {
        match &e.op {
            Op::Made { group } => {
                let Some(store) = opts.made else {
                    *o.missing_made.entry(group.clone()).or_insert(0) += 1;
                    continue;
                };
                let p = made_path(store, &e.sha1);
                if !p.is_file() {
                    *o.missing_made.entry(group.clone()).or_insert(0) += 1;
                    continue;
                }
                let (d, len) = file_digest(&p, HashAlgo::Sha1)?;
                if d.hex == e.sha1 {
                    if let Some(s) = staged.get_mut(i) {
                        *s = Some((p, len));
                    }
                    *o.staged.entry("made".into()).or_insert(0) += 1;
                } else {
                    o.fail(
                        &e.name,
                        "made",
                        None,
                        format!("store file {}: sha1 {}, the recipe's {}", p.display(), d.hex, e.sha1),
                    );
                }
            }
            Op::Ext { kind, .. } if !handlers.contains_key(kind.as_str()) => {
                no_handler.insert(kind.as_str());
            }
            _ => {}
        }
    }
    for k in no_handler {
        o.fail("", k, None, format!("no handler for op `{k}` in this build"));
    }
    if !o.failures.is_empty() || !o.missing_made.is_empty() {
        return Ok(o);
    }

    // 2. the sources' own hashes
    let hashed_before = memo.hashed;
    let mut paths: Vec<Option<PathBuf>> = vec![None; recipe.sources.len()];
    let reads = handler_reads(recipe, opts.handlers);
    let used: BTreeSet<usize> = recipe
        .entries
        .iter()
        .filter_map(|e| match e.op {
            Op::Copy { src, .. } => Some(src),
            _ => None,
        })
        .chain(reads.keys().copied())
        .collect();
    for (si, src) in recipe.sources.iter().enumerate() {
        // a source only extension ops use is resolved by them; one nothing uses is still checked when it can be found
        let p = match sources.path(recipe, src) {
            Ok(p) => p,
            Err(e) if used.contains(&si) => {
                o.fail("", "source", Some(&src.id), e);
                continue;
            }
            Err(_) => continue,
        };
        if !p.is_file() {
            o.fail(
                "",
                "source",
                Some(&src.id),
                format!("missing: {} ({})", p.display(), src.path),
            );
            continue;
        }
        if opts.verify_sources
            && let Some(want) = &src.hash
        {
            let got = memo.digest(&p, want.algo)?;
            if &got != want {
                o.fail(
                    "",
                    "source",
                    Some(&src.id),
                    format!(
                        "{} is {}, the recipe needs {} (another revision?)",
                        p.display(),
                        got.text(),
                        want.text()
                    ),
                );
                continue;
            }
        }
        if let Some(slot) = paths.get_mut(si) {
            *slot = Some(p);
        }
    }
    o.sources_hashed = memo.hashed - hashed_before;
    if !o.failures.is_empty() {
        return Ok(o);
    }

    // this process's own stage folder: two installers sharing `opts.stage` do not clear each other's files
    let stage = opts.stage.join(format!("p{}", std::process::id()));
    clear(&stage);
    fs::create_dir_all(&stage).map_err(|e| format!("{}: {e}", stage.display()))?;
    let result = stage_and_write(
        recipe,
        container,
        sources,
        opts,
        &stage,
        &paths,
        &reads,
        &mut staged,
        &mut o,
        out,
    );
    clear(&stage);
    let _ = fs::remove_dir(opts.stage); // only when no other process stages there
    result?;
    Ok(o)
}

#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::many_single_char_names,
    reason = "steps 3-5 of the assembler, in order, over its state"
)]
fn stage_and_write(
    recipe: &Recipe,
    container: &dyn Container,
    sources: &dyn Sources,
    opts: &Options<'_>,
    stage: &Path,
    paths: &[Option<PathBuf>],
    reads: &BTreeMap<usize, BTreeMap<String, String>>,
    staged: &mut [Option<(PathBuf, u64)>],
    o: &mut Outcome,
    out: &Path,
) -> Result<(), String> {
    // 3. each source read once, its wanted entries (copies, and the entries handlers read) streamed to the stage and
    //    hashed on the way
    let mut read_files: HashMap<(String, String), PathBuf> = HashMap::new();
    for (si, src) in recipe.sources.iter().enumerate() {
        let pre = reads.get(&si);
        let lines: Vec<usize> = recipe
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e.op, Op::Copy { src, .. } if src == si))
            .map(|(i, _)| i)
            .collect();
        if lines.is_empty() && pre.is_none() {
            continue;
        }
        let Some(path) = paths.get(si).and_then(Option::as_ref) else {
            if lines.is_empty() {
                continue; // read only by handlers and not found: the handler reports it
            }
            return Err("source path".into());
        };
        let mut f = container.open(path)?;
        let mut want: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &li in &lines {
            let Some(e) = recipe.entries.get(li) else { continue };
            let name = match &e.op {
                Op::Copy { name: Some(n), .. } => n.as_str(),
                _ => e.name.as_str(),
            };
            match f.find(name) {
                Some(ei) => want.entry(ei).or_default().push(li),
                None => o.fail(
                    &e.name,
                    "copy",
                    Some(&src.id),
                    format!("{}: no entry {name}", path.display()),
                ),
            }
        }
        let mut pre_want: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for low in pre.map(BTreeMap::keys).into_iter().flatten() {
            if let Some(ei) = f.find(low) {
                pre_want.entry(ei).or_default().push(low.clone());
            }
        }
        let wanted: Vec<usize> = want
            .keys()
            .chain(pre_want.keys())
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut writers: HashMap<usize, (BufWriter<File>, sha1_smol::Sha1, u64)> = HashMap::new();
        let mut finished: Vec<(usize, String, u64)> = Vec::new();
        {
            let writers = std::cell::RefCell::new(&mut writers);
            let mut sink = |ei: usize, d: &[u8]| -> Result<(), String> {
                let mut w = writers.borrow_mut();
                if let MapEntry::Vacant(v) = w.entry(ei) {
                    let p = stage.join(format!("s{si}_{ei}.bin"));
                    let f = File::create(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                    v.insert((BufWriter::new(f), sha1_smol::Sha1::new(), 0));
                }
                if let Some((f, h, n)) = w.get_mut(&ei) {
                    f.write_all(d).map_err(|e| e.to_string())?;
                    h.update(d);
                    *n += d.len() as u64;
                }
                Ok(())
            };
            let mut done = |ei: usize| -> Result<(), String> {
                let taken = writers.borrow_mut().remove(&ei);
                let (h, n) = if let Some((mut f, h, n)) = taken {
                    f.flush().map_err(|e| e.to_string())?;
                    (h.digest().to_string(), n)
                } else {
                    let p = stage.join(format!("s{si}_{ei}.bin"));
                    File::create(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                    (sha1_smol::Sha1::new().digest().to_string(), 0)
                };
                finished.push((ei, h, n));
                Ok(())
            };
            f.stream(&wanted, &mut sink, &mut done)
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        let label = format!("copy {}", src.kind.name());
        for (ei, h, n) in finished {
            let p = stage.join(format!("s{si}_{ei}.bin"));
            o.stage_bytes += n;
            for low in pre_want.get(&ei).map_or(&[][..], Vec::as_slice) {
                read_files.insert((src.id.clone(), low.clone()), p.clone());
            }
            for &li in want.get(&ei).map_or(&[][..], Vec::as_slice) {
                let Some(e) = recipe.entries.get(li) else { continue };
                if h != e.sha1 {
                    o.fail(
                        &e.name,
                        "copy",
                        Some(&src.id),
                        format!("sha1 {h}, the recipe's {}", e.sha1),
                    );
                    continue;
                }
                if let Some(s) = staged.get_mut(li) {
                    *s = Some((p.clone(), n));
                }
                *o.staged.entry(label.clone()).or_insert(0) += 1;
            }
        }
    }
    if !o.failures.is_empty() {
        return Ok(());
    }

    // 4. extension ops, in recipe order
    let mut by_name: HashMap<String, PathBuf> = HashMap::new();
    for (e, s) in recipe.entries.iter().zip(staged.iter()) {
        if let Some((p, _)) = s {
            by_name.insert(e.name.to_ascii_lowercase(), p.clone());
        }
    }
    for (li, e) in recipe.entries.iter().enumerate() {
        let Op::Ext { kind, .. } = &e.op else { continue };
        let h = opts
            .handlers
            .iter()
            .find(|h| h.kind() == kind.as_str())
            .ok_or_else(|| format!("no handler for `{kind}`"))?;
        let p = stage.join(format!("op{li}.bin"));
        let file = File::create(&p).map_err(|err| format!("{}: {err}", p.display()))?;
        let mut w = HashingWriter::new(BufWriter::new(file), HashAlgo::Sha1);
        let cx = OpCx {
            recipe,
            sources,
            container,
            staged: &by_name,
            read: &read_files,
        };
        if let Err(err) = h.produce(&cx, e, &mut w) {
            o.fail(&e.name, kind, None, err);
            continue;
        }
        let (mut bw, d, n) = w.finish();
        bw.flush().map_err(|err| err.to_string())?;
        o.stage_bytes += n;
        if d.hex != e.sha1 {
            o.fail(&e.name, kind, None, format!("sha1 {}, the recipe's {}", d.hex, e.sha1));
            continue;
        }
        by_name.insert(e.name.to_ascii_lowercase(), p.clone());
        if let Some(s) = staged.get_mut(li) {
            *s = Some((p, n));
        }
        *o.staged.entry(kind.clone()).or_insert(0) += 1;
    }
    if !o.failures.is_empty() {
        return Ok(());
    }
    for (e, s) in recipe.entries.iter().zip(staged.iter()) {
        if e.op != Op::Deleted && s.is_none() {
            return Err(format!("{}: {} not staged", recipe.target, e.name));
        }
    }

    // 5. the target, hashed as it is written
    if let Some(p) = out.parent() {
        fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    let tmp = PathBuf::from(format!("{}.assembling", out.display()));
    let file = File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let mut w = HashingWriter::new(BufWriter::with_capacity(1 << 20, file), recipe.file.algo);
    let written = container
        .write(recipe, staged, &mut w)
        .and_then(|()| w.flush().map_err(|e| format!("{}: {e}", tmp.display())));
    let (bw, d, n) = w.finish();
    drop(bw);
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    o.file_identical = d == recipe.file && n == recipe.file_len;
    o.file = Some((d.clone(), n));
    if !o.file_identical && opts.file_check == FileCheck::Require {
        let _ = fs::remove_file(&tmp);
        o.fail(
            "",
            "file",
            None,
            format!(
                "assembled {} ({n} bytes), the recipe's {} ({} bytes)",
                d.text(),
                recipe.file.text(),
                recipe.file_len
            ),
        );
        return Ok(());
    }
    fs::rename(&tmp, out).map_err(|e| format!("{} -> {}: {e}", tmp.display(), out.display()))?;
    o.written = true;
    Ok(())
}
