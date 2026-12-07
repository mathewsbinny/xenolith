//! `duplicates.py`: existing models copied and renamed for the other side (the `duplicates` root). BF1943's LCVP (the
//! `bf1943_vehicles` root's port) becomes the Daihatsu landing craft and DICE's drivable rowboat (`Sea/LCRS/
//! Rowing_boat`) the Type 95 boat: each its source partition with uuid5 guids, its own name and its vehicle named;
//! everything it references stays the source's. The Type 95 shows the patrol boat's HUD icon: `Menu/weaponicon` of
//! the four common bundles gets a "Type95 Boat" frame label beside every "PBLB" one (the suite's `aptgraft
//! label-alias`), written under `hud/<bundle>/Menu/weaponicon.res`.

use std::collections::BTreeMap;
use std::path::Path;

use super::anims::xml;
use super::soldiers::perr;
use super::w97::copy_partition;
use super::{Ctx, Out, fail, ww2_guid};
use crate::Bf1943Error;
use crate::loadscreen::Movie;

const LCVP: &str = "Objects/Vehicles/Beach/LCVP-LandingCraft/LCVP-LandingCraft";
/// (source: the `bf1943_vehicles` root's file or a stock partition, its asset name, the new asset name, the instance
/// type to name, the new name).
const COPIES: [(&str, &str, &str, &str, &str); 2] = [
    (
        "bf1943_vehicles:Objects/Vehicles/Beach/LCVP-LandingCraft/lcvp-landingcraft.dbx",
        LCVP,
        "Objects/Vehicles/Beach/Daihatsu-LandingCraft/Daihatsu-LandingCraft",
        "VehicleEntityData",
        "Daihatsu",
    ),
    (
        "objects/vehicles/sea/lcrs/rowing_boat",
        "Objects/Vehicles/Sea/LCRS/Rowing_boat",
        "Objects/Vehicles/Sea/Type95_Boat/Type95_Boat",
        "VehicleEntityData",
        "Type95 Boat",
    ),
];
/// Entity name -> the vehicle whose weaponicon frames it shows.
const ICONS: [(&str, &str); 1] = [("Type95 Boat", "PBLB")];
const ICON_BUNDLES: [&str; 4] = [
    "Dist/win32/levels/mp_common/ingame-00.fbrb",
    "Dist/win32/levels/mp_common/loader-00.fbrb",
    "Package/levels/mp2_common/ingame-00.fbrb",
    "Package/levels/mp2_common/loader-00.fbrb",
];

fn instances(x: &str) -> Vec<(String, String)> {
    regex::Regex::new(r#"<instance guid="([^"]+)" type="([^"]+)""#).map_or_else(
        |_| Vec::new(),
        |r| r.captures_iter(x).map(|c| (c[1].to_owned(), c[2].to_owned())).collect(),
    )
}

/// `duplicate(ix, source, asset, new, kind, name)`.
fn duplicate(data: &[u8], asset: &str, new: &str, kind: &str, name: &str, out: &mut Out) -> Result<(), Bf1943Error> {
    let x = xml(data, asset)?;
    if !x.contains(&format!("<field name=\"Name\">{asset}</field>")) {
        return fail(format!("{asset}: its asset is not named {asset}"));
    }
    let insts = instances(&x);
    let target: Vec<&String> = insts
        .iter()
        .filter(|(_, t)| t.ends_with(&format!(".{kind}")))
        .map(|(g, _)| g)
        .collect();
    let [target] = target.as_slice() else {
        return fail(format!("{asset}: {} {kind} instances", target.len()));
    };
    let d = copy_partition(
        data,
        &x,
        asset,
        new,
        &[format!("setfield={}|Name|{name}", ww2_guid(new, target))],
    )?;
    let y = xml(&d, new)?;
    let left = insts
        .iter()
        .any(|(g, _)| y.contains(g.as_str()) || y.contains(&g.to_lowercase()));
    let refs = |s: &str| -> Vec<String> {
        let mut v: Vec<String> = regex::Regex::new(r#"ref="([^"]+/[0-9a-f-]{36})""#).map_or_else(
            |_| Vec::new(),
            |r| r.captures_iter(s).map(|c| c[1].to_owned()).collect(),
        );
        v.sort();
        v
    };
    if left || !y.contains(&format!("<field name=\"Name\">{new}</field>")) || refs(&x) != refs(&y) {
        return fail(format!("{new}: check failed"));
    }
    out.say(format!(
        "  {new}: named {name}, {} references to other partitions kept",
        refs(&y).len()
    ));
    out.write(&format!("{new}.dbx"), d);
    Ok(())
}

/// `hud_icons()`: each common bundle's weaponicon with the new vehicles' labels.
fn hud_icons(game: &Path, out: &mut Out) -> Result<(), Bf1943Error> {
    use x360_frostbite::fbrb;
    for rel in ICON_BUNDLES {
        let bundle = game.join(rel);
        if !bundle.is_file() {
            out.say(format!("  {rel}: not in the game copy - skipped"));
            continue;
        }
        let b = bundle.to_string_lossy().into_owned();
        let h = fbrb::entries_path(&b).map_err(|e| perr(format!("{rel}: {e}")))?;
        // aptgraft's `<bundle>:weaponicon`: the entry `Menu/weaponicon.res`, the last of a repeated name
        let Some(name) = h
            .entries
            .iter()
            .rev()
            .map(|e| e.name.clone())
            .find(|n| n.eq_ignore_ascii_case("Menu/weaponicon.res"))
        else {
            return fail(format!("{rel}: no weaponicon"));
        };
        let data = fbrb::read_path_uncached(&b, &[name.as_str()])
            .map_err(|e| perr(format!("{rel}: {e}")))?
            .into_iter()
            .next()
            .ok_or_else(|| perr(format!("{rel}: {name} not read")))?;
        let mut m = Movie::parse(&data).map_err(|e| perr(format!("{rel}: {e}")))?;
        let mut n = BTreeMap::new();
        for (alias, like) in ICONS {
            n.insert(
                alias,
                m.add_label_alias(like, alias)
                    .map_err(|e| perr(format!("{rel}: {e}")))?,
            );
        }
        let res = m.to_res().map_err(|e| perr(format!("{rel}: {e}")))?;
        Movie::parse(&res).map_err(|e| perr(format!("{rel}: the written movie: {e}")))?;
        if n.values().any(|&v| v != 3) {
            return fail(format!("{rel}: weaponicon labels added {n:?}"));
        }
        out.say(format!("  {rel}: weaponicon labels added {n:?}"));
        let dir = rel.replace('/', "_").replace(".fbrb", "");
        out.write(&format!("hud/{dir}/Menu/weaponicon.res"), res);
    }
    Ok(())
}

/// The `duplicates` root (`duplicates.main`) into `out`. `ww2`: the WW2 build folder (its `bf1943_vehicles` root's
/// LCVP); `game`: the game copy (the rowboat, the common bundles).
///
/// # Errors
/// A source missing, a check failed, or the movie refused.
pub fn build(ctx: &Ctx<'_>, game: &Path, ww2: Option<&Path>, out: &mut Out) -> Result<(), Bf1943Error> {
    for (source, asset, new, kind, name) in COPIES {
        let data = if let Some(rel) = source.strip_prefix("bf1943_vehicles:") {
            let Some(w) = ww2 else {
                return fail(format!("{asset}: the WW2 build folder's bf1943_vehicles root needed"));
            };
            let p = w.join("bf1943_vehicles").join(rel);
            std::fs::read(&p).map_err(|e| perr(format!("{}: {e} (run bf1943_vehicles first)", p.display())))?
        } else {
            ctx.stock(&format!("{source}.dbx"))?
        };
        duplicate(&data, asset, new, kind, name, out)?;
    }
    hud_icons(game, out)
}
