//! `bf1943_objects.py --wake` (with `wake_flags.py`): Battlefield 1943's static objects in BFBC2 - the carriers, the
//! beached shipwrecks and every object Wake Island places that BFBC2 lacks.
//!
//! A BF1943 building with a BFBC2 twin ([`TWINS`]: DICE's later version, rigged for BFBC2's destruction) is not ported:
//! the level uses the twin (`twins.json`, with the offset that places it). An object Wake Island places is used as
//! BFBC2 has it when BFBC2 has a partition of the same name; only the rest is ported ([`wake_objects`]). Per object
//! folder: the models through the mesh porter (every LOD, textures, shader plans, each LOD's soot mesh), the physics
//! through the Havok port (class names from the first of [`HAVOK_TEMPLATES`] naming them all), the LOD settings the
//! mesh sets name that BFBC2 lacks, then the partitions through `dbxport` on BFBC2's static-object templates
//! ([`POOL`]). Then the Python's fixes: the extended hut's concrete base, the carrier cradle's PC-destructible health,
//! the part materials of the user's review, the radar dish's own spin and the capture flags' own-rig animation.

#![allow(
    clippy::many_single_char_names,
    reason = "the Python's names (f, a, t, e, ...), kept for comparison"
)]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use frostbite_core::dbx::{self, Body, DbxFile, Element, NUMBERS, TEXT};
use regex::Regex;
use serde_json::{Map, Value, json};
use x360_frostbite::bfbc1::{HavokExeData, port_havok_461_to_550_pc};
use x360_frostbite::dbxedit::{self, editor};
use x360_frostbite::dbxport::{self, Options, Ours, SiKey, SiVal};
use x360_frostbite::effectport::{self, Stock as _};
use x360_frostbite::{granny, physmat, terrain};
use x360_frostbite_shaders::meshport::Porter;

use super::tree::{self, At};
use super::vehicles::record_line;
use super::weapons::plan_json;
use super::{Ctx, Out, StockIx, anims, fail};
use crate::Bf1943Error;

/// The objects ported besides Wake Island's (`OBJECTS`).
pub const OBJECTS: &[&str] = &[
    "objects/vehicles/beach/aircraftcarrier/us_carrier",
    "objects/vehicles/beach/aircraftcarrier/jap_carrier",
    "objects/architecture/beach/wreck_t01/wreck_t01",
    "objects/architecture/beach/wreck_t02/wreck_t02",
    // BFBC2 has a WallWooden of its own, but Wake's static model group places BF1943's (its physics indexes
    // BF1943's parts: BFBC2's copy writes a part bitset out of range at load, playtest 2026-11-09)
    "objects/street_objects/wallwooden_t01v01_br/wallwooden_t01v01_br",
];
/// Havok class names: the first template naming every class the file uses.
pub const HAVOK_TEMPLATES: &[&str] = &[
    "objects/objects/boat_house/boat_house_havok.res",
    "objects/levelspecific_objects/ghosttown_lamppolelong/ghosttown_lamppolelong_banger_havok.res",
];
/// BFBC2's static-object templates.
pub const POOL: &[&str] = &[
    "objects/objects/boat_house/boat_house",
    "objects/objects/boat_house/boat_house_mesh",
    "objects/objects/boat_house/boat_house_havok",
    "objects/street_objects/rowing_boat_t01v01/rowing_boat_t01v01",
    "objects/street_objects/rowing_boat_t01v01/rowing_boat_t01v01_mesh",
    "objects/street_objects/rowing_boat_t01v01/rowing_boat_t01v01_havok",
    "systems/mesh/defaultmeshlodsettings",
    "objects/vehicles/beach/kurogane/kurogane_wreck",
    "objects/buildings/barrack/barrack",
    "objects/buildings/barrack/barrack_mesh",
    "objects/buildings/barrack/barrack_havok",
    "objects/buildings/house_06_8x8/house_06_8x8",
    "objects/objects/wires/wire_13m_windy",
];
const MESH_DONORS: &[&str] = &[
    "objects/objects/boat_house/boat_house_mesh",
    "objects/street_objects/rowing_boat_t01v01/rowing_boat_t01v01_mesh",
    "objects/objects/_sp01/destroyer/destroyermesh_mesh",
];
/// BF1943 building -> (BFBC2 building, offset in object space): DICE's later version of the same model.
pub const TWINS: &[(&str, &str, [f64; 3])] = &[
    (
        "objects/architecture/beach/hangar_t01/hangar_t01",
        "objects/buildings/hangar/hangar",
        [0.0; 3],
    ),
    (
        "objects/architecture/beach/beachhouse_t01/beachhouse_t01",
        "objects/buildings/house_12_14x8/house_12_14x8",
        [0.0; 3],
    ),
    (
        "objects/architecture/beach/storeroom_t01/storeroom_t01",
        "objects/buildings/storeroom/storeroom",
        [0.0; 3],
    ),
    (
        "objects/architecture/beach/airtower_t01/airtower_t01",
        "objects/buildings/airtower/airtower",
        [0.0; 3],
    ),
    (
        "objects/architecture/beach/guardtower_t01/guardtower_t01",
        "objects/buildings/guardtower/guardtower",
        [0.0; 3],
    ),
    (
        "objects/architecture/beach/warehouse_t01/warehouse_t01",
        "objects/buildings/ind_warehouse/ind_warehouse",
        [0.0; 3],
    ),
    (
        "objects/architecture/beach/factory_t01/factory_t01",
        "objects/buildings/ind_factory/ind_factory",
        [4.0, 0.0, 7.98],
    ),
    (
        "objects/architecture/beach/repairplatform_t01/repairplatform_t01",
        "objects/buildings/repairplatform/repairplatform",
        [0.0; 3],
    ),
    (
        "objects/architecture/beach/bunker_1/bunker_1",
        "objects/buildings/bunker_1/bunker_1",
        [0.0; 3],
    ),
];
const LEVEL: &str = "levels/wake_island_s";

fn re(p: &str) -> Option<Regex> {
    Regex::new(p).ok()
}
static REF: LazyLock<Option<Regex>> = LazyLock::new(|| re(r#"ref="([a-z0-9_/.\-]+)/[0-9a-f-]{36}""#));
static MESH_ASSET: LazyLock<Option<Regex>> = LazyLock::new(|| re(r#"type="Render\.\w+MeshAsset""#));
static RIGID: LazyLock<Option<Regex>> = LazyLock::new(|| re(r#"type="Render\.(Rigid|Composite)MeshAsset""#));
static NAME: LazyLock<Option<Regex>> = LazyLock::new(|| re(r#"<field name="Name">([^<]+)</field>"#));
static SHADER_DIR: LazyLock<Option<Regex>> = LazyLock::new(|| re(r"/shaders?(_[a-z0-9]+)?/"));
static SHADER_REF: LazyLock<Option<Regex>> = LazyLock::new(|| re(r#"ref="([^"]+)/[0-9a-fA-F-]{36}" name="Shader""#));
static LOD_NAME: LazyLock<Option<regex::bytes::Regex>> =
    LazyLock::new(|| regex::bytes::Regex::new(r"[A-Za-z][A-Za-z0-9_/-]*LodSettings?(?:_[A-Za-z0-9]+)?").ok());
static ANIM_LIST: LazyLock<Option<Regex>> =
    LazyLock::new(|| re(r#"<array name="AnimationList">\s*<item ref="([^"]+)""#));
static SKELETON_REF: LazyLock<Option<Regex>> = LazyLock::new(|| re(r#"ref="([^"]+)" name="Skeleton""#));

fn all(r: &LazyLock<Option<Regex>>, x: &str) -> Vec<String> {
    r.as_ref().map_or_else(Vec::new, |r| {
        r.captures_iter(x)
            .filter_map(|c| c.get(1))
            .map(|m| m.as_str().to_owned())
            .collect()
    })
}

fn is(r: &LazyLock<Option<Regex>>, x: &str) -> bool {
    r.as_ref().is_some_and(|r| r.is_match(x))
}

fn first(r: &LazyLock<Option<Regex>>, x: &str, what: &str) -> Result<String, Bf1943Error> {
    all(r, x)
        .into_iter()
        .next()
        .map_or_else(|| fail(format!("{what}: no match")), Ok)
}

fn pe(w: &str, e: &dyn std::fmt::Display) -> Bf1943Error {
    Bf1943Error::Pipeline(format!("{w}: {e}"))
}

fn parent(p: &str) -> &str {
    p.rsplit_once('/').map_or(p, |x| x.0)
}

/// `wake_objects(src, ix)`: the objects Wake Island places (directly or through other partitions) that BFBC2 has no
/// partition of - one partition per object folder with a model of its own; effects, vehicles and weapons are other
/// drivers'.
///
/// # Errors
/// A partition that does not read.
pub fn wake_objects(ctx: &Ctx<'_>) -> Result<Vec<String>, Bf1943Error> {
    level_objects(ctx, LEVEL)
}

/// [`wake_objects`] for any BF1943 level (`bf1943_objects.wake_objects` with its `LEVEL` bound:
/// `ww2_level_build.new_objects`).
///
/// # Errors
/// A partition that does not read.
pub fn level_objects(ctx: &Ctx<'_>, level_name: &str) -> Result<Vec<String>, Bf1943Error> {
    let bc2 = effectport::bc2_partitions(&StockIx(ctx.ix));
    let level = anims::xml(&ctx.src.data(&format!("{level_name}.dbx"))?, level_name)?;
    let mut todo: Vec<String> = all(&REF, &level).into_iter().filter(|p| p != level_name).collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    while let Some(p) = todo.pop() {
        let key = format!("{p}.dbx");
        if seen.contains(&p) || bc2.contains(&p) || !ctx.src.has(&key) {
            continue;
        }
        seen.insert(p.clone());
        let x = anims::xml(&ctx.src.data(&key)?, &p)?;
        todo.extend(all(&REF, &x));
        if p.starts_with("objects/")
            && !p.starts_with("objects/vehicles/")
            && !p.starts_with("objects/weapons/")
            && is(&MESH_ASSET, &x)
        {
            out.entry(parent(&p).to_owned()).or_insert(p);
        }
    }
    let mut v: Vec<String> = out.into_values().collect();
    v.sort();
    Ok(v)
}

/// The blueprints of a `--wake` run: [`OBJECTS`] and [`wake_objects`], less the twins' folders.
///
/// # Errors
/// As [`wake_objects`].
pub fn wake_blueprints(ctx: &Ctx<'_>) -> Result<Vec<String>, Bf1943Error> {
    let twin_folders: HashSet<&str> = TWINS.iter().map(|t| parent(t.0)).collect();
    let mut set: BTreeSet<String> = OBJECTS.iter().map(|o| (*o).to_owned()).collect();
    set.extend(wake_objects(ctx)?);
    Ok(set.into_iter().filter(|b| !twin_folders.contains(parent(b))).collect())
}

/// `twins.json`, as the Python's `json.dump(..., indent=1)` wrote it.
#[must_use]
pub fn twins_json() -> String {
    let mut m = Map::new();
    for (k, v, o) in TWINS {
        let off: Vec<Value> = o.iter().map(|&x| if x == 0.0 { json!(0) } else { json!(x) }).collect();
        m.insert((*k).to_owned(), json!({"bfbc2": v, "offset": off}));
    }
    super::py_dump_value(&Value::Object(m), 1)
}

// ------------------------------------------------------------------------------------------------ the fixes

/// Part materials of our BF1943-only objects (the user's decisions on the review table, 2026-11-09).
const PART_MATERIALS: &[(&str, &str, &str)] = &[
    (
        "objects/beach_objects/antenna_01/antenna_01_banger_havok",
        "banger",
        "Metal",
    ),
    (
        "objects/beach_objects/antenna_02/antenna_02_banger_havok",
        "polySurface5428",
        "Metal",
    ),
    (
        "objects/street_objects/wallwooden_t01v01_br/wallwooden_t01v01_br_havok",
        "part_2",
        "Wood_Fragile",
    ),
];

/// `part_materials(src)`: [`PART_MATERIALS`] applied to the ported physics (resource and partition).
///
/// # Errors
/// An asset that is no BF1943 physics, or the edit refused.
pub fn part_materials(ctx: &Ctx<'_>, out: &mut Out) -> Result<Vec<[String; 4]>, Bf1943Error> {
    let mut done = Vec::new();
    for (asset, part, material) in PART_MATERIALS {
        let Some(e) = ctx.src.entry(&format!("{asset}.res")) else {
            return fail(format!("PART_MATERIALS: {asset} is no BF1943 physics"));
        };
        let rp = e.name.clone();
        let dp = format!("{asset}.dbx");
        let (Some(res), Some(data)) = (out.get(&rp).cloned(), out.get(&dp).cloned()) else {
            continue;
        };
        let want: BTreeMap<String, String> = [((*part).to_owned(), (*material).to_owned())].into();
        let (res, data, changes) =
            physmat::set_parts(&res, &data, &want, &HashMap::new()).map_err(|er| pe(asset, &er))?;
        out.write(&rp, res);
        out.write(&dp, data);
        for (p, old, new) in changes {
            out.say(format!(
                "  part material {} {p}: {old} -> {new}",
                asset.rsplit('/').next().unwrap_or(asset)
            ));
            done.push([(*asset).to_owned(), p, old, new]);
        }
    }
    Ok(done)
}

const CARRIER_CRADLE: &str = "objects/beach_objects/invisible_boat_wall/lcvp_shell";
/// Native PC `ServerStaticModelEntity::Destroy` skips parts whose final health state is at or above this.
const PC_INDESTRUCTIBLE_HEALTH: f64 = 100_000.0;
const CARRIER_CRADLE_HEALTH: f64 = PC_INDESTRUCTIBLE_HEALTH - 1.0;

fn type_is(f: &DbxFile, at: &[usize], t: &str) -> bool {
    tree::attr(f, at, "type") == Some(t)
}

fn value(f: &DbxFile, at: &[usize]) -> Result<String, Bf1943Error> {
    let Some(e) = tree::get(f, at) else {
        return fail("value: no element");
    };
    dbx::value(f, e).map_err(|er| pe("value", &er))
}

/// `carrier_cradle_destructible(data)`: the cradle's final shell health below the PC's indestructibility sentinel.
///
/// # Errors
/// A cradle whose health states are not as expected.
pub fn carrier_cradle_destructible(data: Vec<u8>) -> Result<(Vec<u8>, Vec<String>), Bf1943Error> {
    let mut f = tree::parse(&data, CARRIER_CRADLE)?;
    let inst = tree::instances(&f);
    let blueprint = inst.iter().find(|i| type_is(&f, i, "Entity.ObjectBlueprint"));
    let name = blueprint.and_then(|b| tree::child(&f, b, "Name"));
    match name {
        Some(n) if value(&f, &n)?.to_lowercase() == CARRIER_CRADLE => {}
        _ => return Ok((data, Vec::new())),
    }
    let by: HashMap<String, At> = inst
        .iter()
        .map(|i| (tree::attr(&f, i, "guid").unwrap_or("").to_lowercase(), i.clone()))
        .collect();
    let mut done = Vec::new();
    for i in &inst {
        if !type_is(&f, i, "GameSharedResources.PartComponentData") {
            continue;
        }
        let Some(states) = tree::child(&f, i, "HealthStates") else {
            continue;
        };
        let Some(last) = tree::get(&f, &states).and_then(|e| e.children().last()) else {
            continue;
        };
        let r = f.attr(last, "ref").unwrap_or("").to_lowercase();
        let Some(state) = by.get(&r).cloned() else {
            return fail("carrier cradle: final health state does not resolve locally");
        };
        let (Some(field), Some(mesh)) = (tree::child(&f, &state, "Health"), tree::child(&f, &state, "MeshName")) else {
            return fail("carrier cradle: expected final shell health state");
        };
        if value(&f, &mesh)? != "shell" {
            return fail("carrier cradle: expected final shell health state");
        }
        let old = tree::float(&f, &field)?;
        if old >= PC_INDESTRUCTIBLE_HEALTH {
            let kind = tree::get(&f, &field).map_or(0, |e| e.kind);
            if kind == NUMBERS {
                let Some(Element {
                    body: Body::Numbers(raw),
                    ..
                }) = tree::get_mut(&mut f, &field)
                else {
                    return fail("carrier cradle: unsupported health field encoding");
                };
                let (size, count) = dbx::numbers(raw)
                    .map(|(s, v)| (s, v.len()))
                    .map_err(|e| pe("carrier cradle", &e))?;
                if size != 4 || count != 1 {
                    return fail("carrier cradle: expected one float health");
                }
                let n = raw.len() - 4;
                #[allow(clippy::cast_possible_truncation, reason = "struct.pack('>f')")]
                raw.splice(n.., (CARRIER_CRADLE_HEALTH as f32).to_be_bytes());
            } else if kind == TEXT {
                tree::set_text(&mut f, &field, &tree::py_g(CARRIER_CRADLE_HEALTH))?;
            } else {
                return fail("carrier cradle: unsupported health field encoding");
            }
            done.push(format!(
                "{}: shell health {} -> {}; below native PC Destroy indestructibility sentinel",
                tree::attr(&f, &state, "guid").unwrap_or("None"),
                tree::py_g(old),
                tree::py_g(CARRIER_CRADLE_HEALTH)
            ));
        }
    }
    if done.is_empty() {
        return Ok((data, done));
    }
    Ok((tree::write(&f, CARRIER_CRADLE)?, done))
}

const HUT: &str = "objects/architecture/beach/beachhouse_t02/beachhouse_t02";
const HUT_BASE: &str = "objects/architecture/beach/beachhouse_t02/stoneground/stoneground";
const SHARED_HUT_BASE: &str = "objects/architecture/beach/beachhouse_t01/stoneground/stoneground";

fn concrete_base_name(ctx: &Ctx<'_>) -> &'static str {
    if ctx.src.has(&format!("{HUT_BASE}.dbx")) {
        HUT_BASE
    } else {
        SHARED_HUT_BASE
    }
}

/// `restore_concrete_reference(data, source)`: the extended hut's unresolved base on the shared base of its family.
///
/// # Errors
/// The fallback base without a primary instance.
pub fn restore_concrete_reference(ctx: &Ctx<'_>, data: Vec<u8>) -> Result<(Vec<u8>, Vec<String>), Bf1943Error> {
    if ctx.src.has(&format!("{HUT_BASE}.dbx")) {
        return Ok((data, Vec::new()));
    }
    let target = concrete_base_name(ctx);
    let base = tree::parse(&ctx.src.data(&format!("{target}.dbx"))?, target)?;
    let Some(primary) = tree::attr(&base, &[], "primaryInstance").map(str::to_owned) else {
        return fail("Concrete-base fallback lacks a primary blueprint");
    };
    let mut f = tree::parse(&data, HUT)?;
    let mut changed = Vec::new();
    for i in tree::instances(&f) {
        if !type_is(&f, &i, "Entity.ReferenceObjectData") {
            continue;
        }
        let Some(field) = tree::child(&f, &i, "ReferencedObject") else {
            continue;
        };
        let Some(old) = tree::attr(&f, &field, "ref").map(str::to_owned) else {
            continue;
        };
        if !old.is_empty() && parent(&old).to_lowercase() == HUT_BASE {
            let r = format!("{target}/{}", primary.to_lowercase());
            tree::set_attr(&mut f, &field, "ref", &r)?;
            changed.push(format!(
                "concrete base: explicit same-family fallback {old} -> {r}; original t02 asset absent; common front \
                 footprint only; runtime fit pending"
            ));
        }
    }
    if changed.is_empty() {
        return Ok((data, changed));
    }
    Ok((tree::write(&f, HUT)?, changed))
}

/// `ref(name)`: a written partition's reference text (`<name>/<primary instance>`, lower case).
fn written_ref(out: &Out, name: &str) -> Result<String, Bf1943Error> {
    let Some(d) = out.get(&format!("{name}.dbx")) else {
        return fail(format!("{name}.dbx: not written"));
    };
    let f = tree::parse(d, name)?;
    let Some(g) = tree::attr(&f, &[], "primaryInstance") else {
        return fail(format!("{name} has no primaryInstance"));
    };
    Ok(format!("{name}/{g}").to_lowercase())
}

fn set_ref(f: &mut DbxFile, at: &[usize], r: &str) -> Result<(), Bf1943Error> {
    tree::set_attr(f, at, "ref", r)
}

/// An `AnimTrees` field as an array of one reference (`kind = CONTAINER`, one `item` naming the tree).
fn one_tree(f: &mut DbxFile, at: &[usize], tree_ref: &str) -> Result<(), Bf1943Error> {
    let item = Element::text(f, "item", &[("ref", tree_ref)], "");
    let Some(e) = tree::get_mut(f, at) else {
        return fail("AnimTrees: no element");
    };
    e.kind = dbx::CONTAINER;
    e.body = Body::Container(vec![item]);
    Ok(())
}

fn to_pc(data: &[u8], what: &str) -> Result<Vec<u8>, Bf1943Error> {
    granny::convert::to_pc(data, None::<&HashMap<u32, u32>>).map_err(|e| pe(what, &e))
}

const TB: &[(&str, u32)] = &[("TB_FALSE", 0), ("TB_TRUE", 1), ("TB_NONE", 2)];
const TREE_CYCLIC_AT: usize = 0x58;
const TREE_DURATION_AT: usize = 0x84;

fn tb(v: &str) -> Result<u32, Bf1943Error> {
    TB.iter()
        .find(|t| t.0 == v)
        .map_or_else(|| fail(format!("tree flag {v}: not a TB value")), |t| Ok(t.1))
}

/// A one-animation compiled tree (DICE's, 260 bytes) with the node's flags and the animation's duration baked in.
fn compiled_tree(mut res: Vec<u8>, cyc: &str, play: &str, duration: f64, what: &str) -> Result<Vec<u8>, Bf1943Error> {
    if res.len() != 260 {
        return fail(format!(
            "{what}: the donor's compiled tree is {} bytes, not a one-animation tree",
            res.len()
        ));
    }
    let put = |res: &mut Vec<u8>, at: usize, b: [u8; 4]| {
        if let Some(w) = res.get_mut(at..at + 4) {
            w.copy_from_slice(&b);
        }
    };
    put(&mut res, TREE_CYCLIC_AT, tb(cyc)?.to_le_bytes());
    put(&mut res, TREE_CYCLIC_AT + 4, tb(play)?.to_le_bytes());
    #[allow(clippy::cast_possible_truncation, reason = "struct.pack('<f')")]
    let d = (duration as f32).to_le_bytes();
    put(&mut res, TREE_DURATION_AT, d);
    Ok(res)
}

const RADAR: &str = "objects/beach_objects/radar_dish_2/";
const RADAR_TREE: &str = "Objects/Beach_Objects/Radar_Dish_2/Radar_Dish_2_AnimTree";
const RADAR_DONOR: &str = "objects/animated/radar_dish/radar_dish_animationanimtree_generated";

/// `radar_dish(ix, src)`: Wake's radar dish spins on its own entity, with DICE's radar tree cloned onto its animation.
///
/// # Errors
/// Any step refused.
pub fn radar_dish(ctx: &Ctx<'_>, out: &mut Out) -> Result<Value, Bf1943Error> {
    let anim = written_ref(out, &format!("{RADAR}radar_dish_2_animation"))?;
    let ske = written_ref(out, &format!("{RADAR}radar_dish_2_skeleton"))?;
    let ap = format!("{RADAR}radar_dish_2_animation.dbx");
    let Some(d) = out.get(&ap).cloned() else {
        return fail(format!("{ap}: not written"));
    };
    let mut f = tree::parse(&d, &ap)?;
    let Some(sk) = tree::instances(&f).first().and_then(|i| tree::child(&f, i, "Skeleton")) else {
        return fail("the radar dish animation has no Skeleton field");
    };
    set_ref(&mut f, &sk, &ske)?;
    out.write(&ap, tree::write(&f, &ap)?);
    let dx = anims::xml(&ctx.stock(&format!("{RADAR_DONOR}.dbx"))?, RADAR_DONOR)?;
    let d_anim = first(&ANIM_LIST, &dx, RADAR_DONOR)?;
    let d_ske = first(&SKELETON_REF, &dx, RADAR_DONOR)?;
    let t = anims::edit(
        ctx,
        RADAR_DONOR,
        RADAR_TREE,
        &[format!("replace={d_anim}|{anim}"), format!("replace={d_ske}|{ske}")],
        out,
    )?;
    let tx = anims::xml(&t, RADAR_TREE)?;
    if tx.contains(&d_anim) || tx.contains(&d_ske) || !tx.contains(&anim) || !tx.contains(&ske) {
        return fail("radar dish tree: the donor's animation / skeleton left");
    }
    let tree_ref = written_ref(out, RADAR_TREE)?;
    let bf = anims::xml(
        &ctx.src.data(&format!("{RADAR}radar_dish_2_animtree.dbx"))?,
        "radar dish tree",
    )?;
    let flag = |n: &str| -> Result<String, Bf1943Error> {
        let r = Regex::new(&format!(r#"name="{n}">(\w+)<"#)).map_err(|e| pe(n, &e))?;
        r.captures(&bf).and_then(|c| c.get(1)).map_or_else(
            || fail(format!("radar dish tree: no {n}")),
            |m| Ok(m.as_str().to_owned()),
        )
    };
    let (cyc, play) = (flag("IsCyclic")?, flag("PlayFromBegining")?);
    let pc = to_pc(
        &ctx.src.data(&format!("{RADAR}radar_dish_2_animation.res"))?,
        "radar dish",
    )?;
    let duration = anims::duration(&pc, "radar dish")?;
    let res = compiled_tree(
        ctx.stock(&format!("{RADAR_DONOR}.res"))?,
        &cyc,
        &play,
        duration,
        "radar dish tree",
    )?;
    out.write(&format!("{RADAR_TREE}.res"), res);
    // the dish's own entity plays it, from its creation, looping
    let mp = format!("{RADAR}radar_dish_2.dbx");
    let Some(d) = out.get(&mp).cloned() else {
        return fail(format!("{mp}: not written"));
    };
    let mut f = tree::parse(&d, &mp)?;
    let Some(sm) = tree::instances(&f)
        .into_iter()
        .find(|i| type_is(&f, i, "GameSharedResources.StaticModelEntityData"))
    else {
        return fail("the radar dish model has no StaticModelEntityData");
    };
    let (Some(a), Some(trees)) = (tree::child(&f, &sm, "Animation"), tree::child(&f, &sm, "AnimTrees")) else {
        return fail("the radar dish model has no Animation / AnimTrees fields");
    };
    set_ref(&mut f, &a, &anim)?;
    one_tree(&mut f, &trees, &tree_ref)?;
    let model = tree::write(&f, &mp)?;
    let mut e = dbxedit::read(&model).map_err(|er| pe(&mp, &format!("{er:?}")))?;
    for field in ["StartAnimationOnCreation", "LoopAnimation"] {
        editor::set_byte(&mut e, field, 1).map_err(|er| pe(&mp, &format!("{er:?}")))?;
    }
    out.write(&mp, dbxedit::serialize(&e).map_err(|er| pe(&mp, &format!("{er:?}")))?);
    out.say(format!(
        "  radar dish: tree {RADAR_TREE} (DICE's radar tree on the dish's animation, {duration:.4} s, IsCyclic {cyc}); \
         its model plays it from creation, looping"
    ));
    Ok(
        json!({"tree": tree_ref, "animation": anim, "skeleton": ske, "duration": duration, "IsCyclic": cyc,
              "PlayFromBegining": play}),
    )
}

// ------------------------------------------------------------------------------------------------ wake_flags

const FLAGS: &[&str] = &[
    "objects/gameplay/flag_us_1943/flag_us_1943",
    "objects/gameplay/flag_jpn/flag_jpn",
];
const FLAG_SKELETON: &str = "objects/gameplay/animatedflag/animatedflag_skeleton";
const FLAG_ANIMATION: &str = "objects/gameplay/animatedflag/animatedflag_animation";
const FLAG_TREE: &str = "Objects/Gameplay/AnimatedFlag/AnimatedFlag_PC_AnimTree";
const FLAG_NATIVE_TREE: &str = "objects/objects/flag/flag_animationanimtree_generated";

fn first_of_type(f: &DbxFile, t: &str) -> Option<At> {
    tree::instances(f).into_iter().find(|i| type_is(f, i, t))
}

/// `wake_flags.bind_model`: the flag's model plays the flag animation on its own tree, from creation, looping.
fn bind_model(data: &[u8], animation: &str, tree_ref: &str) -> Result<Vec<u8>, Bf1943Error> {
    let mut f = tree::parse(data, "flag model")?;
    let Some(m) = first_of_type(&f, "GameSharedResources.StaticModelEntityData") else {
        return fail("flag model: no StaticModelEntityData");
    };
    let Some(a) = tree::child(&f, &m, "Animation") else {
        return fail("model has no Animation");
    };
    set_ref(&mut f, &a, animation)?;
    let Some(t) = tree::child(&f, &m, "AnimTrees") else {
        return fail("model has no AnimTrees");
    };
    one_tree(&mut f, &t, tree_ref)?;
    for field in ["StartAnimationOnCreation", "LoopAnimation"] {
        let Some(at) = tree::child(&f, &m, field) else {
            return fail(format!("model has no {field}"));
        };
        if let Some(e) = tree::get_mut(&mut f, &at) {
            e.body = Body::Scalar([1, 1]);
        }
    }
    tree::write(&f, "flag model")
}

/// `wake_flags.bind_mesh`: the flag's skinned mesh on the flag skeleton.
fn bind_mesh(data: &[u8], skeleton: &str) -> Result<Vec<u8>, Bf1943Error> {
    let mut f = tree::parse(data, "flag mesh")?;
    let Some(m) = first_of_type(&f, "Render.SkinnedMeshAsset") else {
        return fail("flag mesh: no SkinnedMeshAsset");
    };
    let Some(s) = tree::child(&f, &m, "Skeleton") else {
        return fail("mesh has no Skeleton");
    };
    set_ref(&mut f, &s, skeleton)?;
    tree::write(&f, "flag mesh")
}

/// `wake_flags.build_selected(ix, src, out, parts)`: the capture flags among the parts, on their own rig.
///
/// # Errors
/// Any step refused.
#[allow(clippy::too_many_lines, reason = "wake_flags.build, step for step")]
pub fn build_flags(ctx: &Ctx<'_>, out: &mut Out, parts: &[String]) -> Result<Option<Value>, Bf1943Error> {
    let flags: Vec<&str> = FLAGS
        .iter()
        .copied()
        .filter(|n| parts.iter().any(|p| *p == format!("{n}.dbx")))
        .collect();
    if flags.is_empty() {
        return Ok(None);
    }
    for name in &flags {
        for suffix in [".dbx", "_mesh.dbx"] {
            if out.get(&format!("{name}{suffix}")).is_none() {
                return fail(format!("Requested flag output is missing: {name}{suffix}"));
            }
        }
    }
    let empty: HashMap<SiKey, SiVal> = HashMap::new();
    let yes = |_: &str| -> Result<bool, dbxport::Fail> { Ok(true) };
    let mut generated: HashMap<&str, String> = HashMap::new();
    for (name, donor) in [
        (FLAG_SKELETON, "objects/objects/flag/flag_ske"),
        (FLAG_ANIMATION, "objects/objects/flag/flag_animation"),
    ] {
        let t = effectport::build_templates(
            vec![(donor.to_owned(), ctx.game_read(&format!("{donor}.dbx")))],
            &ctx.rules,
        )
        .map_err(|e| pe(donor, &e))?;
        let o = Options {
            drop_untemplated: false,
            drop_types: HashSet::new(),
            prune: false,
            required: HashMap::new(),
            catalogue: None,
            ours: None,
            stand_ins: &empty,
            donors: Vec::new(),
            strict: false,
            schema_error: true,
            conventions: true,
            bones: None,
            name: String::new(),
            rules: &ctx.rules,
            resolve: Some(&yes),
        };
        let mut data = dbxport::port(&ctx.src.data(&format!("{name}.dbx"))?, &t, &o)
            .map_err(|e| pe(name, &e))?
            .data;
        if name == FLAG_ANIMATION {
            let mut f = tree::parse(&data, name)?;
            let Some(sk) = tree::instances(&f).first().and_then(|i| tree::child(&f, i, "Skeleton")) else {
                return fail("flag animation has no Skeleton");
            };
            set_ref(&mut f, &sk, generated.get(FLAG_SKELETON).map_or("", String::as_str))?;
            data = tree::write(&f, name)?;
        }
        let f = tree::parse(&data, name)?;
        let Some(p) = tree::attr(&f, &[], "primaryInstance") else {
            return fail(format!("{name} has no primaryInstance"));
        };
        generated.insert(name, format!("{}/{}", name.to_lowercase(), p.to_lowercase()));
        out.write(&format!("{name}.dbx"), data);
        out.write(
            &format!("{name}.res"),
            to_pc(&ctx.src.data(&format!("{name}.res"))?, name)?,
        );
    }
    let (g_anim, g_ske) = (
        generated.get(FLAG_ANIMATION).cloned().unwrap_or_default(),
        generated.get(FLAG_SKELETON).cloned().unwrap_or_default(),
    );
    let native = tree::parse(&ctx.stock(&format!("{FLAG_NATIVE_TREE}.dbx"))?, FLAG_NATIVE_TREE)?;
    let inst = tree::instances(&native);
    let list = inst.iter().find_map(|i| tree::child(&native, i, "AnimationList"));
    let old_anim = list
        .as_ref()
        .and_then(|l| tree::get(&native, l))
        .and_then(|e| e.children().first())
        .and_then(|c| native.attr(c, "ref"))
        .map(str::to_owned);
    let old_ske = inst
        .first()
        .and_then(|i| tree::child(&native, i, "Skeleton"))
        .and_then(|s| tree::attr(&native, &s, "ref").map(str::to_owned));
    let (Some(old_anim), Some(old_ske)) = (old_anim, old_ske) else {
        return fail("native flag tree has no refs");
    };
    let t = anims::edit(
        ctx,
        FLAG_NATIVE_TREE,
        FLAG_TREE,
        &[
            format!("replace={old_anim}|{g_anim}"),
            format!("replace={old_ske}|{g_ske}"),
        ],
        out,
    )?;
    let tf = tree::parse(&t, FLAG_TREE)?;
    let Some(p) = tree::attr(&tf, &[], "primaryInstance") else {
        return fail(format!("{FLAG_TREE} has no primaryInstance"));
    };
    let tree_ref = format!("{}/{}", FLAG_TREE.to_lowercase(), p.to_lowercase());
    let st = tree::parse(
        &ctx.src
            .data("objects/gameplay/animatedflag/animatedflag_animtree.dbx")?,
        "flag tree",
    )?;
    let Some(node) = first_of_type(&st, "Animation.AnimationNodeData") else {
        return fail("source flag tree has no AnimationNodeData");
    };
    let (Some(c), Some(b)) = (
        tree::child(&st, &node, "IsCyclic"),
        tree::child(&st, &node, "PlayFromBegining"),
    ) else {
        return fail("source flag node lacks IsCyclic / PlayFromBegining");
    };
    let (cyc, play) = (value(&st, &c)?, value(&st, &b)?);
    if cyc != "TB_TRUE" {
        return fail("Source flag is no longer cyclic");
    }
    let pc = to_pc(&ctx.src.data(&format!("{FLAG_ANIMATION}.res"))?, "flag animation")?;
    let duration = anims::duration(&pc, "flag animation")?;
    let res = compiled_tree(
        ctx.stock(&format!("{FLAG_NATIVE_TREE}.res"))?,
        &cyc,
        &play,
        duration,
        "flag tree",
    )?;
    out.write(&format!("{FLAG_TREE}.res"), res);
    for name in &flags {
        let (mk, sk) = (format!("{name}.dbx"), format!("{name}_mesh.dbx"));
        let m = bind_model(out.get(&mk).map_or(&[][..], Vec::as_slice), &g_anim, &tree_ref)?;
        out.write(&mk, m);
        let s = bind_mesh(out.get(&sk).map_or(&[][..], Vec::as_slice), &g_ske)?;
        out.write(&sk, s);
    }
    Ok(Some(
        json!({"flags": flags, "skeleton": g_ske, "animation": g_anim, "tree": tree_ref,
                   "duration": duration}),
    ))
}

// ------------------------------------------------------------------------------------------------ the build

/// `build(ix, src, K, blueprints)`: the objects' files into `out` and the report (`objects.json`).
///
/// # Errors
/// A source or template missing; a partition's or physics' failure is reported, and fails the run.
pub fn build(
    ctx: &Ctx<'_>,
    havok: &HavokExeData,
    blueprints: &[String],
    out: &mut Out,
) -> Result<Map<String, Value>, Bf1943Error> {
    build_existing(ctx, havok, blueprints, out, &[])
}

/// [`build`] with `existing`: the partitions other builds already wrote and their guids (`build(..., existing=)`,
/// another level's run: `ww2_level_build.step_objects`), in the order the Python's dict had them - references to
/// them resolve, and they are the port's `ours` before the partitions this run ports.
///
/// # Errors
/// As [`build`].
#[allow(clippy::too_many_lines, reason = "bf1943_objects.build, step for step")]
#[allow(clippy::implicit_hasher, reason = "the guid sets dbxport's `guids_of` gives")]
pub fn build_existing(
    ctx: &Ctx<'_>,
    havok: &HavokExeData,
    blueprints: &[String],
    out: &mut Out,
    existing: &[(String, HashSet<String>)],
) -> Result<Map<String, Value>, Bf1943Error> {
    let mut blueprints: Vec<String> = blueprints.to_vec();
    if blueprints.iter().any(|b| b.to_lowercase() == HUT) {
        let base = concrete_base_name(ctx);
        if !blueprints.iter().any(|b| b.to_lowercase() == base) {
            blueprints.push(base.to_owned());
        }
    }
    let folders: BTreeSet<String> = blueprints.iter().map(|b| parent(b).to_owned()).collect();
    let six = StockIx(ctx.ix);
    let bc2 = effectport::bc2_partitions(&six);
    let mut keys: Vec<&str> = effectport::Source::keys(ctx.src).into_iter().collect();
    keys.sort_unstable();
    let parts: Vec<String> = keys
        .iter()
        .filter(|k| k.ends_with(".dbx") && folders.contains(parent(k)))
        .map(|k| (*k).to_owned())
        .collect();
    let mut ported: HashSet<String> = parts.iter().map(|k| k[..k.len() - 4].to_owned()).collect();
    let mut meshes_rep = Map::new();
    let mut failed = Map::new();
    let mut partitions = Map::new();
    let mut physics: Vec<Value> = Vec::new();
    let mut shader_names: HashSet<String> = HashSet::new();
    let mut xmls: HashMap<&str, String> = HashMap::new();
    for k in &parts {
        let x = anims::xml(&ctx.src.data(k)?, k)?;
        shader_names.extend(all(&SHADER_REF, &x).into_iter().map(|r| r.to_lowercase()));
        xmls.insert(k.as_str(), x);
    }
    // the models first: their mesh sets name the LOD settings
    let donors: Vec<String> = MESH_DONORS
        .iter()
        .map(|d| {
            let x = anims::xml(&ctx.stock(&format!("{d}.dbx"))?, d)?;
            first(&NAME, &x, d)
        })
        .collect::<Result<_, _>>()?;
    let mut port = Porter::new(ctx.src, ctx.ix);
    let mut meshes = Vec::new();
    for k in &parts {
        let x = xmls.get(k.as_str()).map_or("", String::as_str);
        if !is(&RIGID, x) {
            continue;
        }
        let mesh = first(&NAME, x, k)?;
        let r = match port.port_full(&mesh, false, &donors, &[]) {
            Ok(r) => r,
            Err(e) => {
                failed.insert(k.clone(), Value::String(format!("PortError: {e}")));
                out.say(format!("  FAILED {k}: {e}"));
                continue;
            }
        };
        for (lod, b) in r.lods.iter().enumerate() {
            out.write(&format!("{mesh}_lod{lod}_data.res"), b.clone());
        }
        out.write(&format!("{mesh}.res"), r.meshset.clone());
        for (t, b) in &r.textures {
            out.write(t, b.clone());
        }
        let mut sooty = 0;
        for lod in 0..r.lods.len() {
            let k_soot = format!("{mesh}_lod{lod}_soot.res").to_lowercase();
            if ctx.src.has(&k_soot) {
                let sd = ctx.src.data(&k_soot)?;
                match terrain::soot_mesh(&sd) {
                    Ok(b) => {
                        out.write(&format!("{mesh}_lod{lod}_Soot.res"), b);
                        sooty += usize::from(sd.len() > 16);
                    }
                    Err(e) => {
                        failed.insert(k_soot, Value::String(format!("{e:?}")));
                    }
                }
            }
        }
        meshes_rep.insert(
            mesh.clone(),
            json!({"kind": r.kind, "lods": r.lods.len(), "textures": r.textures.len(),
                   "soot_lods_with_geometry": sooty, "plan": plan_json(&mesh, &r)}),
        );
        out.say(format!(
            "  model {mesh}: {}, {} LODs, {} textures",
            r.kind,
            r.lods.len(),
            r.textures.len()
        ));
        meshes.push(mesh);
    }
    // the LOD settings the mesh sets name that BFBC2 lacks: BF1943's, before the partitions
    let mut lods: BTreeSet<String> = BTreeSet::new();
    for mesh in &meshes {
        if let (Some(d), Some(r)) = (out.get(&format!("{mesh}.res")), LOD_NAME.as_ref()) {
            lods.extend(
                r.find_iter(d)
                    .map(|m| String::from_utf8_lossy(m.as_bytes()).to_lowercase()),
            );
        }
    }
    let mut keep = BTreeSet::new();
    for l in lods {
        let key = format!("{l}.dbx");
        if six.locate(&key).is_none()
            && ctx.src.has(&key)
            && ctx.src.data(&key)?.windows(20).any(|w| w == b"MeshLodSettingsAsset")
        {
            keep.insert(l);
        }
    }
    let lods = keep;
    ported.extend(lods.iter().cloned());
    let fx = &ctx.fx;
    let existing_names: HashSet<&str> = existing.iter().map(|(k, _)| k.as_str()).collect();
    let resolve = |part: &str| -> Result<bool, dbxport::Fail> {
        let p = part.to_lowercase();
        let in_src = ctx.src.has(&format!("{p}.dbx"));
        Ok(ported.contains(&p)
            || existing_names.contains(p.as_str())
            || fx.contains(&p)
            || six.locate(&format!("{p}.dbx")).is_some()
            || (is(&SHADER_DIR, &p) && !in_src && !bc2.contains(&p))
            || (shader_names.contains(&p) && !in_src && !bc2.contains(&p)))
    };
    let mut ours = Ours::new();
    for (k, g) in existing {
        ours.insert(k.clone(), g.clone());
    }
    let mut ps: Vec<&String> = ported.iter().collect();
    ps.sort();
    for p in ps {
        let d = ctx.src.data(&format!("{p}.dbx"))?;
        ours.insert(p.clone(), effectport::guids_of(&d).map_err(|e| pe(p, &e))?);
    }
    let read = |names: &[&str]| -> Vec<(String, Option<Vec<u8>>)> {
        names
            .iter()
            .map(|n| ((*n).to_owned(), ctx.game_read(&format!("{n}.dbx"))))
            .collect()
    };
    let tl = effectport::build_templates(read(&["systems/mesh/defaultmeshlodsettings"]), &ctx.rules)
        .map_err(|e| pe("templates", &e))?;
    let t = effectport::build_templates(read(POOL), &ctx.rules).map_err(|e| pe("templates", &e))?;
    let view = ctx.cat.port_view(ctx.defaults());
    let empty: HashMap<SiKey, SiVal> = HashMap::new();
    let required: HashMap<String, String> =
        [("Entity.ReferenceObjectData".to_owned(), "ReferencedObject".to_owned())].into();
    let opts = |name: &str, required: HashMap<String, String>| Options {
        drop_untemplated: false,
        drop_types: HashSet::new(),
        prune: false,
        required,
        catalogue: Some(dbxport::CatView {
            cat: view.cat,
            els: view.els,
            defaults: view.defaults,
        }),
        ours: Some(&ours),
        stand_ins: &empty,
        donors: Vec::new(),
        strict: false,
        schema_error: true,
        conventions: true,
        bones: None,
        name: name.to_owned(),
        rules: &ctx.rules,
        resolve: Some(&resolve),
    };
    for l in &lods {
        let key = format!("{l}.dbx");
        let p = dbxport::port(&ctx.src.data(&key)?, &tl, &opts(l, HashMap::new())).map_err(|e| pe(l, &e))?;
        let name = ctx.src.entry(&key).map_or_else(|| key.clone(), |e| e.name.clone());
        out.write(&name, p.data);
        partitions.insert(key, p.records.iter().map(record_line).collect::<Vec<_>>().into());
        out.say(format!("  LOD settings {l}"));
    }
    for k in &parts {
        let stem = &k[..k.len() - 4];
        let (original, concrete) = if stem == HUT {
            restore_concrete_reference(ctx, ctx.src.data(k)?)?
        } else {
            (ctx.src.data(k)?, Vec::new())
        };
        match dbxport::port(&original, &t, &opts(stem, required.clone())) {
            Ok(p) => {
                let mut data = p.data;
                let mut rep: Vec<String> = p.records.iter().map(record_line).collect();
                rep.extend(concrete);
                if stem == CARRIER_CRADLE {
                    let cradle;
                    (data, cradle) = carrier_cradle_destructible(data)?;
                    rep.extend(cradle.into_iter().map(|l| format!("carrier cradle: {l}")));
                }
                out.write(k, data);
                partitions.insert(k.clone(), rep.into());
            }
            Err(e) => {
                failed.insert(k.clone(), Value::String(format!("{e}")));
                out.say(format!("  FAILED {k}: {e}"));
            }
        }
    }
    let templates: Vec<Vec<u8>> = HAVOK_TEMPLATES.iter().map(|t| ctx.stock(t)).collect::<Result<_, _>>()?;
    for k in &keys {
        let Some(e) = ctx.src.entry(k) else { continue };
        if !folders.contains(parent(k)) || e.kind.as_deref() != Some("HavokPhysicsData") {
            continue;
        }
        let data = ctx.src.data(k)?;
        for (i, template) in templates.iter().enumerate() {
            match port_havok_461_to_550_pc(&data, &havok.as_context(template)) {
                Ok(b) => {
                    out.write(&e.name, b);
                    physics.push(Value::String(e.name.clone()));
                    break;
                }
                Err(ex) => {
                    let s = ex.to_string();
                    if i == templates.len() - 1 || !s.contains("class names lack") {
                        failed.insert((*k).to_owned(), Value::String(format!("PortError: {s}")));
                        out.say(format!("  FAILED physics {k}: {s}"));
                        break;
                    }
                }
            }
        }
    }
    let mut report = Map::new();
    report.insert("meshes".into(), meshes_rep.clone().into());
    report.insert("physics".into(), physics.clone().into());
    report.insert("partitions".into(), partitions.clone().into());
    // the Python's dict order: `failed` before the part materials (objects.json, round HK-CODE)
    let n_failed = failed.len();
    report.insert("failed".into(), failed.into());
    let pm = part_materials(ctx, out)?;
    report.insert("part_materials".into(), json!(pm));
    if parts.iter().any(|k| k.starts_with(RADAR)) {
        report.insert("radar_dish".into(), radar_dish(ctx, out)?);
    }
    if let Some(flags) = build_flags(ctx, out, &parts)? {
        report.insert("capture_flags".into(), flags);
    }
    let count = |w: &str| {
        partitions
            .values()
            .filter_map(Value::as_array)
            .flatten()
            .filter(|r| r.as_str().is_some_and(|s| s.starts_with(w)))
            .count()
    };
    out.say(format!(
        "{} folders: {} models, {} physics, {} partitions ({} fields added, {} left out, {} substituted, {} nulled, \
         {} instances of a type the templates lack), {} failed",
        folders.len(),
        meshes_rep.len(),
        physics.len(),
        partitions.len(),
        count("added"),
        count("left out"),
        count("substituted"),
        count("nulled"),
        count("type "),
        n_failed
    ));
    Ok(report)
}

/// A `--wake` run: every object into one output with `objects.json` and `twins.json`; a run with failures fails.
///
/// # Errors
/// The build's failure, or any object reported failed.
pub fn build_all(ctx: &Ctx<'_>, havok: &HavokExeData, log: &mut dyn FnMut(&str)) -> Result<Out, Bf1943Error> {
    let mut out = Out::default();
    let blueprints = wake_blueprints(ctx)?;
    log(&format!("{} blueprints", blueprints.len()));
    out.write("twins.json", twins_json().into_bytes());
    let report = build(ctx, havok, &blueprints, &mut out)?;
    for l in &out.log {
        log(l);
    }
    let failed: Vec<String> = report
        .get("failed")
        .and_then(Value::as_object)
        .map_or_else(Vec::new, |m| m.keys().cloned().collect());
    out.write(
        "objects.json",
        super::py_dump_value(&Value::Object(report), 1).into_bytes(),
    );
    if !failed.is_empty() {
        return fail(format!("{} failed: {}", failed.len(), failed.join(", ")));
    }
    Ok(out)
}
