//! Producers P4, the level builds ([`crate::levelbuild`]): per BF1943 level, the effects and objects the level adds to
//! Wake's builds (`ww2_level_build` fx / objects: Guadalcanal, Iwo Jima, Coral Sea), the material grid
//! (`material_grid.py`), the install's ports (`wake_install.ports`) and the emitter atlas (`emitter_atlas.py`), as
//! made entries.
//!
//! They read the WW2 build folder `w` (`work\ww2`: Wake's builds and the earlier producers' roots, the Python's
//! layout) and write each producer's root there in its order, as the rebuild does (`rebuild_all.py`: fx, objects,
//! grid, ports, atlas): the later producers read the earlier ones' roots. The entries are the producers' outputs
//! before the install's patch pass (`patch_refs`, the level renames): a recipe entry the install patched is not
//! matched by them.

use std::path::Path;

use super::{Made, MadeReport, MadeSources, pipe};
use crate::Bf1943Error;
use crate::families::{self, Ctx, Src};
use crate::levelbuild;

/// The level producers, in the order they run.
pub const LEVEL_FAMILIES: &[&str] = &["level-fx", "level-objects", "grid", "ports", "atlas"];

/// The four BF1943 levels, Wake first.
pub const LEVELS: [&str; 4] = ["wake_island_s", "guadal_canal", "iwo_jima_s", "coral_sea"];

/// The recipe group of a level producer's file.
fn group_of(name: &str) -> &'static str {
    let l = name.to_lowercase();
    if l.starts_with("sound/") {
        "sounds"
    } else if l.starts_with("levels/") {
        "level"
    } else if l.starts_with("objects/") {
        "objects"
    } else {
        "fx"
    }
}

/// A producer's file is an entry unless it is one of its top-level work reports.
fn is_entry(name: &str) -> bool {
    name.contains('/')
}

/// Writes `files` under `root` (emptied first): the root the later producers read.
fn put_root(root: &Path, files: &[(String, Vec<u8>)]) -> Result<(), Bf1943Error> {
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

/// Runs the level producers of `wanted` (all of [`LEVEL_FAMILIES`] when empty) for `levels` (all of [`LEVELS`] when
/// empty) over the WW2 build folder `w`. `cache`: the catalogue cache file. `scratch`: a folder for the producers'
/// work (emptied per producer).
///
/// # Errors
/// A source that does not open, the catalogue's build refused, any producer's failure.
#[allow(clippy::too_many_lines, reason = "one block per producer, in the rebuild's order")]
pub fn produce_levels(
    src: &MadeSources,
    cache: Option<&Path>,
    w: &Path,
    scratch: &Path,
    wanted: &[String],
    levels: &[String],
    log: &mut dyn FnMut(&str),
) -> Result<MadeReport, Bf1943Error> {
    let want = |f: &str| wanted.is_empty() || wanted.iter().any(|x| x == f);
    let lvs: Vec<String> = if levels.is_empty() {
        LEVELS.iter().map(|s| (*s).to_owned()).collect()
    } else {
        levels.to_vec()
    };
    let mut rep = MadeReport::default();
    let source = Src::open(&src.xbla)?;
    let ix = families::index(&src.bfbc2);
    let exe = src.bfbc2.join("BFBC2Game.exe");
    let cat = families::catalogue(&ix, Some(&exe), &src.bfbc2, cache, &mut |l| log(l))?;
    let game = src.bfbc2.to_string_lossy().into_owned();
    let ws = w.to_string_lossy().into_owned();
    let bp = |m: String| pipe(m);
    let havok = if want("level-objects") {
        let b = std::fs::read(&exe).map_err(|e| bp(format!("{}: {e}", exe.display())))?;
        Some(x360_frostbite::bfbc1::load_havok_port_data(&b).map_err(|e| bp(format!("{}: {e}", exe.display())))?)
    } else {
        None
    };
    for lv in &lvs {
        let wake = lv == "wake_island_s";
        let sfx = |r: &str| if wake { r.to_owned() } else { format!("{r}_{lv}") };
        if want("level-fx") && !wake {
            log(&format!("P4 level-fx {lv}: ww2_level_build fx"));
            let ctx = Ctx::new(&source, &ix, &cat, families::fx::ported(&w.join("bf1943_fx"))?)?;
            let out = levelbuild::objects::fx_out(w, lv);
            let run = levelbuild::fx::step_fx(&ctx, w, lv, &out)?;
            for l in &run.log {
                log(l);
            }
            rep.made.extend(
                run.files
                    .into_iter()
                    .filter(|(n, _)| is_entry(n))
                    .map(|(n, d)| Made::new(group_of(&n), n, d)),
            );
            source.drop_memo();
        }
        if let (true, false, Some(havok)) = (want("level-objects"), wake, havok.as_ref()) {
            log(&format!("P4 level-objects {lv}: ww2_level_build objects"));
            let ctx = Ctx::new(&source, &ix, &cat, levelbuild::objects::level_fx_ported(w, lv)?)?;
            let (out, report) = levelbuild::objects::step_objects(&ctx, havok, w, lv)?;
            for l in &out.log {
                log(l);
            }
            let failed = report
                .get("failed")
                .and_then(serde_json::Value::as_object)
                .map_or(0, serde_json::Map::len);
            if failed > 0 {
                return Err(bp(format!("{lv} objects: {failed} failed")));
            }
            let files: Vec<(String, Vec<u8>)> = out.files.into_iter().collect();
            put_root(&levelbuild::objects::objects_out(w, lv), &files)?;
            rep.made.extend(
                files
                    .into_iter()
                    .filter(|(n, _)| is_entry(n))
                    .map(|(n, d)| Made::new("objects", n, d)),
            );
            source.drop_memo();
        }
        let fx = families::fx::ported(&w.join("bf1943_fx"))?;
        if want("grid") {
            log(&format!("P4 grid {lv}: material_grid"));
            let ctx = Ctx::new(&source, &ix, &cat, fx.clone())?;
            let dir = scratch.join("grid");
            let run = levelbuild::grid::material_grid(&ctx, &game, &ws, lv, &dir.to_string_lossy()).map_err(bp)?;
            let root = w.join(sfx("material_grid"));
            let files: Vec<(String, Vec<u8>)> = levelbuild::objects::walk(&dir)
                .into_iter()
                .map(|(n, p)| {
                    std::fs::read(&p)
                        .map(|d| (n, d))
                        .map_err(|e| bp(format!("{}: {e}", p.display())))
                })
                .collect::<Result<_, _>>()?;
            put_root(&root, &files)?;
            log(&format!(
                "grid {lv}: {} files, {} report lines",
                files.len(),
                run.report.len()
            ));
            rep.made.extend(
                files
                    .into_iter()
                    .filter(|(n, _)| is_entry(n))
                    .map(|(n, d)| Made::new(group_of(&n), n, d)),
            );
            source.drop_memo();
        }
        if want("ports") {
            log(&format!("P4 ports {lv}: wake_install.ports"));
            let ctx = Ctx::new(&source, &ix, &cat, fx.clone())?;
            let b =
                levelbuild::bindings::Binding::of(&game, &ws, lv).ok_or_else(|| bp(format!("{lv}: no bindings")))?;
            let run = levelbuild::ports::ports(&ctx, &b, None).map_err(bp)?;
            for l in &run.report {
                log(l);
            }
            rep.made.extend(
                run.files
                    .into_iter()
                    .filter(|(n, _)| is_entry(n))
                    .map(|(n, d)| Made::new(group_of(&n), n, d)),
            );
            source.drop_memo();
        }
        if want("atlas") {
            log(&format!("P4 atlas {lv}: emitter_atlas"));
            let dir = scratch.join("atlas");
            let run = levelbuild::atlas::emitter_atlas(&game, &ws, lv, &source, &dir.to_string_lossy()).map_err(bp)?;
            if let Some(f) = &run.failed {
                return Err(bp(format!("{lv} emitter atlas: {f}")));
            }
            put_root(&w.join(sfx("emitter_atlas")), &run.files)?;
            rep.made
                .extend(run.files.into_iter().filter(|(n, _)| is_entry(n)).map(|(n, d)| {
                    let entry = n.strip_prefix("partitions/").map_or_else(|| n.clone(), str::to_owned);
                    Made::new(group_of(&entry), entry, d)
                }));
            source.drop_memo();
        }
    }
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_and_entries() {
        assert_eq!(group_of("Sound/Impacts/x.dbx"), "sounds");
        assert_eq!(group_of("Levels/CORAL_SEA/emittertexturealpha.res"), "level");
        assert_eq!(group_of("Objects/Gameplay/Flag_JPN/Flag_JPN_Mesh.res"), "objects");
        assert_eq!(group_of("Effects/Impacts/e.dbx"), "fx");
        assert!(!is_entry("fx.json"));
        assert!(is_entry("Levels/X/y.dbx"));
    }
}
