//! Producers P4, the WW2 soldiers (round BF43-P4J, task BF43-PORT-15): `soldiers.py` (the `soldiers` root:
//! Battlefield 1943's six third-person soldiers and both first-person arm sets under `Characters/WW2/`, their LOD
//! settings, mesh assets, skeleton poses, kit joints trees, textures and the `sp_01` shader clone list) as made entries
//! of the `soldiers` group. They read the stock BFBC2 copy and BF1943's Xbox 360 package only.
//!
//! Round BF43-P4K: `kits.py` with `kitbags.py` (the `kits` root: BF1943's kit bags, the soldier sound, the eight WW2
//! kits and their two teams) as made entries of the `kits` group. It also reads the WW2 build folder (`--ww2`, needed):
//! the weapons roots (`weapons`, `scopes`, `bf1943`, `melee`, `m1897`, `type38`, `type100`), `bf1943_fx` and, unless
//! `soldiers` is made in the same run, the `soldiers` root's `soldiers.json`.

use std::collections::HashSet;
use std::path::Path;

use super::p4weapons::put_root;
use super::{Made, MadeReport, MadeSources};
use crate::Bf1943Error;
use crate::families::{self, Ctx, Out, Src};

/// The soldier producers, in the rebuild's order.
pub const SOLDIER_FAMILIES: &[&str] = &["soldiers", "kits"];

fn take(
    rep: &mut MadeReport,
    out: &Out,
    group: &'static str,
    root: &str,
    ww2: Option<&Path>,
    log: &mut dyn FnMut(&str),
) -> Result<(), Bf1943Error> {
    for l in &out.log {
        log(l);
    }
    if let Some(w) = ww2 {
        put_root(&w.join(root), &out.files)?;
    }
    rep.made.extend(
        out.files
            .iter()
            .filter(|(n, _)| n.contains('/'))
            .map(|(n, d)| Made::new(group, n.clone(), d.clone())),
    );
    Ok(())
}

/// Runs the soldier producers of `wanted` (all of [`SOLDIER_FAMILIES`] when empty); each root is also written into
/// the WW2 build folder `ww2` when given.
///
/// # Errors
/// A source that does not open, any producer's failure.
pub fn produce_soldiers(
    src: &MadeSources,
    cache: Option<&Path>,
    ww2: Option<&Path>,
    wanted: &[String],
    log: &mut dyn FnMut(&str),
) -> Result<MadeReport, Bf1943Error> {
    let want = |f: &str| wanted.is_empty() || wanted.iter().any(|w| w == f);
    let mut rep = MadeReport::default();
    let source = Src::open(&src.xbla)?;
    let ix = families::index(&src.bfbc2);
    let exe = src.bfbc2.join("BFBC2Game.exe");
    let cat = families::catalogue(&ix, Some(&exe), &src.bfbc2, cache, &mut |l| log(l))?;
    let ctx = Ctx::new(&source, &ix, &cat, HashSet::new())?;
    let mut soldiers_json: Option<Vec<u8>> = None;
    if want("soldiers") {
        log("P4 soldiers: BF1943's soldiers and first-person arms under Characters/WW2 (soldiers.py)");
        let mut out = Out::default();
        families::soldiers::build(&ctx, &src.bfbc2, &mut out)?;
        take(&mut rep, &out, "soldiers", "soldiers", ww2, log)?;
        soldiers_json = out.files.get("soldiers.json").cloned();
    }
    if want("kits") {
        log("P4 kits: BF1943's kit bags, the WW2 kits and teams (kits.py, kitbags.py)");
        let Some(w) = ww2 else {
            return Err(crate::made::pipe(
                "P4 kits: --ww2 needed (the weapons roots, bf1943_fx, soldiers)".to_owned(),
            ));
        };
        let mut out = Out::default();
        families::kits::build(&ctx, &src.bfbc2, w, soldiers_json.as_deref(), &mut out)?;
        take(&mut rep, &out, "kits", "kits", ww2, log)?;
    }
    Ok(rep)
}
