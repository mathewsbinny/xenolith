//! The recipe model and its text form: format 2 read and written, BF1943's format 1 read (and written back
//! unchanged for the files it can express).

use std::fmt::Write as _;

/// The format version this crate writes.
pub const FORMAT: u32 = 2;

/// The only family that has a format-1 file: BF1943's recipes of round BF43-SETUP-01.
pub const V1_FAMILY: &str = "bf1943";

/// The op kinds format 2 reserves for the later ops of the generator (ONS-PORT-01c / 01d / 01e): parsed into
/// [`Op::Ext`] like any other extension op, listed here so the docs and the writer agree on the names.
pub const RESERVED_EXT_KINDS: &[&str] = &["dbx", "shdb", "apt", "conv", "run"];

/// A hash algorithm a recipe names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HashAlgo {
    /// SHA-1 (entries, and the whole file in format 1).
    Sha1,
    /// SHA-256 (the whole file and the sources in format 2).
    Sha256,
}

impl HashAlgo {
    /// The prefix in the text form.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
        }
    }

    /// The length of its digest in hex digits.
    #[must_use]
    pub const fn hex_len(self) -> usize {
        match self {
            Self::Sha1 => 40,
            Self::Sha256 => 64,
        }
    }
}

/// A digest: algorithm and lower-case hex.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Digest {
    /// The algorithm.
    pub algo: HashAlgo,
    /// The digest in lower-case hex.
    pub hex: String,
}

impl Digest {
    /// A digest from its parts; the hex is lower-cased.
    #[must_use]
    pub fn new(algo: HashAlgo, hex: &str) -> Self {
        Self {
            algo,
            hex: hex.to_ascii_lowercase(),
        }
    }

    /// `sha256:<hex>` or `sha1:<hex>`.
    ///
    /// # Errors
    /// Another prefix, or hex of the wrong length.
    pub fn parse(s: &str) -> Result<Self, String> {
        let (a, h) = s.split_once(':').ok_or_else(|| format!("digest `{s}`: <algo>:<hex>"))?;
        let algo = match a {
            "sha1" => HashAlgo::Sha1,
            "sha256" => HashAlgo::Sha256,
            other => return Err(format!("digest algorithm `{other}`")),
        };
        Self::checked(algo, h)
    }

    fn checked(algo: HashAlgo, h: &str) -> Result<Self, String> {
        if h.len() != algo.hex_len() || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("{} digest `{h}`", algo.name()));
        }
        Ok(Self::new(algo, h))
    }

    /// The text form, `<algo>:<hex>`.
    #[must_use]
    pub fn text(&self) -> String {
        format!("{}:{}", self.algo.name(), self.hex)
    }
}

/// Where a source file is found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SourceKind {
    /// Under the player's stock BFBC2 PC folder (build 795745).
    Stock,
    /// Under a module's `ported` folder (format 1's `src ported`: xenolith `port-fbrb` output already on disk).
    Ported,
    /// An inner file of the player's Xbox packages, `<package id>:<path inside>`, found by its content hash.
    Xbox,
    /// xenolith `port-fbrb` of an earlier `xbox` source (the path is that source's id).
    Port,
    /// A file of DICE's BFBC2 Linux server (only if the user rules it in; design §2.8).
    Linux,
}

impl SourceKind {
    /// Every kind, in text order.
    pub const ALL: [Self; 5] = [Self::Stock, Self::Ported, Self::Xbox, Self::Port, Self::Linux];

    /// The name in the text form.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Stock => "stock",
            Self::Ported => "ported",
            Self::Xbox => "xbox",
            Self::Port => "port",
            Self::Linux => "linux",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == s)
    }
}

/// One source file of a recipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// Its id in the recipe (`S1`, `X1`; format 1's sources are `0`, `1` ...).
    pub id: String,
    /// Where it is found.
    pub kind: SourceKind,
    /// Its path under the kind's root, forward slashes (for [`SourceKind::Port`]: the ported source's id).
    pub path: String,
    /// The SHA-256 of the whole file, checked before any entry is read from it (format 2).
    pub hash: Option<Digest>,
}

/// What produces an entry's bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// A source's entry, byte for byte: under the entry's own name, or under `name`.
    Copy {
        /// The index of the source in [`Recipe::sources`].
        src: usize,
        /// The entry's name in the source when it differs.
        name: Option<String>,
    },
    /// The content-addressed made store (`<store>/<sha1[..2]>/<sha1>`), filled by producers; `group` names the
    /// producer family for reports (format 1's `m:<group>`).
    Made {
        /// The producer family.
        group: String,
    },
    /// A *deleted* marker: no bytes.
    Deleted,
    /// An op the assembler hands to a registered [`crate::OpHandler`] of that kind (`dbx`, `shdb`, `apt`, `conv`,
    /// `run`): `arg` is the rest of the op field (a body id, `<stage>:<source id>` ...).
    Ext {
        /// The op's kind.
        kind: String,
        /// Its argument, as written.
        arg: String,
    },
}

impl Op {
    /// A short label for reports: `copy`, `made`, `x` or the extension kind.
    #[must_use]
    pub fn kind(&self) -> &str {
        match self {
            Self::Copy { .. } => "copy",
            Self::Made { .. } => "made",
            Self::Deleted => "x",
            Self::Ext { kind, .. } => kind,
        }
    }
}

/// One entry of the target, in the target's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// What produces its bytes.
    pub op: Op,
    /// The SHA-1 of its bytes, lower-case hex (empty for a *deleted* marker).
    pub sha1: String,
    /// Its name in the target.
    pub name: String,
    /// The container's own columns after the name, `|`-joined and opaque to this crate (`FbRB`:
    /// `type|flags hex|size2|size`).
    pub meta: String,
}

/// A multi-line op body (`@<id> <kind>` ... `@end`): an extension op's data, read by its handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Body {
    /// The id ops refer to.
    pub id: String,
    /// The op kind it belongs to.
    pub kind: String,
    /// Its lines, verbatim.
    pub lines: Vec<String>,
}

/// A stage version the recipe's ops need (`needs stage <id> <version>`): part of an installer's cache key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Need {
    /// The stage id (xenolith's stage table).
    pub stage: String,
    /// Its output version.
    pub version: u32,
}

/// One target file's recipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipe {
    /// The family of the magic line (`ons`, `bf1943`).
    pub family: String,
    /// The format version the text had (1 or 2); [`Recipe::to_text`] always writes [`FORMAT`].
    pub version: u32,
    /// The recipe set id (`onslaught-r1`).
    pub set: Option<String>,
    /// The file's path under its module, forward slashes.
    pub target: String,
    /// The container format of the target and the sources (`fbrb`).
    pub container: String,
    /// The target file's digest.
    pub file: Digest,
    /// The target file's length.
    pub file_len: u64,
    /// The container's layout tokens, opaque to this crate.
    pub layout: String,
    /// The stage versions the ops need.
    pub needs: Vec<Need>,
    /// The source files.
    pub sources: Vec<Source>,
    /// The entries in target order.
    pub entries: Vec<Entry>,
    /// The op bodies.
    pub bodies: Vec<Body>,
}

fn id_ok(s: &str) -> bool {
    let mut b = s.bytes();
    b.next().is_some_and(|c| c.is_ascii_alphanumeric()) && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn kind_ok(s: &str) -> bool {
    let mut b = s.bytes();
    b.next().is_some_and(|c| c.is_ascii_lowercase())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'.' || c == b'-')
}

fn no_controls(s: &str) -> bool {
    !s.chars().any(char::is_control)
}

/// Windows' reserved device names: a path part that is one of them (with or without an extension) opens the
/// device, not a file.
const DEVICE_NAMES: &[&str] = &["con", "prn", "aux", "nul", "conin$", "conout$"];

fn is_device_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default().to_ascii_lowercase();
    let stem = stem.trim_end_matches(' ');
    if DEVICE_NAMES.contains(&stem) {
        return true;
    }
    // COM1-9 and LPT1-9 (and the superscript digits Windows also reserves)
    ["com", "lpt"].iter().any(|p| {
        stem.strip_prefix(p).is_some_and(|d| {
            matches!(
                d,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{b9}" | "\u{b2}" | "\u{b3}"
            )
        })
    })
}

/// Checks a relative path of a recipe (a target, or a source's path under its root): forward slashes, not empty,
/// no empty, `.` or `..` part, not starting with `/`, no `\`, no `:` (so no drive prefix), no control characters, no
/// part ending in `.` or a space (Windows drops those), no Windows device name (`CON`, `NUL`, `COM1` ...).
///
/// # Errors
/// What is wrong with it.
pub fn check_rel_path(p: &str) -> Result<(), String> {
    let why = if p.is_empty() {
        "empty"
    } else if !no_controls(p) {
        "a control character"
    } else if p.contains('\\') {
        "a backslash (forward slashes only)"
    } else if p.starts_with('/') {
        "an absolute path"
    } else if p.contains(':') {
        "a `:` (a drive or stream)"
    } else if p.split('/').any(|x| x.is_empty() || x == "." || x == "..") {
        "an empty, `.` or `..` part"
    } else if p.split('/').any(|x| x.ends_with(['.', ' '])) {
        "a part ending in `.` or a space"
    } else if p.split('/').any(is_device_name) {
        "a Windows device name"
    } else {
        return Ok(());
    };
    Err(format!("path `{p}`: {why}"))
}

/// Checks a source's path for its kind: [`check_rel_path`], with no spaces; an `xbox` source's is
/// `<package id>:<path inside>` (the package id ASCII letters and digits); a `port` source's is a source id.
///
/// # Errors
/// What is wrong with it.
pub fn check_source_path(kind: SourceKind, p: &str) -> Result<(), String> {
    if p.contains(' ') {
        return Err(format!("path `{p}`: a space"));
    }
    match kind {
        SourceKind::Port => {
            if id_ok(p) {
                Ok(())
            } else {
                Err(format!("port source path `{p}`: not a source id"))
            }
        }
        SourceKind::Xbox => {
            let (pkg, inner) = p
                .split_once(':')
                .ok_or_else(|| format!("xbox source path `{p}`: <package id>:<path>"))?;
            if pkg.is_empty() || !pkg.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(format!("xbox source path `{p}`: package id"));
            }
            check_rel_path(inner)
        }
        _ => check_rel_path(p),
    }
}

impl Recipe {
    /// A recipe with no sources or entries.
    #[must_use]
    pub fn new(family: &str, target: &str, file: Digest, file_len: u64, layout: &str) -> Self {
        Self {
            family: family.to_owned(),
            version: FORMAT,
            set: None,
            target: target.to_owned(),
            container: "fbrb".to_owned(),
            file,
            file_len,
            layout: layout.to_owned(),
            needs: Vec::new(),
            sources: Vec::new(),
            entries: Vec::new(),
            bodies: Vec::new(),
        }
    }

    /// Where the target is written under `root`: `<root>/<target>`, the target checked again ([`check_rel_path`]) and
    /// joined part by part, so the path stays under `root` whatever built the recipe.
    ///
    /// # Errors
    /// A target that would leave `root`.
    pub fn out_path(&self, root: &std::path::Path) -> Result<std::path::PathBuf, String> {
        use std::path::Component;
        check_rel_path(&self.target).map_err(|e| format!("target {e}"))?;
        let mut out = root.to_path_buf();
        for part in self.target.split('/') {
            let mut c = std::path::Path::new(part).components();
            if !matches!((c.next(), c.next()), (Some(Component::Normal(_)), None)) {
                return Err(format!("target `{}`: part `{part}` leaves the root", self.target));
            }
            out.push(part);
        }
        if !out.starts_with(root)
            || out.components().count() != root.components().count() + self.target.split('/').count()
        {
            return Err(format!("target `{}` leaves {}", self.target, root.display()));
        }
        Ok(out)
    }

    /// The index of the source with this id.
    #[must_use]
    pub fn source_index(&self, id: &str) -> Option<usize> {
        self.sources.iter().position(|s| s.id == id)
    }

    /// The body with this id.
    #[must_use]
    pub fn body(&self, id: &str) -> Option<&Body> {
        self.bodies.iter().find(|b| b.id == id)
    }

    /// The entries' counts by op kind (`copy`, `made`, `x`, extension kinds).
    #[must_use]
    pub fn op_counts(&self) -> std::collections::BTreeMap<String, usize> {
        let mut out = std::collections::BTreeMap::new();
        for e in &self.entries {
            *out.entry(e.op.kind().to_owned()).or_insert(0) += 1;
        }
        out
    }

    /// The recipe's text in format 2 (LF line ends).
    ///
    /// # Panics
    /// Never: writing to a `String` cannot fail.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        let w = &mut s;
        let _ = writeln!(w, "# {}-recipe {FORMAT}", self.family);
        if let Some(set) = &self.set {
            let _ = writeln!(w, "set {set}");
        }
        let _ = writeln!(w, "target {}", self.target);
        let _ = writeln!(w, "container {}", self.container);
        let _ = writeln!(w, "file {} {}", self.file.text(), self.file_len);
        let _ = writeln!(w, "layout {}", self.layout);
        for n in &self.needs {
            let _ = writeln!(w, "needs stage {} {}", n.stage, n.version);
        }
        for src in &self.sources {
            let _ = write!(w, "src {} {} {}", src.id, src.kind.name(), src.path);
            if let Some(h) = &src.hash {
                let _ = write!(w, " {}", h.text());
            }
            w.push('\n');
        }
        for e in &self.entries {
            let op = match &e.op {
                Op::Copy { src, name } => {
                    let id = self.sources.get(*src).map_or("?", |s| s.id.as_str());
                    match name {
                        Some(n) => format!("copy {id}={n}"),
                        None => format!("copy {id}"),
                    }
                }
                Op::Made { group } => format!("made {group}"),
                Op::Deleted => "x".to_owned(),
                Op::Ext { kind, arg } => format!("{kind} {arg}"),
            };
            let _ = writeln!(w, "e {op}|{}|{}|{}", e.sha1, e.name, e.meta);
        }
        for b in &self.bodies {
            let _ = writeln!(w, "@{} {}", b.id, b.kind);
            for l in &b.lines {
                let _ = writeln!(w, "{l}");
            }
            let _ = writeln!(w, "@end");
        }
        s
    }

    /// The recipe's text in BF1943's format 1, for a recipe that format can hold (sources `0`, `1` ... of kinds
    /// `stock` / `ported` without hashes, the file's SHA-1, only `copy` / `made` / `x` ops). A format-1 file read
    /// and written back is byte for byte the same.
    ///
    /// # Errors
    /// What format 1 cannot hold.
    pub fn to_v1_text(&self) -> Result<String, String> {
        if self.family != V1_FAMILY {
            return Err(format!("format 1 is BF1943's only, not `{}`", self.family));
        }
        if self.set.is_some() || !self.needs.is_empty() || !self.bodies.is_empty() || self.container != "fbrb" {
            return Err("format 1 has no set, needs, bodies or other container".into());
        }
        if self.file.algo != HashAlgo::Sha1 {
            return Err("format 1 names the file by SHA-1".into());
        }
        let mut s = String::new();
        let w = &mut s;
        let _ = writeln!(w, "# {V1_FAMILY}-recipe 1");
        let _ = writeln!(w, "target {}", self.target);
        let _ = writeln!(w, "file {} {}", self.file.hex, self.file_len);
        let _ = writeln!(w, "layout {}", self.layout);
        for (i, src) in self.sources.iter().enumerate() {
            if src.id != i.to_string()
                || src.hash.is_some()
                || !matches!(src.kind, SourceKind::Stock | SourceKind::Ported)
            {
                return Err(format!("source `{}` cannot be written in format 1", src.id));
            }
            let _ = writeln!(w, "src {} {}", src.kind.name(), src.path);
        }
        for e in &self.entries {
            let from = match &e.op {
                Op::Copy { src, name: None } => src.to_string(),
                Op::Copy { src, name: Some(n) } => format!("{src}={n}"),
                Op::Made { group } => format!("m:{group}"),
                Op::Deleted => "x".to_owned(),
                Op::Ext { kind, .. } => return Err(format!("op `{kind}` has no format-1 form")),
            };
            let _ = writeln!(w, "e {from}|{}|{}|{}", e.sha1, e.name, e.meta);
        }
        Ok(s)
    }

    /// Parses a recipe's text, format 2 or BF1943's format 1.
    ///
    /// # Errors
    /// A line that is not of the format, with its number; a format newer than this reader.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines().enumerate();
        let (family, version) = loop {
            let Some((i, raw)) = lines.next() else {
                return Err("not a recipe (empty)".into());
            };
            if raw.trim().is_empty() {
                continue;
            }
            break parse_magic(raw)
                .ok_or_else(|| format!("recipe line {}: not a recipe (no `# <family>-recipe <n>` line)", i + 1))?;
        };
        if version > FORMAT {
            return Err(format!(
                "recipe format {version} is newer than this reader (format {FORMAT}): update xenolith-recipe"
            ));
        }
        if version == 1 && family != V1_FAMILY {
            return Err(format!("format 1 is BF1943's only, not `{family}`"));
        }
        if version == 0 {
            return Err("recipe format 0".into());
        }
        let mut p = Parser {
            r: Recipe::new(&family, "", Digest::new(HashAlgo::Sha1, ""), 0, ""),
            seen: Seen::default(),
        };
        p.r.version = version;
        p.r.file.hex.clear();
        let mut body: Option<Body> = None;
        for (i, raw) in lines {
            let n = i + 1;
            if let Some(b) = body.as_mut() {
                if raw == "@end" {
                    if let Some(b) = body.take() {
                        p.r.bodies.push(b);
                    }
                } else {
                    b.lines.push(raw.to_owned());
                }
                continue;
            }
            if raw.is_empty() || raw.starts_with('#') {
                continue;
            }
            let bad = |what: &str| format!("recipe line {n}: {what}");
            if let Some(rest) = raw.strip_prefix('@') {
                if version == 1 {
                    return Err(bad("format 1 has no bodies"));
                }
                let (id, kind) = rest.split_once(' ').ok_or_else(|| bad("@<id> <kind>"))?;
                if !id_ok(id) || !kind_ok(kind) {
                    return Err(bad("body id or kind"));
                }
                if p.r.body(id).is_some() {
                    return Err(bad(&format!("body `{id}` twice")));
                }
                body = Some(Body {
                    id: id.to_owned(),
                    kind: kind.to_owned(),
                    lines: Vec::new(),
                });
                continue;
            }
            if !p.r.bodies.is_empty() {
                return Err(bad("only bodies may follow the first body"));
            }
            let (key, rest) = raw.split_once(' ').ok_or_else(|| bad("no value"))?;
            if version == 1 {
                p.v1_line(key, rest).map_err(|e| bad(&e))?;
            } else {
                p.v2_line(key, rest).map_err(|e| bad(&e))?;
            }
        }
        if let Some(b) = body {
            return Err(format!("body `{}` without `@end`", b.id));
        }
        let r = p.r;
        if r.target.is_empty() {
            return Err("recipe without a target".into());
        }
        if !p.seen.file {
            return Err("recipe without a `file` line".into());
        }
        // every extension op's body exists when its argument names one
        for e in &r.entries {
            if let Op::Ext { kind, arg } = &e.op
                && let Some(b) = r.body(arg)
                && &b.kind != kind
            {
                return Err(format!(
                    "entry {}: op `{kind}` names body `{arg}` of kind `{}`",
                    e.name, b.kind
                ));
            }
        }
        Ok(r)
    }
}

fn parse_magic(line: &str) -> Option<(String, u32)> {
    let rest = line.strip_prefix("# ")?;
    let (fam, v) = rest.split_once(' ')?;
    let fam = fam.strip_suffix("-recipe")?;
    if fam.is_empty() || !fam.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) {
        return None;
    }
    Some((fam.to_owned(), v.trim().parse().ok()?))
}

#[derive(Default)]
#[allow(clippy::struct_excessive_bools, reason = "one flag per header line seen")]
struct Seen {
    target: bool,
    file: bool,
    layout: bool,
    container: bool,
    set: bool,
}

struct Parser {
    r: Recipe,
    seen: Seen,
}

fn once(flag: &mut bool, key: &str) -> Result<(), String> {
    if *flag {
        return Err(format!("`{key}` twice"));
    }
    *flag = true;
    Ok(())
}

/// Splits an entry line's value: the op field, then `sha1|name|meta...`.
fn entry_fields(rest: &str) -> Result<(&str, &str, &str, &str), String> {
    let mut p = rest.splitn(4, '|');
    let (Some(op), Some(sha1), Some(name), Some(meta)) = (p.next(), p.next(), p.next(), p.next()) else {
        return Err("entry: <op>|<sha1>|<name>|<container columns>".into());
    };
    if !sha1.is_empty() && (sha1.len() != 40 || !sha1.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(format!("entry sha1 `{sha1}`"));
    }
    if name.is_empty() || !no_controls(name) || !no_controls(meta) {
        return Err("entry name or columns".into());
    }
    Ok((op, sha1, name, meta))
}

impl Parser {
    fn header_done(&self) -> Result<(), String> {
        if self.r.entries.is_empty() {
            Ok(())
        } else {
            Err("header lines must come before the entries".into())
        }
    }

    fn v1_line(&mut self, key: &str, rest: &str) -> Result<(), String> {
        match key {
            "target" => {
                once(&mut self.seen.target, key)?;
                check_rel_path(rest).map_err(|e| format!("target {e}"))?;
                rest.clone_into(&mut self.r.target);
            }
            "file" => {
                once(&mut self.seen.file, key)?;
                let (h, len) = rest.split_once(' ').ok_or("file <sha1> <length>")?;
                // BF1943's tests and hand-made recipes carry placeholder hashes (`00`): kept as written
                self.r.file = Digest::new(HashAlgo::Sha1, h);
                self.r.file_len = len.parse().map_err(|_| "file length")?;
            }
            "layout" => {
                once(&mut self.seen.layout, key)?;
                rest.clone_into(&mut self.r.layout);
            }
            "src" => {
                let (kind, path) = rest.split_once(' ').ok_or("src <kind> <path>")?;
                let kind = match kind {
                    "stock" => SourceKind::Stock,
                    "ported" => SourceKind::Ported,
                    other => return Err(format!("source kind `{other}`")),
                };
                check_source_path(kind, path).map_err(|e| format!("source {e}"))?;
                self.header_done()?;
                let id = self.r.sources.len().to_string();
                self.r.sources.push(Source {
                    id,
                    kind,
                    path: path.to_owned(),
                    hash: None,
                });
            }
            "e" => {
                let (from, sha1, name, meta) = entry_fields(rest)?;
                let op = if from == "x" {
                    Op::Deleted
                } else if let Some(g) = from.strip_prefix("m:") {
                    Op::Made { group: g.to_owned() }
                } else {
                    let (idx, other) = match from.split_once('=') {
                        Some((i, n)) => (i, Some(n.to_owned())),
                        None => (from, None),
                    };
                    let src: usize = idx.parse().map_err(|_| "source index")?;
                    if src >= self.r.sources.len() {
                        return Err("source index past the sources".into());
                    }
                    Op::Copy { src, name: other }
                };
                self.push_entry(op, sha1, name, meta)?;
            }
            other => return Err(format!("unknown key `{other}`")),
        }
        Ok(())
    }

    fn push_entry(&mut self, op: Op, sha1: &str, name: &str, meta: &str) -> Result<(), String> {
        if (op == Op::Deleted) != sha1.is_empty() {
            return Err("a *deleted* marker has no sha1, every other entry has one".into());
        }
        self.r.entries.push(Entry {
            op,
            sha1: sha1.to_ascii_lowercase(),
            name: name.to_owned(),
            meta: meta.to_owned(),
        });
        Ok(())
    }

    #[allow(clippy::too_many_lines, reason = "one arm per line kind")]
    fn v2_line(&mut self, key: &str, rest: &str) -> Result<(), String> {
        match key {
            "set" => {
                once(&mut self.seen.set, key)?;
                if !id_ok(&rest.replace(['-', '.'], "_")) {
                    return Err(format!("set id `{rest}`"));
                }
                self.r.set = Some(rest.to_owned());
            }
            "target" => {
                once(&mut self.seen.target, key)?;
                check_rel_path(rest).map_err(|e| format!("target {e}"))?;
                rest.clone_into(&mut self.r.target);
            }
            "container" => {
                once(&mut self.seen.container, key)?;
                if !kind_ok(rest) {
                    return Err(format!("container `{rest}`"));
                }
                rest.clone_into(&mut self.r.container);
            }
            "file" => {
                once(&mut self.seen.file, key)?;
                let (h, len) = rest.split_once(' ').ok_or("file <algo>:<hex> <length>")?;
                self.r.file = Digest::parse(h)?;
                self.r.file_len = len.parse().map_err(|_| "file length")?;
            }
            "layout" => {
                once(&mut self.seen.layout, key)?;
                rest.clone_into(&mut self.r.layout);
            }
            "needs" => {
                let mut t = rest.split(' ');
                let (Some("stage"), Some(id), Some(v), None) = (t.next(), t.next(), t.next(), t.next()) else {
                    return Err("needs stage <id> <version>".into());
                };
                if !kind_ok(id) {
                    return Err(format!("stage id `{id}`"));
                }
                let version = v.parse().map_err(|_| "stage version")?;
                if self.r.needs.iter().any(|n| n.stage == id) {
                    return Err(format!("stage `{id}` twice"));
                }
                self.r.needs.push(Need {
                    stage: id.to_owned(),
                    version,
                });
            }
            "src" => {
                self.header_done()?;
                let t: Vec<&str> = rest.split(' ').collect();
                let (id, kind, path, hash) = match t.as_slice() {
                    [id, kind, path] => (*id, *kind, *path, None),
                    [id, kind, path, h] => (*id, *kind, *path, Some(Digest::parse(h)?)),
                    _ => return Err("src <id> <kind> <path> [sha256:<hex>] (no spaces in a path)".into()),
                };
                if !id_ok(id) {
                    return Err(format!("source id `{id}`"));
                }
                if self.r.source_index(id).is_some() {
                    return Err(format!("source `{id}` twice"));
                }
                let kind = SourceKind::parse(kind).ok_or_else(|| format!("source kind `{kind}`"))?;
                if hash.as_ref().is_some_and(|h| h.algo != HashAlgo::Sha256) {
                    return Err("a source is named by SHA-256".into());
                }
                if kind == SourceKind::Port {
                    let of = self.r.source_index(path).and_then(|i| self.r.sources.get(i));
                    if of.is_none_or(|s| s.kind != SourceKind::Xbox) {
                        return Err(format!("port source `{id}`: `{path}` is not an earlier xbox source"));
                    }
                }
                check_source_path(kind, path).map_err(|e| format!("source {e}"))?;
                self.r.sources.push(Source {
                    id: id.to_owned(),
                    kind,
                    path: path.to_owned(),
                    hash,
                });
            }
            "e" => {
                let (op_field, sha1, name, meta) = entry_fields(rest)?;
                let (kind, arg) = match op_field.split_once(' ') {
                    Some((k, a)) => (k, a),
                    None => (op_field, ""),
                };
                let op = match kind {
                    "x" if arg.is_empty() => Op::Deleted,
                    "copy" => {
                        let (id, other) = match arg.split_once('=') {
                            Some((i, n)) => (i, Some(n.to_owned())),
                            None => (arg, None),
                        };
                        let src = self
                            .r
                            .source_index(id)
                            .ok_or_else(|| format!("copy from unknown source `{id}`"))?;
                        Op::Copy { src, name: other }
                    }
                    "made" if kind_ok(arg) => Op::Made { group: arg.to_owned() },
                    k if kind_ok(k) && !matches!(k, "x" | "made" | "copy") && !arg.is_empty() => Op::Ext {
                        kind: k.to_owned(),
                        arg: arg.to_owned(),
                    },
                    _ => return Err(format!("op `{op_field}`")),
                };
                self.push_entry(op, sha1, name, meta)?;
            }
            other => return Err(format!("unknown key `{other}`")),
        }
        Ok(())
    }
}

/// The file name of a target's recipe: `levels/ons_mp_002/level-00.fbrb` ->
/// `levels__ons_mp_002__level-00.fbrb.recipe` (format 1's rule; format 2 adds `.gz` when compressed).
#[must_use]
pub fn recipe_file_name(target: &str) -> String {
    format!("{}.recipe", target.replace('/', "__"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const S1: &str = "1111111111111111111111111111111111111111";
    const S2: &str = "2222222222222222222222222222222222222222";
    const H256: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn v2() -> String {
        format!(
            "# ons-recipe 2\nset onslaught-r1\ntarget levels/ons_mp_002/level-00.fbrb\ncontainer fbrb\n\
             file sha256:{H256} 1234\nlayout zipped=1\nneeds stage fbrb.container 1\n\
             src S1 stock Dist/win32/levels/mp_002/level-00.fbrb sha256:{H256}\n\
             src X1 xbox 454108A800000002:levels/ons_mp_002/level-00.fbrb sha256:{H256}\nsrc P1 port X1\n\
             e copy S1|{S1}|A/one.dbx|<non-resource>|00010000|3|3\n\
             e copy P1=Other/Name.dbx|{S2}|A/two.dbx|<non-resource>|00010000|3|3\n\
             e made shaders|{S1}|Levels/x/shaders.res|ShaderDatabase|00010000|5|5\n\
             e dbx D17|{S2}|A/three.dbx|<non-resource>|00010000|9|9\n\
             e x||Gone|*deleted*|00000000|0|0\n\
             @D17 dbx\nbase S1:A/three\n  set {{guid}}.Field = 1\n# not a comment here\n\n@end\n"
        )
    }

    #[test]
    fn format2_round_trips_byte_for_byte() {
        let text = v2();
        let r = Recipe::parse(&text).unwrap();
        assert_eq!(r.version, 2);
        assert_eq!(r.family, "ons");
        assert_eq!(r.set.as_deref(), Some("onslaught-r1"));
        assert_eq!(r.sources.len(), 3);
        assert_eq!(r.sources[2].kind, SourceKind::Port);
        assert_eq!(
            r.entries[1].op,
            Op::Copy {
                src: 2,
                name: Some("Other/Name.dbx".into())
            }
        );
        assert_eq!(
            r.entries[3].op,
            Op::Ext {
                kind: "dbx".into(),
                arg: "D17".into()
            }
        );
        assert_eq!(r.bodies[0].lines.len(), 4);
        assert_eq!(r.bodies[0].lines[3], "");
        assert_eq!(r.to_text(), text);
        assert_eq!(r.op_counts().get("copy"), Some(&2));
    }

    #[test]
    fn format1_reads_and_writes_back_unchanged() {
        let text = format!(
            "# bf1943-recipe 1\ntarget levels/x/level-00.fbrb\nfile {S1} 0\nlayout zipped=1\n\
             src stock Package/a.fbrb\nsrc ported dist/b.fbrb\ne 0|{S1}|A|T|00010000|1|1\n\
             e 1=B2|{S2}|B|T|00010000|1|1\ne m:vo|{S1}|C|T|00010000|1|1\ne x||D|*deleted*|00000000|0|0\n"
        );
        let r = Recipe::parse(&text).unwrap();
        assert_eq!(r.version, 1);
        assert_eq!(r.sources[1].id, "1");
        assert_eq!(r.entries[2].op, Op::Made { group: "vo".into() });
        assert_eq!(r.to_v1_text().unwrap(), text);
        // and into format 2 and back to the same model
        let r2 = Recipe::parse(&r.to_text()).unwrap();
        assert_eq!(r2.entries, r.entries);
        assert_eq!(r2.sources, r.sources);
        assert_eq!(r2.version, 2);
    }

    #[test]
    fn bad_recipes_are_refused_with_the_line() {
        let ok = v2();
        let cases = [
            (ok.replace("# ons-recipe 2", "# ons-recipe 3"), "newer"),
            (ok.replace("# ons-recipe 2", "# ons-recipe 1"), "BF1943's only"),
            (ok.replace("src P1 port X1", "src P1 port S1"), "not an earlier xbox"),
            (ok.replace("e copy S1|", "e copy Q9|"), "unknown source"),
            (ok.replace(&format!("|{S1}|A/one"), "|abc|A/one"), "entry sha1"),
            (ok.replace("@end\n", ""), "without `@end`"),
            (ok.replace("e dbx D17", "e apt D17"), "of kind `dbx`"),
            (
                ok.replace("layout zipped=1\n", "layout zipped=1\nlayout zipped=0\n"),
                "twice",
            ),
            (ok.replace("e x||Gone", &format!("e x|{S1}|Gone")), "deleted"),
            (format!("{ok}e x||late|*deleted*|00000000|0|0\n"), "only bodies"),
            ("hello\n".to_owned(), "not a recipe"),
        ];
        for (text, want) in cases {
            let e = Recipe::parse(&text).unwrap_err();
            assert!(e.contains(want), "{want}: {e}");
        }
    }

    #[test]
    fn targets_and_source_paths_that_leave_their_root_are_refused() {
        let ok = v2();
        let target = "target levels/ons_mp_002/level-00.fbrb";
        for bad in [
            "",
            "../../../Users/Public/evil.dll",
            "levels/../../x",
            "levels/./x",
            "levels//x",
            "levels/x/",
            "/abs/x",
            "C:/Windows/x",
            "C:x",
            "levels\\x",
            "levels/x:stream",
            "levels/CON",
            "levels/nul.fbrb",
            "levels/com1.txt",
            "levels/x./y",
            "levels/x /y",
            "levels/x\u{7}",
        ] {
            let text = ok.replace(target, &format!("target {bad}"));
            let e = Recipe::parse(&text).unwrap_err();
            assert!(e.contains("target") || e.contains("no value"), "{bad:?}: {e}");
        }
        let src = "src S1 stock Dist/win32/levels/mp_002/level-00.fbrb";
        for bad in ["../x.fbrb", "/x.fbrb", "C:/x.fbrb", "a//b", "a/./b", "a/aux"] {
            let e = Recipe::parse(&ok.replace(src, &format!("src S1 stock {bad}"))).unwrap_err();
            assert!(e.contains("source path"), "{bad}: {e}");
        }
        let xsrc = "src X1 xbox 454108A800000002:levels/ons_mp_002/level-00.fbrb";
        for bad in [
            "454108A800000002:../x",
            "454108A800000002:/x",
            ":levels/x",
            "45-41:levels/x",
            "levels/x",
            "454108A800000002:C:/x",
        ] {
            let e = Recipe::parse(&ok.replace(xsrc, &format!("src X1 xbox {bad}"))).unwrap_err();
            assert!(e.contains("source") && e.contains("path"), "{bad}: {e}");
        }
        // format 1 holds the same rule, and no spaces in a source path (format 2 cannot write one)
        let v1 = format!(
            "# bf1943-recipe 1\ntarget levels/x/level-00.fbrb\nfile {S1} 0\nlayout zipped=1\nsrc stock Package/a.fbrb\n"
        );
        assert!(Recipe::parse(&v1).is_ok());
        for (from, to) in [
            ("target levels/x/level-00.fbrb", "target ../x/level-00.fbrb"),
            ("target levels/x/level-00.fbrb", "target C:/x/level-00.fbrb"),
            ("src stock Package/a.fbrb", "src stock ../a.fbrb"),
            ("src stock Package/a.fbrb", "src stock Package/a b.fbrb"),
        ] {
            assert!(Recipe::parse(&v1.replace(from, to)).is_err(), "{to}");
        }
    }

    #[test]
    fn out_path_joins_under_the_root_only() {
        let mut r = Recipe::parse(&v2()).unwrap();
        let root = std::path::Path::new("install");
        assert_eq!(
            r.out_path(root).unwrap(),
            root.join("levels").join("ons_mp_002").join("level-00.fbrb")
        );
        for bad in ["../x", "/x", "C:/x", "a/../../x", ""] {
            r.target = bad.into();
            assert!(r.out_path(root).is_err(), "{bad}");
        }
    }

    #[test]
    fn format1_refuses_what_it_cannot_hold() {
        let r = Recipe::parse(&v2()).unwrap();
        assert!(r.to_v1_text().is_err());
    }

    #[test]
    fn file_names_follow_format1() {
        assert_eq!(
            recipe_file_name("levels/a/vo/en-00.fbrb"),
            "levels__a__vo__en-00.fbrb.recipe"
        );
    }
}
