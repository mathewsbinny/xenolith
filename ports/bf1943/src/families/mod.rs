//! The BF1943 family drivers (producers P4): Project OPFOR's Python `src/tools/ww2` builds of BF1943's own content,
//! made again in Rust from the player's files (round BF43-P4D, task BF43-PORT-12).
//!
//! Each driver is a faithful port of one Python build: the same inputs (the BF1943 XBLA package as extracted, the
//! stock BFBC2 game copy through the mesh viewer's index, BFBC2's partition catalogue) and the same outputs, byte for
//! byte. Their outputs are the made recipe entries of bfo's BF1943 module (`m:<group>`), proven against the entries
//! the WW2 rebuild made.
//!
//! | Python (`src/tools/ww2`) | here | group |
//! |---|---|---|
//! | `bf1943_weapons.py` | [`weapons`] | `weapons` |
//! | `bf1943_fx.py` (and `wake_level.port_sounds`) | [`fx`] | `fx`, `sounds` |
//! | `bf1943_vehicles.py` | [`vehicles`] | `vehicles` |
//! | `bf1943_objects.py --wake`, `wake_flags.py` | [`objects`] | `objects` |
//! | `anims.py` | [`rgl`] | `weapons` |
//! | `soldiers.py` | [`soldiers`] | `soldiers` |
//! | `kitbags.py` | [`kitbags`] | `kits` |
//! | `kits.py` | [`kits`] | `kits` |
//! | `animswap.py`, `bf1943import.Importer`, `weapons.edit` | [`anims`] | (shared) |
//!
//! [`Ctx`] holds what every driver reads: [`Src`] (BF1943's resources by lower-case name, the first bundle holding a
//! name wins: `bf1943import.Source`), the game copy's index, the catalogue, `dbxport`'s tables, the soldier
//! skeletons' bone tables, and the partitions the effects driver ported (`bf1943_fx.ported()`).

#![allow(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "resource keys compared as the Python compared them: lower-case keys, or the bundles' own spelling"
)]

pub mod anims;
pub mod attachments;
pub mod bazooka;
pub mod duplicates;
pub mod fx;
pub mod geo;
pub mod glb;
pub mod grime;
pub mod iron;
pub mod kitbags;
pub mod kits;
pub mod m1897;
pub mod melee;
pub mod nprng;
pub mod objects;
pub mod rgl;
pub mod rgproj;
pub mod rgrenades;
pub mod rifles;
pub mod scopes;
pub mod shingunto;
pub mod soldiers;
pub mod tree;
pub mod type100;
pub mod type38;
pub mod vehicles;
pub mod w97;
pub mod weapons;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use frostbite_core::fbrb;
use x360_frostbite::dbxcatalogue::view::Cat;
use x360_frostbite::dbxport::rules::Rules;
use x360_frostbite::dbxport::{Bones, Id};
use x360_frostbite::effectport;
use x360_frostbite::granny;
use x360_frostbite_shaders::meshport;
use x360_frostbite_shaders::meshview::Index;

use crate::Bf1943Error;

/// A driver's failure (the Python's `SystemExit` / exception text).
pub(crate) fn fail<T>(s: impl Into<String>) -> Result<T, Bf1943Error> {
    Err(Bf1943Error::Pipeline(s.into()))
}

/// BF1943's resources (`bf1943import.Source`): lower-case name -> (bundle, entry name, type), the first bundle in
/// `os.walk` order holding a name (each folder's files sorted, then its sub-folders) winning.
pub struct Src {
    bundles: Vec<PathBuf>,
    map: HashMap<String, (usize, effectport::Entry)>,
    memo: Mutex<HashMap<String, Vec<u8>>>,
    /// The bundles whose partitions were all read into `memo` (on the first partition read from each).
    dbx_read: Mutex<HashSet<usize>>,
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), Bf1943Error> {
    let rd = std::fs::read_dir(dir).map_err(|e| Bf1943Error::Pipeline(format!("{}: {e}", dir.display())))?;
    let mut v: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    v.sort();
    let (files, dirs): (Vec<_>, Vec<_>) = v.into_iter().partition(|p| p.is_file());
    out.extend(files.into_iter().filter(|p| p.extension().is_some_and(|x| x == "fbrb")));
    for d in dirs {
        walk(&d, out)?;
    }
    Ok(())
}

impl Src {
    /// The source in `dist/xenon` (the extracted XBLA package, Xbox 360 data).
    ///
    /// # Errors
    /// A folder that cannot be read, or one with no bundle.
    pub fn open(xenon: &Path) -> Result<Self, Bf1943Error> {
        let mut paths = Vec::new();
        walk(xenon, &mut paths)?;
        let mut bundles = Vec::new();
        let mut map = HashMap::new();
        for b in paths {
            // the bundles of another layout (fbrb1943 refuses three) are left out
            let Ok(h) = fbrb::entries_path(&b) else { continue };
            let bi = bundles.len();
            bundles.push(b);
            for e in h.entries.iter().filter(|e| !e.is_deleted()) {
                map.entry(e.name.to_lowercase()).or_insert_with(|| {
                    (
                        bi,
                        effectport::Entry {
                            name: e.name.clone(),
                            kind: Some(e.type_name.clone()),
                        },
                    )
                });
            }
        }
        if map.is_empty() {
            return fail(format!("{}: no BF1943 bundles in it", xenon.display()));
        }
        Ok(Self {
            bundles,
            map,
            memo: Mutex::new(HashMap::new()),
            dbx_read: Mutex::new(HashSet::new()),
        })
    }

    /// The first key in the source's order (`bf1943import.Source.entries`: the bundles in walk order, each one's
    /// entries in its order, a name counted at its first bundle) whose key and type `pred` takes.
    ///
    /// # Errors
    /// A bundle that does not read.
    pub fn first_where(&self, pred: &dyn Fn(&str, &str) -> bool) -> Result<Option<String>, Bf1943Error> {
        for (bi, b) in self.bundles.iter().enumerate() {
            let h = fbrb::entries_path(b).map_err(|e| Bf1943Error::Pipeline(format!("{}: {e}", b.display())))?;
            for e in h.entries.iter().filter(|e| !e.is_deleted()) {
                let k = e.name.to_lowercase();
                if self.map.get(&k).is_some_and(|(i, _)| *i == bi) && pred(&k, &e.type_name) {
                    return Ok(Some(k));
                }
            }
        }
        Ok(None)
    }

    /// Whether the source has the entry (lower-case key).
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    /// The entry's name as its bundle spells it and its type.
    #[must_use]
    pub fn entry(&self, key: &str) -> Option<&effectport::Entry> {
        self.map.get(key).map(|(_, e)| e)
    }

    /// Reads every entry whose key starts with one of `prefixes` (lower case) in one pass per bundle, so that later
    /// reads come from memory.
    ///
    /// # Errors
    /// A bundle that does not read.
    pub fn preload(&self, prefixes: &[&str]) -> Result<(), Bf1943Error> {
        let mut by: BTreeMap<usize, Vec<(String, String)>> = BTreeMap::new();
        #[allow(
            clippy::iter_over_hash_type,
            reason = "grouped per bundle; the read order does not matter"
        )]
        for (k, (bi, e)) in &self.map {
            if prefixes.iter().any(|p| k.starts_with(p)) {
                by.entry(*bi).or_default().push((k.clone(), e.name.clone()));
            }
        }
        for (bi, items) in by {
            let names: Vec<&str> = items.iter().map(|(_, n)| n.as_str()).collect();
            let path = self.bundles.get(bi).map_or_else(PathBuf::new, Clone::clone);
            let data = fbrb::read_path_uncached(&path, &names)
                .map_err(|e| Bf1943Error::Pipeline(format!("{}: {e}", path.display())))?;
            let mut m = self
                .memo
                .lock()
                .map_err(|_| Bf1943Error::Pipeline("source lock".into()))?;
            for ((k, _), d) in items.into_iter().zip(data) {
                m.insert(k, d);
            }
        }
        Ok(())
    }

    /// The entry's bytes (`Source.data(key)`).
    ///
    /// # Errors
    /// An entry the source lacks, or a bundle that does not read.
    pub fn data(&self, key: &str) -> Result<Vec<u8>, Bf1943Error> {
        if let Some(d) = self.memo.lock().ok().and_then(|m| m.get(key).cloned()) {
            return Ok(d);
        }
        let Some((bi, e)) = self.map.get(key) else {
            return fail(format!("{key}: not in the BF1943 source"));
        };
        let path = self.bundles.get(*bi).map_or_else(PathBuf::new, Clone::clone);
        // a partition: every partition of its bundle in the same pass (one bundle pass instead of one per partition:
        // the porters walk partitions by the hundred, and a bundle read decompresses up to the entry)
        if key.ends_with(".dbx") && self.dbx_read.lock().is_ok_and(|mut s| s.insert(*bi)) {
            let mut keys: Vec<(&str, &str)> = self
                .map
                .iter()
                .filter(|(k, (b, _))| b == bi && k.ends_with(".dbx"))
                .map(|(k, (_, e))| (k.as_str(), e.name.as_str()))
                .collect();
            keys.sort_unstable();
            let names: Vec<&str> = keys.iter().map(|(_, n)| *n).collect();
            let data = fbrb::read_path_uncached(&path, &names)
                .map_err(|er| Bf1943Error::Pipeline(format!("{}: {er}", path.display())))?;
            let mut m = self
                .memo
                .lock()
                .map_err(|_| Bf1943Error::Pipeline("source lock".into()))?;
            for ((k, _), d) in keys.into_iter().zip(data) {
                m.entry(k.to_owned()).or_insert(d);
            }
            if let Some(d) = m.get(key) {
                return Ok(d.clone());
            }
        }
        let d = fbrb::read_path_uncached(&path, &[e.name.as_str()])
            .map_err(|er| Bf1943Error::Pipeline(format!("{}: {er}", path.display())))?
            .into_iter()
            .next()
            .unwrap_or_default();
        if let Ok(mut m) = self.memo.lock() {
            m.insert(key.to_owned(), d.clone());
        }
        Ok(d)
    }

    /// Forgets the entries read so far.
    pub fn drop_memo(&self) {
        if let Ok(mut m) = self.memo.lock() {
            m.clear();
        }
        if let Ok(mut s) = self.dbx_read.lock() {
            s.clear();
        }
    }
}

impl meshport::Source for Src {
    fn entry(&self, key: &str) -> Option<(&str, &str)> {
        self.map
            .get(key)
            .map(|(_, e)| (e.kind.as_deref().unwrap_or(""), e.name.as_str()))
    }
    fn data(&self, key: &str) -> Option<Vec<u8>> {
        Src::data(self, key).ok()
    }
    fn keys(&self) -> Vec<&str> {
        self.map.keys().map(String::as_str).collect()
    }
}

impl effectport::Source for Src {
    fn entry(&self, key: &str) -> Option<&effectport::Entry> {
        Src::entry(self, key)
    }
    fn keys(&self) -> Vec<&str> {
        self.map.keys().map(String::as_str).collect()
    }
    fn data(&self, key: &str) -> effectport::Res<Vec<u8>> {
        Src::data(self, key).map_err(|e| effectport::Error::Value(e.to_string()))
    }
}

/// The soldier skeleton (`characters/skeletons/ske01.res`).
pub const SOLDIER: &str = "characters/skeletons/ske01.res";

/// What every driver reads.
pub struct Ctx<'a> {
    /// BF1943's resources.
    pub src: &'a Src,
    /// The game copy's index (`meshview.Index`).
    pub ix: &'a Index,
    /// BFBC2's partition catalogue.
    pub cat: &'a Cat,
    /// `dbxport.py`'s tables.
    pub rules: Rules,
    /// The soldier skeletons' bone tables (`dbxport.BoneTables.ske01`).
    pub bones: Bones,
    /// `Importer.soldier_map()`: {BF1943 bone index: BFBC2 bone index} and the BF1943 soldier's bone names.
    pub soldier_map: HashMap<u32, u32>,
    /// The BF1943 soldier's bone names.
    pub soldier_names: HashSet<String>,
    /// The partitions the effects driver ported (`bf1943_fx.ported()`, lower case).
    pub fx: HashSet<String>,
    /// The game copy's reads, each once (`Importer.game_read`).
    reads: Mutex<HashMap<String, Option<Vec<u8>>>>,
}

impl<'a> Ctx<'a> {
    /// The context over a source, an index and a catalogue.
    ///
    /// # Errors
    /// A soldier skeleton missing in either game, or one that does not read.
    pub fn new(src: &'a Src, ix: &'a Index, cat: &'a Cat, fx: HashSet<String>) -> Result<Self, Bf1943Error> {
        let bf = src.data(SOLDIER)?;
        let Some(pc) = ix.read(SOLDIER) else {
            return fail(format!("the game copy has no {SOLDIER}"));
        };
        let source = granny::convert::bone_names(&bf).map_err(|e| Bf1943Error::Pipeline(format!("ske01: {e}")))?;
        let target = granny::convert::bone_names(&pc).map_err(|e| Bf1943Error::Pipeline(format!("ske01: {e}")))?;
        let soldier_map =
            granny::convert::bone_map(&bf, &pc).map_err(|e| Bf1943Error::Pipeline(format!("ske01: {e}")))?;
        let at = target
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), i128::try_from(i).unwrap_or(-1)))
            .collect();
        let bones = Bones {
            source: source.clone(),
            target_len: target.len(),
            at,
            skeleton: "characters/skeletons/ske01".to_owned(),
        };
        Ok(Self {
            src,
            ix,
            cat,
            rules: Rules::default(),
            bones,
            soldier_map,
            soldier_names: source.into_iter().collect(),
            fx,
            reads: Mutex::new(HashMap::new()),
        })
    }

    /// `ix.read(name)`, each name read once.
    #[must_use]
    pub fn game_read(&self, name: &str) -> Option<Vec<u8>> {
        if let Some(v) = self.reads.lock().ok().and_then(|m| m.get(name).cloned()) {
            return v;
        }
        let v = self.ix.read(name);
        if let Ok(mut m) = self.reads.lock() {
            m.insert(name.to_owned(), v.clone());
        }
        v
    }

    /// `ix.read(name)` that must be there.
    ///
    /// # Errors
    /// The game copy lacks it.
    pub fn stock(&self, name: &str) -> Result<Vec<u8>, Bf1943Error> {
        self.game_read(name)
            .map_or_else(|| fail(format!("the game copy has no {name}")), Ok)
    }

    /// The class defaults the ports take (the catalogue's own).
    #[must_use]
    pub fn defaults(&self) -> &HashMap<String, (String, Id)> {
        &self.cat.defaults
    }
}

/// A driver's output: files by the name they are written under (`animswap.write(out, name, data)`), in name order.
#[derive(Debug, Default, Clone)]
pub struct Out {
    /// name -> bytes.
    pub files: BTreeMap<String, Vec<u8>>,
    /// The driver's log lines.
    pub log: Vec<String>,
}

impl Out {
    /// `animswap.write(out, name, data)`: a name written before in another case keeps its first spelling (a
    /// Windows folder's).
    pub fn write(&mut self, name: &str, data: Vec<u8>) {
        let other = if self.files.contains_key(name) {
            None
        } else {
            self.files.keys().find(|k| k.eq_ignore_ascii_case(name)).cloned()
        };
        if let Some(k) = other {
            self.files.insert(k, data);
            return;
        }
        self.files.insert(name.to_owned(), data);
    }

    /// The bytes written under `name` (any case: the Python wrote to a Windows folder).
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Vec<u8>> {
        self.files.get(name).or_else(|| {
            self.files
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v)
        })
    }

    /// A log line.
    pub fn say(&mut self, s: impl Into<String>) {
        self.log.push(s.into());
    }
}

/// `meshview.Index(root)` over a BFBC2 game copy (a stock install, or bfo's layout), built in memory: nothing is
/// written into the game copy.
#[must_use]
pub fn index(root: &Path) -> Index {
    use x360_frostbite_shaders::{meshindex, meshview};
    let root = root.to_string_lossy();
    let bundles: Vec<String> = meshview::cache::bundles(&root).into_iter().map(|(_, b)| b).collect();
    let ix = meshindex::build(&bundles);
    Index::from_tables(meshview::cache::tables(&ix, &bundles))
}

/// `dbxcatalogue.load(ix, exe)`: BFBC2's catalogue over every partition the index names (FbrbTool's build overlays
/// left out), read from the cache file `cache` when it is this game copy's, else built and written there
/// (`cache::in_work(install)` in bfo).
///
/// # Errors
/// The catalogue's build refused, or its kept partitions no longer read.
#[allow(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "the index's keys are lower case"
)]
pub fn catalogue(
    ix: &Index,
    exe: Option<&Path>,
    root: &Path,
    cache: Option<&Path>,
    log: &mut dyn FnMut(&str),
) -> Result<Cat, Bf1943Error> {
    use x360_frostbite::dbxcatalogue::{cache as cc, view};
    let mut jobs: Vec<(String, Vec<String>)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for (k, b, n) in ix.rows() {
        if !k.ends_with(".dbx") || b.to_lowercase().contains("build_overlay") {
            continue;
        }
        let i = *at.entry(b.to_owned()).or_insert_with(|| {
            jobs.push((b.to_owned(), Vec::new()));
            jobs.len() - 1
        });
        if let Some(j) = jobs.get_mut(i) {
            j.1.push(n.to_owned());
        }
    }
    let exe_s = exe.map(|p| p.to_string_lossy().into_owned());
    let root_s = root.to_string_lossy().into_owned();
    let mut say = |_: cc::Said, l: &str| log(l);
    let Some(loaded) = cc::load(&jobs, exe_s.as_deref(), &root_s, cache, &mut say) else {
        return fail("the catalogue's build refused a bundle");
    };
    view::from_built(&loaded.catalogue.built, loaded.catalogue.exe_names).map_err(Bf1943Error::Pipeline)
}

/// `opforcore.guid.guid('ww2', name, old.upper())` (`attachments.guid`).
#[must_use]
pub fn ww2_guid(name: &str, old: &str) -> String {
    crate::made::uuid5_url(&format!("opfor-ww2:{name}:{}", old.to_uppercase()))
}

/// The game copy's index as the effect and sound porters ask it (`ix.where` / `ix.read`).
pub struct StockIx<'a>(pub &'a Index);

impl effectport::Stock for StockIx<'_> {
    fn locate(&self, low: &str) -> Option<(&str, &str)> {
        self.0.locate(low)
    }

    fn names(&self) -> Vec<&str> {
        self.0.rows().map(|r| r.0).collect()
    }

    fn read(&self, name: &str) -> effectport::Res<Option<Vec<u8>>> {
        Ok(self.0.read(name))
    }
}

/// A value as Python's `json.dump` writes it (key order kept; the drivers' manifests and work reports).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PyJson {
    /// `None`.
    Null,
    /// A `str`.
    Str(String),
    /// An `int`.
    Int(i64),
    /// A `bool`.
    Bool(bool),
    /// A `list`.
    List(Vec<PyJson>),
    /// A `dict`, in insertion order.
    Obj(Vec<(String, PyJson)>),
}

impl PyJson {
    /// `Str` of anything string-like.
    #[must_use]
    pub fn s(v: impl Into<String>) -> Self {
        Self::Str(v.into())
    }

    /// `Str`, or `Null` for `None`.
    #[must_use]
    pub fn opt(v: Option<&String>) -> Self {
        v.map_or(Self::Null, |s| Self::Str(s.clone()))
    }

    /// A list of strings.
    #[must_use]
    pub fn strs<S: AsRef<str>>(v: &[S]) -> Self {
        Self::List(v.iter().map(|s| Self::Str(s.as_ref().to_owned())).collect())
    }

    /// `json.dump(v, f, indent=indent)` (`ensure_ascii`), as written in text mode on Windows (CRLF).
    #[must_use]
    pub fn dump(&self, indent: usize) -> String {
        let mut o = String::new();
        self.put(&mut o, indent, 0);
        o.replace('\n', "\r\n")
    }

    fn put(&self, o: &mut String, ind: usize, depth: usize) {
        let pad = |o: &mut String, d: usize| {
            o.push('\n');
            o.extend(std::iter::repeat_n(' ', ind * d));
        };
        match self {
            Self::Null => o.push_str("null"),
            Self::Int(i) => o.push_str(&i.to_string()),
            Self::Bool(v) => o.push_str(if *v { "true" } else { "false" }),
            Self::Str(s) => py_str(o, s),
            Self::List(v) if v.is_empty() => o.push_str("[]"),
            Self::Obj(v) if v.is_empty() => o.push_str("{}"),
            Self::List(v) => {
                o.push('[');
                for (i, x) in v.iter().enumerate() {
                    if i > 0 {
                        o.push(',');
                    }
                    pad(o, depth + 1);
                    x.put(o, ind, depth + 1);
                }
                pad(o, depth);
                o.push(']');
            }
            Self::Obj(v) => {
                o.push('{');
                for (i, (k, x)) in v.iter().enumerate() {
                    if i > 0 {
                        o.push(',');
                    }
                    pad(o, depth + 1);
                    py_str(o, k);
                    o.push_str(": ");
                    x.put(o, ind, depth + 1);
                }
                pad(o, depth);
                o.push('}');
            }
        }
    }
}

/// A string as `json.dumps` writes it with `ensure_ascii`.
fn py_str(o: &mut String, s: &str) {
    use std::fmt::Write as _;
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str(r#"\""#),
            '\\' => o.push_str(r"\\"),
            '\n' => o.push_str(r"\n"),
            '\r' => o.push_str(r"\r"),
            '\t' => o.push_str(r"\t"),
            '\u{8}' => o.push_str(r"\b"),
            '\u{c}' => o.push_str(r"\f"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut b = [0u16; 2];
                for u in c.encode_utf16(&mut b) {
                    let _ = write!(o, r"\u{u:04x}");
                }
            }
            c => o.push(c),
        }
    }
    o.push('"');
}

/// A `serde_json` value as `json.dump(v, f, indent=indent)` writes it into a file opened in text mode on Windows:
/// `ensure_ascii`, Python's float `repr`, CRLF line ends, no newline at the end. Objects keep their own key order:
/// this crate turns on `serde_json`'s `preserve_order`, so a map lists its keys as the code inserted them, which is
/// the order the Python's dicts had (round HK-CODE: the vehicles' and objects' work reports).
#[must_use]
pub fn py_dump_value(v: &serde_json::Value, indent: usize) -> String {
    fn put(v: &serde_json::Value, o: &mut String, ind: usize, depth: usize) {
        use serde_json::Value;
        let pad = |o: &mut String, d: usize| {
            o.push('\n');
            o.extend(std::iter::repeat_n(' ', ind * d));
        };
        match v {
            Value::Null => o.push_str("null"),
            Value::Bool(b) => o.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
                (Some(i), _, _) => o.push_str(&i.to_string()),
                (None, Some(u), _) => o.push_str(&u.to_string()),
                (None, None, Some(f)) => o.push_str(&x360_frostbite::shader::pyrepr::float_repr(f)),
                (None, None, None) => o.push_str(&n.to_string()),
            },
            Value::String(s) => py_str(o, s),
            Value::Array(a) if a.is_empty() => o.push_str("[]"),
            Value::Object(m) if m.is_empty() => o.push_str("{}"),
            Value::Array(a) => {
                o.push('[');
                for (i, x) in a.iter().enumerate() {
                    if i > 0 {
                        o.push(',');
                    }
                    pad(o, depth + 1);
                    put(x, o, ind, depth + 1);
                }
                pad(o, depth);
                o.push(']');
            }
            Value::Object(m) => {
                o.push('{');
                for (i, (k, x)) in m.iter().enumerate() {
                    if i > 0 {
                        o.push(',');
                    }
                    pad(o, depth + 1);
                    py_str(o, k);
                    o.push_str(": ");
                    put(x, o, ind, depth + 1);
                }
                pad(o, depth);
                o.push('}');
            }
        }
    }
    let mut o = String::new();
    put(v, &mut o, indent, 0);
    o.replace('\n', "\r\n")
}

#[cfg(test)]
mod tests {
    use super::py_dump_value;
    use serde_json::json;

    /// `json.dump({"b": [1, 0.5, 1e-05, None], "a": {}, "é": "x\"y", "c": []}, f, indent=1)` in text mode.
    #[test]
    fn py_dump_value_writes_what_python_writes() {
        let v = json!({"b": [1, 0.5, 1e-05, null], "a": {}, "\u{e9}": "x\"y", "c": []});
        let want = "{\r\n \"b\": [\r\n  1,\r\n  0.5,\r\n  1e-05,\r\n  null\r\n ],\r\n \"a\": {},\r\n \"\\u00e9\": \"x\\\"y\",\r\n \"c\": []\r\n}";
        assert_eq!(py_dump_value(&v, 1), want);
    }

    /// The order is the code's insertion order, not sorted (`preserve_order`), as Python's dicts.
    #[test]
    fn a_map_keeps_its_insertion_order() {
        let mut m = serde_json::Map::new();
        m.insert("zeta".into(), json!(1));
        m.insert("alpha".into(), json!(2));
        assert_eq!(
            py_dump_value(&serde_json::Value::Object(m), 1),
            "{\r\n \"zeta\": 1,\r\n \"alpha\": 2\r\n}"
        );
    }
}
