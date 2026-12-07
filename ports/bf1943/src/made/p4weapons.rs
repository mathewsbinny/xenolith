//! Producers P4, the WW2 weapon parts the rebuild models (round BF43-P4F): the rifles' bayonets, rifle grenades
//! and scopes (`attachments.py`, the `meshes` root) and the unscoped Springfield and k98 with their bayonet versions
//! (`scopes.py`'s meshes, the `scopes` root), as made entries of the `weapons` group.
//!
//! They read the stock BFBC2 copy, BF1943's Xbox 360 package and bfo's own WW2 source files (`assets/ww2`,
//! reassembled: the Type 30 bayonet's model). With a WW2 build folder (`--ww2`) each producer's root is written
//! there too, as the rebuild lays it out, for the producers after it (the level builds read `meshes`).

use std::path::Path;

use super::{Made, MadeReport, MadeSources, pipe};
use crate::Bf1943Error;
use crate::families::{self, Ctx, Out, Src};

/// The weapon-part producers, in the rebuild's order.
pub const WEAPON_FAMILIES: &[&str] = &["scopes-meshes", "meshes"];

fn put_root(root: &Path, out: &Out) -> Result<(), Bf1943Error> {
    if root.exists() {
        std::fs::remove_dir_all(root).map_err(|e| pipe(format!("{}: {e}", root.display())))?;
    }
    for (n, d) in &out.files {
        let mut p = root.to_path_buf();
        p.extend(n.split('/'));
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| pipe(format!("{}: {e}", dir.display())))?;
        }
        std::fs::write(&p, d).map_err(|e| pipe(format!("{}: {e}", p.display())))?;
    }
    Ok(())
}

/// Runs the weapon-part producers of `wanted` (all of [`WEAPON_FAMILIES`] when empty). `assets`: bfo's
/// `assets/ww2` folder, reassembled. `ww2`: the WW2 build folder to write each root into, if any.
///
/// # Errors
/// A source that does not open, an asset missing, any producer's failure.
pub fn produce_weapons(
    src: &MadeSources,
    cache: Option<&Path>,
    assets: &Path,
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
    let ctx = Ctx::new(&source, &ix, &cat, std::collections::HashSet::new())?;
    if want("scopes-meshes") {
        log("P4 scopes-meshes: the unscoped Springfield and k98 and their bayonet meshes (scopes.py)");
        let Some(w) = ww2 else {
            return Err(pipe(
                "scopes-meshes: --ww2 <the WW2 build folder with the bf1943 root> needed",
            ));
        };
        let mut out = Out::default();
        families::scopes::build_meshes(&ctx, &w.join("bf1943"), &mut out)?;
        for l in &out.log {
            log(l);
        }
        rep.made.extend(
            out.files
                .into_iter()
                .filter(|(n, _)| n.contains('/'))
                .map(|(n, d)| Made::new("weapons", n, d)),
        );
    }
    if want("meshes") {
        log("P4 meshes: the rifles' bayonets, rifle grenades and scopes (attachments.py)");
        let glb_path = assets.join(families::attachments::TYPE30_GLB);
        let glb = std::fs::read(&glb_path).map_err(|e| pipe(format!("{}: {e}", glb_path.display())))?;
        let mut out = Out::default();
        families::attachments::build(&ctx, &glb, &mut out)?;
        for l in &out.log {
            log(l);
        }
        if let Some(w) = ww2 {
            put_root(&w.join("meshes"), &out)?;
        }
        rep.made.extend(
            out.files
                .into_iter()
                .filter(|(n, _)| n.contains('/'))
                .map(|(n, d)| Made::new("weapons", n, d)),
        );
    }
    Ok(rep)
}
