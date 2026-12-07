//! Battlefield 1943's weapons in BFBC2 (Project OPFOR's `bf1943_weapons.py`, step for step): the model, its data
//! and its animations, from the player's BF1943 copy.
//!
//! Per weapon:
//! - **model**: `meshport` - every LOD, the mesh set, the textures; the shader plan for the install step. The K98's
//!   and Springfield's lens (`Weapon_Glass`) is renamed to Vietnam's sniper glass ([`GLASS_NEW`]).
//! - **partitions**: `dbxport` - BF1943's mesh, LOD settings, weapon and firing partitions in BFBC2's schema, each
//!   aligned with the paired BFBC2 donor's; bone ids on BFBC2's skeleton; a reference neither game copy will have
//!   takes the donor's value only for the fields [`STAND_INS`] names, else null. The bolt-action rifles get DICE's
//!   class values from their same-class donor (the M24, [`class_overrides`]); the wrench the power tool's rates
//!   ([`wrench_balance`]). BF1943 Vanilla writes BF1943's own values over these at install (bfo's `era-tags`,
//!   BF43-FIX-05), so this driver stays the rebuild's, byte for byte.
//! - **animations**: [`super::anims`] - the donor's trees cloned with BF1943's animations in place.
//!
//! The donor is the BFBC2 weapon of the same kind; [`WEAPONS`] lists the swaps.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::LazyLock;

use regex::Regex;
use x360_frostbite::dbx;
use x360_frostbite::dbxport::{self, Arena, Id, Options, Ours, SiKey, SiVal};
use x360_frostbite::effectport;
use x360_frostbite::meshdata::{self, Kind};
use x360_frostbite::pyfmt;
use x360_frostbite_shaders::meshport::Porter;

use super::anims::{self, xml};
use super::{Ctx, Out, fail};
use crate::Bf1943Error;

const B: &str = "Objects/Weapons/Handheld/Beach";
const M24: &str = "objects/weapons/handheld/us_sni_m24";
const THOMPSON_LOD: &str = "objects/weapons/handheld/beach/thompson/thompson_lodsettings";

/// One weapon's build (`WEAPONS[name]`).
#[derive(Debug, Clone)]
pub struct Spec {
    /// Its key.
    pub name: &'static str,
    /// The lens rename ([`scope_glass`]).
    pub scope_glass: bool,
    /// BF1943's folder.
    pub folder: String,
    /// The mesh(es).
    pub meshes: Vec<String>,
    /// BF1943 partition (in the folder) -> BFBC2 donor partition (its template), in order.
    pub partitions: Vec<(&'static str, String)>,
    /// The weapon partition(s).
    pub weapons: Vec<&'static str>,
    /// The meshes whose layouts the port may take.
    pub mesh_donors: Vec<String>,
    /// BF1943's animation folder.
    pub anims: Option<String>,
    /// The donor's animation folder.
    pub stock_anims: Option<String>,
    /// stock animation (below `stock_anims`) -> BF1943 animation (below `anims`), in order.
    pub swaps: Vec<(&'static str, &'static str)>,
    /// stock tree -> the new tree, in order.
    pub trees: Vec<(String, String)>,
}

fn s(v: &str) -> String {
    v.to_owned()
}

const BOLT_SWAPS: &[(&str, &str)] = &[
    ("1p/1p_boltaction", "1p/1P_BoltAction"),
    ("1p/1p_deploy", "1p/1P_Deploy"),
    ("1p/1p_fire", "1p/1P_Fire"),
    ("1p/1p_idle1", "1p/1P_Idle1"),
    ("1p/1p_reload", "1p/1P_Reload"),
    ("1p/1p_undeploy", "1p/1P_UnDeploy"),
    ("1p/1p_zoominout", "1p/1P_zoomInOut"),
    ("1p/handsikpose", "1p/HandsIkPose"),
    ("3p/crouchboltaction", "3p/CrouchBoltAction"),
    ("3p/crouchdeploy", "3p/CrouchDeploy"),
    ("3p/crouchreload", "3p/CrouchReload"),
    ("3p/crouchundeploy", "3p/CrouchUnDeploy"),
];
const BOLT_TAIL: &[(&str, &str)] = &[
    ("3p/handsikpose", "3p/HandsIkPose"),
    ("3p/standboltaction", "3p/StandBoltAction"),
    ("3p/standdeploy", "3p/StandDeploy"),
    ("3p/standreload", "3p/StandReload"),
    ("3p/standundeploy", "3p/StandUnDeploy"),
    // the aim poses (AimAnimation; the M24's held the rifle 7 - 11 cm off BF1943's hands in third person)
    (
        "3p/poses_standaim_generatedaimanimation",
        "3p/Poses_StandAim_generatedAimAnimation",
    ),
    (
        "3p/poses_crouchaim_generatedaimanimation",
        "3p/Poses_CrouchAim_generatedAimAnimation",
    ),
];

/// `WEAPONS`, in its order.
#[must_use]
#[allow(clippy::too_many_lines, reason = "the table of `WEAPONS`")]
pub fn weapons() -> Vec<Spec> {
    let mut spring_swaps: Vec<(&str, &str)> = BOLT_SWAPS.to_vec();
    spring_swaps.extend_from_slice(BOLT_TAIL);
    let mut k98_swaps: Vec<(&str, &str)> = BOLT_SWAPS.to_vec();
    k98_swaps.extend_from_slice(&[
        ("3p/deltacrouchfire", "3p/DeltaCrouchFire"),
        ("3p/deltastandfire", "3p/DeltaStandFire"),
    ]);
    k98_swaps.extend_from_slice(BOLT_TAIL);
    vec![
        Spec {
            name: "springfield",
            scope_glass: true,
            folder: format!("{B}/US_Springfield1903"),
            meshes: vec![format!("{B}/US_Springfield1903/Springfield_Mesh")],
            partitions: vec![
                ("springfield_mesh", format!("{M24}/us_sni_m24_mesh")),
                ("us_springfield1903_lodsettings", s(THOMPSON_LOD)),
                ("springfield1903_firing", format!("{M24}/us_sni_m24_firing")),
                ("springfield1903", format!("{M24}/us_sni_m24")),
            ],
            weapons: vec!["springfield1903"],
            mesh_donors: vec![format!("{B}/Thompson/thompson_Mesh")],
            anims: Some(s("Animations/Weapons/Handheld/Beach/US_Springfield")),
            stock_anims: Some(s("animations/weapons/handheld/us_sni_m24")),
            swaps: spring_swaps,
            trees: vec![
                (
                    format!("{M24}/us_sni_m24_animtree_1p"),
                    format!("{B}/US_Springfield1903/Springfield_AnimTree_1P"),
                ),
                (
                    format!("{M24}/us_sni_m24_animtree_3p"),
                    format!("{B}/US_Springfield1903/Springfield_AnimTree_3P"),
                ),
            ],
        },
        // BF1943's Japanese scout rifle (named k98; its model is a Mauser Kar98k)
        Spec {
            name: "k98",
            scope_glass: true,
            folder: format!("{B}/K98"),
            meshes: vec![format!("{B}/K98/K98_Mesh")],
            partitions: vec![
                ("k98_mesh", format!("{M24}/us_sni_m24_mesh")),
                ("k98_lodsettings", s(THOMPSON_LOD)),
                ("k98_firing", format!("{M24}/us_sni_m24_firing")),
                ("k98", format!("{M24}/us_sni_m24")),
            ],
            weapons: vec!["k98"],
            mesh_donors: vec![format!("{B}/Thompson/thompson_Mesh")],
            anims: Some(s("Animations/Weapons/Handheld/Beach/K98")),
            stock_anims: Some(s("animations/weapons/handheld/us_sni_m24")),
            swaps: k98_swaps,
            trees: vec![
                (
                    format!("{M24}/us_sni_m24_animtree_1p"),
                    format!("{B}/K98/K98_AnimTree_1P"),
                ),
                (
                    format!("{M24}/us_sni_m24_animtree_3p"),
                    format!("{B}/K98/K98_AnimTree_3P"),
                ),
            ],
        },
        // BF1943's US bazooka on BFBC2's Japanese one (m18_jap: its trees and firing are BFBC2's own)
        Spec {
            name: "bazooka_us",
            scope_glass: false,
            folder: format!("{B}/M18"),
            meshes: vec![format!("{B}/M18/M18_mesh_Mesh")],
            partitions: vec![
                (
                    "m18_mesh_mesh",
                    s("objects/weapons/handheld/beach/m18/m18_mesh_jap_mesh"),
                ),
                ("m18", s("objects/weapons/handheld/beach/m18/m18_jap")),
            ],
            weapons: vec!["m18"],
            mesh_donors: vec![format!("{B}/M18/M18_mesh_jap_Mesh")],
            anims: None,
            stock_anims: None,
            swaps: Vec::new(),
            trees: Vec::new(),
        },
        // BF1943's US long knife (an M1905) on BFBC2's knife
        Spec {
            name: "longknife",
            scope_glass: false,
            folder: format!("{B}/US_LongKnife_knife"),
            meshes: vec![format!("{B}/US_LongKnife_knife/US_LongKnife_knife_Mesh")],
            partitions: vec![
                (
                    "us_longknife_knife_mesh",
                    s("objects/weapons/handheld/knife/knife_mesh"),
                ),
                ("us_longknife_lodsettings", s(THOMPSON_LOD)),
                ("us_longknife_knife", s("objects/weapons/handheld/knife/knife")),
            ],
            weapons: vec!["us_longknife_knife"],
            mesh_donors: vec![format!("{B}/Jap_ShinGunto_Knife/Jap_ShinGunto_knife_Mesh")],
            anims: Some(s("Animations/Weapons/Handheld/Beach/US_LongKnife_Knife")),
            stock_anims: Some(s("animations/weapons/handheld/knife")),
            swaps: vec![
                ("1p/1p_fire", "1P/1P_Melee1"),
                ("1p/1p_firekill", "1P/1P_Melee1"),
                ("1p/1p_idle1", "1P/1P_Idle1"),
                ("1p/1p_lower", "1P/1P_Lower"),
                ("1p/1p_sneakforwarddelta", "1P/1P_SneakForwardDelta"),
                ("1p/1p_undeploy", "1P/1P_UnDeploy"),
                ("1p/handsikpose", "1P/HandsIkPose"),
                ("3p/crouchdeploy", "3P/CrouchDeploy"),
                ("3p/crouchmelee1", "3P/CrouchMelee1"),
                ("3p/crouchundeploy", "3P/CrouchUnDeploy"),
                ("3p/handsikpose", "3P/HandsIkPose"),
                ("3p/standdeploy", "3P/StandDeploy"),
                ("3p/standmelee1", "3P/StandMelee1"),
                ("3p/standundeploy", "3P/StandUnDeploy"),
            ],
            trees: vec![
                (
                    s("objects/weapons/handheld/knife/knife_animtree1p"),
                    format!("{B}/US_LongKnife_knife/US_LongKnife_AnimTree1p"),
                ),
                (
                    s("objects/weapons/handheld/knife/knife_animtree3p"),
                    format!("{B}/US_LongKnife_knife/US_LongKnife_AnimTree3p"),
                ),
            ],
        },
        // BF1943's wrench (US and Japanese weapons, one model) on BFBC2's power tool
        Spec {
            name: "wrench",
            scope_glass: false,
            folder: format!("{B}/Wrench"),
            meshes: vec![format!("{B}/Wrench/Wrench_Mesh"), format!("{B}/Wrench/Wrench_Mesh3p")],
            partitions: vec![
                ("wrench_mesh", s("objects/weapons/handheld/powertool/powertool_mesh")),
                (
                    "wrench_mesh3p",
                    s("objects/weapons/handheld/powertool/powertool_mesh3p"),
                ),
                ("wrench_lodsettings", s(THOMPSON_LOD)),
                (
                    "wrench_firing",
                    s("objects/weapons/handheld/powertool/powertool_firing"),
                ),
                ("wrench", s("objects/weapons/handheld/powertool/powertool")),
                ("wrench_jap", s("objects/weapons/handheld/powertool/powertool")),
            ],
            weapons: vec!["wrench", "wrench_jap"],
            mesh_donors: vec![
                format!("{B}/Thompson/thompson_Mesh"),
                s("Objects/Weapons/Handheld/PowerTool/PowerTool_Mesh3p"),
            ],
            anims: Some(s("Animations/Weapons/Handheld/Wrench")),
            stock_anims: Some(s("animations/weapons/handheld/powertool")),
            swaps: vec![
                ("1p/1p_deploy", "1P/1p_Deploy"),
                ("1p/1p_fire", "1P/1P_Fire"),
                ("1p/1p_firerelease", "1P/1P_FireRelease"),
                ("1p/1p_firestart", "1P/1P_FireStart"),
                ("1p/1p_idle1", "1P/1P_Idle1"),
                ("1p/1p_lower", "1P/1P_Lower"),
                ("1p/1p_undeploy", "1P/1P_UnDeploy"),
                ("1p/handsikpose", "1P/HandsIKPose"),
                ("3p/crouchdeploy", "3P/CrouchDeploy"),
                ("3p/crouchfire", "3P/CrouchFire"),
                ("3p/crouchfirerelease", "3P/CrouchFireRelease"),
                ("3p/crouchfirestart", "3P/CrouchFireStart"),
                ("3p/crouchundeploy", "3P/CrouchUnDeploy"),
                ("3p/handsikpose", "3P/HandsIkPose"),
                ("3p/standdeploy", "3P/StandDeploy"),
                ("3p/standfire", "3P/StandFire"),
                ("3p/standfirerelease", "3P/StandFireRelease"),
                ("3p/standfirestart", "3P/StandFireStart"),
                ("3p/standundeploy", "3P/StandUnDeploy"),
            ],
            trees: vec![
                (
                    s("objects/weapons/handheld/powertool/powertool_animtree1p"),
                    format!("{B}/Wrench/Wrench_AnimTree1p"),
                ),
                (
                    s("objects/weapons/handheld/powertool/powertool_animtree3p"),
                    format!("{B}/Wrench/Wrench_AnimTree3p"),
                ),
            ],
        },
    ]
}

// ------------------------------------------------------------------------------------------------ the lens

/// BF1943's lens shader name, as the mesh sets of the K98 and Springfield (and their variants) give it.
pub const GLASS_OLD: &[u8] = b"Objects/Weapons/Handheld/Beach/US_Springfield1903/shaders/Weapon_Glass";
/// Vietnam's sniper glass (the M40's): the lens's shader in BFBC2.
pub const GLASS_NEW: &[u8] = b"Objects/Weapons/Handheld/Vietnam/Common/Glass";
/// The level and shader-database entry the install clones for each mesh set that names [`GLASS_NEW`].
pub const GLASS_DONOR: (&str, &str) = (
    "nam_mp_002cq",
    "Objects/Weapons/Handheld/Vietnam/NAM_sni_M40/NAM_sni_M40_Mesh/Objects/Weapons/Handheld/Vietnam/Common/Glass",
);

/// The meshes that inherit the lens (`GLASS_MESHES`).
#[must_use]
pub fn glass_meshes() -> Vec<String> {
    [
        "K98/K98_Mesh",
        "K98_Iron/K98_Iron_Mesh",
        "K98_Bayonet/K98_Bayonet_Mesh",
        "US_Springfield1903/Springfield_Mesh",
        "US_Springfield1903_Iron/Springfield_Iron_Mesh",
        "US_Springfield1903_Bayonet/Springfield_Bayonet_Mesh",
    ]
    .iter()
    .map(|m| format!("{B}/{m}"))
    .collect()
}

/// `scope_glass(data)`: a skinned mesh set with BF1943's lens shader renamed to Vietnam's sniper glass.
///
/// # Errors
/// A mesh set that does not read, or one that names no lens.
pub fn scope_glass(data: &[u8]) -> Result<Vec<u8>, Bf1943Error> {
    let mut ms = meshdata::parse_set(data, Kind::Skinned, false, Some(false))
        .map_err(|e| Bf1943Error::Pipeline(format!("scope glass: {e:?}")))?;
    let mut n = 0;
    for l in &mut ms.lods {
        for (_, shaders) in &mut l.sets {
            for x in shaders.iter_mut() {
                if x.as_slice() == GLASS_OLD {
                    n += 1;
                    *x = GLASS_NEW.to_vec();
                }
            }
        }
    }
    if n == 0 {
        return fail("scope glass: the mesh set names no Weapon_Glass");
    }
    meshdata::write_set(&ms, Kind::Skinned).map_err(|e| Bf1943Error::Pipeline(format!("scope glass: {e:?}")))
}

/// `write_glass_list()`: `shaders_bf1943_glass.json` (Python's `json.dump(..., indent=1)`).
#[must_use]
pub fn glass_list() -> String {
    let (lv, donor) = GLASS_DONOR;
    let new = String::from_utf8_lossy(GLASS_NEW);
    let mut o = String::from("{\n \"entries\": [\n");
    let ms = glass_meshes();
    for (i, m) in ms.iter().enumerate() {
        let _ = write!(
            o,
            "  {{\n   \"donor_level\": \"{lv}\",\n   \"donor\": \"{donor}\",\n   \"new\": \"{m}/{new}\",\n   \"textures\": {{}}\n  }}{}\n",
            if i + 1 < ms.len() { "," } else { "" }
        );
    }
    o.push_str(" ],\n \"parts\": []\n}");
    // the Python wrote it in text mode on Windows
    o.replace('\n', "\r\n")
}

/// A weapon's work report (`<name>.json`, beside the files; read by the later builds, never installed): each mesh's
/// shader plan and each partition's port records.
#[derive(Debug, Default, Clone)]
pub struct Report {
    /// mesh -> its plan (`meshport`'s `plan`).
    pub shader_plans: serde_json::Map<String, serde_json::Value>,
    /// partition -> its report lines (the port's, then the class values').
    pub dbxport: serde_json::Map<String, serde_json::Value>,
}

impl Report {
    /// The report as JSON.
    #[must_use]
    pub fn json(&self) -> String {
        let v = serde_json::json!({"shader_plans": self.shader_plans, "dbxport": self.dbxport});
        serde_json::to_string_pretty(&v).unwrap_or_default()
    }
}

/// `r['plan']` of a mesh port, as the later builds read it.
#[must_use]
pub fn plan_json(mesh: &str, r: &x360_frostbite_shaders::meshport::Ported) -> serde_json::Value {
    let mut parts = serde_json::Map::new();
    for (part, how, donor) in &r.plan_parts {
        let mut p = serde_json::Map::new();
        p.insert("layout".into(), how.clone().into());
        p.insert(
            "donor".into(),
            donor
                .as_ref()
                .map_or(serde_json::Value::Null, |(m, f)| serde_json::json!([m, f])),
        );
        parts.insert(part.clone(), p.into());
    }
    let renamed: serde_json::Map<String, serde_json::Value> =
        r.renamed.iter().map(|(a, b)| (a.clone(), b.clone().into())).collect();
    // plan['textures'] = sorted(textures): the names in code-point order
    let mut textures: Vec<&String> = r.textures.iter().map(|(n, _)| n).collect();
    textures.sort();
    serde_json::json!({
        "mesh": mesh,
        "kind": r.kind,
        "skinned_to_soldier": r.soldier,
        "parts": parts,
        "materials": r.materials,
        "textures": textures,
        "renamed": renamed,
    })
}

// ------------------------------------------------------------------------------------------------ class values

/// A (instance type, field path) the bolt-action rifles take from their same-class donor.
type Field = (&'static str, &'static str);

/// DICE's class values for the bolt-action rifles' firing (`CLASS_FIRING`).
const CLASS_FIRING: &[Field] = &[
    ("BulletEntityData", "StartDamage"),
    ("BulletEntityData", "EndDamage"),
    ("BulletEntityData", "DamageFalloffStartDistance"),
    ("BulletEntityData", "DamageFalloffEndDistance"),
    ("FiringFunctionData", "Shot.InitialSpeed"),
    ("FiringFunctionData", "Ammo.NumberOfMagazines"),
    ("FiringFunctionData", "Ammo.AmmoPickupMinAmount"),
    ("FiringFunctionData", "Ammo.AmmoPickupMaxAmount"),
    ("FiringFunctionData", "FireLogic.Recoil"),
    ("GunSwayData", "Stand.NoZoom.Recoil"),
    ("GunSwayData", "Stand.Zoom.Recoil"),
    ("GunSwayData", "Crouch.NoZoom.Recoil"),
    ("GunSwayData", "Crouch.Zoom.Recoil"),
    ("GunSwayData", "Prone.NoZoom.Recoil"),
    ("GunSwayData", "Prone.Zoom.Recoil"),
    ("GunSwayData", "DeviationScaleFactorNoZoom"),
    ("GunSwayData", "SuppressionModifier"),
];
/// DICE's class values for the bolt-action rifles' weapon (`CLASS_WEAPON`).
const CLASS_WEAPON: &[Field] = &[
    ("SoldierAimingSimulationData", "StandPose.AimSteadiness"),
    ("SoldierAimingSimulationData", "CrouchPose.AimSteadiness"),
    ("SoldierAimingSimulationData", "PronePose.AimSteadiness"),
    ("SoldierWeaponData", "WeaponStates[].AlwaysAimHead"),
    ("ZoomLevelData[]", "RecoilMultiplier"),
    ("ZoomLevelData[]", "RecoilFovMultiplier"),
    ("ZoomLevelData[]", "SwayPitchMultiplier"),
];

fn class_overrides_of(bf: &str) -> Option<&'static [Field]> {
    match bf {
        "k98_firing" | "springfield1903_firing" => Some(CLASS_FIRING),
        "k98" | "springfield1903" => Some(CLASS_WEAPON),
        _ => None,
    }
}

/// A parsed partition as an arena (`dbx.parse`): the arena and its partition node.
fn parse(data: &[u8], what: &str) -> Result<(Arena, Id), Bf1943Error> {
    let t = dbx::parse_tree(data).map_err(|e| Bf1943Error::Pipeline(format!("{what}: {e}")))?;
    let a = Arena::from_tree(&t);
    let Some(&p) = a.roots.first() else {
        return fail(format!("{what}: no partition"));
    };
    Ok((a, p))
}

fn child(a: &Arena, id: Id, name: &str) -> Option<Id> {
    a.kids(id).iter().copied().find(|&c| a.attr(c, "name") == Some(name))
}

fn instances_of(a: &Arena, p: Id, typ: &str) -> Vec<Id> {
    let suffix = format!(".{typ}");
    a.kids(p)
        .iter()
        .copied()
        .filter(|&i| a.attr(i, "type").unwrap_or("").ends_with(&suffix))
        .collect()
}

/// Python's element equality (`dbx.Element` is a dataclass): tag, kind, attributes, text, raw, children.
#[allow(clippy::many_single_char_names, reason = "the Python reference's names")]
fn same(a: &Arena, x: Id, b: &Arena, y: Id) -> bool {
    let (n, m) = (a.n(x), b.n(y));
    n.kind == m.kind
        && a.s(n.tag) == b.s(m.tag)
        && a.s(n.text) == b.s(m.text)
        && n.raw == m.raw
        && n.attrs.len() == m.attrs.len()
        && n.attrs
            .iter()
            .zip(&m.attrs)
            .all(|(p, q)| a.s(p.0) == b.s(q.0) && a.s(p.1) == b.s(q.1))
        && n.children.len() == m.children.len()
        && n.children.iter().zip(&m.children).all(|(&c, &d)| same(a, c, b, d))
}

/// `dbx.value(e)` for the report (`'...'` for a container).
fn shown(a: &Arena, id: Id) -> String {
    if a.n(id).kind == dbx::CONTAINER {
        return "...".to_owned();
    }
    dbxport::rules::value(a, id).unwrap_or_default()
}

/// `_zoom_levels(f)`: the partition's `ZoomLevelData` instances in the order its `ZoomLevels` array names them.
#[allow(clippy::many_single_char_names, reason = "the Python reference's names")]
fn zoom_levels(a: &Arena, p: Id, what: &str) -> Result<Vec<Id>, Bf1943Error> {
    let Some(sim) = instances_of(a, p, "SoldierAimingSimulationData").first().copied() else {
        return fail(format!("{what}: no SoldierAimingSimulationData"));
    };
    let by: HashMap<String, Id> = a
        .kids(p)
        .iter()
        .map(|&i| (a.attr(i, "guid").unwrap_or("").to_lowercase(), i))
        .collect();
    let Some(z) = child(a, sim, "ZoomLevels") else {
        return fail(format!("{what}: no ZoomLevels"));
    };
    let mut out = Vec::new();
    for &c in a.kids(z) {
        let r = a.attr(c, "ref").unwrap_or("");
        let g = r.rsplit('/').next().unwrap_or("").to_lowercase();
        let Some(&i) = by.get(&g) else {
            return fail(format!("{what}: zoom level {g} is no instance (KeyError)"));
        };
        out.push(i);
    }
    Ok(out)
}

/// One change: (path, old, new).
pub type Change = (String, String, String);

#[allow(clippy::too_many_arguments, reason = "put()'s recursion state")]
fn put(
    mine: &mut Arena,
    m: Id,
    theirs: &Arena,
    t: Id,
    steps: &[&str],
    path: &str,
    done: &mut Vec<Change>,
) -> Result<(), Bf1943Error> {
    let Some((&name, rest)) = steps.split_first() else {
        return Ok(());
    };
    if let Some(arr) = name.strip_suffix("[]") {
        let (Some(a), Some(b)) = (child(mine, m, arr), child(theirs, t, arr)) else {
            return fail(format!("class override {path}.{arr}: no array"));
        };
        let items: Vec<Id> = mine.kids(a).to_vec();
        let theirs_items = theirs.kids(b).to_vec();
        for (k, item) in items.into_iter().enumerate() {
            let Some(&ti) = theirs_items.get(k.min(theirs_items.len().saturating_sub(1))) else {
                return fail(format!("class override {path}.{arr}: the donor's array is empty"));
            };
            put(mine, item, theirs, ti, rest, &format!("{path}.{arr}[{k}]"), done)?;
        }
        return Ok(());
    }
    let (mc, tc) = (child(mine, m, name), child(theirs, t, name));
    let (Some(mc), Some(tc)) = (mc, tc) else {
        return fail(format!(
            "class override {path}.{name}: not in {}",
            if mc.is_none() { "ours" } else { "the donor" }
        ));
    };
    if !rest.is_empty() {
        return put(mine, mc, theirs, tc, rest, &format!("{path}.{name}"), done);
    }
    if mine.n(mc).kind != theirs.n(tc).kind || mine.s(mine.n(mc).tag) != theirs.s(theirs.n(tc).tag) {
        return fail(format!("class override {path}.{name}: not the donor's shape"));
    }
    if !same(mine, mc, theirs, tc) {
        let old = shown(mine, mc);
        let new = shown(theirs, tc);
        let copy = mine.import(theirs, tc);
        // `mine.children.index(m)`: the first child equal to it (itself: child() found the first of its name)
        let kids = mine.kids(m).to_vec();
        let at = kids.iter().position(|&k| same(mine, k, mine, mc)).unwrap_or(0);
        if let Some(n) = mine.m(m)
            && let Some(slot) = n.children.get_mut(at)
        {
            *slot = copy;
        }
        done.push((format!("{path}.{name}"), old, new));
    }
    Ok(())
}

/// `class_overrides(data, donor, fields)`: a ported partition with each (instance type, field path) set to the
/// donor's value (a step `X[]` walks every item of array X, the donor's item of the same index, else its last;
/// `ZoomLevelData[]` pairs the zoom levels in their `ZoomLevels` order). Returns the bytes and the changes.
///
/// # Errors
/// A field or instance not found as the rule expects.
pub fn class_overrides(data: &[u8], donor: &[u8], fields: &[Field]) -> Result<(Vec<u8>, Vec<Change>), Bf1943Error> {
    let (mut f, fp) = parse(data, "class override")?;
    let (d, dp) = parse(donor, "class override donor")?;
    let mut done = Vec::new();
    for &(typ, fpath) in fields {
        let pairs: Vec<(Id, Id)> = if typ == "ZoomLevelData[]" {
            let (mine, theirs) = (zoom_levels(&f, fp, "ours")?, zoom_levels(&d, dp, "donor")?);
            if mine.len() != theirs.len() {
                return fail("class override: the zoom levels differ in number from the donor's");
            }
            mine.into_iter().zip(theirs).collect()
        } else {
            let (mine, theirs) = (instances_of(&f, fp, typ), instances_of(&d, dp, typ));
            if mine.len() != 1 || theirs.len() != 1 {
                return fail(format!(
                    "class override {typ}: {} instance(s) here, {} in the donor",
                    mine.len(),
                    theirs.len()
                ));
            }
            mine.into_iter().zip(theirs).collect()
        };
        let steps: Vec<&str> = fpath.split('.').collect();
        for (k, (m, t)) in pairs.into_iter().enumerate() {
            put(
                &mut f,
                m,
                &d,
                t,
                &steps,
                &typ.replace("[]", &format!("[{k}]")),
                &mut done,
            )?;
        }
    }
    let roots = f.roots.clone();
    let Some(b) = f.write(&roots) else {
        return fail("class override: the writer refused the partition");
    };
    Ok((b, done))
}

/// The power tool's firing: the wrench's donor of rates.
const WRENCH_DONOR: &str = "objects/weapons/handheld/powertool/powertool_firing";

fn single_float(a: &Arena, id: Id, what: &str) -> Result<f64, Bf1943Error> {
    let raw = &a.n(id).raw;
    let (size, vals) = dbxport::rules::numbers(raw).map_err(|_| Bf1943Error::Pipeline(format!("wrench: {what}")))?;
    let v = vals.first().filter(|_| size == 4).copied();
    let Some(v) = v.and_then(|v| <[u8; 4]>::try_from(v).ok()) else {
        return fail(format!("wrench: {what} is no float"));
    };
    Ok(f64::from(f32::from_be_bytes(v)))
}

/// `wrench_balance(data, donor)`: the ported wrench firing on the power tool's per-second damage and heat (per hit:
/// the power tool's values times its hits per swing). Returns the bytes and the changes.
///
/// # Errors
/// A field not found as the rule expects.
pub fn wrench_balance(data: &[u8], donor: &[u8]) -> Result<(Vec<u8>, Vec<Change>), Bf1943Error> {
    let (mut f, fp) = parse(data, "wrench")?;
    let (d, dp) = parse(donor, "power tool")?;
    let inst = |a: &Arena, p: Id, t: &str| -> Result<Id, Bf1943Error> {
        instances_of(a, p, t)
            .first()
            .copied()
            .map_or_else(|| fail(format!("wrench: no {t}")), Ok)
    };
    let walk = |a: &Arena, mut id: Id, path: &str| -> Result<Id, Bf1943Error> {
        for step in path.split('.') {
            id = child(a, id, step).map_or_else(|| fail(format!("wrench: no {path}")), Ok)?;
        }
        Ok(id)
    };
    let rate = single_float(
        &f,
        walk(&f, inst(&f, fp, "FiringFunctionData")?, "FireLogic.RateOfFire")?,
        "RateOfFire",
    )?;
    let drate = single_float(
        &d,
        walk(&d, inst(&d, dp, "FiringFunctionData")?, "FireLogic.RateOfFire")?,
        "RateOfFire",
    )?;
    let scale = drate / rate;
    let mut done = Vec::new();
    for (t, path, s) in [
        ("BulletEntityData", "StartDamage", scale),
        ("BulletEntityData", "EndDamage", scale),
        ("FiringFunctionData", "OverHeat.HeatPerBullet", scale),
        ("FiringFunctionData", "OverHeat.HeatDropPerSecond", 1.0),
        ("FiringFunctionData", "OverHeat.OverHeatPenaltyTime", 1.0),
        ("FiringFunctionData", "OverHeat.OverHeatThreshold", 1.0),
    ] {
        let m = walk(&f, inst(&f, fp, t)?, path)?;
        let tt = walk(&d, inst(&d, dp, t)?, path)?;
        let old = single_float(&f, m, path)?;
        let new = single_float(&d, tt, path)? * s;
        if let Some(n) = f.m(m) {
            let k = n.raw.len().saturating_sub(4);
            #[allow(clippy::cast_possible_truncation, reason = "struct.pack('>f', v)")]
            n.raw.splice(k.., (new as f32).to_be_bytes());
        }
        done.push((
            format!("{t}.{path}"),
            format!("{old:?}"),
            format!("{:?}", pyfmt::round_to(new, 6)),
        ));
    }
    let roots = f.roots.clone();
    let Some(b) = f.write(&roots) else {
        return fail("wrench: the writer refused the partition");
    };
    Ok((b, done))
}

// ------------------------------------------------------------------------------------------------ the build

/// The fields a BF1943 reference that will not resolve takes from the donor (`STAND_INS`: the substitutions the WW2
/// audit found right for the weapons).
pub const STAND_INS: &[&str] = &[
    "AnimTree1p",
    "AnimTree3p",
    "Persistence",
    "LodSettings",
    "HaloAimer",
    "Effect",
    "FireSoundEffect",
    "TrailEffect",
    "RepairSound",
];

static WEAPON_ASSET: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"ref="([^"]+)" name="WeaponAsset""#).ok());

/// `build(ix, src, imp, name, spec, work)`: one weapon's files into `out`; returns the shader plans' parts (per mesh)
/// for the report.
///
/// # Errors
/// Any step's failure (the Python's `SystemExit`).
#[allow(clippy::too_many_lines, reason = "bf1943_weapons.build, step for step")]
pub fn build(ctx: &Ctx<'_>, spec: &Spec, out: &mut Out) -> Result<Report, Bf1943Error> {
    let folder = spec.folder.to_lowercase();
    let mut report = Report::default();
    // model(s)
    {
        let mut port = Porter::new(ctx.src, ctx.ix);
        for mesh in &spec.meshes {
            let r = port
                .port_full(mesh, false, &spec.mesh_donors, &[])
                .map_err(|e| Bf1943Error::Pipeline(format!("{mesh}: {e}")))?;
            for (lod, b) in r.lods.iter().enumerate() {
                out.write(&format!("{mesh}_lod{lod}_data.res"), b.clone());
            }
            let set = if spec.scope_glass {
                scope_glass(&r.meshset)?
            } else {
                r.meshset.clone()
            };
            out.write(&format!("{mesh}.res"), set);
            for (t, b) in &r.textures {
                out.write(t, b.clone());
            }
            report.shader_plans.insert(mesh.clone(), plan_json(mesh, &r));
            out.say(format!(
                "  model {}: {} LODs, {} textures",
                mesh.rsplit('/').next().unwrap_or(""),
                r.lods.len(),
                r.textures.len()
            ));
        }
    }
    // animations and trees
    let mut trees: Vec<(String, String)> = Vec::new();
    if let (Some(anims_dir), Some(stock)) = (&spec.anims, &spec.stock_anims)
        && !spec.swaps.is_empty()
    {
        let pairs: Vec<(String, String)> = spec
            .swaps
            .iter()
            .map(|(k, v)| (format!("{stock}/{k}"), format!("{anims_dir}/{v}")))
            .collect();
        let swaps = anims::convert_pairs(ctx, out, &pairs)?;
        trees = anims::clone_trees(ctx, out, &spec.trees, &swaps)?;
    }
    // partitions
    let ported: HashSet<String> = spec.partitions.iter().map(|(p, _)| format!("{folder}/{p}")).collect();
    let resolve = |part: &str| -> Result<bool, dbxport::Fail> {
        let p = part.to_lowercase();
        Ok(ported.contains(&p)
            || ctx.fx.contains(&p)
            || ctx.ix.contains(&format!("{p}.dbx"))
            || p.contains("/shaders/"))
    };
    let mut ours: Ours = Ours::new();
    for (p, _) in &spec.partitions {
        let p = format!("{folder}/{p}");
        let d = ctx.src.data(&format!("{p}.dbx"))?;
        ours.insert(
            p.clone(),
            effectport::guids_of(&d).map_err(|e| Bf1943Error::Pipeline(format!("{p}: {e}")))?,
        );
    }
    let stand_ins: HashMap<SiKey, SiVal> = STAND_INS
        .iter()
        .map(|f| (SiKey::Field((*f).to_owned(), "*".to_owned()), SiVal::Template))
        .collect();
    let view = ctx.cat.port_view(ctx.defaults());
    for (bf, donor) in &spec.partitions {
        let t = effectport::build_templates(
            vec![(donor.clone(), ctx.game_read(&format!("{donor}.dbx")))],
            &ctx.rules,
        )
        .map_err(|e| Bf1943Error::Pipeline(format!("{donor}: {e}")))?;
        let name = format!("{folder}/{bf}");
        let o = Options {
            drop_untemplated: true,
            drop_types: HashSet::new(),
            prune: false,
            required: HashMap::new(),
            catalogue: Some(dbxport::CatView {
                cat: view.cat,
                els: view.els,
                defaults: view.defaults,
            }),
            ours: Some(&ours),
            stand_ins: &stand_ins,
            donors: vec![donor.to_lowercase()],
            strict: false,
            schema_error: true,
            conventions: true,
            bones: Some(&ctx.bones),
            name: name.clone(),
            rules: &ctx.rules,
            resolve: Some(&resolve),
        };
        let data = ctx.src.data(&format!("{name}.dbx"))?;
        let p = dbxport::port(&data, &t, &o).map_err(|e| Bf1943Error::Pipeline(format!("{name}: {e}")))?;
        let (mut bytes, rec) = (p.data, p.records);
        let mut changes = Vec::new();
        if let Some(fields) = class_overrides_of(bf) {
            (bytes, changes) = class_overrides(&bytes, &ctx.stock(&format!("{donor}.dbx"))?, fields)?;
        } else if *bf == "wrench_firing" {
            (bytes, changes) = wrench_balance(&bytes, &ctx.stock(&format!("{WRENCH_DONOR}.dbx"))?)?;
        }
        out.write(&format!("{name}.dbx"), bytes);
        let mut lines: Vec<serde_json::Value> = rec
            .iter()
            .map(|r| {
                effectport::Record {
                    path: r.path.clone(),
                    action: r.action.to_owned(),
                    old: r.old.clone(),
                    new: r.new.clone(),
                    source: r.source.clone(),
                    step: r.step.clone(),
                    note: r.note.clone(),
                    ..effectport::Record::default()
                }
                .line()
                .into()
            })
            .collect();
        lines.extend(
            changes
                .iter()
                .map(|(p, o, n)| format!("class {p}: {o} -> {n} (DICE's class value)").into()),
        );
        report.dbxport.insert((*bf).to_owned(), lines.into());
        let count = |a: &str| rec.iter().filter(|r| r.action.starts_with(a)).count();
        out.say(format!(
            "  {bf}: ported on {} ({} fields added, {} left out, {} substituted, {} class values)",
            donor.rsplit('/').next().unwrap_or(""),
            count("added"),
            count("left"),
            count("substituted"),
            changes.len()
        ));
    }
    // the weapon(s): the donor's trees -> the cloned ones; the donor's specialization models -> none
    for weapon in &spec.weapons {
        let key = format!("{folder}/{weapon}.dbx");
        let Some(wpn) = out.get(&key).cloned() else {
            return fail(format!("{key}: not written"));
        };
        let x = xml(&wpn, &key)?;
        let mut cmds: Vec<String> = trees
            .iter()
            .filter(|(k, _)| x.contains(k.as_str()))
            .map(|(k, v)| format!("replace={k}|{v}"))
            .collect();
        let mut assets: Vec<String> = WEAPON_ASSET.as_ref().map_or_else(Vec::new, |r| {
            r.captures_iter(&x)
                .filter_map(|c| c.get(1))
                .map(|m| m.as_str().to_owned())
                .collect()
        });
        assets.sort();
        assets.dedup();
        cmds.extend(
            assets
                .into_iter()
                .filter(|r| r != "null" && !r.starts_with(&format!("{folder}/")))
                .map(|r| format!("replace={r}|null")),
        );
        if !cmds.is_empty() {
            let d = anims::dbxedit_run(&wpn, &cmds, &key)?;
            out.write(&key, d);
        }
        let y = out.get(&key).map(|d| xml(d, &key)).transpose()?.unwrap_or_default();
        let missing: Vec<&String> = trees
            .iter()
            .map(|(_, v)| v)
            .filter(|v| !y.contains(v.as_str()))
            .collect();
        out.say(format!(
            "  weapon {weapon}: anim trees {}",
            if missing.is_empty() {
                "ours".to_owned()
            } else {
                format!("NOT ALL OURS: {missing:?}")
            }
        ));
    }
    Ok(report)
}

/// `main()` without arguments: every weapon of [`weapons`], then the lens list.
///
/// # Errors
/// Any weapon's failure.
pub fn build_all(ctx: &Ctx<'_>, only: &[String], log: &mut dyn FnMut(&str)) -> Result<Out, Bf1943Error> {
    let mut out = Out::default();
    for spec in weapons() {
        if !only.is_empty() && !only.iter().any(|o| o == spec.name) {
            continue;
        }
        log(spec.name);
        let mut one = Out::default();
        let report = build(ctx, &spec, &mut one)?;
        for l in &one.log {
            log(l);
        }
        out.files.extend(one.files);
        out.log.extend(one.log);
        out.write(&format!("{}.json", spec.name), report.json().into_bytes());
    }
    out.write("shaders_bf1943_glass.json", glass_list().into_bytes());
    Ok(out)
}
