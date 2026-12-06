//! Level variants of common partitions, named the way DICE names them (`BC1-FIX-06B`).
//!
//! A level bundle entry with the name of a common bundle entry replaces it while the level is loaded, and every
//! reference is a partition name plus an instance GUID, so a converted BFBC1 partition kept under a PC common name
//! hides DICE's partition from every common partition that imports it. DICE's own levels never do that: a level
//! carries common names only as deleted entries, and a level's own version of a common asset is a new partition next to
//! the common one, named `<common name>_<level>` (`sp_005`: `Objects/Vehicles/Land/Humvee/Humvee_sp05`; `sp_007`:
//! `Objects/Vehicles/Air/Mi24/Mi24_sp07`; `sp_009`: `Objects/Soldiers/SP_RU/SP_RU_Assault_sp09`; `sp_02`:
//! `Sound/Vehicles/Land/Truck/Truck_Full_sp02`). The variant has a partition GUID and instance GUIDs of its own, its
//! asset's `Name` is the new partition name, and the level's references point at it.
//!
//! [`rename_shadowing_partitions`] does the same to a deduplicated BFBC1 level for each kept `.dbx` under a common name
//! that is the level's own asset: one the loaded partitions use an instance of that only the common copy has (see
//! `own_assets`; the 645-657 dangling imports per SP level behind the load crash at 0x5AC4DD / 0x58FA09). It becomes
//! `<name>_<tag>` (the tag from [`variant_tag`]), with
//! - a new partition GUID and new instance GUIDs (name-based, UUID version 5, so a re-port gives the same GUIDs);
//! - every reference to it in the level's partitions rewritten (`<name>/<guid>` to `<name>_<tag>/<new guid>`, and
//!   the partition's own GUID references); a reference to an instance only the common copy has keeps pointing at the
//!   common partition, which now loads unshadowed;
//! - every mesh set resource's shader-set reference to it rewritten, and its LOD settings name;
//! - every value spelling the old partition name (its asset's `Name`, a weapon's `WeaponAssetName`, a static model
//!   group member's `Name`) and the instance's `id` renamed too;
//! - the resources its asset is bound to by name renamed with it (`Truck_Mesh.res`, `Truck_Mesh_lod0_data.res` to
//!   `Truck_Mesh_sp06.res`, `Truck_Mesh_sp06_lod0_data.res`): a resource belongs to the longest partition name it is
//!   or starts with followed by `_`. A bound resource only the common bundle has is copied under the new name, so the
//!   variant and the common asset never share a `Name` (two assets of one name leave one of them without its
//!   resource).
//!
//! A level copy that keeps every instance the loaded partitions use is the common asset itself in BFBC1's form (the
//! port keeps its partition and instance GUIDs) and keeps the common name, replacing the common copy for the level as a
//! patch does; renaming those too made DICE's versions load next to the level's BFBC1 parts (see `own_assets`).
//! The level's other values are left as they are; [`shadow_check`] counts what still shadows and what dangles.
#![deny(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::dbxedit::{self, EditDbx, NodeId};
use crate::fbrb::{Bundle, BundleEntry};
use crate::meshdata;

/// The namespace of the variants' name-based GUIDs (UUID version 5).
const VARIANT_NAMESPACE: [u8; 16] = [
    0x6b, 0x1f, 0x0c, 0x3a, 0x92, 0x4e, 0x5d, 0x21, 0x8a, 0x57, 0x1e, 0xb0, 0x06, 0xbc, 0x1f, 0x06,
];

/// The suffix DICE gives a level's variant of a common partition: `sp` or `mp` and the level's number on two digits
/// (`sp_005` -> `sp05`, `sp_04` -> `sp04`; BFBC1's `sp_06_hot_zone` -> `sp06`).
///
/// BFBC1's Gold Rush maps have no number (`mp_harbour_day1`), and DICE has no MP level to copy one from, so
/// (`BC1-FIX-08`) such a level is tagged by its map and day the same way: the prefix, the map's name and `d` with
/// the day's number (`mp_harbour_day1` -> `mpharbourd1`, `mp_monastery_day2` -> `mpmonasteryd2`). The tag stays one
/// lower-case word, so `<name>_<tag>` reads as DICE's variants do and the two days of a map never share one. `None`
/// when the name fits neither form.
#[must_use]
pub fn variant_tag(level: &str) -> Option<String> {
    let lower = level.to_ascii_lowercase();
    let mut parts = lower.split('_');
    let prefix = parts
        .next()
        .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase()))?;
    let second = parts.next().filter(|n| !n.is_empty())?;
    if second.bytes().all(|b| b.is_ascii_digit()) {
        let n: u32 = second.parse().ok()?;
        return Some(format!("{prefix}{n:02}"));
    }
    // BFBC1 MP: `<prefix>_<map>_day<n>`
    let day = parts.next()?.strip_prefix("day")?;
    if parts.next().is_some()
        || !second.bytes().all(|b| b.is_ascii_lowercase())
        || day.is_empty()
        || !day.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(format!("{prefix}{second}d{day}"))
}

/// What [`rename_shadowing_partitions`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VariantReport {
    /// The suffix the renamed partitions got.
    pub tag: String,
    /// `(old name, new name)` of each renamed `.dbx`, in bundle order.
    pub renamed: Vec<(String, String)>,
    /// References rewritten in the level's partitions (other partitions' and each renamed partition's own).
    pub refs_rewritten: usize,
    /// References to an instance only the common copy has, left on the common partition.
    pub refs_left_on_common: usize,
    /// Values spelling a renamed partition's name (`Name`, `WeaponAssetName` ...) renamed with it.
    pub names_renamed: usize,
    /// Level resources renamed with the partition their asset is bound to.
    pub resources_renamed: usize,
    /// Common resources bound to a renamed partition that the level lacked, copied under the new name.
    pub resources_copied: usize,
    /// Mesh set resources whose shader-set references (or LOD settings name) were rewritten.
    pub mesh_sets_rewritten: usize,
}

/// A renamed partition: its new path (the old one, as the bundle spells it, plus the suffix) and its GUIDs.
struct Variant {
    /// The `_<tag>` suffix.
    suffix: String,
    /// Old instance GUID (upper case) -> new GUID (upper case).
    guids: BTreeMap<String, String>,
    /// The partition GUID: old (upper case), new.
    partition_guid: Option<(String, String)>,
}

fn lower_path(name: &str) -> String {
    name.replace('\\', "/").to_ascii_lowercase()
}

fn has_ext(lower: &str, ext: &str) -> bool {
    std::path::Path::new(lower)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn live(e: &BundleEntry) -> bool {
    !e.data.is_empty() && e.flags != 0
}

/// A name-based GUID (UUID version 5 over [`VARIANT_NAMESPACE`]), upper case.
fn name_guid(name: &str) -> String {
    let mut h = sha1_smol::Sha1::new();
    h.update(&VARIANT_NAMESPACE);
    h.update(name.as_bytes());
    let d = h.digest().bytes();
    let mut b = [0u8; 16];
    b.copy_from_slice(d.get(..16).unwrap_or(&[0u8; 16]));
    if let Some(v) = b.get_mut(6) {
        *v = (*v & 0x0F) | 0x50;
    }
    if let Some(v) = b.get_mut(8) {
        *v = (*v & 0x3F) | 0x80;
    }
    let hex: String = b.iter().fold(String::with_capacity(32), |mut h, x| {
        let _ = write!(h, "{x:02X}");
        h
    });
    format!(
        "{}-{}-{}-{}-{}",
        hex.get(0..8).unwrap_or_default(),
        hex.get(8..12).unwrap_or_default(),
        hex.get(12..16).unwrap_or_default(),
        hex.get(16..20).unwrap_or_default(),
        hex.get(20..32).unwrap_or_default()
    )
}

/// `new` in the letter case `like` is written in (DICE writes references lower case, instance GUIDs upper case).
fn case_like(like: &str, new: &str) -> String {
    if like.bytes().any(|b| b.is_ascii_lowercase()) {
        new.to_ascii_lowercase()
    } else {
        new.to_ascii_uppercase()
    }
}

fn utf8(b: &[u8]) -> &str {
    std::str::from_utf8(b).unwrap_or_default()
}

/// The instance GUIDs (upper case) and the partition GUID of a partition.
fn partition_guids(d: &EditDbx) -> (Vec<String>, Option<String>) {
    let guids = d
        .instances()
        .into_iter()
        .filter_map(|i| d.attr(i, b"guid").map(|g| utf8(g).to_ascii_uppercase()))
        .collect();
    let pg = d
        .partition()
        .and_then(|p| d.attr(p, b"guid"))
        .map(|g| utf8(g).to_ascii_uppercase());
    (guids, pg)
}

/// Where a reference points after the rename: `None` when it does not change.
fn map_ref(r: &str, own: Option<&Variant>, variants: &BTreeMap<String, Variant>, left: &mut usize) -> Option<String> {
    if r.is_empty() || r.eq_ignore_ascii_case("null") {
        return None;
    }
    if let Some((p, g)) = r.rsplit_once('/') {
        let v = variants.get(&lower_path(p))?;
        if let Some(new) = v.guids.get(&g.to_ascii_uppercase()) {
            return Some(format!("{p}{}/{}", v.suffix, case_like(g, new)));
        }
        // an instance the level's copy lacks: the common partition (no longer shadowed) has it, or nothing does
        *left += 1;
        return None;
    }
    let own = own?;
    own.guids.get(&r.to_ascii_uppercase()).map(|new| case_like(r, new))
}

/// Renames each `.dbx` of `level` that is the level's own asset under the name of a live `common` entry to DICE's
/// level-variant name (`<name>_<tag>`), with its own GUIDs, and points the level's references at it (module docs).
///
/// # Errors
/// A partition or mesh set that cannot be read or written back, or a new name the level or the common bundle already
/// uses.
#[allow(clippy::too_many_lines)]
pub fn rename_shadowing_partitions(level: &mut Bundle, common: &Bundle, tag: &str) -> Result<VariantReport, String> {
    let suffix = format!("_{tag}");
    let mut report = VariantReport {
        tag: tag.to_owned(),
        ..VariantReport::default()
    };
    let common_live: BTreeSet<String> = common
        .entries
        .iter()
        .filter(|e| live(e))
        .map(|e| lower_path(&e.name))
        .collect();
    let all_names: BTreeSet<String> = common
        .entries
        .iter()
        .chain(level.entries.iter())
        .map(|e| lower_path(&e.name))
        .collect();
    // every partition name of either bundle: a resource belongs to the longest one it is or extends with `_`
    let dbx_stems: BTreeSet<String> = common
        .entries
        .iter()
        .chain(level.entries.iter())
        .filter_map(|e| lower_path(&e.name).strip_suffix(".dbx").map(str::to_owned))
        .collect();

    // 1. the partitions to rename (the level's own assets under a common name) and their GUIDs
    let own = own_assets(level, common)?;
    let mut variants: BTreeMap<String, Variant> = BTreeMap::new();
    let mut targets: Vec<usize> = Vec::new();
    for (i, e) in level.entries.iter().enumerate() {
        let lower = lower_path(&e.name);
        if e.data.is_empty() || !has_ext(&lower, "dbx") || !common_live.contains(&lower) {
            continue;
        }
        let stem = lower.strip_suffix(".dbx").unwrap_or(&lower);
        if !own.contains(stem) {
            continue;
        }
        let new_lower = format!("{stem}{suffix}");
        if all_names.contains(&format!("{new_lower}.dbx")) {
            return Err(format!("{}: the variant name {new_lower}.dbx is taken", e.name));
        }
        let d = dbxedit::read(&e.data).map_err(|f| format!("{}: {f}", e.name))?;
        let (guids, pg) = partition_guids(&d);
        let guids = guids
            .into_iter()
            .map(|g| {
                let new = name_guid(&format!("{new_lower}/{g}"));
                (g, new)
            })
            .collect();
        variants.insert(
            stem.to_owned(),
            Variant {
                suffix: suffix.clone(),
                guids,
                partition_guid: pg.map(|g| (g, name_guid(&new_lower))),
            },
        );
        targets.push(i);
    }
    if variants.is_empty() {
        return Ok(report);
    }

    // 2. every partition's references; each renamed partition's own GUIDs, Names and ids
    for e in &mut level.entries {
        let lower = lower_path(&e.name);
        if e.data.is_empty() || !has_ext(&lower, "dbx") {
            continue;
        }
        let stem = lower.strip_suffix(".dbx").unwrap_or(&lower).to_owned();
        let own = variants.get(&stem);
        let mut d = dbxedit::read(&e.data).map_err(|f| format!("{}: {f}", e.name))?;
        let Some(root) = d.partition() else {
            continue;
        };
        let mut changed = false;
        let mut edits: Vec<(NodeId, &'static [u8], String)> = Vec::new();
        for n in d.walk(root) {
            if let Some(r) = d.attr(n, b"ref")
                && let Some(new) = map_ref(utf8(r), own, &variants, &mut report.refs_left_on_common)
            {
                edits.push((n, b"ref", new));
                report.refs_rewritten += 1;
            }
            // a value spelling a renamed partition's path names its asset (`Name`, `WeaponAssetName`, a static model
            // group member's `Name`): it follows (the asset's resources follow too, step 4)
            let Some(text) = d.text(n).map(|t| utf8(t).to_owned()) else {
                continue;
            };
            let Some(v) = variants.get(&lower_path(&text)) else {
                continue;
            };
            d.set_text(n, format!("{text}{}", v.suffix).as_bytes())
                .map_err(|x| format!("{}: {x}", e.name))?;
            report.names_renamed += 1;
            changed = true;
        }
        if let Some(v) = own {
            if let Some((old, new)) = &v.partition_guid
                && let Some(g) = d.attr(root, b"guid")
                && utf8(g).eq_ignore_ascii_case(old)
            {
                edits.push((root, b"guid", case_like(utf8(g), new)));
            }
            if let Some(p) = d.attr(root, b"primaryInstance")
                && let Some(new) = v.guids.get(&utf8(p).to_ascii_uppercase())
            {
                edits.push((root, b"primaryInstance", case_like(utf8(p), new)));
            }
            let basename = stem.rsplit('/').next().unwrap_or(&stem).to_owned();
            for inst in d.instances() {
                if let Some(g) = d.attr(inst, b"guid")
                    && let Some(new) = v.guids.get(&utf8(g).to_ascii_uppercase())
                {
                    edits.push((inst, b"guid", case_like(utf8(g), new)));
                }
                // the instance's id follows its renamed Name (DICE: `id="Humvee_sp05"`)
                let renamed_name = d.walk(inst).into_iter().any(|n| {
                    d.attr(n, b"name") == Some(b"Name".as_slice())
                        && d.text(n)
                            .is_some_and(|t| lower_path(utf8(t)) == format!("{stem}{suffix}"))
                });
                if renamed_name
                    && let Some(id) = d.attr(inst, b"id")
                    && utf8(id).eq_ignore_ascii_case(&basename)
                {
                    edits.push((inst, b"id", format!("{}{suffix}", utf8(id))));
                }
            }
        }
        for (n, attr, value) in edits {
            d.set_attr(n, attr, value.as_bytes())
                .map_err(|x| format!("{}: {x}", e.name))?;
            changed = true;
        }
        if changed {
            e.data = dbxedit::serialize(&d).map_err(|f| format!("{}: {f}", e.name))?;
        }
    }

    // 3. the mesh sets' shader-set references and LOD settings names
    for e in &mut level.entries {
        let Some(kind) = meshdata::Kind::of(&e.type_name) else {
            continue;
        };
        if e.data.is_empty() {
            continue;
        }
        let Ok(mut set) = meshdata::parse_set(&e.data, kind, false, None) else {
            if mentions_variant(&e.data, &variants) {
                return Err(format!(
                    "{}: a mesh set naming a renamed partition that cannot be read",
                    e.name
                ));
            }
            continue;
        };
        if meshdata::write_set(&set, kind).ok().as_deref() != Some(e.data.as_slice()) {
            if mentions_variant(&e.data, &variants) {
                return Err(format!("{}: a mesh set that does not write back as read", e.name));
            }
            continue;
        }
        let mut changed = false;
        let mut ignored = 0usize;
        for lod in &mut set.lods {
            for (name, _) in &mut lod.sets {
                if let Some(new) = map_ref(utf8(name), None, &variants, &mut ignored) {
                    *name = new.into_bytes();
                    changed = true;
                }
            }
        }
        let ls = utf8(&set.lod_settings).to_owned();
        if let Some(v) = variants.get(&lower_path(&ls)) {
            set.lod_settings = format!("{ls}{}", v.suffix).into_bytes();
            changed = true;
        }
        if changed {
            e.data = meshdata::write_set(&set, kind).map_err(|_| format!("{}: mesh set write", e.name))?;
            report.mesh_sets_rewritten += 1;
        }
    }

    // 4. the entries' names: the partitions, then the resources bound to them
    for i in targets {
        if let Some(e) = level.entries.get_mut(i) {
            let old = e.name.clone();
            let (stem, ext) = old.rsplit_once('.').unwrap_or((old.as_str(), "dbx"));
            e.name = format!("{stem}{suffix}.{ext}");
            report.renamed.push((old, e.name.clone()));
        }
    }
    let mut level_names: BTreeSet<String> = BTreeSet::new();
    for e in &mut level.entries {
        if e.type_name == "<non-resource>" || e.data.is_empty() {
            level_names.insert(lower_path(&e.name));
            continue;
        }
        if let Some(new) = bound_name(&e.name, &dbx_stems, &variants) {
            e.name = new;
            report.resources_renamed += 1;
        }
        level_names.insert(lower_path(&e.name));
    }
    for e in common
        .entries
        .iter()
        .filter(|e| live(e) && e.type_name != "<non-resource>")
    {
        if let Some(new) = bound_name(&e.name, &dbx_stems, &variants)
            && level_names.insert(lower_path(&new))
        {
            level
                .entries
                .push(BundleEntry::new(new, e.type_name.clone(), e.data.clone()).with_flags(e.flags));
            report.resources_copied += 1;
        }
    }
    Ok(report)
}

/// A resource's name under its owner's variant name, when its owner (the longest partition name it is, or extends with
/// `_`) is renamed: `Objects/X/Truck_Mesh_lod0_data.res` -> `Objects/X/Truck_Mesh_sp06_lod0_data.res`.
fn bound_name(name: &str, dbx_stems: &BTreeSet<String>, variants: &BTreeMap<String, Variant>) -> Option<String> {
    let lower = lower_path(name);
    let base = lower.strip_suffix(".res").unwrap_or(&lower);
    let owner = if dbx_stems.contains(base) {
        Some(base)
    } else {
        base.match_indices('_')
            .rev()
            .filter_map(|(i, _)| base.get(..i))
            .find(|p| dbx_stems.contains(*p))
    }?;
    let v = variants.get(owner)?;
    let cut = owner.len();
    let (head, tail) = (name.get(..cut)?, name.get(cut..)?);
    Some(format!("{head}{}{tail}", v.suffix))
}

/// Whether `data` holds `<renamed partition>/` anywhere (any case): a resource that would need the rename.
fn mentions_variant(data: &[u8], variants: &BTreeMap<String, Variant>) -> bool {
    let lower = data.to_ascii_lowercase();
    variants.keys().any(|k| {
        let needle = format!("{k}/");
        memchr::memmem::find(&lower, needle.as_bytes()).is_some()
    })
}

/// What a level stacked on its common bundle shadows and leaves dangling (`BC1-FIX-06`'s counter, in Rust).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShadowCheck {
    /// Level `.dbx` entries whose name a live common `.dbx` also has (each hides the common partition).
    pub shadowing: Vec<String>,
    /// Level resources whose name a live common resource also has.
    pub shadowing_resources: usize,
    /// References (from the common partitions the level does not replace, and from the level's partitions and mesh
    /// sets) to an instance of a shadowed partition that only the common copy has: null at run time.
    pub broken: Vec<BrokenRef>,
    /// The level's references whose partition neither bundle has, or whose instance the partition that loads lacks.
    pub unresolved_level_refs: usize,
}

/// One dangling reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokenRef {
    /// `common` or `level`.
    pub from_bundle: &'static str,
    /// The partition (or mesh set) holding the reference.
    pub from: String,
    /// The reference as written.
    pub reference: String,
}

/// Each live `.dbx` of a bundle: lower-case stem -> (instance GUIDs upper case, references as written).
type PartitionIndex = BTreeMap<String, (BTreeSet<String>, Vec<String>)>;

fn index_partitions(b: &Bundle) -> Result<PartitionIndex, String> {
    let mut out = BTreeMap::new();
    for e in b.entries.iter().filter(|e| live(e)) {
        let lower = lower_path(&e.name);
        let Some(stem) = lower.strip_suffix(".dbx") else {
            continue;
        };
        let d = dbxedit::read(&e.data).map_err(|f| format!("{}: {f}", e.name))?;
        let (guids, _) = partition_guids(&d);
        let refs = d.partition().map_or_else(Vec::new, |root| {
            d.walk(root)
                .into_iter()
                .filter_map(|n| d.attr(n, b"ref").map(|r| utf8(r).to_owned()))
                .filter(|r| !r.is_empty() && !r.eq_ignore_ascii_case("null"))
                .collect()
        });
        out.insert(stem.to_owned(), (guids.into_iter().collect(), refs));
    }
    Ok(out)
}

/// `(partition, instance GUID upper case)` of a reference written in partition `owner` (a bare GUID is local).
fn split_ref(owner: &str, r: &str) -> (String, String) {
    match r.rsplit_once('/') {
        Some((p, g)) => (lower_path(p), g.to_ascii_uppercase()),
        None => (owner.to_owned(), r.to_ascii_uppercase()),
    }
}

/// The shader-set references of a bundle's mesh sets, as `(mesh set name, reference)`.
fn mesh_set_refs(b: &Bundle) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for e in b.entries.iter().filter(|e| live(e)) {
        let Some(kind) = meshdata::Kind::of(&e.type_name) else {
            continue;
        };
        if let Ok(set) = meshdata::parse_set(&e.data, kind, false, None) {
            for lod in &set.lods {
                for (n, _) in &lod.sets {
                    out.push((lower_path(&e.name), utf8(n).to_owned()));
                }
            }
        }
    }
    out
}

/// The level partitions under a common name that are the level's own asset, not the common asset in the level's form:
/// a partition that loads (a common one the level does not replace, or one of the level's) references an instance of
/// the common copy that the level's copy lacks. Its parts come with it: the shadowing partitions named after it
/// (`Truck` -> `Truck_Mesh`, `Truck_Havok`, `Truck_DriverAnimTree`, `Truck_Wreck`, as resources are bound by name), so
/// the common asset that now loads again gets DICE's parts, not the level's BFBC1 ones, and the variant keeps the
/// level's. Renaming lets common copies load whose own references may find more of them, so this runs until nothing
/// changes.
///
/// A level copy that keeps every instance the loaded partitions use is the common asset in BFBC1's form (the port
/// keeps the asset's partition and instance GUIDs; `BC1-FIX-06B`, `sp_06`: 1842 of the 1985 copies carry exactly the
/// common copy's GUIDs). It stays under the common name and replaces the common copy for the level, as before: renaming
/// it would give the common partitions that use it DICE's version of the asset, next to the level's BFBC1 parts
/// (renaming all 1985 crashed every SP level in the anim-tree setup at 0xF67A7B).
fn own_assets(level: &Bundle, common: &Bundle) -> Result<BTreeSet<String>, String> {
    let lvl = index_partitions(level)?;
    let com = index_partitions(common)?;
    let mut level_refs: Vec<(String, String)> = lvl
        .iter()
        .flat_map(|(n, (_, refs))| refs.iter().map(move |r| (n.clone(), r.clone())))
        .collect();
    level_refs.extend(mesh_set_refs(level));
    let mut own: BTreeSet<String> = BTreeSet::new();
    loop {
        let mut found: BTreeSet<String> = BTreeSet::new();
        let common_refs = com
            .iter()
            .filter(|(n, _)| !lvl.contains_key(*n) || own.contains(*n))
            .flat_map(|(n, (_, refs))| refs.iter().map(move |r| (n, r)));
        let level_refs = level_refs.iter().map(|(n, r)| (n, r));
        for (owner, r) in common_refs.chain(level_refs) {
            let (p, g) = split_ref(owner, r);
            if own.contains(&p) || found.contains(&p) {
                continue;
            }
            if let (Some((lg, _)), Some((cg, _))) = (lvl.get(&p), com.get(&p))
                && !lg.contains(&g)
                && cg.contains(&g)
            {
                found.insert(p);
            }
        }
        if found.is_empty() {
            return Ok(own);
        }
        let mut parts: Vec<String> = Vec::new();
        for p in &found {
            let family = format!("{p}_");
            parts.extend(
                lvl.keys()
                    .filter(|n| n.starts_with(&family) && com.contains_key(*n))
                    .cloned(),
            );
        }
        own.extend(found);
        own.extend(parts);
    }
}

/// Counts what `level` shadows in `common` and the references that then resolve to nothing (see [`ShadowCheck`]).
///
/// # Errors
/// A partition that cannot be read.
pub fn shadow_check(level: &Bundle, common: &Bundle) -> Result<ShadowCheck, String> {
    let lvl = index_partitions(level)?;
    let com = index_partitions(common)?;
    let mut out = ShadowCheck::default();
    let common_res: BTreeSet<String> = common
        .entries
        .iter()
        .filter(|e| live(e) && e.type_name != "<non-resource>")
        .map(|e| lower_path(&e.name))
        .collect();
    out.shadowing_resources = level
        .entries
        .iter()
        .filter(|e| live(e) && e.type_name != "<non-resource>" && common_res.contains(&lower_path(&e.name)))
        .count();
    for name in lvl.keys() {
        if com.contains_key(name) {
            out.shadowing.push(format!("{name}.dbx"));
        }
    }
    // (target partition, guid) -> broken?  A shadowed partition's instance missing from the level copy.
    let is_broken = |p: &str, g: &str| -> bool {
        match (lvl.get(p), com.get(p)) {
            (Some((lg, _)), Some((cg, _))) => !lg.contains(g) && cg.contains(g),
            _ => false,
        }
    };
    for (name, (_, refs)) in &com {
        if lvl.contains_key(name) {
            continue;
        }
        for r in refs {
            let (p, g) = split_ref(name, r);
            if is_broken(&p, &g) {
                out.broken.push(BrokenRef {
                    from_bundle: "common",
                    from: name.clone(),
                    reference: r.clone(),
                });
            }
        }
    }
    let mut level_refs: Vec<(String, String)> = Vec::new();
    for (name, (_, refs)) in &lvl {
        level_refs.extend(refs.iter().map(|r| (name.clone(), r.clone())));
    }
    level_refs.extend(mesh_set_refs(level));
    for (name, r) in level_refs {
        let (p, g) = split_ref(&name, &r);
        if is_broken(&p, &g) {
            out.broken.push(BrokenRef {
                from_bundle: "level",
                from: name.clone(),
                reference: r.clone(),
            });
            continue;
        }
        let resolves = lvl
            .get(&p)
            .or_else(|| com.get(&p))
            .is_some_and(|(gs, _)| gs.contains(&g));
        if !resolves {
            out.unresolved_level_refs += 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::dbx;

    /// A partition of `(guid, type, Name, refs)` instances, as binary DBX.
    fn partition_dbx(pguid: &str, instances: &[(&str, &str, Option<&str>, &[&str])]) -> Vec<u8> {
        let mut f = dbx::DbxFile::default();
        let mut kids = Vec::new();
        for &(guid, ty, name, refs) in instances {
            let mut fields = Vec::new();
            if let Some(n) = name {
                fields.push(dbx::Element::text(&mut f, "field", &[("name", "Name")], n));
            }
            let items: Vec<dbx::Element> = refs
                .iter()
                .map(|r| dbx::Element::text(&mut f, "item", &[("ref", r)], ""))
                .collect();
            fields.push(dbx::Element::container(
                &mut f,
                "array",
                &[("name", "Components")],
                items,
            ));
            kids.push(dbx::Element::container(
                &mut f,
                "instance",
                &[("guid", guid), ("type", ty)],
                fields,
            ));
        }
        let primary = instances.first().map_or("", |i| i.0);
        let part = dbx::Element::container(
            &mut f,
            "partition",
            &[("guid", pguid), ("primaryInstance", primary)],
            kids,
        );
        f.roots.push(part);
        dbx::write(&f).expect("write dbx")
    }

    fn refs_of(data: &[u8]) -> Vec<String> {
        let d = dbxedit::read(data).expect("read");
        let root = d.partition().expect("partition");
        d.walk(root)
            .into_iter()
            .filter_map(|n| d.attr(n, b"ref").map(|r| utf8(r).to_owned()))
            .collect()
    }

    const P_TRUCK: &str = "D212766E-1C71-4032-85EC-9F2F53587916";
    const VEH: &str = "AAAAAAAA-0000-0000-0000-000000000001";
    const PART_A: &str = "AAAAAAAA-0000-0000-0000-000000000002";
    const PART_B: &str = "AAAAAAAA-0000-0000-0000-000000000003";
    const P_WALK: &str = "BBBBBBBB-0000-0000-0000-000000000001";
    const WALK: &str = "BBBBBBBB-0000-0000-0000-000000000002";
    const P_HAVOK: &str = "BBBBBBBB-0000-0000-0000-000000000003";
    const HAVOK: &str = "BBBBBBBB-0000-0000-0000-000000000004";

    #[test]
    fn variant_tags_follow_dice() {
        assert_eq!(variant_tag("sp_005").as_deref(), Some("sp05"));
        assert_eq!(variant_tag("sp_04").as_deref(), Some("sp04"));
        assert_eq!(variant_tag("sp_06_hot_zone").as_deref(), Some("sp06"));
        assert_eq!(variant_tag("SP_01_Greenacres").as_deref(), Some("sp01"));
        assert_eq!(variant_tag("mp_harbour_day1").as_deref(), Some("mpharbourd1"));
        assert_eq!(variant_tag("MP_Monastery_Day2").as_deref(), Some("mpmonasteryd2"));
        assert_eq!(variant_tag("mp_harbour"), None);
        assert_eq!(variant_tag("mp_harbour_dawn1"), None);
        assert_eq!(variant_tag("mp_harbour_day1_x"), None);
        assert_eq!(variant_tag("mp_common"), None);
        assert_eq!(variant_tag(""), None);
    }

    #[test]
    fn name_guids_are_v5_and_stable() {
        let a = name_guid("objects/vehicles/land/truck/truck_sp06");
        assert_eq!(a, name_guid("objects/vehicles/land/truck/truck_sp06"));
        assert_ne!(a, name_guid("objects/vehicles/land/truck/truck_sp07"));
        assert_eq!(a.len(), 36);
        assert_eq!(a.as_bytes()[14], b'5');
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn bc1_fix_06b_shadowing_partition_becomes_a_dice_style_variant() {
        // DICE's truck (common): vehicle -> part A, part B; a common tarpaulin imports part B
        let common_truck = partition_dbx(
            P_TRUCK,
            &[
                (VEH, "GameSharedResources.VehicleEntityData", None, &[PART_A, PART_B]),
                (PART_A, "GameSharedResources.PartComponentData", None, &[]),
                (PART_B, "GameSharedResources.PartComponentData", None, &[]),
            ],
        );
        // a common tarpaulin imports part B, DICE's wreck shader set of the truck's mesh, and an animation
        let tarp_ref = format!("objects/vehicles/land/truck/truck/{}", PART_B.to_ascii_lowercase());
        let wreck_set = "FFFFFFFF-0000-0000-0000-000000000003";
        let wreck_ref = format!(
            "objects/vehicles/land/truck/truck_mesh/{}",
            wreck_set.to_ascii_lowercase()
        );
        let walk_ref = format!("characters/animations/walk/{WALK}");
        let common_tarp = partition_dbx(
            "CCCCCCCC-0000-0000-0000-000000000001",
            &[(
                "CCCCCCCC-0000-0000-0000-000000000002",
                "GameSharedResources.VehicleEntityData",
                None,
                &[tarp_ref.as_str(), wreck_ref.as_str(), walk_ref.as_str()],
            )],
        );
        // an animation the level carries in BFBC1's form: the common asset's partition and instance GUIDs
        let walk = |name: Option<&str>| partition_dbx(P_WALK, &[(WALK, "Anim.AnimationAsset", name, &[])]);
        // the truck's physics, also in BFBC1's form: a part of the truck by name, so it follows the truck
        let havok = || partition_dbx(P_HAVOK, &[(HAVOK, "Physics.HavokAsset", None, &[])]);
        // BFBC1's truck (level): the vehicle asset and part A only, same GUIDs, its Name the partition's
        let level_truck = partition_dbx(
            P_TRUCK,
            &[
                (
                    VEH,
                    "GameSharedResources.VehicleAsset",
                    Some("Objects/Vehicles/Land/Truck/Truck"),
                    &[PART_A],
                ),
                (PART_A, "GameSharedResources.PartComponentData", None, &[]),
            ],
        );
        // a level partition placing the truck, and one asking for DICE's part B
        let place = format!("Objects/Vehicles/Land/Truck/Truck/{VEH}");
        let dice_b = format!("objects/vehicles/land/truck/truck/{}", PART_B.to_ascii_lowercase());
        let level_place = partition_dbx(
            "EEEEEEEE-0000-0000-0000-000000000001",
            &[(
                "EEEEEEEE-0000-0000-0000-000000000002",
                "Entity.ReferenceObjectData",
                Some("objects/vehicles/land/truck/truck"),
                &[place.as_str(), dice_b.as_str()],
            )],
        );
        // a mesh asset whose resource keeps its name
        let mesh_part = "FFFFFFFF-0000-0000-0000-000000000001";
        let mesh_set = "FFFFFFFF-0000-0000-0000-000000000002";
        let level_mesh = partition_dbx(
            mesh_part,
            &[(
                mesh_set,
                "Render.MeshShaderSetAsset",
                Some("Objects/Vehicles/Land/Truck/Truck_Mesh"),
                &[],
            )],
        );
        let set = meshdata::MeshSet {
            a: 42,
            z: 0,
            lod_settings: b"Objects/Vehicles/Common/LODSettings/LODSettings_Tanks".to_vec(),
            lods: vec![meshdata::Lod {
                x: 0,
                shaders: 1,
                sets: vec![(
                    format!("Objects/Vehicles/Land/Truck/Truck_Mesh/{mesh_set}").into_bytes(),
                    vec![b"Objects/Vehicles/Land/Truck/shaders/Main".to_vec()],
                )],
                bounds: [0.0; 6],
                size: 0,
                extra: 0,
                flag: Some(0),
                parts: None,
                tree: None,
                bones: None,
            }],
        };
        let mesh_res = meshdata::write_set(&set, meshdata::Kind::Rigid).expect("mesh set");

        let mut level = Bundle::new(vec![
            BundleEntry::new("objects/vehicles/land/truck/truck.dbx", "<non-resource>", level_truck),
            BundleEntry::new(
                "objects/vehicles/land/truck/truck_mesh.dbx",
                "<non-resource>",
                level_mesh,
            ),
            BundleEntry::new("Objects/Vehicles/Land/Truck/Truck_Mesh.res", "RigidMeshSet", mesh_res),
            BundleEntry::new("levels/sp_06/placement.dbx", "<non-resource>", level_place),
            BundleEntry::new("Objects/Vehicles/Land/Truck/Textures/Truck_C.res", "ITexture", vec![1]),
            BundleEntry::new(
                "characters/animations/walk.dbx",
                "<non-resource>",
                walk(Some("Characters/Animations/Walk")),
            ),
            BundleEntry::new("objects/vehicles/land/truck/truck_havok.dbx", "<non-resource>", havok()),
        ]);
        let common = Bundle::new(vec![
            BundleEntry::new("Objects/Vehicles/Land/Truck/Truck.dbx", "<non-resource>", common_truck),
            BundleEntry::new(
                "Objects/Vehicles/Land/Truck/Truck_Tarpaulin.dbx",
                "<non-resource>",
                common_tarp,
            ),
            BundleEntry::new(
                "Objects/Vehicles/Land/Truck/Truck_Mesh.dbx",
                "<non-resource>",
                partition_dbx(
                    mesh_part,
                    &[
                        (mesh_set, "Render.MeshShaderSetAsset", None, &[]),
                        (wreck_set, "Render.MeshShaderSetAsset", None, &[]),
                    ],
                ),
            ),
            BundleEntry::new("Characters/Animations/Walk.dbx", "<non-resource>", walk(None)),
            BundleEntry::new("Objects/Vehicles/Land/Truck/Truck_Havok.dbx", "<non-resource>", havok()),
            BundleEntry::new(
                "Objects/Vehicles/Land/Truck/Truck_Mesh_lod0_data.res",
                "MeshData",
                vec![7, 7],
            ),
        ]);

        let before = shadow_check(&level, &common).expect("check");
        assert_eq!(before.shadowing.len(), 4);
        assert_eq!(
            before.broken.len(),
            3,
            "the tarpaulin's imports of part B and the wreck set, the level's import of part B"
        );

        let rep = rename_shadowing_partitions(&mut level, &common, "sp06").expect("rename");
        assert_eq!(
            rep.renamed.len(),
            3,
            "the truck, its mesh and its physics, not the animation"
        );
        assert_eq!(
            level.entries[6].name,
            "objects/vehicles/land/truck/truck_havok_sp06.dbx"
        );
        assert_eq!(level.entries[0].name, "objects/vehicles/land/truck/truck_sp06.dbx");
        assert_eq!(level.entries[1].name, "objects/vehicles/land/truck/truck_mesh_sp06.dbx");
        assert_eq!(
            level.entries[2].name, "Objects/Vehicles/Land/Truck/Truck_Mesh_sp06.res",
            "the mesh set follows its asset"
        );
        assert_eq!(
            level.entries[4].name, "Objects/Vehicles/Land/Truck/Textures/Truck_C.res",
            "a resource no renamed partition owns keeps its name"
        );
        assert_eq!((rep.resources_renamed, rep.resources_copied), (1, 1));
        assert_eq!(
            level.entries[7].name, "Objects/Vehicles/Land/Truck/Truck_Mesh_sp06_lod0_data.res",
            "the common-only LOD data is copied under the variant's name"
        );
        assert_eq!(rep.refs_left_on_common, 1, "the level's import of DICE's part B");
        assert_eq!(
            rep.names_renamed, 3,
            "the truck's and the mesh's Names and the placement's spelling of the truck's"
        );
        assert_eq!(rep.mesh_sets_rewritten, 1);

        // the variant: new partition GUID, new instance GUIDs, Name renamed, local refs followed
        let d = dbxedit::read(&level.entries[0].data).expect("read");
        let root = d.partition().expect("partition");
        let new_pg = utf8(d.attr(root, b"guid").expect("guid")).to_owned();
        assert_ne!(new_pg, P_TRUCK);
        let insts = d.instances();
        let new_veh = utf8(d.attr(insts[0], b"guid").expect("guid")).to_owned();
        let new_a = utf8(d.attr(insts[1], b"guid").expect("guid")).to_owned();
        assert_ne!(new_veh, VEH);
        assert_eq!(utf8(d.attr(root, b"primaryInstance").expect("primary")), new_veh);
        assert_eq!(refs_of(&level.entries[0].data), vec![new_a.clone()]);
        let name = d
            .walk(insts[0])
            .into_iter()
            .find(|&n| d.attr(n, b"name") == Some(b"Name".as_slice()))
            .and_then(|n| d.text(n))
            .map(|t| utf8(t).to_owned());
        assert_eq!(name.as_deref(), Some("Objects/Vehicles/Land/Truck/Truck_sp06"));

        // the level's placement follows (its spelling of the name too); its import of DICE's part B stays on the
        // common partition
        let pd = dbxedit::read(&level.entries[3].data).expect("read");
        let texts: Vec<String> = pd
            .walk(pd.partition().expect("partition"))
            .into_iter()
            .filter_map(|n| pd.text(n).map(|t| utf8(t).to_owned()))
            .filter(|t| !t.is_empty())
            .collect();
        assert_eq!(texts, vec!["objects/vehicles/land/truck/truck_sp06".to_owned()]);
        assert_eq!(
            refs_of(&level.entries[3].data),
            vec![
                format!("Objects/Vehicles/Land/Truck/Truck_sp06/{new_veh}"),
                dice_b.clone()
            ]
        );
        // the mesh set's shader-set reference follows the mesh partition
        let s = meshdata::parse_set(&level.entries[2].data, meshdata::Kind::Rigid, false, None).expect("set");
        let mesh_d = dbxedit::read(&level.entries[1].data).expect("read");
        let new_set = utf8(mesh_d.attr(mesh_d.instances()[0], b"guid").expect("guid")).to_owned();
        assert_eq!(
            utf8(&s.lods[0].sets[0].0),
            format!("Objects/Vehicles/Land/Truck/Truck_Mesh_sp06/{new_set}")
        );
        assert_eq!(
            s.lods[0].sets[0].1,
            vec![b"Objects/Vehicles/Land/Truck/shaders/Main".to_vec()]
        );

        let after = shadow_check(&level, &common).expect("check");
        assert_eq!(
            after.shadowing,
            vec!["characters/animations/walk.dbx".to_owned()],
            "the common asset in BFBC1's form still replaces the common copy"
        );
        assert_eq!(after.broken, Vec::new());
        assert_eq!(after.unresolved_level_refs, 0);

        // a second run has nothing left to rename
        let again = rename_shadowing_partitions(&mut level, &common, "sp06").expect("again");
        assert_eq!(again.renamed, Vec::new());
    }

    #[test]
    fn a_taken_variant_name_is_refused() {
        let p = partition_dbx(P_TRUCK, &[(VEH, "X", None, &[])]);
        let dice = partition_dbx(P_TRUCK, &[(VEH, "X", None, &[]), (PART_A, "X", None, &[])]);
        let user_ref = format!("a/b/{PART_A}");
        let user = partition_dbx(P_WALK, &[(WALK, "X", None, &[user_ref.as_str()])]);
        let mut level = Bundle::new(vec![BundleEntry::new("a/b.dbx", "<non-resource>", p.clone())]);
        let common = Bundle::new(vec![
            BundleEntry::new("A/B.dbx", "<non-resource>", dice),
            BundleEntry::new("a/user.dbx", "<non-resource>", user),
            BundleEntry::new("a/b_sp06.dbx", "<non-resource>", p),
        ]);
        assert!(rename_shadowing_partitions(&mut level, &common, "sp06").is_err());
    }
}
