//! `bf1943_fx.py`: Battlefield 1943's effects and sounds that BFBC2 lacks, for what the other drivers port (the
//! vehicles' engines and guns, the objects' destruction, the level's airfield light). Runs before the drivers that
//! name them: their references resolve to these ([`build`]'s partitions, `bf1943_fx.ported()`) instead of a stand-in
//! or null.
//!
//! - effects: the effect porter's `port_many` over [`effects`] (each effect, the emitter documents it plays - BF1943
//!   keeps them per level: Wake's copy, or another level's where Wake has none -, their textures) on BFBC2's effect /
//!   emitter templates, DICE's schema checked.
//! - sounds: the sound porter (`wake_level.port_sounds`) over [`SOUNDS`] and the sounds the effects reach, every wave
//!   converted, on BFBC2's sounds of the same roles as templates ([`SOUND_DONORS`]).
//!
//! The output folder gets the partitions, textures and waves and `fx.json` (the manifest: the effects, the sounds,
//! the partitions written, the report and the port records).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use x360_frostbite::dbxport::{SiKey, SiVal};
use x360_frostbite::effectport::{self, PortContext, Schema, Stock as _};
use x360_frostbite::soundport;

use super::{Ctx, PyJson, StockIx, fail};
use crate::Bf1943Error;

/// The level whose emitter copies the effects take (`LEVEL`).
pub const LEVEL: &str = "levels/wake_island_s";
/// The level's resource prefix (`wake_level.RES`).
pub const RES: &str = "levels/wake_island_s/";
/// The manifest's name in the output folder.
pub const MANIFEST: &str = "fx.json";

const E: &str = "effects/";
const F: &str = "fx/";
const S: &str = "sound/beach_sfx/";

/// The effects BF1943's partitions the other drivers port name and neither game has (`EFFECTS`), each with what names
/// it in the Python.
const EFFECTS: &[(&str, &str)] = &[
    // these sound-named partitions are EffectAsset graphs (audio + tracer emitters), not SoundTemplates
    ("", "sound/beach_sfx/weapons/gen bofors aa/bsfx_we_genboforsaa_1pfirefx"),
    (
        "",
        "sound/beach_sfx/weapons/gen bofors aa/bsfx_we_genboforsaa_projectilefx",
    ),
    // objects' destruction
    (E, "destruction/effect_treedestruction_01"),
    (E, "destruction/generic/house/debris/metal/effect_metalrods_m_01"),
    (
        E,
        "destruction/specific/street_objects/roadsigns/effect_roadsignoffsetdestruction_01",
    ),
    (E, "impacts/metal/effect_impact_metal_s_01"),
    (E, "tests/effect_smokeambienttest_01"),
    // the Zero's wings
    (E, "destruction/specific/vehicle/zero/effect_vehicle_zero_leftwing"),
    (E, "destruction/specific/vehicle/zero/effect_vehicle_zero_rightwing"),
    // detonations
    (E, "detonations/detonation/artydetonation"),
    (E, "detonations/gasexplosionground/effect_gasexplosionground_l_01"),
    (E, "detonations/gasexplosionground/effect_gasexplosionground_m_01"),
    // muzzle flashes and tracers
    (E, "weapons/muzzleflashes/m/effect_muzzle_hmg"),
    (E, "weapons/muzzleflashes/s/effect_muzzleflashgeneric_3p_s_04"),
    (E, "weapons/muzzleflashes/l/bofors_3p_effect"),
    (E, "weapons/muzzleflashes/l/effect_muzzleflashgeneric_l_01"),
    (E, "weapons/muzzleflashes/m/effect_muzzle_cannon_1p_m_01"),
    (E, "weapons/muzzleflashes/s/effect_muzzleflashgeneric_1p_s_04"),
    (E, "weapons/muzzleflashes/s/effect_muzzleflashgeneric_3p_s_01"),
    (E, "weapons/tracers/effect_tracer_beachsniper"),
    // the Sherman's shell in flight (under sound/; ported as an effect)
    ("", "sound/beach_sfx/weapons/gen 75 mm/bsfx_we_gen75mm_projectilefx"),
    // vehicles: the planes' engine-start puff, the LCVP's propeller spray, bow spray and wake streaks
    (F, "vehicles/exhaust/large/fx_exhaust_smokez_l_planestart"),
    (E, "vehicles/waterinteraction/propellerspray/effect_propellerspray_01"),
    (F, "vehicles/waterinteraction/waterspray/fx_waterint_waterspray_m"),
    (
        F,
        "vehicles/waterinteraction/waterstreaks/frontstreaks/fx_waterstreaks_front_m",
    ),
    (
        F,
        "vehicles/waterinteraction/waterstreaks/rearstreaks/fx_waterstreaks_rear_m",
    ),
    // the level: the airfield's position light
    (E, "gameplay/positionlight/effect_poslight_big"),
    // the out-of-bounds shelling's trail
    (E, "weapons/rockettrails/effect_artillery_trail"),
];

/// Existing PC effects whose dependencies are absent from every stock bundle: the BF1943 effect and its level-scoped
/// emitters ported again as one dependency set (`REPAIR_EFFECTS`).
const REPAIR_EFFECTS: &[(&str, &str)] = &[(
    E,
    "destruction/specific/vegetation/trees/palmtree/effect_palmtree_branchwithleaves_01",
)];

/// The sound partitions (`SOUNDS`; the effects' own come with them).
pub const SOUNDS: &[(&str, &str)] = &[
    (S, "vehicles/sherman/bsfx_ve_sherman_engine"),
    (S, "vehicles/sherman/bsfx_ve_sherman_engine_simple"),
    (S, "weapons/gen 75 mm/bsfx_we_gen75mm_1pfirefx"),
    (S, "weapons/gen coax/bsfx_we_coax_1psmgfirefx"),
    (S, "weapons/gen 30 cal/bsfx_we_gen30cal_rvbfx"),
    (S, "vehicles/zero/bsfx_ve_zero_engine_01"),
    (S, "vehicles/zero/bsfx_ve_zero_engine_simple_01"),
    (S, "vehicles/corsair/bsfx_ve_corsair_engine_01"),
    (S, "vehicles/corsair/bsfx_ve_corsair_engine_simple_01"),
    (S, "vehicles/higgins/bsfx_ve_higgins_engine"),
    (S, "vehicles/higgins/bsfx_ve_higgins_engine_simple"),
    ("", "sound/beach_music/bmus_radious"),
    (S, "vehicles/kurogane/bsfx_ve_kurogane_engine"),
    (S, "vehicles/kurogane/bsfx_ve_kurogane_engine_simple"),
    ("", "sound/beach_music/bmus_radiojp"),
    (S, "weapons/jp arisaka sniper/bsfx_we_arisakasniper_firefx"),
    (S, "weapons/us 1903 sniper/bsfx_we_1903sniper_firefx"),
    (S, "weapons/gen wrench/bsfx_we_wrench_repair"),
    (S, "vehicles/chiha/bsfx_ve_chiha_engine"),
    (S, "vehicles/chiha/bsfx_ve_chiha_engine_simple"),
    (S, "vehicles/willys_jeep/jeep_carhorn"),
    (S, "vehicles/kurogane/bsfx_ve_kurogane_horn"),
    ("", "sound/ui/game_vehicle_health_critical"),
    (S, "weapons/gen 30 cal/bsfx_we_gen30cal_smgfirefx"),
    ("", "sound/character/clothing/clothes_sprint_common"),
    (S, "ambiences/objects/bsfx_amb_object_antenna"),
    (S, "ambiences/objects/bsfx_amb_object_bunker"),
    (S, "ambiences/objects/bsfx_amb_shed"),
    (S, "ambiences/objects/bsfx_amb_smallroom"),
    (S, "ambiences/objects/bsfx_amb_woodenbridge"),
];

/// BFBC2 sound partitions of the same roles: the templates (`SOUND_DONORS`, after `wake_level.SOUND_DONORS`).
pub const SOUND_DONORS: &[&str] = &[
    "sound/beach_sfx/vehicles/willys_jeep/bsfx_ve_jeep_willys_engine",
    "sound/beach_sfx/vehicles/willys_jeep/bsfx_ve_jeep_willys_engine_simple",
    "sound/vehicles/vietnam/m48/m48_engine_full",
    "sound/vehicles/vietnam/m48/m48_engine_simple",
    "sound/vehicles/vietnam/pbr_mkii/old_boat_full",
    "sound/vehicles/air/ah60/ah60_helicopter_engine_3p",
    "effects/weapons/soundeffects/57mm_cannon_firing_sound",
    "sound/weapons/reflections/reflections_762mm_01",
    "sound/radio/vietnam/us_radio_m151a1",
    "sound/beach_sfx/weapons/gen 75 mm/bsfx_we_gen75mm_turretrotate",
    "sound/vehicles/land/horns/humvee_horn",
    "sound/vehicles/warnings/helicopter_low_health",
];

/// `wake_level.SOUND_DONORS`: the level's default sound donors, before the caller's.
pub const LEVEL_SOUND_DONORS: &[&str] = &[
    "levels/mp_005/mp05_ambient_sounds",
    "sound/music/rome/menu_and_loading/loading_music_mp_05_wave",
];

/// `wake_level.SOUND_LAST_DONORS`: templates for the types the pool lacks, taken last (a `SoundSourceConeEmitter`).
pub const SOUND_LAST_DONORS: &[&str] = &["sound/weapons/handheld/jp_nambu_type_100/jp_nambu_fire_01"];

fn joined(v: &[(&str, &str)]) -> Vec<String> {
    v.iter().map(|(a, b)| format!("{a}{b}")).collect()
}

/// `EFFECTS + REPAIR_EFFECTS`.
#[must_use]
pub fn effects() -> Vec<String> {
    let mut v = joined(EFFECTS);
    v.extend(joined(REPAIR_EFFECTS));
    v
}

/// `wake_level.SOUND_STAND_INS`: the materials partition is the level's.
#[must_use]
pub fn sound_stand_ins() -> HashMap<SiKey, SiVal> {
    HashMap::from([(
        SiKey::Target("materials/materials".to_owned()),
        SiVal::Ref(format!("{RES}materials_xenon/*")),
    )])
}

/// `wake_level.port_sounds(ix, src, roots, out, log, donors, later)`: the BF1943 sound partitions under `roots` (and
/// those they name under `sound/` and the level's resources) that BFBC2 lacks, ported into `out` with their waves.
///
/// # Errors
/// The sound porter's.
pub fn port_sounds(
    ctx: &Ctx<'_>,
    roots: Vec<String>,
    out: &Path,
    donors: &[&str],
    later: BTreeMap<String, String>,
    log: &mut dyn FnMut(&str),
) -> Result<Vec<String>, Bf1943Error> {
    let spec = soundport::Spec {
        roots,
        out: out.to_string_lossy().into_owned(),
        donors: LEVEL_SOUND_DONORS
            .iter()
            .chain(donors)
            .map(|s| (*s).to_owned())
            .collect(),
        last_donors: SOUND_LAST_DONORS.iter().map(|s| (*s).to_owned()).collect(),
        follow: vec!["sound/".to_owned(), RES.to_owned()],
        stand_ins: sound_stand_ins(),
        later,
    };
    let pctx = PortContext {
        rules: &ctx.rules,
        catalogue: Some(ctx.cat.port_view(ctx.defaults())),
    };
    soundport::port_sounds(ctx.src, &StockIx(ctx.ix), &spec, &pctx, &mut |m| {
        log(m);
        Ok(())
    })
    .map_err(|e| Bf1943Error::Pipeline(format!("sounds: {e}")))
}

fn write(out: &Path, name: &str, data: &[u8]) -> Result<(), Bf1943Error> {
    let mut p = out.to_path_buf();
    p.extend(name.split('/'));
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| Bf1943Error::Pipeline(format!("{}: {e}", d.display())))?;
    }
    std::fs::write(&p, data).map_err(|e| Bf1943Error::Pipeline(format!("{}: {e}", p.display())))
}

fn record_json(r: &effectport::Record) -> PyJson {
    PyJson::Obj(vec![
        ("path".into(), PyJson::s(&r.path)),
        ("action".into(), PyJson::s(&r.action)),
        ("old".into(), PyJson::opt(r.old.as_ref())),
        ("new".into(), PyJson::opt(r.new.as_ref())),
        ("source".into(), PyJson::opt(r.source.as_ref())),
        ("step".into(), PyJson::opt(r.step.as_ref())),
        ("note".into(), PyJson::opt(r.note.as_ref())),
        ("partition".into(), PyJson::opt(r.partition.as_ref())),
        ("text".into(), PyJson::opt(r.text.as_ref())),
    ])
}

/// `bf1943_fx.build(ix, src)`: ports the effects and sounds into `out` (an empty folder) with the manifest; returns
/// the partitions written (lower case), what the other drivers' references resolve to.
///
/// # Errors
/// An effect or sound that is not BF1943-only (or a repair effect either game lacks), a port that fails, a file that
/// cannot be written.
pub fn build(ctx: &Ctx<'_>, out: &Path, log: &mut dyn FnMut(&str)) -> Result<Vec<String>, Bf1943Error> {
    let effects = effects();
    let sounds = joined(SOUNDS);
    let ix = StockIx(ctx.ix);
    let here = |e: &str| ctx.src.has(&format!("{e}.dbx"));
    let theirs = |e: &str| ix.locate(&format!("{e}.dbx")).is_some();
    let missing: Vec<String> = joined(EFFECTS)
        .into_iter()
        .chain(sounds.iter().cloned())
        .filter(|e| !here(e) || theirs(e))
        .collect();
    let missing_repairs: Vec<String> = joined(REPAIR_EFFECTS)
        .into_iter()
        .filter(|e| !here(e) || !theirs(e))
        .collect();
    if !missing_repairs.is_empty() {
        return fail(format!(
            "bf1943_fx: repair effects need both source and PC definitions: {missing_repairs:?}"
        ));
    }
    if !missing.is_empty() {
        return fail(format!(
            "bf1943_fx: not BF1943-only partitions (in neither game, or BFBC2 has them): {missing:?}"
        ));
    }
    let pctx = PortContext {
        rules: &ctx.rules,
        catalogue: Some(ctx.cat.port_view(ctx.defaults())),
    };
    let (files, rep) = effectport::port_many(ctx.src, &ix, &effects, LEVEL, &pctx, Schema::Error, &mut |m| {
        log(m);
        Ok(())
    })
    .map_err(|e| Bf1943Error::Pipeline(format!("effects: {e}")))?;
    for (name, data) in &files.items {
        write(out, name, data)?;
    }
    let dbx = files.items.iter().filter(|(n, _)| n.ends_with(".dbx")).count();
    let mut report = vec![format!(
        "effects: {}, {} files ({dbx} partitions)",
        effects.len(),
        files.items.len()
    )];
    report.extend(
        rep.records
            .iter()
            .filter(|r| r.action == "level")
            .map(|r| r.text.clone().unwrap_or_default().trim().to_owned()),
    );
    report.extend(
        rep.records
            .iter()
            .filter(|r| matches!(r.action.as_str(), "nulled" | "missing" | "schema" | "untemplated"))
            .map(|r| format!("  {}", r.line())),
    );
    let roots: Vec<String> = sounds
        .iter()
        .cloned()
        .chain(effectport::sounds_of(&rep))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let ported = port_sounds(ctx, roots.clone(), out, SOUND_DONORS, BTreeMap::new(), &mut |m| {
        report.push(m.to_owned());
    })?;
    report.push(format!(
        "sounds: {} roots ({} the effects reach), {} partitions",
        roots.len(),
        roots.len() - sounds.len(),
        ported.len()
    ));
    let parts: Vec<String> = files
        .items
        .iter()
        .filter(|(n, _)| n.to_lowercase().ends_with(".dbx"))
        .map(|(n, _)| n[..n.len() - 4].to_lowercase())
        .chain(ported.iter().map(|p| p.to_lowercase()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let manifest = PyJson::Obj(vec![
        ("effects".into(), PyJson::strs(&effects)),
        ("sounds".into(), PyJson::strs(&sounds)),
        ("partitions".into(), PyJson::strs(&parts)),
        ("report".into(), PyJson::strs(&report)),
        (
            "records".into(),
            PyJson::List(
                rep.records
                    .iter()
                    .filter(|r| r.action != "template" && r.action != "added")
                    .map(record_json)
                    .collect(),
            ),
        ),
    ]);
    write(out, MANIFEST, manifest.dump(1).as_bytes())?;
    for l in &report {
        log(l);
    }
    Ok(parts)
}

/// `bf1943_fx.ported()`: the partitions a run wrote into `out` (its manifest), lower case; empty before the first
/// run.
///
/// # Errors
/// A manifest that exists but does not read (a half-written one from a crashed run).
pub fn ported(out: &Path) -> Result<std::collections::HashSet<String>, Bf1943Error> {
    let p = out.join(MANIFEST);
    if !p.is_file() {
        return Ok(std::collections::HashSet::new());
    }
    let v: serde_json::Value = std::fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| Bf1943Error::Pipeline(format!("{}: not a manifest", p.display())))?;
    Ok(v.get("partitions")
        .and_then(serde_json::Value::as_array)
        .map_or_else(std::collections::HashSet::new, |a| {
            a.iter().filter_map(|x| x.as_str().map(str::to_lowercase)).collect()
        }))
}
