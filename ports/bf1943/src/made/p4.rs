//! Producers P4: the BF1943 family drivers ([`crate::families`]) as made entries - the effects and sounds
//! (`bf1943_fx`), the weapons (`bf1943_weapons`), the vehicles (`bf1943_vehicles`) and the static objects
//! (`bf1943_objects --wake`) and the rifle grenade animations on one grenade seat (`anims.py`), from the player's stock BFBC2
//! copy and BF1943 XBLA package, BFBC2's partition catalogue cached on disk (`dbxcatalogue::cache::in_work`).
//!
//! The effects driver runs first: the other drivers' references resolve to the partitions it ported. Its files are
//! written into `<work>/bf1943_fx` (the sound porter writes as it goes) and read back as entries; the drivers' work
//! reports (`<name>.json`, `fx.json`) are not entries.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{Made, MadeReport, MadeSources, pipe};
use crate::Bf1943Error;
use crate::families::{self, Ctx, Src};

/// The families P4 makes, in the order they run.
pub const FAMILIES: &[&str] = &["fx", "weapons", "vehicles", "objects", "anims"];

/// Every file under `dir`: (path relative to it with forward slashes, bytes), in path order.
fn files_under(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, Bf1943Error> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let rd = std::fs::read_dir(&d).map_err(|e| pipe(format!("{}: {e}", d.display())))?;
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(rel) = p.strip_prefix(dir) {
                let data = std::fs::read(&p).map_err(|er| pipe(format!("{}: {er}", p.display())))?;
                out.push((rel.to_string_lossy().replace('\\', "/"), data));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// A driver's file is an entry unless it is a top-level work report.
#[allow(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "the drivers' own report names"
)]
fn is_entry(name: &str) -> bool {
    name.contains('/') || !name.ends_with(".json")
}

/// Runs the P4 families of `wanted` (all of [`FAMILIES`] when empty). `cache`: the catalogue cache file
/// (`dbxcatalogue::cache::in_work(install)`; built there on the first run). `work`: a folder for the effects
/// driver's output (its manifest is read back when the effects are not wanted this run). `ww2`: the WW2 build
/// folder, if any: the vehicles', objects' and animations' roots are written there whole (`bf1943_vehicles`,
/// `bf1943_objects`, `anims`, their work reports included), as the rebuild leaves them (round BF43-P4L).
///
/// # Errors
/// A source that does not open, the catalogue's build refused, any driver's failure.
pub fn produce_p4(
    src: &MadeSources,
    cache: Option<&Path>,
    work: &Path,
    ww2: Option<&Path>,
    wanted: &[String],
    log: &mut dyn FnMut(&str),
) -> Result<MadeReport, Bf1943Error> {
    let root = |name: &str, files: &std::collections::BTreeMap<String, Vec<u8>>| -> Result<(), Bf1943Error> {
        match ww2 {
            Some(w) => super::p4weapons::put_root(&w.join(name), files),
            None => Ok(()),
        }
    };
    let want = |f: &str| wanted.is_empty() || wanted.iter().any(|w| w == f);
    let mut rep = MadeReport::default();
    let source = Src::open(&src.xbla)?;
    let ix = families::index(&src.bfbc2);
    let exe = src.bfbc2.join("BFBC2Game.exe");
    let cat = families::catalogue(&ix, Some(&exe), &src.bfbc2, cache, &mut |l| log(l))?;
    let fx_dir: PathBuf = work.join("bf1943_fx");
    let fx: HashSet<String> = if want("fx") {
        if fx_dir.exists() {
            std::fs::remove_dir_all(&fx_dir).map_err(|e| pipe(format!("{}: {e}", fx_dir.display())))?;
        }
        std::fs::create_dir_all(&fx_dir).map_err(|e| pipe(format!("{}: {e}", fx_dir.display())))?;
        let ctx = Ctx::new(&source, &ix, &cat, HashSet::new())?;
        log("P4 fx: the effects and sounds (bf1943_fx)");
        let parts = families::fx::build(&ctx, &fx_dir, log)?;
        for (name, data) in files_under(&fx_dir)? {
            if is_entry(&name) {
                rep.made.push(Made::new(
                    if name.starts_with("sound/") { "sounds" } else { "fx" },
                    name,
                    data,
                ));
            }
        }
        source.drop_memo();
        parts.into_iter().collect()
    } else {
        families::fx::ported(&fx_dir)?
    };
    let ctx = Ctx::new(&source, &ix, &cat, fx)?;
    if want("weapons") {
        log("P4 weapons: bf1943_weapons");
        let out = families::weapons::build_all(&ctx, &[], log)?;
        rep.made.extend(
            out.files
                .into_iter()
                .filter(|(n, _)| is_entry(n))
                .map(|(n, d)| Made::new("weapons", n, d)),
        );
        source.drop_memo();
    }
    let havok = if want("vehicles") || want("objects") {
        let exe_bytes = std::fs::read(&exe).map_err(|e| pipe(format!("{}: {e}", exe.display())))?;
        Some(
            x360_frostbite::bfbc1::load_havok_port_data(&exe_bytes)
                .map_err(|e| pipe(format!("{}: {e}", exe.display())))?,
        )
    } else {
        None
    };
    if let (true, Some(havok)) = (want("vehicles"), havok.as_ref()) {
        log("P4 vehicles: bf1943_vehicles");
        let out = families::vehicles::build_all(&ctx, havok, &[], log)?;
        root("bf1943_vehicles", &out.files)?;
        rep.made.extend(
            out.files
                .into_iter()
                .filter(|(n, _)| is_entry(n))
                .map(|(n, d)| Made::new("vehicles", n, d)),
        );
        source.drop_memo();
    }
    if let (true, Some(havok)) = (want("objects"), havok.as_ref()) {
        log("P4 objects: bf1943_objects --wake");
        let out = families::objects::build_all(&ctx, havok, log)?;
        root("bf1943_objects", &out.files)?;
        rep.made.extend(
            out.files
                .into_iter()
                .filter(|(n, _)| is_entry(n))
                .map(|(n, d)| Made::new("objects", n, d)),
        );
        source.drop_memo();
    }
    if want("anims") {
        log("P4 anims: the rifle grenade animations (anims.py)");
        let out = families::rgl::build_anims(&ctx)?;
        root("anims", &out.files)?;
        rep.made
            .extend(out.files.into_iter().map(|(n, d)| Made::new("weapons", n, d)));
    }
    Ok(rep)
}
