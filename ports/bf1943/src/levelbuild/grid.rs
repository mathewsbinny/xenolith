//! A WW2 level's merged material grid: Project OPFOR's `material_grid.py` (Wake's, `work\ww2\material_grid`) and
//! `ww2_level_build.step_grid` (another level's, `work\ww2\material_grid_<lv>`), step for step.
//!
//! BF1943's grid ported onto BFBC2's types (its references to partitions neither game ships redirected first), the
//! impact effects and sounds it names that BFBC2 lacks ported (the effect porter's `port_many`, the sound porter),
//! then the merge ([`super::materialgrid::merge`]): Isla Inocentes' materials, BF1943's and the BFBC2 materials the
//! level's data names, each pair's relation DICE's, BF1943's or a stand-in's.
//!
//! The Python kept the ported effects in a pickled cache beside its output (`effects_cache.pickle`, ~35 minutes of
//! porting); this port runs the effect porter each time and writes no cache.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use x360_frostbite::dbxport::{self, Options, SiKey, SiVal};
use x360_frostbite::effectport::{self, PortContext, Schema, Stock as _};

use super::bindings::{Binding, REMAP, ROOT_DONOR, ROOT_FILE_DONORS, ROOT_FILES, TEAMS};
use super::materialgrid::{self, MergeSpec, NamesSpec};
use super::{Result, index, pjoin, to_xml, write};
use crate::families::{self, Ctx, PyJson, StockIx};

/// `BASE`: Isla Inocentes' grid (the templates, the first materials).
pub const BASE: &str = "levels/mp_005/materials_win32";
/// `REDIRECT`: references in BF1943's grid to partitions neither game ships -> BFBC2's nearest.
pub const REDIRECT: [(&str, &str); 2] = [
    (
        "sound/character/footsteps/gravel/footsteps_gravel",
        "sound/character/footsteps/desert_gravel/footsteps_desert_gravel",
    ),
    (
        "sound/character/footsteps/landing/landing_gravel",
        "sound/character/footsteps/landing/landing_desert_gravel",
    ),
];
/// `STAND_IN`: a material only BF1943 has -> the BFBC2 material whose relations it takes.
pub const STAND_IN: [(&str, &str); 23] = [
    ("Aircraft_Airframe", "Attack_Helo"),
    ("Aircraft_Airframe_corsair", "Attack_Helo"),
    ("Aircraft_Airframe_wreck", "Attack_Helo"),
    ("Bomber_Airframe", "Transport_Helo"),
    ("Bomb_explosion", "MortarStrike_explosion"),
    ("BombingRaid_Bomb_explosion", "MortarStrike_explosion"),
    ("Vehicle_explosion", "TankShell_explosion"),
    ("Expack", "C4_explosion"),
    ("Rifle_grenade", "40mm_Grenade"),
    ("DefaultGround", "Dirt"),
    ("Water_solidground", "Sand"),
    ("Metal_ship", "Strategic_Metal"),
    ("Metal_Radardish", "Metal_Light"),
    ("Light_Jeep_wreck", "Light_Jeep"),
    ("Invisible_material", "Default"),
    ("Medium_Tank", "Tank"),
    ("Light_Boat", "Civilian_Vehicle"),
    ("Rock", "Stone"),
    ("Grass", "Dirt"),
    ("Forest", "Tree_Static_Trunk"),
    ("WoodNoSoot", "Wood"),
    ("Rooftiles", "Brick"),
    ("Large_explosion", "TankShell_explosion"),
];

static FX_REF: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"ref="((?:effects|fx)/[^"]+)/[0-9a-fA-F-]{36}""#).ok());
static SOUND_REF: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"ref="(sound/[^"]+)/[0-9a-fA-F-]{36}""#).ok());
static PRIMARY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"primaryInstance="([^"]+)""#).ok());
static GRID_NAME: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^levels/[^/]+/materials_win32\.dbx$").ok());

fn refs(r: &LazyLock<Option<Regex>>, x: &str) -> BTreeSet<String> {
    r.as_ref().map_or_else(BTreeSet::new, |r| {
        r.captures_iter(x)
            .filter_map(|c| c.get(1))
            .map(|m| m.as_str().to_lowercase())
            .collect()
    })
}

fn py_opt(v: Option<&String>) -> String {
    v.map_or_else(|| "None".to_owned(), Clone::clone)
}

/// `Record.line()` of the actions the grid's report lists.
fn line(r: &dbxport::Record) -> String {
    let p = &r.path;
    let frm = r.source.as_ref().map(|s| format!(" from {s}")).unwrap_or_default();
    match r.action {
        "type" => format!("type {p} written as {}", py_opt(r.new.as_ref())),
        "untemplated" => format!("type {p}: no BFBC2 template - kept as BF1943 has it"),
        "UNMAPPED" => format!(
            "UNMAPPED {p}: BF1943 number {} has no known BFBC2 name - the template's value",
            py_opt(r.old.as_ref())
        ),
        "relocated" => format!(
            "relocated {p}: {} -> {} (the guid is in that BFBC2 partition)",
            py_opt(r.old.as_ref()),
            py_opt(r.new.as_ref())
        ),
        "guarded" => format!(
            "guarded {p}: {}{frm} refused ({}) - null",
            py_opt(r.new.as_ref()),
            py_opt(r.note.as_ref())
        ),
        a => format!("{a} {p}"),
    }
}

/// The names spec (`_names_spec()`) of a level's bindings.
#[must_use]
pub fn names_spec(b: &Binding) -> NamesSpec {
    NamesSpec {
        w: b.w.clone(),
        ours: b.ours.clone(),
        skip: b.skip.clone(),
        level: b.level.clone(),
        loaded: b.loaded(),
        masked: b.masked(),
        masked_by: b.game_path(super::bindings::MASKED_BY),
        remap: TEAMS
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
            .chain(REMAP.iter().map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned))))
            .collect(),
        root_files: ROOT_FILES.iter().map(|s| (*s).to_owned()).collect(),
        root_file_donors: ROOT_FILE_DONORS
            .iter()
            .map(|(k, (l, p))| ((*k).to_owned(), ((*l).to_owned(), b.game_path(p))))
            .collect(),
        root_donor: (ROOT_DONOR.0.to_owned(), b.game_path(ROOT_DONOR.1)),
    }
}

/// What a grid run makes: the files (relative to the output folder, `/`-separated) and the report.
#[derive(Debug, Default)]
pub struct GridRun {
    /// The files, in the order written.
    pub files: Vec<(String, Vec<u8>)>,
    /// The report (`material_grid.json`'s lines).
    pub report: Vec<String>,
}

/// `material_grid.main()` for a level: `ctx` over the game copy, `game` / `w` its folder and the WW2 build folder,
/// `out` the output folder (emptied; the sound porter writes there as it goes).
///
/// # Errors
/// A WW2 build root missing, a port or merge that fails, a file that cannot be written.
#[allow(clippy::too_many_lines, reason = "material_grid.main, step for step")]
pub fn material_grid(ctx: &Ctx<'_>, game: &str, w: &str, lv: &str, out: &str) -> Result<GridRun> {
    let b = Binding::of(game, w, lv).ok_or_else(|| format!("{lv}: not a WW2 level"))?;
    let grid = format!("{}/materials_xenon", b.level);
    let spec = names_spec(&b);
    materialgrid::build_roots(&spec)?;
    super::rmtree(out)?;
    std::fs::create_dir_all(out).map_err(|e| format!("{out}: {e}"))?;
    let e = |x: crate::Bf1943Error| x.to_string();
    let ix = StockIx(ctx.ix);
    let bc2: HashSet<String> = ix
        .names()
        .into_iter()
        .filter_map(|n| n.strip_suffix(".dbx").map(str::to_lowercase))
        .collect();
    let base_data = ctx.stock(&format!("{BASE}.dbx")).map_err(e)?;
    let t = effectport::build_templates(vec![(BASE.to_owned(), Some(base_data.clone()))], &ctx.rules)
        .map_err(|x| format!("templates: {x}"))?;
    let bf_grid = ctx.src.data(&format!("{grid}.dbx")).map_err(e)?;
    let grid_xml = to_xml(&bf_grid)?;
    let effects: Vec<String> = refs(&FX_REF, &grid_xml)
        .into_iter()
        .filter(|r| !bc2.contains(r))
        .collect();
    let mut report: Vec<String> = Vec::new();
    let pctx = PortContext {
        rules: &ctx.rules,
        catalogue: Some(ctx.cat.port_view(ctx.defaults())),
    };
    let (files, rep) = effectport::port_many(ctx.src, &ix, &effects, &b.level, &pctx, Schema::Error, &mut |_| Ok(()))
        .map_err(|x| format!("effects: {x}"))?;
    report.extend(rep.lines.iter().filter(|r| !r.starts_with("  ")).cloned());
    let sound_roots0 = refs(&SOUND_REF, &grid_xml);
    let donors: Vec<String> = refs(&SOUND_REF, &to_xml(&base_data)?).into_iter().take(30).collect();
    let mut fx_sounds: BTreeSet<String> = files
        .items
        .iter()
        .map(|(n, _)| n.to_lowercase())
        .filter(|n| n.starts_with("sound/") && n.ends_with(".dbx"))
        .map(|n| n[..n.len() - 4].to_owned())
        .collect();
    fx_sounds.extend(effectport::sounds_of(&rep));
    let ported_fx: Vec<(String, Vec<u8>)> = files
        .items
        .into_iter()
        .filter(|(n, _)| !n.to_lowercase().starts_with("sound/"))
        .collect();
    let sound_roots: Vec<String> = sound_roots0
        .into_iter()
        .filter(|r| !bc2.contains(r))
        .chain(fx_sounds)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let donor_refs: Vec<&str> = donors.iter().map(String::as_str).collect();
    let mut sound_lines = Vec::new();
    let sounds = families::fx::port_sounds(
        ctx,
        sound_roots.clone(),
        std::path::Path::new(out),
        &donor_refs,
        BTreeMap::new(),
        &mut |m| sound_lines.push(m.to_owned()),
    )
    .map_err(e)?;
    report.extend(sound_lines);
    report.push(format!(
        "sounds: {} BF1943 impact / footstep sounds BFBC2 lacks, {} partitions",
        sound_roots.len(),
        sounds.len()
    ));
    let ours: HashSet<String> = ported_fx
        .iter()
        .filter_map(|(n, _)| n.to_lowercase().strip_suffix(".dbx").map(str::to_owned))
        .chain(sounds.iter().map(|p| p.to_lowercase()))
        .collect();
    // redirect
    let mut primary = Vec::new();
    for (old, new) in REDIRECT {
        let x = to_xml(&ctx.stock(&format!("{new}.dbx")).map_err(e)?)?;
        let g = PRIMARY
            .as_ref()
            .and_then(|r| r.captures(&x))
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_lowercase())
            .ok_or_else(|| format!("{new}: no primaryInstance"))?;
        primary.push((old.to_owned(), format!("{new}/{g}"), new.to_owned()));
    }
    let (data, subs) = materialgrid::redirect(&bf_grid, &primary)?;
    report.extend(subs);
    let empty: std::collections::HashMap<SiKey, SiVal> = std::collections::HashMap::new();
    let resolve = |q: &str| -> std::result::Result<bool, dbxport::Fail> {
        let l = q.to_lowercase();
        Ok(bc2.contains(&l) || ours.contains(&l))
    };
    let o = Options {
        drop_untemplated: false,
        drop_types: HashSet::new(),
        prune: false,
        required: std::collections::HashMap::new(),
        catalogue: Some(ctx.cat.port_view(ctx.defaults())),
        ours: None,
        stand_ins: &empty,
        donors: Vec::new(),
        strict: false,
        schema_error: true,
        conventions: true,
        bones: None,
        name: grid.to_lowercase(),
        rules: &ctx.rules,
        resolve: Some(&resolve),
    };
    let ported = dbxport::port(&data, &t, &o).map_err(|x| format!("{grid}: {x}"))?;
    let mut unresolved: Vec<(String, usize)> = Vec::new();
    for r in ported
        .records
        .iter()
        .filter(|r| matches!(r.action, "nulled" | "substituted"))
    {
        if let Some(old) = r.old.as_ref().filter(|s| !s.is_empty()) {
            if let Some(c) = unresolved.iter_mut().find(|(k, _)| k == old) {
                c.1 += 1;
            } else {
                unresolved.push((old.clone(), 1));
            }
        }
    }
    unresolved.sort_by_key(|x| std::cmp::Reverse(x.1));
    report.push(format!(
        "grid references left unresolved (null, or what stands in): {} ({} partitions)",
        unresolved.iter().map(|x| x.1).sum::<usize>(),
        unresolved.len()
    ));
    report.extend(unresolved.iter().map(|(n, c)| format!("  {n} x{c}")));
    report.extend(
        ported
            .records
            .iter()
            .filter(|r| matches!(r.action, "UNMAPPED" | "type" | "untemplated" | "relocated" | "guarded"))
            .map(line),
    );
    let ix_names = index::stock_index(&b.game, &b.lv, &Binding::ww2_levels());
    let (names_in, names_line) = materialgrid::level_names(&spec, &ix_names)?;
    let _ = names_line;
    let mut others: Vec<String> = ix
        .names()
        .into_iter()
        .filter(|k| GRID_NAME.as_ref().is_some_and(|r| r.is_match(k)))
        .map(|k| k[..k.len() - 4].to_owned())
        .collect();
    others.sort();
    let other_data: Vec<(String, Vec<u8>)> = others
        .iter()
        .map(|g| ctx.stock(&format!("{g}.dbx")).map(|d| (g.clone(), d)).map_err(e))
        .collect::<Result<_>>()?;
    let stand_in: Vec<(String, String)> = STAND_IN
        .iter()
        .map(|(a, c)| ((*a).to_owned(), (*c).to_owned()))
        .collect();
    let merged = materialgrid::merge(&MergeSpec {
        base: (BASE, &base_data),
        others: other_data.iter().map(|(g, d)| (g.as_str(), d.as_slice())).collect(),
        bf: (&grid, &ported.data),
        names_in: &names_in,
        stand_in: &stand_in,
        clone: &grid,
    })?;
    report.extend(merged.report.iter().cloned());
    let mut out_files = vec![(format!("{grid}.dbx"), merged.data.clone())];
    write(&pjoin(out, &format!("{grid}.dbx")), &merged.data)?;
    for (n, d) in &ported_fx {
        write(&pjoin(out, n), d)?;
        out_files.push((n.clone(), d.clone()));
    }
    report.push(format!(
        "written: {} instances; {} effect files ({} effects)",
        merged.instances,
        ported_fx.len(),
        effects.len()
    ));
    let j = PyJson::strs(&report).dump(1);
    write(&pjoin(out, "material_grid.json"), j.as_bytes())?;
    out_files.push(("material_grid.json".into(), j.into_bytes()));
    Ok(GridRun {
        files: out_files,
        report,
    })
}
