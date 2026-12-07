//! Producers P4, the WW2 soldiers (round BF43-P4J, task BF43-PORT-15): `soldiers.py` (the `soldiers` root:
//! Battlefield 1943's six third-person soldiers and both first-person arm sets under `Characters/WW2/`, their LOD
//! settings, mesh assets, skeleton poses, kit joints trees, textures and the `sp_01` shader clone list) as made entries
//! of the `soldiers` group. They read the stock BFBC2 copy and BF1943's Xbox 360 package only.

use std::collections::HashSet;
use std::path::Path;

use super::p4weapons::put_root;
use super::{Made, MadeReport, MadeSources};
use crate::Bf1943Error;
use crate::families::{self, Ctx, Out, Src};

/// The soldier producers, in the rebuild's order.
pub const SOLDIER_FAMILIES: &[&str] = &["soldiers"];

fn take(
    rep: &mut MadeReport,
    out: &Out,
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
            .map(|(n, d)| Made::new("soldiers", n.clone(), d.clone())),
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
    if want("soldiers") {
        log("P4 soldiers: BF1943's soldiers and first-person arms under Characters/WW2 (soldiers.py)");
        let mut out = Out::default();
        families::soldiers::build(&ctx, &src.bfbc2, &mut out)?;
        take(&mut rep, &out, "soldiers", ww2, log)?;
    }
    Ok(rep)
}
