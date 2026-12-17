//! `bf1943_vehicles.py`: Battlefield 1943's vehicles in BFBC2 - models, physics and data.
//!
//! Per vehicle ([`vehicles`]): its models through the mesh porter (every LOD of each mesh, textures, shader plans), its
//! physics through the Havok port (4.6.1 -> BFBC2's 5.5.0), its partitions through `dbxport` - each instance aligned
//! with its template: DICE's own version of the instance where BFBC2 ships it, else an instance of its type in the
//! partition's paired donor ([`DONORS`]), else the pool's, by role; a field referring to a partition neither game
//! will have takes the donor's value only where the stand-ins say so. Then the Python's fixes, each its own function
//! here: the seats' BFBC2 controls, the Bofors' source firing and native arming, the LCVP's standstill sleep, the PC
//! hint labels, the pilots' free-look camera, the horns as BFBC2 horn weapons, the Chi-Ha's name, the bombers' HUD
//! type, the planes' part materials, the seat trees BFBC2 lacks (cloned with BF1943's animations) and the .30 cal's
//! controls and report.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use frostbite_core::dbx::{Body, DbxFile, NUMBERS, TEXT};
use serde_json::{Map, Value, json};
use x360_frostbite::bfbc1::{HavokExeData, port_havok_461_to_550_pc};
use x360_frostbite::dbxport::{self, Options, Ours, SiKey, SiVal};
use x360_frostbite::effectport::{self, PortContext, Schema, Stock as _};
use x360_frostbite::physmat;
use x360_frostbite_shaders::meshport::Porter;

use super::tree::{self, At};
use super::weapons::plan_json;
use super::{Ctx, Out, StockIx, anims, fail};
use crate::Bf1943Error;

const V: &str = "objects/vehicles/beach";
const VIET: &str = "objects/vehicles/vietnam";
const AOO: &str = "objects/weapons/projectiles";

/// `HAVOK_TEMPLATE`: the PC 5.5.0 physics the Havok port takes its class names and layouts from.
pub const HAVOK_TEMPLATE: &str = "objects/vehicles/beach/kurogane/kurogane_mesh_havok.res";

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| (*x).to_owned()).collect()
}

fn jeep() -> Vec<String> {
    vec![
        format!("{VIET}/m151a1/m151a1"),
        format!("{V}/kurogane/kurogane"),
        "objects/vehicles/land/humvee/humvee".into(),
    ]
}

fn tank() -> Vec<String> {
    vec![
        format!("{V}/type97-chiha/type97-chiha"),
        format!("{VIET}/m48pattontank/m48"),
    ]
}

fn boat() -> Vec<String> {
    vec![format!("{VIET}/pbr_mkii/pbr_mkii")]
}

fn plane() -> Vec<String> {
    vec![
        format!("{V}/us_corsair/corsair"),
        format!("{V}/jap_zero_fighter/zero_fighter"),
    ]
}

fn common() -> Vec<String> {
    vec![
        format!("{V}/kurogane/kurogane_wreck"),
        format!("{V}/kurogane/kurogane_mesh_mesh"),
        format!("{V}/kurogane/kurogane_mesh_havok"),
        format!("{V}/type97-chiha/chiha_mb_mesh"),
        format!("{V}/type97-chiha/chiha_tracks_mesh"),
        "systems/mesh/defaultmeshlodsettings".into(),
        "objects/weapons/handheld/beach/thompson/thompson_lodsettings".into(),
        // last: BFBC2 partitions holding the types the vehicles above lack (only those types are taken from them)
        "characters/skeletons/ske01".into(),
        "objects/vehicles/sea/lcrs/lcrs".into(),
        "objects/vehicles/air/ah60/ah60".into(),
        "objects/vehicles/air/uav/uav".into(),
        "objects/vehicles/air/mi24/mi24_transport_adv_helirail".into(),
    ]
}

fn cat(parts: &[Vec<String>]) -> Vec<String> {
    parts.concat()
}

/// A vehicle of `VEHICLES`.
#[allow(clippy::struct_excessive_bools, reason = "the Python spec's switches")]
#[derive(Debug, Clone, Default)]
pub struct Spec {
    /// The key (`willys`, ...).
    pub name: String,
    /// `folder`.
    pub folder: String,
    /// `pool`: the template partitions.
    pub pool: Vec<String>,
    /// `meshes`.
    pub meshes: Vec<String>,
    /// `only`: the partitions / resources of the folder ported (all when `None`).
    pub only: Option<Vec<String>>,
    /// `horn_weapon`: the partition whose `CarHornComponentData` becomes the M151-style horn weapon.
    pub horn_weapon: Option<String>,
    /// `horn_input`: the horn firing's `FireInputAction`.
    pub horn_input: Option<String>,
    /// `vehicle_name`.
    pub vehicle_name: Option<String>,
    /// `seat_input == 'tank'`.
    pub tank_seats: bool,
    /// `extra_parts`: partitions of the vehicle kept elsewhere.
    pub extra_parts: Vec<String>,
    /// `effects`: BF1943 effects the vehicle's data names.
    pub effects: Vec<String>,
    /// `carrier_release_awake`.
    pub carrier_release_awake: bool,
    /// `native_projectile_arming`.
    pub native_projectile_arming: bool,
    /// `source_firing_fidelity`.
    pub source_firing_fidelity: bool,
    /// `seat_swaps`: (stock animation, BF1943 animation), in order.
    pub seat_swaps: Vec<(String, String)>,
    /// `seat_trees`: (stock tree, new tree), in order.
    pub seat_trees: Vec<(String, String)>,
    /// `physics`: the plane's `HavokAsset` partition (DICE's physics on BF1943's part materials).
    pub physics: Option<String>,
}

#[allow(clippy::unnecessary_wraps, reason = "an optional field of the table")]
fn opt(v: &str) -> Option<String> {
    Some(v.to_owned())
}

/// `VEHICLES`, in its order.
#[must_use]
#[allow(clippy::too_many_lines, reason = "the table of `VEHICLES`")]
pub fn vehicles() -> Vec<Spec> {
    let swap = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    vec![
        Spec {
            name: "willys".into(),
            folder: format!("{V}/willys-mb"),
            pool: cat(&[jeep(), common()]),
            horn_weapon: opt("willys-mb"),
            meshes: s(&["Objects/Vehicles/Beach/Willys-MB/Willys-MB_Mesh"]),
            ..Spec::default()
        },
        Spec {
            name: "kurogane".into(),
            folder: format!("{V}/kurogane"),
            pool: cat(&[jeep(), common()]),
            only: Some(s(&["kurogane"])),
            horn_weapon: opt("kurogane"),
            ..Spec::default()
        },
        Spec {
            name: "chiha".into(),
            folder: format!("{V}/type97-chiha"),
            pool: cat(&[tank(), jeep(), common()]),
            only: Some(s(&["type97-chiha", "type97-chiha_cannon_firing"])),
            tank_seats: true,
            horn_weapon: opt("type97-chiha"),
            horn_input: opt("EiaDynamicGadget1"),
            vehicle_name: opt("Chi-Ha"),
            ..Spec::default()
        },
        Spec {
            name: "sherman".into(),
            folder: format!("{V}/m4-sherman"),
            pool: cat(&[
                tank(),
                jeep(),
                vec![format!("{V}/cockpits/tankcockpit_jp_mesh")],
                common(),
            ]),
            meshes: s(&[
                "Objects/Vehicles/Beach/M4-Sherman/US_ShermanM4_tank_Mesh",
                "Objects/Vehicles/Beach/M4-Sherman/US_ShermanM4_Tracks_mesh",
                "Objects/Vehicles/Beach/Cockpits/TankCockpit_US_Mesh",
            ]),
            extra_parts: vec![format!("{V}/cockpits/tankcockpit_us_mesh")],
            effects: s(&["effects/detonations/detonation/effect_detonation_l_01"]),
            tank_seats: true,
            horn_weapon: opt("m4-sherman"),
            horn_input: opt("EiaDynamicGadget1"),
            ..Spec::default()
        },
        Spec {
            name: "lcvp".into(),
            folder: format!("{V}/lcvp-landingcraft"),
            pool: cat(&[boat(), jeep(), common()]),
            carrier_release_awake: true,
            horn_weapon: opt("lcvp-landingcraft"),
            meshes: s(&["Objects/Vehicles/Beach/LCVP-LandingCraft/gen_Landingcraft_Mesh"]),
            seat_swaps: vec![
                swap(
                    "animations/vehicles/sea/pbl/3p/drivingpose",
                    "Animations/Vehicles/Sea/Beach/Landingcraft/DrivingPose",
                ),
                swap(
                    "animations/vehicles/sea/pbl/3p/driverleaning",
                    "Animations/Vehicles/Sea/Beach/Landingcraft/DriverLeaning",
                ),
            ],
            seat_trees: vec![swap(
                &format!("{VIET}/pbr_mkii/pbr_mkii_driveranimtree"),
                "Objects/Vehicles/Beach/LCVP-LandingCraft/LandingCraft_Driver_AnimTree_PC",
            )],
            ..Spec::default()
        },
        Spec {
            name: "b25".into(),
            folder: format!("{V}/mitchell_bomber"),
            pool: cat(&[plane(), jeep(), common()]),
            meshes: s(&["Objects/Vehicles/Beach/Mitchell_bomber/Mitchell_bomber_mesh_Mesh"]),
            ..Spec::default()
        },
        Spec {
            name: "ki21".into(),
            folder: format!("{V}/sally_bomber"),
            pool: cat(&[plane(), jeep(), common()]),
            meshes: s(&["Objects/Vehicles/Beach/Sally_Bomber/Sally_bomber_Mesh"]),
            ..Spec::default()
        },
        Spec {
            name: "hmg30_tripod".into(),
            folder: format!("{V}/stationary_hmg_30cal"),
            only: Some(s(&["30cal_tripod"])),
            pool: cat(&[vec![format!("{V}/stationary_hmg_30cal/30cal_window")], common()]),
            ..Spec::default()
        },
        Spec {
            name: "zero".into(),
            folder: format!("{V}/jap_zero_fighter"),
            pool: cat(&[
                vec![
                    format!("{V}/jap_zero_fighter/zero_fighter"),
                    format!("{V}/jap_zero_fighter/zero_firing"),
                    format!("{V}/jap_zero_fighter/zero_bombs_firing"),
                ],
                plane(),
                common(),
            ]),
            only: Some(s(&[
                "zero_fighter",
                "zero_firing",
                "zero_firing_1pcamera",
                "zero_firing_left",
                "zero_firing_sound",
                "zero_bombs_firing",
            ])),
            seat_swaps: vec![swap(
                "animations/vehicles/air/mi24/passenger1idle",
                "Animations/Vehicles/Air/Beach/Jap_Zero_Fighter/3p/Passenger1Idle",
            )],
            seat_trees: vec![swap(
                "objects/vehicles/air/mi24/mi24_passenger1animtree",
                "Objects/Vehicles/Beach/Jap_Zero_Fighter/Jap_Zero_Fighter_DriverAnimTree_PC",
            )],
            physics: Some(format!("{V}/jap_zero_fighter/zero_fighter_havok")),
            ..Spec::default()
        },
        Spec {
            name: "corsair".into(),
            folder: format!("{V}/us_corsair"),
            pool: cat(&[
                vec![
                    format!("{V}/us_corsair/corsair"),
                    format!("{V}/us_corsair/corsair_firing"),
                    format!("{V}/us_corsair/corsair_bombs_firing"),
                ],
                plane(),
                common(),
            ]),
            only: Some(s(&[
                "corsair",
                "corsair_firing",
                "us_corsair_1p_camera",
                "us_corsair_firing_left",
                "corsair_firing_sound",
                "corsair_bombs_firing",
            ])),
            seat_swaps: vec![swap(
                "animations/vehicles/air/mi24/passenger1idle",
                "Animations/Vehicles/Air/Beach/US_Corsair/3p/Passenger1Idle",
            )],
            seat_trees: vec![swap(
                "objects/vehicles/air/mi24/mi24_passenger1animtree",
                "Objects/Vehicles/Beach/US_Corsair/US_Corsair_DriverAnimTree_PC",
            )],
            physics: Some(format!("{V}/us_corsair/us_corsair_havok")),
            ..Spec::default()
        },
        Spec {
            name: "bofors".into(),
            folder: format!("{V}/stationary_aa_bofors"),
            only: Some(s(&["aa_bofors", "aa_bofors_firing"])),
            effects: s(&["effects/weapons/misc/effect_aa_detonationblast"]),
            native_projectile_arming: true,
            source_firing_fidelity: true,
            pool: cat(&[
                vec![
                    format!("{V}/stationary_aa_bofors/aa_bofors"),
                    format!("{V}/stationary_aa_bofors/aa_bofors_firing"),
                ],
                common(),
            ]),
            ..Spec::default()
        },
        Spec {
            name: "aoo_artillery".into(),
            folder: AOO.into(),
            only: Some(s(&["aoo_projectile"])),
            pool: cat(&[vec![format!("{AOO}/aoo_bullet/aoo_bullet")], common()]),
            ..Spec::default()
        },
    ]
}

/// `DONORS`: the BFBC2 partition each BF1943 partition is paired with.
#[must_use]
pub fn donors(part: &str) -> Vec<String> {
    let d = match part {
        "willys-mb" | "kurogane" => format!("{VIET}/m151a1/m151a1"),
        "willys-mb_wreck" => format!("{V}/kurogane/kurogane_wreck"),
        "m4-sherman" | "type97-chiha" => format!("{V}/type97-chiha/type97-chiha"),
        "m4-sherman_cannon_firing" | "type97-chiha_cannon_firing" => {
            format!("{V}/type97-chiha/type97-chiha_cannon_firing")
        }
        "m4-sherman_coax-mg_firing" => format!("{VIET}/m48pattontank/m48_hmg_firing"),
        "m4-sherman_wreck" => format!("{V}/type97-chiha/type97-chiha_wreck"),
        "lcvp-landingcraft" => format!("{VIET}/pbr_mkii/pbr_mkii"),
        "mitchell_bomber" => format!("{V}/us_corsair/corsair"),
        "sally_bomber_plane" => format!("{V}/jap_zero_fighter/zero_fighter"),
        "30cal_tripod" => format!("{V}/stationary_hmg_30cal/30cal_window"),
        "aoo_projectile" => format!("{AOO}/aoo_bullet/aoo_bullet"),
        _ => return Vec::new(),
    };
    vec![d]
}

/// `STAND_INS`: the fields that take the template's value where BF1943's reference will not resolve.
const STAND_IN_FIELDS: &[&str] = &[
    "AnimTree",
    "SoundEffect",
    "SimpleEngineSoundEffect",
    "DetonationEffect",
    "BlowEffect",
    "Effect",
    "FireSoundEffect",
    "TrailEffect",
    "ReflectionSound",
    "LowHealthWarnSoundEffect",
];

/// `VEHICLE_STAND_INS[name]`: (field, BF1943 target) -> the BFBC2 stand-in.
fn vehicle_stand_ins(name: &str) -> Vec<(&'static str, String, String)> {
    let r = |f: &'static str, a: &str, b: &str| (f, a.to_owned(), b.to_owned());
    match name {
        "sherman" => vec![
            r(
                "FireSoundEffect",
                "sound/beach_sfx/weapons/gen 75 mm/bsfx_we_gen75mm_1pfirefx",
                "effects/weapons/soundeffects/57mm_cannon_firing_sound",
            ),
            r(
                "FireSoundEffect",
                "sound/beach_sfx/weapons/gen coax/bsfx_we_coax_1psmgfirefx",
                "effects/weapons/soundeffects/type97_lmg_fire_sound",
            ),
            r(
                "ReflectionSound",
                "sound/beach_sfx/weapons/gen 30 cal/bsfx_we_gen30cal_rvbfx",
                "sound/weapons/reflections/reflections_762mm_01",
            ),
        ],
        "zero" => vec![r(
            "AnimTree",
            &format!("{V}/jap_zero_fighter/jap_zero_fighter_driveranimtree"),
            "objects/vehicles/air/mi24/mi24_passenger1animtree",
        )],
        "corsair" => vec![r(
            "AnimTree",
            &format!("{V}/us_corsair/us_corsair_driveranimtree"),
            "objects/vehicles/air/mi24/mi24_passenger1animtree",
        )],
        "lcvp" => vec![
            r(
                "Effect",
                "fx/vehicles/waterinteraction/waterspray/fx_waterint_waterspray_m",
                "fx/vehicles/waterinteraction/waterspray/fx_waterint_waterspray_s",
            ),
            r(
                "Effect",
                "fx/vehicles/waterinteraction/waterstreaks/rearstreaks/fx_waterstreaks_rear_m",
                "fx/vehicles/waterinteraction/waterstreaks/rearstreaks/fx_waterstreaks_rear_s",
            ),
        ],
        _ => Vec::new(),
    }
}

/// `MESH_DONORS`.
const MESH_DONORS: &[&str] = &[
    "Objects/Vehicles/Beach/Cockpits/TankCockpit_JP_Mesh",
    "Objects/Vehicles/Beach/Kurogane/kurogane_mesh_Mesh",
    "Objects/Vehicles/Beach/Type97-ChiHa/ChiHa_mb_Mesh",
    "Objects/Vehicles/Beach/Type97-ChiHa/ChiHa_Tracks_mesh",
    "Objects/Vehicles/Beach/US_Corsair/US_corsair_Mesh",
];

/// `NOT_IN_BFBC2`: the types BFBC2 has no class for (left out).
const NOT_IN_BFBC2: &[&str] = &[
    "GameSharedResources.AirRaidEffectsData",
    "GameSharedResources.TeamVehicleProjectileEntityData",
    "GameSharedResources.CarHornComponentData",
    "GameSharedResources.ScorePartComponentData",
    "GameSharedResources.HudVehicleTrackerData",
];

const GUNNER_MAPPING: &str = "input/inputmappings/bfbc2gunnerinputmapping/330b0df6-c990-44a2-8a91-61ee6aff294c";
const AIR_CONCEPTS: &str = "input/bfbc2airinputconcepts/b1785db2-a92e-4586-a3ba-990960197678";
const AIR_MAPPING: &str = "input/inputmappings/bfbc2airinputmapping/a67cdf7a-94e4-435d-b072-85a622ddb7ed";
const VEHICLE_CONCEPTS: &str = "input/bfbc2vehicleinputconcepts/9c6433f0-a3ac-4c41-b29c-90f890ae5e05";
const VEHICLE_MAPPING: &str = "input/inputmappings/bfbc2vehicleinputmapping/b37cb2d9-4357-48b6-a31f-9eeff349ea62";

/// A seat's BFBC2 controls: (input concepts or keep, input mapping).
type SeatInput = (&'static str, (Option<&'static str>, &'static str));

/// `SEAT_INPUT`: BF1943 action map -> BFBC2 controls.
const SEAT_INPUT: &[SeatInput] = &[
    ("soldierinvehicle", (None, GUNNER_MAPPING)),
    ("defaultaeroplanevehicleinput", (Some(AIR_CONCEPTS), AIR_MAPPING)),
];

/// `TANK_SEAT_INPUT`.
const TANK_SEAT_INPUT: &[SeatInput] = &[
    (
        "defaultgroundseavehicleinput",
        (Some(VEHICLE_CONCEPTS), VEHICLE_MAPPING),
    ),
    ("soldierinvehicle", (Some(VEHICLE_CONCEPTS), GUNNER_MAPPING)),
];

const ENTRY_TYPES: &[&str] = &[
    "GameSharedResources.PlayerEntryComponentData",
    "GameSharedResources.LandingGearEntryComponentData",
];

/// `HUD_TYPES`.
const HUD_TYPES: &[(&str, &str)] = &[("VehicleHudType_BombRaid", "VehicleHudType_Helicopter")];

/// `PC_HINTS`.
const PC_HINTS: &[(&str, &str)] = &[
    ("VH_BOMBRAID_FIRE", "VEHICLE_HINT_FIRE"),
    ("VH_TANK_COAX", "VEHICLE_HINT_FIRE"),
];

const PILOT_CAMERA_FIELDS: &[&str] = &[
    "YawInputAction",
    "PitchInputAction",
    "AccumulateInput",
    "ResetAccumulatedInputOnViewChange",
    "YawSensitivityZoomed",
    "PitchSensitivityZoomed",
];

const HORN_DONOR: &str = "objects/vehicles/vietnam/m151a1/m151a1";
const HORN_WEAPON: &str = "4D214507-46B1-4A83-BAA6-525DE76304B1";
const HMG_WINDOW: &str = "objects/vehicles/beach/stationary_hmg_30cal/30cal_window";
const HMG_TRIPOD: &str = "objects/vehicles/beach/stationary_hmg_30cal/30cal_tripod";
const HMG_PC_DONOR: &str = "objects/weapons/stationary/ru_hmg_kord/ru_hmg_kord";
const HMG_FIRING: &str = "objects/vehicles/beach/stationary_hmg_30cal/30cal_firing";

fn last(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

fn type_of<'a>(f: &'a DbxFile, at: &[usize]) -> &'a str {
    tree::attr(f, at, "type").unwrap_or("")
}

fn guid_of(f: &DbxFile, at: &[usize]) -> String {
    tree::attr(f, at, "guid").unwrap_or("").to_owned()
}

// ------------------------------------------------------------------------------------------------ the fixes

/// `hud_type(data)`: `HudData.VehicleType` on a BFBC2 name.
///
/// # Errors
/// A partition that does not read.
pub fn hud_type(data: Vec<u8>) -> Result<(Vec<u8>, Vec<String>), Bf1943Error> {
    if !HUD_TYPES.iter().any(|(k, _)| contains(&data, k.as_bytes())) {
        return Ok((data, Vec::new()));
    }
    let mut f = tree::parse(&data, "hud type")?;
    let mut done = Vec::new();
    for i in tree::instances(&f) {
        let Some(vt) = tree::child(&f, &i, "HudData").and_then(|h| tree::child(&f, &h, "VehicleType")) else {
            continue;
        };
        let t = tree::text(&f, &vt).to_owned();
        if let Some((_, new)) = HUD_TYPES.iter().find(|(k, _)| *k == t) {
            done.push(format!("{t} -> {new}"));
            tree::set_text(&mut f, &vt, new)?;
        }
    }
    if done.is_empty() {
        return Ok((data, done));
    }
    Ok((tree::write(&f, "hud type")?, done))
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// `pc_vehicle_hints(data)`: the console hint labels BFBC2 has no text for on its action-driven ones.
///
/// # Errors
/// A partition that does not read.
pub fn pc_vehicle_hints(data: Vec<u8>) -> Result<(Vec<u8>, Vec<String>), Bf1943Error> {
    let mut f = tree::parse(&data, "hints")?;
    let mut done = Vec::new();
    for i in tree::instances(&f) {
        let Some(hud) = tree::child(&f, &i, "Hud") else {
            continue;
        };
        for key in ["HintLine1", "HintLine2"] {
            let Some(field) = tree::child(&f, &hud, key) else {
                continue;
            };
            let old = tree::text(&f, &field).to_owned();
            if let Some((_, new)) = PC_HINTS.iter().find(|(k, _)| *k == old) {
                tree::set_text(&mut f, &field, new)?;
                done.push(format!("{old} -> {new}"));
            }
        }
    }
    if done.is_empty() {
        return Ok((data, done));
    }
    Ok((tree::write(&f, "hints")?, done))
}

/// `pc_pilot_camera(data, native)`: the PC pilot's separate, accumulating free-look axes (the AH-60's).
///
/// # Errors
/// Not one native free-look camera, or a field missing.
pub fn pc_pilot_camera(data: Vec<u8>, native: &[u8]) -> Result<(Vec<u8>, Vec<String>), Bf1943Error> {
    let mut f = tree::parse(&data, "pilot camera")?;
    let n = tree::parse(native, "pilot camera")?;
    let pilots: Vec<At> = tree::instances(&n)
        .into_iter()
        .filter(|i| {
            type_of(&n, i) == "GameSharedResources.StaticCameraData"
                && tree::child(&n, i, "YawInputAction").is_some_and(|y| tree::text(&n, &y) == "EiaCameraYaw")
        })
        .collect();
    let [template] = pilots.as_slice() else {
        return fail("PC pilot camera: expected one native free-look camera");
    };
    let mut done = Vec::new();
    for inst in tree::instances(&f) {
        if type_of(&f, &inst) != "GameSharedResources.StaticCameraData" {
            continue;
        }
        for key in PILOT_CAMERA_FIELDS {
            let (Some(old), Some(want)) = (tree::child(&f, &inst, key), tree::child(&n, template, key)) else {
                return fail(format!("PC pilot camera: missing {key}"));
            };
            let (Some(oe), Some(we)) = (tree::get(&f, &old), tree::get(&n, &want)) else {
                return fail(format!("PC pilot camera: missing {key}"));
            };
            if !tree::same_value(&f, oe, &n, we) {
                let (kind, body) = (we.kind, we.body.clone());
                let body = tree::body_into(&n, &body, &mut f);
                if let Some(e) = tree::get_mut(&mut f, &old) {
                    e.kind = kind;
                    e.body = body;
                }
                done.push(format!("{}.{key}", guid_of(&f, &inst)));
            }
        }
    }
    if done.is_empty() {
        return Ok((data, done));
    }
    Ok((tree::write(&f, "pilot camera")?, done))
}

/// The `<instance guid="..." type="...">...</instance>` matches of `gunner_input`'s pattern: (guid, type, body).
fn xml_instances(x: &str) -> Vec<(String, String, String)> {
    const OPEN: &str = "<instance guid=\"";
    const CLOSE: &str = "</instance>";
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(off) = x.get(pos..).and_then(|r| r.find(OPEN)) {
        let at = pos + off;
        let rest = x.get(at + OPEN.len()..).unwrap_or("");
        let parsed = (|| {
            let (g, r) = rest.split_once('"')?;
            if g.is_empty() {
                return None;
            }
            let r = r.strip_prefix(" type=\"")?;
            let (t, r) = r.split_once('"')?;
            if t.is_empty() {
                return None;
            }
            let gt = r.find('>')?;
            let body_start = r.get(gt + 1..)?;
            let end = body_start.find(CLOSE)?;
            let used = x.len() - body_start.len() + end + CLOSE.len();
            Some((g.to_owned(), t.to_owned(), body_start.get(..end)?.to_owned(), used))
        })();
        match parsed {
            Some((g, t, b, used)) => {
                out.push((g, t, b));
                pos = used;
            }
            None => pos = at + 1,
        }
    }
    out
}

/// `gunner_input(bf_data, data, seat_input)`: each player seat on the BFBC2 controls of its BF1943 action map.
///
/// # Errors
/// A partition that does not read.
pub fn gunner_input(bf_data: &[u8], data: Vec<u8>, tank: bool) -> Result<(Vec<u8>, usize), Bf1943Error> {
    let table = if tank { TANK_SEAT_INPUT } else { SEAT_INPUT };
    let x = frostbite_core::dbx::to_xml(bf_data).map_err(|e| Bf1943Error::Pipeline(format!("seat input: {e}")))?;
    let mut want: HashMap<String, (Option<&str>, &str)> = HashMap::new();
    for (g, t, body) in xml_instances(&x) {
        if ENTRY_TYPES.contains(&t.as_str()) {
            let low = body.to_lowercase();
            if let Some((_, v)) = table.iter().find(|(k, _)| low.contains(k)) {
                want.insert(g.to_lowercase(), *v);
            }
        }
    }
    if want.is_empty() {
        return Ok((data, 0));
    }
    let mut f = tree::parse(&data, "seat input")?;
    let mut n = 0;
    for i in tree::instances(&f) {
        let Some(&(concepts, mapping)) = want.get(&guid_of(&f, &i).to_lowercase()) else {
            continue;
        };
        for (field, r) in [("InputConceptDefinition", concepts), ("InputMapping", Some(mapping))] {
            let Some(r) = r else { continue };
            let Some(fm) = tree::child(&f, &i, field) else { continue };
            if tree::attr(&f, &fm, "ref") != Some(r) {
                tree::set_attr(&mut f, &fm, "ref", r)?;
                n += 1;
            }
        }
    }
    if n == 0 {
        return Ok((data, 0));
    }
    Ok((tree::write(&f, "seat input")?, n))
}

/// `carrier_release_awake(data)`: the LCVP's standstill sleeping off.
///
/// # Errors
/// A `VehicleConfigData` without the field, or one that is not a boolean.
pub fn carrier_release_awake(data: Vec<u8>) -> Result<(Vec<u8>, usize), Bf1943Error> {
    let mut f = tree::parse(&data, "carrier release")?;
    let mut changed = 0;
    for inst in tree::instances(&f) {
        if type_of(&f, &inst) != "Physics.VehicleConfigData" {
            continue;
        }
        let Some(sleep) = tree::child(&f, &inst, "UseStandStillSleep") else {
            return fail("LCVP release compatibility: VehicleConfigData has no UseStandStillSleep field");
        };
        let Some(e) = tree::get(&f, &sleep) else { continue };
        let v = frostbite_core::dbx::value(&f, e).map_err(|er| Bf1943Error::Pipeline(format!("sleep: {er}")))?;
        if v != "false" {
            let kind = e.kind;
            if kind == TEXT {
                tree::set_text(&mut f, &sleep, "false")?;
            } else if let (true, Some(e)) = (kind != NUMBERS, tree::get_mut(&mut f, &sleep)) {
                match &mut e.body {
                    Body::Scalar(r) => r[1] = 0,
                    _ => return fail("LCVP release compatibility: UseStandStillSleep is not a boolean field"),
                }
            } else {
                return fail("LCVP release compatibility: UseStandStillSleep is not a boolean field");
            }
        }
        changed += 1;
    }
    Ok((
        if changed > 0 {
            tree::write(&f, "carrier release")?
        } else {
            data
        },
        changed,
    ))
}

/// `native_projectile_arming(data, native)`: BFBC2's minimum arming delay for a shared explosive projectile.
///
/// # Errors
/// The native delay outlasting the earliest fuse, or a value that does not read.
pub fn native_projectile_arming(data: Vec<u8>, native: &[u8]) -> Result<(Vec<u8>, Vec<String>), Bf1943Error> {
    let mut f = tree::parse(&data, "arming")?;
    let donor = tree::parse(native, "arming")?;
    let by: HashMap<String, At> = tree::instances(&donor)
        .into_iter()
        .map(|i| (guid_of(&donor, &i).to_lowercase(), i))
        .collect();
    let mut changed = Vec::new();
    for i in tree::instances(&f) {
        if type_of(&f, &i) != "GameSharedResources.BulletEntityData" {
            continue;
        }
        let d = by.get(&guid_of(&f, &i).to_lowercase());
        let (arm, explosion) = (
            tree::child(&f, &i, "TimeToArmExplosion"),
            tree::child(&f, &i, "Explosion"),
        );
        let target = d.and_then(|d| tree::child(&donor, d, "TimeToArmExplosion"));
        let (Some(arm), Some(target), Some(explosion)) = (arm, target, explosion) else {
            continue;
        };
        if matches!(tree::attr(&f, &explosion, "ref"), None | Some("" | "null")) {
            continue;
        }
        let (old, minimum) = (tree::float(&f, &arm)?, tree::float(&donor, &target)?);
        let earliest = match tree::child(&f, &i, "TimeToLive") {
            Some(ttl) => {
                let var = match tree::child(&f, &i, "DetonationTimeVariation") {
                    Some(v) => tree::float(&f, &v)?,
                    None => 0.0,
                };
                Some(tree::float(&f, &ttl)? - var)
            }
            None => None,
        };
        if minimum > old {
            if earliest.is_some_and(|e| minimum >= e) {
                return fail("native arming delay would outlast the earliest projectile fuse");
            }
            let Some(te) = tree::get(&donor, &target) else { continue };
            let (kind, body) = (te.kind, te.body.clone());
            let body = tree::body_into(&donor, &body, &mut f);
            if let Some(e) = tree::get_mut(&mut f, &arm) {
                e.kind = kind;
                e.body = body;
            }
            changed.push(format!(
                "{}: arming {} -> {} seconds (native BFBC2)",
                guid_of(&f, &i),
                tree::py_g(old),
                tree::py_g(minimum)
            ));
        }
    }
    if changed.is_empty() {
        return Ok((data, changed));
    }
    Ok((tree::write(&f, "arming")?, changed))
}

const RECOIL_FIELDS: &[&str] = &[
    "MaxRecoilAngleX",
    "MinRecoilAngleX",
    "MaxRecoilAngleY",
    "MinRecoilAngleY",
    "MaxRecoilAngleZ",
    "MinRecoilAngleZ",
    "MaxRecoilFov",
    "MinRecoilFov",
    "RecoilFollowsDispersion",
];

/// `replace(target, original, field, label)` of `source_bofors_firing`.
fn replace_field(
    f: &mut DbxFile,
    target: &[usize],
    src: &DbxFile,
    original: &[usize],
    field: &str,
    label: &str,
    changed: &mut Vec<String>,
) -> Result<(), Bf1943Error> {
    let (Some(old), Some(new)) = (tree::child(f, target, field), tree::child(src, original, field)) else {
        return fail(format!("Bofors fidelity requires field {label}.{field}"));
    };
    let (Some(oe), Some(ne)) = (tree::get(f, &old), tree::get(src, &new)) else {
        return fail(format!("Bofors fidelity requires field {label}.{field}"));
    };
    if tree::same_value(f, oe, src, ne) && tree::attrs(f, oe) == tree::attrs(src, ne) {
        return Ok(());
    }
    let ne = ne.clone();
    let copy = tree::copy_into(src, &ne, f);
    if let Some(e) = tree::get_mut(f, &old) {
        *e = copy;
    }
    changed.push(format!("{label}.{field}"));
    Ok(())
}

/// The sound-named partitions that are effects (`bf1943_fx.BOFORS_SOURCE_EFFECTS`).
const BOFORS_SOURCE_EFFECTS: &[&str] = &[
    "sound/beach_sfx/weapons/gen bofors aa/bsfx_we_genboforsaa_1pfirefx",
    "sound/beach_sfx/weapons/gen bofors aa/bsfx_we_genboforsaa_projectilefx",
];

/// `source_bofors_firing(bf_data, data, available)`: BF1943's recoil and its combined audio / tracer effects.
///
/// # Errors
/// The source effects not ported, or a field the fidelity needs missing.
#[allow(clippy::implicit_hasher, reason = "the partitions ported, as the drivers hold them")]
pub fn source_bofors_firing(
    bf_data: &[u8],
    data: Vec<u8>,
    available: &HashSet<String>,
) -> Result<(Vec<u8>, Vec<String>), Bf1943Error> {
    let source = tree::parse(bf_data, "bofors firing")?;
    let mut current = tree::parse(&data, "bofors firing")?;
    let originals: HashMap<String, At> = tree::instances(&source)
        .into_iter()
        .map(|i| (guid_of(&source, &i).to_lowercase(), i))
        .collect();
    let mut missing: Vec<&str> = BOFORS_SOURCE_EFFECTS
        .iter()
        .copied()
        .filter(|e| !available.contains(*e))
        .collect();
    missing.sort_unstable();
    if !missing.is_empty() {
        return fail(format!(
            "Bofors source effects must be built first: {}",
            missing.join(", ")
        ));
    }
    let mut changed = Vec::new();
    for inst in tree::instances(&current) {
        let Some(original) = originals.get(&guid_of(&current, &inst).to_lowercase()) else {
            continue;
        };
        let t = type_of(&current, &inst).to_owned();
        if type_of(&source, original) != t {
            continue;
        }
        if t == "GameSharedResources.FiringFunctionData" {
            let src_logic = tree::child(&source, original, "FireLogic");
            let recoil = tree::child(&current, &inst, "FireLogic").and_then(|l| tree::child(&current, &l, "Recoil"));
            let (Some(src_logic), Some(recoil)) = (src_logic, recoil) else {
                return fail("Bofors firing needs native nested FireLogic.Recoil");
            };
            for field in RECOIL_FIELDS {
                replace_field(
                    &mut current,
                    &recoil,
                    &source,
                    &src_logic,
                    field,
                    "FireLogic.Recoil",
                    &mut changed,
                )?;
            }
            replace_field(
                &mut current,
                &inst,
                &source,
                original,
                "FireSoundEffect",
                "FiringFunctionData",
                &mut changed,
            )?;
        } else if t == "GameSharedResources.BulletEntityData" {
            replace_field(
                &mut current,
                &inst,
                &source,
                original,
                "TrailEffect",
                "BulletEntityData",
                &mut changed,
            )?;
        }
    }
    if changed.is_empty() {
        return Ok((data, changed));
    }
    Ok((tree::write(&current, "bofors firing")?, changed))
}

/// `vehicle_name(data, name)`: the `VehicleEntityData`'s Name set to DICE's spelling.
///
/// # Errors
/// Not exactly one `VehicleEntityData` with a Name.
pub fn vehicle_name(data: &[u8], name: &str) -> Result<(Vec<u8>, String), Bf1943Error> {
    let mut f = tree::parse(data, "vehicle name")?;
    let v: Vec<At> = tree::instances(&f)
        .into_iter()
        .filter(|i| type_of(&f, i) == "GameSharedResources.VehicleEntityData")
        .collect();
    let el = match v.as_slice() {
        [one] => tree::child(&f, one, "Name"),
        _ => None,
    };
    let Some(el) = el else {
        return fail(format!(
            "vehicle name: {} VehicleEntityData instances, expected 1 with a Name",
            v.len()
        ));
    };
    let old = tree::text(&f, &el).to_owned();
    tree::set_text(&mut f, &el, name)?;
    Ok((tree::write(&f, "vehicle name")?, format!("{old} -> {name}")))
}

/// `horn_weapon(bf_data, data, donor, vehicle, fire_input)`: BF1943's `CarHornComponentData` as BFBC2 makes a horn
/// (the M151's "Horn" weapon and everything it reaches, copied in with new guids, its firing sounding BF1943's horn).
///
/// # Errors
/// The horn without a parent or sound, the ported partition without its parent, the M151's chain not as expected.
#[allow(
    clippy::too_many_lines,
    clippy::items_after_statements,
    clippy::indexing_slicing,
    reason = "horn_weapon, step for step; every copied guid has its new guid"
)]
pub fn horn_weapon(
    bf_data: &[u8],
    data: Vec<u8>,
    donor: &[u8],
    vehicle: &str,
    fire_input: Option<&str>,
) -> Result<(Vec<u8>, Vec<String>), Bf1943Error> {
    let bf = tree::parse(bf_data, "horn")?;
    let Some(horn) = tree::instances(&bf)
        .into_iter()
        .find(|i| type_of(&bf, i) == "GameSharedResources.CarHornComponentData")
    else {
        return Ok((data, vec!["no CarHornComponentData in BF1943's partition".to_owned()]));
    };
    let hg = guid_of(&bf, &horn).to_lowercase();
    let sound = tree::child(&bf, &horn, "SoundEffect")
        .and_then(|e| tree::attr(&bf, &e, "ref"))
        .map(str::to_owned);
    let parent = tree::instances(&bf).into_iter().find(|i| {
        tree::child(&bf, i, "Components").is_some_and(|c| {
            tree::get(&bf, &c).is_some_and(|ce| {
                ce.children()
                    .iter()
                    .any(|x| bf.attr(x, "ref").unwrap_or("").to_lowercase() == hg)
            })
        })
    });
    let (Some(parent), Some(sound)) = (parent, sound.filter(|x| !x.is_empty() && x != "null")) else {
        return fail(format!("{vehicle}: BF1943's horn has no parent component or sound"));
    };
    let mut f = tree::parse(&data, "horn")?;
    let pg = guid_of(&bf, &parent);
    let target = tree::instances(&f)
        .into_iter()
        .find(|i| guid_of(&f, i).eq_ignore_ascii_case(&pg));
    let Some(items) = target.as_ref().and_then(|t| tree::child(&f, t, "Components")) else {
        return fail(format!("{vehicle}: the ported partition has no {pg} to hold the horn"));
    };
    let m = tree::parse(donor, "horn donor")?;
    let by: HashMap<String, At> = tree::instances(&m)
        .into_iter()
        .map(|i| (guid_of(&m, &i).to_lowercase(), i))
        .collect();
    let mut todo = vec![HORN_WEAPON.to_lowercase()];
    let mut seen: Vec<String> = Vec::new();
    while let Some(g) = todo.pop() {
        if seen.contains(&g) {
            continue;
        }
        let Some(at) = by.get(&g) else { continue };
        seen.push(g);
        fn refs(m: &DbxFile, e: &frostbite_core::dbx::Element, by: &HashMap<String, At>, todo: &mut Vec<String>) {
            for c in e.children() {
                let r = m.attr(c, "ref").unwrap_or("").to_lowercase();
                if by.contains_key(&r) {
                    todo.push(r);
                }
                refs(m, c, by, todo);
            }
        }
        if let Some(e) = tree::get(&m, at) {
            refs(&m, e, &by, &mut todo);
        }
    }
    let new: HashMap<String, String> = seen
        .iter()
        .map(|g| {
            (
                g.clone(),
                crate::made::uuid5_url(&format!("opfor-ww2:{vehicle}:horn:{g}")),
            )
        })
        .collect();
    let mut sounds = 0;
    let mut added = Vec::new();
    for g in &seen {
        let Some(e) = by.get(g).and_then(|at| tree::get(&m, at)) else {
            continue;
        };
        let mut inst = tree::copy_into(&m, &e.clone(), &mut f);
        let (gk, gv) = (f.intern("guid"), f.intern(&new[g]));
        for a in &mut inst.attributes {
            if a.0 == gk {
                a.1 = gv;
            }
        }
        // remap: every reference below the instance to a copied instance names the copy
        fn remap(f: &mut DbxFile, e: &mut frostbite_core::dbx::Element, new: &HashMap<String, String>) {
            let rk = f.intern("ref");
            if let Body::Container(cs) = &mut e.body {
                for c in cs {
                    let r = c
                        .attributes
                        .iter()
                        .find(|(k, _)| *k == rk)
                        .map(|(_, v)| f.str(*v).to_lowercase());
                    if let Some(n) = r.and_then(|r| new.get(&r)) {
                        let v = f.intern(&n.to_lowercase());
                        for a in &mut c.attributes {
                            if a.0 == rk {
                                a.1 = v;
                            }
                        }
                    }
                    remap(f, c, new);
                }
            }
        }
        remap(&mut f, &mut inst, &new);
        // the copy as its own one-instance file, to find and change its fields by name
        let pos = {
            let Some(Body::Container(cs)) = f.roots.first_mut().map(|p| &mut p.body) else {
                return fail("horn: a partition without children");
            };
            cs.push(inst);
            cs.len() - 1
        };
        let at = vec![pos];
        if let Some(snd) = tree::child(&f, &at, "FireSoundEffect") {
            tree::set_attr(&mut f, &snd, "ref", &sound)?;
            sounds += 1;
            if let Some(fi) = fire_input {
                let act = tree::child(&f, &at, "FireLogic").and_then(|l| tree::child(&f, &l, "FireInputAction"));
                match act {
                    Some(act) if tree::text(&f, &act) == "EiaFire" => tree::set_text(&mut f, &act, fi)?,
                    _ => {
                        return fail(format!(
                            "{vehicle}: the M151 horn's FireLogic.FireInputAction is not EiaFire"
                        ));
                    }
                }
            }
        }
        added.push(at);
    }
    if sounds != 1 {
        return fail(format!(
            "{vehicle}: the M151 horn chain has {sounds} FireSoundEffect fields, not 1"
        ));
    }
    let Some(ie) = tree::get(&f, &items) else {
        return fail("horn: no components");
    };
    let template = ie.children().iter().find(|c| f.tag(c) == "item").cloned();
    let Some(mut item) = template else {
        return fail(format!("{vehicle}: the component holding the horn has no item to copy"));
    };
    let rk = f.intern("ref");
    let hv = f.intern(&new[&HORN_WEAPON.to_lowercase()].to_lowercase());
    item.attributes.retain(|(k, _)| *k != rk);
    item.attributes.push((rk, hv));
    if let Some(e) = tree::get_mut(&mut f, &items) {
        match &mut e.body {
            Body::Container(c) => c.push(item),
            _ => e.body = Body::Container(vec![item]),
        }
    }
    let pname = tree::child(&bf, &parent, "Name")
        .map(|n| tree::text(&bf, &n).to_owned())
        .filter(|t| !t.is_empty())
        .unwrap_or(pg);
    let line = format!(
        "BF1943's CarHorn as the M151's Horn weapon ({} instances), in {pname}, sounding {}",
        seen.len(),
        sound.rsplit_once('/').map_or(sound.as_str(), |x| x.0)
    );
    let _ = added;
    Ok((tree::write(&f, "horn")?, vec![line]))
}

/// `pc_stationary_hmg_controls(data, donor)`: the multiplayer HMG input pair.
///
/// # Errors
/// Not one player entry per partition, or a native input field missing.
pub fn pc_stationary_hmg_controls(data: Vec<u8>, donor: &[u8]) -> Result<(Vec<u8>, usize), Bf1943Error> {
    let mut f = tree::parse(&data, "hmg controls")?;
    let native = tree::parse(donor, "hmg controls")?;
    let entries = |p: &DbxFile| -> Vec<At> {
        tree::instances(p)
            .into_iter()
            .filter(|i| type_of(p, i) == "GameSharedResources.PlayerEntryComponentData")
            .collect()
    };
    let (seats, donors) = (entries(&f), entries(&native));
    let ([seat], [don]) = (seats.as_slice(), donors.as_slice()) else {
        return fail("Stationary HMG controls require one player entry per partition");
    };
    let mut wanted = Vec::new();
    for name in ["InputConceptDefinition", "InputMapping"] {
        let target = tree::child(&f, seat, name);
        let r = tree::child(&native, don, name).and_then(|s| tree::attr(&native, &s, "ref"));
        match (target, r) {
            (Some(t), Some(r)) if !r.is_empty() && r != "null" => wanted.push((t, r.to_owned())),
            _ => return fail(format!("Missing native stationary HMG input field: {name}")),
        }
    }
    let mut changed = 0;
    for (field, r) in wanted {
        if tree::attr(&f, &field, "ref") != Some(r.as_str()) {
            tree::set_attr(&mut f, &field, "ref", &r)?;
            changed += 1;
        }
    }
    if changed == 0 {
        return Ok((data, 0));
    }
    Ok((tree::write(&f, "hmg controls")?, changed))
}

/// `build_hmg_sound(ix, src)`: BF1943's .30 cal report on DICE's shared `30cal_Firing`.
///
/// # Errors
/// DICE's firing not as expected, or the sounds not ported by the effects driver.
pub fn build_hmg_sound(ctx: &Ctx<'_>, out: &mut Out) -> Result<Vec<String>, Bf1943Error> {
    let bf = tree::parse(&ctx.src.data(&format!("{HMG_FIRING}.dbx"))?, "30cal")?;
    let mut want: Vec<(String, String)> = Vec::new();
    for i in tree::instances(&bf) {
        for name in ["FireSoundEffect", "ReflectionSound"] {
            let r = tree::child(&bf, &i, name).and_then(|c| tree::attr(&bf, &c, "ref"));
            if let Some(r) = r.filter(|r| !r.is_empty() && *r != "null") {
                if let Some(slot) = want.iter_mut().find(|(k, _)| k == name) {
                    r.clone_into(&mut slot.1);
                } else {
                    want.push((name.to_owned(), r.to_owned()));
                }
            }
        }
    }
    let mut f = tree::parse(&ctx.stock(&format!("{HMG_FIRING}.dbx"))?, "30cal")?;
    let mut done = Vec::new();
    for i in tree::instances(&f) {
        for (name, r) in &want {
            let Some(c) = tree::child(&f, &i, name) else { continue };
            if tree::attr(&f, &c, "ref").unwrap_or("null") != "null" {
                tree::set_attr(&mut f, &c, "ref", r)?;
                done.push(name.clone());
            }
        }
    }
    done.sort();
    if done != ["FireSoundEffect", "ReflectionSound"] {
        return fail(format!(
            "30cal sound: expected one FireSoundEffect and one ReflectionSound in DICE's firing, set {done:?}"
        ));
    }
    let head = |r: &str| r.rsplit_once('/').map_or(r, |x| x.0).to_owned();
    let missing: Vec<String> = want
        .iter()
        .map(|(_, r)| head(r))
        .filter(|p| !ctx.fx.contains(&p.to_lowercase()))
        .collect();
    if !missing.is_empty() {
        return fail(format!(
            "30cal sound: bf1943_fx has not ported {missing:?} - run bf1943_fx.py first"
        ));
    }
    out.write(&format!("{HMG_FIRING}.dbx"), tree::write(&f, "30cal")?);
    let mut names: Vec<&(String, String)> = want.iter().collect();
    names.sort();
    let lines: Vec<String> = names.iter().map(|(n, r)| format!("{n} -> {}", head(r))).collect();
    out.say(format!("  30cal_firing: {}", lines.join("; ")));
    Ok(lines)
}

/// `build_stationary_hmg_controls(ix)`: the tripod (as ported) and DICE's window mount on the KORD's input pair.
///
/// # Errors
/// As [`pc_stationary_hmg_controls`].
pub fn build_stationary_hmg_controls(ctx: &Ctx<'_>, out: &mut Out) -> Result<(), Bf1943Error> {
    let donor = ctx.stock(&format!("{HMG_PC_DONOR}.dbx"))?;
    let Some(tripod) = out.get(&format!("{HMG_TRIPOD}.dbx")).cloned() else {
        return fail("30cal tripod: not ported");
    };
    for (name, data) in [
        (HMG_TRIPOD, tripod),
        (HMG_WINDOW, ctx.stock(&format!("{HMG_WINDOW}.dbx"))?),
    ] {
        let (fixed, count) = pc_stationary_hmg_controls(data, &donor)?;
        out.write(&format!("{name}.dbx"), fixed);
        out.say(format!("  {name}: {count} multiplayer HMG input field(s) restored"));
    }
    Ok(())
}

/// `_bf1943_hashes(raw, maps)`: `{material (lower case): hash}` of a BF1943 (big-endian) physics resource.
#[allow(clippy::indexing_slicing, reason = "four bytes taken by get")]
fn bf1943_hashes(raw: &[u8], maps: &[String]) -> Result<HashMap<String, u32>, Bf1943Error> {
    const MAGIC: [u8; 8] = [0x57, 0xe0, 0xe0, 0x57, 0x10, 0xc0, 0xc0, 0x10];
    // Python's raw.find: -1 when absent
    let o = raw
        .windows(MAGIC.len())
        .position(|w| w == MAGIC)
        .map_or(-1, |p| i64::try_from(p).unwrap_or(-1));
    let be = |q: i64| -> Option<u32> {
        let q = usize::try_from(q).ok()?;
        raw.get(q..q + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    for k in 0..256i64 {
        let q = o - 4 * k - 8;
        let (Some(one), Some(kk)) = (be(q), be(q + 4)) else {
            return fail("no material list in the BF1943 physics");
        };
        if one == 1 && i64::from(kk) == k {
            let hashes: Vec<u32> = (0..k).filter_map(|i| be(q + 8 + 4 * i)).collect();
            if hashes.len() != maps.len() {
                return fail(format!(
                    "{} BF1943 wrapper materials beside {} MaterialMappings",
                    hashes.len(),
                    maps.len()
                ));
            }
            return Ok(maps.iter().map(|m| m.to_lowercase()).zip(hashes).collect());
        }
    }
    fail("no material list in the BF1943 physics")
}

/// `plane_materials(ix, src, asset)`: DICE's physics of a plane on BF1943's part materials, under DICE's names.
///
/// # Errors
/// The files do not read, or the edit refuses them.
pub fn plane_materials(
    ctx: &Ctx<'_>,
    asset: &str,
    out: &mut Out,
) -> Result<Vec<(String, String, String)>, Bf1943Error> {
    let pm = |e: physmat::PhysmatError| Bf1943Error::Pipeline(format!("{asset}: {e}"));
    let (maps, parts) = physmat::havok_lists(&ctx.src.data(&format!("{asset}.dbx"))?).map_err(pm)?;
    let mut canon: HashMap<String, String> = HashMap::new();
    for (_, m) in &parts {
        let low = m.to_lowercase();
        let lower_only = |s: &str| s.chars().any(char::is_alphabetic) && !s.chars().any(char::is_uppercase);
        let replace = canon.get(&low).is_none_or(|c| lower_only(c) && !lower_only(m));
        if replace {
            canon.insert(low, m.clone());
        }
    }
    let want: BTreeMap<String, String> = parts
        .iter()
        .map(|(p, m)| (p.clone(), canon.get(&m.to_lowercase()).cloned().unwrap_or_default()))
        .collect();
    let hashes = bf1943_hashes(&ctx.src.data(&format!("{asset}.res"))?, &maps)?;
    let (res, data, changes) = physmat::set_parts(
        &ctx.stock(&format!("{asset}.res"))?,
        &ctx.stock(&format!("{asset}.dbx"))?,
        &want,
        &hashes,
    )
    .map_err(pm)?;
    for (k, b) in [(format!("{asset}.res"), res), (format!("{asset}.dbx"), data)] {
        let Some((_, name)) = ctx.ix.locate(&k) else {
            return fail(format!("{k}: not in the game copy"));
        };
        out.write(name, b);
    }
    let olds: BTreeSet<&str> = changes.iter().map(|(_, o, _)| o.as_str()).collect();
    let news: BTreeSet<&str> = changes.iter().map(|(_, _, n)| n.as_str()).collect();
    out.say(format!(
        "  physics {}: DICE's, {} parts {} -> BF1943's ({})",
        last(asset),
        changes.len(),
        olds.into_iter().collect::<Vec<_>>().join("/"),
        news.into_iter().collect::<Vec<_>>().join(", ")
    ));
    Ok(changes)
}

// ------------------------------------------------------------------------------------------------ the build

/// The vehicle's report (`<name>.json`).
#[derive(Debug, Default, Clone)]
pub struct Report {
    /// mesh -> its plan.
    pub shader_plans: Map<String, Value>,
    /// partition (or effect, `part_materials`, `30cal sound`) -> its lines.
    pub dbxport: Map<String, Value>,
}

impl Report {
    /// The report as JSON, as the Python's `json.dump(..., indent=1)` wrote it (key order kept).
    #[must_use]
    pub fn json(&self) -> String {
        super::py_dump_value(&json!({"shader_plans": self.shader_plans, "dbxport": self.dbxport}), 1)
    }
}

pub(crate) fn record_line(r: &dbxport::Record) -> String {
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
}

/// `build(ix, src, K, name, spec)`: one vehicle's files into `out`.
///
/// # Errors
/// Any step's failure (the Python's `SystemExit`).
#[allow(clippy::too_many_lines, reason = "bf1943_vehicles.build, step for step")]
pub fn build(ctx: &Ctx<'_>, havok: &HavokExeData, spec: &Spec, out: &mut Out) -> Result<Report, Bf1943Error> {
    let folder = spec.folder.as_str();
    let mut report = Report::default();
    let pe = |w: &str, e: &dyn std::fmt::Display| Bf1943Error::Pipeline(format!("{w}: {e}"));
    // models
    {
        let donors: Vec<String> = MESH_DONORS.iter().map(|d| (*d).to_owned()).collect();
        let mut port = Porter::new(ctx.src, ctx.ix);
        for mesh in &spec.meshes {
            let r = port.port_full(mesh, false, &donors, &[]).map_err(|e| pe(mesh, &e))?;
            for (lod, b) in r.lods.iter().enumerate() {
                out.write(&format!("{mesh}_lod{lod}_data.res"), b.clone());
            }
            out.write(&format!("{mesh}.res"), r.meshset.clone());
            for (t, b) in &r.textures {
                out.write(t, b.clone());
            }
            report.shader_plans.insert(mesh.clone(), plan_json(mesh, &r));
            out.say(format!(
                "  model {}: {} LODs, {} textures",
                last(mesh),
                r.lods.len(),
                r.textures.len()
            ));
        }
    }
    // physics and the partitions
    let template = ctx.stock(HAVOK_TEMPLATE)?;
    let hctx = havok.as_context(&template);
    let mut keys: Vec<&str> = effectport::Source::keys(ctx.src)
        .into_iter()
        .filter(|k| k.strip_prefix(folder).is_some_and(|r| r.starts_with('/')))
        .collect();
    keys.sort_unstable();
    let mut parts: Vec<String> = Vec::new();
    for k in keys {
        let rest = &k[folder.len() + 1..];
        let stem = rest.rsplit_once('.').map_or(rest, |x| x.0);
        if spec.only.as_ref().is_some_and(|o| !o.iter().any(|x| x == stem)) {
            continue;
        }
        let Some(e) = ctx.src.entry(k) else { continue };
        if e.kind.as_deref() == Some("HavokPhysicsData") {
            let b = port_havok_461_to_550_pc(&ctx.src.data(k)?, &hctx).map_err(|er| pe(k, &er))?;
            out.write(&e.name, b);
            out.say(format!("  physics {}: converted", last(&e.name)));
        } else if k.ends_with(".dbx") && !k.contains("animtree") {
            parts.push(k.to_owned());
        }
    }
    parts.extend(spec.extra_parts.iter().map(|p| format!("{p}.dbx")));
    let mut ported: HashSet<String> = parts.iter().map(|p| p[..p.len() - 4].to_owned()).collect();
    let ix = StockIx(ctx.ix);
    for effect in &spec.effects {
        let pctx = PortContext {
            rules: &ctx.rules,
            catalogue: None,
        };
        let mut seen = HashMap::new();
        let bc2 = effectport::bc2_partitions(&ix);
        let (files, rep) = effectport::port(
            ctx.src,
            &ix,
            effect,
            "levels/wake_island_s",
            &pctx,
            None,
            None,
            Schema::Error,
            &mut seen,
            &bc2,
        )
        .map_err(|e| pe(effect, &e))?;
        for (fname, data) in &files.items {
            out.write(fname, data.clone());
            if fname.to_lowercase().ends_with(".dbx") {
                ported.insert(fname[..fname.len() - 4].to_lowercase());
            }
        }
        let first = rep.lines.first().cloned().unwrap_or_default();
        let summary = first
            .split_once(": ")
            .map_or("", |x| x.1)
            .split(';')
            .next()
            .unwrap_or("")
            .to_owned();
        report.dbxport.insert(effect.clone(), rep.lines.clone().into());
        out.say(format!(
            "  effect {}: {} files ({summary})",
            last(effect),
            files.items.len()
        ));
    }
    let resolve = |part: &str| -> Result<bool, dbxport::Fail> {
        let p = part.to_lowercase();
        Ok(ported.contains(&p)
            || ctx.fx.contains(&p)
            || ix.locate(&format!("{p}.dbx")).is_some()
            || p.contains("/shaders/"))
    };
    let part_stem = |k: &str| -> String {
        let l = last(k);
        l[..l.len().saturating_sub(4)].to_owned()
    };
    let pairs: BTreeSet<String> = parts.iter().flat_map(|k| donors(&part_stem(k))).collect();
    let mut names = spec.pool.clone();
    names.extend(pairs.into_iter().filter(|p| !spec.pool.contains(p)));
    let t = effectport::build_templates(
        names
            .iter()
            .map(|n| (n.clone(), ctx.game_read(&format!("{n}.dbx"))))
            .collect(),
        &ctx.rules,
    )
    .map_err(|e| pe("templates", &e))?;
    let mut ours: Ours = Ours::new();
    let mut ported_sorted: Vec<&String> = ported.iter().collect();
    ported_sorted.sort();
    for p in ported_sorted {
        let key = format!("{p}.dbx");
        if ctx.src.has(&key) {
            let d = ctx.src.data(&key)?;
            ours.insert(p.clone(), effectport::guids_of(&d).map_err(|e| pe(p, &e))?);
        }
    }
    let mut stand_ins: HashMap<SiKey, SiVal> = STAND_IN_FIELDS
        .iter()
        .map(|f| (SiKey::Field((*f).to_owned(), "*".to_owned()), SiVal::Template))
        .collect();
    for (f, target, v) in vehicle_stand_ins(&spec.name) {
        stand_ins.insert(SiKey::Field(f.to_owned(), target), SiVal::Ref(v));
    }
    // the planes' gear parts on the DLL's gear input (gear.cpp)
    let mut rules = ctx.rules.clone();
    if let Some(m) = rules
        .enum_numbers
        .get_mut("ChildRotationBodyData")
        .and_then(|m| m.get_mut("RotationInput"))
    {
        m.insert(16, "EiaDynamicGadget2".to_owned());
    }
    let view = ctx.cat.port_view(ctx.defaults());
    let drop: HashSet<String> = NOT_IN_BFBC2.iter().map(|t| (*t).to_owned()).collect();
    let available: HashSet<String> = ctx.fx.union(&ported).cloned().collect();
    for k in &parts {
        let stem = part_stem(k);
        let o = Options {
            drop_untemplated: false,
            drop_types: drop.clone(),
            prune: false,
            required: HashMap::new(),
            catalogue: Some(dbxport::CatView {
                cat: view.cat,
                els: view.els,
                defaults: view.defaults,
            }),
            ours: Some(&ours),
            stand_ins: &stand_ins,
            donors: donors(&stem),
            strict: false,
            schema_error: true,
            conventions: true,
            bones: None,
            name: k[..k.len() - 4].to_owned(),
            rules: &rules,
            resolve: Some(&resolve),
        };
        let bf = ctx.src.data(k)?;
        let p = dbxport::port(&bf, &t, &o).map_err(|e| pe(k, &e))?;
        let mut data = p.data;
        let mut rep: Vec<String> = p.records.iter().map(record_line).collect();
        let untemplated = p.records.iter().filter(|r| r.action == "untemplated").count();
        let n;
        (data, n) = gunner_input(&bf, data, spec.tank_seats)?;
        if n > 0 {
            rep.push(format!(
                "seat input: {n} field(s) set to the BFBC2 controls of the seats' BF1943 action maps"
            ));
        }
        if spec.source_firing_fidelity && k.ends_with("_firing.dbx") {
            let fid;
            (data, fid) = source_bofors_firing(&bf, data, &available)?;
            rep.extend(fid.into_iter().map(|l| format!("source firing fidelity: {l}")));
        }
        if spec.native_projectile_arming && k.ends_with("_firing.dbx") {
            let arming;
            (data, arming) = native_projectile_arming(data, &ctx.stock(k)?)?;
            rep.extend(arming.into_iter().map(|l| format!("projectile: {l}")));
        }
        if spec.carrier_release_awake {
            let awake;
            (data, awake) = carrier_release_awake(data)?;
            if awake > 0 {
                rep.push(
                    "carrier release candidate: standstill sleeping disabled on the LCVP only; release-on-entry \
                     sleep-risk mitigation, requires runtime validation"
                        .to_owned(),
                );
            }
        }
        let hints;
        (data, hints) = pc_vehicle_hints(data)?;
        rep.extend(hints.into_iter().map(|l| format!("PC hint: {l}")));
        if spec.name == "zero" || spec.name == "corsair" {
            let cams;
            (data, cams) = pc_pilot_camera(data, &ctx.stock("objects/vehicles/air/ah60/ah60.dbx")?)?;
            rep.extend(cams.into_iter().map(|l| format!("PC pilot camera: {l}")));
        }
        if spec.horn_weapon.as_deref() == Some(stem.as_str()) {
            let horn;
            (data, horn) = horn_weapon(
                &bf,
                data,
                &ctx.stock(&format!("{HORN_DONOR}.dbx"))?,
                &spec.name,
                spec.horn_input.as_deref(),
            )?;
            rep.extend(horn.into_iter().map(|l| format!("horn: {l}")));
        }
        if let (Some(vn), true) = (&spec.vehicle_name, spec.horn_weapon.as_deref() == Some(stem.as_str())) {
            let spelling;
            (data, spelling) = vehicle_name(&data, vn)?;
            rep.push(format!("name: {spelling}"));
        }
        let huds;
        (data, huds) = hud_type(data)?;
        rep.extend(huds.into_iter().map(|h| format!("hud type: {h}")));
        out.write(k, data);
        let count = |w: &str| rep.iter().filter(|r| r.starts_with(w)).count();
        out.say(format!(
            "  {}: {} fields added, {} left out, {} substituted, {} nulled, {untemplated} instance(s) of a type with \
             no template (kept)",
            last(k),
            count("added"),
            count("left out "),
            count("substituted"),
            count("nulled")
        ));
        report.dbxport.insert(k.clone(), rep.into());
    }
    if let Some(asset) = &spec.physics {
        let changes = plane_materials(ctx, asset, out)?;
        report.dbxport.insert(
            "part_materials".into(),
            changes
                .iter()
                .map(|(a, b, c)| json!([a, b, c]))
                .collect::<Vec<_>>()
                .into(),
        );
    }
    if !spec.seat_swaps.is_empty() {
        let swaps = anims::convert_pairs(ctx, out, &spec.seat_swaps)?;
        let trees = anims::clone_trees(ctx, out, &spec.seat_trees, &swaps)?;
        for k in &parts {
            let Some(x) = out.get(k).cloned() else { continue };
            if !trees.iter().any(|(old, _)| contains(&x, old.as_bytes())) {
                continue;
            }
            let mut f = tree::parse(&x, k)?;
            let rk = f.intern("ref");
            let map: Vec<(u32, u32)> = trees.iter().map(|(a, b)| (f.intern(a), f.intern(b))).collect();
            for r in &mut f.roots {
                fix_refs(r, rk, &map);
            }
            out.write(k, tree::write(&f, k)?);
            let names: Vec<&str> = trees.iter().map(|(_, v)| v.rsplit('/').nth(1).unwrap_or("")).collect();
            out.say(format!("  {}: seat trees -> {}", last(k), names.join(", ")));
        }
    }
    if spec.name == "hmg30_tripod" {
        build_stationary_hmg_controls(ctx, out)?;
        let lines = build_hmg_sound(ctx, out)?;
        report.dbxport.insert("30cal sound".into(), lines.into());
    }
    Ok(report)
}

fn fix_refs(e: &mut frostbite_core::dbx::Element, rk: u32, map: &[(u32, u32)]) {
    for a in &mut e.attributes {
        if a.0 != rk {
            continue;
        }
        if let Some((_, n)) = map.iter().find(|(o, _)| *o == a.1) {
            a.1 = *n;
        }
    }
    if let Body::Container(cs) = &mut e.body {
        for c in cs {
            fix_refs(c, rk, map);
        }
    }
}

/// Every vehicle of `only` (all when empty) into one output with its `<name>.json`.
///
/// # Errors
/// A vehicle's build failing.
pub fn build_all(
    ctx: &Ctx<'_>,
    havok: &HavokExeData,
    only: &[String],
    log: &mut dyn FnMut(&str),
) -> Result<Out, Bf1943Error> {
    let mut out = Out::default();
    for spec in vehicles() {
        if !only.is_empty() && !only.contains(&spec.name) {
            continue;
        }
        log(&spec.name);
        let at = out.log.len();
        let report = build(ctx, havok, &spec, &mut out)?;
        for l in out.log.get(at..).unwrap_or(&[]) {
            log(l);
        }
        out.write(&format!("{}.json", spec.name), report.json().into_bytes());
    }
    Ok(out)
}
