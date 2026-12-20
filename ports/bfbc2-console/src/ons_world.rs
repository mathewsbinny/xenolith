//! The Onslaught stage-2 world from the Xbox level (round ONS-PORT-01f): the model groups' physics
//! (`Levels/ONS_MP_00N/<group>_HavokAsset.res`) converted from the console level (`conv havok.550`), and a semantic
//! compare of a made resource against another (the Linux-origin reference's, on the dev machine).
//!
//! A model group's physics resource is DICE's wrapper (spec HAVOK-WRAP-1) and a Havok 5.5.0 packfile. In a model group
//! (HAVOK-RUN-3) the wrapper's n part words are each physics part's owning instance's leaf (its `Enums` item, its
//! `SpawnDatas` `Enumeration`: LEVEL-MG-7), the c boxes, the part run and the material hashes are per member type, and
//! the packfile holds the member types' shapes. The compare reads both files that way: counts, the leaf list, the
//! per-type fields, the packfile's sections and objects (class by class), and every data word, floats with a
//! tolerance. It reports numbers only (counts, hashes, positions), never the files' bytes.

#![allow(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "entry names are compared lower-cased"
)]
#![allow(clippy::format_push_string, reason = "DIFFERENCES.toml is written row by row")]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::Path;

use frostbite_core::dbxedit::{self, Node};
use frostbite_recipe::FbrbFile;
use serde_json::{Value, json};
use x360_frostbite::havok::convert::Classes;
use x360_frostbite::havok::packfile::{MAGIC, Packfile};
use xenolith_recipe::text::{Entry, Op, Recipe};
use xenolith_recipe::{ContainerFile, OpCx};

/// The conversion's stage id (the xenolith stage table's `havok.550`).
pub const STAGE: &str = "havok.550";

/// The Havok classes of `BFBC2Game.exe` (its hkClass initializers), as the converter takes them.
///
/// # Errors
/// No class initializers in the file (not BFBC2Game.exe, or damaged).
pub fn classes_from_exe(exe: &[u8]) -> Result<Classes, String> {
    let rows = x360_frostbite::hkclasses::classes(exe)
        .ok_or_else(|| "no Havok class initializers found (not BFBC2Game.exe, or damaged)".to_owned())?;
    Ok(x360_frostbite::havok_port::classes_of(rows))
}

/// `conv havok.550`: a console `HavokPhysicsData` resource as the PC's (DICE's wrapper and the packfile after it).
///
/// # Errors
/// The converter's refusal (no packfile, a damaged wrapper, a class or member type the game's layouts lack).
pub fn conv(console: &[u8], classes: &Classes) -> Result<Vec<u8>, String> {
    x360_frostbite::havok_port::convert(console, classes)
}

/// A PC (little-endian) physics wrapper, read field by field (HAVOK-WRAP-1).
#[derive(Debug, Clone, PartialEq)]
pub struct Wrapper {
    /// The part words (a model group's: each part's owning instance's leaf).
    pub words: Vec<u32>,
    /// The vectors (a x 3 f32).
    pub vectors: Vec<f32>,
    /// The boxes (c x 6 f32).
    pub boxes: Vec<f32>,
    /// The part run (HAVOK-RUN-1 / -2), as stored.
    pub run: Vec<u8>,
    /// The material hashes.
    pub materials: Vec<u32>,
    /// Where the packfile starts.
    pub packfile_at: usize,
}

fn u32_le(b: &[u8], at: usize) -> Result<u32, String> {
    b.get(at..at + 4)
        .and_then(|s| s.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| format!("wrapper: a word at {at} is past the end ({})", b.len()))
}

fn u16_le(b: &[u8], at: usize) -> Result<u16, String> {
    b.get(at..at + 2)
        .and_then(|s| s.try_into().ok())
        .map(u16::from_le_bytes)
        .ok_or_else(|| format!("wrapper: a half word at {at} is past the end ({})", b.len()))
}

fn f32s_le(b: &[u8], at: usize, n: usize) -> Result<Vec<f32>, String> {
    (0..n).map(|i| u32_le(b, at + 4 * i).map(f32::from_bits)).collect()
}

/// Reads a PC wrapper.
///
/// # Errors
/// No packfile, counts that differ, a field past the end, or no unique "1, k, k hashes" tail.
#[allow(
    clippy::many_single_char_names,
    reason = "the wrapper layout's field names (HAVOK-WRAP-1)"
)]
pub fn wrapper(b: &[u8]) -> Result<Wrapper, String> {
    let o = b
        .windows(MAGIC.len())
        .position(|w| w == MAGIC)
        .ok_or("no Havok packfile")?;
    let (n, n2) = (u32_le(b, 0)?, u32_le(b, 4)?);
    if n != n2 {
        return Err(format!("wrapper: part counts differ ({n}, {n2})"));
    }
    let n = n as usize;
    let words = (0..n).map(|i| u32_le(b, 8 + 4 * i)).collect::<Result<Vec<_>, _>>()?;
    let mut p = 8 + 4 * n;
    let a = usize::from(u16_le(b, p)?);
    let vectors = f32s_le(b, p + 2, 3 * a)?;
    p += 2 + 12 * a;
    let c = usize::from(u16_le(b, p)?);
    let boxes = f32s_le(b, p + 2, 6 * c)?;
    p += 2 + 24 * c;
    let mut tails = Vec::new();
    let mut q = p;
    while q + 8 <= o {
        if u32_le(b, q)? == 1 && (q + 8) as u64 + 4 * u64::from(u32_le(b, q + 4)?) == o as u64 {
            tails.push(q);
        }
        q += 1;
    }
    let [t] = tails[..] else {
        return Err(format!(
            "wrapper: {} candidates for the material list's start",
            tails.len()
        ));
    };
    let k = u32_le(b, t + 4)? as usize;
    let materials = (0..k)
        .map(|i| u32_le(b, t + 8 + 4 * i))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Wrapper {
        words,
        vectors,
        boxes,
        run: b.get(p..t).unwrap_or_default().to_vec(),
        materials,
        packfile_at: o,
    })
}

/// The largest difference of two float lists of one length (`None`: the lengths differ), and how many differ at all.
fn float_diff(a: &[f32], b: &[f32]) -> Option<(f64, usize)> {
    (a.len() == b.len()).then(|| {
        a.iter().zip(b).fold((0f64, 0usize), |(m, n), (x, y)| {
            if x.to_bits() == y.to_bits() {
                (m, n)
            } else {
                (m.max(f64::from((x - y).abs())), n + 1)
            }
        })
    })
}

/// A short, stable digest of a value list (FNV-1a 64 over the words): proves equality in a report without the values.
fn digest(words: impl IntoIterator<Item = u32>) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for w in words {
        for b in w.to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{h:016x}")
}

/// The leaf list's shape: how many parts, distinct leaves, the range, and whether it is non-decreasing.
fn leaf_shape(w: &[u32]) -> Value {
    let distinct: BTreeSet<u32> = w.iter().copied().collect();
    json!({
        "parts": w.len(),
        "distinct": distinct.len(),
        "min": w.iter().min(),
        "max": w.iter().max(),
        "sorted": w.windows(2).all(|p| p.first() <= p.get(1)),
        "digest": digest(w.iter().copied()),
    })
}

/// The packfile's objects as (class, offset from the data section's start), the data section's bounds, and the
/// pointer fixups as (slot, target) relative to the data section.
struct Objects {
    classes: Vec<String>,
    data: (usize, usize),
    /// slot -> target, both relative to the data section
    ptr: BTreeMap<usize, usize>,
    /// object offsets relative to the data section
    offsets: Vec<usize>,
    version: String,
}

fn objects(b: &[u8]) -> Result<Objects, String> {
    let pf = Packfile::parse(b).map_err(|e| e.to_string())?;
    let data = pf
        .sections
        .iter()
        .find(|s| s.name == "__data__")
        .ok_or("no __data__ section")?;
    let start = usize::try_from(data.start).map_err(|e| e.to_string())?;
    let end = start + data.local as usize;
    let rel = |x: u64| usize::try_from(x).ok().and_then(|x| x.checked_sub(start));
    let mut objs: Vec<(usize, String)> = pf
        .objects()
        .iter()
        .filter_map(|(o, c)| rel(*o).map(|o| (o, c.clone())))
        .collect();
    objs.sort();
    let ptr = pf
        .pointers()
        .iter()
        .filter_map(|(s, t)| Some((rel(*s)?, rel(*t)?)))
        .collect();
    Ok(Objects {
        classes: objs.iter().map(|o| o.1.clone()).collect(),
        offsets: objs.iter().map(|o| o.0).collect(),
        data: (start, end),
        ptr,
        version: pf.contents_version.clone(),
    })
}

/// The tolerance a float word may differ by and still count as the same value (absolute, or relative to the larger
/// magnitude): the console and PC builds of one asset round some baked values differently.
pub const FLOAT_TOL: f64 = 1e-4;

fn close(x: u32, y: u32) -> bool {
    let (fx, fy) = (f64::from(f32::from_bits(x)), f64::from(f32::from_bits(y)));
    if !fx.is_finite() || !fy.is_finite() {
        return false;
    }
    let gap = (fx - fy).abs();
    gap <= FLOAT_TOL || gap <= FLOAT_TOL * fx.abs().max(fy.abs())
}

/// The little-endian word at `at` (0 past the end: callers stay inside an object).
fn word_le(d: &[u8], at: usize) -> u32 {
    d.get(at..at + 4)
        .and_then(|w| <[u8; 4]>::try_from(w).ok())
        .map_or(0, u32::from_le_bytes)
}

/// The data sections word by word: pointer slots compared by the object (class, offset) they point into, other
/// words equal, or floats within [`FLOAT_TOL`]. Only when the two object lists have the same classes in the same
/// order and every object the same size.
#[allow(
    clippy::many_single_char_names,
    reason = "the two sides, a and b, and their words x and y"
)]
fn data_compare(a: &[u8], b: &[u8], oa: &Objects, ob: &Objects) -> Value {
    let (da, db) = (
        a.get(oa.data.0..oa.data.1).unwrap_or_default(),
        b.get(ob.data.0..ob.data.1).unwrap_or_default(),
    );
    if oa.classes != ob.classes {
        return json!({"compared": false, "why": "the object lists differ"});
    }
    // objects compared where both have the same extent (an object runs to the next one, the last to the data's end)
    let extent = |offs: &[usize], end: usize, k: usize| {
        let s = offs.get(k).copied().unwrap_or(end);
        (s, offs.get(k + 1).copied().unwrap_or(end))
    };
    let mut same_extent = Vec::new();
    for k in 0..oa.offsets.len() {
        let (s1, e1) = extent(&oa.offsets, da.len(), k);
        let (s2, e2) = extent(&ob.offsets, db.len(), k);
        if e1 - s1 == e2 - s2 {
            same_extent.push((k, s1, s2, e1 - s1));
        }
    }
    let (mut same, mut close_n, mut ptr_same, mut ptr_diff, mut diff) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut first_diffs: Vec<Value> = Vec::new();
    let obj_of = |offs: &[usize], at: usize| offs.partition_point(|&o| o <= at).saturating_sub(1);
    let mut by_class: BTreeMap<String, usize> = BTreeMap::new();
    let mut object_bytes = 0usize;
    for &(_, s1, s2, len) in &same_extent {
        object_bytes += len;
        for rel in (0..len.saturating_sub(3)).step_by(4) {
            let (at, bt) = (s1 + rel, s2 + rel);
            let pa = oa.ptr.get(&at);
            let pb = ob.ptr.get(&bt);
            if pa.is_some() || pb.is_some() {
                match (pa, pb) {
                    (Some(&x), Some(&y)) => {
                        let (ia, ib) = (obj_of(&oa.offsets, x), obj_of(&ob.offsets, y));
                        let rel_a = x - oa.offsets.get(ia).copied().unwrap_or(0);
                        let rel_b = y - ob.offsets.get(ib).copied().unwrap_or(0);
                        if ia == ib && rel_a == rel_b {
                            ptr_same += 1;
                        } else {
                            ptr_diff += 1;
                        }
                    }
                    _ => ptr_diff += 1,
                }
                continue;
            }
            let x = word_le(da, at);
            let y = word_le(db, bt);
            if x == y {
                same += 1;
            } else if close(x, y) {
                close_n += 1;
            } else {
                diff += 1;
                let o = obj_of(&oa.offsets, at);
                let class = oa.classes.get(o).cloned().unwrap_or_default();
                *by_class.entry(class.clone()).or_default() += 1;
                if first_diffs.len() < 8 {
                    first_diffs.push(json!({
                        "class": class,
                        "object": o,
                        "offset_in_object": at - oa.offsets.get(o).copied().unwrap_or(0),
                    }));
                }
            }
        }
    }
    json!({
        "compared": true,
        "objects": oa.offsets.len(),
        "objects_same_extent": same_extent.len(),
        "object_bytes_compared": object_bytes,
        "words_equal": same,
        "words_within_tolerance": close_n,
        "words_differ": diff,
        "pointers_same_target": ptr_same,
        "pointers_differ": ptr_diff,
        "differ_by_class": by_class,
        "first_differences": first_diffs,
    })
}

/// The semantic compare of two PC physics resources (`made` against `reference`): wrapper fields and packfile
/// objects. `equivalent` holds when everything but the leaf list matches (words, floats within [`FLOAT_TOL`],
/// pointers by target object) and the leaf lists have the same length; `identical` when the bytes are.
///
/// # Errors
/// Either file's wrapper or packfile cannot be read.
pub fn compare(made: &[u8], reference: &[u8]) -> Result<Value, String> {
    let (wa, wb) = (wrapper(made)?, wrapper(reference)?);
    let (oa, ob) = (objects(made)?, objects(reference)?);
    let vec_d = float_diff(&wa.vectors, &wb.vectors);
    let box_d = float_diff(&wa.boxes, &wb.boxes);
    let mut class_count_a: BTreeMap<&str, usize> = BTreeMap::new();
    let mut class_count_b: BTreeMap<&str, usize> = BTreeMap::new();
    for c in &oa.classes {
        *class_count_a.entry(c).or_default() += 1;
    }
    for c in &ob.classes {
        *class_count_b.entry(c).or_default() += 1;
    }
    let class_delta: BTreeMap<&str, (usize, usize)> = class_count_a
        .keys()
        .chain(class_count_b.keys())
        .map(|k| {
            (
                *k,
                (
                    class_count_a.get(k).copied().unwrap_or(0),
                    class_count_b.get(k).copied().unwrap_or(0),
                ),
            )
        })
        .filter(|(_, (x, y))| x != y)
        .collect();
    let pa = made.get(wa.packfile_at..).unwrap_or_default();
    let pb = reference.get(wb.packfile_at..).unwrap_or_default();
    let data = data_compare(made, reference, &oa, &ob);
    let leaves_equal = wa.words == wb.words;
    let shapes_equal = oa.classes == ob.classes
        && data.get("objects_same_extent") == data.get("objects")
        && data.get("words_differ").and_then(Value::as_u64) == Some(0)
        && data.get("pointers_differ").and_then(Value::as_u64) == Some(0);
    let tol_ok = |d: Option<(f64, usize)>| d.is_some_and(|(m, _)| m <= FLOAT_TOL);
    let equivalent = wa.words.len() == wb.words.len()
        && tol_ok(vec_d)
        && tol_ok(box_d)
        && wa.run == wb.run
        && wa.materials == wb.materials
        && shapes_equal;
    Ok(json!({
        "identical": made == reference,
        "equivalent_but_leaves": equivalent,
        "leaves_equal": leaves_equal,
        "bytes": [made.len(), reference.len()],
        "wrapper": {
            "parts": [wa.words.len(), wb.words.len()],
            "leaves": [leaf_shape(&wa.words), leaf_shape(&wb.words)],
            "vectors": [wa.vectors.len() / 3, wb.vectors.len() / 3],
            "vectors_max_diff": vec_d.map(|d| d.0),
            "vectors_differ": vec_d.map(|d| d.1),
            "boxes": [wa.boxes.len() / 6, wb.boxes.len() / 6],
            "boxes_max_diff": box_d.map(|d| d.0),
            "boxes_differ": box_d.map(|d| d.1),
            "run_bytes": [wa.run.len(), wb.run.len()],
            "run_equal": wa.run == wb.run,
            "materials": [wa.materials.len(), wb.materials.len()],
            "materials_equal": wa.materials == wb.materials,
            "materials_digest": [digest(wa.materials.iter().copied()), digest(wb.materials.iter().copied())],
        },
        "packfile": {
            "bytes": [pa.len(), pb.len()],
            "identical": pa == pb,
            "contents_version": [oa.version, ob.version],
            "objects": [oa.classes.len(), ob.classes.len()],
            "class_order_equal": oa.classes == ob.classes,
            "class_count_differences": class_delta,
            "data_bytes": [oa.data.1 - oa.data.0, ob.data.1 - ob.data.0],
            "data": data,
        },
    }))
}

// ---------------------------------------------------------------- the `conv` op

/// The `havok.550` stage of the `conv` op (round ONS-PORT-01f; the design's `conv <stage>`): one named xenolith stage
/// over one source entry of the same name. The op's one handler, [`crate::ons_ops::ConvOp`], sends it the bodies whose
/// `stage` is [`STAGE`]. Its body:
///
/// ```text
/// @C1 conv
/// stage havok.550
/// from X1
/// classes S3
/// @end
/// ```
///
/// `from` names the source whose same-name entry is converted; `classes` the stock `BFBC2Game.exe` whose Havok class
/// layouts the converter reads (`havok.550` only). Another stage is refused.
#[derive(Default)]
pub struct Conv {
    classes: std::cell::RefCell<HashMap<std::path::PathBuf, std::rc::Rc<Classes>>>,
}

/// A `conv` body's fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvBody {
    /// The stage (`havok.550`).
    pub stage: String,
    /// The source whose same-name entry is converted.
    pub from: String,
    /// The source holding the game's Havok classes (`BFBC2Game.exe`).
    pub classes: Option<String>,
}

impl ConvBody {
    /// The body's lines.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut v = vec![format!("stage {}", self.stage), format!("from {}", self.from)];
        if let Some(c) = &self.classes {
            v.push(format!("classes {c}"));
        }
        v
    }

    /// Reads a body's lines.
    ///
    /// # Errors
    /// An unknown key, a key given twice, or no `stage` / `from`.
    pub fn parse(lines: &[String]) -> Result<Self, String> {
        let (mut stage, mut from, mut classes) = (None, None, None);
        for l in lines {
            let slot = match l.split_once(' ') {
                Some(("stage", v)) => (&mut stage, v),
                Some(("from", v)) => (&mut from, v),
                Some(("classes", v)) => (&mut classes, v),
                _ => return Err(format!("conv body line `{l}`")),
            };
            if slot.0.replace(slot.1.to_owned()).is_some() {
                return Err(format!("conv body line `{l}`: its key given twice"));
            }
        }
        Ok(Self {
            stage: stage.ok_or("conv body: no `stage`")?,
            from: from.ok_or("conv body: no `from`")?,
            classes,
        })
    }
}

impl Conv {
    fn body(entry: &Entry, recipe: &Recipe) -> Result<ConvBody, String> {
        let Op::Ext { arg, .. } = &entry.op else {
            return Err("not an extension op".into());
        };
        let b = recipe.body(arg).ok_or_else(|| format!("no body `{arg}`"))?;
        if b.kind != "conv" {
            return Err(format!("body `{arg}` is a `{}` body", b.kind));
        }
        ConvBody::parse(&b.lines)
    }

    /// The source entry a `havok.550` op reads (see [`xenolith_recipe::OpHandler::reads`]).
    #[must_use]
    pub fn reads(&self, recipe: &Recipe, entry: &Entry) -> Vec<(String, String)> {
        Self::body(entry, recipe).map_or_else(|_| Vec::new(), |b| vec![(b.from, entry.name.clone())])
    }

    /// Writes a `havok.550` op's bytes (see [`xenolith_recipe::OpHandler::produce`]).
    ///
    /// # Errors
    /// A malformed body, another stage, no classes source, the converter's refusal.
    pub fn produce(&self, cx: &OpCx<'_>, entry: &Entry, out: &mut dyn Write) -> Result<(), String> {
        let b = Self::body(entry, cx.recipe)?;
        if b.stage != STAGE {
            return Err(format!("conv: stage `{}` is not handled here", b.stage));
        }
        let cid = b.classes.as_deref().ok_or("conv havok.550: no `classes` source")?;
        let exe = cx.source_path(cid)?;
        let classes = {
            let mut cache = self.classes.borrow_mut();
            if let Some(c) = cache.get(&exe) {
                c.clone()
            } else {
                let data = std::fs::read(&exe).map_err(|e| format!("{}: {e}", exe.display()))?;
                let c = std::rc::Rc::new(classes_from_exe(&data)?);
                cache.insert(exe.clone(), c.clone());
                c
            }
        };
        let mut raw = Vec::new();
        cx.read_source_entry(&b.from, &entry.name, &mut raw)?;
        let pc = conv(&raw, &classes).map_err(|e| format!("conv havok.550 {}: {e}", entry.name))?;
        out.write_all(&pc).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------- reading bundles

/// The entries of a bundle whose lower-case names `want` accepts: lower name -> (name as stored, bytes).
///
/// # Errors
/// The bundle cannot be read.
pub fn read_entries(path: &Path, want: &dyn Fn(&str) -> bool) -> Result<BTreeMap<String, (String, Vec<u8>)>, String> {
    let mut f = FbrbFile::open(path)?;
    let header = f.header().clone();
    let idx: Vec<usize> = (0..header.entries.len())
        .filter(|&i| {
            header
                .entries
                .get(i)
                .is_some_and(|e| !e.is_deleted() && want(&e.name.to_ascii_lowercase()))
        })
        .collect();
    let mut buf: HashMap<usize, Vec<u8>> = HashMap::new();
    let mut done: Vec<usize> = Vec::new();
    ContainerFile::stream(
        &mut f,
        &idx,
        &mut |i, d| {
            buf.entry(i).or_default().extend_from_slice(d);
            Ok(())
        },
        &mut |i| {
            done.push(i);
            Ok(())
        },
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = BTreeMap::new();
    for i in done {
        if let Some(e) = header.entries.get(i) {
            out.insert(
                e.name.to_ascii_lowercase(),
                (e.name.clone(), buf.remove(&i).unwrap_or_default()),
            );
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- the level partition's world

/// The model groups' and world entities' instance types (restored stage 2's `WORLD` without `LevelData`).
pub const WORLD: [&str; 10] = [
    "TerrainEntityData",
    "ForestEntityData",
    "TreeMemberData",
    "MiddlegrowthModelGroupEntityData",
    "MiddlegrowthModelGroupMemberData",
    "RigidModelGroupEntityData",
    "RigidModelGroupMemberData",
    "StaticModelGroupEntityData",
    "StaticModelGroupMemberData",
    "StaticEnvmapEntityData",
];
/// The world's entities (the `LevelData.Objects` world items).
pub const WORLD_ENTITIES: [&str; 6] = [
    "TerrainEntityData",
    "ForestEntityData",
    "MiddlegrowthModelGroupEntityData",
    "RigidModelGroupEntityData",
    "StaticModelGroupEntityData",
    "StaticEnvmapEntityData",
];

/// The cull trees a level partition names (`levels/<lv>/<kind>/<guid>`).
pub const CULL_TREES: [&str; 2] = ["staticculltree_client", "staticculltree_exclusive"];

fn attr<'a>(n: &'a Node, name: &str) -> Option<&'a str> {
    n.attributes.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn kids(n: &Node) -> &[Node] {
    n.children.as_deref().unwrap_or(&[])
}

fn walk<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
    out.push(n);
    for k in kids(n) {
        walk(k, out);
    }
}

/// A partition's XML tree (DbxEdit's export, parsed).
///
/// # Errors
/// Not a readable partition.
pub fn tree(dbx: &[u8], name: &str) -> Result<Node, String> {
    let xml = dbxedit::convert(dbx).map_err(|e| format!("{name}: {e}"))?;
    dbxedit::parse_xml(&xml, name).map_err(|e| format!("{name}: {e}"))
}

/// One instance: upper-case GUID, short type, node.
struct Inst<'a> {
    guid: String,
    ty: String,
    node: &'a Node,
}

fn insts(root: &Node) -> Vec<Inst<'_>> {
    kids(root)
        .iter()
        .filter(|n| n.tag == "instance")
        .map(|n| Inst {
            guid: attr(n, "guid").unwrap_or_default().to_ascii_uppercase(),
            ty: attr(n, "type")
                .unwrap_or_default()
                .rsplit('.')
                .next()
                .unwrap_or_default()
                .to_owned(),
            node: n,
        })
        .collect()
}

/// Two elements with the same tag, text, attributes and children (recursively).
fn same_node(a: &Node, b: &Node) -> bool {
    a.tag == b.tag
        && a.text == b.text
        && a.attributes == b.attributes
        && kids(a).len() == kids(b).len()
        && kids(a).iter().zip(kids(b)).all(|(x, y)| same_node(x, y))
}

/// Local references (36 characters, no `/`) under a node, upper case, in document order.
fn local_refs(n: &Node) -> Vec<String> {
    let mut all = Vec::new();
    walk(n, &mut all);
    all.into_iter()
        .filter_map(|x| attr(x, "ref"))
        .filter(|r| r.len() == 36 && !r.contains('/'))
        .map(str::to_ascii_uppercase)
        .collect()
}

/// Every reference string under a node.
fn all_refs(n: &Node) -> Vec<String> {
    let mut all = Vec::new();
    walk(n, &mut all);
    all.into_iter()
        .filter_map(|x| attr(x, "ref"))
        .map(str::to_owned)
        .collect()
}

/// A field's text (the first child element of that name).
fn field<'a>(n: &'a Node, name: &str) -> Option<&'a str> {
    kids(n)
        .iter()
        .find(|k| attr(k, "name") == Some(name))
        .map(|k| k.text.as_str())
}

/// The items of an array field: their `ref`s (or texts).
fn array_refs(n: &Node, name: &str) -> Vec<String> {
    kids(n)
        .iter()
        .find(|k| k.tag == "array" && attr(k, "name") == Some(name))
        .map_or_default(|a| {
            kids(a)
                .iter()
                .map(|it| attr(it, "ref").unwrap_or(it.text.as_str()).to_owned())
                .collect()
        })
}

/// The `Enumeration`s of a member type's `SpawnDatas`, in order.
fn spawn_enums(n: &Node) -> Vec<String> {
    kids(n)
        .iter()
        .find(|k| k.tag == "array" && attr(k, "name") == Some("SpawnDatas"))
        .map_or_default(|a| {
            kids(a)
                .iter()
                .filter_map(|c| field(c, "Enumeration").map(str::to_owned))
                .collect()
        })
}

/// What the world swap did to a level partition (counts only).
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct SwapReport {
    /// World entities of the reference (stage 2's Linux world) replaced by the Xbox level's, by type.
    pub entities_replaced: BTreeMap<String, usize>,
    /// Xbox world entities added with no reference entity of their type to replace.
    pub entities_added: usize,
    /// Instances grafted from the Xbox partition (entities and what they reference that the partition lacked).
    pub instances_grafted: usize,
    /// Reference instances dropped (the Linux world and what only it referenced), by type.
    pub instances_dropped: BTreeMap<String, usize>,
    /// References to dropped instances met while dropping (array items removed, single references nulled).
    pub references_met: usize,
    /// Placed objects whose cull slot (`Enumeration`) was set to the Xbox level's.
    pub cull_slots_set: usize,
    /// Placed objects already holding the Xbox level's slot.
    pub cull_slots_same: usize,
    /// Cull tree references pointed at the Xbox level's trees.
    pub cull_tree_refs: usize,
    /// World instances the two partitions share by GUID, and how many of them differ.
    pub shared_world: usize,
    /// Of `shared_world`, those whose fields differ (kept as the reference has them).
    pub shared_world_differ: usize,
    /// Strings of the table no element uses after the swap, dropped (round ONS-COMPACT-1).
    pub strings_dropped: usize,
}

/// The stage-2 world swap of a level partition (round ONS-PORT-01f): the reference's level partition `l` (restored
/// stage 2: the console gameplay on the Linux server world) with its world taken from the ported Xbox level partition
/// `c` instead - each Linux world entity replaced in `LevelData.Objects` by the Xbox entity of its type (in order),
/// the Xbox entities and what they reference grafted, the Linux world and what only it referenced dropped, every
/// placed object's cull slot set to the Xbox level's, and the cull tree references pointed at the Xbox level's trees.
/// Everything else (the gameplay, the AI fields, the material grid, stage 2's other edits) stays as the reference has
/// it.
///
/// Then the string table is compacted (round ONS-COMPACT-1, stage `onslaught.world` 1): the strings no element uses
/// any more - the dropped Linux world's GUIDs and names, and those the reference already left unused - are dropped
/// and the indexes renumbered (`EditDbx::compact_strings`), so the partition carries no dead Linux strings. DICE's
/// own partitions hold no unused string either (the suite's spec, DBX-STR-3).
///
/// # Errors
/// A partition that cannot be read or edited, no `LevelData` in either.
pub fn swap_level(l: &[u8], c: &[u8], lv: &str) -> Result<(Vec<u8>, SwapReport), String> {
    let (mut f, mut rep) = swap_tree(l, c, lv)?;
    rep.strings_dropped = f.compact_strings().map_err(|e| format!("compact strings: {e}"))?;
    let out = dbxedit::serialize(&f).map_err(|e| format!("serialize: {e}"))?;
    Ok((out, rep))
}

/// What [`compaction_proof`] found: the two files hold the same tree and differ only in their string tables.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CompactionProof {
    /// Elements compared (every one under the roots), attributes and values among them.
    pub elements: usize,
    /// Attribute (name, value) pairs compared.
    pub attributes: usize,
    /// Values (text, numbers, scalars) compared.
    pub values: usize,
    /// Instance GUIDs (`guid` attributes) of each file.
    pub instances: usize,
    /// References (`ref` attributes and GUID-shaped texts) that name an instance of the file, in each.
    pub local_refs_resolving: usize,
    /// Every other reference (another partition's `<partition>/<GUID>`, or null), equal in both.
    pub other_refs: usize,
    /// String counts of the old and the new table.
    pub strings: (usize, usize),
    /// Old strings no element uses (all of them dropped, none other).
    pub unused_old: usize,
}

/// The proof that `new` is `old` with its string table compacted (round ONS-COMPACT-1): read both; each element
/// under the roots, in order, has the same tag, kind, attributes (names and values as strings), container byte,
/// value (a text's string, any other value's bytes) and children; the kept header word and the bytes after the tree
/// are equal; every reference that resolves to an instance in `old` resolves in `new`; and `new`'s table is `old`'s
/// without the strings no element uses, in the same order (string 0 kept). So only the table, the header words that
/// size it and the indexes into it differ.
///
/// # Errors
/// A file that does not read, or the first difference found.
pub fn compaction_proof(old: &[u8], new: &[u8]) -> Result<CompactionProof, String> {
    let a = dbxedit::read(old).map_err(|e| format!("old: {e}"))?;
    let b = dbxedit::read(new).map_err(|e| format!("new: {e}"))?;
    if a.header != b.header || a.trailing() != b.trailing() {
        return Err("the kept header word or the bytes after the tree differ".into());
    }
    if a.roots().len() != b.roots().len() {
        return Err("the root counts differ".into());
    }
    let mut p = CompactionProof {
        strings: (a.strings().len(), b.strings().len()),
        ..CompactionProof::default()
    };
    let mut used = vec![false; a.strings().len()];
    if let Some(u) = used.first_mut() {
        *u = true;
    }
    let (mut sa, mut sb) = (Refs::default(), Refs::default());
    let mut stack: Vec<(dbxedit::NodeId, dbxedit::NodeId)> =
        a.roots().iter().copied().zip(b.roots().iter().copied()).rev().collect();
    while let Some((x, y)) = stack.pop() {
        p.elements += 1;
        let here = || format!("element {} ({})", p.elements, String::from_utf8_lossy(a.tag(x)));
        if a.tag(x) != b.tag(y) || a.kind(x) != b.kind(y) || a.container_byte(x) != b.container_byte(y) {
            return Err(format!("{}: tag, kind or container byte differ", here()));
        }
        let (ax, bx): (Vec<_>, Vec<_>) = (a.attributes(x).collect(), b.attributes(y).collect());
        if ax != bx {
            return Err(format!("{}: attributes differ", here()));
        }
        p.attributes += ax.len();
        sa.note(&a, x);
        sb.note(&b, y);
        let mut mark = |i: u32| {
            if let Some(u) = used.get_mut(i as usize) {
                *u = true;
            }
        };
        mark(a.tag_id(x));
        for &(k, v) in a.attr_ids(x) {
            mark(k);
            mark(v);
        }
        match a.kind(x) {
            dbxedit::CONTAINER => {
                let (ca, cb) = (a.children(x).unwrap_or_default(), b.children(y).unwrap_or_default());
                if ca.len() != cb.len() {
                    return Err(format!("{}: child counts differ", here()));
                }
                stack.extend(ca.iter().copied().zip(cb.iter().copied()).rev());
            }
            dbxedit::TEXT => {
                p.values += 1;
                if a.text(x) != b.text(y) {
                    return Err(format!("{}: texts differ", here()));
                }
                if let Some(i) = a.text_id(x) {
                    mark(i);
                }
            }
            _ => {
                p.values += 1;
                if a.payload(x) != b.payload(y) {
                    return Err(format!("{}: values differ", here()));
                }
            }
        }
    }
    p.instances = sb.guids.len();
    if sa.guids != sb.guids || sa.refs != sb.refs {
        return Err("the instance GUIDs or the references differ".into());
    }
    for r in &sa.refs {
        match (sa.resolves(r), sb.resolves(r)) {
            (true, true) => p.local_refs_resolving += 1,
            (false, false) => p.other_refs += 1,
            _ => {
                return Err(format!(
                    "a reference resolves in one file only: {}",
                    String::from_utf8_lossy(r)
                ));
            }
        }
    }
    p.unused_old = used.iter().filter(|u| !**u).count();
    let kept: Vec<&Vec<u8>> = a
        .strings()
        .iter()
        .zip(&used)
        .filter(|(_, u)| **u)
        .map(|(s, _)| s)
        .collect();
    if kept.len() != b.strings().len() || kept.iter().zip(b.strings()).any(|(x, y)| *x != y) {
        return Err("the new table is not the old one without its unused strings, in order".into());
    }
    Ok(p)
}

/// One file's instance GUIDs and references, for [`compaction_proof`].
#[derive(Default)]
struct Refs {
    /// `guid` attribute values, upper case.
    guids: HashSet<Vec<u8>>,
    /// `ref` attribute values and GUID-long texts, in order.
    refs: Vec<Vec<u8>>,
}

impl Refs {
    /// Takes `n`'s `guid` and `ref` attributes and, if it is at least GUID-long, its text.
    fn note(&mut self, f: &dbxedit::EditDbx, n: dbxedit::NodeId) {
        for (name, v) in f.attributes(n) {
            match name {
                b"guid" => {
                    self.guids.insert(v.to_ascii_uppercase());
                }
                b"ref" => self.refs.push(v.to_vec()),
                _ => {}
            }
        }
        if let Some(t) = f.text(n).filter(|t| t.len() >= 36) {
            self.refs.push(t.to_vec());
        }
    }

    /// Whether `r` names an instance of this file (a bare GUID, not another partition's `<partition>/<GUID>`).
    fn resolves(&self, r: &[u8]) -> bool {
        let g = r.get(r.len().saturating_sub(36)..).unwrap_or(r).to_ascii_uppercase();
        (r.len() == 36 || !r.contains(&b'/')) && self.guids.contains(&g)
    }
}

/// [`swap_level`]'s swap, before the string table is compacted.
#[allow(clippy::too_many_lines, reason = "the swap's steps, in order")]
#[allow(
    clippy::many_single_char_names,
    reason = "l and c: the reference (Linux-world) and the Xbox level"
)]
fn swap_tree(l: &[u8], c: &[u8], lv: &str) -> Result<(dbxedit::EditDbx, SwapReport), String> {
    let lt = tree(l, "reference level")?;
    let ct = tree(c, "Xbox level")?;
    let li = insts(&lt);
    let ci = insts(&ct);
    let cset: HashSet<&str> = ci.iter().map(|i| i.guid.as_str()).collect();
    let ctype: HashMap<&str, &Inst<'_>> = ci.iter().map(|i| (i.guid.as_str(), i)).collect();
    let ltype: HashMap<&str, &Inst<'_>> = li.iter().map(|i| (i.guid.as_str(), i)).collect();
    let ld = |v: &[Inst<'_>]| -> Result<String, String> {
        let g: Vec<&Inst<'_>> = v.iter().filter(|i| i.ty == "LevelData").collect();
        match g.as_slice() {
            [one] => Ok(one.guid.clone()),
            _ => Err(format!("expected one LevelData, found {}", g.len())),
        }
    };
    let (ld_l, ld_c) = (ld(&li)?, ld(&ci)?);
    let objects = |v: &HashMap<&str, &Inst<'_>>, g: &str| -> Vec<String> {
        v.get(g)
            .map_or_default(|i| array_refs(i.node, "Objects"))
            .into_iter()
            .map(|r| r.to_ascii_uppercase())
            .collect()
    };
    let (obj_l, obj_c) = (objects(&ltype, &ld_l), objects(&ctype, &ld_c));
    let mut rep = SwapReport::default();
    // the pairs: k-th Linux world entity of a type -> k-th Xbox world entity of that type (Objects order)
    let world_of = |objs: &[String], tys: &HashMap<&str, &Inst<'_>>, foreign: &dyn Fn(&str) -> bool| {
        let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for g in objs {
            if let Some(i) = tys.get(g.as_str())
                && WORLD_ENTITIES.contains(&i.ty.as_str())
                && foreign(g)
            {
                m.entry(i.ty.clone()).or_default().push(g.clone());
            }
        }
        m
    };
    let lset: HashSet<&str> = li.iter().map(|i| i.guid.as_str()).collect();
    let l_world = world_of(&obj_l, &ltype, &|g| !cset.contains(g));
    let c_world = world_of(&obj_c, &ctype, &|g| !lset.contains(g));
    let mut f = dbxedit::read(l).map_err(|e| format!("reference level: {e}"))?;
    let src = dbxedit::read(c).map_err(|e| format!("Xbox level: {e}"))?;
    let mut added_last: Option<String> = None;
    for ty in WORLD_ENTITIES {
        let lw = l_world.get(ty).cloned().unwrap_or_default();
        let cw = c_world.get(ty).cloned().unwrap_or_default();
        for (k, cg) in cw.iter().enumerate() {
            let before = lw.get(k).cloned();
            rep.instances_grafted +=
                dbxedit::editor::graft(&mut f, &src, cg, before.as_deref()).map_err(|e| format!("graft {cg}: {e}"))?;
            dbxedit::editor::add_item(&mut f, &ld_l, "Objects", cg, before.as_deref())
                .map_err(|e| format!("Objects item {cg}: {e}"))?;
            if before.is_some() {
                *rep.entities_replaced.entry(ty.to_owned()).or_default() += 1;
            } else {
                rep.entities_added += 1;
            }
            added_last = Some(cg.clone());
        }
    }
    let _ = added_last;
    // the drop set: the Linux world instances, then (to a fixed point) reference-only instances every referrer of
    // which is dropped
    let mut referrers: HashMap<String, HashSet<String>> = HashMap::new();
    for i in &li {
        for r in local_refs(i.node) {
            if r != i.guid {
                referrers.entry(r).or_default().insert(i.guid.clone());
            }
        }
    }
    let mut dropped: BTreeSet<String> = li
        .iter()
        .filter(|i| WORLD.contains(&i.ty.as_str()) && !cset.contains(i.guid.as_str()))
        .map(|i| i.guid.clone())
        .collect();
    loop {
        let more: Vec<String> = li
            .iter()
            .filter(|i| {
                !dropped.contains(&i.guid)
                    && !cset.contains(i.guid.as_str())
                    && i.ty != "LevelData"
                    && referrers
                        .get(&i.guid)
                        .is_some_and(|rs| !rs.is_empty() && rs.iter().all(|r| dropped.contains(r)))
            })
            .map(|i| i.guid.clone())
            .collect();
        if more.is_empty() {
            break;
        }
        dropped.extend(more);
    }
    for i in &li {
        if dropped.contains(&i.guid) {
            let (n, refs) = dbxedit::editor::drop(&mut f, &i.guid).map_err(|e| format!("drop {}: {e}", i.guid))?;
            if n > 0 {
                *rep.instances_dropped.entry(i.ty.clone()).or_default() += n;
            }
            rep.references_met += refs;
        }
    }
    // cull slots
    for i in &li {
        if i.ty != "ReferenceObjectData" {
            continue;
        }
        let Some(x) = ctype.get(i.guid.as_str()) else { continue };
        let (Some(a), Some(b)) = (field(i.node, "Enumeration"), field(x.node, "Enumeration")) else {
            continue;
        };
        if a == b {
            rep.cull_slots_same += 1;
        } else if dbxedit::editor::set_field(&mut f, &i.guid, "Enumeration", b)
            .map_err(|e| format!("Enumeration of {}: {e}", i.guid))?
        {
            rep.cull_slots_set += 1;
        }
    }
    // cull trees
    for kind in CULL_TREES {
        let key = format!("levels/{lv}/{kind}/");
        let find = |t: &Node| {
            all_refs(t)
                .into_iter()
                .find(|r| r.to_ascii_lowercase().starts_with(&key))
        };
        if let (Some(a), Some(b)) = (find(&lt), find(&ct))
            && a != b
        {
            rep.cull_tree_refs += dbxedit::editor::replace(&mut f, &a, &b);
        }
    }
    // shared world instances (kept as the reference has them)
    for i in &li {
        if WORLD.contains(&i.ty.as_str())
            && let Some(x) = ctype.get(i.guid.as_str())
        {
            rep.shared_world += 1;
            if !same_node(i.node, x.node) {
                rep.shared_world_differ += 1;
            }
        }
    }
    Ok((f, rep))
}

// ---------------------------------------------------------------- the world's consistency

/// The model groups of a level, each with its member types' cull slots: (entity type, havok asset name, the
/// `Enumeration`s of every member type's `SpawnDatas` in order, the physics part total (the last member type's
/// `PhysicsPartCount`, an end: LEVEL-MG-6)).
fn groups(level: &Node) -> Vec<(String, String, Vec<String>, Option<u64>)> {
    let li = insts(level);
    let by: HashMap<&str, &Inst<'_>> = li.iter().map(|i| (i.guid.as_str(), i)).collect();
    let mut out = Vec::new();
    for i in &li {
        if ![
            "ForestEntityData",
            "MiddlegrowthModelGroupEntityData",
            "RigidModelGroupEntityData",
            "StaticModelGroupEntityData",
        ]
        .contains(&i.ty.as_str())
        {
            continue;
        }
        let havok = kids(i.node)
            .iter()
            .find(|k| attr(k, "name") == Some("PhysicsData"))
            .and_then(|k| attr(k, "ref"))
            .and_then(|r| by.get(r.to_ascii_uppercase().as_str()))
            // PhysicsEntityData -> its Asset (the Physics.HavokAsset, named as the resource)
            .and_then(|p| {
                field(p.node, "Name").map(str::to_owned).or_else(|| {
                    kids(p.node)
                        .iter()
                        .find(|k| attr(k, "name") == Some("Asset"))
                        .and_then(|k| attr(k, "ref"))
                        .and_then(|r| by.get(r.to_ascii_uppercase().as_str()))
                        .and_then(|h| field(h.node, "Name"))
                        .map(str::to_owned)
                })
            })
            .unwrap_or_default();
        let mut enums = Vec::new();
        let mut parts = None;
        for m in array_refs(i.node, "MemberDatas") {
            if let Some(md) = by.get(m.to_ascii_uppercase().as_str()) {
                enums.extend(spawn_enums(md.node));
                if let Some(p) = field(md.node, "PhysicsPartCount").and_then(|t| t.trim().parse::<u64>().ok()) {
                    parts = Some(p);
                }
            }
        }
        out.push((i.ty.clone(), havok, enums, parts));
    }
    out
}

/// The world's consistency on a level's bundle entries (round ONS-PORT-01f), for each model group: its havok asset
/// partition's `Enums` are the member types' cull slots in order (LEVEL-MG-7) and as many as its `Assets` (LEVEL-MG-5);
/// its physics resource's part count is the last member type's `PhysicsPartCount` (LEVEL-MG-6) and its part words,
/// read as runs, are the `Enums` in order (HAVOK-RUN-3); and every physics material hash is one of the resource's own
/// list (the run's indices are in range). `entries` maps lower-case entry names to bytes.
///
/// # Errors
/// A partition or resource that cannot be read.
pub fn world_check(level: &[u8], entries: &BTreeMap<String, (String, Vec<u8>)>) -> Result<Value, String> {
    let lt = tree(level, "level")?;
    let mut rows = Vec::new();
    let mut ok = true;
    for (ty, havok, enums, parts) in groups(&lt) {
        let low = havok.to_ascii_lowercase();
        let dbx = entries.get(&format!("{low}.dbx"));
        let res = entries.get(&format!("{low}.res"));
        let (Some((_, dbx)), Some((_, res))) = (dbx, res) else {
            ok = false;
            rows.push(json!({"group": ty, "havok": havok, "ok": false, "why": "no havok asset partition or resource in the bundle"}));
            continue;
        };
        let ht = tree(dbx, &havok)?;
        let hi = insts(&ht);
        let (h_enums, h_assets) = hi.first().map_or((Vec::new(), 0), |h| {
            (
                kids(h.node)
                    .iter()
                    .find(|k| attr(k, "name") == Some("Enums"))
                    .map_or_default(|a| {
                        a.text
                            .split('/')
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    }),
                array_refs(h.node, "Assets").len(),
            )
        });
        let w = wrapper(res)?;
        let mut runs: Vec<String> = Vec::new();
        for x in &w.words {
            let s = x.to_string();
            if runs.last() != Some(&s) {
                runs.push(s);
            }
        }
        let enums_match = h_enums == enums;
        let assets_match = h_assets == enums.len();
        let parts_match = parts.is_none_or(|p| p == w.words.len() as u64);
        let words_match = runs == enums;
        let row_ok = enums_match && assets_match && parts_match && words_match;
        ok &= row_ok;
        rows.push(json!({
            "group": ty,
            "havok": havok,
            "instances": enums.len(),
            "physics_parts": w.words.len(),
            "level_mg_7_enums_are_spawn_slots": enums_match,
            "level_mg_5_assets_per_instance": assets_match,
            "level_mg_6_part_total": parts_match,
            "havok_run_3_part_words_are_slots": words_match,
            "materials": w.materials.len(),
            "ok": row_ok,
        }));
    }
    Ok(json!({"ok": ok, "groups": rows}))
}

// ---------------------------------------------------------------- the world-source targets

/// One entry the Xbox world changes against the reference: a `DIFFERENCES.toml` row.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Difference {
    /// The target file.
    pub target: String,
    /// The entry.
    pub entry: String,
    /// Always `world-source`.
    pub kind: &'static str,
    /// What the entry is and where it comes from now.
    pub reason: String,
    /// What proves it.
    pub proof: String,
    /// The reference entry's SHA-1 and the new one.
    pub reference_sha1: String,
    /// The new entry's SHA-1.
    pub sha1: String,
}

/// One level's inputs for [`world_level`].
pub struct LevelInputs<'a> {
    /// `ons_mp_00N`.
    pub level: &'a str,
    /// The reference module.
    pub reference: &'a Path,
    /// The raw Xbox `level-00.fbrb` of the level.
    pub xbox: &'a Path,
    /// Its port (`port-fbrb`).
    pub port: &'a Path,
    /// The stock PC folder (the client's own world, for the compare's envelope).
    pub bfbc2: &'a Path,
}

/// A level's two bundles with the Xbox world: entry changes per target (lower name -> new bytes), the differences,
/// the consistency check and the semantic compares.
pub struct WorldLevel {
    /// target -> lower entry name -> new bytes.
    pub changes: BTreeMap<String, BTreeMap<String, Vec<u8>>>,
    /// The `DIFFERENCES.toml` rows.
    pub differences: Vec<Difference>,
    /// The report's part (swap counts, consistency, compares).
    pub report: Value,
}

fn sha1_hex(b: &[u8]) -> String {
    sha1_smol::Sha1::from(b).digest().to_string()
}

/// The Xbox world of one level (round ONS-PORT-01f), in both of its bundles (`levels/<lv>` and `dist/levels/<lv>`):
/// - each model group's physics `Levels/<LV>/<group>_HavokAsset.res`: `conv havok.550` of the Xbox level's;
/// - each model group's partition `<group>_HavokAsset.dbx` and the two static cull trees: the ported Xbox level's;
/// - the level partition `Levels/<LV>.dbx` (the `levels` bundle only): [`swap_level`].
///
/// Entries the reference does not hold are not added (each bundle keeps its own entry list).
///
/// # Errors
/// A bundle or partition that cannot be read, a conversion refused.
#[allow(clippy::too_many_lines, reason = "the level's steps, in order")]
pub fn world_level(inp: &LevelInputs<'_>, classes: &Classes) -> Result<WorldLevel, String> {
    let lv = inp.level;
    let up = lv.to_ascii_uppercase();
    let pc = lv.trim_start_matches("ons_");
    let pre = format!("levels/{lv}/");
    let level_name = format!("levels/{lv}.dbx");
    let is_world = |n: &str| -> bool {
        n == level_name
            || n.strip_prefix(&pre).is_some_and(|rest| {
                !rest.contains('/')
                    && (rest.ends_with("_havokasset.res")
                        || rest.ends_with("_havokasset.dbx")
                        || CULL_TREES.iter().any(|k| rest == format!("{k}.dbx")))
            })
    };
    let xbox = read_entries(inp.xbox, &|n| n.starts_with(&pre) && n.ends_with("_havokasset.res"))?;
    let port = read_entries(inp.port, &is_world)?;
    let stock_dist = inp.bfbc2.join(format!("Dist/win32/levels/{pc}/level-00.fbrb"));
    let pc_pre = format!("levels/{pc}/");
    let stock = if stock_dist.is_file() {
        read_entries(&stock_dist, &|n| {
            n.strip_prefix(&pc_pre)
                .is_some_and(|r| !r.contains('/') && r.ends_with("_havokasset.res"))
        })?
    } else {
        BTreeMap::new()
    };
    // the new world's bytes, by lower name (the level partition is made per target below)
    let mut made: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut convs = Vec::new();
    for (low, (name, raw)) in &xbox {
        let pc_bytes = conv(raw, classes).map_err(|e| format!("conv havok.550 {name}: {e}"))?;
        convs.push((low.clone(), name.clone()));
        made.insert(low.clone(), pc_bytes);
    }
    for (low, (_, b)) in &port {
        if low != &level_name && !low.ends_with(".res") {
            made.insert(low.clone(), b.clone());
        }
    }
    let mut changes: BTreeMap<String, BTreeMap<String, Vec<u8>>> = BTreeMap::new();
    let mut differences = Vec::new();
    let mut swaps = Vec::new();
    let mut compares = Vec::new();
    let mut checks = Vec::new();
    for rel in [
        format!("levels/{lv}/level-00.fbrb"),
        format!("dist/levels/{lv}/level-00.fbrb"),
    ] {
        let path = inp.reference.join(&rel);
        let refs = read_entries(&path, &is_world)?;
        let mut ch: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut after: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();
        for (low, (name, old)) in &refs {
            let (new, reason, proof) = if low == &level_name {
                let c = port
                    .get(low)
                    .ok_or_else(|| format!("{rel}: the ported Xbox level has no {name}"))?;
                let (b, rep) = swap_level(old, &c.1, lv)?;
                swaps.push(json!({"target": rel, "entry": name, "swap": rep}));
                (
                    b,
                    "the level partition with the Xbox level's world (model groups, forest, terrain and envmap entities, their member types and cull slots, the cull trees' references) in place of restored stage 2's Linux server world; gameplay, AI fields and the material grid as the reference",
                    "world_check (LEVEL-MG-5/6/7, HAVOK-RUN-3) on the new bundle; swap counts in the report",
                )
            } else if let Some(b) = made.get(low) {
                if low.ends_with(".res") {
                    (
                        b.clone(),
                        "conv havok.550 of the Xbox level's resource of this name (Xbox world route) in place of DICE's Linux server physics",
                        "the semantic Havok compare (ons_world::compare) against the reference's resource, with DICE's own Linux-vs-PC-client pair as the envelope; world_check",
                    )
                } else if low.ends_with("_havokasset.dbx") {
                    (
                        b.clone(),
                        "the ported Xbox level's model-group partition (Assets, Transforms, Enums of the Xbox world) in place of the Linux server world's",
                        "world_check: its Enums are the level partition's cull slots and the resource's part words",
                    )
                } else {
                    (
                        b.clone(),
                        "the ported Xbox level's static cull tree (the Xbox world's leaves) in place of the Linux server world's",
                        "world_check: the cull slots it numbers are the model groups' Enums",
                    )
                }
            } else {
                continue;
            };
            if &new != old {
                differences.push(Difference {
                    target: rel.clone(),
                    entry: name.clone(),
                    kind: "world-source",
                    reason: reason.to_owned(),
                    proof: proof.to_owned(),
                    reference_sha1: sha1_hex(old),
                    sha1: sha1_hex(&new),
                });
                ch.insert(low.clone(), new.clone());
            }
            after.insert(low.clone(), (name.clone(), new));
        }
        if let Some((_, lvl)) = after.get(&level_name) {
            checks.push(json!({"target": rel, "check": world_check(lvl, &after)?}));
        } else {
            // the dist bundle has no level partition: its groups checked against the levels bundle's new partition
            let lvl = changes
                .get(&format!("levels/{lv}/level-00.fbrb"))
                .and_then(|m| m.get(&level_name))
                .cloned();
            if let Some(lvl) = lvl {
                checks.push(json!({"target": rel, "check": world_check(&lvl, &after)?, "against": "the levels bundle's level partition"}));
            }
        }
        for (low, name) in &convs {
            let (Some((_, r)), Some((_, n))) = (refs.get(low), after.get(low)) else {
                continue;
            };
            let mut row = json!({"target": rel, "entry": name, "vs_reference": compare(n, r)?});
            let stock_name = low.replace(&pre, &pc_pre);
            if let Some((_, s)) = stock.get(&stock_name)
                && let Some(m) = row.as_object_mut()
            {
                m.insert("vs_pc_client".into(), compare(n, s)?);
                m.insert("envelope_reference_vs_pc_client".into(), compare(r, s)?);
            }
            compares.push(row);
        }
        if !ch.is_empty() {
            changes.insert(rel, ch);
        }
    }
    let _ = up;
    Ok(WorldLevel {
        changes,
        differences,
        report: json!({"level": lv, "swaps": swaps, "checks": checks, "compares": compares}),
    })
}

/// Writes `rel` of `reference` with `changes` (lower entry name -> new bytes) to `out_root/<rel>` (returned), through the recipe assembler
/// (so the bundle's layout and gzip are the ones a recipe of it reproduces): every other entry is a `copy` of the
/// reference's, each changed one a `made` entry from `store`.
///
/// # Errors
/// The reference cannot be read, the assembler fails.
pub fn rewrite_bundle(
    reference: &Path,
    rel: &str,
    changes: &BTreeMap<String, Vec<u8>>,
    store: &Path,
    stage: &Path,
    out_root: &Path,
) -> Result<std::path::PathBuf, String> {
    use xenolith_recipe::text::{Digest, HashAlgo, Recipe, Source, SourceKind};
    use xenolith_recipe::{FileCheck, HashMemo, Options, Roots, assemble, made_path};
    let path = reference.join(rel);
    let (header, hashes) = frostbite_recipe::entry_hashes(&path)?;
    let mut layout = if header.zipped {
        frostbite_recipe::layout_text(&frostbite_core::fbrb::Layout::default())
    } else {
        let raw = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let start = usize::try_from(header.payload_start).unwrap_or(usize::MAX);
        frostbite_recipe::layout_text(&frostbite_core::fbrb::detect_layout(
            &header.entries,
            raw.get(start..).unwrap_or_default(),
            header.payload_start,
            header.payload_len,
        ))
    };
    if header.zipped && frostbite_recipe::detect_gzip(&path)? == frostbite_core::fbrb::Gzip::Zlib9 {
        layout.push_str(" gzip=zlib9");
    }
    let mut r = Recipe::new("ons", rel, Digest::new(HashAlgo::Sha256, &"0".repeat(64)), 0, &layout);
    r.sources.push(Source {
        id: "S1".into(),
        kind: SourceKind::Stock,
        path: rel.to_owned(),
        hash: None,
    });
    for (e, h) in header.entries.iter().zip(&hashes) {
        let low = e.name.to_ascii_lowercase();
        let (op, sha1, meta) = if e.is_deleted() {
            (Op::Deleted, String::new(), frostbite_recipe::meta_of(e))
        } else if let Some(b) = changes.get(&low) {
            let s = sha1_hex(b);
            let p = made_path(store, &s);
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|err| format!("{}: {err}", d.display()))?;
            }
            std::fs::write(&p, b).map_err(|err| format!("{}: {err}", p.display()))?;
            // the reference's columns: the writer sees an edited entry and gives it FbrbTool's size2 for its length
            (Op::Made { group: "world".into() }, s, frostbite_recipe::meta_of(e))
        } else {
            (Op::Copy { src: 0, name: None }, h.clone(), frostbite_recipe::meta_of(e))
        };
        r.entries.push(Entry {
            op,
            sha1,
            name: e.name.clone(),
            meta,
        });
    }
    let roots = Roots::new().with(SourceKind::Stock, reference);
    let mut opts = Options::new("ons", xenolith_recipe::FORMAT, FileCheck::Report, stage);
    opts.made = Some(store);
    opts.verify_sources = false;
    let out = r.out_path(out_root)?;
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let mut memo = HashMemo::default();
    let o = assemble(&r, &frostbite_recipe::Fbrb, &roots, &opts, &mut memo, out_root)?;
    // the placeholder file digest never matches: written, every entry staged and checked is the bar here
    if !(o.written && o.failures.is_empty() && o.missing_made.is_empty()) {
        return Err(format!(
            "{rel}: the world bundle did not assemble: {}",
            o.failures
                .iter()
                .take(5)
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    Ok(out)
}

/// `DIFFERENCES.toml`: one row per (target, entry), sorted.
#[must_use]
pub fn differences_toml(rows: &[Difference], set: &str, reference: &str) -> String {
    let mut s = format!(
        "# The Onslaught recipe set's explained differences from the reference module: written by `xenolith ons-recipe \
         derive --world xbox`, never by hand.\n# kind world-source: the stage-2 world (ONS-PORT-01f) from the Xbox \
         level instead of DICE's Linux server files.\nset = \"{set}\"\nreference = \"{reference}\"\nrows = {}\n",
        rows.len()
    );
    let mut v: Vec<&Difference> = rows.iter().collect();
    v.sort_by(|a, b| (&a.target, &a.entry).cmp(&(&b.target, &b.entry)));
    for d in v {
        s.push_str(&format!(
            "\n[[difference]]\ntarget = \"{}\"\nentry = \"{}\"\nkind = \"{}\"\nreason = \"{}\"\nproof = \"{}\"\nreference_sha1 = \"{}\"\nsha1 = \"{}\"\n",
            d.target, d.entry, d.kind, d.reason, d.proof, d.reference_sha1, d.sha1
        ));
    }
    s
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// A wrapper of `words` leaves, one box, a 4-byte run and `mats` hashes, then the packfile magic.
    fn wrapped(words: &[u32], mats: &[u32]) -> Vec<u8> {
        let mut b = Vec::new();
        let n = u32::try_from(words.len()).unwrap();
        b.extend(n.to_le_bytes());
        b.extend(n.to_le_bytes());
        for w in words {
            b.extend(w.to_le_bytes());
        }
        b.extend(0u16.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        for f in [0f32, 0., 0., 1., 1., 1.] {
            b.extend(f.to_le_bytes());
        }
        b.extend([0, 0, 1, 0]);
        b.extend(1u32.to_le_bytes());
        b.extend(u32::try_from(mats.len()).unwrap().to_le_bytes());
        for m in mats {
            b.extend(m.to_le_bytes());
        }
        b.extend(MAGIC);
        b
    }

    #[test]
    fn a_wrapper_reads_field_by_field() {
        let w = wrapper(&wrapped(&[7, 7, 9], &[0xAABB, 0xCCDD])).unwrap();
        assert_eq!(w.words, vec![7, 7, 9]);
        assert_eq!(w.vectors.len(), 0);
        assert_eq!(w.boxes, vec![0., 0., 0., 1., 1., 1.]);
        assert_eq!(w.run, vec![0, 0, 1, 0]);
        assert_eq!(w.materials, vec![0xAABB, 0xCCDD]);
    }

    #[test]
    fn a_wrapper_with_counts_that_differ_is_refused() {
        let mut b = wrapped(&[1], &[2]);
        b[4] = 2;
        assert!(wrapper(&b).unwrap_err().contains("differ"));
    }

    #[test]
    fn floats_close_within_the_tolerance_only() {
        assert!(close(1.0f32.to_bits(), 1.000_01f32.to_bits()));
        assert!(!close(1.0f32.to_bits(), 1.01f32.to_bits()));
        assert!(!close(f32::NAN.to_bits(), f32::NAN.to_bits()));
        assert_eq!(float_diff(&[1.0, 2.0], &[1.0, 2.5]), Some((0.5, 1)));
        assert_eq!(float_diff(&[1.0], &[1.0, 2.0]), None);
    }

    #[test]
    fn a_digest_names_a_list_not_its_values() {
        assert_eq!(digest([1, 2, 3]), digest([1, 2, 3]));
        assert_ne!(digest([1, 2, 3]), digest([3, 2, 1]));
        assert_eq!(digest([]).len(), 16);
    }

    fn part(instances: &str) -> Vec<u8> {
        let xml = format!(
            "<?xml version=\"1.0\"?>\r\n<partition guid=\"AAAAAAAA-0000-0000-0000-000000000000\" primaryInstance=\"AAAAAAAA-0000-0000-0000-000000000001\" exportMode=\"All\">\r\n{instances}</partition>\r\n"
        );
        let (f, _) = dbxedit::import(|| Ok(xml.clone()), "x.xml", None, &[]).unwrap();
        dbxedit::serialize(&f).unwrap()
    }

    const LD_L: &str = "AAAAAAAA-0000-0000-0000-000000000001";
    const LD_C: &str = "CCCCCCCC-0000-0000-0000-000000000001";
    const ROD: &str = "DDDDDDDD-0000-0000-0000-000000000001";

    fn level(ld: &str, group: &str, member: &str, slot: u32, tree: &str) -> String {
        format!(
            "\t<instance guid=\"{ld}\" type=\"GameSharedResources.LevelData\" id=\"L\">\r\n\t\t<array name=\"Objects\">\r\n\t\t\t<item ref=\"{group}\" />\r\n\t\t\t<item ref=\"{ROD}\" />\r\n\t\t</array>\r\n\t\t<field ref=\"levels/ons_mp_009/staticculltree_client/{tree}\" name=\"Cull\" />\r\n\t</instance>\r\n\
             \t<instance guid=\"{group}\" type=\"GameSharedResources.StaticModelGroupEntityData\">\r\n\t\t<array name=\"MemberDatas\">\r\n\t\t\t<item ref=\"{member}\" />\r\n\t\t</array>\r\n\t</instance>\r\n\
             \t<instance guid=\"{member}\" type=\"GameSharedResources.StaticModelGroupMemberData\">\r\n\t\t<field name=\"InstanceCount\">1</field>\r\n\t</instance>\r\n\
             \t<instance guid=\"{ROD}\" type=\"Entity.ReferenceObjectData\">\r\n\t\t<field name=\"Enumeration\">{slot}</field>\r\n\t</instance>\r\n"
        )
    }

    #[test]
    fn the_world_swap_takes_the_xbox_world_and_keeps_the_rest() {
        let g_l = "11111111-0000-0000-0000-000000000001";
        let m_l = "11111111-0000-0000-0000-000000000002";
        let g_c = "22222222-0000-0000-0000-000000000001";
        let m_c = "22222222-0000-0000-0000-000000000002";
        let t_l = "33333333-0000-0000-0000-000000000001";
        let t_c = "44444444-0000-0000-0000-000000000001";
        let l = part(&level(LD_L, g_l, m_l, 5, t_l));
        let c = part(&level(LD_C, g_c, m_c, 9, t_c));
        let (out, rep) = swap_level(&l, &c, "ons_mp_009").unwrap();
        // round ONS-COMPACT-1: the compacted partition is the swapped one with only its table changed
        let old = dbxedit::serialize(&swap_tree(&l, &c, "ons_mp_009").unwrap().0).unwrap();
        let proof = compaction_proof(&old, &out).unwrap();
        assert!(
            rep.strings_dropped > 0 && proof.unused_old == rep.strings_dropped,
            "{rep:?} {proof:?}"
        );
        assert_eq!(proof.strings.0 - proof.strings.1, rep.strings_dropped);
        assert!(proof.local_refs_resolving > 0);
        assert!(compaction_proof(&old, &l).is_err());
        let t = tree(&out, "out").unwrap();
        let v = insts(&t);
        let guids: Vec<&str> = v.iter().map(|i| i.guid.as_str()).collect();
        assert!(guids.contains(&g_c) && guids.contains(&m_c), "{guids:?}");
        assert!(!guids.contains(&g_l) && !guids.contains(&m_l), "{guids:?}");
        let ld = v.iter().find(|i| i.ty == "LevelData").unwrap();
        assert_eq!(ld.guid, LD_L, "the reference's LevelData stays");
        let objs: Vec<String> = array_refs(ld.node, "Objects")
            .iter()
            .map(|r| r.to_ascii_uppercase())
            .collect();
        assert_eq!(objs, vec![g_c.to_owned(), ROD.to_owned()]);
        let rod = v.iter().find(|i| i.guid == ROD).unwrap();
        assert_eq!(field(rod.node, "Enumeration"), Some("9"));
        assert!(
            all_refs(&t)
                .iter()
                .any(|r| r.ends_with(&t_c.to_ascii_lowercase()) || r.ends_with(t_c))
        );
        assert_eq!(rep.entities_replaced.get("StaticModelGroupEntityData"), Some(&1));
        assert_eq!(rep.cull_slots_set, 1);
        assert_eq!(rep.cull_tree_refs, 1);
        assert_eq!(rep.instances_dropped.values().sum::<usize>(), 2);
    }

    #[test]
    fn a_conv_body_round_trips_and_refuses_unknown_lines() {
        let b = ConvBody {
            stage: STAGE.into(),
            from: "X1".into(),
            classes: Some("S3".into()),
        };
        assert_eq!(b.lines(), vec!["stage havok.550", "from X1", "classes S3"]);
        assert_eq!(ConvBody::parse(&b.lines()).unwrap(), b);
        assert!(ConvBody::parse(&["stage havok.550".to_owned()]).is_err());
        assert!(ConvBody::parse(&["from X1".to_owned(), "level 3".to_owned()]).is_err());
        // round ONS-FIX-2 (N1): a key given twice is refused, not the last one taken
        let mut twice = b.lines();
        twice.push("stage markv.havok".into());
        assert!(ConvBody::parse(&twice).unwrap_err().contains("twice"));
    }

    #[test]
    fn differences_toml_lists_rows_sorted() {
        let row = |t: &str, e: &str| Difference {
            target: t.into(),
            entry: e.into(),
            kind: "world-source",
            reason: "r".into(),
            proof: "p".into(),
            reference_sha1: "a".into(),
            sha1: "b".into(),
        };
        let s = differences_toml(&[row("levels/b", "x"), row("levels/a", "y")], "onslaught-r2", "ref");
        assert!(s.contains("rows = 2"));
        assert!(s.find("levels/a").unwrap() < s.find("levels/b").unwrap());
        assert!(s.contains("kind = \"world-source\""));
    }

    /// Round ONS-COMPACT-1's offline proof on the real levels: `ONS_COMPACT_CASES` names a file of lines
    /// `<level>|<reference level-00 bundle>|<ported Xbox level-00 bundle>`; each level's partition is swapped without
    /// and with the compaction, and the two are compared ([`compaction_proof`]). Prints one JSON line per level.
    #[test]
    #[ignore = "needs the reference and the ported Xbox bundles (EA data, not in the repo)"]
    #[allow(clippy::print_stdout, reason = "the proof's report, read with --nocapture")]
    fn compaction_proof_on_the_levels() {
        let cases = std::fs::read_to_string(std::env::var("ONS_COMPACT_CASES").unwrap()).unwrap();
        let sha1 = |b: &[u8]| sha1_smol::Sha1::from(b).digest().to_string();
        for line in cases.lines().filter(|l| !l.trim().is_empty()) {
            let f: Vec<&str> = line.trim().split('|').collect();
            let (lv, rb, pb) = (f[0], f[1], f[2]);
            let name = format!("levels/{lv}.dbx");
            let get = |b: &str| {
                read_entries(Path::new(b), &|n| n == name)
                    .unwrap()
                    .into_values()
                    .next()
                    .unwrap()
                    .1
            };
            let (l, c) = (get(rb), get(pb));
            let old = dbxedit::serialize(&swap_tree(&l, &c, lv).unwrap().0).unwrap();
            let (new, rep) = swap_level(&l, &c, lv).unwrap();
            let proof = compaction_proof(&old, &new).unwrap();
            assert_eq!(proof.unused_old, rep.strings_dropped);
            println!(
                "{}",
                json!({"level": lv, "old_sha1": sha1(&old), "old_len": old.len(), "new_sha1": sha1(&new),
                       "new_len": new.len(), "strings_dropped": rep.strings_dropped, "proof": proof})
            );
        }
    }
}
