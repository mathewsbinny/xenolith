//! `ww2_level_build`'s fx step for Guadalcanal, Iwo Jima and Coral Sea: the effects the level and its new objects
//! reach that neither BFBC2 nor Wake's builds have, ported by the effect porter with the level's own emitter copies,
//! and their sounds by the sound porter on `bf1943_fx`'s sound donors. Written into `<w>/<lv>_fx` with `fx.json`.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use x360_frostbite::effectport::{self, PortContext, Schema};

use super::objects::{level_roots, new_objects, walk};
use crate::Bf1943Error;
use crate::families::{self, Ctx, PyJson, StockIx, anims};

static REF: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"(?i)ref="([a-z0-9_/.\- ]+)/[0-9a-f-]{36}""#).ok());

/// `ctx.refs(part)`: the partitions a BF1943 partition references, lower case, in the document's order.
fn refs(ctx: &Ctx<'_>, part: &str) -> Result<Vec<String>, Bf1943Error> {
    let x = anims::xml(&ctx.src.data(&format!("{part}.dbx"))?, part)?;
    Ok(REF.as_ref().map_or_else(Vec::new, |r| {
        r.captures_iter(&x)
            .filter_map(|c| c.get(1).map(|m| m.as_str().to_lowercase()))
            .collect()
    }))
}

/// `wake_partitions()`: the lower partition names Wake's builds, the merged material grid and Wake's level folder
/// hold.
#[must_use]
pub fn wake_partitions(w: &Path) -> HashSet<String> {
    let roots = level_roots(w, "");
    let mut out = HashSet::new();
    for root in roots.iter().take(6) {
        for (rel, _) in walk(root) {
            if let Some(s) = rel.strip_suffix(".dbx") {
                out.insert(s.to_lowercase());
            }
        }
    }
    out
}

/// What the fx step makes: the files (`/`-separated names under `<lv>_fx`, `fx.json` last) and the partitions.
#[derive(Debug, Default)]
pub struct FxRun {
    /// The files, in the order written.
    pub files: Vec<(String, Vec<u8>)>,
    /// `fx.json`'s partitions.
    pub partitions: Vec<String>,
    /// The log lines.
    pub log: Vec<String>,
}

/// `step_fx(ctx, level)`: `ctx` over the game copy (its ported effects Wake's, `bf1943_fx.ported()`), `w` the WW2
/// build folder, `out` the level's fx folder (emptied: the sound porter writes there as it goes).
///
/// # Errors
/// A source that does not read; the porters' failures.
#[allow(clippy::too_many_lines, reason = "ww2_level_build.step_fx, step for step")]
pub fn step_fx(ctx: &Ctx<'_>, w: &Path, lv: &str, out: &Path) -> Result<FxRun, Bf1943Error> {
    let pipe = |m: String| Bf1943Error::Pipeline(m);
    let level = format!("levels/{lv}");
    let res = format!("{level}/");
    if out.exists() {
        std::fs::remove_dir_all(out).map_err(|e| pipe(format!("{}: {e}", out.display())))?;
    }
    std::fs::create_dir_all(out).map_err(|e| pipe(format!("{}: {e}", out.display())))?;
    let mut run = FxRun::default();
    let mut have = families::fx::ported(&w.join("bf1943_fx"))?;
    have.extend(wake_partitions(w));
    let six = StockIx(ctx.ix);
    let bc2 = effectport::bc2_partitions(&six);
    let mut keys: Vec<&str> = effectport::Source::keys(ctx.src).into_iter().collect();
    keys.sort_unstable();
    let folder = |b: &str| b.rsplit_once('/').map_or(String::new(), |(d, _)| d.to_owned());
    let mut starts = vec![level.clone()];
    for b in new_objects(ctx, w, lv)? {
        let f = folder(&b);
        starts.extend(
            keys.iter()
                .filter(|k| k.ends_with(".dbx") && folder(k) == f)
                .map(|k| k[..k.len() - 4].to_owned()),
        );
    }
    let twins: HashSet<String> = families::objects::TWINS.iter().map(|t| folder(t.0)).collect();
    let grid = format!("{res}materials_xenon");
    let mut todo = starts;
    let mut seen: HashSet<String> = HashSet::new();
    let mut reached: BTreeSet<String> = BTreeSet::new();
    while let Some(p) = todo.pop() {
        if seen.contains(&p) || !ctx.src.has(&format!("{p}.dbx")) {
            continue;
        }
        seen.insert(p.clone());
        for r in refs(ctx, &p)? {
            if r.starts_with("effects/") || r.starts_with("fx/") {
                if !bc2.contains(&r) && !have.contains(&r) && ctx.src.has(&format!("{r}.dbx")) {
                    reached.insert(r);
                }
            } else if (r.starts_with("objects/") || r.starts_with(&res))
                && !bc2.contains(&r)
                && !r.starts_with("objects/vehicles/")
                && !twins.contains(&folder(&r))
                && r != grid
            {
                todo.push(r);
            }
        }
    }
    let effects: Vec<String> = reached.into_iter().collect();
    run.log.push(format!(
        "effects: {} the level reaches that BFBC2 and bf1943_fx.py lack: {}",
        effects.len(),
        effects.join(", ")
    ));
    let mut dbx_names: BTreeSet<String> = BTreeSet::new();
    let mut unresolved: Vec<String> = Vec::new();
    let mut sounds: Vec<String> = Vec::new();
    if !effects.is_empty() {
        let pctx = PortContext {
            rules: &ctx.rules,
            catalogue: Some(ctx.cat.port_view(ctx.defaults())),
        };
        let mut lines = Vec::new();
        let (files, rep) = effectport::port_many(ctx.src, &six, &effects, &level, &pctx, Schema::Error, &mut |m| {
            lines.push(m.to_owned());
            Ok(())
        })
        .map_err(|e| pipe(format!("effects: {e}")))?;
        run.log.extend(lines);
        for (name, data) in &files.items {
            write(out, name, data)?;
            if let Some(s) = name.to_lowercase().strip_suffix(".dbx") {
                dbx_names.insert(s.to_owned());
            }
        }
        let roots = effectport::sounds_of(&rep);
        if !roots.is_empty() {
            let mut lines = Vec::new();
            sounds = families::fx::port_sounds(
                ctx,
                roots,
                out,
                families::fx::SOUND_DONORS,
                std::collections::BTreeMap::new(),
                &mut |m| lines.push(m.to_owned()),
            )?;
            run.log.extend(lines);
        }
        unresolved = rep
            .records
            .iter()
            .filter(|r| matches!(r.action.as_str(), "nulled" | "missing" | "schema" | "untemplated"))
            .map(effectport::Record::line)
            .collect();
    }
    dbx_names.extend(sounds.iter().map(|p| p.to_lowercase()));
    let parts: Vec<String> = dbx_names.into_iter().collect();
    let j = PyJson::Obj(vec![
        ("effects".into(), PyJson::strs(&effects)),
        ("partitions".into(), PyJson::strs(&parts)),
        ("unresolved".into(), PyJson::strs(&unresolved)),
    ])
    .dump(1);
    write(out, "fx.json", j.as_bytes())?;
    run.log.push(format!(
        "fx: {} effects, {} sound partitions; {} unresolved",
        effects.len(),
        sounds.len(),
        unresolved.len()
    ));
    for (rel, p) in walk(out) {
        let d = std::fs::read(&p).map_err(|e| pipe(format!("{}: {e}", p.display())))?;
        run.files.push((rel, d));
    }
    run.partitions = parts;
    Ok(run)
}

fn write(out: &Path, name: &str, data: &[u8]) -> Result<(), Bf1943Error> {
    let mut p = out.to_path_buf();
    p.extend(name.split('/'));
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| Bf1943Error::Pipeline(format!("{}: {e}", d.display())))?;
    }
    std::fs::write(&p, data).map_err(|e| Bf1943Error::Pipeline(format!("{}: {e}", p.display())))
}
