//! Producers P4, the WW2 weapon parts the rebuild models (rounds BF43-P4F, BF43-P4G): `scopes.py` (the `scopes` root:
//! the unscoped Springfield and k98, their bayonet versions, the iron-sight weapons and trees, the Type 38's iron
//! tree), `attachments.py` (the `meshes` root: the rifles' bayonets, rifle grenades and scopes) and `weapons.py` (the
//! `weapons` root: the Garand / Type 5 versions, the hand grenades, the WW2-named copies, the finite firings), then
//! (round BF43-P4H) `type38.py` (the `type38` root: the Type 38 from the CC-BY model in three versions) and `melee.py`
//! (the `melee` root: the bayonet thrust in the knife's slot, on the bayonet rifles of `weapons`, `scopes` and
//! `type38`), as made entries of the `weapons` group. Round BF43-P4I: `grime.py --apply` weathers the `type38` root's
//! `Type38_D` as the rebuild does (its `.orig` and `.grime.json` beside it).
//!
//! They read the stock BFBC2 copy, BF1943's Xbox 360 package and bfo's own WW2 source files (`assets/ww2`,
//! reassembled or as their parts: the Type 30 bayonet's and the Type 38's models). `scopes` and `weapons` read `bf1943_weapons`' root (`bf1943`): from the
//! WW2 build folder (`--ww2`) when it has one, else made here (the effects driver first, into `work`, as P4 runs it).
//! With a WW2 build folder each producer's root is written there too, for the producers after it (the level builds
//! read `meshes`, `scopes`, `weapons`).

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use super::{Made, MadeReport, MadeSources, pipe};
use crate::Bf1943Error;
use crate::families::{self, Ctx, Out, Src};

/// The weapon-part producers, in the rebuild's order (`scopes-meshes` is still taken for `scopes`).
pub const WEAPON_FAMILIES: &[&str] = &[
    "scopes",
    "meshes",
    "weapons",
    "type38",
    "melee",
    "m1897",
    "type100",
    "shingunto",
    "rifle_grenades",
    "duplicates",
    "bf1943_jp_bazooka",
];

/// The roots of round BF43-P4L, each made by [`produce_root`] from the stock copy and BF1943's package (and
/// `duplicates` from the WW2 build folder's `bf1943_vehicles`), in the rebuild's order.
pub const P4L_ROOTS: &[&str] = &[
    "m1897",
    "type100",
    "shingunto",
    "rifle_grenades",
    "duplicates",
    "bf1943_jp_bazooka",
];

pub(super) fn put_root(root: &Path, files: &BTreeMap<String, Vec<u8>>) -> Result<(), Bf1943Error> {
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
) -> Result<BTreeMap<String, Vec<u8>>, Bf1943Error> {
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
            .map(|(n, d)| Made::new("weapons", n.clone(), d.clone())),
    );
    Ok(out.files)
}

/// A root made earlier in this run, else the WW2 build folder's.
fn root_of(
    made: Option<BTreeMap<String, Vec<u8>>>,
    ww2: Option<&Path>,
    root: &str,
) -> Result<BTreeMap<String, Vec<u8>>, Bf1943Error> {
    if let Some(m) = made {
        return Ok(m);
    }
    match ww2.map(|w| w.join(root)).filter(|d| d.is_dir()) {
        Some(dir) => read_root(&dir),
        None => Err(pipe(format!(
            "P4 melee: the {root} root is neither made in this run nor in --ww2"
        ))),
    }
}

/// A bfo `assets/ww2` file, whole or as its `.partNN` pieces in order.
fn asset(assets: &Path, rel: &str) -> Result<Vec<u8>, Bf1943Error> {
    let whole = assets.join(rel);
    if whole.is_file() {
        return std::fs::read(&whole).map_err(|e| pipe(format!("{}: {e}", whole.display())));
    }
    let mut out = Vec::new();
    for k in 1..100 {
        let p = std::path::PathBuf::from(format!("{}.part{k:02}", whole.display()));
        if !p.is_file() {
            break;
        }
        out.extend(std::fs::read(&p).map_err(|e| pipe(format!("{}: {e}", p.display())))?);
    }
    if out.is_empty() {
        return Err(pipe(format!("{}: missing", whole.display())));
    }
    Ok(out)
}

/// Every file under `dir`, by its path there with forward slashes.
pub(super) fn read_root(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>, Bf1943Error> {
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
    let bf1943 = if want("scopes") || want("weapons") || want("type38") || want("melee") {
        Some(bf1943_root(&source, &ctx, ww2, work, log)?)
    } else {
        None
    };
    let ported = bf1943.as_ref().map(|f| families::scopes::Ported::of_files(&ctx, f));
    let (mut scopes_root, mut weapons_root, mut type38_root) = (None, None, None);
    if let (true, Some(p)) = (want("scopes"), ported.as_ref()) {
        log("P4 scopes: the unscoped Springfield and k98, their bayonet versions, the iron sights (scopes.py)");
        let mut out = Out::default();
        families::iron::build_scopes(&ctx, p, &mut out)?;
        scopes_root = Some(take(&mut rep, out, "scopes", ww2, log)?);
    }
    if want("meshes") {
        log("P4 meshes: the rifles' bayonets, rifle grenades and scopes (attachments.py)");
        let glb = asset(assets, families::attachments::TYPE30_GLB)?;
        let mut out = Out::default();
        families::attachments::build(&ctx, &glb, &mut out)?;
        take(&mut rep, out, "meshes", ww2, log)?;
    }
    if let (true, Some(p)) = (want("weapons"), ported.as_ref()) {
        log("P4 weapons: the WW2 rifles' and copies' weapon partitions (weapons.py)");
        let mut out = Out::default();
        families::rifles::build(&ctx, &|n| p.read(n), &mut out)?;
        weapons_root = Some(take(&mut rep, out, "weapons", ww2, log)?);
    }
    if let (true, Some(p)) = (want("type38"), ported.as_ref()) {
        log("P4 type38: the Arisaka Type 38 on the ported k98, iron / scoped / bayonet (type38.py)");
        let model = asset(assets, families::type38::TYPE38_GLB)?;
        let bayonet = asset(assets, families::attachments::TYPE30_GLB)?;
        let mut out = Out::default();
        families::type38::build(&ctx, &|n| p.read(n), &model, &bayonet, &src.bfbc2, &mut out)?;
        log("P4 type38: the grime pass on Type38_D (grime.py --apply)");
        families::grime::apply_type38(&|n| ctx.stock(n), &mut out)?;
        type38_root = Some(take(&mut rep, out, "type38", ww2, log)?);
    }
    if let (true, Some(p)) = (want("melee"), ported.as_ref()) {
        log("P4 melee: the bayonet thrust in the knife's slot (melee.py)");
        let w = root_of(weapons_root, ww2, "weapons")?;
        let s = root_of(scopes_root, ww2, "scopes")?;
        let t = root_of(type38_root, ww2, "type38")?;
        let mut out = Out::default();
        families::melee::build(&ctx, &|n| p.read(n), &w, &s, &t, &mut out)?;
        take(&mut rep, out, "melee", ww2, log)?;
    }
    let mut levels = families::w97::Levels::new(&src.bfbc2);
    for root in P4L_ROOTS.iter().filter(|r| want(r)) {
        log(&format!("P4 {root}"));
        let mut out = Out::default();
        produce_root(&ctx, root, &src.bfbc2, assets, ww2, &mut levels, &mut out)?;
        take(&mut rep, out, root, ww2, log)?;
    }
    Ok(rep)
}

/// One root of [`P4L_ROOTS`] into `out` (names relative to the root): `m1897` (`winchester1897.py`), `type100`,
/// `shingunto`, `rifle_grenades` (`rg_projectiles.py`, its `firings` folder included), each weathered by the grime
/// pass where the rebuild weathers it (`grime.py --apply`: the tool's map kept as `.orig`), `duplicates` (the LCVP
/// from `ww2`'s `bf1943_vehicles` root) and `bf1943_jp_bazooka`.
///
/// # Errors
/// An unknown root, a source missing, or the producer's failure.
pub fn produce_root(
    ctx: &Ctx<'_>,
    root: &str,
    game: &Path,
    assets: &Path,
    ww2: Option<&Path>,
    levels: &mut families::w97::Levels,
    out: &mut Out,
) -> Result<(), Bf1943Error> {
    match root {
        "m1897" => {
            let model = asset(assets, families::m1897::M1897_GLB)?;
            families::m1897::build(ctx, &model, levels, out)?;
            let m = families::m1897::map;
            families::grime::apply_item(
                &|n| ctx.stock(n),
                families::m1897::GRIME_LABEL,
                &m("D"),
                Some(&m("N")),
                Some(&m("S")),
                out,
            )
            .map(|_| ())
        }
        "duplicates" => families::duplicates::build(ctx, game, ww2, out),
        "rifle_grenades" => {
            families::rgproj::build(ctx, levels, out)?;
            let d = format!("{}.res", families::rgproj::TEXTURE);
            families::grime::apply_item(&|n| ctx.stock(n), families::rgproj::GRIME_LABEL, &d, None, None, out)
                .map(|_| ())
        }
        "shingunto" => {
            families::shingunto::build(ctx, levels, out)?;
            let d = format!("{}.res", families::shingunto::ww2_dm());
            families::grime::apply_item(&|n| ctx.stock(n), families::shingunto::GRIME_LABEL, &d, None, None, out)
                .map(|_| ())
        }
        "type100" => families::type100::build(ctx, levels, out),
        "bf1943_jp_bazooka" => families::bazooka::build(ctx, out),
        other => Err(pipe(format!("P4: no producer for the {other} root"))),
    }
}
