//! `ww2_level_build`'s objects step for Guadalcanal, Iwo Jima and Coral Sea: the objects a level places that BFBC2
//! lacks, that Wake's builds did not convert and that no BFBC2 twin stands in for, built by Wake's
//! [`families::objects`](crate::families::objects) with the partitions Wake's builds hold as `existing`.
//!
//! The level's effects (`<lv>_fx`, the fx step) and Wake's effects (`bf1943_fx`) are the port's ported effects: the
//! caller makes the [`Ctx`] with [`level_fx_ported`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use x360_frostbite::bfbc1::HavokExeData;
use x360_frostbite::effectport;

use crate::Bf1943Error;
use crate::families::{self, Ctx, Out};

/// `wake_level.PORTED`: Wake's builds whose partitions a new level reuses.
pub const WAKE_ROOTS: [&str; 4] = ["bf1943_objects", "bf1943_vehicles", "bf1943", "bf1943_fx"];

/// `wake_roots()` under the WW2 work folder `w`.
#[must_use]
pub fn wake_roots(w: &Path) -> Vec<PathBuf> {
    WAKE_ROOTS.iter().map(|d| w.join(d)).collect()
}

/// `fx_out(level)`: `<w>/<lv>_fx`.
#[must_use]
pub fn fx_out(w: &Path, lv: &str) -> PathBuf {
    w.join(format!("{lv}_fx"))
}

/// `level.objects_out`: `<w>/<lv>_objects`.
#[must_use]
pub fn objects_out(w: &Path, lv: &str) -> PathBuf {
    w.join(format!("{lv}_objects"))
}

/// `level_roots(level)`: Wake's builds, the merged material grid, Wake's level folder, then the level's own effects
/// and objects.
#[must_use]
pub fn level_roots(w: &Path, lv: &str) -> Vec<PathBuf> {
    let mut out = wake_roots(w);
    out.extend([
        w.join("material_grid"),
        w.join("wake"),
        fx_out(w, lv),
        objects_out(w, lv),
    ]);
    out
}

/// `os.walk(root)` top-down on Windows: each folder's files (in the folder's listing order) with their relative
/// paths (`/`-separated), then its sub-folders in turn.
#[must_use]
pub fn walk(root: &Path) -> Vec<(String, PathBuf)> {
    fn go(root: &Path, d: &Path, out: &mut Vec<(String, PathBuf)>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        let mut dirs = Vec::new();
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
            } else {
                let rel = p
                    .strip_prefix(root)
                    .map(|r| r.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                out.push((rel, p));
            }
        }
        for s in dirs {
            go(root, &s, out);
        }
    }
    let mut out = Vec::new();
    go(root, root, &mut out);
    out
}

/// `built_folders(roots)`: the lower object folders holding a partition in any of `roots`.
#[must_use]
pub fn built_folders(roots: &[PathBuf]) -> HashSet<String> {
    let mut out = HashSet::new();
    for root in roots {
        for (rel, _) in walk(root) {
            if rel.ends_with(".dbx") {
                let d = rel.rsplit_once('/').map_or(".", |(d, _)| d);
                out.insert(d.to_lowercase());
            }
        }
    }
    out
}

/// `new_objects(ctx, level)`: the blueprints the level places that BFBC2 lacks, that Wake's builds did not convert
/// and that no twin stands in for, sorted.
///
/// # Errors
/// A partition of the level that does not read.
pub fn new_objects(ctx: &Ctx<'_>, w: &Path, lv: &str) -> Result<Vec<String>, Bf1943Error> {
    let wanted = families::objects::level_objects(ctx, &format!("levels/{lv}"))?;
    let folder = |b: &str| b.rsplit_once('/').map_or(String::new(), |(d, _)| d.to_owned());
    let twins: HashSet<String> = families::objects::TWINS.iter().map(|t| folder(t.0)).collect();
    let have = built_folders(&wake_roots(w));
    let mut out: Vec<String> = wanted
        .into_iter()
        .filter(|b| {
            let f = folder(b);
            !twins.contains(&f) && !have.contains(&f)
        })
        .collect();
    out.sort();
    Ok(out)
}

/// `fx_ported(level)`: `bf1943_fx.ported()` (Wake's effects' manifest) and the level's own effects (its `fx.json`).
///
/// # Errors
/// A manifest that does not read.
pub fn level_fx_ported(w: &Path, lv: &str) -> Result<HashSet<String>, Bf1943Error> {
    let mut out = families::fx::ported(&w.join("bf1943_fx"))?;
    let p = fx_out(w, lv).join("fx.json");
    if p.is_file() {
        let v: Value = std::fs::read(&p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or_else(|| Bf1943Error::Pipeline(format!("{}: not json", p.display())))?;
        if let Some(a) = v.get("partitions").and_then(Value::as_array) {
            out.extend(a.iter().filter_map(|x| x.as_str().map(str::to_lowercase)));
        }
    }
    Ok(out)
}

/// The partitions the level's earlier roots hold (`level_roots(level)[:-1]`: Wake's builds, the grid, Wake's level,
/// the level's effects) with their guids; a partition whose guids do not read has none.
#[must_use]
pub fn existing(w: &Path, lv: &str) -> Vec<(String, HashSet<String>)> {
    let roots = level_roots(w, lv);
    let mut out: Vec<(String, HashSet<String>)> = Vec::new();
    let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for root in roots.iter().take(roots.len() - 1) {
        for (rel, p) in walk(root) {
            let Some(stem) = rel.strip_suffix(".dbx") else { continue };
            let name = stem.to_lowercase();
            let g = std::fs::read(&p)
                .ok()
                .and_then(|d| effectport::guids_of(&d).ok())
                .unwrap_or_default();
            let i = *at.entry(name.clone()).or_insert_with(|| {
                out.push((name, HashSet::new()));
                out.len() - 1
            });
            if let Some(e) = out.get_mut(i) {
                e.1.extend(g);
            }
        }
    }
    out
}

/// `step_objects(ctx, level)`: the level's new objects into an [`Out`] (written as `<w>/<lv>_objects` by the
/// caller) and the report (`objects.json`, with the blueprints). `ctx` is made with [`level_fx_ported`].
///
/// # Errors
/// A source missing, or the build's failure.
pub fn step_objects(
    ctx: &Ctx<'_>,
    havok: &HavokExeData,
    w: &Path,
    lv: &str,
) -> Result<(Out, Map<String, Value>), Bf1943Error> {
    let blueprints = new_objects(ctx, w, lv)?;
    let mut out = Out::default();
    out.say(format!(
        "{} new blueprints: {}",
        blueprints.len(),
        blueprints.join(", ")
    ));
    let have = existing(w, lv);
    let mut report = families::objects::build_existing(ctx, havok, &blueprints, &mut out, &have)?;
    report.insert(
        "blueprints".into(),
        Value::Array(blueprints.into_iter().map(Value::String).collect()),
    );
    Ok((out, report))
}
