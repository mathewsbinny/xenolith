//! `xenolith ons-recipe derive` (round ONS-PORT-01e): the Onslaught recipes, derived from a reference module and
//! checked by assembling every target byte for byte before they are written.
//!
//! Inputs: the reference module (`levels/`, `dist/levels/`, `ai/levels/` of the four levels), the player-side
//! sources (the stock PC install, build 795745, and the pinned Xbox package set, `data/onslaught-xbox-1.set`:
//! Update #3), and a scratch folder (the Xbox store, the port cache, the run store and the verify stage: EA bytes,
//! deleted by the caller).
//!
//! Per target bundle, each entry gets the first op that reproduces it, in this order (the frozen rules of recipe set
//! `onslaught-r1`):
//! 1. `x` for a *deleted* marker;
//! 2. `copy` of an entry with the same SHA-1 from a source bundle: stock PC before raw Xbox before ported Xbox; the
//!    same name before another name (`copy S1=<name>`); then the bundle holding most of the target's entries; then
//!    index order (stock `Package` then `Dist` in path order, then the set's bundles in pin order);
//! 3. `dbx` for a made `.dbx` partition: a delta against the bases [`dbx_candidates`] lists, the smallest body that
//!    applies back to the partition winning (ties: the first in that order);
//! 4. `shdb`, `apt` or `conv` (round ONS-PORT-01d, [`ext`]) for a made shader database, movie or Mark V resource
//!    of the Onslaught stages, when the op run in-process gives the entry's bytes;
//! 5. `run` for anything else, with the producer that makes it today and the round whose op replaces it
//!    ([`classify_run`]). The derive's check takes a `run` entry's bytes from the run store, filled here from the
//!    reference: it proves the recipe's slot and hash, not a producer.
//!
//! The 8 AI path data files are whole-file `copy` targets (`container file`) of the pinned Update #3 files.
#![allow(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "entry names are compared lower-cased"
)]
#![allow(
    clippy::indexing_slicing,
    reason = "only serde_json::Value is indexed: a missing key reads as null, never a panic"
)]
#![allow(clippy::type_complexity, reason = "local candidate tuples, read once")]
#![allow(clippy::format_push_string, reason = "SET.toml is a few lines")]
#![allow(clippy::unnecessary_literal_bound, reason = "the OpHandler trait's signature")]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::ons_ops::{AptOp, ConvOp};
use crate::ons_shdb::ShdbOp;
use frostbite_recipe::dbx::{self, BaseRef, DbxDelta, DeriveOptions, uuid5};
use frostbite_recipe::{Fbrb, FbrbFile, entry_hashes, layout_text, meta_of};
use serde_json::{Value, json};
use xenolith_recipe::hash::file_digest;
use xenolith_recipe::text::{Body, Digest, Entry, HashAlgo, Need, Op, Recipe, Source, SourceKind};
use xenolith_recipe::xbox::{Input, PackageSet, PortCache, Porter, XboxSources, XboxStore};
use xenolith_recipe::{
    Container, ContainerFile, FileCheck, HashMemo, OpCx, OpHandler, Options, Roots, WholeFile, assemble, made_path,
    recipe_file_name, to_gz,
};

mod ext;
mod provenance;

/// The recipe family (`# ons-recipe 2`).
pub const FAMILY: &str = "ons";
/// The recipe set this derive writes.
pub const SET_ID: &str = "onslaught-r1";
/// The recipe set a derive with the Xbox world writes (round ONS-PORT-01f): r1's rules, the stage-2 world from the Xbox
/// level ([`crate::ons_world`]), every changed entry a `world-source` row of `DIFFERENCES.toml`.
pub const SET_ID_XBOX_WORLD: &str = "onslaught-r2";
/// The four levels (`ons_mp_005gr` is excluded by the user's ruling).
pub const LEVELS: [&str; 4] = ["ons_mp_002", "ons_mp_004", "ons_mp_005", "ons_mp_008"];

/// What a derive reads and writes.
pub struct DeriveArgs<'a> {
    /// The reference module (holds `levels/`, `dist/levels/`, `ai/levels/`).
    pub reference: PathBuf,
    /// The stock PC BFBC2 folder (build 795745).
    pub bfbc2: PathBuf,
    /// The pinned Xbox package set.
    pub set: &'a PackageSet,
    /// The Xbox package files or folders.
    pub inputs: &'a [Input],
    /// The porter of `port` sources.
    pub porter: &'a dyn Porter,
    /// The `needs stage` lines of a recipe with `port` sources (the porter's stages and versions).
    pub port_needs: Vec<Need>,
    /// Scratch (store, port cache, run store, verify stage): EA bytes, the caller deletes it.
    pub scratch: PathBuf,
    /// The recipes folder written (`*.recipe.gz`, `SET.toml`, `derive-report.json`).
    pub out: PathBuf,
    /// The levels (default [`LEVELS`]).
    pub levels: Vec<String>,
    /// The deriving tool's revision (into `SET.toml`).
    pub tool_rev: String,
    /// The reference's name (into `SET.toml`).
    pub reference_name: String,
    /// Other packages to compare with the pinned files (the report says which pinned inputs each holds byte for
    /// byte: a recipe source is keyed by its content hash, so such a file serves as well).
    pub alternates: Vec<PathBuf>,
    /// The stage-2 world from the Xbox level instead of the reference's Linux server world (round ONS-PORT-01f).
    pub world_xbox: bool,
}

/// Which pinned inputs an alternate package holds byte for byte (same path, same SHA-256).
///
/// # Errors
/// The package cannot be read.
pub fn compare_alternate(set: &PackageSet, package: &Path) -> Result<Value, String> {
    let (info, _) = xenolith_recipe::xbox::identify(package)?;
    let got: HashMap<String, Digest> = xenolith_recipe::xbox::hash_package_files(package, &[])?
        .into_iter()
        .map(|(p, d, _)| (p.to_ascii_lowercase(), d))
        .collect();
    let (mut same, mut differ, mut missing) = (Vec::new(), Vec::new(), Vec::new());
    for f in &set.files {
        match got.get(&f.path.to_ascii_lowercase()) {
            Some(d) if *d == f.sha256 => same.push(f.path.clone()),
            Some(_) => differ.push(f.path.clone()),
            None => missing.push(f.path.clone()),
        }
    }
    Ok(json!({
        "package": package.file_name().map(|n| n.to_string_lossy().into_owned()),
        "display_name": info.display_name,
        "content_id": info.content_id,
        "identical": same.len(),
        "differ": differ.len(),
        "missing": missing.len(),
        "identical_files": same,
        "differing_files": differ,
        "missing_files": missing,
    }))
}

// ---------------------------------------------------------------- the source index

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Stock,
    Xbox,
    Port,
}

struct Bundle {
    kind: Kind,
    /// The recipe source path (stock: under the BFBC2 folder; xbox: `<pkg>:<path>`; port: the xbox source's path).
    rel: String,
    file: PathBuf,
    /// Xbox and port: known; stock: hashed when first used.
    sha256: Option<Digest>,
    /// A port's raw Xbox bundle.
    of: Option<usize>,
}

#[derive(Default)]
struct Index {
    bundles: Vec<Bundle>,
    by_name: HashMap<(String, String), Vec<usize>>,
    by_hash: HashMap<String, Vec<(usize, String)>>,
    /// stock + port `.dbx` partitions: lower name -> (bundle, name as stored)
    dbx: HashMap<String, Vec<(usize, String)>>,
    /// stock + port partitions by partition GUID and primary instance GUID (as stored)
    by_guid: Vec<(Vec<u8>, usize, String)>,
    /// raw Xbox bundles' live entries: lower name -> (bundle, name as stored)
    xbox_names: HashMap<String, Vec<(usize, String)>>,
    /// every live entry by lower name: (bundle, name as stored, SHA-1)
    by_lname: HashMap<String, Vec<(usize, String, String)>>,
    /// `BFBC2Game.exe`: a whole stock file (the Havok conversions' class table)
    exe: Option<usize>,
    entries: usize,
}

impl Index {
    /// Hashes every live entry of a bundle (and, unless it is a raw Xbox bundle, reads its partitions' GUIDs).
    #[allow(clippy::many_single_char_names, reason = "stream callback arguments")]
    fn add(&mut self, b: Bundle) -> Result<(), String> {
        let bi = self.bundles.len();
        let mut f = FbrbFile::open(&b.file)?;
        let header = f.header().clone();
        let n = header.entries.len();
        let partitions = b.kind != Kind::Xbox;
        let wanted: Vec<usize> = (0..n)
            .filter(|&i| header.entries.get(i).is_some_and(|e| !e.is_deleted()))
            .collect();
        let mut hashers: HashMap<usize, sha1_smol::Sha1> = HashMap::new();
        let mut bufs: HashMap<usize, Vec<u8>> = HashMap::new();
        let mut done_list: Vec<(usize, String, Option<Vec<u8>>)> = Vec::new();
        let is_dbx = |i: usize| {
            header
                .entries
                .get(i)
                .is_some_and(|e| e.name.to_ascii_lowercase().ends_with(".dbx"))
        };
        {
            let hs = std::cell::RefCell::new((&mut hashers, &mut bufs));
            ContainerFile::stream(
                &mut f,
                &wanted,
                &mut |i, d| {
                    let mut g = hs.borrow_mut();
                    g.0.entry(i).or_default().update(d);
                    if partitions && is_dbx(i) {
                        g.1.entry(i).or_default().extend_from_slice(d);
                    }
                    Ok(())
                },
                &mut |i| {
                    let mut g = hs.borrow_mut();
                    let h = g.0.remove(&i).unwrap_or_default().digest().to_string();
                    let data = g.1.remove(&i);
                    done_list.push((i, h, data));
                    Ok(())
                },
            )
            .map_err(|e| format!("{}: {e}", b.file.display()))?;
        }
        done_list.sort_by_key(|d| d.0);
        for (i, h, data) in done_list {
            let Some(e) = header.entries.get(i) else { continue };
            let low = e.name.to_ascii_lowercase();
            self.by_name.entry((low.clone(), h.clone())).or_default().push(bi);
            self.by_lname
                .entry(low.clone())
                .or_default()
                .push((bi, e.name.clone(), h.clone()));
            self.by_hash.entry(h).or_default().push((bi, e.name.clone()));
            if b.kind == Kind::Xbox {
                self.xbox_names
                    .entry(low.clone())
                    .or_default()
                    .push((bi, e.name.clone()));
            }
            self.entries += 1;
            if partitions && low.ends_with(".dbx") {
                self.dbx.entry(low).or_default().push((bi, e.name.clone()));
                if let Some((g, prim)) = data.as_deref().and_then(dbx::partition_guids) {
                    for x in [g, prim] {
                        if !x.is_empty() {
                            self.by_guid.push((x, bi, e.name.clone()));
                        }
                    }
                }
            }
        }
        self.bundles.push(b);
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

/// The stock bundles a recipe may read: every `.fbrb` under `Package` and `Dist`, the streaming sound banks left out
/// (no level entry is one of theirs), in path order.
fn stock_bundles(bfbc2: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for top in ["Package", "Dist"] {
        let mut v = Vec::new();
        walk(&bfbc2.join(top), &mut v);
        let mut v: Vec<(String, PathBuf)> = v
            .into_iter()
            .filter_map(|p| {
                let rel = p.strip_prefix(bfbc2).ok()?.to_string_lossy().replace('\\', "/");
                let name = p.file_name()?.to_string_lossy().to_ascii_lowercase();
                (name.ends_with(".fbrb") && !name.starts_with("streaming_")).then_some((rel, p))
            })
            .collect();
        v.sort();
        out.extend(v);
    }
    out
}

// ---------------------------------------------------------------- run ops

/// A `run` op's producer: what makes the entry today and what replaces the op.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunKind {
    /// The producer id (`onslaught.shaders` ...).
    pub producer: &'static str,
    /// The restored stage that made the reference's bytes.
    pub made_by: &'static str,
    /// The round and op that replace it.
    pub replaced_by: &'static str,
}

/// The producer of a partition whose kept body would write more than [`dbx::MAX_BODY_VALUES`] data of the Linux world
/// (round ONS-FIX-2, the strict cap rule): the Linux mode's level partitions.
pub const LINUX_DATA_RUN: RunKind = RunKind {
    producer: "onslaught.linux-world",
    made_by: "ONS-RESTORE-1 stage 2 (linux): a partition holding more than 256 data of DICE's Linux server world",
    replaced_by: "ONS-PORT-01f: the Xbox world route (`--world xbox`, the default)",
};

/// The producer of a made entry no `copy` or `dbx` op reproduces, by its type and name.
#[must_use]
pub fn classify_run(type_name: &str, name: &str, dbx_refused: bool) -> RunKind {
    let low = name.to_ascii_lowercase();
    let markv = low.contains("markv") || low.contains("mark_v") || low.contains("mark5");
    if dbx_refused {
        return RunKind {
            producer: "onslaught.linux-world",
            made_by: "ONS-RESTORE-1 stage 2 (linux): a Linux-origin Havok asset partition, refused by the values-only rule",
            replaced_by: "ONS-PORT-01f: dbx delta on the ported Xbox partition (Xbox world route)",
        };
    }
    match type_name {
        t if t.ends_with("ShaderDatabase") => RunKind {
            producer: "onslaught.shaders",
            made_by: "ONS-RESTORE-1 stage 7 (shaders) + the port-onslaught shader pass, applied twice by the 2026-12-02 translator",
            replaced_by: "ONS-PORT-01d: shdb (donor copies + xlat entries)",
        },
        "SwfMovie" => RunKind {
            producer: "onslaught.movies",
            made_by: "ONS-RESTORE-1 stage 13 (hud) / 12 (loading): movie grafts",
            replaced_by: "ONS-PORT-01d: apt graft",
        },
        "HavokPhysicsData" if markv => RunKind {
            producer: "onslaught.markv",
            made_by: "ONS-RESTORE-1 stage 8 (markv)",
            replaced_by: "ONS-PORT-01d: conv havok.550",
        },
        "HavokPhysicsData" => RunKind {
            producer: "onslaught.linux-world",
            made_by: "ONS-RESTORE-1 stage 2 (linux): DICE Linux server world physics",
            replaced_by: "ONS-PORT-01f: conv havok.550 of the Xbox level (Xbox world route)",
        },
        "MeshData" | "CompositeMeshSet" | "ITexture" | "RigidMeshSet" | "SkinnedMeshSet" => RunKind {
            producer: "onslaught.markv",
            made_by: "ONS-RESTORE-1 stage 8 (markv): Mark V mesh / texture",
            replaced_by: "ONS-PORT-01d: conv mesh / texture.x360",
        },
        "BinkMemory" => RunKind {
            producer: "onslaught.loading",
            made_by: "ONS-RESTORE-1 stage 12 (loading): the console loading movie",
            replaced_by: "ONS-PORT-01d: Bink copy from the Xbox loader bundle",
        },
        _ if low.ends_with(".dbx") => RunKind {
            producer: "onslaught.dbx",
            made_by: "a made partition no delta reproduced",
            replaced_by: "unexplained: needs a root cause",
        },
        _ => RunKind {
            producer: "onslaught.other",
            made_by: "a made resource of no known stage",
            replaced_by: "unexplained: needs a root cause",
        },
    }
}

/// The `run` handler of the derive's check: a `run` entry's bytes from a store (`<store>/<sha1[..2]>/<sha1>`, filled
/// from the reference by the derive). Not a producer: an installer has no `run` handler until each producer is
/// replaced, and its assembler refuses a recipe with `run` ops before reading anything.
pub struct RunStore {
    /// The store.
    pub root: PathBuf,
}

impl OpHandler for RunStore {
    fn kind(&self) -> &str {
        "run"
    }

    fn produce(&self, cx: &OpCx<'_>, entry: &Entry, out: &mut dyn Write) -> Result<(), String> {
        let Op::Ext { arg, .. } = &entry.op else {
            return Err("not an extension op".into());
        };
        let body = cx.body(arg).ok_or_else(|| format!("no body `{arg}`"))?;
        if body.kind != "run" {
            return Err(format!("body `{arg}` is a `{}` body", body.kind));
        }
        let p = made_path(&self.root, &entry.sha1);
        let mut f = File::open(&p).map_err(|e| format!("run store {}: {e}", p.display()))?;
        std::io::copy(&mut f, &mut WriteRef(out)).map_err(|e| e.to_string())?;
        Ok(())
    }
}

struct WriteRef<'w>(&'w mut dyn Write);

impl Write for WriteRef<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

// ---------------------------------------------------------------- dbx bases

/// Whether a made partition of level `lv` holds DICE Linux server values (values only: the user's ruling of
/// 2026-12-18): `materials_linux`; a partition whose GUID the restored port seeded from `opfor-linux:<name>`; and,
/// frozen for `onslaught-r1`, every world Havok asset partition of the level (`Levels/ONS_MP_00N/<x>_HavokAsset`,
/// stage 2's world: the `dist` copies keep the stock GUIDs, so the seed alone misses them, yet they carry the same
/// Linux number lists as the `levels` copies). The seed is searched for in the whole partition (round ONS-FIX-2,
/// review finding S2: not only its first 64 KiB), in either letter case.
fn is_linux(lv: &str, name: &str, data: &[u8]) -> bool {
    let low = name.to_ascii_lowercase();
    if low.contains("materials_linux") {
        return true;
    }
    if let Some(rest) = low.strip_prefix(&format!("levels/{lv}/"))
        && !rest.contains('/')
        && rest.ends_with("_havokasset.dbx")
    {
        return true;
    }
    let g = uuid5(&format!("opfor-linux:{low}"));
    let needle = g.as_bytes();
    data.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle))
}

/// The values of a partition as a set: every element that is neither a container nor text, by its kind and bytes
/// (as [`values_fingerprint`] reads them). `None` for a partition that does not read.
fn value_set(data: &[u8]) -> Option<HashSet<u64>> {
    use frostbite_core::dbx::{CONTAINER, TEXT};
    use std::hash::{Hash, Hasher};
    let tree = frostbite_core::dbxedit::read(data).ok()?;
    let mut out = HashSet::new();
    for &root in tree.roots() {
        for node in tree.walk(root) {
            let kind = tree.kind(node);
            if kind == CONTAINER || kind == TEXT {
                continue;
            }
            let mut h = std::collections::hash_map::DefaultHasher::new();
            kind.hash(&mut h);
            tree.payload(node).hash(&mut h);
            out.insert(h.finish());
        }
    }
    Some(out)
}

/// The union of the value sets of some partitions (those that do not read add nothing).
fn value_union<'d>(parts: impl Iterator<Item = &'d [u8]>) -> HashSet<u64> {
    let mut out = HashSet::new();
    for p in parts {
        if let Some(v) = value_set(p) {
            out.extend(v);
        }
    }
    out
}

/// A fingerprint of a partition's values: every element that is neither a container nor text, in file order, with its
/// kind and length. The same values under other strings or GUIDs give the same fingerprint. `None` for a partition
/// with fewer than [`TWIN_MIN_VALUES`] such values (too few to tell a copy from a coincidence), or one that does not
/// read.
fn values_fingerprint(data: &[u8]) -> Option<String> {
    use frostbite_core::dbx::{CONTAINER, TEXT};
    let tree = frostbite_core::dbxedit::read(data).ok()?;
    let mut hasher = sha1_smol::Sha1::new();
    let mut count = 0usize;
    for &root in tree.roots() {
        for node in tree.walk(root) {
            let kind = tree.kind(node);
            if kind == CONTAINER || kind == TEXT {
                continue;
            }
            let payload = tree.payload(node);
            hasher.update(&[kind]);
            hasher.update(&(payload.len() as u64).to_le_bytes());
            hasher.update(payload);
            count += 1;
        }
    }
    (count >= TWIN_MIN_VALUES).then(|| hasher.digest().to_string())
}

/// The fewest values a partition's fingerprint counts ([`values_fingerprint`]).
const TWIN_MIN_VALUES: usize = 16;

/// The Linux-origin partitions derived so far, per level: their names (lower case) and their values' fingerprints.
/// A later partition of the same level with one of those names, or the same values, is Linux-origin as well: the
/// `dist` copies of the Linux world partitions (`StaticCullTree` ...) keep the stock GUIDs, so the seed test of
/// [`is_linux`] misses them, yet they carry the same values. [`targets`] lists `levels/<lv>` before
/// `dist/levels/<lv>`, so the `levels` copy is always seen first.
///
/// Round ONS-FIX-2 (review finding S2): a copy with one value changed, or under another name, is neither a name nor
/// a fingerprint twin, so each Linux-origin partition also keeps its *Linux-only values*: the values it holds that
/// none of its PC / Xbox base candidates hold. A later partition (any level) that holds at least
/// [`TWIN_MIN_VALUES`] of one partition's Linux-only values that its own base candidates do not hold, and either at
/// least half of them or more than [`dbx::MAX_BODY_VALUES`], is Linux-origin as well (`shared-values`).
#[derive(Default)]
struct LinuxSeen {
    names: BTreeSet<(String, String)>,
    values: BTreeSet<(String, String)>,
    /// (partition name, its Linux-only values)
    unique: Vec<(String, HashSet<u64>)>,
}

impl LinuxSeen {
    /// Whether partition `name` of level `lv` is a twin of one already seen (`bases`: its own base candidates' bytes);
    /// `fp` is filled with its fingerprint when one was computed.
    fn twin(&self, lv: &str, name: &str, data: &[u8], bases: &[&[u8]], fp: &mut Option<String>) -> Option<String> {
        if self.names.contains(&(lv.to_owned(), name.to_ascii_lowercase())) {
            return Some("name".into());
        }
        if self.values.iter().any(|(l, _)| l == lv) {
            *fp = values_fingerprint(data);
            if fp
                .as_ref()
                .is_some_and(|f| self.values.contains(&(lv.to_owned(), f.clone())))
            {
                return Some("values".into());
            }
        }
        if self.unique.is_empty() {
            return None;
        }
        let mine = value_set(data)?;
        let own = value_union(bases.iter().copied());
        let foreign: Vec<u64> = mine.into_iter().filter(|x| !own.contains(x)).collect();
        for (of, u) in &self.unique {
            let shared = foreign.iter().filter(|x| u.contains(x)).count();
            if shared >= TWIN_MIN_VALUES && (2 * shared >= u.len() || shared > dbx::MAX_BODY_VALUES) {
                return Some(format!(
                    "shared-values: {shared} of the {} Linux-only values of {of}",
                    u.len()
                ));
            }
        }
        None
    }

    fn add(&mut self, lv: &str, name: &str, data: &[u8], bases: &[&[u8]], fp: Option<String>) {
        self.names.insert((lv.to_owned(), name.to_ascii_lowercase()));
        if let Some(f) = fp.or_else(|| values_fingerprint(data)) {
            self.values.insert((lv.to_owned(), f));
        }
        if let Some(mine) = value_set(data) {
            let own = value_union(bases.iter().copied());
            let u: HashSet<u64> = mine.into_iter().filter(|x| !own.contains(x)).collect();
            if u.len() >= TWIN_MIN_VALUES {
                self.unique.push((name.to_owned(), u));
            }
        }
    }
}

/// The base candidates of a made partition `name` of level `lv` (frozen for `onslaught-r1`, from round 01c's proof):
/// for each name - its own; `levels/ons_mp_00N` read as `levels/mp_00N`; for a `_linux` partition, the `_win32` and
/// `_xenon` siblings of both - the ported Xbox partition (the level's own bundles first) and the stock one (the PC
/// level's own bundles first). When no name finds one: the partitions whose GUID a restored-port seed turned into
/// this one's (`opfor-soldier:<partition>:<GUID>`, `opfor:gamemodes/onslaught:<GUID>`).
fn dbx_candidates(ix: &Index, lv: &str, name: &str, data: &[u8]) -> Vec<(String, (usize, String))> {
    let pc = lv.trim_start_matches("ons_");
    let low = name.to_ascii_lowercase();
    let renamed = low.replace(&format!("levels/{lv}"), &format!("levels/{pc}"));
    let mut names = vec![("same", low.clone())];
    if renamed != low {
        names.push(("renamed", renamed.clone()));
    }
    if low.contains("_linux") {
        for n in [&low, &renamed] {
            for plat in ["_win32", "_xenon"] {
                names.push(("sibling", n.replace("_linux", plat)));
            }
        }
    }
    let own_port = format!("levels/{lv}/");
    let own_stock = format!("/levels/{pc}/");
    let mut c = Vec::new();
    for (tag, n) in &names {
        let Some(locs) = ix.dbx.get(n.as_str()) else { continue };
        let of_kind = |k: Kind| {
            locs.iter()
                .filter(move |l| ix.bundles.get(l.0).is_some_and(|b| b.kind == k))
        };
        let own = |l: &&(usize, String), key: &str| {
            ix.bundles
                .get(l.0)
                .is_some_and(|b| b.rel.to_ascii_lowercase().contains(key))
        };
        if let Some(l) = of_kind(Kind::Port)
            .find(|l| own(l, &own_port))
            .or_else(|| of_kind(Kind::Port).next())
        {
            c.push((format!("ported-{tag}"), l.clone()));
        }
        if let Some(l) = of_kind(Kind::Stock)
            .find(|l| own(l, &own_stock))
            .or_else(|| of_kind(Kind::Stock).next())
        {
            c.push((format!("stock-{tag}"), l.clone()));
        }
    }
    if !c.is_empty() {
        return c;
    }
    let Some((g, prim)) = dbx::partition_guids(data) else {
        return c;
    };
    let stem = low.strip_suffix(".dbx").unwrap_or(&low).to_owned();
    let want: Vec<String> = [g, prim]
        .iter()
        .filter(|x| !x.is_empty())
        .map(|x| String::from_utf8_lossy(x).to_ascii_uppercase())
        .collect();
    for (old, bi, n) in &ix.by_guid {
        let old = String::from_utf8_lossy(old);
        for seed in [
            format!("opfor-soldier:{stem}:{old}"),
            format!("opfor:gamemodes/onslaught:{old}"),
        ] {
            if want.contains(&uuid5(&seed)) && !c.iter().any(|(_, l)| l.0 == *bi && l.1 == *n) {
                let kind = if ix.bundles.get(*bi).is_some_and(|b| b.kind == Kind::Port) {
                    "ported-ancestor"
                } else {
                    "stock-ancestor"
                };
                c.push((kind.to_owned(), (*bi, n.clone())));
            }
        }
    }
    c
}

/// The later PC revisions of a `materials_linux` grid's level (round ONS-MAT-1): the stock `materials_win32`
/// partitions of the PC level's variants, `levels/<pc><suffix>/materials_win32.dbx` (`mp_005gr`, `mp_005sr` for
/// `ons_mp_005`), one location each (the variant's own bundle first), in name order. DICE's Linux server grids are a
/// later data revision than the PC client's grid of the same level: `Levels/MP_005/materials_linux` is the stock
/// `Levels/MP_005/Materials_Win32` plus the material `Glass_NoPenetrate`, its 82 relations and 16 changed relation
/// values, and 221 of those 223 instances are in the stock `levels/mp_005gr/materials_win32` byte for byte (same
/// GUID, same content). Empty for any other partition.
#[allow(
    clippy::iter_over_hash_type,
    reason = "the result is sorted by name before it is returned"
)]
fn grid_revisions(ix: &Index, lv: &str, name: &str) -> Vec<(usize, String)> {
    let low = name.to_ascii_lowercase();
    if !low.contains("materials_linux") {
        return Vec::new();
    }
    let pc = lv.trim_start_matches("ons_");
    let mut out: Vec<(String, (usize, String))> = Vec::new();
    for (n, locs) in &ix.dbx {
        let Some(folder) = n
            .strip_prefix("levels/")
            .and_then(|r| r.strip_suffix("/materials_win32.dbx"))
        else {
            continue;
        };
        if folder.len() <= pc.len() || !folder.starts_with(pc) || folder.contains('/') {
            continue;
        }
        let own = format!("/levels/{folder}/");
        let stock = || {
            locs.iter()
                .filter(|l| ix.bundles.get(l.0).is_some_and(|b| b.kind == Kind::Stock))
        };
        let pick = stock()
            .find(|l| {
                ix.bundles
                    .get(l.0)
                    .is_some_and(|b| b.rel.to_ascii_lowercase().contains(&own))
            })
            .or_else(|| stock().next());
        if let Some(l) = pick {
            out.push((n.clone(), l.clone()));
        }
    }
    out.sort();
    out.into_iter().map(|(_, l)| l).collect()
}

/// Derives a partition against each try's bases; the smallest body that applies back replaces `best` (ties keep the
/// earlier one); each failure is added to `errs`.
fn try_bases(
    name: &str,
    linux: bool,
    data: &[u8],
    tries: Vec<(String, Vec<(usize, String)>, Vec<&[u8]>)>,
    best: &mut Option<(String, Vec<(usize, String)>, dbx::Delta)>,
    errs: &mut Vec<String>,
) {
    for (kind, locs, bytes) in tries {
        let refs: Vec<BaseRef> = locs
            .iter()
            .map(|(bi, n)| BaseRef::Source(format!("B{bi}"), n.clone()))
            .collect();
        let o = DeriveOptions {
            name,
            bases: refs,
            linux,
        };
        // round ONS-FIX-2 (S2): every kept body passes the cap check; here every source base is a stock PC or a
        // ported Xbox partition of the index (proven), `base new` proves nothing
        match dbx::derive(&bytes, data, &o).and_then(|d| {
            dbx::check_cap(&d.lines, &|r| matches!(r, BaseRef::Source(..)))?;
            Ok(d)
        }) {
            Ok(d) => {
                if best.as_ref().is_none_or(|(_, _, b)| d.stats.bytes < b.stats.bytes) {
                    *best = Some((kind, locs.clone(), d));
                }
            }
            Err(e) => errs.push(format!("{kind}: {e}")),
        }
    }
}

/// Round ONS-MAT-1's fallback for a Linux material grid no r1 try reproduced within the values-only rule: the stock
/// PC sibling `s1` with each of the PC level's later grid revisions `revs` beside it, then (with two or more) with
/// all of them. Only when nothing was found (`best` empty) and the partition is Linux-origin; `linux` goes to
/// [`try_bases`] as it is, so the per-body cap applies to these bodies as to any other.
fn grid_fallback<'b>(
    name: &str,
    linux: bool,
    data: &[u8],
    s1: Option<&(String, (usize, String), &'b [u8])>,
    revs: &[(&(usize, String), &'b [u8])],
    best: &mut Option<(String, Vec<(usize, String)>, dbx::Delta)>,
    errs: &mut Vec<String>,
) {
    let (true, true, Some(s1)) = (best.is_none(), linux, s1) else {
        return;
    };
    let mut more = Vec::new();
    for (l, b) in revs {
        more.push((
            format!("{}+revision", s1.0),
            vec![s1.1.clone(), (*l).clone()],
            vec![s1.2, *b],
        ));
    }
    if revs.len() > 1 {
        let all = revs.iter().take(dbx::MAX_BASES - 1);
        more.push((
            format!("{}+revisions", s1.0),
            std::iter::once(s1.1.clone())
                .chain(all.clone().map(|(l, _)| (*l).clone()))
                .collect(),
            std::iter::once(s1.2).chain(all.map(|(_, b)| *b)).collect(),
        ));
    }
    try_bases(name, linux, data, more, best, errs);
}

/// Every `dbx` body of a written recipe against the cap (round ONS-FIX-2, review finding S2), whatever its marking:
/// [`dbx::check_cap`] with a base proven when it names a source of the recipe that is a stock PC bundle, an Xbox
/// file or a ported Xbox bundle, named by its content hash. The derive refuses its output when any body fails.
#[must_use]
pub fn cap_failures(r: &Recipe) -> Vec<String> {
    let proven = |b: &BaseRef| match b {
        BaseRef::Source(id, _) => r.sources.iter().any(|s| {
            &s.id == id
                && s.hash.is_some()
                && match s.kind {
                    SourceKind::Stock => s.path.to_ascii_lowercase().ends_with(".fbrb"),
                    SourceKind::Xbox | SourceKind::Port => true,
                    // a DICE Linux server file proves nothing; nor does a module's `ported` folder (not hash-pinned
                    // Xbox data of the player's set)
                    SourceKind::Ported | SourceKind::Linux => false,
                }
        }),
        BaseRef::New | BaseRef::Staged(_) => false,
    };
    let mut out: Vec<String> = r
        .bodies
        .iter()
        .filter(|b| b.kind == dbx::KIND)
        .filter_map(|b| {
            dbx::check_cap(&b.lines, &proven)
                .err()
                .map(|e| format!("{} body {}: {e}", r.target, b.id))
        })
        .collect();
    out.extend(linux_sources_used(r));
    out
}

/// The Linux-world sources a public recipe's ops use (round ONS-FIX-3, review finding R3-N1): a `copy` of one, or a
/// body of any kind (`dbx`, `shdb`, `apt`, `conv`) naming one (`L1`, `L1:<entry>`). None may: DICE's Linux server
/// files are never a source of a public recipe, whatever op would read them.
fn linux_sources_used(r: &Recipe) -> Vec<String> {
    let mut out = Vec::new();
    for (k, s) in r.sources.iter().enumerate() {
        if !matches!(s.kind, SourceKind::Linux) {
            continue;
        }
        let names = |t: &str| t == s.id || t.strip_prefix(s.id.as_str()).is_some_and(|x| x.starts_with(':'));
        let mut users: Vec<String> = r
            .entries
            .iter()
            .filter(|e| matches!(e.op, Op::Copy { src, .. } if src == k))
            .map(|e| format!("copy {}", e.name))
            .collect();
        // a dbx body names its sources on its `base` / `also` lines only: the rest is the partition's own data, where
        // a value that happens to read `L1` is no reference (review finding R4-N2); a body that does not read names
        // every source, fail closed. The other kinds hold source references only.
        let refers = |b: &Body| {
            if b.kind == dbx::KIND {
                dbx::body_bases(&b.lines).map_or(true, |refs| {
                    refs.iter().any(|x| matches!(x, BaseRef::Source(id, _) if *id == s.id))
                })
            } else {
                b.lines.iter().any(|l| l.split([' ', '=', '|']).any(names))
            }
        };
        users.extend(
            r.bodies
                .iter()
                .filter(|b| refers(b))
                .map(|b| format!("{} body {}", b.kind, b.id)),
        );
        if !users.is_empty() {
            out.push(format!(
                "{} source {}: a Linux-world file used by a public recipe's ops ({})",
                r.target,
                s.id,
                users.join(", ")
            ));
        }
    }
    out
}

/// The cap check's numbers over a recipe set: dbx bodies, Linux-origin ones and the largest count among them
/// ([`dbx::body_count`]), and the bodies over the cap that pass by their proven bases (target, body, count, bases).
fn cap_summary(recipes: &[Recipe]) -> Value {
    let (mut n, mut linux, mut max_linux) = (0usize, 0usize, 0usize);
    let mut over = Vec::new();
    for r in recipes {
        for b in r.bodies.iter().filter(|b| b.kind == dbx::KIND) {
            n += 1;
            let c = dbx::body_count(&b.lines);
            if b.lines.iter().any(|l| l == "origin linux") {
                linux += 1;
                max_linux = max_linux.max(c);
            } else if c > dbx::MAX_BODY_VALUES {
                let bases: Vec<&String> = b
                    .lines
                    .iter()
                    .take_while(|l| l.starts_with("base ") || l.starts_with("also "))
                    .collect();
                over.push(json!({"target": r.target, "body": b.id, "count": c, "bases": bases}));
            }
        }
    }
    json!({
        "dbx_bodies": n,
        "linux_bodies": linux,
        "max_linux_count": max_linux,
        "cap": dbx::MAX_BODY_VALUES,
        "over_cap_with_proven_bases": over,
    })
}

/// The strict rule's numbers over the derive's [`Provenance`] rows (round ONS-FIX-2): the bodies refused for their
/// Linux-only data, the most Linux-only data a kept body writes, and every row. A kept body over the cap is an error.
fn strict_summary(rows: &[Value]) -> Result<Value, String> {
    let kept = |r: &&Value| r.get("kept").and_then(Value::as_bool).unwrap_or(false);
    let lo = |r: &Value| r.get("linux_only").and_then(Value::as_u64).unwrap_or(0);
    let over: Vec<&Value> = rows
        .iter()
        .filter(kept)
        .filter(|r| lo(r) > dbx::MAX_BODY_VALUES as u64)
        .collect();
    if !over.is_empty() {
        return Err(format!(
            "the strict check refuses {} kept bodies writing more than {} Linux-only data: {}",
            over.len(),
            dbx::MAX_BODY_VALUES,
            serde_json::to_string(&over).unwrap_or_default()
        ));
    }
    Ok(json!({
        "cap": dbx::MAX_BODY_VALUES,
        "refused": rows.iter().filter(|r| !kept(r)).count(),
        "max_linux_only_kept": rows.iter().filter(kept).map(lo).max().unwrap_or(0),
        "rows": rows,
    }))
}

/// Reads entries `(bundle, name)` of the index's bundles, each bundle once.
fn read_entries(ix: &Index, want: &BTreeSet<(usize, String)>) -> Result<HashMap<(usize, String), Vec<u8>>, String> {
    let mut by_bundle: BTreeMap<usize, Vec<&String>> = BTreeMap::new();
    for (bi, n) in want {
        by_bundle.entry(*bi).or_default().push(n);
    }
    let mut out = HashMap::new();
    for (bi, names) in by_bundle {
        let b = ix.bundles.get(bi).ok_or("bundle index")?;
        let mut f = FbrbFile::open(&b.file)?;
        let mut idx: HashMap<usize, String> = HashMap::new();
        for n in names {
            if let Some(i) = ContainerFile::find(&f, n) {
                idx.insert(i, n.clone());
            }
        }
        let wanted: Vec<usize> = idx.keys().copied().collect::<BTreeSet<_>>().into_iter().collect();
        let mut buf: HashMap<usize, Vec<u8>> = HashMap::new();
        let mut done: Vec<usize> = Vec::new();
        ContainerFile::stream(
            &mut f,
            &wanted,
            &mut |i, d| {
                buf.entry(i).or_default().extend_from_slice(d);
                Ok(())
            },
            &mut |i| {
                done.push(i);
                Ok(())
            },
        )
        .map_err(|e| format!("{}: {e}", b.file.display()))?;
        for i in done {
            if let Some(n) = idx.get(&i) {
                out.insert((bi, n.clone()), buf.remove(&i).unwrap_or_default());
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- one target

struct Made {
    entry: usize,
    dbx: Option<Vec<u8>>,
}

/// One target's derivation: the recipe and its report row.
struct Derived {
    /// Round 01d's attempts: per made entry of the Onslaught stages, its op or why it stays `run`.
    ext_rows: Vec<Value>,
    /// Partitions marked Linux-origin as twins of an earlier one ([`LinuxSeen`]): name and why.
    linux_twins: Vec<Value>,
    /// Bodies writing Linux-only data or over the cap: where their written data comes from ([`Provenance`]).
    provenance: Vec<Value>,
    recipe: Recipe,
    runs: Vec<Value>,
    exceptions: Vec<Value>,
    base_kinds: BTreeMap<String, usize>,
}

/// Ops of a target before the source ids are given.
enum Pending {
    Deleted,
    Copy(usize, Option<String>),
    Dbx(Vec<String>, Vec<usize>),
    /// `conv havok.550` of the same-name entry of a raw Xbox bundle.
    Conv(usize),
    Run(RunKind),
    /// Round 01d's `shdb`, `apt` and `conv`.
    Ext(ext::Ext),
}

/// What `conv` ops need: the game's Havok classes and the stock executable they come from (`BFBC2Game.exe`, its
/// SHA-256), and the stage's version.
pub struct ConvCx {
    classes: x360_frostbite::havok::convert::Classes,
    exe_sha256: Digest,
    version: u32,
}

#[allow(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::many_single_char_names,
    reason = "the derivation's steps, in order"
)]
fn derive_bundle(
    ix: &mut Index,
    memo: &mut HashMemo,
    path: &Path,
    rel: &str,
    lv: &str,
    run_store: &Path,
    port_needs: &[Need],
    conv_cx: Option<&ConvCx>,
    linux_world: Option<&Path>,
    seen: &mut LinuxSeen,
    log: &mut dyn FnMut(&str),
) -> Result<Derived, String> {
    let path = path.to_path_buf();
    let (header, hashes) = entry_hashes(&path)?;
    let layout = if header.zipped {
        frostbite_core::fbrb::Layout::default()
    } else {
        let raw = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let start = usize::try_from(header.payload_start).unwrap_or(usize::MAX);
        frostbite_core::fbrb::detect_layout(
            &header.entries,
            raw.get(start..).unwrap_or_default(),
            header.payload_start,
            header.payload_len,
        )
    };
    // the bundle holding most of the target's entries ranks first among bundles of one kind
    let mut cover: HashMap<usize, usize> = HashMap::new();
    for h in &hashes {
        if let Some(v) = ix.by_hash.get(h.as_str()) {
            let s: BTreeSet<usize> = v.iter().map(|x| x.0).collect();
            for bi in s {
                *cover.entry(bi).or_insert(0) += 1;
            }
        }
    }
    let rank = |bi: usize, renamed: bool| {
        (
            ix.bundles.get(bi).map_or(Kind::Port, |b| b.kind),
            renamed,
            std::cmp::Reverse(cover.get(&bi).copied().unwrap_or(0)),
            bi,
        )
    };
    let mut pending: Vec<Pending> = Vec::with_capacity(header.entries.len());
    let mut made: Vec<Made> = Vec::new();
    for (i, (e, h)) in header.entries.iter().zip(&hashes).enumerate() {
        if e.is_deleted() {
            pending.push(Pending::Deleted);
            continue;
        }
        let low = e.name.to_ascii_lowercase();
        let mut cands: Vec<(usize, Option<String>)> = Vec::new();
        if let Some(v) = ix.by_name.get(&(low.clone(), h.clone())) {
            cands.extend(v.iter().map(|&bi| (bi, None)));
        }
        if let Some(v) = ix.by_hash.get(h.as_str()) {
            cands.extend(
                v.iter()
                    .filter(|(_, n)| !n.eq_ignore_ascii_case(&e.name))
                    .map(|(bi, n)| (*bi, Some(n.clone()))),
            );
        }
        if let Some((bi, n)) = cands.into_iter().min_by_key(|(bi, n)| rank(*bi, n.is_some())) {
            pending.push(Pending::Copy(bi, n));
        } else if let Some(bi) = conv_cx
            .filter(|_| e.type_name == "HavokPhysicsData")
            .and_then(|cx| conv_match(ix, cx, &low, h))
        {
            pending.push(Pending::Conv(bi));
        } else {
            pending.push(Pending::Run(classify_run(&e.type_name, &e.name, false)));
            made.push(Made {
                entry: i,
                dbx: low.ends_with(".dbx").then(Vec::new),
            });
        }
    }
    // the made entries' bytes: partitions kept for their deltas, the rest filed in the run store
    if !made.is_empty() {
        let mut f = FbrbFile::open(&path)?;
        let wanted: Vec<usize> = made.iter().map(|m| m.entry).collect();
        let is_dbx: HashMap<usize, usize> = made
            .iter()
            .enumerate()
            .filter(|(_, m)| m.dbx.is_some())
            .map(|(k, m)| (m.entry, k))
            .collect();
        let files: std::cell::RefCell<HashMap<usize, (BufWriter<File>, PathBuf)>> =
            std::cell::RefCell::new(HashMap::new());
        let made_cell = std::cell::RefCell::new(&mut made);
        ContainerFile::stream(
            &mut f,
            &wanted,
            &mut |i, d| {
                if let Some(&k) = is_dbx.get(&i) {
                    if let Some(Some(v)) = made_cell.borrow_mut().get_mut(k).map(|m| m.dbx.as_mut()) {
                        v.extend_from_slice(d);
                    }
                    return Ok(());
                }
                let mut files = files.borrow_mut();
                if let std::collections::hash_map::Entry::Vacant(v) = files.entry(i) {
                    let p = run_store.join(format!("part-{i}"));
                    if let Some(dir) = p.parent() {
                        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                    }
                    let fh = File::create(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                    v.insert((BufWriter::new(fh), p));
                }
                if let Some((w, _)) = files.get_mut(&i) {
                    w.write_all(d).map_err(|e| e.to_string())?;
                }
                Ok(())
            },
            &mut |i| {
                if is_dbx.contains_key(&i) {
                    return Ok(());
                }
                let sha = hashes.get(i).cloned().unwrap_or_default();
                let dst = made_path(run_store, &sha);
                if let Some(dir) = dst.parent() {
                    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                let taken = files.borrow_mut().remove(&i);
                match taken {
                    Some((mut w, p)) => {
                        w.flush().map_err(|e| e.to_string())?;
                        drop(w);
                        let _ = fs::remove_file(&dst);
                        fs::rename(&p, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
                    }
                    None => {
                        File::create(&dst).map_err(|e| format!("{}: {e}", dst.display()))?;
                    }
                }
                Ok(())
            },
        )?;
    }
    // deltas
    let mut base_kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut exceptions = Vec::new();
    let dbx_made: Vec<(usize, Vec<u8>)> = made
        .iter_mut()
        .filter_map(|m| m.dbx.take().map(|d| (m.entry, d)))
        .collect();
    let mut cand_of: HashMap<usize, Vec<(String, (usize, String))>> = HashMap::new();
    let mut rev_of: HashMap<usize, Vec<(usize, String)>> = HashMap::new();
    let mut want: BTreeSet<(usize, String)> = BTreeSet::new();
    for (i, data) in &dbx_made {
        let name = header.entries.get(*i).map_or("", |e| e.name.as_str());
        let c = dbx_candidates(ix, lv, name, data);
        for (_, l) in &c {
            want.insert(l.clone());
        }
        cand_of.insert(*i, c);
        let r = grid_revisions(ix, lv, name);
        want.extend(r.iter().cloned());
        rev_of.insert(*i, r);
    }
    let base_bytes = read_entries(ix, &want)?;
    let mut linux_twins = Vec::new();
    let mut provenance_rows = Vec::new();
    // the Linux world (round ONS-FIX-3, review finding R3-S4): in the Xbox mode every partition of the reference
    // bundle, under any name, in one pool (and how many did not read: the check fails closed on those); `None`: the
    // target is the reference itself
    let linux_pool: Option<(provenance::Pool, usize)> = match linux_world {
        Some(p) => {
            let parts = crate::ons_world::read_entries(p, &|n| n.ends_with(".dbx"))?;
            Some(provenance::Pool::of_each(
                parts.iter().map(|(n, (_, b))| (n.as_str(), b.as_slice())),
            ))
        }
        None => None,
    };
    // Linux origin, in two passes (round ONS-FIX-2): the partitions the rules of `is_linux` mark first, all of them,
    // so a twin test in this bundle sees every one whatever the entry order; then the twins
    let own_bases = |i: &usize| -> Vec<&[u8]> {
        let c = cand_of.get(i).map_or(&[][..], Vec::as_slice).iter().map(|(_, l)| l);
        let r = rev_of.get(i).map_or(&[][..], Vec::as_slice).iter();
        c.chain(r)
            .filter_map(|l| base_bytes.get(l).map(Vec::as_slice))
            .collect()
    };
    let mut linux_of: HashMap<usize, bool> = HashMap::new();
    for (i, data) in &dbx_made {
        let name = header.entries.get(*i).map_or("", |e| e.name.as_str());
        let linux = is_linux(lv, name, data);
        if linux {
            seen.add(lv, name, data, &own_bases(i), None);
        }
        linux_of.insert(*i, linux);
    }
    for (i, data) in &dbx_made {
        if linux_of.get(i).copied().unwrap_or(false) {
            continue;
        }
        let name = header.entries.get(*i).map_or("", |e| e.name.as_str());
        let bases = own_bases(i);
        let mut fp = None;
        if let Some(why) = seen.twin(lv, name, data, &bases, &mut fp) {
            linux_twins.push(json!({"entry": name, "by": why}));
            seen.add(lv, name, data, &bases, fp);
            linux_of.insert(*i, true);
        }
    }
    for (i, data) in &dbx_made {
        let name = header.entries.get(*i).map_or_else(String::new, |e| e.name.clone());
        let linux = linux_of.get(i).copied().unwrap_or(false);
        let singles: Vec<(String, (usize, String), &[u8])> = cand_of
            .get(i)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|(k, l)| base_bytes.get(l).map(|b| (k.clone(), l.clone(), b.as_slice())))
            .collect();
        let mut tries: Vec<(String, Vec<(usize, String)>, Vec<&[u8]>)> = singles
            .iter()
            .map(|(k, l, b)| (k.clone(), vec![l.clone()], vec![*b]))
            .collect();
        let p = singles.iter().find(|s| s.0.starts_with("ported"));
        let s1 = singles.iter().find(|s| s.0.starts_with("stock"));
        if let (Some(p), Some(s1)) = (p, s1) {
            tries.push((
                format!("{}+{}", p.0, s1.0),
                vec![p.1.clone(), s1.1.clone()],
                vec![p.2, s1.2],
            ));
            tries.push((
                format!("{}+{}", s1.0, p.0),
                vec![s1.1.clone(), p.1.clone()],
                vec![s1.2, p.2],
            ));
        }
        tries.push(("new".into(), vec![], vec![]));
        let mut best: Option<(String, Vec<(usize, String)>, dbx::Delta)> = None;
        let mut errs = Vec::new();
        try_bases(&name, linux, data, tries, &mut best, &mut errs);
        // round ONS-MAT-1: a Linux material grid that no r1 try reproduces within the values-only rule is tried
        // against its stock PC sibling with the PC level's later grid revisions beside it (`grid_revisions`); only
        // then, so every partition r1 already derives keeps its body
        let revs: Vec<(&(usize, String), &[u8])> = rev_of
            .get(i)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|l| base_bytes.get(l).map(|b| (l, b.as_slice())))
            .collect();
        grid_fallback(&name, linux, data, s1, &revs, &mut best, &mut errs);
        // the strict rule (round ONS-FIX-2): the data the kept body writes that no proven candidate holds and the
        // Linux world does count toward the cap, however its bases are proven
        let mut strict_refused = false;
        if let Some((_, locs, _)) = &best {
            let cands: Vec<(&str, &(usize, String), &[u8])> = singles
                .iter()
                .map(|(k, l, b)| (k.as_str(), l, *b))
                .chain(revs.iter().map(|(l, b)| ("stock-revision", *l, *b)))
                .collect();
            let idx: Vec<usize> = locs
                .iter()
                .filter_map(|l| cands.iter().position(|c| c.1 == l))
                .collect();
            let pairs: Vec<(&str, &[u8])> = cands.iter().map(|c| (c.0, c.2)).collect();
            let lw = match &linux_pool {
                Some((pool, _)) => provenance::Linux::Pool(pool),
                None => provenance::Linux::Target,
            };
            let unread = linux_pool.as_ref().map_or(0, |(_, n)| *n);
            // fail closed (R3-S4): a target that does not read, or data of neither origin while some of the Linux
            // world did not read, is refused
            match provenance::provenance(data, &name, &idx, &pairs, &lw) {
                Ok(p) => {
                    let blind = unread > 0 && p.other > 0;
                    strict_refused = p.linux_only > dbx::MAX_BODY_VALUES || blind;
                    if p.linux_only > 0 || p.written > dbx::MAX_BODY_VALUES || blind {
                        provenance_rows.push(json!({
                            "entry": name,
                            "written": p.written,
                            "from_candidates": p.from,
                            "linux_only": p.linux_only,
                            "other": p.other,
                            "linux_unread": unread,
                            "sample": p.sample,
                            "kept": !strict_refused,
                        }));
                    }
                }
                Err(e) => {
                    strict_refused = true;
                    provenance_rows.push(json!({"entry": name, "error": e, "kept": false}));
                }
            }
        }
        if strict_refused {
            errs.push(format!(
                "the body writes more than {} data of the Linux world that no PC or Xbox candidate holds (the strict cap rule)",
                dbx::MAX_BODY_VALUES
            ));
            best = None;
        }
        let slot = pending.get_mut(*i).ok_or("entry index")?;
        if let Some((kind, bases, d)) = best {
            *base_kinds.entry(kind).or_default() += 1;
            *slot = Pending::Dbx(d.lines, bases.iter().map(|l| l.0).collect());
        } else {
            let e = header.entries.get(*i).ok_or("entry index")?;
            // refused by the values-only rule when the same partition derives without it
            let plain = dbx::derive(
                &[],
                data,
                &DeriveOptions {
                    name: &name,
                    bases: vec![],
                    linux: false,
                },
            );
            let refused = linux && plain.is_ok() && !strict_refused;
            // round ONS-FIX-2 (S2): a partition of no marked origin whose only body is over the cap without a
            // proven base
            let cap_refused = !linux && !strict_refused && errs.iter().any(|x| x.contains("not all proven"));
            let rk = if strict_refused {
                LINUX_DATA_RUN
            } else {
                classify_run(&e.type_name, &name, refused)
            };
            exceptions.push(json!({
                "entry": name,
                "bytes": data.len(),
                "linux_origin": linux,
                "values_only_refusal": refused,
                "cap_refusal": cap_refused,
                "linux_data_refusal": strict_refused,
                "root_cause": if strict_refused {
                    "a body writing more than MAX_BODY_VALUES=256 data of the Linux world (data in no proven PC or Xbox candidate), whatever its bases: the strict cap rule"
                } else if refused {
                    "a Linux-origin partition breaking the values-only rule (lists of at most MAX_VALUES=256, bodies of at most MAX_BODY_VALUES=256 values, new strings and written heads counted): kept refused by the user's rulings"
                } else if cap_refused {
                    "a body over MAX_BODY_VALUES=256 whose bases are not proven PC or Xbox data (the S2 cap check)"
                } else {
                    "no base reproduces it"
                },
                "errors": errs,
                "run": rk.producer,
            }));
            // file the partition in the run store too
            let dst = made_path(run_store, hashes.get(*i).map_or("", String::as_str));
            if let Some(dir) = dst.parent() {
                fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            fs::write(&dst, data).map_err(|e| format!("{}: {e}", dst.display()))?;
            *slot = Pending::Run(rk);
        }
    }

    // round 01d: the Onslaught stages' shader databases, movies and Mark V resources made again by their ops
    let mut ext_rows = Vec::new();
    let ext_slots: Vec<usize> = pending
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            matches!(p, Pending::Run(rk) if ["onslaught.shaders", "onslaught.movies", "onslaught.markv"].contains(&rk.producer))
        })
        .map(|(i, _)| i)
        .collect();
    if !ext_slots.is_empty() {
        let entries: Vec<ext::TargetEntry> = header
            .entries
            .iter()
            .zip(&pending)
            .map(|(e, p)| {
                let c = match p {
                    Pending::Copy(bi, n) => Some((*bi, n.clone().unwrap_or_else(|| e.name.clone()))),
                    _ => None,
                };
                (e.name.clone(), e.type_name.clone(), c)
            })
            .collect();
        let mut t = ext::Target::new(lv, rel, entries, ix.exe);
        for i in ext_slots {
            let (Some(e), Some(h)) = (header.entries.get(i), hashes.get(i)) else {
                continue;
            };
            let Some(Pending::Run(rk)) = pending.get(i) else {
                continue;
            };
            let producer = rk.producer;
            let te = Instant::now();
            let data = fs::read(made_path(run_store, h)).map_err(|err| format!("run store {}: {err}", e.name))?;
            let r = match producer {
                "onslaught.shaders" => ext::shdb(ix, &mut t, &e.name, &data, log),
                "onslaught.movies" => ext::apt(ix, &t, &e.name, h),
                _ => ext::conv(ix, &t, &e.name, h),
            };
            // a later entry (the Mark V set) may read this one as made
            t.made.insert(e.name.to_ascii_lowercase(), data);
            let secs = te.elapsed().as_secs_f64();
            match r {
                Ok(x) => {
                    log(&format!(
                        "  {} {}: {} body, {} lines, {secs:.1} s",
                        x.kind,
                        e.name,
                        x.kind,
                        x.lines.len()
                    ));
                    ext_rows.push(json!({"entry": e.name, "op": x.kind, "lines": x.lines.len(), "secs": secs}));
                    if let Some(slot) = pending.get_mut(i) {
                        *slot = Pending::Ext(x);
                    }
                }
                Err(err) => {
                    log(&format!("  {producer} {}: stays run: {err}", e.name));
                    ext_rows
                        .push(json!({"entry": e.name, "op": "run", "producer": producer, "error": err, "secs": secs}));
                }
            }
        }
    }

    // source ids: stock S, xbox X, port P, each in first-use order (a port's use counts for its xbox source)
    let mut first_use: Vec<usize> = Vec::new();
    let note = |bi: usize, ix: &Index, first_use: &mut Vec<usize>| {
        if let Some(of) = ix.bundles.get(bi).and_then(|b| b.of)
            && !first_use.contains(&of)
        {
            first_use.push(of);
        }
        if !first_use.contains(&bi) {
            first_use.push(bi);
        }
    };
    for p in &pending {
        match p {
            Pending::Copy(bi, _) | Pending::Conv(bi) => note(*bi, ix, &mut first_use),
            Pending::Dbx(_, bases) => {
                for bi in bases {
                    note(*bi, ix, &mut first_use);
                }
            }
            Pending::Ext(x) => {
                for bi in ext::placeholders(&x.lines) {
                    note(bi, ix, &mut first_use);
                }
            }
            _ => {}
        }
    }
    let mut ids: HashMap<usize, String> = HashMap::new();
    let mut sources: Vec<Source> = Vec::new();
    let mut need_port = false;
    for (kind, prefix) in [(Kind::Stock, "S"), (Kind::Xbox, "X"), (Kind::Port, "P")] {
        let mut n = 0;
        for &bi in &first_use {
            let Some(b) = ix.bundles.get(bi) else { continue };
            if b.kind != kind {
                continue;
            }
            n += 1;
            let id = format!("{prefix}{n}");
            let (path, hash) = match kind {
                Kind::Stock => {
                    let h = if let Some(h) = &b.sha256 {
                        h.clone()
                    } else {
                        memo.digest(&b.file, HashAlgo::Sha256)?
                    };
                    (b.rel.clone(), h)
                }
                Kind::Xbox => (b.rel.clone(), b.sha256.clone().ok_or("xbox hash")?),
                Kind::Port => {
                    need_port = true;
                    let of =
                        b.of.and_then(|o| ids.get(&o))
                            .cloned()
                            .ok_or("port of an unnamed xbox source")?;
                    (of, b.sha256.clone().ok_or("port hash")?)
                }
            };
            sources.push(Source {
                id: id.clone(),
                kind: match kind {
                    Kind::Stock => SourceKind::Stock,
                    Kind::Xbox => SourceKind::Xbox,
                    Kind::Port => SourceKind::Port,
                },
                path,
                hash: Some(hash),
            });
            ids.insert(bi, id);
        }
    }
    for bi in &first_use {
        if let (Some(b), Some(_)) = (ix.bundles.get_mut(*bi), ids.get(bi))
            && b.kind == Kind::Stock
            && b.sha256.is_none()
        {
            b.sha256 = sources
                .iter()
                .find(|s| ids.get(bi) == Some(&s.id))
                .and_then(|s| s.hash.clone());
        }
    }
    // the `conv` ops' classes source: the stock executable, after the stock bundles
    let uses_conv = pending.iter().any(|p| matches!(p, Pending::Conv(_)));
    let exe_id = if let (true, Some(id)) = (uses_conv, ix.exe.and_then(|bi| ids.get(&bi))) {
        Some(id.clone())
    } else if let (true, Some(cx)) = (uses_conv, conv_cx) {
        let n = sources.iter().filter(|s| s.kind == SourceKind::Stock).count() + 1;
        let id = format!("S{n}");
        let at = sources.iter().take_while(|s| s.kind == SourceKind::Stock).count();
        sources.insert(
            at,
            Source {
                id: id.clone(),
                kind: SourceKind::Stock,
                path: "BFBC2Game.exe".into(),
                hash: Some(cx.exe_sha256.clone()),
            },
        );
        Some(id)
    } else {
        None
    };
    let src_index = |bi: usize| -> Result<usize, String> {
        let id = ids.get(&bi).ok_or("source id")?;
        sources
            .iter()
            .position(|s| &s.id == id)
            .ok_or_else(|| "source".to_owned())
    };

    let (file, file_len) = file_digest(&path, HashAlgo::Sha256)?;
    // a bundle battlefield-opfor's own writer zipped (the reference's enriched loader / in-game bundles) keeps its gzip
    let mut layout = layout_text(&layout);
    if header.zipped && frostbite_recipe::detect_gzip(&path)? == frostbite_core::fbrb::Gzip::Zlib9 {
        layout.push_str(" gzip=zlib9");
    }
    let mut r = Recipe::new(FAMILY, rel, file, file_len, &layout);
    r.set = Some(if conv_cx.is_some() { SET_ID_XBOX_WORLD } else { SET_ID }.into());
    if need_port {
        r.needs = port_needs.to_vec();
    }
    if let (Some(_), Some(cx)) = (&exe_id, conv_cx)
        && !r.needs.iter().any(|n| n.stage == crate::ons_world::STAGE)
    {
        r.needs.push(Need {
            stage: crate::ons_world::STAGE.into(),
            version: cx.version,
        });
        r.needs.sort();
    }
    let mut bodies: Vec<Body> = Vec::new();
    let mut run_bodies: Vec<(&'static str, String)> = Vec::new();
    let mut runs = Vec::new();
    let mut nd = 0;
    // `conv` bodies of both rounds (01f's `havok.550`, one per source; 01d's Mark V stages) share one numbering
    let mut conv_bodies: Vec<(usize, String)> = Vec::new();
    let mut next_ext: BTreeMap<&'static str, usize> = BTreeMap::new();
    for ((p, e), h) in pending.into_iter().zip(&header.entries).zip(&hashes) {
        let op = match p {
            Pending::Deleted => Op::Deleted,
            Pending::Copy(bi, name) => Op::Copy {
                src: src_index(bi)?,
                name,
            },
            Pending::Dbx(lines, _) => {
                nd += 1;
                let id = format!("D{nd}");
                let lines = lines
                    .into_iter()
                    .map(|l| rewrite_base(&l, &ids))
                    .collect::<Result<Vec<_>, _>>()?;
                bodies.push(Body {
                    id: id.clone(),
                    kind: dbx::KIND.into(),
                    lines,
                });
                Op::Ext {
                    kind: dbx::KIND.into(),
                    arg: id,
                }
            }
            Pending::Conv(bi) => {
                let id = if let Some((_, id)) = conv_bodies.iter().find(|(b, _)| *b == bi) {
                    id.clone()
                } else {
                    let n = next_ext.entry(crate::ons_ops::CONV).or_insert(0);
                    *n += 1;
                    let id = format!("C{n}");
                    conv_bodies.push((bi, id.clone()));
                    let from = ids.get(&bi).cloned().ok_or("conv source id")?;
                    bodies.push(Body {
                        id: id.clone(),
                        kind: "conv".into(),
                        lines: crate::ons_world::ConvBody {
                            stage: crate::ons_world::STAGE.into(),
                            from,
                            classes: exe_id.clone(),
                        }
                        .lines(),
                    });
                    id
                };
                Op::Ext {
                    kind: "conv".into(),
                    arg: id,
                }
            }
            Pending::Ext(x) => {
                let n = next_ext.entry(x.kind).or_insert(0);
                *n += 1;
                let id = format!(
                    "{}{n}",
                    match x.kind {
                        "shdb" => "H",
                        "apt" => "A",
                        _ => "C",
                    }
                );
                let lines = x
                    .lines
                    .iter()
                    .map(|l| ext::rewrite_refs(l, &ids))
                    .collect::<Result<Vec<_>, _>>()?;
                bodies.push(Body {
                    id: id.clone(),
                    kind: x.kind.into(),
                    lines,
                });
                Op::Ext {
                    kind: x.kind.into(),
                    arg: id,
                }
            }
            Pending::Run(rk) => {
                let id = if let Some((_, id)) = run_bodies.iter().find(|(p, _)| *p == rk.producer) {
                    id.clone()
                } else {
                    let id = format!("R{}", run_bodies.len() + 1);
                    run_bodies.push((rk.producer, id.clone()));
                    bodies.push(Body {
                        id: id.clone(),
                        kind: "run".into(),
                        lines: vec![
                            format!("producer {}", rk.producer),
                            format!("made-by {}", rk.made_by),
                            format!("replaced-by {}", rk.replaced_by),
                        ],
                    });
                    id
                };
                runs.push(json!({
                    "entry": e.name, "type": e.type_name, "bytes": e.size,
                    "producer": rk.producer, "made_by": rk.made_by, "replaced_by": rk.replaced_by,
                }));
                Op::Ext {
                    kind: "run".into(),
                    arg: id,
                }
            }
        };
        r.entries.push(Entry {
            op,
            sha1: if e.is_deleted() { String::new() } else { h.clone() },
            name: e.name.clone(),
            meta: meta_of(e),
        });
    }
    r.sources = sources;
    r.bodies = bodies;
    Ok(Derived {
        provenance: provenance_rows,
        ext_rows,
        linux_twins,
        recipe: r,
        runs,
        exceptions,
        base_kinds,
    })
}

/// The raw Xbox bundle whose same-name entry `conv havok.550` turns into an entry of SHA-1 `sha1`, if any.
fn conv_match(ix: &Index, cx: &ConvCx, low: &str, sha1: &str) -> Option<usize> {
    for (bi, name) in ix.xbox_names.get(low)? {
        let b = ix.bundles.get(*bi)?;
        let want = name.to_ascii_lowercase();
        let got = crate::ons_world::read_entries(&b.file, &|n| n == want).ok()?;
        let (_, raw) = got.get(&want)?;
        if let Ok(pc) = crate::ons_world::conv(raw, &cx.classes)
            && sha1_smol::Sha1::from(&pc).digest().to_string() == sha1
        {
            return Some(*bi);
        }
    }
    None
}

/// A delta body's `base` / `also` line with the placeholder source id `B<bundle>` replaced by the recipe's id.
fn rewrite_base(line: &str, ids: &HashMap<usize, String>) -> Result<String, String> {
    for key in ["base ", "also "] {
        if let Some(rest) = line.strip_prefix(key)
            && let Some(rest) = rest.strip_prefix('B')
            && let Some((n, name)) = rest.split_once(':')
            && let Ok(bi) = n.parse::<usize>()
        {
            let id = ids
                .get(&bi)
                .ok_or_else(|| format!("base bundle {bi} has no source id"))?;
            return Ok(format!("{key}{id}:{name}"));
        }
    }
    Ok(line.to_owned())
}

// ---------------------------------------------------------------- the derive

fn rel_of(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .map_or_else(|_| String::new(), |r| r.to_string_lossy().replace('\\', "/"))
}

/// The reference's targets of `levels`: bundles under `levels/<lv>` and `dist/levels/<lv>`, path data under
/// `ai/levels/<lv>`, in path order.
fn targets(reference: &Path, levels: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for lv in levels {
        for top in ["levels", "dist/levels", "ai/levels"] {
            let mut v = Vec::new();
            walk(&reference.join(top).join(lv), &mut v);
            let mut v: Vec<String> = v.iter().map(|p| rel_of(reference, p)).collect();
            v.sort();
            out.extend(v);
        }
    }
    out
}

/// The `needs stage` lines of a recipe with `port` sources: the porter's `id=version` list.
///
/// # Errors
/// A malformed list.
pub fn needs_of(porter: &dyn Porter) -> Result<Vec<Need>, String> {
    porter
        .versions()
        .split(' ')
        .filter(|s| !s.is_empty())
        .map(|kv| {
            let (id, v) = kv.split_once('=').ok_or_else(|| format!("porter version `{kv}`"))?;
            Ok(Need {
                stage: id.to_owned(),
                version: v.parse().map_err(|_| format!("porter version `{kv}`"))?,
            })
        })
        .collect()
}

/// Derives, checks and writes the recipes; returns the report (also written as `derive-report.json`).
///
/// # Errors
/// An unreadable input or output, a refused Xbox file, a porter error. A target that does not assemble byte for
/// byte is not an error: it is in the report (`verify.identical == false`) and the derive's `ok` is false.
#[allow(clippy::too_many_lines, reason = "the derive's steps, in order")]
pub fn derive(a: &DeriveArgs<'_>, log: &mut dyn FnMut(&str)) -> Result<Value, String> {
    let t0 = Instant::now();
    let levels: Vec<String> = if a.levels.is_empty() {
        LEVELS.iter().map(|s| (*s).to_owned()).collect()
    } else {
        a.levels.clone()
    };
    let store = XboxStore::new(&a.scratch.join("xbox"));
    let cache = PortCache::new(&a.scratch.join("port"));
    let run_store = a.scratch.join("run");
    let stage = a.scratch.join("stage");
    fs::create_dir_all(&a.out).map_err(|e| format!("{}: {e}", a.out.display()))?;

    // 1. the Xbox store and the ports
    let t = Instant::now();
    let rep = store.extract(a.set, a.inputs, &a.set.files)?;
    if !rep.ok() {
        let why: Vec<String> = rep.refused.iter().map(ToString::to_string).collect();
        return Err(format!("Xbox files refused: {}", why.join("; ")));
    }
    log(&format!(
        "xbox: {} files ({} kept) in {:.1} s",
        a.set.files.len(),
        rep.kept,
        t.elapsed().as_secs_f64()
    ));
    let mut ix = Index::default();
    let t = Instant::now();
    let mut ports = Vec::new();
    let mut xbox_bundles: Vec<(usize, &xenolith_recipe::xbox::PinnedFile)> = Vec::new();
    for f in &a.set.files {
        if !f.path.to_ascii_lowercase().ends_with(".fbrb") {
            continue;
        }
        ix.add(Bundle {
            kind: Kind::Xbox,
            rel: f.source_path(),
            file: store.path_of(&f.sha256),
            sha256: Some(f.sha256.clone()),
            of: None,
        })?;
        xbox_bundles.push((ix.bundles.len() - 1, f));
    }
    for (xi, f) in &xbox_bundles {
        let p = cache.ensure(a.porter, &store.path_of(&f.sha256), &f.sha256)?;
        ports.push(json!({"xbox": f.source_path(), "in": f.sha256.text(), "out": p.sha256.text(), "len": p.len}));
        ix.add(Bundle {
            kind: Kind::Port,
            rel: f.source_path(),
            file: p.path.clone(),
            sha256: Some(p.sha256.clone()),
            of: Some(*xi),
        })?;
    }
    log(&format!(
        "ported {} bundles, indexed xbox + port in {:.1} s",
        xbox_bundles.len(),
        t.elapsed().as_secs_f64()
    ));

    // 2. the stock index
    let t = Instant::now();
    let mut skipped = Vec::new();
    for (rel, file) in stock_bundles(&a.bfbc2) {
        let r = ix.add(Bundle {
            kind: Kind::Stock,
            rel,
            file: file.clone(),
            sha256: None,
            of: None,
        });
        if let Err(e) = r {
            skipped.push(e);
        }
    }
    // BFBC2Game.exe: a whole stock file, hashed when a recipe names it
    let exe = a.bfbc2.join("BFBC2Game.exe");
    if exe.is_file() {
        ix.bundles.push(Bundle {
            kind: Kind::Stock,
            rel: "BFBC2Game.exe".into(),
            file: exe,
            sha256: None,
            of: None,
        });
        ix.exe = Some(ix.bundles.len() - 1);
    }
    let stock_n = ix.bundles.iter().filter(|b| b.kind == Kind::Stock).count();
    log(&format!(
        "stock: {stock_n} bundles ({} skipped), {} entries indexed in all, {:.1} s",
        skipped.len(),
        ix.entries,
        t.elapsed().as_secs_f64()
    ));

    // 2b. the Xbox world (round ONS-PORT-01f): the levels' two bundles with the stage-2 world from the Xbox level,
    // written to scratch through the assembler; the derive reads them in place of the reference's
    let mut memo = HashMemo::default();
    let set_id = if a.world_xbox { SET_ID_XBOX_WORLD } else { SET_ID };
    let mut overrides: HashMap<String, PathBuf> = HashMap::new();
    let mut differences: Vec<crate::ons_world::Difference> = Vec::new();
    let mut world_report = Vec::new();
    let conv_cx = if a.world_xbox {
        let t = Instant::now();
        let exe = a.bfbc2.join("BFBC2Game.exe");
        let data = fs::read(&exe).map_err(|e| format!("{}: {e}", exe.display()))?;
        let classes = crate::ons_world::classes_from_exe(&data)?;
        drop(data);
        let exe_sha256 = memo.digest(&exe, HashAlgo::Sha256)?;
        let version = a
            .port_needs
            .iter()
            .find(|n| n.stage == crate::ons_world::STAGE)
            .map_or(1, |n| n.version);
        let world = a.scratch.join("world");
        for lv in &levels {
            let src = format!("levels/{lv}/level-00.fbrb");
            let pin = a
                .set
                .files
                .iter()
                .find(|f| f.path.eq_ignore_ascii_case(&src))
                .ok_or_else(|| format!("the Xbox set pins no {src}"))?;
            let xi = ix
                .bundles
                .iter()
                .position(|b| b.kind == Kind::Xbox && b.sha256.as_ref() == Some(&pin.sha256))
                .ok_or_else(|| format!("{src}: not indexed"))?;
            let port = ix
                .bundles
                .iter()
                .find(|b| b.kind == Kind::Port && b.of == Some(xi))
                .map(|b| b.file.clone())
                .ok_or_else(|| format!("{src}: no port"))?;
            let xfile = ix.bundles.get(xi).map(|b| b.file.clone()).ok_or("bundle")?;
            let w = crate::ons_world::world_level(
                &crate::ons_world::LevelInputs {
                    level: lv,
                    reference: &a.reference,
                    xbox: &xfile,
                    port: &port,
                    bfbc2: &a.bfbc2,
                },
                &classes,
            )?;
            for (rel, ch) in &w.changes {
                let out = crate::ons_world::rewrite_bundle(
                    &a.reference,
                    rel,
                    ch,
                    &world.join("made"),
                    &world.join("stage"),
                    &world.join("ref"),
                )?;
                log(&format!("world {rel}: {} entries from the Xbox level", ch.len()));
                overrides.insert(rel.clone(), out);
            }
            differences.extend(w.differences);
            world_report.push(w.report);
        }
        log(&format!(
            "xbox world: {} differences in {} bundles, {:.1} s",
            differences.len(),
            overrides.len(),
            t.elapsed().as_secs_f64()
        ));
        Some(ConvCx {
            classes,
            exe_sha256,
            version,
        })
    } else {
        None
    };

    // 3. per target
    let mut recipes: Vec<(String, Recipe, Value)> = Vec::new();
    let mut base_kinds: BTreeMap<String, usize> = BTreeMap::new();
    let pinned_by_hash: HashMap<String, &xenolith_recipe::xbox::PinnedFile> =
        a.set.files.iter().map(|f| (f.sha256.hex.clone(), f)).collect();
    let mut linux_seen = LinuxSeen::default();
    let mut linux_twins = 0usize;
    let mut strict_rows: Vec<Value> = Vec::new();
    for rel in targets(&a.reference, &levels) {
        let t = Instant::now();
        let mut twins = Vec::new();
        let mut prov = Vec::new();
        let mut ext_rows = Vec::new();
        let lv = levels
            .iter()
            .find(|l| rel.split('/').any(|p| p.eq_ignore_ascii_case(l)))
            .cloned()
            .unwrap_or_default();
        let (recipe, runs, exceptions) = if rel.to_ascii_lowercase().ends_with(".fbrb") {
            let path = overrides.get(&rel).cloned().unwrap_or_else(|| a.reference.join(&rel));
            let d = derive_bundle(
                &mut ix,
                &mut memo,
                &path,
                &rel,
                &lv,
                &run_store,
                &a.port_needs,
                conv_cx.as_ref(),
                overrides.contains_key(&rel).then(|| a.reference.join(&rel)).as_deref(),
                &mut linux_seen,
                log,
            )?;
            for (k, v) in d.base_kinds {
                *base_kinds.entry(k).or_default() += v;
            }
            twins = d.linux_twins;
            prov = d.provenance;
            ext_rows = d.ext_rows;
            (d.recipe, d.runs, d.exceptions)
        } else {
            let path = a.reference.join(&rel);
            let (file, len) = file_digest(&path, HashAlgo::Sha256)?;
            let (sha1, _) = file_digest(&path, HashAlgo::Sha1)?;
            let pin = pinned_by_hash
                .get(&file.hex)
                .ok_or_else(|| format!("{rel}: no pinned Xbox file has its bytes"))?;
            let mut r = Recipe::new(FAMILY, &rel, file, len, xenolith_recipe::whole::LAYOUT);
            r.set = Some(set_id.into());
            xenolith_recipe::whole::ID.clone_into(&mut r.container);
            r.sources.push(Source {
                id: "X1".into(),
                kind: SourceKind::Xbox,
                path: pin.source_path(),
                hash: Some(pin.sha256.clone()),
            });
            r.entries.push(Entry {
                op: Op::Copy { src: 0, name: None },
                sha1: sha1.hex,
                name: rel.clone(),
                meta: len.to_string(),
            });
            (r, Vec::new(), Vec::new())
        };
        let text = recipe.to_text();
        let gz = to_gz(&recipe)?;
        let file_name = format!("{}.gz", recipe_file_name(&rel));
        fs::write(a.out.join(&file_name), &gz).map_err(|e| format!("{file_name}: {e}"))?;
        let row = json!({
            "target": rel,
            "recipe": file_name,
            "container": recipe.container,
            "entries": recipe.entries.len(),
            "file_len": recipe.file_len,
            "sha256": recipe.file.hex,
            "ops": recipe.op_counts(),
            "sources": recipe.sources.iter().map(|s| json!({"id": s.id, "kind": s.kind.name(), "path": s.path})).collect::<Vec<_>>(),
            "recipe_bytes": text.len(),
            "recipe_gz": gz.len(),
            "runs": runs,
            "exceptions": exceptions,
            "linux_twins": twins,
            "provenance": prov,
            "ext": ext_rows,
            "derive_secs": t.elapsed().as_secs_f64(),
        });
        linux_twins += twins.len();
        for p in &prov {
            let mut p = p.clone();
            if let Some(o) = p.as_object_mut() {
                o.insert("target".into(), json!(rel));
            }
            strict_rows.push(p);
        }
        log(&format!(
            "{rel}: {} entries, ops {}, recipe {} B ({} B gz), {:.1} s",
            recipe.entries.len(),
            serde_json::to_string(&recipe.op_counts()).unwrap_or_default(),
            text.len(),
            gz.len(),
            t.elapsed().as_secs_f64()
        ));
        recipes.push((file_name, recipe, row));
    }
    drop(ix);

    // 4. the check: every written recipe, read back from its file, assembled and compared byte for byte
    let sources = XboxSources {
        roots: Roots::new().with(SourceKind::Stock, &a.bfbc2),
        set: a.set,
        store: store.clone(),
        cache: cache.clone(),
        porter: Some(a.porter),
    };
    let read_back: Vec<Recipe> = recipes
        .iter()
        .map(|(f, _, _)| xenolith_recipe::read_file(&a.out.join(f)))
        .collect::<Result<_, _>>()?;
    for ((_, r, _), back) in recipes.iter().zip(&read_back) {
        if r != back {
            return Err(format!(
                "{}: the recipe read back differs from the one written",
                r.target
            ));
        }
    }
    // round ONS-FIX-2 (S2): every dbx body recounted against the cap, whatever its marking; the derive refuses its
    // output when one fails
    let cap_fail: Vec<String> = read_back.iter().flat_map(cap_failures).collect();
    if !cap_fail.is_empty() {
        return Err(format!(
            "the cap check refuses {} dbx bodies: {}",
            cap_fail.len(),
            cap_fail.join("; ")
        ));
    }
    let cap_report = cap_summary(&read_back);
    // the strict rule (round ONS-FIX-2): no kept body writes more than the cap of Linux-only data
    let strict_report = strict_summary(&strict_rows)?;
    log(&format!("strict check: {strict_report}"));
    log(&format!("cap check: {cap_report}"));
    let refs: Vec<&Recipe> = read_back.iter().collect();
    let prep = sources.prepare(&refs, a.inputs)?;
    if !prep.ok() {
        return Err(format!("prepare: {:?}", prep.port_mismatch));
    }
    let dbx_h = DbxDelta;
    let run_h = RunStore {
        root: run_store.clone(),
    };
    // one `conv` handler for every conversion stage (01f's `havok.550`, 01d's Mark V stages)
    let (shdb_h, apt_h, conv_h) = (ShdbOp, AptOp, ConvOp::default());
    let handlers: [&dyn OpHandler; 5] = [&dbx_h, &run_h, &shdb_h, &apt_h, &conv_h];
    let verify_root = a.scratch.join("verify");
    let mut all_ok = true;
    let mut rows = Vec::new();
    for ((_, _, mut row), r) in recipes.into_iter().zip(&read_back) {
        let t = Instant::now();
        let container: &dyn Container = if r.container == xenolith_recipe::whole::ID {
            &WholeFile
        } else {
            &Fbrb
        };
        let mut opts = Options::new(FAMILY, xenolith_recipe::FORMAT, FileCheck::Require, &stage);
        opts.handlers = &handlers;
        let o = assemble(r, container, &sources, &opts, &mut memo, &verify_root)?;
        let identical = o.ok() && o.file_identical;
        let _ = fs::remove_dir_all(&verify_root);
        all_ok &= identical;
        let v = json!({
            "identical": identical,
            "staged": o.staged,
            "stage_bytes": o.stage_bytes,
            "failures": o.failures.iter().take(20).map(ToString::to_string).collect::<Vec<_>>(),
            "secs": t.elapsed().as_secs_f64(),
        });
        log(&format!(
            "verify {}: {} in {:.1} s",
            r.target,
            if identical { "identical" } else { "DIFFERS" },
            t.elapsed().as_secs_f64()
        ));
        if let Some(m) = row.as_object_mut() {
            m.insert("verify".into(), v);
        }
        rows.push(row);
    }

    let mut alternates = Vec::new();
    for p in &a.alternates {
        let v = compare_alternate(a.set, p)?;
        log(&format!(
            "alternate {}: {} identical, {} differ, {} missing",
            p.display(),
            v["identical"],
            v["differ"],
            v["missing"]
        ));
        alternates.push(v);
    }

    // 5. totals, SET.toml, the report
    let mut ops: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_producer: BTreeMap<String, usize> = BTreeMap::new();
    let (mut gz_total, mut raw_total, mut entries) = (0u64, 0u64, 0u64);
    for row in &rows {
        if let Some(m) = row["ops"].as_object() {
            for (k, v) in m {
                *ops.entry(k.clone()).or_default() += usize::try_from(v.as_u64().unwrap_or(0)).unwrap_or(0);
            }
        }
        for r in row["runs"].as_array().into_iter().flatten() {
            *by_producer
                .entry(r["producer"].as_str().unwrap_or_default().to_owned())
                .or_default() += 1;
        }
        gz_total += row["recipe_gz"].as_u64().unwrap_or(0);
        raw_total += row["recipe_bytes"].as_u64().unwrap_or(0);
        entries += row["entries"].as_u64().unwrap_or(0);
    }
    let mut set_toml = String::new();
    set_toml.push_str(
        "# The Onslaught recipe set: written by `xenolith ons-recipe derive`, never by hand.\n\
         # Each target's recipe is <target with / as __>.recipe.gz; its SHA-256 and length are the target's.\n",
    );
    set_toml.push_str(&format!(
        "set = \"{set_id}\"\nformat = \"{FAMILY}-recipe 2\"\nxbox_set = \"{}\"\nreference = \"{}\"\nderived_with = \"{}\"\nlevels = [{}]\nexcluded = [\"ons_mp_005gr\"]\nworld = \"{}\"\n",
        a.set.id,
        a.reference_name,
        a.tool_rev,
        levels.iter().map(|l| format!("\"{l}\"")).collect::<Vec<_>>().join(", "),
        if a.world_xbox { "xbox" } else { "linux" }
    ));
    set_toml.push_str("\n[stages]\n");
    for n in &a.port_needs {
        set_toml.push_str(&format!("\"{}\" = {}\n", n.stage, n.version));
    }
    for (row, r) in rows.iter().zip(&read_back) {
        let run = r.entries.iter().filter(|e| e.op.kind() == "run").count();
        set_toml.push_str(&format!(
            "\n[[target]]\npath = \"{}\"\nrecipe = \"{}\"\nsha256 = \"{}\"\nlen = {}\nrun = {run}\n",
            r.target,
            row["recipe"].as_str().unwrap_or_default(),
            r.file.hex,
            r.file_len
        ));
    }
    fs::write(a.out.join("SET.toml"), &set_toml).map_err(|e| format!("SET.toml: {e}"))?;
    if a.world_xbox {
        fs::write(
            a.out.join("DIFFERENCES.toml"),
            crate::ons_world::differences_toml(&differences, set_id, &a.reference_name),
        )
        .map_err(|e| format!("DIFFERENCES.toml: {e}"))?;
    }
    let report = json!({
        "set": set_id,
        "world": if a.world_xbox { "xbox" } else { "linux" },
        "differences": differences.len(),
        "world_report": world_report,
        "reference": a.reference_name,
        "derived_with": a.tool_rev,
        "levels": levels,
        "ok": all_ok,
        "targets": rows.len(),
        "identical": rows.iter().filter(|r| r["verify"]["identical"].as_bool() == Some(true)).count(),
        "entries": entries,
        "ops": ops,
        "run": ops.get("run").copied().unwrap_or(0),
        "run_by_producer": by_producer,
        "dbx_base_kinds": base_kinds,
        "recipe_bytes": raw_total,
        "recipe_gz": gz_total,
        "linux_twins": linux_twins,
        "cap_check": cap_report,
        "strict_check": strict_report,
        "ports": ports,
        "source_keying": "every source names its content SHA-256 (xbox: the inner file; port: the ported output); a package other than the pinned one serves a source when its file hashes the same (the user's ruling of 2026-12-18; acceptance UI: 01g)",
        "alternates": alternates,
        "stock_skipped": skipped,
        "secs": t0.elapsed().as_secs_f64(),
        "rows": rows,
    });
    fs::write(
        a.out.join("derive-report.json"),
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())? + "\n",
    )
    .map_err(|e| format!("derive-report.json: {e}"))?;
    Ok(report)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use frostbite_core::dbx::NUMBERS;
    use frostbite_core::dbx::edit::{EditDbx, varint_bytes};

    /// A synthetic partition (no EA data): one instance with a 4-byte number field per value, named `F<k>`.
    fn part(guid: &str, values: &[u32]) -> Vec<u8> {
        let mut d = EditDbx::new();
        d.intern(b"");
        let p = d.new_node(
            b"partition",
            frostbite_core::dbx::CONTAINER,
            &[(b"guid", guid.as_bytes())],
            b"",
            vec![],
        );
        d.roots_mut().push(p);
        let i = d.new_node(
            b"instance",
            frostbite_core::dbx::CONTAINER,
            &[(b"guid", b"I"), (b"type", b"T")],
            b"",
            vec![],
        );
        d.children_mut(p).unwrap().push(i);
        for (k, v) in values.iter().enumerate() {
            let mut raw = varint_bytes(1);
            raw.extend(varint_bytes(4));
            raw.extend_from_slice(&v.to_be_bytes());
            let name = format!("F{k}");
            let f = d.new_node(b"field", NUMBERS, &[(b"name", name.as_bytes())], b"", raw);
            d.children_mut(i).unwrap().push(f);
        }
        d.write().unwrap()
    }

    #[test]
    fn linux_only_data_counts_whatever_the_bases() {
        // the strict rule: a body on a proven base writing data no PC / Xbox candidate holds; each new field writes
        // a value and a string (its name), so 128 new fields are 256 data
        let base: Vec<u32> = (0..40).collect();
        let b = part("G", &base);
        let with = |n: u32| {
            let mut v = base.clone();
            v.extend(1000..1000 + n);
            part("G", &v)
        };
        let (t256, t257) = (with(128), with(129));
        let cands = [("stock-same", b.as_slice())];
        let tgt = provenance::Linux::Target;
        let p = provenance::provenance(&t256, "", &[0], &cands, &tgt).unwrap();
        assert_eq!((p.written, p.linux_only, p.other), (256, 256, 0));
        // the report renders a few of them: the new field's name and its number
        assert_eq!(p.sample.len(), provenance::SAMPLE);
        assert!(p.sample.contains(&"field name=F40".to_owned()), "{:?}", p.sample);
        assert!(
            p.sample.contains(&"field F40: #000003e8 (element 0)".to_owned()),
            "{:?}",
            p.sample
        );
        let p = provenance::provenance(&t257, "", &[0], &cands, &tgt).unwrap();
        assert_eq!(p.linux_only, 258);
        assert!(p.linux_only > dbx::MAX_BODY_VALUES);
        // the same data in another proven candidate (the ported Xbox partition) is Xbox data, not Linux
        let cands2 = [("stock-same", b.as_slice()), ("ported-same", t257.as_slice())];
        let p = provenance::provenance(&t257, "", &[0], &cands2, &tgt).unwrap();
        assert_eq!((p.written, p.linux_only), (258, 0));
        assert_eq!(p.from.get("ported-same"), Some(&258));
        // Xbox mode: data the Linux world does not hold is the Xbox world's own; data it holds is Linux-only
        let pool = |d: &[u8]| provenance::Pool::of(std::iter::once(d)).unwrap();
        let (pb, pt) = (pool(&b), pool(&t257));
        let p = provenance::provenance(&t257, "", &[0], &cands, &provenance::Linux::Pool(&pb)).unwrap();
        assert_eq!((p.linux_only, p.other), (0, 258));
        let p = provenance::provenance(&t257, "", &[0], &cands, &provenance::Linux::Pool(&pt)).unwrap();
        assert_eq!((p.linux_only, p.other), (258, 0));
    }

    #[test]
    fn no_op_of_a_public_recipe_reads_a_linux_source() {
        // review finding R3-N1: shdb / apt / conv bodies and copies are refused when they name a Linux source
        let file = Digest::new(HashAlgo::Sha256, &"a".repeat(64));
        let mut r = Recipe::new(FAMILY, "levels/ons_mp_002/level-00.fbrb", file.clone(), 1, "zipped=1");
        r.sources = vec![
            Source {
                id: "S1".into(),
                kind: SourceKind::Stock,
                path: "Package/levels/mp_002/level-00.fbrb".into(),
                hash: Some(file.clone()),
            },
            Source {
                id: "L1".into(),
                kind: SourceKind::Linux,
                path: "levels/x.fbrb".into(),
                hash: Some(file.clone()),
            },
        ];
        let body = |id: &str, kind: &str, lines: &[&str]| Body {
            id: id.into(),
            kind: kind.into(),
            lines: lines.iter().map(|x| (*x).to_owned()).collect(),
        };
        r.bodies = vec![
            body("H1", "shdb", &["dx 9", "pool b db S1:a.res"]),
            body("A1", "apt", &["base S1:m", "steps level-00 Menu/x.res"]),
            body("C1", "conv", &["stage havok.550", "from S1", "classes S1"]),
            // review finding R4-N2: a dbx body's data that read `L1` are no reference to the source L1
            body(
                "D1",
                "dbx",
                &[
                    "base S1:a.dbx",
                    "strings fresh",
                    "s \"L1\"",
                    "tree",
                    "+field name=L1 : L1",
                ],
            ),
        ];
        assert_eq!(linux_sources_used(&r), Vec::<String>::new());
        // but a dbx body on L1 is one
        r.bodies.push(body(
            "D2",
            "dbx",
            &["base S1:a.dbx", "also L1:b.dbx", "strings asis", "tree"],
        ));
        r.bodies.push(body("H2", "shdb", &["dx 9", "pool b db L1:a.res"]));
        r.bodies
            .push(body("C2", "conv", &["stage havok.550", "from L1", "classes S1"]));
        r.entries.push(Entry {
            op: Op::Copy { src: 1, name: None },
            sha1: "0".repeat(40),
            name: "Levels/x.res".into(),
            meta: String::new(),
        });
        let f = linux_sources_used(&r);
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(
            f[0].contains("copy Levels/x.res")
                && f[0].contains("shdb body H2")
                && f[0].contains("conv body C2")
                && f[0].contains("dbx body D2")
                && !f[0].contains("D1"),
            "{f:?}"
        );
        assert!(cap_failures(&r).iter().any(|x| x.contains("source L1")));
    }

    #[test]
    fn the_strict_check_refuses_a_kept_body_over_the_cap() {
        let row = |n: usize, kept: bool| json!({"entry": "Levels/ONS_MP_002.dbx", "linux_only": n, "kept": kept});
        let s = strict_summary(&[row(256, true), row(40_000, false)]).unwrap();
        assert_eq!(s["max_linux_only_kept"], 256);
        assert_eq!(s["refused"], 1);
        assert!(
            strict_summary(&[row(257, true)])
                .unwrap_err()
                .contains("strict check refuses 1")
        );
    }

    #[test]
    fn the_linux_seed_is_found_past_the_first_64_kib() {
        // review finding S2: the seeded GUID string may sit anywhere in the partition
        let name = "Levels/ONS_MP_002/StaticCullTree.dbx";
        let g = uuid5(&format!("opfor-linux:{}", name.to_ascii_lowercase()));
        let mut data = vec![0u8; 200 * 1024];
        data.extend_from_slice(g.to_ascii_lowercase().as_bytes());
        assert!(is_linux("ons_mp_002", name, &data));
        assert!(!is_linux("ons_mp_002", name, &data[..200 * 1024]));
    }

    #[test]
    fn a_linux_copy_with_a_value_changed_or_renamed_is_still_a_twin() {
        // review finding S2 (a): a `dist` copy of a Linux partition with one value changed, under another name
        let base: Vec<u32> = (0..40).collect();
        let mut linux = base.clone();
        linux.extend(1000..1060); // 60 Linux-only values
        let b = part("B", &base);
        let l = part("L", &linux);
        let mut seen = LinuxSeen::default();
        seen.add(
            "ons_mp_002",
            "Levels/ONS_MP_002/X_HavokAsset.dbx",
            &l,
            &[b.as_slice()],
            None,
        );
        let mut copy = linux.clone();
        copy[45] = 7_777_777;
        let t = part("T", &copy);
        let mut fp = None;
        let why = seen
            .twin(
                "ons_mp_002",
                "Levels/ONS_MP_002/Other.dbx",
                &t,
                &[b.as_slice()],
                &mut fp,
            )
            .unwrap();
        assert!(why.starts_with("shared-values"), "{why}");
        // another level's copy as well
        assert!(
            seen.twin(
                "ons_mp_008",
                "Levels/ONS_MP_008/Other.dbx",
                &t,
                &[b.as_slice()],
                &mut None
            )
            .is_some()
        );
        // the PC partition itself is not; nor one whose own bases hold those values (they are PC / Xbox data there)
        assert!(
            seen.twin("ons_mp_002", "Levels/ONS_MP_002/B.dbx", &b, &[b.as_slice()], &mut None)
                .is_none()
        );
        assert!(
            seen.twin("ons_mp_002", "Levels/ONS_MP_002/Y.dbx", &t, &[l.as_slice()], &mut None)
                .is_none()
        );
        // a few shared values (under TWIN_MIN_VALUES) are a coincidence, not a copy
        let mut few = base.clone();
        few.extend(1000..1010);
        let f = part("F", &few);
        assert!(
            seen.twin("ons_mp_002", "Levels/ONS_MP_002/Z.dbx", &f, &[b.as_slice()], &mut None)
                .is_none()
        );
    }

    #[test]
    fn the_materials_linux_fallback_is_capped() {
        // review finding N4: a material grid found with revision bases is still Linux-origin and capped
        let name = "Levels/MP_005/materials_linux.dbx";
        let stock: Vec<u32> = (0..20).collect();
        let s1b = part("G", &stock);
        let rev = part("G", &(0..30).collect::<Vec<_>>());
        let s1 = (
            "stock-sibling".to_owned(),
            (1usize, "levels/mp_005/materials_win32.dbx".to_owned()),
            s1b.as_slice(),
        );
        let rl = (2usize, "levels/mp_005gr/materials_win32.dbx".to_owned());
        let revs = [(&rl, rev.as_slice())];
        // over the cap: 300 new values (each a written head and its number)
        let big = part("G", &(0..330).collect::<Vec<_>>());
        let (mut best, mut errs) = (None, Vec::new());
        grid_fallback(name, true, &big, Some(&s1), &revs, &mut best, &mut errs);
        assert!(best.is_none());
        assert!(
            !errs.is_empty() && errs.iter().all(|e| e.contains("values only")),
            "{errs:?}"
        );
        // within it: a body, marked Linux-origin
        let small = part("G", &(0..32).collect::<Vec<_>>());
        let (mut best, mut errs) = (None, Vec::new());
        grid_fallback(name, true, &small, Some(&s1), &revs, &mut best, &mut errs);
        let (kind, _, d) = best.unwrap();
        assert!(kind.ends_with("+revision"), "{kind}");
        assert!(d.lines.iter().any(|l| l == "origin linux"));
        // not Linux-origin, or something already found: the fallback does not run
        let (mut best, mut errs) = (None, Vec::new());
        grid_fallback(name, false, &small, Some(&s1), &revs, &mut best, &mut errs);
        assert!(best.is_none() && errs.is_empty());
    }

    #[test]
    fn every_dbx_body_is_recounted_against_the_cap() {
        // review finding S2: the check after the derive, whatever the body's marking
        let file = Digest::new(HashAlgo::Sha256, &"a".repeat(64));
        let mut r = Recipe::new(FAMILY, "levels/ons_mp_002/level-00.fbrb", file.clone(), 1, "zipped=1");
        let src = |id: &str, kind: SourceKind, path: &str, hash: bool| Source {
            id: id.into(),
            kind,
            path: path.into(),
            hash: hash.then(|| file.clone()),
        };
        r.sources = vec![
            src("S1", SourceKind::Stock, "Package/levels/mp_002/level-00.fbrb", true),
            src(
                "X1",
                SourceKind::Xbox,
                "454108A800000003:levels/ons_mp_002/level-00.fbrb",
                true,
            ),
            src("P1", SourceKind::Port, "X1", true),
            src("S2", SourceKind::Stock, "Package/x.fbrb", false),
            src("L1", SourceKind::Linux, "levels/x.dbx", true),
        ];
        let body = |base: &str, linux: bool, n: usize| {
            let mut l = vec![format!("base {base}")];
            if linux {
                l.push("origin linux".into());
            }
            l.push("strings fresh".into());
            l.push("s a".into());
            l.push("tree".into());
            l.extend((0..n).map(|_| " +a : 1".to_owned()));
            l
        };
        let add = |r: &mut Recipe, id: &str, lines: Vec<String>| {
            r.bodies.push(Body {
                id: id.into(),
                kind: dbx::KIND.into(),
                lines,
            });
        };
        // 200 written heads with a value each: 401 counted
        add(&mut r, "D1", body("S1:Levels/MP_002.dbx", false, 200));
        add(&mut r, "D2", body("P1:Levels/ONS_MP_002.dbx", false, 200));
        assert!(cap_failures(&r).is_empty(), "{:?}", cap_failures(&r));
        add(&mut r, "D3", body("new", false, 200));
        add(&mut r, "D4", body("S2:a.dbx", false, 200));
        add(&mut r, "D5", body("L1:a.dbx", false, 200));
        add(&mut r, "D6", body("=Levels/A.dbx", false, 200));
        add(&mut r, "D7", body("S1:Levels/MP_002.dbx", true, 200));
        // small bodies pass whatever their bases
        add(&mut r, "D8", body("new", false, 10));
        add(&mut r, "D9", body("new", true, 10));
        let f = cap_failures(&r);
        let ids: Vec<&str> = f
            .iter()
            .filter(|x| !x.contains(" source "))
            .map(|x| x.split(" body ").nth(1).unwrap().split(':').next().unwrap())
            .collect();
        assert_eq!(ids, ["D3", "D4", "D5", "D6", "D7"], "{f:?}");
        // review finding R3-N1: the Linux source D5 names is refused as a source of the public recipe
        assert!(
            f.iter().any(|x| x.contains("source L1") && x.contains("dbx body D5")),
            "{f:?}"
        );
        assert!(f[0].contains("not all proven"));
        assert!(f[4].contains("values only"));
        let s = cap_summary(std::slice::from_ref(&r));
        assert_eq!(s["linux_bodies"], 2);
        assert_eq!(s["over_cap_with_proven_bases"].as_array().unwrap().len(), 6);
    }

    #[test]
    fn grid_revisions_are_the_pc_level_variants_stock_grids() {
        let mut ix = Index::default();
        for (kind, rel) in [
            (Kind::Stock, "Dist/win32/levels/mp_005/level-00.fbrb"),
            (Kind::Stock, "Package/levels/mp_005gr/level-00.fbrb"),
            (Kind::Port, "454108A800000003:levels/ons_mp_005/level-00.fbrb"),
            (Kind::Stock, "Dist/win32/levels/mp_005sr/level-00.fbrb"),
        ] {
            ix.bundles.push(Bundle {
                kind,
                rel: rel.into(),
                file: PathBuf::new(),
                sha256: None,
                of: None,
            });
        }
        let mut put = |n: &str, locs: &[usize]| {
            ix.dbx.insert(
                n.to_ascii_lowercase(),
                locs.iter().map(|&b| (b, n.to_owned())).collect(),
            );
        };
        put("Levels/MP_005/Materials_Win32.dbx", &[0]);
        put("levels/MP_005SR/Materials_Win32.dbx", &[0, 3]);
        put("levels/mp_005gr/materials_win32.dbx", &[2, 1]);
        put("levels/mp_008cq/materials_win32.dbx", &[0]);
        put("levels/mp_005gr/sub/materials_win32.dbx", &[1]);
        let r = grid_revisions(&ix, "ons_mp_005", "Levels/MP_005/materials_linux.dbx");
        assert_eq!(
            r,
            vec![
                (1, "levels/mp_005gr/materials_win32.dbx".to_owned()),
                (3, "levels/MP_005SR/Materials_Win32.dbx".to_owned()),
            ]
        );
        assert_eq!(grid_revisions(&ix, "ons_mp_005", "Levels/ONS_MP_005.dbx"), Vec::new());
    }

    #[test]
    fn base_lines_get_the_recipe_source_ids() {
        let ids: HashMap<usize, String> = [(12, "S1".to_owned()), (3, "P2".to_owned())].into_iter().collect();
        assert_eq!(
            rewrite_base("base B12:Levels/MP_002.dbx", &ids).unwrap(),
            "base S1:Levels/MP_002.dbx"
        );
        assert_eq!(rewrite_base("also B3:a/b.dbx", &ids).unwrap(), "also P2:a/b.dbx");
        assert_eq!(rewrite_base("base new", &ids).unwrap(), "base new");
        assert_eq!(rewrite_base("s =0..12", &ids).unwrap(), "s =0..12");
        assert!(rewrite_base("base B7:x.dbx", &ids).is_err());
    }

    #[test]
    fn every_run_names_what_replaces_it() {
        let shd = classify_run("Dx9ShaderDatabase", "Levels/MP_002/Dx9_Single.res", false);
        assert!(shd.replaced_by.contains("01d"));
        assert!(
            classify_run("HavokPhysicsData", "Levels/MP_002/x.res", false)
                .replaced_by
                .contains("01f")
        );
        assert_eq!(
            classify_run("HavokPhysicsData", "vehicles/MarkV/x.res", false).producer,
            "onslaught.markv"
        );
        assert!(classify_run("x", "a/b.dbx", true).replaced_by.contains("01f"));
        assert!(
            classify_run("Unknown", "a/b.res", false)
                .replaced_by
                .starts_with("unexplained")
        );
    }
}
