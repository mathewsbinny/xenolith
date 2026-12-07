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
//! | `animswap.py`, `bf1943import.Importer`, `weapons.edit` | [`anims`] | (shared) |
//!
//! [`Ctx`] holds what every driver reads: [`Src`] (BF1943's resources by lower-case name, the first bundle holding a
//! name wins: `bf1943import.Source`), the game copy's index, the catalogue, `dbxport`'s tables, the soldier
//! skeletons' bone tables, and the partitions the effects driver ported (`bf1943_fx.ported()`).

pub mod anims;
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
        })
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
    /// `animswap.write(out, name, data)`.
    pub fn write(&mut self, name: &str, data: Vec<u8>) {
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
