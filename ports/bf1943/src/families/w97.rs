//! What `winchester1897.py` lends the other WW2 weapon builds (`type100.py`, `shingunto.py`, `rg_projectiles.py`):
//! a stock mesh's LOD opened in its own part layouts, the mesh written under a new name (its LODs, its partition by
//! `attachments.blueprint` and its mesh set naming the new shader set), a stock partition copied under a new name
//! (`_copy_weapon`'s pattern: uuid5 guids, the old name replaced, more commands after), and `shader_list` (the donor
//! entries and part layouts from the first stock level whose Dx9 database has the stock mesh's entries).

use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use x360_frostbite::meshdata::{self, Kind};
use x360_frostbite::skinmesh::{self, SkinnedLod};

use super::anims::{Read, dbxedit_run_with, xml};
use super::attachments::blueprint;
use super::soldiers::perr;
use super::type38::{DbNames, level_db, stock_levels};
use super::{Ctx, Out, PyJson, fail, ww2_guid};
use crate::Bf1943Error;

static PARTITION: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"<partition guid="([^"]+)""#).ok());
static INSTANCE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"<instance guid="([^"]+)""#).ok());
static PRIMARY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"primaryInstance="([^"]+)""#).ok());

/// A LOD as written: its bytes and bounds.
pub type Lod = (Vec<u8>, [f64; 6]);

/// `lod(ix, name, k)` / `layouts(ix, name, lod)`: the stock LOD's bytes and the LOD opened in its parts' own layouts.
///
/// # Errors
/// The LOD missing, or a part without a layout.
pub fn open_lod(ctx: &Ctx<'_>, name: &str, k: usize) -> Result<(Vec<u8>, SkinnedLod), Bf1943Error> {
    let b = ctx.stock(&format!("{name}_lod{k}_data.res"))?;
    let layout = |p: &str| {
        ctx.ix
            .layout(&format!("{name}_lod{k}/{p}/standard"))
            .map(<[u8]>::to_vec)
    };
    let s = SkinnedLod::open(&b, &layout, &format!("{name} LOD {k}")).map_err(perr)?;
    Ok((b, s))
}

fn latin1(s: &str) -> Vec<u8> {
    s.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect()
}

/// `write_mesh(ix, new, stock, lods, work)`: the LODs, the mesh partition (`blueprint`) and the stock mesh set with
/// each LOD's size and bounds and the new shader set (`sized`: false keeps the stock sizes and bounds, as
/// `shingunto.py`'s copy does).
///
/// # Errors
/// The stock mesh set missing or another LOD count, or the blueprint refused.
pub fn write_mesh(
    read: &Read<'_>,
    new: &str,
    stock: &str,
    kind: Kind,
    lods: &[Lod],
    sized: bool,
    out: &mut Out,
) -> Result<(), Bf1943Error> {
    for (k, (data, _)) in lods.iter().enumerate() {
        out.write(&format!("{new}_lod{k}_data.res"), data.clone());
    }
    let (bp, set_mesh, set_guid) = blueprint(read, new, stock)?;
    out.write(&format!("{new}.dbx"), bp);
    let mut ms = meshdata::parse_set(&read(&format!("{stock}.res"))?, kind, false, None)
        .map_err(|e| perr(format!("{stock}: {e:?}")))?;
    if sized && ms.lods.len() != lods.len() {
        return fail(format!("{stock}: {} LODs, {} built", ms.lods.len(), lods.len()));
    }
    let set_name = latin1(&format!("{set_mesh}/{set_guid}"));
    for (k, l) in ms.lods.iter_mut().enumerate() {
        if let (true, Some((data, bounds))) = (sized, lods.get(k)) {
            l.size = skinmesh::lod_size(data).map_err(perr)?;
            l.bounds = bounds.map(|v| v as f32);
        }
        for s in &mut l.sets {
            s.0.clone_from(&set_name);
        }
    }
    out.write(
        &format!("{new}.res"),
        meshdata::write_set(&ms, kind).map_err(|e| perr(format!("{new}: {e:?}")))?,
    );
    Ok(())
}

/// The first `<partition guid=...>` of a partition's XML.
///
/// # Errors
/// None there.
pub fn partition_guid(x: &str, what: &str) -> Result<String, Bf1943Error> {
    PARTITION
        .as_ref()
        .and_then(|r| r.captures(x))
        .map(|c| c[1].to_owned())
        .map_or_else(|| fail(format!("{what}: no partition guid")), Ok)
}

/// `(the stock partition's primary reference, the same under new with its uuid5 guid)`, lower case
/// (`_primary_ref`).
///
/// # Errors
/// The partition missing or without a primary instance.
pub fn primary_ref(read: &Read<'_>, name: &str, new: &str) -> Result<(String, String), Bf1943Error> {
    let x = xml(&read(&format!("{name}.dbx"))?, name)?;
    let g = PRIMARY
        .as_ref()
        .and_then(|r| r.captures(&x))
        .map(|c| c[1].to_owned())
        .map_or_else(|| fail(format!("{name}: no primary instance")), Ok)?;
    Ok((
        format!("{}/{}", name.to_lowercase(), g.to_lowercase()),
        format!("{}/{}", new.to_lowercase(), ww2_guid(new, &g).to_lowercase()),
    ))
}

/// A stock partition (`data`, its XML `x`) copied under `new` with DbxEdit: `partguid=` (uuid5 of the new name),
/// `replace=<asset>|<new>`, every instance guid that is quoted in either case replaced by its uuid5, then `more`.
///
/// # Errors
/// DbxEdit refusing a command or finding nothing.
pub fn copy_partition(data: &[u8], x: &str, asset: &str, new: &str, more: &[String]) -> Result<Vec<u8>, Bf1943Error> {
    let mut cmds = vec![
        format!("partguid={}", ww2_guid(new, &partition_guid(x, asset)?)),
        format!("replace={asset}|{new}"),
    ];
    if let Some(r) = INSTANCE.as_ref() {
        for c in r.captures_iter(x) {
            let g = &c[1];
            let ng = ww2_guid(new, g);
            for (a, b) in [(g.to_owned(), ng.clone()), (g.to_lowercase(), ng.to_lowercase())] {
                if x.contains(&format!("\"{a}\"")) {
                    cmds.push(format!("replace={a}|{b}"));
                }
            }
        }
    }
    cmds.extend(more.iter().cloned());
    dbxedit_run_with(data, &cmds, &[], new)
}

/// The stock levels' Dx9 database names, each level read once (`shaderdb.load('level:' + lv, 9)`).
pub struct Levels {
    levels: Vec<(String, String)>,
    dbs: HashMap<String, Option<DbNames>>,
}

impl Levels {
    /// BFBC2's own levels in the game copy (`wake_shaders.stock_levels()`).
    #[must_use]
    pub fn new(game: &Path) -> Self {
        Self {
            levels: stock_levels(game),
            dbs: HashMap::new(),
        }
    }

    /// `shader_list(ix, new, stock, renames)`: the donor entries (the stock mesh's, from the first level whose Dx9
    /// database has them) under their new names with the texture renames of the first `renames` ending their surface
    /// (lower case), and the mesh parts' layouts to register (every variant the donor has).
    ///
    /// # Errors
    /// No level database with the stock mesh's entries.
    pub fn shader_list(
        &mut self,
        new: &str,
        stock: &str,
        renames: &[(&str, &[(String, String)])],
    ) -> Result<(Vec<PyJson>, Vec<PyJson>), Bf1943Error> {
        let want = format!("{stock}/");
        let mut hit = None;
        for (lv, bundle) in &self.levels {
            let d = self.dbs.entry(lv.clone()).or_insert_with(|| level_db(lv, bundle));
            if d.as_ref().is_some_and(|(e, _)| e.iter().any(|n| n.starts_with(&want))) {
                hit = Some(lv.clone());
                break;
            }
        }
        let Some(lv) = hit else {
            return fail(format!("{stock}: no level database has its shader entries"));
        };
        let Some((entries, parts)) = self.dbs.get(&lv).and_then(Option::as_ref) else {
            return fail(format!("{stock}: the donor database"));
        };
        let o = |kv: Vec<(&str, PyJson)>| PyJson::Obj(kv.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
        let mut es = Vec::new();
        for n in entries.iter().filter(|n| n.starts_with(&want)) {
            let surface = &n[stock.len() + 1..];
            let low = surface.to_lowercase();
            let tex: &[(String, String)] = renames
                .iter()
                .find(|(end, _)| low.ends_with(end))
                .map_or(&[], |(_, t)| t);
            es.push(o(vec![
                ("donor_level", PyJson::s(&lv)),
                ("donor", PyJson::s(n)),
                ("new", PyJson::s(format!("{new}/{surface}"))),
                (
                    "textures",
                    PyJson::Obj(tex.iter().map(|(a, b)| (a.clone(), PyJson::s(b))).collect()),
                ),
            ]));
        }
        let pre = format!("{}_lod", stock.to_lowercase());
        let ps = parts
            .iter()
            .filter(|n| n.to_lowercase().starts_with(&pre))
            .map(|n| {
                o(vec![
                    ("part", PyJson::s(format!("{new}{}", &n[stock.len()..]))),
                    ("donor", PyJson::s(n)),
                ])
            })
            .collect();
        Ok((es, ps))
    }
}

/// `json.dump({'entries', 'parts', 'textures'}, indent=1)` of a shader list.
#[must_use]
pub fn shader_json(entries: Vec<PyJson>, parts: Vec<PyJson>, textures: &[String]) -> Vec<u8> {
    PyJson::Obj(vec![
        ("entries".to_owned(), PyJson::List(entries)),
        ("parts".to_owned(), PyJson::List(parts)),
        ("textures".to_owned(), PyJson::strs(textures)),
    ])
    .dump(1)
    .into_bytes()
}
