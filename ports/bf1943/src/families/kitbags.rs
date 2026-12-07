//! Project OPFOR's `kitbags.py` (round BF43-P4K, task BF43-PORT-15): Battlefield 1943's kit bags - the bag a soldier
//! drops when he dies, for the WW2 kits' `DeathPickup` - into the `kits` root, byte for byte.
//!
//! The two rigid bags (`Characters/Beach/3P/Kitbags/US_Pickup_Mesh`, `Jap_Pickup_Mesh`) through the mesh porter,
//! renamed under `Characters/WW2/` as the soldiers are, with each LOD's soot mesh; their partitions through `dbxport`
//! on `bf1943_objects`' templates, every `Characters/Beach/` name and reference renamed; the textures BF1943's entries
//! of the bags sample, converted; the shader clone list (`shaders_kitbags.json`: each material's entry cloned from a
//! stock entry compiled for the bag's layouts, rigid, cut out where BF1943's material is, ranked by its samplers by
//! role then BF1943's template) and the summary `kits` wires the kits with (`kitbags.json`).

#![allow(
    clippy::type_complexity,
    clippy::too_many_lines,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::indexing_slicing,
    reason = "the Python reference's shapes and step-for-step functions, kept for review against it"
)]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;

use frostbite_core::dbx::{self, Body, Element, TEXT};
use regex::Regex;
use x360_frostbite::dbxport::{self, Options, Ours, SiKey, SiVal};
use x360_frostbite::effectport;
use x360_frostbite::meshdata::{self, Kind};
use x360_frostbite::terrain;
use x360_frostbite_shaders::meshport::{Porter, Source as _};
use x360_frostbite_shaders::shaderdb::{self, ShaderDb};

use super::anims::xml;
use super::objects::POOL;
use super::soldiers::{self, TexRef, by_sampler, latin, level_db_bytes, new_name, perr, role, texture_name};
use super::vehicles::record_line;
use super::{Ctx, Out, PyJson, StockIx, fail};
use crate::Bf1943Error;

/// The bags: (side, BF1943 mesh).
pub const BAGS: [(&str, &str); 2] = [
    ("US", "Characters/Beach/3P/Kitbags/US_Pickup_Mesh"),
    ("JP", "Characters/Beach/3P/Kitbags/Jap_Pickup_Mesh"),
];
const CLONE_LIST: &str = "shaders_kitbags.json";
const SUMMARY: &str = "kitbags.json";
/// The kits' death pickup class.
pub const PICKUP: &str = "GameSharedResources.DynamicWeaponPickupEntityData";
/// BF1943's `DeathPickup` values the kits take.
pub const FIELDS: [&str; 8] = [
    "UseWeaponMesh",
    "TimeToLive",
    "HasAutomaticAmmoPickup",
    "UnspawnOnPickup",
    "InteractionRadius",
    "IgnoreNullWeaponSlots",
    "ForceWeaponSlotSelection",
    "KeepAmmoState",
];
const TECHNIQUES: [&str; 2] = ["Standard", "StreamInstancingFloat"];
/// The WW2 levels (`wake_shaders.WW2_LEVELS`), never donors.
const WW2_LEVELS: [&str; 4] = ["wake_island_s", "guadal_canal", "iwo_jima_s", "coral_sea"];
/// BF1943's alpha-tested material words (`CUTOUT_WORDS`).
const CUTOUT_WORDS: [&str; 6] = ["alpha", "hair", "frond", "leaf", "leaves", "branch"];
const UNOCCLUDED: &str = "Textures/OcRGB/Unoccluded";

fn re(p: &str) -> Result<Regex, Bf1943Error> {
    Regex::new(p).map_err(perr)
}

fn leaf(n: &str) -> &str {
    n.rsplit('/').next().unwrap_or(n)
}

// ------------------------------------------------------------------------------------------------ the pickup

/// BF1943's death pickup of a kit blueprint (`the_pickup`).
#[derive(Clone, Debug, Default)]
pub struct Pickup {
    /// The pickup's mesh: (name lower, guid lower).
    pub mesh: Option<(String, String)>,
    /// Its shader set: (name lower, guid lower).
    pub set: Option<(String, String)>,
    /// `FIELDS`' values, in order.
    pub fields: Vec<(&'static str, Option<String>)>,
}

impl Pickup {
    /// A field's value.
    #[must_use]
    pub fn get(&self, f: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| *k == f)
            .and_then(|(_, v)| v.as_deref())
    }

    fn json(&self) -> PyJson {
        let pair = |p: &Option<(String, String)>| {
            p.as_ref()
                .map_or(PyJson::Null, |(a, b)| PyJson::List(vec![PyJson::s(a), PyJson::s(b)]))
        };
        let mut v = vec![
            ("mesh".to_owned(), pair(&self.mesh)),
            ("set".to_owned(), pair(&self.set)),
        ];
        v.extend(
            self.fields
                .iter()
                .map(|(k, x)| ((*k).to_owned(), PyJson::opt(x.as_ref()))),
        );
        PyJson::Obj(v)
    }
}

fn the_pickup(ctx: &Ctx<'_>, blueprint: &str) -> Result<Pickup, Bf1943Error> {
    let x = xml(&ctx.src.data(&format!("{blueprint}.dbx"))?, blueprint)?;
    let Some(r) = re(r#"ref="([^"]+)" name="DeathPickup""#)?
        .captures(&x)
        .map(|c| c[1].to_owned())
    else {
        return fail(format!("{blueprint}: no DeathPickup"));
    };
    let inst = re(&format!(
        r#"(?si)<instance guid="{}" type="{PICKUP}">(.*?)</instance>"#,
        regex::escape(&r)
    ))?;
    let Some(body) = inst.captures(&x).map(|c| c[1].to_owned()) else {
        return fail(format!("{blueprint}: its DeathPickup is not a {PICKUP}"));
    };
    let mut p = Pickup::default();
    for f in ["Mesh", "MeshShaderSet"] {
        let r = re(&format!(r#"ref="([^"]+)/([0-9a-fA-F-]{{36}})" name="{f}""#))?;
        let v = r.captures(&body).map(|c| (c[1].to_lowercase(), c[2].to_lowercase()));
        if f == "Mesh" {
            p.mesh = v;
        } else {
            p.set = v;
        }
    }
    for f in FIELDS {
        let r = re(&format!(r#"<field name="{f}">([^<]*)</field>"#))?;
        p.fields.push((f, r.captures(&body).map(|c| c[1].to_owned())));
    }
    Ok(p)
}

// ------------------------------------------------------------------------------------------------ the models

/// The partition with every `Characters/Beach/` name and reference renamed (`rename_partition`).
fn rename_partition(data: &[u8], what: &str) -> Result<Vec<u8>, Bf1943Error> {
    fn walk(e: &mut Element, f: &mut dbx::DbxFile) {
        let pre = "characters/beach/";
        for i in 0..e.attributes.len() {
            let Some(&(k, v)) = e.attributes.get(i) else { continue };
            if f.str(k) != "ref" {
                continue;
            }
            let s = f.str(v).to_owned();
            if s.to_lowercase().starts_with(pre) {
                let n = f.intern(&format!("characters/ww2/{}", &s[pre.len()..]));
                if let Some(a) = e.attributes.get_mut(i) {
                    a.1 = n;
                }
            }
        }
        if e.kind == TEXT
            && let Body::Text(t) = &mut e.body
        {
            let s = f.str(*t).to_owned();
            if s.to_lowercase().starts_with(pre) {
                *t = f.intern(&new_name(&s));
            }
        }
        if let Body::Container(c) = &mut e.body {
            for x in c {
                walk(x, f);
            }
        }
    }
    let mut f = dbx::parse(data).map_err(|e| perr(format!("{what}: {e:?}")))?;
    let mut roots = std::mem::take(&mut f.roots);
    for r in &mut roots {
        walk(r, &mut f);
    }
    f.roots = roots;
    dbx::write(&f).map_err(|e| perr(format!("{what}: {e:?}")))
}

/// One ported bag (`port_models`' record).
struct Model {
    mesh: String,
    /// `plan['parts']`: (part, how, donor (mesh, folder)).
    plan: Vec<(String, String, Option<(String, String)>)>,
    parts: Vec<String>,
    set_names: Vec<String>,
    materials: Vec<Vec<String>>,
}

/// The bags' models and partitions, renamed, into `out` (`port_models`).
fn port_models(ctx: &Ctx<'_>, out: &mut Out) -> Result<Vec<(&'static str, Model)>, Bf1943Error> {
    let mut port = Porter::new(ctx.src, ctx.ix);
    let six = StockIx(ctx.ix);
    let bc2 = effectport::bc2_partitions(&six);
    let ported: HashSet<String> = BAGS.iter().map(|(_, b)| b.to_lowercase()).collect();
    let mut ours = Ours::new();
    let mut ps: Vec<&String> = ported.iter().collect();
    ps.sort();
    for p in ps {
        let d = ctx.src.data(&format!("{p}.dbx"))?;
        ours.insert(
            p.clone(),
            effectport::guids_of(&d).map_err(|e| perr(format!("{p}: {e:?}")))?,
        );
    }
    let shader_dir = re(r"/shaders?(_[a-z0-9]+)?/")?;
    let resolve = |part: &str| -> Result<bool, dbxport::Fail> {
        let p = part.to_lowercase();
        Ok(ported.contains(&p)
            || ctx.ix.locate(&format!("{p}.dbx")).is_some()
            || (shader_dir.is_match(&p) && !ctx.src.has(&format!("{p}.dbx")) && !bc2.contains(&p)))
    };
    let read = |names: &[&str]| -> Vec<(String, Option<Vec<u8>>)> {
        names
            .iter()
            .map(|n| ((*n).to_owned(), ctx.game_read(&format!("{n}.dbx"))))
            .collect()
    };
    let t = effectport::build_templates(read(POOL), &ctx.rules).map_err(|e| perr(format!("templates: {e:?}")))?;
    let view = ctx.cat.port_view(ctx.defaults());
    let empty: HashMap<SiKey, SiVal> = HashMap::new();
    let required: HashMap<String, String> =
        [("Entity.ReferenceObjectData".to_owned(), "ReferencedObject".to_owned())].into();
    let mut res = Vec::new();
    for (side, bf) in BAGS {
        let rename = |n: &str| new_name(n);
        let r = port
            .port_renamed(bf, false, &[], Some(&rename))
            .map_err(|e| perr(format!("{bf}: {e}")))?;
        let new = r.meshset_name.clone();
        for (lod, b) in r.lods.iter().enumerate() {
            out.write(&format!("{new}_lod{lod}_data.res"), b.clone());
            let k_soot = format!("{bf}_lod{lod}_soot.res").to_lowercase();
            if ctx.src.has(&k_soot) {
                let sd = ctx.src.data(&k_soot)?;
                let s = terrain::soot_mesh(&sd).map_err(|e| perr(format!("{k_soot}: {e:?}")))?;
                out.write(&format!("{new}_lod{lod}_Soot.res"), s);
            }
        }
        out.write(&format!("{new}.res"), r.meshset.clone());
        let opts = Options {
            drop_untemplated: false,
            drop_types: HashSet::new(),
            prune: false,
            required: required.clone(),
            catalogue: Some(dbxport::CatView {
                cat: view.cat,
                els: view.els,
                defaults: view.defaults,
            }),
            ours: Some(&ours),
            stand_ins: &empty,
            donors: Vec::new(),
            strict: false,
            schema_error: true,
            conventions: true,
            bones: None,
            name: bf.to_lowercase(),
            rules: &ctx.rules,
            resolve: Some(&resolve),
        };
        let p = dbxport::port(&ctx.src.data(&format!("{}.dbx", bf.to_lowercase()))?, &t, &opts)
            .map_err(|e| perr(format!("{bf}: {e}")))?;
        let bad: Vec<String> = p
            .records
            .iter()
            .map(record_line)
            .filter(|x| x.starts_with("nulled") || x.starts_with("left out") || x.starts_with("type "))
            .collect();
        if !bad.is_empty() {
            return fail(format!("{bf}: the partition port lost {bad:?}"));
        }
        out.write(&format!("{new}.dbx"), rename_partition(&p.data, bf)?);
        let Some(kind) = Kind::of(&r.kind) else {
            return fail(format!("{bf}: mesh set kind {}", r.kind));
        };
        let s = meshdata::parse_set(&r.meshset, kind, false, None).map_err(|e| perr(format!("{bf}: {e:?}")))?;
        let lod0 = r.lods.first().ok_or_else(|| perr(format!("{bf}: no LOD")))?;
        let parts: Vec<String> = meshdata::parse_mesh(lod0, false)
            .map_err(|e| perr(format!("{bf}: {e:?}")))?
            .parts
            .iter()
            .map(|p| latin(&p.name))
            .collect();
        if s.lods.len() != 1 {
            return fail(format!("{bf}: {} LODs (BF1943's bags have one)", s.lods.len()));
        }
        let sets = &s.lods[0].sets;
        out.say(format!(
            "  {new}: {}, {} parts, {} shader sets",
            r.kind,
            parts.len(),
            sets.len()
        ));
        res.push((
            side,
            Model {
                mesh: new,
                plan: r.plan_parts.clone(),
                parts,
                set_names: sets.iter().map(|(n, _)| latin(n)).collect(),
                materials: sets
                    .iter()
                    .map(|(_, shs)| shs.iter().map(|x| latin(x)).collect())
                    .collect(),
            },
        ));
    }
    Ok(res)
}

/// BF1943's level databases (Dx9, `levels/`), in key order.
fn bf_dbs(ctx: &Ctx<'_>) -> Vec<String> {
    let mut keys: Vec<String> = ctx
        .src
        .keys()
        .into_iter()
        .filter(|k| {
            k.starts_with("levels/")
                && ctx
                    .src
                    .entry(k)
                    .is_some_and(|e| e.kind.as_deref() == Some("Dx9ShaderDatabase"))
        })
        .map(str::to_owned)
        .collect();
    keys.sort();
    keys
}

/// `S.entry_textures(db, names)`: {entry: its programs' textures, each once, sorted} of the entries named.
pub(super) fn entry_textures(db: &ShaderDb<'_>, keep: &dyn Fn(&str) -> bool) -> Vec<(String, Vec<TexRef>)> {
    let be = db.big_endian;
    let progs = shaderdb::merge::entry_programs(db);
    let mut out: Vec<(String, Vec<TexRef>)> = Vec::new();
    for e in &db.entries {
        let name = latin(&e.name);
        if !keep(&name) {
            continue;
        }
        let mut found: BTreeSet<TexRef> = BTreeSet::new();
        for &i in progs.get(e.guid).copied().unwrap_or_default() {
            let Some(p) = db.programs.get(usize::from(i)) else {
                continue;
            };
            let Some(r) = shaderdb::query::program_refs(p, be) else {
                continue;
            };
            for k in [r[2], r[3]] {
                let Some(b) = db.params.get(k as usize) else { continue };
                for t in shaderdb::query::block_textures(b, be) {
                    found.insert((t.sampler, t.cube, latin(t.name)));
                }
            }
        }
        let v: Vec<TexRef> = found.into_iter().collect();
        match out.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = v,
            None => out.push((name, v)),
        }
    }
    out
}

/// A template signature: (constant names sorted, sampler count).
type Sig = (Vec<String>, usize);

/// `S.entry_signatures(db, names)`.
fn signatures(db: &ShaderDb<'_>, keep: &dyn Fn(&str) -> bool) -> HashMap<String, Sig> {
    let be = db.big_endian;
    let progs = shaderdb::merge::entry_programs(db);
    let mut cache: HashMap<usize, (BTreeSet<String>, BTreeSet<u8>)> = HashMap::new();
    let mut out = HashMap::new();
    for e in &db.entries {
        let name = latin(&e.name);
        if !keep(&name) {
            continue;
        }
        let mut consts: BTreeSet<String> = BTreeSet::new();
        let mut samplers: BTreeSet<u8> = BTreeSet::new();
        for &i in progs.get(e.guid).copied().unwrap_or_default() {
            let Ok(r) = shaderdb::merge::program_refs(db, usize::from(i)) else {
                continue;
            };
            for k in [r[2], r[3]] {
                let got = cache.entry(k).or_insert_with(|| {
                    db.params.get(k).map_or_else(Default::default, |b| {
                        (
                            shaderdb::query::block_constants(b, be)
                                .iter()
                                .map(|c| latin(c.name))
                                .collect(),
                            shaderdb::query::block_textures(b, be)
                                .iter()
                                .map(|t| t.sampler)
                                .collect(),
                        )
                    })
                });
                consts.extend(got.0.iter().cloned());
                samplers.extend(got.1.iter().copied());
            }
        }
        out.insert(name, (consts.into_iter().collect(), samplers.len()));
    }
    out
}

/// `entry_layouts(db)`: {entry: the layout guids its programs are compiled for}.
fn entry_layouts(db: &ShaderDb<'_>) -> BTreeMap<String, HashSet<Vec<u8>>> {
    let progs = shaderdb::merge::entry_programs(db);
    db.entries
        .iter()
        .map(|e| {
            let set = progs
                .get(e.guid)
                .copied()
                .unwrap_or_default()
                .iter()
                .filter_map(|&i| {
                    db.keys
                        .get(usize::from(i))
                        .and_then(|k| k.get(32..48))
                        .map(<[u8]>::to_vec)
                })
                .collect();
            (latin(&e.name), set)
        })
        .collect()
}

/// `entry_kinds(db)`: {entry: the skinning kinds (key byte 0x33) of its main-pass programs}.
fn entry_kinds(db: &ShaderDb<'_>) -> BTreeMap<String, BTreeSet<u8>> {
    let progs = shaderdb::merge::entry_programs(db);
    db.entries
        .iter()
        .map(|e| {
            let set = progs
                .get(e.guid)
                .copied()
                .unwrap_or_default()
                .iter()
                .filter_map(|&i| db.keys.get(usize::from(i)))
                .filter(|k| k.get(0x30) == Some(&0))
                .filter_map(|k| k.get(0x33).copied())
                .collect();
            (latin(&e.name), set)
        })
        .collect()
}

pub(super) fn parse_db<'a>(d: &'a [u8], dx: u32, what: &str) -> Result<ShaderDb<'a>, Bf1943Error> {
    shaderdb::parse(d, if dx == 11 { 10 } else { dx }, shaderdb::is_big_endian(d))
        .map_err(|e| perr(format!("{what} Dx{dx}: {e:?}")))
}

/// `bf_entries` and `bf_signatures`: {BF1943 entry: {sampler: texture}} of the bags' entries and their signatures
/// (each from the first level database with it).
fn bf_entries(ctx: &Ctx<'_>) -> Result<(Vec<(String, Vec<(u8, String)>)>, HashMap<String, Sig>), Bf1943Error> {
    let pre: Vec<String> = BAGS.iter().map(|(_, b)| format!("{}/", b.to_lowercase())).collect();
    let keys = bf_dbs(ctx);
    let mut out: Vec<(String, Vec<(u8, String)>)> = Vec::new();
    for k in &keys {
        let d = ctx.src.data(k)?;
        let db = parse_db(&d, 9, k)?;
        for (n, refs) in entry_textures(&db, &|n| {
            let low = n.to_lowercase();
            pre.iter().any(|p| low.starts_with(p.as_str()))
        }) {
            if !out.iter().any(|(m, _)| *m == n) {
                out.push((n, by_sampler(&refs)));
            }
        }
    }
    let names: HashSet<String> = out.iter().map(|(n, _)| n.clone()).collect();
    let mut sig: HashMap<String, Sig> = HashMap::new();
    for k in &keys {
        let d = ctx.src.data(k)?;
        let db = parse_db(&d, 9, k)?;
        let have: HashSet<String> = db
            .entries
            .iter()
            .map(|e| latin(&e.name))
            .filter(|n| names.contains(n) && !sig.contains_key(n))
            .collect();
        if !have.is_empty() {
            sig.extend(signatures(&db, &|n| have.contains(n)));
        }
    }
    Ok((out, sig))
}

/// BF1943's textures, converted under `soldiers.texture_name` (`write_textures`): {BF1943 name: name written}.
fn write_textures(
    ctx: &Ctx<'_>,
    names: &BTreeSet<String>,
    out: &mut Out,
) -> Result<Vec<(String, String)>, Bf1943Error> {
    let mut done = Vec::new();
    for t in names {
        let k = format!("{}.res", t.to_lowercase());
        if !ctx.src.has(&k) {
            return fail(format!("{t}: not in BF1943's data"));
        }
        let n = texture_name(t);
        if n == *t && ctx.ix.read(&k).is_some() {
            return fail(format!(
                "{t}: a bag texture outside Characters/Beach/ that BFBC2 has under the same name"
            ));
        }
        let d = x360_frostbite::texture::convert(&ctx.src.data(&k)?).map_err(|e| perr(format!("{t}: {e:?}")))?;
        out.write(&format!("{n}.res"), d);
        done.push((t.clone(), n));
    }
    Ok(done)
}

/// `layout_sources`: {(mesh lower, part): the stock part key (lower `<mesh>_lodN/<part>`)}.
fn layout_sources(models: &[(&str, Model)]) -> Result<HashMap<(String, String), String>, Bf1943Error> {
    let lod_re = re(r"lod(\d)")?;
    let lay_re = re(r"^layout of (.+)/[^/]+$")?;
    let mut out = HashMap::new();
    for (_, m) in models {
        for (part, how, donor) in &m.plan {
            let key = if let Some((dm, dp)) = donor {
                let lod = lod_re.captures(dp).map_or_else(|| "0".to_owned(), |c| c[1].to_owned());
                format!("{dm}_lod{lod}/{dp}").to_lowercase()
            } else {
                let Some(c) = lay_re.captures(how) else {
                    return fail(format!("{} {part}: no BFBC2 layout in meshport's plan ({how})", m.mesh));
                };
                c[1].to_lowercase()
            };
            out.entry((m.mesh.to_lowercase(), part.clone())).or_insert(key);
        }
    }
    Ok(out)
}

/// `cutout(parts, material)`: whether a material is cut out by its name.
fn cutout(parts: &[&str], material: &str) -> bool {
    let low = material.to_lowercase();
    let mut names: Vec<String> = parts.iter().map(|p| p.to_lowercase()).collect();
    names.push(leaf(&low).to_owned());
    names.iter().any(|n| {
        CUTOUT_WORDS
            .iter()
            .any(|w| n.ends_with(&format!("_{w}")) || n.starts_with(w) || n.contains(&format!("_{w}")))
    })
}

// ------------------------------------------------------------------------------------------------ texture roles

fn hit(r: &LazyLock<Option<Regex>>, s: &str) -> bool {
    r.as_ref().is_some_and(|r| r.is_match(s))
}

static FOLIAGE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new("leaves|frond").ok());
static NORMAL_END: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new("_(nm|n|nrm|normal)$").ok());
static OCC: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"_oc(_\d+)?$|_occ$|lightmap").ok());
static KEEP: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^textures/(_general/nm_general|_atlas/|_mask/|masks/|metal/|vehicles/tiles/)|dirtmask|detailmetal_n$|scratches_\d+_m$|_tile$",
    )
    .ok()
});
static COLOR: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new("_(c|cm|d|dm|df|col|diffuse)($|_)").ok());
static NORMAL: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"_(n|nm|nrm|normal)$|_bb_n(_\d+)?$").ok());
static SPEC: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new("_(s|sp|spec|gm)$").ok());
static VEHICLE_SHEET: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(textures/vehicles/|textures/_atlas/decal)").ok());

/// `wake_shaders.tree_foliage`.
fn tree_foliage(low: &str) -> bool {
    let b = leaf(low);
    low.starts_with("textures/trees/") && hit(&FOLIAGE, b) && !b.contains("shadow") && !hit(&NORMAL_END, b)
}

/// `wake_shaders.donor_role`.
fn donor_role(name: &str) -> &'static str {
    let low = name.to_lowercase();
    let b = leaf(&low);
    if low.starts_with("textures/sky/") {
        return "keep";
    }
    if b.contains("skyoc") {
        return "skyoc";
    }
    if b.contains("ocrgb") {
        return "ocrgb";
    }
    if hit(&OCC, b) || low.contains("occlusion") {
        return "oc";
    }
    if low.contains("/_general/dt_") {
        return "dlayer";
    }
    if hit(&KEEP, &low) {
        return "keep";
    }
    if tree_foliage(&low) {
        return "color";
    }
    let k = shaderdb::query::texture_kind(&soldiers_latin(name));
    if k == "color" || k == "normal" {
        return k;
    }
    if hit(&COLOR, b) {
        return "color";
    }
    if hit(&NORMAL, b) {
        return "normal";
    }
    if hit(&SPEC, b) {
        return "spec";
    }
    "keep"
}

fn soldiers_latin(s: &str) -> Vec<u8> {
    s.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect()
}

/// `wake_shaders.object_specific`: a texture made for one model.
fn object_specific(name: &str) -> bool {
    let low = name.to_lowercase();
    let own = [
        "objects/",
        "terrains/",
        "characters/",
        "weapons/",
        "vehicles/",
        "textures/meshparticles/",
    ]
    .iter()
    .any(|p| low.starts_with(p));
    let sheet = hit(&VEHICLE_SHEET, &low)
        && !(low.starts_with("textures/vehicles/dirt/") || low.starts_with("textures/vehicles/tiles/"))
        || low.starts_with("textures/_atlas/decal");
    own || sheet
}

/// `textures_by_role(dtex, mine)`: {donor texture: ours}, in the donor's sampler order.
fn textures_by_role(dtex: &[(u8, String)], mine: &[(u8, String)]) -> Vec<(String, String)> {
    let mut sorted_mine: Vec<&(u8, String)> = mine.iter().collect();
    sorted_mine.sort_by_key(|(s, _)| *s);
    let mut have: Vec<(&str, &str)> = Vec::new();
    for (_, t) in sorted_mine {
        if let Some(r) = role(t)
            && !have.iter().any(|(k, _)| *k == r)
        {
            have.push((r, t));
        }
    }
    let get = |r: &str| have.iter().find(|(k, _)| *k == r).map(|(_, t)| (*t).to_owned());
    let colour = dtex.iter().any(|(_, t)| donor_role(t) == "color");
    let mut sd: Vec<&(u8, String)> = dtex.iter().collect();
    sd.sort_by_key(|(s, _)| *s);
    let flat_spec = soldiers::FLAT
        .iter()
        .find(|(k, _, _)| *k == "spec")
        .map_or("", |(_, n, _)| *n)
        .to_owned();
    let mut out: Vec<(String, String)> = Vec::new();
    for (_, t) in sd {
        let r = donor_role(t);
        let new = match r {
            "color" | "normal" => get(r),
            "spec" => Some(get("spec").unwrap_or_else(|| flat_spec.clone())),
            "oc" => Some(get("ao").unwrap_or_else(|| UNOCCLUDED.to_owned())),
            "ocrgb" | "skyoc" => Some(UNOCCLUDED.to_owned()),
            "dlayer" if !colour => get("color"),
            "keep" if !colour && object_specific(t) => get("color"),
            _ => None,
        };
        if let Some(n) = new
            && !n.is_empty()
            && n != *t
            && !out.iter().any(|(k, _)| k == t)
        {
            out.push((t.clone(), n));
        }
    }
    out
}

/// A candidate donor: (level, entry).
type Cand = (String, String);
/// What a candidate's rank reads: its signature and its {sampler: texture}.
type Info = (Sig, Vec<(u8, String)>);
/// `rank`'s key.
type RankKey = (i64, bool, bool, i64, bool, Cand);

/// `rank(info, sig, zonly, mine, c)`.
fn rank(info: &Info, sig: Option<&Sig>, zonly: bool, mine: &[(u8, String)], c: &Cand) -> RankKey {
    let ((consts, k), dtex) = info;
    let near = sig.map_or(0, |s| {
        let a: BTreeSet<&String> = s.0.iter().collect();
        let b: BTreeSet<&String> = consts.iter().collect();
        let both = a.intersection(&b).count();
        let either = a.symmetric_difference(&b).count();
        i64::try_from(both).unwrap_or(0) - i64::try_from(either).unwrap_or(0)
    });
    let mapped = textures_by_role(dtex, mine);
    let roles: HashSet<&str> = dtex.iter().map(|(_, t)| donor_role(t)).collect();
    let have: HashSet<Option<&str>> = mine.iter().map(|(_, t)| role(t)).collect();
    let colour_mine: HashSet<&String> = mine
        .iter()
        .map(|(_, t)| t)
        .filter(|t| role(t) == Some("color"))
        .collect();
    let mut score: i64 = if mapped.iter().any(|(_, v)| colour_mine.contains(v)) {
        4
    } else {
        -10
    };
    if have.contains(&Some("normal")) && roles.contains("normal") {
        score += 2;
    }
    if have.contains(&Some("spec")) && roles.contains("spec") {
        score += 1;
    }
    let unmapped: HashSet<&String> = dtex
        .iter()
        .map(|(_, t)| t)
        .filter(|t| !mapped.iter().any(|(k, _)| k == *t) && !t.to_lowercase().starts_with("textures/"))
        .collect();
    score -= 5 * i64::try_from(unmapped.len()).unwrap_or(0);
    let low = c.1.to_lowercase();
    if low.starts_with("characters/") || low.starts_with("objects/weapons/") || low.contains("mesh_particles/") {
        score -= 20;
    }
    let same = sig.is_some_and(|s| s.0 == *consts && s.1 == *k);
    let k_differs = sig.is_some_and(|s| *k != s.1);
    (-score, !same, k_differs, -near, !zonly, c.clone())
}

// ------------------------------------------------------------------------------------------------ the clone list

/// `ws.stock_levels()`: the game copy's levels (lower case, sorted), the WW2 levels and OPFOR's own left out.
fn stock_levels(game: &Path) -> Vec<String> {
    let mut out = BTreeSet::new();
    for top in [
        game.join("Dist").join("win32").join("levels"),
        game.join("Package").join("levels"),
    ] {
        let Ok(rd) = std::fs::read_dir(&top) else { continue };
        for e in rd.flatten() {
            if e.path().join("level-00.fbrb").is_file() {
                out.insert(e.file_name().to_string_lossy().to_lowercase());
            }
        }
    }
    out.into_iter()
        .filter(|lv| !WW2_LEVELS.contains(&lv.as_str()) && !lv.starts_with("ons_") && !lv.starts_with("opfor_"))
        .collect()
}

/// A level database's bytes, the last few kept (`db_of`).
struct Dbs<'g> {
    game: &'g Path,
    loaded: Vec<((String, u32), Vec<u8>)>,
}

impl Dbs<'_> {
    fn bytes(&mut self, lv: &str, dx: u32) -> Result<&[u8], Bf1943Error> {
        let key = (lv.to_owned(), dx);
        if let Some(i) = self.loaded.iter().position(|(k, _)| *k == key) {
            return Ok(&self.loaded[i].1);
        }
        if self.loaded.len() > 4 {
            self.loaded.clear();
        }
        let d = level_db_bytes(self.game, lv, dx)?;
        self.loaded.push((key, d));
        Ok(&self.loaded[self.loaded.len() - 1].1)
    }
}

/// `donor_fits` on one Dx10 / 11 database: the entry there, compiled for the layouts (rigid), cut out as wanted.
fn donor_fits(db: &ShaderDb<'_>, entry: &str, layouts: &HashSet<Vec<u8>>, want_cut: bool) -> bool {
    if !db.entries.iter().any(|e| latin(&e.name) == entry) {
        return false;
    }
    let lays = entry_layouts(db);
    if !lays.get(entry).is_some_and(|l| layouts.is_subset(l)) {
        return false;
    }
    if !entry_kinds(db).get(entry).is_some_and(|k| k.contains(&0)) {
        return false;
    }
    // donor_cuts: the main-pass pixel shaders discard (None without programs)
    let Some(g) = db
        .entries
        .iter()
        .rev()
        .find(|e| latin(&e.name) == entry)
        .map(|e| e.guid)
    else {
        return false;
    };
    let progs = shaderdb::merge::entry_programs(db);
    let main: Vec<usize> = progs
        .get(g)
        .copied()
        .unwrap_or_default()
        .iter()
        .map(|&i| usize::from(i))
        .filter(|&i| db.keys.get(i).and_then(|k| k.get(0x30)) == Some(&0))
        .collect();
    if main.is_empty() {
        return false;
    }
    let cuts = main.iter().any(|&i| {
        shaderdb::merge::program_refs(db, i)
            .ok()
            .and_then(|r| db.ps.get(r[1]))
            .is_some_and(|s| x360_frostbite_shaders::plan::discards_code(s.code))
    });
    cuts == want_cut
}

/// `renamed_back`: our `Characters/WW2/` name as BF1943's `Characters/Beach/` one (each path in an entry name).
fn renamed_back(name: &str) -> Result<String, Bf1943Error> {
    Ok(re(r"(?i)(^|/)Characters/WW2/")?
        .replace_all(name, "${1}Characters/Beach/")
        .into_owned())
}

/// A stock part: (layout guid, level, part name).
type PcPart = (Vec<u8>, String, String);

/// `clone_list(models, bf_tex, bf_sig, log)`: (entries, parts, choices).
fn clone_list(
    game: &Path,
    models: &[(&str, Model)],
    bf_tex: &[(String, Vec<(u8, String)>)],
    bf_sig: &HashMap<String, Sig>,
    out: &mut Out,
) -> Result<(PyJson, PyJson, PyJson), Bf1943Error> {
    let sources = layout_sources(models)?;
    let want: HashSet<&String> = sources.values().collect();
    let levels = stock_levels(game);
    // pass 1 (Dx9): the stock parts' layouts and every entry's layouts and main-pass kinds
    let mut pc_parts: HashMap<String, Vec<(String, PcPart)>> = HashMap::new();
    let mut lays: BTreeMap<Cand, HashSet<Vec<u8>>> = BTreeMap::new();
    let mut kinds: HashMap<Cand, BTreeSet<u8>> = HashMap::new();
    for lv in &levels {
        let Ok(d) = level_db_bytes(game, lv, 9) else { continue };
        let Ok(db) = parse_db(&d, 9, lv) else { continue };
        for p in &db.parts {
            let pn = latin(&p.name);
            let low = pn.to_lowercase();
            if let Some((head, _)) = low.rsplit_once('/')
                && want.contains(&head.to_owned())
            {
                let tech = pn.rsplit_once('/').map_or("", |(_, t)| t).to_owned();
                let slot = pc_parts.entry(head.to_owned()).or_default();
                if !slot.iter().any(|(t, _)| *t == tech) {
                    slot.push((tech, (p.guid.to_vec(), lv.clone(), pn.clone())));
                }
            }
        }
        for (n, ls) in entry_layouts(&db) {
            lays.entry((lv.clone(), n)).or_insert(ls);
        }
        for (n, ks) in entry_kinds(&db) {
            kinds.entry((lv.clone(), n)).or_insert(ks);
        }
    }
    let mut lost: Vec<&&String> = want.iter().filter(|k| !pc_parts.contains_key(k.as_str())).collect();
    lost.sort();
    if !lost.is_empty() {
        return fail(format!(
            "stock parts of the bags' layouts in no stock level database: {lost:?}"
        ));
    }
    let part_of = |key: &str, tech: &str| -> Option<&PcPart> {
        pc_parts
            .get(key)
            .and_then(|v| v.iter().find(|(t, _)| t == tech))
            .map(|(_, p)| p)
    };
    // the entries: per (mesh, material) the parts drawing it
    let mut users: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    for (_, m) in models {
        for mats in &m.materials {
            if mats.len() != m.parts.len() {
                return fail(format!(
                    "{}: a shader set of {} materials for {} parts",
                    m.mesh,
                    mats.len(),
                    m.parts.len()
                ));
            }
            for (part, mat) in m.parts.iter().zip(mats) {
                users
                    .entry((m.mesh.clone(), mat.clone()))
                    .or_default()
                    .insert(part.clone());
            }
        }
    }
    let mut dbs = Dbs {
        game,
        loaded: Vec::new(),
    };
    let guid_in = |dbs: &mut Dbs<'_>, dx: u32, key: &str, tech: &str| -> Result<Vec<u8>, Bf1943Error> {
        let Some((g, lv, pn)) = part_of(key, tech).cloned() else {
            return fail(format!("KeyError: {key} {tech}"));
        };
        if dx == 9 {
            return Ok(g);
        }
        let d = dbs.bytes(&lv, dx)?;
        let db = parse_db(d, dx, &lv)?;
        match db.parts.iter().rev().find(|p| latin(&p.name) == pn) {
            Some(p) => Ok(p.guid.to_vec()),
            None => fail(format!("Dx{dx}: {pn} is not in {lv}")),
        }
    };
    let o = |kv: Vec<(&str, PyJson)>| PyJson::Obj(kv.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    let pairs = |v: &[(String, String)]| PyJson::Obj(v.iter().map(|(a, b)| (a.clone(), PyJson::s(b))).collect());
    let mut entries = Vec::new();
    let mut choices = Vec::new();
    for ((mesh_name, mat), parts) in &users {
        let entry = format!("{mesh_name}/{mat}");
        let back = renamed_back(&entry)?.to_lowercase();
        let Some((bf_name, bf_refs)) = bf_tex.iter().find(|(n, _)| n.to_lowercase() == back) else {
            return fail(format!("{entry}: BF1943 has no entry {}", renamed_back(&entry)?));
        };
        let mine: Vec<(u8, String)> = bf_refs.iter().map(|(s, t)| (*s, texture_name(t))).collect();
        let ml = mesh_name.to_lowercase();
        let src_of = |p: &String| -> Result<String, Bf1943Error> {
            sources
                .get(&(ml.clone(), p.clone()))
                .cloned()
                .ok_or_else(|| perr(format!("KeyError: {mesh_name} {p}")))
        };
        let mut main: Vec<String> = Vec::new();
        let mut zonly: Vec<String> = Vec::new();
        for p in parts {
            if p.to_lowercase().contains("_zonly") {
                zonly.push(src_of(p)?);
            } else {
                main.push(src_of(p)?);
            }
        }
        main.sort();
        zonly.sort();
        let std_guid = |k: &String| -> Result<Vec<u8>, Bf1943Error> {
            part_of(k, "Standard")
                .map(|p| p.0.clone())
                .ok_or_else(|| perr(format!("KeyError: {k} Standard")))
        };
        let need9: HashSet<Vec<u8>> = main.iter().map(std_guid).collect::<Result<_, _>>()?;
        let need_z: HashSet<Vec<u8>> = zonly.iter().map(std_guid).collect::<Result<_, _>>()?;
        let cands: Vec<Cand> = lays
            .iter()
            .filter(|(c, ls)| need9.is_subset(ls) && kinds.get(*c).is_some_and(|k| k.contains(&0)))
            .map(|(c, _)| c.clone())
            .collect();
        if cands.is_empty() {
            return fail(format!(
                "{entry}: no stock entry compiled for its parts' layouts (rigid)"
            ));
        }
        let sig = bf_sig.get(bf_name);
        let part_refs: Vec<&str> = parts.iter().map(String::as_str).collect();
        let want_cut = cutout(&part_refs, mat);
        let mut by_level: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (lv, n) in &cands {
            by_level.entry(lv.clone()).or_default().insert(n.clone());
        }
        let mut info: HashMap<Cand, Info> = HashMap::new();
        for (lv, names) in &by_level {
            let d = dbs.bytes(lv, 9)?;
            let db = parse_db(d, 9, lv)?;
            let sg = signatures(&db, &|n| names.contains(n));
            let tex = entry_textures(&db, &|n| names.contains(n));
            for n in names {
                let s = sg.get(n).cloned().unwrap_or_default();
                let t = tex
                    .iter()
                    .find(|(k, _)| k == n)
                    .map_or_else(Vec::new, |(_, v)| by_sampler(v));
                info.insert((lv.clone(), n.clone()), (s, t));
            }
        }
        let mut keyed: Vec<((bool, RankKey), Cand)> = Vec::with_capacity(cands.len());
        for c in &cands {
            let Some(inf) = info.get(c) else {
                return fail(format!("{entry}: no record of {c:?}"));
            };
            let z = lays.get(c).is_some_and(|l| need_z.is_subset(l));
            keyed.push(((cutout(&[], &c.1) != want_cut, rank(inf, sig, z, &mine, c)), c.clone()));
        }
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        let mut chosen = None;
        'cand: for (_, c) in &keyed {
            for dx in [10u32, 11] {
                let mut layouts = HashSet::new();
                for k in &main {
                    layouts.insert(guid_in(&mut dbs, dx, k, "Standard")?);
                }
                let d = dbs.bytes(&c.0, dx)?;
                let db = parse_db(d, dx, &c.0)?;
                if !donor_fits(&db, &c.1, &layouts, want_cut) {
                    continue 'cand;
                }
            }
            chosen = Some(c.clone());
            break;
        }
        let Some(chosen) = chosen else {
            return fail(format!(
                "{entry}: no stock donor with programs for its layouts on Dx9, 10 and 11{}",
                if want_cut {
                    " that cuts out"
                } else {
                    " that does not cut out"
                }
            ));
        };
        let Some(inf) = info.get(&chosen) else {
            return fail(format!("{entry}: no record of the donor"));
        };
        let tex = textures_by_role(&inf.1, &mine);
        entries.push(o(vec![
            ("donor_level", PyJson::s(&chosen.0)),
            ("donor", PyJson::s(&chosen.1)),
            ("new", PyJson::s(&entry)),
            ("textures", pairs(&tex)),
        ]));
        let same = sig.is_some_and(|s| *s == inf.0);
        let zl = lays.get(&chosen).is_some_and(|l| need_z.is_subset(l));
        choices.push((
            entry.clone(),
            o(vec![
                ("bf1943", PyJson::s(bf_name)),
                ("donor", PyJson::s(format!("{}:{}", chosen.0, chosen.1))),
                ("cutout", PyJson::Bool(want_cut)),
                ("same_template", PyJson::Bool(same)),
                ("textures", pairs(&tex)),
                ("zonly_layout", PyJson::Bool(zl)),
            ]),
        ));
        out.say(format!(
            "  {} ({}) <- {} ({}); {} textures by role{}",
            leaf(&entry),
            leaf(mesh_name),
            leaf(&chosen.1),
            chosen.0,
            tex.len(),
            if want_cut { "; cut out" } else { "" }
        ));
    }
    let mut parts_out = Vec::new();
    for (_, m) in models {
        for part in &m.parts {
            let key = sources
                .get(&(m.mesh.to_lowercase(), part.clone()))
                .cloned()
                .ok_or_else(|| perr(format!("KeyError: {} {part}", m.mesh)))?;
            for tech in TECHNIQUES {
                let Some((_, lv, pn)) = part_of(&key, tech).cloned() else {
                    continue;
                };
                for dx in [10u32, 11] {
                    guid_in(&mut dbs, dx, &key, tech)?;
                }
                parts_out.push(o(vec![
                    ("part", PyJson::s(format!("{}_lod0/{part}/{tech}", m.mesh))),
                    ("donor", PyJson::s(pn)),
                    ("donor_level", PyJson::s(lv)),
                ]));
            }
        }
    }
    Ok((PyJson::List(entries), PyJson::List(parts_out), PyJson::Obj(choices)))
}

// ------------------------------------------------------------------------------------------------ the build

/// The bags' summary the kits wire their death pickups with (`kitbags.build`'s return).
#[derive(Clone, Debug, Default)]
pub struct Summary {
    /// Per side: (side, mesh name, mesh ref, {BF1943 shader set guid: our set ref}).
    pub bags: Vec<(String, String, String, Vec<(String, String)>)>,
    /// Per BF1943 kit blueprint: its pickup.
    pub pickups: Vec<(String, Pickup)>,
}

impl Summary {
    /// `pickup_for(summary, side, blueprint)`: (mesh ref, shader set ref, BF1943's pickup).
    ///
    /// # Errors
    /// The kit drops another bag, or a shader set not ported.
    pub fn pickup_for(&self, side: &str, blueprint: &str) -> Result<(String, String, Pickup), Bf1943Error> {
        let Some((_, bf)) = self.pickups.iter().find(|(k, _)| k == blueprint) else {
            return fail(format!("KeyError: {blueprint}"));
        };
        let Some((_, mesh, mref, sets)) = self.bags.iter().find(|(s, ..)| s == side) else {
            return fail(format!("KeyError: {side}"));
        };
        if bf
            .mesh
            .as_ref()
            .is_none_or(|(m, _)| new_name(m).to_lowercase() != mesh.to_lowercase())
        {
            return fail(format!(
                "{blueprint}: BF1943 drops {:?}, not {side}'s bag {mesh}",
                bf.mesh
            ));
        }
        let Some(set) = bf
            .set
            .as_ref()
            .and_then(|(_, g)| sets.iter().find(|(k, _)| k == g))
            .map(|(_, r)| r.clone())
        else {
            return fail(format!(
                "{blueprint}: its shader set {:?} is not among the ported bag's",
                bf.set
            ));
        };
        Ok((mref.clone(), set, bf.clone()))
    }
}

/// The bags into `out` (`kitbags.build`). `game`: the stock game copy (its levels' shader databases).
///
/// # Errors
/// See the steps (the Python's `SystemExit`s).
pub fn build(ctx: &Ctx<'_>, game: &Path, out: &mut Out) -> Result<Summary, Bf1943Error> {
    let models = port_models(ctx, out)?;
    let (bf_tex, bf_sig) = bf_entries(ctx)?;
    let mut want: BTreeSet<String> = BTreeSet::new();
    for (_, m) in &models {
        for mats in &m.materials {
            for mat in mats {
                want.insert(renamed_back(&format!("{}/{mat}", m.mesh))?.to_lowercase());
            }
        }
    }
    let have: HashSet<String> = bf_tex.iter().map(|(n, _)| n.to_lowercase()).collect();
    let missing: Vec<&String> = want.iter().filter(|w| !have.contains(*w)).collect();
    if !missing.is_empty() {
        return fail(format!("BF1943's databases lack the bags' entries {missing:?}"));
    }
    let names: BTreeSet<String> = bf_tex
        .iter()
        .flat_map(|(_, v)| v.iter().map(|(_, t)| t.clone()))
        .collect();
    let renamed = write_textures(ctx, &names, out)?;
    let (entries, parts, choices) = clone_list(game, &models, &bf_tex, &bf_sig, out)?;
    let o = |kv: Vec<(&str, PyJson)>| PyJson::Obj(kv.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    out.write(
        CLONE_LIST,
        o(vec![("entries", entries), ("parts", parts)]).dump(1).into_bytes(),
    );
    let mut sum = Summary::default();
    let mut bags_json = Vec::new();
    for (side, m) in &models {
        let d = out
            .get(&format!("{}.dbx", m.mesh))
            .cloned()
            .ok_or_else(|| perr(format!("{}: not written", m.mesh)))?;
        let f = dbx::parse(&d).map_err(|e| perr(format!("{}: {e:?}", m.mesh)))?;
        let Some(prim) = f.partition().and_then(|p| f.attr(p, "primaryInstance")) else {
            return fail(format!("{}: no primaryInstance", m.mesh));
        };
        let ml = m.mesh.to_lowercase();
        let mut sets: Vec<(String, String)> = Vec::new();
        for i in f.instances() {
            if f.attr(i, "type") == Some("Render.MeshShaderSetAsset") {
                let g = f.attr(i, "guid").unwrap_or("").to_lowercase();
                let v = format!("{ml}/{g}");
                match sets.iter_mut().find(|(k, _)| *k == g) {
                    Some(slot) => slot.1 = v,
                    None => sets.push((g, v)),
                }
            }
        }
        let named: BTreeSet<String> = m
            .set_names
            .iter()
            .map(|n| n.rsplit_once('/').map_or("", |(_, g)| g).to_lowercase())
            .collect();
        let got: BTreeSet<String> = sets.iter().map(|(k, _)| k.clone()).collect();
        if got != named {
            return fail(format!(
                "{}: the mesh set names shader sets {named:?}, the partition has {got:?}",
                m.mesh
            ));
        }
        let mref = format!("{ml}/{}", prim.to_lowercase());
        bags_json.push((
            (*side).to_owned(),
            o(vec![
                ("mesh", PyJson::s(&m.mesh)),
                ("ref", PyJson::s(&mref)),
                (
                    "sets",
                    PyJson::Obj(sets.iter().map(|(k, v)| (k.clone(), PyJson::s(v))).collect()),
                ),
            ]),
        ));
        sum.bags.push(((*side).to_owned(), m.mesh.clone(), mref, sets));
    }
    for s in soldiers::soldiers() {
        if let Some(kit) = s.kit
            && !sum.pickups.iter().any(|(k, _)| k == kit)
        {
            sum.pickups.push((kit.to_owned(), the_pickup(ctx, kit)?));
        }
    }
    let summary = o(vec![
        ("bags", PyJson::Obj(bags_json)),
        (
            "pickups",
            PyJson::Obj(sum.pickups.iter().map(|(k, p)| (k.clone(), p.json())).collect()),
        ),
        ("shaders", choices),
        (
            "textures",
            PyJson::Obj(renamed.iter().map(|(a, b)| (a.clone(), PyJson::s(b))).collect()),
        ),
    ]);
    out.write(SUMMARY, summary.dump(1).into_bytes());
    Ok(sum)
}
