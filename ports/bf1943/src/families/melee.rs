//! `melee.py`: the bayonet thrust - melee weapons in the knife's slot for the bayonet rifles (the `melee` root).
//! BF1943's `M1Garand_Bayonet` animations converted onto BFBC2's soldier, each with a partition cloned from the
//! knife animation whose place it takes; the knife's 1p / 3p trees with those swapped in (the compiled tree copied);
//! and BFBC2's knife on each bayonet rifle's meshes (the Garand's and Type 5's from the `weapons` root, the
//! Springfield's and k98's from `scopes`, the Type 38's from `type38`), two-handed, named after its bayonet.

use std::collections::{BTreeMap, HashMap};

use regex::Regex;

use super::anims::{self, Read, anim_kind, edit_with, primary_with, reference_with, xml};
use super::rifles::instances;
use super::{Ctx, Out, fail, ww2_guid};
use crate::Bf1943Error;

const BEACH: &str = "Objects/Weapons/Handheld/Beach";
const KNIFE: &str = "objects/weapons/handheld/knife";
const KNIFE_ANIMS: &str = "animations/weapons/handheld/knife";
const BAY_ANIMS: &str = "Animations/Weapons/Handheld/Beach/M1Garand_Bayonet";

/// `SWAP`: knife animation -> the BF1943 bayonet animation in its place.
const SWAP: [(&str, &str); 19] = [
    ("1p/1p_fire", "1P/1P_Melee1"),
    ("1p/1p_firekill", "1P/1P_Melee1"),
    ("1p/1p_idle1", "1P/1P_Idle1"),
    ("1p/1p_lower", "1P/1P_Lower"),
    ("1p/1p_rundelta", "1P/1P_RunDelta"),
    ("1p/1p_sneakforwarddelta", "1P/1P_SneakForwardDelta"),
    ("1p/1p_undeploy", "1P/1P_UnDeploy"),
    ("1p/handsikpose", "1P/HandsIkPose"),
    ("3p/crouchdeploy", "3P/CrouchDeploy"),
    ("3p/crouchmelee1", "3P/CrouchMelee1"),
    ("3p/crouchundeploy", "3P/CrouchUnDeploy"),
    ("3p/deltacrouchfire", "3P/DeltaCrouchFire"),
    ("3p/deltacrouchfirekill", "3P/DeltaCrouchFire"),
    ("3p/deltastandfire", "3P/DeltaStandFire"),
    ("3p/deltastandfirekill", "3P/DeltaStandFire"),
    ("3p/handsikpose", "3P/HandsIkPose"),
    ("3p/standdeploy", "3P/StandDeploy"),
    ("3p/standmelee1", "3P/StandMelee1"),
    ("3p/standundeploy", "3P/StandUnDeploy"),
];

fn trees() -> [(&'static str, String); 2] {
    [
        (
            "1p",
            format!("{BEACH}/M1Garand_Bayonet/M1Garand_Bayonet_Melee_AnimTree1p"),
        ),
        (
            "3p",
            format!("{BEACH}/M1Garand_Bayonet/M1Garand_Bayonet_Melee_AnimTree3p"),
        ),
    ]
}

/// `animations(ix, work)`: the converted animations and their partitions; [(knife reference, new reference)].
fn animations(ctx: &Ctx<'_>, out: &mut Out) -> Result<Vec<(String, String)>, Bf1943Error> {
    let stock_read = |n: &str| ctx.stock(n);
    let mut done: HashMap<String, String> = HashMap::new();
    let mut swaps = Vec::new();
    for (knife, bay) in SWAP {
        let stock = format!("{KNIFE_ANIMS}/{knife}");
        let new = format!("{BAY_ANIMS}/{bay}");
        if !done.contains_key(&new) {
            let (data, rec) = anims::convert(ctx, &format!("{new}.res").to_lowercase(), true)?;
            let Some(data) = data.filter(|_| rec.done.contains("renumbered")) else {
                return fail(format!("{new}: {}", rec.done));
            };
            out.write(&format!("{new}.res"), data);
            let d = edit_with(&stock_read, &stock, &new, &[], &[], out)?;
            let kind = anim_kind(&xml(&d, &new)?, &new)?;
            if (kind == "DeltaAnimationAsset") != (rec.kind == "DeltaAnimation") {
                return fail(format!("{new}: a {} in place of a {kind}", rec.kind));
            }
            done.insert(new.clone(), reference_with(&stock_read, &stock, Some(&new))?);
            out.say(format!("  {new}: {}, in place of {knife}", rec.kind));
        }
        let to = done.get(&new).cloned().unwrap_or_default();
        swaps.push((reference_with(&stock_read, &stock, None)?, to));
    }
    Ok(swaps)
}

/// `trees(ix, swaps, work)`.
fn knife_trees(ctx: &Ctx<'_>, swaps: &[(String, String)], out: &mut Out) -> Result<(), Bf1943Error> {
    let stock_read = |n: &str| ctx.stock(n);
    for (view, new) in trees() {
        let stock = format!("{KNIFE}/knife_animtree{view}");
        let mine: Vec<&(String, String)> = swaps.iter().filter(|(k, _)| k.contains(&format!("/{view}/"))).collect();
        // `{k: v for ...}`: one command per knife reference (the last value of a repeated key, at its first place)
        let mut cmds: Vec<(String, String)> = Vec::new();
        for (k, v) in &mine {
            match cmds.iter_mut().find(|(a, _)| a == k) {
                Some(c) => c.1.clone_from(v),
                None => cmds.push(((*k).clone(), (*v).clone())),
            }
        }
        let lines: Vec<String> = cmds.iter().map(|(k, v)| format!("replace={k}|{v}")).collect();
        let d = edit_with(&stock_read, &stock, &new, &lines, &[], out)?;
        let x = xml(&d, &new)?;
        let left: Vec<&String> = cmds.iter().map(|(k, _)| k).filter(|k| x.contains(k.as_str())).collect();
        if !left.is_empty() || !cmds.iter().all(|(_, v)| x.contains(v.as_str())) {
            return fail(format!("{new}: knife animations left {left:?}"));
        }
        out.write(&format!("{new}.res"), ctx.stock(&format!("{stock}.res"))?);
        out.say(format!(
            "  {new}: {} knife animations swapped; compiled tree copied",
            cmds.len()
        ));
    }
    Ok(())
}

fn weapon_data(x: &str, what: &str) -> Result<String, Bf1943Error> {
    instances(x)
        .into_iter()
        .find(|(_, t, _)| t.ends_with("SoldierWeaponData"))
        .map(|(g, _, _)| g)
        .map_or_else(|| fail(format!("{what}: StopIteration (no SoldierWeaponData)")), Ok)
}

/// `melee_weapon(ix, new, rifle_new, rifle_stock, name, work, rifles)`: the knife on a bayonet rifle's meshes.
fn melee_weapon(
    read: &Read<'_>,
    new: &str,
    rifle: &[u8],
    rifle_new: &str,
    rifle_stock: &str,
    name: &str,
    out: &mut Out,
) -> Result<(), Bf1943Error> {
    let knife = format!("{KNIFE}/knife");
    let k_data = weapon_data(&xml(&read(&format!("{knife}.dbx"))?, &knife)?, &knife)?;
    let stock_rifle = read(&format!("{rifle_stock}.dbx"))?;
    let s_data = weapon_data(&xml(&stock_rifle, rifle_stock)?, rifle_stock)?;
    let r_data = ww2_guid(rifle_new, &s_data);
    let data = ww2_guid(new, &k_data);
    let rifle_path = format!("{rifle_new}.dbx");
    let mut cmds = vec![
        format!("copyfield={rifle_path}|{r_data}|Meshes1p|{data}"),
        format!("copyfield={rifle_path}|{r_data}|Meshes3p|{data}"),
        format!("copyfield=rifle.dbx|{s_data}|Mesh3pTransforms|{data}"),
        format!("setfield={data}|Name|{name}"),
        "set=IsOneHanded|false".to_owned(),
    ];
    for (view, tree) in trees() {
        let stock = format!("{KNIFE}/knife_animtree{view}");
        cmds.push(format!(
            "replace={}|{}/{}",
            reference_with(read, &stock, None)?,
            tree.to_lowercase(),
            ww2_guid(&tree, &primary_with(read, &stock)?).to_lowercase()
        ));
    }
    let sources: [(&str, &[u8]); 2] = [(rifle_path.as_str(), rifle), ("rifle.dbx", &stock_rifle)];
    let d = edit_with(read, &knife, new, &cmds, &sources, out)?;
    let x = xml(&d, new)?;
    let rifle_x = xml(rifle, rifle_new)?;
    let mesh_re = Regex::new(r#"ref="(objects/weapons/handheld/beach/[^"]+_mesh(?:3p)?/[0-9a-f-]{36})""#)
        .map_err(|e| Bf1943Error::Pipeline(e.to_string()))?;
    let meshes: std::collections::BTreeSet<String> = mesh_re.captures_iter(&rifle_x).map(|c| c[1].to_owned()).collect();
    let name_re = Regex::new(r#"(?s)SoldierWeaponData.*?<field name="Name">([^<]*)<"#)
        .map_err(|e| Bf1943Error::Pipeline(e.to_string()))?;
    let names: Vec<String> = name_re.captures_iter(&x).map(|c| c[1].to_owned()).collect();
    let ok = names == [name]
        && !x.contains("knife_mesh")
        && !x.contains("knife_animtree")
        && !meshes.is_empty()
        && meshes.iter().all(|m| x.contains(m.as_str()))
        && x.contains("<field name=\"IsOneHanded\">false</field>")
        && x.contains("<field name=\"WeaponClass\">wcKnife</field>");
    out.say(format!(
        "  {new}: named {name}, meshes {:?}, two-handed{}",
        meshes
            .iter()
            .filter_map(|m| m.split('/').rev().nth(1))
            .collect::<Vec<_>>(),
        if ok { "" } else { "   <-- CHECK FAILED" }
    ));
    if !ok {
        return fail(format!("{new}: check failed"));
    }
    Ok(())
}

fn made<'a>(root: &'a BTreeMap<String, Vec<u8>>, name: &str, what: &str) -> Result<&'a [u8], Bf1943Error> {
    let key = format!("{name}.dbx");
    root.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(&key))
        .map(|(_, v)| v.as_slice())
        .map_or_else(|| fail(format!("run {what} first: {name} is missing")), Ok)
}

/// The `melee` root (`melee.main`) into `out`. `ported`: `scopes.Ported` (the `bf1943` root over the game copy);
/// `weapons`, `scopes`, `type38`: those roots' files.
///
/// # Errors
/// A rifle missing from its root, an animation that does not convert, an edit refused or a check failed.
pub fn build(
    ctx: &Ctx<'_>,
    ported: &Read<'_>,
    weapons: &BTreeMap<String, Vec<u8>>,
    scopes: &BTreeMap<String, Vec<u8>>,
    type38: &BTreeMap<String, Vec<u8>>,
    out: &mut Out,
) -> Result<(), Bf1943Error> {
    let b = |s: &str| format!("{BEACH}/{s}");
    let garand = made(weapons, &b("M1Garand_Bayonet/M1Garand_Bayonet"), "weapons.py")?;
    let type5 = made(weapons, &b("Jap_Type5_Bayonet/Type5_Bayonet"), "weapons.py")?;
    let spring = made(
        scopes,
        &b("US_Springfield1903_Bayonet/Springfield1903_Bayonet"),
        "scopes.py",
    )?;
    let t38 = made(type38, &b("Jap_Type38/Type38_Bayonet"), "type38.py")?;
    let k98 = made(scopes, &b("K98_Bayonet/K98_Bayonet"), "scopes.py")?;
    let swaps = animations(ctx, out)?;
    knife_trees(ctx, &swaps, out)?;
    let stock = |n: &str| ctx.stock(n);
    melee_weapon(
        &stock,
        &b("M1Garand_Bayonet/M1Garand_Bayonet_Melee"),
        garand,
        &b("M1Garand_Bayonet/M1Garand_Bayonet"),
        &b("M1Garand/M1Garand"),
        "M1 Bayonet",
        out,
    )?;
    melee_weapon(
        &stock,
        &b("Jap_Type5_Bayonet/Type5_Bayonet_Melee"),
        type5,
        &b("Jap_Type5_Bayonet/Type5_Bayonet"),
        &b("Jap_Type5/Type5"),
        "Type30 Bayonet",
        out,
    )?;
    melee_weapon(
        ported,
        &b("US_Springfield1903_Bayonet/Springfield1903_Bayonet_Melee"),
        spring,
        &b("US_Springfield1903_Bayonet/Springfield1903_Bayonet"),
        &b("US_Springfield1903/Springfield1903"),
        "M1905 Bayonet",
        out,
    )?;
    melee_weapon(
        ported,
        &b("Jap_Type38/Type38_Bayonet_Melee"),
        t38,
        &b("Jap_Type38/Type38_Bayonet"),
        &b("K98/K98"),
        "Type30 Bayonet",
        out,
    )?;
    melee_weapon(
        ported,
        &b("K98_Bayonet/K98_Bayonet_Melee"),
        k98,
        &b("K98_Bayonet/K98_Bayonet"),
        &b("K98/K98"),
        "S84_98 Bayonet",
        out,
    )?;
    Ok(())
}
