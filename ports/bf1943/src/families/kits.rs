//! Project OPFOR's `kits.py` (round BF43-P4K, task BF43-PORT-15): the WW2 kits - the US Marines' and the IJN Special
//! Landing Forces' four classes and their two teams - as the `kits` root, byte for byte.
//!
//! Each kit is a copy of the Vietnam DLC's multiplayer kit of its class under `Objects/Soldiers/WW2_US|WW2_JP/<class>`
//! (new partition and instance guids), with Battlefield 1943's soldier of the class as its body (the `soldiers` root's
//! `soldiers.json`), the campaign soldier's eye joints and face, the Japanese soldiers' voice on the Japanese kits,
//! `DefaultSoldierSound_WW2` (Vietnam's with BF1943's sprint sound from the `bf1943_fx` root), BF1943's kit bag as its
//! death pickup ([`super::kitbags`]) and the user's loadout (the weapons roots' partitions). The teams
//! `Objects/Teams/WW2_US|WW2_JP` list the kits. Every partition is DbxEdit's XML edit of the copy, imported like it.

#![allow(
    clippy::too_many_lines,
    clippy::many_single_char_names,
    reason = "kits.py, step for step, with the Python reference's names"
)]

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use regex::{NoExpand, Regex};
use x360_frostbite::dbxedit;

use super::anims::{dbxedit_run, xml};
use super::kitbags::{self, Pickup};
use super::rifles::dbxedit_xml;
use super::soldiers::{self, perr};
use super::{Ctx, Out, fail, ww2_guid};
use crate::Bf1943Error;

/// The weapons roots the kits name partitions from, in the order `Refs` takes them.
pub const BUILT: [&str; 7] = ["weapons", "scopes", "bf1943", "melee", "m1897", "type38", "type100"];
const CLASSES: [&str; 4] = ["Assault", "Demolition", "Support", "Recon"];
const SOUND_SRC: &str = "objects/soldiers/common/defaultsoldiersound_vietnam";
const SOUND_NEW: &str = "Objects/Soldiers/Common/DefaultSoldierSound_WW2";
const SPRINT: &str = "sound/character/clothing/clothes_sprint_common";
const EYE_MAP: &str = "characters/influencemaps/eyes";
const EYE_BONES: [&str; 6] = [
    "RightUpperLid",
    "RightLowerLid",
    "RightEye",
    "LeftUpperLid",
    "LeftLowerLid",
    "LeftEye",
];
const PICKUP_SET: [&str; 3] = ["UseWeaponMesh", "TimeToLive", "HasAutomaticAmmoPickup"];
const PICKUP_SAME: [&str; 4] = [
    "UnspawnOnPickup",
    "InteractionRadius",
    "IgnoreNullWeaponSlots",
    "ForceWeaponSlotSelection",
];

fn re(p: &str) -> Result<Regex, Bf1943Error> {
    Regex::new(p).map_err(perr)
}

fn cap(p: &str, x: &str, what: &str) -> Result<String, Bf1943Error> {
    re(p)?
        .captures(x)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_owned())
        .ok_or_else(|| perr(format!("{what}: no {p:?} in the partition")))
}

// ------------------------------------------------------------------------------------------------ the plan

/// The weapons (partition names), `W`.
fn weapon(key: &str) -> Option<String> {
    const H: &str = "Objects/Weapons/Handheld";
    let b = |p: &str| format!("{H}/Beach/{p}");
    let v = |p: &str| format!("{H}/Vietnam/{p}");
    Some(match key {
        "garand" => b("M1Garand/M1Garand_WW2"),
        "garand_bayonet" => b("M1Garand_Bayonet/M1Garand_Bayonet"),
        "garand_scoped" => b("M1Garand_Scoped/M1Garand_Scoped"),
        "m7" => b("M1Garand_rgl/M1Garand_rgl"),
        "m9a1" => b("M1Garand_rgl_M9A1/M1Garand_rgl_M9A1"),
        "m22" => b("M1Garand_rgl_M22/M1Garand_rgl_M22"),
        "type2_rg" => b("Type5_rgl_Type2/Type5_rgl_Type2"),
        "type94_rg" => b("Type5_rgl_Type94/Type5_rgl_Type94"),
        "m1_bayonet" => b("M1Garand_Bayonet/M1Garand_Bayonet_Melee"),
        "m1903" => b("US_Springfield1903_Iron/Springfield1903_Iron"),
        "m1903_bayonet" => b("US_Springfield1903_Bayonet/Springfield1903_Bayonet"),
        "m1903_scoped" => b("US_Springfield1903/Springfield1903"),
        "m1905_bayonet" => b("US_Springfield1903_Bayonet/Springfield1903_Bayonet_Melee"),
        "thompson" => b("Thompson/Thompson_WW2"),
        "m1897" => b("US_shg_M1897/US_shg_M1897"),
        "m2_flamethrower" => v("NAM_Flamethrower_M1/NAM_Flamethower_M1_WW2"),
        "m1911" => b("M1911A1/M1911A1_WW2"),
        "bazooka" => b("M18/M18"),
        "kabar" => v("NAM_Knife_US/NAM_Knife_US_WW2"),
        "mk2" => b("US_Pineapple_Gren/Mk2_Grenade"),
        "type5" => b("Jap_Type5/Type5_Rifle"),
        "type5_bayonet" => b("Jap_Type5_Bayonet/Type5_Bayonet"),
        "type5_scoped" => b("Jap_Type5_Scoped/Type5_Scoped"),
        "type5_rgl" => b("Type5_rgl/Type5_rgl_Type97"),
        "type5_type30" => b("Jap_Type5_Bayonet/Type5_Bayonet_Melee"),
        "type38" => b("Jap_Type38/Type38"),
        "type38_bayonet" => b("Jap_Type38/Type38_Bayonet"),
        "type38_scoped" => b("Jap_Type38/Type38_Scoped"),
        "type38_type30" => b("Jap_Type38/Type38_Bayonet_Melee"),
        "nambu100" => b("Nambu100/Nambu100_WW2"),
        "type100_flamethrower" => b("Jap_Type100_Flamethrower/Type100_Flamethrower"),
        "nambu14" => b("Jap_Nambu_Pistol/Nambu_Pistol_WW2"),
        "m18" => b("M18/M18_jap_WW2"),
        "shingunto" => b("Jap_Shingunto_Knife/Jap_Shingunto_Knife_WW2"),
        "type97" => b("Jap_Type97_Gren/Type97_Grenade"),
        "k98" => b("K98_Iron/K98_Iron"),
        "k98_scoped" => b("K98/K98"),
        "k98_bayonet" => b("K98_Bayonet/K98_Bayonet"),
        "s84_bayonet" => b("K98_Bayonet/K98_Bayonet_Melee"),
        "ppsh" => v("NAM_smg_PPSH/NAM_smg_PPSH_WW2"),
        "tt33" => v("NAM_hg_TT33/NAM_hg_TT33_WW2"),
        "tnt" => v("NAM_Gadget_TNT/NAM_Gadget_TNT_WW2"),
        "ammobox" => v("NAM_Gadget_Ammobox/NAM_Gadget_Ammobox_WW2"),
        "at_mine" => v("NAM_AT_Mine/NAM_AT_Mine_WW2"),
        "blowtorch" => v("NAM_Gadget_Wrench/NAM_Gadget_Wrench_WW2"),
        "wrench_us" => b("Wrench/Wrench"),
        "wrench_jp" => b("Wrench/Wrench_Jap"),
        "syringe" => v("NAM_Gadget_Defib/NAM_Gadget_Defib_WW2"),
        "medkit" => v("NAM_Gadget_Medkit/NAM_Gadget_Medkit_WW2"),
        "mortar" => v("NAM_Gadget_Mortar/NAM_Gadget_Mortar_WW2"),
        "longknife" => b("US_LongKnife_knife/us_longknife_knife"),
        _ => return None,
    })
}

/// Every weapon key, in `W`'s order.
const W_KEYS: [&str; 51] = [
    "garand",
    "garand_bayonet",
    "garand_scoped",
    "m7",
    "m9a1",
    "m22",
    "type2_rg",
    "type94_rg",
    "m1_bayonet",
    "m1903",
    "m1903_bayonet",
    "m1903_scoped",
    "m1905_bayonet",
    "thompson",
    "m1897",
    "m2_flamethrower",
    "m1911",
    "bazooka",
    "kabar",
    "mk2",
    "type5",
    "type5_bayonet",
    "type5_scoped",
    "type5_rgl",
    "type5_type30",
    "type38",
    "type38_bayonet",
    "type38_scoped",
    "type38_type30",
    "nambu100",
    "type100_flamethrower",
    "nambu14",
    "m18",
    "shingunto",
    "type97",
    "k98",
    "k98_scoped",
    "k98_bayonet",
    "s84_bayonet",
    "ppsh",
    "tt33",
    "tnt",
    "ammobox",
    "at_mine",
    "blowtorch",
    "wrench_us",
    "wrench_jp",
    "syringe",
    "medkit",
    "mortar",
    "longknife",
];

/// A side's weapons (`SIDE`): the rifles and what follows them, pistol, knife, grenade, anti-tank, wrench.
struct Side {
    rifles: &'static [(&'static str, &'static [(&'static str, u8)])],
    pistol: &'static str,
    knife: &'static str,
    grenade: &'static str,
    at: &'static str,
    wrench: &'static str,
}

const US: Side = Side {
    rifles: &[
        ("garand", &[("m7", 2), ("m9a1", 2), ("m22", 2)]),
        ("garand_bayonet", &[]),
        ("garand_scoped", &[]),
        ("m1903", &[]),
        ("m1903_bayonet", &[]),
        ("m1903_scoped", &[]),
    ],
    pistol: "m1911",
    knife: "longknife",
    grenade: "mk2",
    at: "bazooka",
    wrench: "wrench_us",
};
const JP: Side = Side {
    rifles: &[
        ("type5", &[("type5_rgl", 2), ("type2_rg", 2), ("type94_rg", 2)]),
        ("type5_bayonet", &[]),
        ("type5_scoped", &[]),
        ("type38", &[]),
        ("type38_bayonet", &[]),
        ("type38_scoped", &[]),
    ],
    pistol: "nambu14",
    knife: "shingunto",
    grenade: "type97",
    at: "m18",
    wrench: "wrench_jp",
};

fn side_of(side: &str) -> &'static Side {
    if side == "US" { &US } else { &JP }
}

/// Players only, every class.
const BOTH: [&str; 4] = ["k98", "k98_scoped", "k98_bayonet", "ppsh"];
/// The melee weapon a primary carries.
const MELEE: [(&str, &str); 5] = [
    ("garand", "m1_bayonet"),
    ("m1903", "m1905_bayonet"),
    ("k98", "s84_bayonet"),
    ("type5", "type5_type30"),
    ("type38", "type38_type30"),
];

fn melee(side: &str, primary: &str) -> &'static str {
    for (prefix, w) in MELEE {
        if primary == prefix || primary.starts_with(&format!("{prefix}_")) {
            return w;
        }
    }
    side_of(side).knife
}

fn not_recon(side: &str) -> &'static [&'static str] {
    if side == "US" {
        &["thompson", "m1897", "m2_flamethrower"]
    } else {
        &["nambu100", "type100_flamethrower"]
    }
}

fn default_primary(side: &str, kit: &str) -> &'static str {
    match (side, kit) {
        ("US", "Assault") => "garand",
        ("US", "Demolition") => "thompson",
        ("US", "Support") => "m1897",
        ("US", _) => "m1903_scoped",
        (_, "Assault") => "type5",
        (_, "Demolition") => "nambu100",
        (_, "Support") => "type38",
        _ => "type38_scoped",
    }
}

fn body_of(side: &str, kit: &str) -> &'static str {
    match (side, kit) {
        ("US", "Assault") => "us_rifleman",
        ("US", "Demolition" | "Support") => "us_infantry",
        ("US", _) => "us_scout",
        (_, "Assault") => "jap_rifleman",
        (_, "Demolition" | "Support") => "jap_infantry",
        _ => "jap_scout",
    }
}

/// `gadgets(side, kit)`: (gadget 1 default, alternatives, gadget 2 default, alternatives).
fn gadgets(side: &str, kit: &str) -> (&'static str, Vec<&'static str>, &'static str, Vec<&'static str>) {
    let s = side_of(side);
    match kit {
        "Assault" => ("tnt", vec![], "ammobox", vec![]),
        "Demolition" => (s.at, vec!["at_mine"], "blowtorch", vec![s.wrench]),
        "Support" => ("syringe", vec![], "medkit", vec![]),
        _ => ("tnt", vec![], "mortar", vec![]),
    }
}

/// An unlock: (weapon, slot, selectable, bundled).
type Unlock = (&'static str, u8, bool, bool);

/// `loadout(side, kit)`: the 9 default weapons and the unlocks.
fn loadout(side: &str, kit: &str) -> ([Option<&'static str>; 9], Vec<Unlock>) {
    let s = side_of(side);
    let primary = default_primary(side, kit);
    let (g1, g1_alt, g2, g2_alt) = gadgets(side, kit);
    let weapons = [
        Some(primary),
        Some(s.pistol),
        Some(g1),
        None,
        None,
        Some(g2),
        None,
        Some(melee(side, primary)),
        Some(s.grenade),
    ];
    let mut unlocks: Vec<Unlock> = Vec::new();
    for (rifle, follow) in s.rifles {
        unlocks.push((rifle, 0, true, false));
        unlocks.extend(
            follow
                .iter()
                .filter(|(_, slot)| *slot != 2 || kit == "Assault")
                .map(|(w, slot)| (*w, *slot, false, true)),
        );
        unlocks.push((melee(side, rifle), 7, false, true));
    }
    let mut others: Vec<&'static str> = if kit == "Recon" {
        Vec::new()
    } else {
        not_recon(side).to_vec()
    };
    others.extend(BOTH);
    for w in others {
        unlocks.push((w, 0, true, false));
        unlocks.push((melee(side, w), 7, false, true));
    }
    unlocks.push((s.pistol, 1, true, false));
    unlocks.push(("tt33", 1, true, false));
    for w in std::iter::once(g1).chain(g1_alt) {
        unlocks.push((w, 2, true, false));
    }
    for w in std::iter::once(g2).chain(g2_alt) {
        unlocks.push((w, 5, true, false));
    }
    (weapons, unlocks)
}

// ------------------------------------------------------------------------------------------------ references

/// `Refs`: a partition's reference text, the built roots' first, then the game's.
struct Refs<'c> {
    ctx: &'c Ctx<'c>,
    files: HashMap<String, PathBuf>,
    memo: Mutex<HashMap<String, String>>,
}

impl<'c> Refs<'c> {
    fn new(ctx: &'c Ctx<'c>, ww2: &Path) -> Self {
        let mut files = HashMap::new();
        for root in BUILT {
            let top = ww2.join(root);
            let mut stack = vec![top.clone()];
            while let Some(d) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&d) else { continue };
                let mut ents: Vec<_> = rd.flatten().collect();
                ents.sort_by_key(std::fs::DirEntry::file_name);
                for e in ents {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.to_string_lossy().to_lowercase().ends_with(".dbx")
                        && !d.to_string_lossy().contains("_work")
                        && let Ok(rel) = p.strip_prefix(&top)
                    {
                        let r = rel.to_string_lossy().replace('\\', "/");
                        files
                            .entry(r[..r.len() - 4].to_lowercase())
                            .or_insert_with(|| p.clone());
                    }
                }
            }
        }
        Self {
            ctx,
            files,
            memo: Mutex::new(HashMap::new()),
        }
    }

    fn has(&self, name: &str) -> bool {
        let low = name.to_lowercase();
        self.files.contains_key(&low) || self.ctx.ix.read(&format!("{low}.dbx")).is_some()
    }

    fn data(&self, name: &str) -> Result<Vec<u8>, Bf1943Error> {
        if let Some(p) = self.files.get(&name.to_lowercase()) {
            return std::fs::read(p).map_err(|e| perr(format!("{}: {e}", p.display())));
        }
        self.ctx
            .ix
            .read(&format!("{}.dbx", name.to_lowercase()))
            .ok_or_else(|| perr(format!("{name}: neither built (run its tool) nor in the game")))
    }

    /// A weapon's reference: its `SoldierWeaponAsset`, else the partition's primary instance.
    fn reference(&self, name: &str) -> Result<String, Bf1943Error> {
        if let Some(r) = self.memo.lock().ok().and_then(|m| m.get(name).cloned()) {
            return Ok(r);
        }
        let x = xml(&self.data(name)?, name)?;
        let g = match re(r#"<instance guid="([^"]+)" type="GameSharedResources.SoldierWeaponAsset""#)?.captures(&x) {
            Some(c) => c[1].to_owned(),
            None => cap(r#"primaryInstance="([^"]+)""#, &x, name)?,
        };
        let r = format!("{}/{}", name.to_lowercase(), g.to_lowercase());
        if let Ok(mut m) = self.memo.lock() {
            m.insert(name.to_owned(), r.clone());
        }
        Ok(r)
    }

    fn weapon_ref(&self, key: &str) -> Result<String, Bf1943Error> {
        let Some(n) = weapon(key) else {
            return fail(format!("KeyError: {key}"));
        };
        self.reference(&n)
    }
}

// ------------------------------------------------------------------------------------------------ DbxEdit

/// `renamed(data, old, new)`: the partition under a new name (its name text, partition and instance guids).
fn renamed(data: &[u8], old: &str, new: &str) -> Result<Vec<u8>, Bf1943Error> {
    let x = xml(data, old)?;
    let own = re(r#"<field name="Name">([^<]+)</field>"#)?
        .captures_iter(&x)
        .map(|c| c[1].to_owned())
        .find(|s| s.to_lowercase() == old.to_lowercase());
    let (own, new_own) = if let Some(o) = own {
        (o, new.to_owned())
    } else {
        let leaf = old.rsplit('/').next().unwrap_or(old);
        let o = re(r#"<instance [^>]*id="([^"]+)""#)?
            .captures_iter(&x)
            .map(|c| c[1].to_owned())
            .find(|s| s.to_lowercase() == leaf)
            .ok_or_else(|| perr(format!("{old}: StopIteration")))?;
        (o, new.rsplit('/').next().unwrap_or(new).to_owned())
    };
    let part = cap(r#"<partition guid="([^"]+)""#, &x, old)?;
    let mut cmds = vec![
        format!("partguid={}", ww2_guid(new, &part)),
        format!("replace={own}|{new_own}"),
    ];
    for c in re(r#"<instance guid="([^"]+)""#)?.captures_iter(&x) {
        let g = &c[1];
        let n = ww2_guid(new, g);
        for (a, b) in [(g.to_owned(), n.clone()), (g.to_lowercase(), n.to_lowercase())] {
            if x.contains(&format!("\"{a}\"")) {
                cmds.push(format!("replace={a}|{b}"));
            }
        }
    }
    dbxedit_run(data, &cmds, new)
}

/// `write(x, new, like, work, types)`: the XML imported as the new partition, typed like `like` (and `types`).
fn write(x: &str, new: &str, like: &[u8], types: Option<&[u8]>, out: &mut Out) -> Result<Vec<u8>, Bf1943Error> {
    let reference = dbxedit::read(like).map_err(|e| perr(format!("{new}: {}", e.message)))?;
    let tf = match types {
        Some(t) => vec![dbxedit::read(t).map_err(|e| perr(format!("{new}: {}", e.message)))?],
        None => Vec::new(),
    };
    let (f, rep) = dbxedit::import(|| Ok(x.to_owned()), new, Some(&reference), &tf)
        .map_err(|e| perr(format!("{new}: import failed: {}", e.message)))?;
    if !rep.guesses.is_empty() {
        return fail(format!("{new}: {} value(s) typed by guess", rep.guesses.len()));
    }
    let d = dbxedit::serialize(&f).map_err(|e| perr(format!("{new}: {}", e.message)))?;
    out.write(&format!("{new}.dbx"), d.clone());
    Ok(d)
}

// ------------------------------------------------------------------------------------------------ the body

/// The one `SoldierAnimationTreeData` whose `Shared` tree is a third-person one: its instance text.
fn third_person_tree(x: &str) -> Result<String, Bf1943Error> {
    let inst =
        re(r#"(?s)<instance guid="[^"]+" type="GameSharedResources\.SoldierAnimationTreeData"[^>]*>.*?</instance>"#)?;
    let shared = re(r#"<field ref="([^"]*)" name="Shared""#)?;
    let mut hits = Vec::new();
    for m in inst.find_iter(x) {
        let t = m.as_str();
        let r = shared.captures(t).map_or_default(|c| c[1].to_owned());
        let head = r.rsplit_once('/').map_or(r.as_str(), |(a, _)| a);
        if head.contains("3p") {
            hits.push(t.to_owned());
        }
    }
    if hits.len() != 1 {
        return fail("Expected exactly one third-person soldier animation tree");
    }
    Ok(hits.remove(0))
}

fn field_ref(tree: &str, f: &str) -> Result<String, Bf1943Error> {
    cap(&format!(r#"<field ref="([^"]*)" name="{f}""#), tree, f)
}

fn static_joints(tree: &str) -> Result<String, Bf1943Error> {
    re(r#"(?s)<array name="StaticJoints"(?: />|>.*?</array>)"#)?
        .find(tree)
        .map(|m| m.as_str().to_owned())
        .ok_or_else(|| perr("no array[@name='StaticJoints']"))
}

/// `joints(tree)`: (bone index, translation text) per static joint.
fn joints(tree: &str) -> Result<Vec<(String, String)>, Bf1943Error> {
    let arr = static_joints(tree)?;
    let b: Vec<String> = re(r#"<field name="BoneIndex">([^<]*)</field>"#)?
        .captures_iter(&arr)
        .map(|c| c[1].trim().to_owned())
        .collect();
    let t: Vec<String> = re(r#"<complex name="Translation">([^<]*)"#)?
        .captures_iter(&arr)
        .map(|c| c[1].trim().to_owned())
        .collect();
    Ok(b.into_iter().zip(t).collect())
}

/// `eye_map_ref(data)`: the eye-only influence map's reference.
fn eye_map_ref(data: &[u8]) -> Result<String, Bf1943Error> {
    let x = xml(data, EYE_MAP)?;
    let prim = re(r#"(?s)<instance guid="([^"]+)" type="Animation\.InfluenceMapData"[^>]*>(.*?)</instance>"#)?;
    let Some(c) = prim.captures(&x) else {
        return fail("Eye mask is not on the native soldier skeleton");
    };
    let skel = re(r#"<field ref="([^"]*)" name="Skeleton""#)?
        .captures(&c[2])
        .map_or_default(|s| s[1].to_owned());
    if skel.split('/').rev().nth(1) != Some("ske01") {
        return fail("Eye mask is not on the native soldier skeleton");
    }
    let bones = re(r#"(?s)<instance guid="[^"]+" type="Animation\.InfluenceMapBoneData"[^>]*>(.*?)</instance>"#)?;
    let name = re(r#"<field name="BoneName">([^<]*)</field>"#)?;
    let weight = re(r#"<field name="Weight">([^<]*)</field>"#)?;
    let mut active = BTreeSet::new();
    for b in bones.captures_iter(&x) {
        let w = weight
            .captures(&b[1])
            .map(|c| c[1].to_owned())
            .ok_or_else(|| perr("an influence map bone without its Weight"))?;
        if w.trim().parse::<f64>().map_err(perr)? != 0.0 {
            active.insert(name.captures(&b[1]).map_or_default(|c| c[1].to_owned()));
        }
    }
    let want: BTreeSet<String> = EYE_BONES.iter().map(|s| (*s).to_owned()).collect();
    if active != want {
        return fail(format!("Eye mask affects unexpected bones ({active:?})"));
    }
    Ok(format!("{EYE_MAP}/{}", c[1].to_lowercase()))
}

fn validate_static_pose(data: &[u8], campaign: &str, eye_ref: &str) -> Result<(), Bf1943Error> {
    let current = third_person_tree(&xml(data, "kit")?)?;
    let source = third_person_tree(campaign)?;
    if field_ref(&current, "StaticPoseInfluenceMap")? != eye_ref {
        return fail("Third-person static pose lacks the resolved eye-only mask");
    }
    if joints(&current)? != joints(&source)? {
        return fail("Third-person eye joints differ from the campaign donor");
    }
    Ok(())
}

/// `body_parts(sp)`: the campaign soldier's body.
struct Body {
    m1: String,
    m3: String,
    hidable: String,
    kitjoints: String,
    pose: String,
    joints: String,
    face: String,
}

fn body_parts(sp: &str) -> Result<Body, Bf1943Error> {
    let m1 = cap(r#"(?s)<array name="Meshes1p">.*?ref="([^"]+)" name="Mesh""#, sp, "sp")?;
    let m3 = cap(r#"(?s)<array name="Meshes3p">.*?ref="([^"]+)" name="Mesh""#, sp, "sp")?;
    let hidable = re(r#"(?s)<array name="HidableMeshParts"(?: />|>.*?</array>)"#)?
        .find(sp)
        .map(|m| m.as_str().to_owned())
        .ok_or_else(|| perr("sp: no HidableMeshParts"))?;
    let tree = third_person_tree(sp)?;
    let joints = static_joints(&tree)?;
    let face = cap(
        r#"type="GameSharedResources.IndexedAnimationData"[^>]*>\s*<field ref="([^"]+)" name="AnimTree""#,
        sp,
        "sp",
    )?;
    Ok(Body {
        m1,
        m3,
        hidable,
        kitjoints: field_ref(&tree, "KitJointsAnimTree")?,
        pose: field_ref(&tree, "StaticPose")?,
        joints,
        face,
    })
}

// ------------------------------------------------------------------------------------------------ the sound

fn fx_ref(ww2: &Path, name: &str) -> Result<String, Bf1943Error> {
    let top = ww2.join("bf1943_fx");
    let mut stack = vec![top.clone()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(rel) = p.strip_prefix(&top)
                && rel.to_string_lossy().replace('\\', "/").to_lowercase() == format!("{name}.dbx")
            {
                let d = std::fs::read(&p).map_err(|er| perr(format!("{}: {er}", p.display())))?;
                let g = cap(r#"primaryInstance="([^"]+)""#, &xml(&d, name)?, name)?;
                return Ok(format!("{name}/{}", g.to_lowercase()));
            }
        }
    }
    fail(format!("{name}: not among bf1943_fx.py's ports (run it first)"))
}

/// {field: reference} of a soldier sound partition's `SoldierSoundData`.
fn sound_fields(data: &[u8]) -> Result<HashMap<String, String>, Bf1943Error> {
    let x = xml(data, SOUND_NEW)?;
    let body = cap(
        r#"(?s)type="GameSharedResources.SoldierSoundData"[^>]*>(.*?)</instance>"#,
        &x,
        SOUND_NEW,
    )?;
    Ok(re(r#"<field ref="([^"]+)" name="(\w+)" />"#)?
        .captures_iter(&body)
        .map(|c| (c[2].to_owned(), c[1].to_owned()))
        .collect())
}

fn build_sound(ctx: &Ctx<'_>, ww2: &Path, out: &mut Out) -> Result<String, Bf1943Error> {
    let stock = ctx.stock(&format!("{SOUND_SRC}.dbx"))?;
    let path = renamed(&stock, SOUND_SRC, SOUND_NEW)?;
    let x = dbxedit_xml(&path, SOUND_NEW)?;
    let sprint = fx_ref(ww2, SPRINT)?;
    let r = re(r#"ref="null" name="SprintSound""#)?;
    if r.find_iter(&x).count() != 1 {
        return fail(format!("{SOUND_SRC}: its SprintSound is not one null reference"));
    }
    let x = r
        .replace_all(&x, NoExpand(&format!(r#"ref="{sprint}" name="SprintSound""#)))
        .into_owned();
    let dst = write(&x, SOUND_NEW, &path, None, out)?;
    let y = xml(&dst, SOUND_NEW)?;
    let g = cap(r#"primaryInstance="([^"]+)""#, &y, SOUND_NEW)?;
    let inst = re(&format!(
        r#"(?i)<instance guid="{}" type="GameSharedResources.SoldierSoundData""#,
        regex::escape(&g)
    ))?;
    if !inst.is_match(&y) {
        return fail(format!("{SOUND_NEW}: its primary instance is not the SoldierSoundData"));
    }
    let (a, b) = (sound_fields(&stock)?, sound_fields(&dst)?);
    let diff: Vec<&String> = a
        .keys()
        .chain(b.keys())
        .filter(|f| a.get(*f) != b.get(*f))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if diff != ["SprintSound"]
        || b.get("SprintSound") != Some(&sprint)
        || b.get("ClothesSound").map(String::as_str) != Some("null")
    {
        return fail(format!(
            "{SOUND_NEW}: check failed (fields differing from Vietnam's: {diff:?}, ClothesSound {:?})",
            b.get("ClothesSound")
        ));
    }
    out.say(format!("  {SOUND_NEW}: SprintSound {sprint}"));
    Ok(format!("{}/{}", SOUND_NEW.to_lowercase(), g.to_lowercase()))
}

// ------------------------------------------------------------------------------------------------ the death pickup

fn pickup_block(x: &str) -> Result<(usize, usize), Bf1943Error> {
    let r = cap(r#"ref="([^"]+)" name="DeathPickup""#, x, "kit")?;
    let m = re(&format!(
        r#"(?si)<instance guid="{}" type="{}">.*?</instance>"#,
        regex::escape(&r),
        kitbags::PICKUP
    ))?
    .find(x)
    .ok_or_else(|| perr(format!("the kit's DeathPickup {r} is not a {}", kitbags::PICKUP)))?;
    Ok((m.start(), m.end()))
}

fn pickup_values(x: &str) -> Result<HashMap<String, String>, Bf1943Error> {
    let (a, b) = pickup_block(x)?;
    let body = &x[a..b];
    let mut out: HashMap<String, String> = re(r#"<field name="(\w+)">([^<]*)</field>"#)?
        .captures_iter(body)
        .map(|c| (c[1].to_owned(), c[2].to_owned()))
        .collect();
    for c in re(r#"<field ref="([^"]+)" name="(Mesh|MeshShaderSet)" />"#)?.captures_iter(body) {
        out.insert(c[2].to_owned(), c[1].to_owned());
    }
    Ok(out)
}

/// A kit's death bag: (mesh ref, shader set ref, BF1943's pickup).
type Bag = (String, String, Pickup);

fn death_pickup(x: &str, bag: &Bag) -> Result<String, Bf1943Error> {
    let (mesh_ref, set_ref, bf) = bag;
    let (a, b) = pickup_block(x)?;
    let mut body = x[a..b].to_owned();
    let mut want: Vec<(&str, String)> = PICKUP_SET
        .iter()
        .map(|f| (*f, bf.get(f).unwrap_or("None").to_owned()))
        .collect();
    want.push(("UnspawnOnAmmoPickup", "false".to_owned()));
    for (f, v) in &want {
        let r = re(&format!(r#"(<field name="{f}">)[^<]*(</field>)"#))?;
        if r.find_iter(&body).count() != 1 {
            return fail(format!("DeathPickup: no {f} field"));
        }
        body = r
            .replace_all(&body, |c: &regex::Captures<'_>| format!("{}{v}{}", &c[1], &c[2]))
            .into_owned();
    }
    for (f, rf) in [("Mesh", mesh_ref), ("MeshShaderSet", set_ref)] {
        let r = re(&format!(r#"ref="[^"]+" name="{f}""#))?;
        if r.find_iter(&body).count() != 1 {
            return fail(format!("DeathPickup: no {f} reference"));
        }
        body = r
            .replace_all(&body, NoExpand(&format!(r#"ref="{rf}" name="{f}""#)))
            .into_owned();
    }
    let x = format!("{}{body}{}", &x[..a], &x[b..]);
    let have = pickup_values(&x)?;
    let other: Vec<&str> = PICKUP_SAME
        .iter()
        .copied()
        .filter(|f| have.get(*f).map(String::as_str) != bf.get(f))
        .collect();
    if !other.is_empty() {
        return fail(format!("DeathPickup: fields other than BF1943's: {other:?}"));
    }
    Ok(x)
}

fn check_pickup(y: &str, bag: &Bag, sound: &str) -> Result<Vec<String>, Bf1943Error> {
    let (mesh_ref, set_ref, bf) = bag;
    let have = pickup_values(y)?;
    let mut want: Vec<(&str, String)> = PICKUP_SET
        .iter()
        .chain(PICKUP_SAME.iter())
        .map(|f| (*f, bf.get(f).unwrap_or("None").to_owned()))
        .collect();
    want.push(("Mesh", mesh_ref.clone()));
    want.push(("MeshShaderSet", set_ref.clone()));
    want.push(("UnspawnOnAmmoPickup", "false".to_owned()));
    let mut out: Vec<String> = want
        .iter()
        .filter(|(f, v)| have.get(*f) != Some(v))
        .map(|(f, v)| format!("{f} {:?} (want {v})", have.get(*f)))
        .collect();
    if !y.contains(&format!(r#"ref="{sound}" name="Sound""#)) {
        out.push(format!("Sound not {sound}"));
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------------ the kits

/// A soldier of `soldiers.json`.
struct Soldier {
    reference: String,
    hidable: String,
    kitjoints: String,
    pose: String,
    sp: String,
}

fn soldier_of(sj: &serde_json::Value, key: &str) -> Result<Soldier, Bf1943Error> {
    let s = sj
        .get("soldiers")
        .and_then(|v| v.get(key))
        .ok_or_else(|| perr(format!("soldiers.json: KeyError {key}")))?;
    let f = |k: &str| s.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_owned();
    Ok(Soldier {
        reference: f("ref"),
        hidable: f("hidable"),
        kitjoints: f("kitjoints"),
        pose: f("pose"),
        sp: f("sp"),
    })
}

/// `re.sub(pattern, f, x, count=1)`.
fn sub1(p: &str, x: &str, f: impl Fn(&regex::Captures<'_>) -> String) -> Result<String, Bf1943Error> {
    Ok(re(p)?.replacen(x, 1, |c: &regex::Captures<'_>| f(c)).into_owned())
}

/// `re.sub(pattern, f, x)`.
fn sub_all(p: &str, x: &str, f: impl Fn(&regex::Captures<'_>) -> String) -> Result<String, Bf1943Error> {
    Ok(re(p)?.replace_all(x, |c: &regex::Captures<'_>| f(c)).into_owned())
}

/// What every kit shares.
struct Shared<'a> {
    refs: &'a Refs<'a>,
    soldiers: &'a serde_json::Value,
    bags: &'a kitbags::Summary,
    sound: &'a str,
    eye_ref: String,
}

fn build_kit(ctx: &Ctx<'_>, k: &Shared<'_>, side: &str, kit: &str, out: &mut Out) -> Result<Vec<u8>, Bf1943Error> {
    let src_name = format!(
        "objects/soldiers/{}/{}",
        if side == "US" { "nam_us" } else { "nam_nva" },
        kit.to_lowercase()
    );
    let new = format!("Objects/Soldiers/WW2_{side}/{kit}");
    let path = renamed(&ctx.stock(&format!("{src_name}.dbx"))?, &src_name, &new)?;
    let mut x = dbxedit_xml(&path, &new)?;
    let me = soldier_of(k.soldiers, body_of(side, kit))?;
    let arms = soldier_of(k.soldiers, if side == "US" { "1p_us" } else { "1p_jap" })?;
    let sp_data = ctx.stock(&format!("{}.dbx", me.sp))?;
    let sp = dbxedit_xml(&sp_data, &me.sp)?;
    let mut body = body_parts(&sp)?;
    body.m1 = arms.reference;
    body.m3.clone_from(&me.reference);
    body.hidable = me.hidable;
    body.kitjoints = me.kitjoints;
    body.pose = me.pose;
    // the body
    x = sub1(
        r#"(?s)(<array name="Meshes1p">.*?ref=")[^"]+(" name="Mesh")"#,
        &x,
        |c| format!("{}{}{}", &c[1], body.m1, &c[2]),
    )?;
    x = sub1(
        r#"(?s)(<array name="Meshes3p">.*?ref=")[^"]+(" name="Mesh")"#,
        &x,
        |c| format!("{}{}{}", &c[1], body.m3, &c[2]),
    )?;
    x = sub1(r#"(?s)<array name="HidableMeshParts"(?: />|>.*?</array>)"#, &x, |_| {
        body.hidable.clone()
    })?;
    x = sub_all(r#"ref="[^"]+" name="KitJointsAnimTree""#, &x, |_| {
        format!(r#"ref="{}" name="KitJointsAnimTree""#, body.kitjoints)
    })?;
    x = sub_all(r#"(ref=")characters/[^"]+(" name="StaticPose")"#, &x, |c| {
        format!("{}{}{}", &c[1], body.pose, &c[2])
    })?;
    x = sub1(
        r#"(?s)(<field ref="characters/[^"]+" name="StaticPoseInfluenceMap" />\s*)<array name="StaticJoints"(?: />|>.*?</array>)"#,
        &x,
        |c| format!("{}{}", &c[1], body.joints),
    )?;
    x = sub1(
        r#"(type="GameSharedResources.IndexedAnimationData"[^>]*>\s*<field ref=")[^"]+(" name="AnimTree")"#,
        &x,
        |c| format!("{}{}{}", &c[1], body.face, &c[2]),
    )?;
    if side == "JP" {
        let jp = cap(r#"(?s)<array name="VOTypes">(.*?)</array>"#, &sp, &me.sp)?;
        x = sub1(r#"(?s)<array name="VOTypes">.*?</array>"#, &x, |_| {
            format!(r#"<array name="VOTypes">{jp}</array>"#)
        })?;
    }
    let sr = re(r#"ref="[^"]+" name="Sound""#)?;
    if sr.find_iter(&x).count() != 1 {
        return fail(format!("{new}: not one Sound reference"));
    }
    x = sr
        .replace_all(&x, NoExpand(&format!(r#"ref="{}" name="Sound""#, k.sound)))
        .into_owned();
    let blueprint = soldiers::soldiers()
        .into_iter()
        .find(|s| s.key == body_of(side, kit))
        .and_then(|s| s.kit)
        .ok_or_else(|| perr(format!("{new}: its body has no BF1943 kit")))?;
    let bag = k.bags.pickup_for(side, blueprint)?;
    x = death_pickup(&x, &bag)?;
    x = sub_all(r#"ref="characters/[^"]+" name="StaticPoseInfluenceMap""#, &x, |_| {
        format!(r#"ref="{}" name="StaticPoseInfluenceMap""#, k.eye_ref)
    })?;
    // the loadout
    let (weapons, unlocks) = loadout(side, kit);
    let ind = cap(r#"\n(\t+)<array name="Weapons">"#, &x, &new)?;
    let mut items = String::new();
    for w in weapons {
        let rf = match w {
            Some(w) => k.refs.weapon_ref(w)?,
            None => "null".to_owned(),
        };
        let _ = write!(items, "\n{ind}\t<item ref=\"{rf}\" />");
    }
    x = sub1(r#"(?s)<array name="Weapons">.*?</array>"#, &x, |_| {
        format!("<array name=\"Weapons\">{items}\n{ind}</array>")
    })?;
    let mut body_u = String::new();
    for (w, slot, sel, bundled) in &unlocks {
        let _ = write!(
            body_u,
            "\n{ind}\t<complex>\n{ind}\t\t<field ref=\"{}\" name=\"Weapon\" />\n{ind}\t\t<field name=\"WeaponSlot\">{slot}</field>\n{ind}\t\t<field name=\"IsSelectable\">{sel}</field>\n{ind}\t\t<field name=\"IsBundledWithSelectable\">{bundled}</field>\n{ind}\t</complex>",
            k.refs.weapon_ref(w)?
        );
    }
    x = sub1(
        &format!(
            r#"(?s)<array name="WeaponUnlocks"(?: />|>.*?\n{}</array>)"#,
            regex::escape(&ind)
        ),
        &x,
        |_| format!("<array name=\"WeaponUnlocks\">{body_u}\n{ind}</array>"),
    )?;
    let dst = write(&x, &new, &path, Some(&sp_data), out)?;
    validate_static_pose(&dst, &sp, &k.eye_ref)?;
    check(k, &dst, &new, &body, &weapons, &unlocks, &bag, out)?;
    Ok(dst)
}

#[allow(clippy::too_many_arguments, reason = "check's inputs")]
fn check(
    k: &Shared<'_>,
    dst: &[u8],
    new: &str,
    body: &Body,
    weapons: &[Option<&str>],
    unlocks: &[Unlock],
    bag: &Bag,
    out: &mut Out,
) -> Result<(), Bf1943Error> {
    let y = xml(dst, new)?;
    let refs: BTreeSet<String> = re(r#"ref="([^"]+)""#)?
        .captures_iter(&y)
        .map(|c| c[1].to_owned())
        .collect();
    let mut want: BTreeSet<String> = BTreeSet::new();
    for w in weapons.iter().flatten() {
        want.insert(k.refs.weapon_ref(w)?);
    }
    for (w, ..) in unlocks {
        want.insert(k.refs.weapon_ref(w)?);
    }
    for b in [&body.m1, &body.m3, &body.kitjoints, &body.pose, &body.face] {
        want.insert(b.clone());
    }
    let missing: Vec<&String> = want.difference(&refs).collect();
    let viet =
        re(r"characters/vietnam/|_kitjointsanimtree/.*vietnam|vietnam_\w+_kitjoints|vietnam_\w+_facialanimtree")?;
    let left: Vec<&String> = refs.iter().filter(|x| viet.is_match(x)).collect();
    let n_unlocks = re(r#"(?s)<array name="WeaponUnlocks">(.*?)\n\t\t</array>"#)?
        .captures(&y)
        .map_or(0, |c| c[1].matches(r#"name="WeaponSlot""#).count());
    let bad = check_pickup(&y, bag, k.sound)?;
    let ok = missing.is_empty()
        && left.is_empty()
        && n_unlocks == unlocks.len()
        && y.contains(&format!(">{new}<"))
        && bad.is_empty();
    out.say(format!(
        "  {new}: {} default weapons, {n_unlocks} unlocks{}",
        weapons.iter().flatten().count(),
        if ok {
            String::new()
        } else {
            format!("   <-- CHECK FAILED: missing {missing:?}, Vietnam body parts left {left:?}, death bag {bad:?}")
        }
    ));
    if !ok {
        return fail(format!("{new}: check failed"));
    }
    Ok(())
}

/// The span of a team's soldier list (`\n(\t+)<array name="Soldiers">.*?\n\1</array>`, else an array whose first
/// item names a soldier) and its indent.
fn soldier_list(x: &str) -> Result<Option<(usize, usize, String)>, Bf1943Error> {
    for head in [
        re(r#"\n(\t+)<array name="Soldiers">"#)?,
        re(r#"\n(\t+)<array name="\w+">\s*<item ref="objects/soldiers/[^"]+""#)?,
    ] {
        for c in head.captures_iter(x) {
            let (Some(m), Some(ind)) = (c.get(0), c.get(1)) else {
                continue;
            };
            let close = format!("\n{}</array>", ind.as_str());
            if let Some(k) = x[m.end()..].find(&close) {
                return Ok(Some((m.start(), m.end() + k + close.len(), ind.as_str().to_owned())));
            }
        }
    }
    Ok(None)
}

fn build_team(ctx: &Ctx<'_>, side: &str, kits: &[String], out: &mut Out) -> Result<(), Bf1943Error> {
    let (src_name, new) = if side == "US" {
        ("objects/teams/us_nam", "Objects/Teams/WW2_US")
    } else {
        ("objects/teams/nva_nam", "Objects/Teams/WW2_JP")
    };
    let path = renamed(&ctx.stock(&format!("{src_name}.dbx"))?, src_name, new)?;
    let x = dbxedit_xml(&path, new)?;
    let Some((a, b, ind)) = soldier_list(&x)? else {
        return fail(format!("{src_name}: no soldier list"));
    };
    let arr = cap(r#"<array name="(\w+)">"#, &x[a..b], src_name)?;
    let mut items = String::new();
    for k in kits {
        let _ = write!(items, "\n{ind}\t<item ref=\"{k}\" />");
    }
    let x = format!(
        "{}\n{ind}<array name=\"{arr}\">{items}\n{ind}</array>{}",
        &x[..a],
        &x[b..]
    );
    let dst = write(&x, new, &path, None, out)?;
    let y = xml(&dst, new)?;
    let ok = kits.iter().all(|k| y.contains(k.as_str())) && !y.contains("objects/soldiers/nam_");
    out.say(format!(
        "  {new}: {} kits{}",
        kits.len(),
        if ok { "" } else { "   <-- CHECK FAILED" }
    ));
    if !ok {
        return fail(format!("{new}: check failed"));
    }
    Ok(())
}

/// The `kits` root (`kits.main`) into `out`: the bags ([`kitbags::build`]), the soldier sound, the eight kits and the
/// two teams. `game`: the stock game copy; `ww2`: the WW2 build folder with the weapons roots ([`BUILT`]), the
/// `bf1943_fx` root and (unless `soldiers_json` is given) the `soldiers` root.
///
/// # Errors
/// See the steps (the Python's `SystemExit`s).
pub fn build(
    ctx: &Ctx<'_>,
    game: &Path,
    ww2: &Path,
    soldiers_json: Option<&[u8]>,
    out: &mut Out,
) -> Result<(), Bf1943Error> {
    let refs = Refs::new(ctx, ww2);
    let missing: Vec<String> = W_KEYS
        .iter()
        .filter(|k| weapon(k).is_none_or(|n| !refs.has(&n)))
        .map(|k| format!("{k} ({})", weapon(k).unwrap_or_default()))
        .collect();
    if !missing.is_empty() {
        return fail(format!("weapons not found: {}", missing.join(", ")));
    }
    let sj_bytes = if let Some(b) = soldiers_json {
        b.to_vec()
    } else {
        let p = ww2.join("soldiers").join("soldiers.json");
        std::fs::read(&p).map_err(|_| perr(format!("{}: run soldiers.py first", p.display())))?
    };
    let sj: serde_json::Value = serde_json::from_slice(&sj_bytes).map_err(perr)?;
    let bags = kitbags::build(ctx, game, out)?;
    let sound = build_sound(ctx, ww2, out)?;
    let shared = Shared {
        refs: &refs,
        soldiers: &sj,
        bags: &bags,
        sound: &sound,
        eye_ref: eye_map_ref(&ctx.stock(&format!("{EYE_MAP}.dbx"))?)?,
    };
    for side in ["US", "JP"] {
        let mut kits = Vec::new();
        for kit in CLASSES {
            let dst = build_kit(ctx, &shared, side, kit, out)?;
            let new = format!("Objects/Soldiers/WW2_{side}/{kit}");
            let g = cap(
                r#"<instance guid="([^"]+)" type="GameSharedResources.SoldierAsset""#,
                &xml(&dst, &new)?,
                &new,
            )?;
            kits.push(format!("{}/{}", new.to_lowercase(), g.to_lowercase()));
        }
        build_team(ctx, side, &kits, out)?;
    }
    out.say("kits: the kits root");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loadouts() {
        let (w, u) = loadout("US", "Assault");
        assert_eq!(w[0], Some("garand"));
        assert_eq!(w[7], Some("m1_bayonet"));
        assert!(u.contains(&("m7", 2, false, true)));
        let (_, u) = loadout("JP", "Recon");
        assert!(!u.iter().any(|x| x.0 == "type5_rgl"));
        assert!(!u.iter().any(|x| x.0 == "nambu100"));
        assert_eq!(melee("JP", "nambu100"), "shingunto");
        assert!(W_KEYS.iter().all(|k| weapon(k).is_some()));
    }

    #[test]
    fn team_list_span() {
        let x = "a\n\t\t<array name=\"Soldiers\">\n\t\t\t<item ref=\"x\" />\n\t\t</array>\nb";
        let (a, b, ind) = soldier_list(x).ok().flatten().unwrap_or_default();
        assert_eq!(ind, "\t\t");
        assert_eq!(&x[b..], "\nb");
        assert_eq!(&x[..a], "a");
    }
}
