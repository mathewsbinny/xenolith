//! Producers P4, the WW2 weapon parts the rebuild models (rounds BF43-P4F, BF43-P4G): `scopes.py` (the `scopes` root:
//! the unscoped Springfield and k98, their bayonet versions, the iron-sight weapons and trees, the Type 38's iron
//! tree), `attachments.py` (the `meshes` root: the rifles' bayonets, rifle grenades and scopes) and `weapons.py` (the
//! `weapons` root: the Garand / Type 5 versions, the hand grenades, the WW2-named copies, the finite firings), as made
//! entries of the `weapons` group, in the rebuild's order.
//!
//! They read the stock BFBC2 copy, BF1943's Xbox 360 package and bfo's own WW2 source files (`assets/ww2`,
//! reassembled: the Type 30 bayonet's model). `scopes` and `weapons` read `bf1943_weapons`' root (`bf1943`): from the
//! WW2 build folder (`--ww2`) when it has one, else made here (the effects driver first, into `work`, as P4 runs it).
//! With a WW2 build folder each producer's root is written there too, for the producers after it (the level builds
//! read `meshes`, `scopes`, `weapons`).

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use super::{Made, MadeReport, MadeSources, pipe};
use crate::Bf1943Error;
use crate::families::{self, Ctx, Out, Src};

/// The weapon-part producers, in the rebuild's order (`scopes-meshes` is still taken for `scopes`).
pub const WEAPON_FAMILIES: &[&str] = &["scopes", "meshes", "weapons"];

fn put_root(root: &Path, files: &BTreeMap<String, Vec<u8>>) -> Result<(), Bf1943Error> {
    if root.exists() {
        std::fs::remove_dir_all(root).map_err(|e| pipe(format!("{}: {e}", root.display())))?;
    }
    for (n, d) in files {
        let mut p = root.to_path_buf();
        p.extend(n.split('/'));
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| pipe(format!("{}: {e}", dir.display())))?;
        }
        std::fs::write(&p, d).map_err(|e| pipe(format!("{}: {e}", p.display())))?;
    }
    Ok(())
}

fn take(
    rep: &mut MadeReport,
    out: Out,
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
            .into_iter()
            .filter(|(n, _)| n.contains('/'))
            .map(|(n, d)| Made::new("weapons", n, d)),
    );
    Ok(())
}

/// Every file under `dir`, by its path there with forward slashes.
fn read_root(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>, Bf1943Error> {
    let mut files = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let rd = std::fs::read_dir(&d).map_err(|e| pipe(format!("{}: {e}", d.display())))?;
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(rel) = p.strip_prefix(dir) {
                let data = std::fs::read(&p).map_err(|er| pipe(format!("{}: {er}", p.display())))?;
                files.insert(rel.to_string_lossy().replace('\\', "/"), data);
            }
        }
    }
    Ok(files)
}

/// `bf1943_weapons`' root: the WW2 build folder's, or made now (the effects driver's ported partitions first: read
/// back from `work/bf1943_fx` when it was run there, else run into it).
fn bf1943_root(
    source: &Src,
    ctx: &Ctx<'_>,
    ww2: Option<&Path>,
    work: &Path,
    log: &mut dyn FnMut(&str),
) -> Result<BTreeMap<String, Vec<u8>>, Bf1943Error> {
    if let Some(dir) = ww2.map(|w| w.join("bf1943")).filter(|d| d.is_dir()) {
        log(&format!("P4 weapons: bf1943_weapons' root from {}", dir.display()));
        return read_root(&dir);
    }
    let fx_dir = work.join("bf1943_fx");
    let fx: HashSet<String> = if fx_dir.join("fx.json").is_file() {
        families::fx::ported(&fx_dir)?
    } else {
        std::fs::create_dir_all(&fx_dir).map_err(|e| pipe(format!("{}: {e}", fx_dir.display())))?;
        log("P4 weapons: the effects driver first (bf1943_fx), for bf1943_weapons");
        let parts = families::fx::build(ctx, &fx_dir, log)?;
        source.drop_memo();
        parts.into_iter().collect()
    };
    let wctx = Ctx::new(source, ctx.ix, ctx.cat, fx)?;
    log("P4 weapons: bf1943_weapons (the bf1943 root)");
    let out = families::weapons::build_all(&wctx, &[], log)?;
    source.drop_memo();
    if let Some(w) = ww2 {
        put_root(&w.join("bf1943"), &out.files)?;
    }
    Ok(out.files)
}

/// Runs the weapon-part producers of `wanted` (all of [`WEAPON_FAMILIES`] when empty). `assets`: bfo's
/// `assets/ww2` folder, reassembled. `ww2`: the WW2 build folder to read the `bf1943` root from and write each root
/// into, if any. `work`: where the effects driver runs when the `bf1943` root is made here.
///
/// # Errors
/// A source that does not open, an asset missing, any producer's failure.
pub fn produce_weapons(
    src: &MadeSources,
    cache: Option<&Path>,
    assets: &Path,
    ww2: Option<&Path>,
    work: &Path,
    wanted: &[String],
    log: &mut dyn FnMut(&str),
) -> Result<MadeReport, Bf1943Error> {
    let want = |f: &str| wanted.is_empty() || wanted.iter().any(|w| w == f || (f == "scopes" && w == "scopes-meshes"));
    let mut rep = MadeReport::default();
    let source = Src::open(&src.xbla)?;
    let ix = families::index(&src.bfbc2);
    let exe = src.bfbc2.join("BFBC2Game.exe");
    let cat = families::catalogue(&ix, Some(&exe), &src.bfbc2, cache, &mut |l| log(l))?;
    let ctx = Ctx::new(&source, &ix, &cat, HashSet::new())?;
    let bf1943 = if want("scopes") || want("weapons") {
        Some(bf1943_root(&source, &ctx, ww2, work, log)?)
    } else {
        None
    };
    let ported = bf1943.as_ref().map(|f| families::scopes::Ported::of_files(&ctx, f));
    if let (true, Some(p)) = (want("scopes"), ported.as_ref()) {
        log("P4 scopes: the unscoped Springfield and k98, their bayonet versions, the iron sights (scopes.py)");
        let mut out = Out::default();
        families::iron::build_scopes(&ctx, p, &mut out)?;
        take(&mut rep, out, "scopes", ww2, log)?;
    }
    if want("meshes") {
        log("P4 meshes: the rifles' bayonets, rifle grenades and scopes (attachments.py)");
        let glb_path = assets.join(families::attachments::TYPE30_GLB);
        let glb = std::fs::read(&glb_path).map_err(|e| pipe(format!("{}: {e}", glb_path.display())))?;
        let mut out = Out::default();
        families::attachments::build(&ctx, &glb, &mut out)?;
        take(&mut rep, out, "meshes", ww2, log)?;
    }
    if let (true, Some(p)) = (want("weapons"), ported.as_ref()) {
        log("P4 weapons: the WW2 rifles' and copies' weapon partitions (weapons.py)");
        let mut out = Out::default();
        families::rifles::build(&ctx, &|n| p.read(n), &mut out)?;
        take(&mut rep, out, "weapons", ww2, log)?;
    }
    Ok(rep)
}
