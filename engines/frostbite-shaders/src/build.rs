//! Building a PC shader database for ported Xbox 360 content: a port of the steps that built battlefield-opfor's
//! deployed BFBC1 / BF1943 databases (Antigravity's `bfbc1_100pct_shaders.main` / `bf1943_100pct_shaders`, round
//! SC1 audit), over this crate's merger, plan and [`translate`]:
//!
//! 1. the base (BFBC2's `mp_012gr` database of the renderer) and every entry a stock BFBC2 level has for the
//!    source's meshes (the merge, donors one at a time);
//! 2. the source's mesh parts registered with PC layouts made from their console layouts as xenolith's mesh
//!    converter writes the vertices (`build_pc_layout_body`: DEC3N / half4 -> four halves, stream 0 repacked; a
//!    stock layout of the same elements and stride reused);
//! 3. an entry cloned from the nearest stock material for every source material the base lacks (textures by role),
//!    and the terrain's patch / strip / undergrowth-mask templates;
//! 4. the source's shaders translated over those entries ([`translate::translate_db`], Dx9 patches
//!    [`translate::translate_dx9_patches`]);
//! 5. for a scene (a Gunrack weapon): only the scene's entries kept ([`subset`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::plan::mesh_of;
use crate::shaderdb::merge::{ArenaStore, Kind, Merger, Store};
use crate::shaderdb::query::{block_textures, md5, swap_guid, texture_kind};
use crate::shaderdb::{self, Named, ShaderDb};
use crate::translate::{self, Job, PATCHES, Report, STRIP_LAYOUT, Textures, patch_layouts, terrain_fragments};

type Res<T> = Result<T, String>;

/// Mesh name keywords of skinned and of alpha-tested materials (the clone's donor must agree).
const SKINNED_KWS: [&str; 5] = ["characters/", "head_mesh", "soldier", "smiley", "mercenary"];
const CUTOUT_KWS: [&str; 15] = [
    "frond",
    "leaf",
    "leaves",
    "grass",
    "bush",
    "fern",
    "wire",
    "fence",
    "net",
    "chainlink",
    "foliage",
    "hedge",
    "branch",
    "ivy",
    "razor",
];
const UGMASK: &str = "/UgMaskShaders/";

/// A stock database of the same renderer that entries may come from.
pub struct Donor {
    /// Its level's name (the merge's label).
    pub label: String,
    /// The database's bytes.
    pub bytes: Vec<u8>,
}

/// What [`build`] does for one renderer.
pub struct Inputs<'x> {
    /// 9, 10 or 11.
    pub dx: u32,
    /// The base database (`mp_012gr`'s of this renderer).
    pub base: &'x [u8],
    /// The stock databases entries may be merged from, in order (loaded one at a time by the caller's closure).
    pub donors: &'x mut dyn FnMut(&mut dyn FnMut(&Donor)),
    /// The Xbox 360 database of the level or scene.
    pub xenon: &'x [u8],
    /// Where the materials' textures are.
    pub textures: &'x dyn Textures,
    /// Only these entries translated and kept (a scene); `None` for a whole level.
    pub scene: Option<BTreeSet<Vec<u8>>>,
    /// Material leaves kept on their donor (`KEEP_DONOR`, lower case).
    pub keep_donor: Vec<String>,
    /// Translate the soldiers with DICE's soldier layouts wired by meaning.
    pub soldier: bool,
    /// BF1943 builds (`ww2_weapon_shaders = translated`): every WW2 hand-held weapon entry, their rifle-grenade
    /// projectiles and scope / glass parts translated too (the user's KB K26 ruling, 2026-11-28: complete, but not
    /// the default). Off (`donor`, the default): they keep their DICE donors exactly as installed - those can aim
    /// down sights in first person, the BF1943 weapons cannot.
    pub weapons: bool,
    /// BFBC1 emitters: keep DICE's `EmitterShaderFragmentVTex` programs (BFBC2's particle vertex shadows) instead of
    /// translating BFBC1's own emitter program onto them (the default, the user's 2026-11-28 ruling).
    pub emitter_vtex_dice: bool,
    /// DICE's own meshes the level draws (stock-named twins, lower, no `.res`: CA0's stock list): DICE's shaders
    /// are their ground truth, so no BF1943 material of the same name is put on them (SC1b-2).
    pub twins: HashSet<Vec<u8>>,
    /// Soldier entries OPFOR's WW2 pipeline translated on Dx10 / 11 by offering BF1943's programs as the other
    /// skinning kind (`ww2_char_shaders.offer_kinds`, after reading the meshes: every part drawing the material is
    /// single-bone): the same offer is made for them on Dx9 (SC1b-2).
    pub single_bone: HashSet<Vec<u8>>,
}

/// What [`build`] did.
#[derive(Debug, Default, Clone)]
pub struct Summary {
    /// The written database's program count.
    pub programs: usize,
    /// The written database's entries.
    pub entries: usize,
    /// Objects / characters / levels.
    pub objects: Report,
    /// Terrain strips.
    pub strips: Report,
    /// Terrain patches.
    pub patches: Report,
    /// The meshless engine entries ([`ENGINE_ENTRIES`]: decals, emitters, weather, soot, water, debug, the terrain
    /// `UgMask` / surface / terrain-shader entries), planned on their template entry's own layouts.
    pub systems: Report,
    /// Entries cloned for source materials the base lacked.
    pub cloned: usize,
    /// The source's engine entries the base lacked, cloned from DICE's entry drawn the same way: (entry, template).
    pub system_clones: Vec<(String, String)>,
    /// The source's engine entries the base lacks that no DICE entry draws the same way (left out of the database).
    pub system_unmatched: Vec<String>,
    /// Mesh parts registered or re-pointed to the source's layouts.
    pub parts: usize,
    /// Layouts made for source vertex formats no stock layout has.
    pub layouts_made: usize,
    /// BF1943's soldiers (and with the weapons translated, the weapon meshes it names otherwise), translated under
    /// BF1943's names for them (`match_entries`).
    pub matched: Report,
    /// The WW2 hand-held weapons BF1943 names exactly (`ww2_weapon_shaders = translated`).
    pub weapons: Report,
}

/// An engine system shader's entry (lower case): drawn by an engine system on its own vertex layouts, not by a
/// mesh (`Shaders/...` decals, soot, water, debug; `Systems/...` emitters, weather, overgrowth, terrain surface; a
/// terrain's undergrowth masks, undergrowth cache and water).
#[must_use]
pub fn is_system_entry(low: &[u8]) -> bool {
    let has = |p: &[u8]| low.windows(p.len()).any(|x| x == p);
    low.starts_with(b"shaders/")
        || low.starts_with(b"systems/")
        || (low.starts_with(b"terrains/")
            && (has(b"/ugmaskshaders/") || low.ends_with(b"_ugcache") || low.ends_with(b"_water")))
}

fn latin(b: &[u8]) -> String {
    b.iter().map(|&c| char::from(c)).collect()
}

fn to_latin(s: &str) -> Vec<u8> {
    s.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect()
}

fn kind_of(db: &ShaderDb<'_>, dx: u32) -> Kind {
    Kind {
        dx,
        big: db.big_endian,
        key_size: db.key_size(),
        version: db.version,
    }
}

fn parse_kind(dx: u32) -> u32 {
    if dx == 9 { 9 } else { 10 }
}

/// The stock layouts' element signature (`pc_layout_sig`).
fn layout_sig(body: &[u8]) -> (Vec<[u8; 4]>, u8) {
    let n = usize::from(body.get(64).copied().unwrap_or(0));
    let els = (0..n)
        .filter_map(|i| body.get(4 * i..4 * i + 4).and_then(|s| s.first_chunk::<4>()).copied())
        .collect();
    (els, body.get(69).copied().unwrap_or(0))
}

/// `mesh.SIZE`: bytes of a layout element format.
const fn el_size(f: u8) -> usize {
    match f {
        0x02 | 0x08 => 8,
        0x03 => 12,
        0x04 => 16,
        0x05 => 2,
        0x06 | 0x0C | 0x0D | 0x2B => 4,
        0x07 => 6,
        _ => 4,
    }
}

/// Which PC layout of a console part [`pc_layout`] makes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Variant {
    /// The part's own layout.
    Own,
    /// Stream 0 alone: an instanced part's `Standard` twin.
    Stream0,
    /// An instanced part's `StreamInstancingFloat` twin (the instance stream as float4s, DICE's).
    Float,
    /// A non-instanced part's `StreamInstancingFloat` twin: stream 0 and DICE's float4 instance rows on stream 1.
    StandardFloat,
}

/// A console layout body as the PC layout the mesh converter writes its vertices in: the mesh converter's own
/// (`x360_frostbite::bfbc1::build_pc_layout_body`, round UG-LAYOUT: DEC3N / UBYTE4N become four halves, stream 0
/// repacked with DICE's stride, the Xbox-only stream-2 element left out), as `variant` asks. A layout the mesh
/// converter makes none for (a stream-0 format with no PC size: its meshes are not converted either) keeps the old
/// unpadded form ([`pc_layout_unconverted`]).
fn pc_layout(body: &[u8], variant: Variant) -> Vec<u8> {
    use x360_frostbite::bfbc1;
    let Some(own) = bfbc1::build_pc_layout_body(body) else {
        return pc_layout_unconverted(body, variant == Variant::Stream0);
    };
    match variant {
        Variant::Own => own,
        Variant::Stream0 => bfbc1::pc_stream0_body(&own).unwrap_or(own),
        Variant::Float => bfbc1::pc_float_instancing_body(&own).unwrap_or(own),
        Variant::StandardFloat => bfbc1::pc_standard_float_body(&own).unwrap_or(own),
    }
}

/// The PC layout of a console layout the mesh converter does not convert (`xenon_layout_to_pc`): DEC3N / half4 (0x2B,
/// 0x0D) become four halves (0x08), stream 0 repacked in order (unknown formats 4 bytes); `stream0_only` keeps stream
/// 0 alone.
fn pc_layout_unconverted(body: &[u8], stream0_only: bool) -> Vec<u8> {
    let n = usize::from(body.get(64).copied().unwrap_or(0));
    let mut out = vec![0u8; 73];
    let mut s0 = 0usize;
    let mut k = 0usize;
    for i in 0..n {
        let Some(&[f, usage, xoff, stream]) = body.get(4 * i..4 * i + 4).and_then(|s| s.first_chunk::<4>()) else {
            break;
        };
        if stream0_only && stream != 0 {
            continue;
        }
        let pf = if matches!(f, 0x2B | 0x0D) { 0x08 } else { f };
        let off = if stream == 0 {
            let o = s0;
            s0 += el_size(pf);
            o
        } else {
            usize::from(xoff)
        };
        out[4 * k..4 * k + 4].copy_from_slice(&[pf, usage, (off & 0xff) as u8, stream]);
        k += 1;
    }
    if stream0_only {
        out[64] = k as u8;
        out[65..69].copy_from_slice(&[0, 255, 255, 255]);
        out[69..73].copy_from_slice(&[(s0 & 0xff) as u8, 0, 0, 0]);
    } else {
        if let Some(t) = body.get(64..73) {
            out[64..73].copy_from_slice(t);
        }
        out[69] = (s0 & 0xff) as u8;
    }
    out
}

/// The `StreamInstancingFloat` twins a console database's parts need on PC: `(<stem>/StreamInstancingFloat, the
/// console layout body)` for each `<stem>/Standard` part with a console layout and no instanced part of the same stem
/// (`StreamInstancingHalf` / `StreamInstancingFloat`, any case: those get their twins from the half rows).
fn standard_float_twins<'a>(parts: &[Named<'_>], layouts: &HashMap<&[u8], &'a [u8]>) -> Vec<(Vec<u8>, &'a [u8])> {
    let instanced: HashSet<Vec<u8>> = parts
        .iter()
        .filter_map(|p| {
            let low = p.name.to_ascii_lowercase();
            low.strip_suffix(b"/streaminstancinghalf".as_slice())
                .or_else(|| low.strip_suffix(b"/streaminstancingfloat".as_slice()))
                .map(<[u8]>::to_vec)
        })
        .collect();
    let mut out = Vec::new();
    for p in parts {
        let Some(stem) = p.name.strip_suffix(b"/Standard".as_slice()) else {
            continue;
        };
        let Some(&xb) = layouts.get(p.guid) else { continue };
        if instanced.contains(&stem.to_ascii_lowercase()) {
            continue;
        }
        let mut fp = stem.to_vec();
        fp.extend_from_slice(b"/StreamInstancingFloat");
        out.push((fp, xb));
    }
    out
}

/// `part_base_mesh`: a part name's mesh (lower, `_lodN` dropped).
fn part_base_mesh(pn: &str) -> String {
    let parts: Vec<&str> = pn.split('/').collect();
    let m = if parts.len() >= 3 {
        parts[..parts.len() - 2].join("/")
    } else {
        parts.first().copied().unwrap_or_default().to_owned()
    };
    let low = m.to_ascii_lowercase();
    if let Some(p) = low.rfind("_lod")
        && low[p + 4..].chars().all(|c| c.is_ascii_digit())
        && p + 4 < low.len()
    {
        return low[..p].to_owned();
    }
    low
}

/// `S.part_layouts(w)` with `StreamInstancingHalf` parts also as `Standard` / `StreamInstancingFloat`: `{part
/// (lower): console layout body}`.
fn bf_layouts(w: &ShaderDb<'_>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let by: HashMap<&[u8], &[u8]> = w
        .layouts
        .iter()
        .map(|r| (r.get(..16).unwrap_or_default(), r.get(16..).unwrap_or_default()))
        .collect();
    let mut out: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    let mut have = HashSet::new();
    for p in &w.parts {
        if let Some(b) = by.get(p.guid) {
            let k = p.name.to_ascii_lowercase();
            if have.insert(k.clone()) {
                out.push((k, b.to_vec()));
            }
        }
    }
    let extra: Vec<(Vec<u8>, Vec<u8>)> = out
        .iter()
        .filter_map(|(k, b)| {
            k.strip_suffix(b"/streaminstancinghalf".as_slice())
                .map(|s| (s.to_vec(), b.clone()))
        })
        .collect();
    for (stem, b) in extra {
        for suf in [b"/standard".as_slice(), b"/streaminstancingfloat".as_slice()] {
            let mut k = stem.clone();
            k.extend_from_slice(suf);
            if have.insert(k.clone()) {
                out.push((k, b.clone()));
            }
        }
    }
    out
}

/// `S.entry_textures(db)`: each entry's textures (sampler, cube, name), from its programs' second blocks.
fn entry_textures(db: &ShaderDb<'_>) -> HashMap<Vec<u8>, Vec<(u8, u8, Vec<u8>)>> {
    let be = db.big_endian;
    let groups: HashMap<&[u8], &[u16]> = db.groups.iter().map(|(g, v)| (*g, v.as_slice())).collect();
    let mut out = HashMap::new();
    for e in &db.entries {
        let mut seen = HashSet::new();
        let mut list = Vec::new();
        for &i in groups.get(e.guid).copied().unwrap_or_default() {
            let Some(p) = db.programs.get(usize::from(i)) else {
                continue;
            };
            let Some(r) = shaderdb::query::program_refs(p, be) else {
                continue;
            };
            let Some(b) = db.params.get(r[3] as usize) else {
                continue;
            };
            for t in block_textures(b, be) {
                let k = (t.sampler, t.cube, t.name.to_vec());
                if seen.insert(k.clone()) {
                    list.push(k);
                }
            }
        }
        out.insert(e.name.to_vec(), list);
    }
    out
}

fn kinds_of(texs: &[(u8, u8, Vec<u8>)]) -> BTreeMap<&'static str, Vec<Vec<u8>>> {
    let mut m: BTreeMap<&'static str, Vec<Vec<u8>>> = BTreeMap::new();
    for (_, cube, n) in texs {
        if *cube == 0 && !n.is_empty() {
            m.entry(texture_kind(n)).or_default().push(n.clone());
        }
    }
    m
}

fn reparse<'a>(store: &'a ArenaStore, bytes: &[u8], dx: u32) -> Res<ShaderDb<'a>> {
    let k = (&store).keep(bytes);
    shaderdb::parse(k, parse_kind(dx), false).map_err(|e| format!("reparse: {e}"))
}

/// The source's meshes (lower), entries and the PC layout every source part is drawn with.
struct Source<'w> {
    w: ShaderDb<'w>,
    meshes: Vec<String>,
    tex: HashMap<Vec<u8>, Vec<(u8, u8, Vec<u8>)>>,
    bf: Vec<(Vec<u8>, Vec<u8>)>,
}

fn source(xenon: &[u8]) -> Res<Source<'_>> {
    let w = shaderdb::parse(xenon, 9, true).map_err(|e| format!("Xbox database: {e}"))?;
    let mut meshes: BTreeSet<String> = BTreeSet::new();
    for e in &w.entries {
        let m = mesh_of(&e.name);
        if !m.is_empty() {
            meshes.insert(latin(&m));
        }
    }
    let tex = entry_textures(&w);
    let bf = bf_layouts(&w);
    Ok(Source {
        w,
        meshes: meshes.into_iter().collect(),
        tex,
        bf,
    })
}

/// Builds the PC database of one renderer; see the module.
///
/// # Errors
/// A database that does not read, a merge that refuses, or a rebuilt database failing its checks.
#[allow(clippy::too_many_lines)]
pub fn build(inp: &mut Inputs<'_>) -> Res<(Vec<u8>, Summary)> {
    let dx = inp.dx;
    let src = source(inp.xenon)?;
    let w = &src.w;
    let store = ArenaStore::new();
    let st: &dyn Store<'_> = &&store;
    let mut sum = Summary::default();

    // 1. base + stock entries for the source's meshes
    let base = shaderdb::parse((&store).keep(inp.base), parse_kind(dx), false).map_err(|e| format!("base: {e}"))?;
    let kind = kind_of(&base, dx);
    let mut donor_frags: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    let merged = {
        let mut m = Merger::new(base, kind.clone(), src.meshes.clone(), true).map_err(|e| e.to_string())?;
        (inp.donors)(&mut |d: &Donor| {
            if m.current().programs.len() > 52_000 {
                return;
            }
            let Ok(ddb) = shaderdb::parse(&d.bytes, parse_kind(dx), false) else {
                return;
            };
            for f in &ddb.fragments {
                donor_frags.push((f.name.to_vec(), f.guid.to_vec()));
            }
            let dk = kind_of(&ddb, dx);
            let _ = m.add_donor_kept(st, &ddb, &dk, &d.label);
        });
        m.finish().map_err(|e| e.to_string())?
    };
    let mut db = reparse(&store, &merged, dx)?;

    // 2. the source's parts on PC layouts
    let used: HashSet<&[u8]> = db.keys.iter().filter_map(|k| k.get(32..48)).collect();
    let mut order: Vec<&[u8]> = db.layouts.clone();
    order.sort_by_key(|r| !used.contains(r.get(..16).unwrap_or_default()));
    let mut by_sig: HashMap<(Vec<[u8; 4]>, u8), Vec<u8>> = HashMap::new();
    for r in order {
        by_sig
            .entry(layout_sig(r.get(16..).unwrap_or_default()))
            .or_insert_with(|| r.get(..16).unwrap_or_default().to_vec());
    }
    let mut have_lg: HashSet<Vec<u8>> = db
        .layouts
        .iter()
        .map(|r| r.get(..16).unwrap_or_default().to_vec())
        .collect();
    let wl: HashMap<&[u8], &[u8]> = w
        .layouts
        .iter()
        .map(|r| (r.get(..16).unwrap_or_default(), r.get(16..).unwrap_or_default()))
        .collect();
    let mut new_layouts: Vec<Vec<u8>> = Vec::new();
    let mut synth = |xbody: &[u8], variant: Variant| -> Vec<u8> {
        let body = pc_layout(xbody, variant);
        let sig = layout_sig(&body);
        if let Some(g) = by_sig.get(&sig) {
            return g.clone();
        }
        let mut v = b"bfbc1_pc_layout:".to_vec();
        v.extend_from_slice(&body);
        let g = md5(&v).to_vec();
        if have_lg.insert(g.clone()) {
            let mut rec = g.clone();
            rec.extend_from_slice(&body);
            new_layouts.push(rec);
        }
        by_sig.insert(sig, g.clone());
        g
    };
    let mut part_lg: BTreeMap<Vec<u8>, (Vec<u8>, Vec<u8>)> = BTreeMap::new();
    let mut std_present: HashSet<Vec<u8>> = w
        .parts
        .iter()
        .filter(|p| p.name.ends_with(b"/Standard"))
        .map(|p| p.name.to_ascii_lowercase())
        .collect();
    for p in &w.parts {
        let Some(xb) = wl.get(p.guid) else { continue };
        let lg = synth(xb, Variant::Own);
        part_lg.insert(p.name.to_ascii_lowercase(), (p.name.to_vec(), lg));
        if let Some(stem) = p.name.strip_suffix(b"/StreamInstancingHalf".as_slice()) {
            let mut sp = stem.to_vec();
            sp.extend_from_slice(b"/Standard");
            if std_present.insert(sp.to_ascii_lowercase()) {
                let slg = synth(xb, Variant::Stream0);
                part_lg.insert(sp.to_ascii_lowercase(), (sp, slg));
            }
            let mut fp = stem.to_vec();
            fp.extend_from_slice(b"/StreamInstancingFloat");
            if let std::collections::btree_map::Entry::Vacant(v) = part_lg.entry(fp.to_ascii_lowercase()) {
                v.insert((fp, synth(xb, Variant::Float)));
            }
        }
    }
    // BC1-RENDER-1: every part the console draws only non-instanced also gets DICE's `StreamInstancingFloat` twin
    // (DICE's PC level databases register each `Standard` part on both techniques; the PC renderer draws static
    // objects instanced and finds no layout for a part without one: the 3.64 M null-layout draws of BC1-FIX-03)
    for (name, xb) in standard_float_twins(&w.parts, &wl) {
        if let std::collections::btree_map::Entry::Vacant(v) = part_lg.entry(name.to_ascii_lowercase()) {
            v.insert((name, synth(xb, Variant::StandardFloat)));
        }
    }
    sum.layouts_made = new_layouts.len();
    for rec in &new_layouts {
        db.layouts.push((&store).keep(rec));
    }
    let mut seen = HashSet::new();
    let mut parts: Vec<Named<'_>> = Vec::new();
    for p in &db.parts {
        let low = p.name.to_ascii_lowercase();
        if let Some((_, lg)) = part_lg.get(&low) {
            if lg.as_slice() != p.guid {
                sum.parts += 1;
            }
            parts.push(Named {
                name: p.name.clone(),
                guid: (&store).keep(lg),
            });
        } else {
            parts.push(p.clone());
        }
        seen.insert(low);
    }
    for (low, (name, lg)) in &part_lg {
        if seen.insert(low.clone()) {
            parts.push(Named {
                name: std::borrow::Cow::Owned(name.clone()),
                guid: (&store).keep(lg),
            });
            sum.parts += 1;
        }
    }
    db.parts = parts;

    // fragments: the stock donors' and the source's (its names, PC byte order)
    let mut have_f: HashSet<Vec<u8>> = db.fragments.iter().map(|f| f.name.to_vec()).collect();
    for (n, g) in donor_frags.iter().map(|(n, g)| (n.clone(), g.clone())).chain(
        w.fragments
            .iter()
            .filter(|f| !f.name.windows(5).any(|x| x == b"Xenon"))
            .map(|f| (f.name.to_vec(), swap_guid(f.guid))),
    ) {
        if have_f.insert(n.clone()) {
            db.fragments.push(Named {
                name: std::borrow::Cow::Owned(n),
                guid: (&store).keep(&g),
            });
        }
    }

    // 3. clones for the source materials the base lacks
    let cloned = clone_missing(&store, &db, &kind, &src, dx, inp.scene.as_ref())?;
    sum.cloned = cloned.1;
    let mut db = reparse(&store, &cloned.0, dx)?;
    let (w_patches, w_strips) = terrain_templates(&store, &mut db, &kind, w, dx)?;
    // the source's engine entries the base lacks (a terrain's water and undergrowth cache), cloned from DICE's own
    // entry drawn the same way, so the systems pass below translates their programs (RX-BC1-2)
    {
        let all_w: BTreeSet<Vec<u8>> = w.entries.iter().map(|e| e.name.to_vec()).collect();
        let engine = engine_entries(&all_w, &w_strips, &w_patches);
        let (done, none) = system_templates(&store, &mut db, &kind, w, &engine, dx)?;
        sum.system_clones = done.iter().map(|(n, t)| (latin(n), latin(t))).collect();
        sum.system_unmatched = none.iter().map(|n| latin(n)).collect();
    }

    // 4. translation
    let scope = |set: &BTreeSet<Vec<u8>>| -> Option<HashSet<Vec<u8>>> {
        Some(match &inp.scene {
            Some(sc) => set.intersection(sc).cloned().collect(),
            None => set.iter().cloned().collect(),
        })
    };
    let all_w: BTreeSet<Vec<u8>> = w.entries.iter().map(|e| e.name.to_vec()).collect();
    let job = Job {
        dx,
        filters: vec!["objects/".into(), "characters/".into(), "levels/".into()],
        keep_donor: inp.keep_donor.clone(),
        only: if inp.scene.is_some() { scope(&all_w) } else { None },
        bf_layouts: src.bf.clone(),
        soldier: inp.soldier,
        emitter_vtex_dice: inp.emitter_vtex_dice,
        ..Job::default()
    };
    sum.objects = translate::translate_db(w, &mut db, st, &job, inp.textures)?;
    if !w_strips.is_empty() {
        let j = Job {
            filters: vec!["terrains/".into()],
            only: scope(&w_strips),
            ..job.clone()
        };
        sum.strips = translate::translate_db(w, &mut db, st, &j, inp.textures)?;
    }
    let mut engine = engine_entries(&all_w, &w_strips, &w_patches);
    // Dx9: an engine entry DICE draws on the Dx9 patch layouts alone (the terrain debug colour) is a patch draw:
    // the Dx9 patch translation (the height streamed, DICE's MainBuffer contract), not a meshless one
    let mut w_patches = w_patches;
    if dx == 9 {
        let pl: Vec<[u8; 16]> = patch_layouts(9).to_vec();
        let moved: Vec<Vec<u8>> = engine
            .iter()
            .filter(|n| template_layouts_within(&db, n, &pl))
            .cloned()
            .collect();
        for n in moved {
            engine.remove(&n);
            w_patches.insert(n);
        }
    }
    if !engine.is_empty() {
        let j = Job {
            filters: vec![String::new()],
            only: scope(&engine),
            ..job.clone()
        };
        sum.systems = translate::translate_db(w, &mut db, st, &j, inp.textures)?;
    }
    if !w_patches.is_empty() {
        sum.patches = if dx == 9 {
            let only: BTreeSet<Vec<u8>> = scope(&w_patches).unwrap_or_default().into_iter().collect();
            translate::translate_dx9_patches(w, &mut db, st, &only, inp.textures)?
        } else {
            let j = Job {
                filters: vec!["terrains/".into()],
                only: scope(&w_patches),
                ..job.clone()
            };
            translate::translate_db(w, &mut db, st, &j, inp.textures)?
        };
    }

    // 5. a scene keeps its own entries alone
    let bytes = if let Some(sc) = &inp.scene {
        subset(&store, &db, &kind, sc)?
    } else {
        shaderdb::write(&db)
    };
    let fin = shaderdb::parse(&bytes, parse_kind(dx), false).map_err(|e| format!("result: {e}"))?;
    let problems = crate::check(&fin);
    if !problems.is_empty() {
        return Err(format!(
            "Dx{dx} result fails its checks: {}",
            problems.iter().take(5).cloned().collect::<Vec<_>>().join("; ")
        ));
    }
    sum.programs = fin.programs.len();
    sum.entries = fin.entries.len();
    Ok((bytes, sum))
}

/// The translation onto a database that already has the source's entries, parts and layouts (a BF1943 level as
/// OPFOR's WW2 pipeline installs it: `bf1943_100pct_shaders`): the source's fragments the base lacks added, the
/// terrain templates cloned, then objects / characters / level parts, strips and patches translated.
///
/// # Errors
/// As [`build`].
pub fn build_onto(inp: &mut Inputs<'_>) -> Res<(Vec<u8>, Summary)> {
    let dx = inp.dx;
    let src = source(inp.xenon)?;
    let w = &src.w;
    let store = ArenaStore::new();
    let st: &dyn Store<'_> = &&store;
    let mut sum = Summary::default();
    let mut db = shaderdb::parse((&store).keep(inp.base), parse_kind(dx), false).map_err(|e| format!("base: {e}"))?;
    let kind = kind_of(&db, dx);
    let mut have_f: HashSet<Vec<u8>> = db.fragments.iter().map(|f| f.name.to_vec()).collect();
    for f in &w.fragments {
        if !f.name.windows(5).any(|x| x == b"Xenon") && have_f.insert(f.name.to_vec()) {
            db.fragments.push(Named {
                name: f.name.clone().into_owned().into(),
                guid: (&store).keep(&swap_guid(f.guid)),
            });
        }
    }
    let (w_patches, w_strips) = terrain_templates(&store, &mut db, &kind, w, dx)?;
    // the WW2 hand-held weapons and their rifle-grenade projectiles keep their DICE donors (the user, 2026-11-15:
    // "stay as they are"; KB K26 open against 2026-11-27's 100 % coverage)
    let job = Job {
        dx,
        filters: vec!["objects/".into(), "characters/".into(), "levels/".into()],
        // the BF1943-model weapons, when asked for, come through translate_matched's table alone
        exclude: WW2_WEAPONS.iter().map(|s| (*s).to_owned()).collect(),
        keep_donor: inp.keep_donor.clone(),
        bf_layouts: src.bf.clone(),
        soldier: inp.soldier,
        emitter_vtex_dice: inp.emitter_vtex_dice,
        ..Job::default()
    };
    sum.objects = translate::translate_db(w, &mut db, st, &job, inp.textures)?;
    // the engine system shaders BF1943 names exactly, and the KEEP_DONOR materials (rotors, propellers, glass) but
    // the weapons', each under the engine contract check (SC1b-2, the shader-100 ruling): what reads an engine value
    // the PC renderer does not write keeps its donor and is reported
    let wn: HashSet<&[u8]> = w.entries.iter().map(|e| &*e.name).collect();
    let kd: Vec<Vec<u8>> = inp
        .keep_donor
        .iter()
        .map(|k| k.to_ascii_lowercase().into_bytes())
        .collect();
    let is_weapon = |l: &[u8]| {
        WW2_WEAPONS
            .iter()
            .any(|p| l.windows(p.len()).any(|x| x == p.as_bytes()))
    };
    let sys: HashSet<Vec<u8>> = db
        .entries
        .iter()
        .filter(|e| {
            let low = e.name.to_ascii_lowercase();
            let leaf = low.rsplit(|&c| c == b'/').next().unwrap_or_default();
            let kept = kd.iter().any(|k| leaf.windows(k.len()).any(|x| x == k.as_slice()));
            wn.contains(&*e.name)
                && (is_system_entry(&low)
                    || (kept && !is_weapon(&low) && job.filters.iter().any(|f| low.starts_with(f.as_bytes()))))
        })
        .map(|e| e.name.to_vec())
        .collect();
    if !sys.is_empty() {
        let j = Job {
            filters: vec![String::new()],
            exclude: Vec::new(),
            keep_donor: Vec::new(),
            only: Some(sys),
            strict: true,
            ..job.clone()
        };
        sum.systems = translate::translate_db(w, &mut db, st, &j, inp.textures)?;
    }
    if inp.weapons {
        // the weapons BF1943's database names exactly, glass and scopes included (no KEEP_DONOR for them)
        let j = Job {
            filters: WW2_WEAPONS.iter().map(|s| (*s).to_owned()).collect(),
            exclude: Vec::new(),
            keep_donor: Vec::new(),
            ..job.clone()
        };
        sum.weapons = translate::translate_db(w, &mut db, st, &j, inp.textures)?;
    }
    if !w_strips.is_empty() {
        let j = Job {
            filters: vec!["terrains/".into()],
            only: Some(w_strips.iter().cloned().collect()),
            ..job.clone()
        };
        sum.strips = translate::translate_db(w, &mut db, st, &j, inp.textures)?;
    }
    if !w_patches.is_empty() {
        sum.patches = if dx == 9 {
            translate::translate_dx9_patches(w, &mut db, st, &w_patches, inp.textures)?
        } else {
            let j = Job {
                filters: vec!["terrains/".into()],
                only: Some(w_patches.iter().cloned().collect()),
                ..job.clone()
            };
            translate::translate_db(w, &mut db, st, &j, inp.textures)?
        };
    }
    if inp.soldier {
        sum.matched = translate_matched(
            &store,
            w,
            &mut db,
            &job,
            inp.textures,
            dx == 9,
            inp.weapons,
            (&inp.twins, &inp.single_bone),
        )?;
    }
    let bytes = shaderdb::write(&db);
    let fin = shaderdb::parse(&bytes, parse_kind(dx), false).map_err(|e| format!("result: {e}"))?;
    let problems = crate::check(&fin);
    if !problems.is_empty() {
        return Err(format!(
            "Dx{dx} result fails its checks: {}",
            problems.iter().take(5).cloned().collect::<Vec<_>>().join("; ")
        ));
    }
    sum.programs = fin.programs.len();
    sum.entries = fin.entries.len();
    Ok((bytes, sum))
}

/// BF1943's hand-held weapons whose model is BF1943's own (OPFOR `ww2_char_shaders.BF1943_WEAPON_MESHES`: ours ->
/// the BF1943 mesh whose entries they draw with; the iron-sight and bayonet cuts draw the parent's). The WW2 weapons
/// that are DICE's BFBC2 models keep DICE's shaders (the user, 2026-11-15: DICE is the ground truth for its own
/// models).
pub const BF1943_WEAPON_MESHES: [(&str, &str); 10] = [
    (
        "us_springfield1903/springfield_mesh",
        "us_springfield1903/springfield_mesh",
    ),
    ("k98/k98_mesh", "k98/k98_mesh"),
    ("m18/m18_mesh_mesh", "m18/m18_mesh_mesh"),
    (
        "us_longknife_knife/us_longknife_knife_mesh",
        "us_longknife_knife/us_longknife_knife_mesh",
    ),
    ("wrench/wrench_mesh", "wrench/wrench_mesh"),
    ("wrench/wrench_mesh3p", "wrench/wrench_mesh3p"),
    (
        "us_springfield1903_iron/springfield_iron_mesh",
        "us_springfield1903/springfield_mesh",
    ),
    (
        "us_springfield1903_bayonet/springfield_bayonet_mesh",
        "us_springfield1903/springfield_mesh",
    ),
    ("k98_iron/k98_iron_mesh", "k98/k98_mesh"),
    ("k98_bayonet/k98_bayonet_mesh", "k98/k98_mesh"),
];

/// `match_entries`' weapon table: our weapon mesh -> the BF1943 mesh whose entries it draws with. The
/// BF1943-model meshes as OPFOR lists them ([`BF1943_WEAPON_MESHES`]), then every other weapon mesh of ours that
/// BF1943's database does not name: the BF1943 weapon mesh with the most materials in common (a third-person or
/// variant mesh of the same weapon draws the first-person mesh's materials: `M1Garand_Mesh3p` <- `M1Garand_Mesh`).
///
/// With `weapons` false the same for the other objects (SC1b-2, CT1 `xbox-name-sibling-map`): a ported object mesh
/// BF1943's database does not name draws the materials of the BF1943 mesh it was cut from or shares them with
/// (`BeachHouse_t02/PoleGround` <- `BeachHouse_t01/PoleGround`), so its entries translate from that mesh's.
fn weapon_table(w: &ShaderDb<'_>, db: &ShaderDb<'_>, weapons: bool) -> Vec<(Vec<u8>, Vec<u8>)> {
    let b = "objects/weapons/handheld/beach/";
    let mut out: Vec<(Vec<u8>, Vec<u8>)> = if weapons {
        BF1943_WEAPON_MESHES
            .iter()
            .map(|(o, t)| (format!("{b}{o}").into_bytes(), format!("{b}{t}").into_bytes()))
            .collect()
    } else {
        Vec::new()
    };
    let norm = |n: &[u8]| -> Vec<u8> {
        let l = n.to_ascii_lowercase();
        let mut v = Vec::with_capacity(l.len());
        let mut i = 0;
        while i < l.len() {
            if l[i..].starts_with(b"/shaders/") {
                v.push(b'/');
                i += 9;
            } else {
                v.push(l[i]);
                i += 1;
            }
        }
        v
    };
    let is_weapon = |l: &[u8]| {
        let weapon = WW2_WEAPONS
            .iter()
            .any(|p| l.windows(p.len()).any(|x| x == p.as_bytes()));
        if weapons {
            weapon
        } else {
            !weapon && l.starts_with(b"objects/")
        }
    };
    // BF1943's weapon materials: material -> its meshes
    let mut by_mat: HashMap<Vec<u8>, BTreeSet<Vec<u8>>> = HashMap::new();
    let mut w_meshes: HashSet<Vec<u8>> = HashSet::new();
    for e in &w.entries {
        let low = e.name.to_ascii_lowercase();
        let m = mesh_of(&e.name);
        if m.is_empty() || !is_weapon(&low) || low.len() <= m.len() + 1 {
            continue;
        }
        w_meshes.insert(m.clone());
        by_mat.entry(norm(&e.name[m.len() + 1..])).or_default().insert(m);
    }
    let mut votes: BTreeMap<Vec<u8>, BTreeMap<Vec<u8>, usize>> = BTreeMap::new();
    for e in &db.entries {
        let low = e.name.to_ascii_lowercase();
        let m = mesh_of(&e.name);
        if m.is_empty() || !is_weapon(&low) || w_meshes.contains(&m) || low.len() <= m.len() + 1 {
            continue;
        }
        if out.iter().any(|(o, _)| *o == m) {
            continue;
        }
        for wm in by_mat.get(&norm(&e.name[m.len() + 1..])).into_iter().flatten() {
            *votes.entry(m.clone()).or_default().entry(wm.clone()).or_default() += 1;
        }
    }
    // ties: the BF1943 mesh of our mesh's kind (a projectile's material from BF1943's projectile mesh, which is
    // rigid as ours, not from the skinned first-person grenade: SC1b-2), then the longest common path, then the name
    let proj = |x: &[u8]| x.windows(10).any(|w| w == b"projectile");
    let common = |x: &[u8], y: &[u8]| x.iter().zip(y).take_while(|(a, b)| a == b).count();
    for (m, v) in votes {
        let key = |(wm, n): &(Vec<u8>, usize)| (*n, proj(wm) == proj(&m), common(wm, &m));
        if let Some((wm, _)) = v
            .into_iter()
            .max_by(|a, b| key(a).cmp(&key(b)).then_with(|| b.0.cmp(&a.0)))
        {
            out.push((m, wm));
        }
    }
    out
}

/// The meshless engine entries' name heads (lower case): `Shaders/` (decals, soot, water, debug), `Systems/`
/// (emitters, weather, overgrowth, terrain surface) and the `Terrains/` entries that are neither a strip nor a patch
/// (`UgMask`, the terrains' own water and cache shaders). Frostbite 1.0's console system shaders, drawn by BFBC2's
/// renderer with the same fragments and, but for water and weather, the same vertex layouts (SC1b-1's research).
pub const ENGINE_ENTRIES: [&str; 3] = ["shaders/", "systems/", "terrains/"];

/// The Xbox entries [`ENGINE_ENTRIES`] names, the strips and patches left out (their own passes).
fn engine_entries(
    all_w: &BTreeSet<Vec<u8>>,
    strips: &BTreeSet<Vec<u8>>,
    patches: &BTreeSet<Vec<u8>>,
) -> BTreeSet<Vec<u8>> {
    all_w
        .iter()
        .filter(|n| {
            let l = n.to_ascii_lowercase();
            ENGINE_ENTRIES.iter().any(|p| l.starts_with(p.as_bytes()))
                && !strips.contains(*n)
                && !patches.contains(*n)
                && !l.windows(18).any(|x| x == b"/patchmaskshaders/")
        })
        .cloned()
        .collect()
}

/// The WW2 hand-held weapons and their rifle-grenade projectiles (entry name parts, lower case), which a BF1943
/// build leaves on their DICE donors unless asked to translate them.
pub const WW2_WEAPONS: [&str; 2] = ["objects/weapons/handheld/", "projectile"];

/// OPFOR's soldier texture names (`soldiers.texture_name`): BF1943's `Characters/Beach/<path>/<file>` converted as
/// `Characters/WW2/<path>/Textures/<file>` (BFBC2 has DICE's different textures under the Beach names).
fn soldier_texture(n: &[u8]) -> Option<Vec<u8>> {
    let pre = b"characters/beach/";
    if !n.to_ascii_lowercase().starts_with(pre) {
        return None;
    }
    let mut v = b"Characters/WW2/".to_vec();
    v.extend_from_slice(&n[pre.len()..]);
    if v.to_ascii_lowercase().windows(10).any(|x| x == b"/textures/") {
        return Some(v);
    }
    let cut = v.iter().rposition(|&c| c == b'/')?;
    let mut out = v[..cut].to_vec();
    out.extend_from_slice(b"/Textures");
    out.extend_from_slice(&v[cut..]);
    Some(out)
}

/// Each entry's program permutations its parts draw with: (pass, layout, kind, instanced).
fn perms(db: &ShaderDb<'_>, names: &HashSet<Vec<u8>>) -> HashMap<Vec<u8>, HashSet<(u8, Vec<u8>, u8, u8)>> {
    let gl: HashMap<&[u8], &[u16]> = db.groups.iter().map(|(g, v)| (*g, v.as_slice())).collect();
    let mut out = HashMap::new();
    for e in db.entries.iter().filter(|e| names.contains(&*e.name)) {
        let set = gl
            .get(e.guid)
            .copied()
            .unwrap_or_default()
            .iter()
            .filter_map(|&i| db.keys.get(usize::from(i)))
            .filter_map(|k| Some((*k.get(0x30)?, k.get(0x20..0x30)?.to_vec(), *k.get(0x33)?, *k.get(0x34)?)))
            .collect();
        out.insert(e.name.to_vec(), set);
    }
    out
}

/// The vertex layouts the mesh parts of an entry's mesh are drawn with (`<mesh>_lodN/<part>/<technique>`).
fn part_layouts_of(db: &ShaderDb<'_>, entry: &[u8]) -> HashSet<Vec<u8>> {
    let low = entry.to_ascii_lowercase();
    db.parts
        .iter()
        .filter(|p| {
            let nl = p.name.to_ascii_lowercase();
            nl.windows(4)
                .position(|x| x == b"_lod")
                .is_some_and(|k| k > 0 && low.starts_with(&nl[..k]) && low.get(k) == Some(&b'/'))
        })
        .map(|p| p.guid.to_vec())
        .collect()
}

/// The entries with a program whose vertex or pixel shader DICE's compiler made (a donor's, in part or whole).
pub(crate) fn dice_entries(db: &ShaderDb<'_>) -> HashSet<Vec<u8>> {
    let dice = |code: &[u8]| crate::compiler_of(code).as_deref() == Some(crate::DICE_COMPILER);
    let cv: Vec<bool> = db.vs.iter().map(|s| dice(s.code)).collect();
    let cp: Vec<bool> = db.ps.iter().map(|s| dice(s.code)).collect();
    let groups: HashMap<&[u8], &[u16]> = db.groups.iter().map(|(g, v)| (*g, v.as_slice())).collect();
    db.entries
        .iter()
        .filter(|en| {
            groups.get(en.guid).copied().unwrap_or_default().iter().any(|&i| {
                shaderdb::merge::program_refs(db, usize::from(i)).is_ok_and(|[v, f, _, _]| {
                    cv.get(v).copied().unwrap_or(false) || cp.get(f).copied().unwrap_or(false)
                })
            })
        })
        .map(|en| en.name.to_vec())
        .collect()
}

/// BF1943's own meshes whose one PC material BF1943's database names otherwise (SC1b-2; CT1
/// `ported-mesh-dice-material-names`, `undergrowth-translate`): the mesh is BF1943's (its name in both databases)
/// but OPFOR's port drew it with a stand-in material (Wake's undergrowth: DICE's `mp04_grass` / `smalleaf`, OPFOR's
/// `UG_STANDIN`; Coral Sea's and Iwo Jima's boulders: Wake's `Boulder_wake`), while BF1943's database has the mesh
/// with its own material (`Beach_grass_01`, `Smallplant_01`, `Boulder_coral`). Paired only when unambiguous: the
/// mesh's one PC entry BF1943 does not name, and its one BF1943 entry the PC database does not name. `(ours,
/// BF1943's)`, in the PC database's order.
#[must_use]
pub fn mesh_material_pairs(w: &ShaderDb<'_>, db: &ShaderDb<'_>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let wn: HashSet<&[u8]> = w.entries.iter().map(|e| &*e.name).collect();
    let dn: HashSet<Vec<u8>> = db.entries.iter().map(|e| e.name.to_ascii_lowercase()).collect();
    let with_parts: HashSet<Vec<u8>> = db
        .parts
        .iter()
        .filter_map(|p| {
            let l = p.name.to_ascii_lowercase();
            l.windows(4).position(|x| x == b"_lod").map(|k| l[..k].to_vec())
        })
        .collect();
    let mut theirs: BTreeMap<Vec<u8>, Vec<Vec<u8>>> = BTreeMap::new();
    for e in &w.entries {
        let m = mesh_of(&e.name);
        if !m.is_empty() && !dn.contains(&e.name.to_ascii_lowercase()) {
            theirs.entry(m).or_default().push(e.name.to_vec());
        }
    }
    let mut ours: BTreeMap<Vec<u8>, Vec<Vec<u8>>> = BTreeMap::new();
    let mut order: Vec<Vec<u8>> = Vec::new();
    for e in &db.entries {
        let m = mesh_of(&e.name);
        if m.is_empty() || !with_parts.contains(&m) || wn.contains(&*e.name) {
            continue;
        }
        if !ours.contains_key(&m) {
            order.push(m.clone());
        }
        ours.entry(m).or_default().push(e.name.to_vec());
    }
    let mut out = Vec::new();
    for m in order {
        if let (Some([o]), Some([t])) = (ours.get(&m).map(Vec::as_slice), theirs.get(&m).map(Vec::as_slice)) {
            out.push((o.clone(), t.clone()));
        }
    }
    out
}

/// Extended [`mesh_material_pairs`] with an explicit DICE-material-leaf -> source-material-leaf
/// map (`SCR5a`: `ported-mesh-dice-material-names`) so multi-material ported meshes named after
/// DICE materials still pair unambiguously when 1-to-1 mesh matching has >1 materials.
#[must_use]
pub fn mesh_material_pairs_with_map(
    w: &ShaderDb<'_>,
    db: &ShaderDb<'_>,
    material_map: &HashMap<Vec<u8>, Vec<u8>>,
) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut out = mesh_material_pairs(w, db);
    if material_map.is_empty() {
        return out;
    }
    let already: HashSet<Vec<u8>> = out.iter().map(|(o, _)| o.clone()).collect();
    let wn_by_lower: HashMap<Vec<u8>, Vec<u8>> = w
        .entries
        .iter()
        .map(|e| (e.name.to_ascii_lowercase(), e.name.to_vec()))
        .collect();
    for e in &db.entries {
        if already.contains(e.name.as_ref()) || wn_by_lower.contains_key(&e.name.to_ascii_lowercase()) {
            continue;
        }
        let low = e.name.to_ascii_lowercase();
        let Some(slash) = low.iter().rposition(|&c| c == b'/') else {
            continue;
        };
        let (prefix, leaf) = (&low[..slash], &low[slash + 1..]);
        if let Some(mapped_leaf) = material_map.get(leaf) {
            let mut candidate = Vec::with_capacity(prefix.len() + 1 + mapped_leaf.len());
            candidate.extend_from_slice(prefix);
            candidate.push(b'/');
            candidate.extend_from_slice(&mapped_leaf.to_ascii_lowercase());
            if let Some(theirs) = wn_by_lower.get(&candidate) {
                out.push((e.name.to_vec(), theirs.clone()));
            }
        }
    }
    out
}

/// The soldiers (`Characters/WW2/` <- BF1943's `Characters/Beach/`) and the BF1943-model weapons, which BF1943
/// names under its own meshes (`match_entries`), translated over an alias of BF1943's database that holds BF1943's
/// entries under our names, their soldier textures renamed to the WW2 copies (OPFOR `ww2_char_shaders.translate`,
/// without its offer of the other skinning kind: an entry that would lose a permutation its parts draw with keeps its
/// donor). Soldiers only where `soldiers` (Dx9: OPFOR's WW2 pipeline translates them on Dx10 / 11 already).
#[expect(clippy::too_many_arguments, reason = "the build's inputs, passed through")]
fn translate_matched<'a>(
    store: &'a ArenaStore,
    w: &ShaderDb<'_>,
    db: &mut ShaderDb<'a>,
    job: &Job,
    tex: &dyn Textures,
    soldiers: bool,
    weapons_on: bool,
    (twins, single_bone): (&HashSet<Vec<u8>>, &HashSet<Vec<u8>>),
) -> Res<Report> {
    let mut weapons = if weapons_on {
        weapon_table(w, db, true)
    } else {
        Vec::new()
    };
    weapons.extend(
        weapon_table(w, db, false)
            .into_iter()
            .filter(|(o, _)| !twins.contains(o)),
    );
    let keep: Vec<Vec<u8>> = job
        .keep_donor
        .iter()
        .map(|k| k.to_ascii_lowercase().into_bytes())
        .collect();
    // weapons translated: their glass and scopes too (no KEEP_DONOR for them)
    let keep = if weapons_on { Vec::new() } else { keep };
    let mut matched = crate::plan::match_entries(w, db, &keep, &weapons);
    for (o, t) in mesh_material_pairs(w, db)
        .into_iter()
        .filter(|(o, _)| !twins.contains(&mesh_of(o)))
    {
        let l = o.to_ascii_lowercase();
        let weapon = WW2_WEAPONS
            .iter()
            .any(|p| l.windows(p.len()).any(|x| x == p.as_bytes()));
        if (weapons_on || !weapon) && !matched.iter().any(|(n, _)| *n == o) {
            matched.push((o, t));
        }
    }
    // entries BF1943 names exactly were translated by the objects / weapons passes
    matched.retain(|(o, t)| o != t);
    // an entry already all ours (OPFOR's WW2 pipeline translated it, Dx10 / 11) is left as it is
    let dice = dice_entries(db);
    matched.retain(|(o, _)| dice.contains(o.as_slice()));
    if !soldiers {
        matched.retain(|(o, _)| !o.to_ascii_lowercase().starts_with(b"characters/"));
    }
    if !weapons_on {
        // a weapon material on a soldier's arms mesh is a weapon: it keeps its donor with the weapons
        matched.retain(|(o, _)| {
            let l = o.to_ascii_lowercase();
            !WW2_WEAPONS
                .iter()
                .any(|p| l.windows(p.len()).any(|x| x == p.as_bytes()))
        });
    }
    let mut rep = Report::default();
    if matched.is_empty() {
        return Ok(rep);
    }
    let guid: HashMap<&[u8], &[u8]> = w.entries.iter().map(|e| (&*e.name, e.guid)).collect();
    let theirs: HashSet<Vec<u8>> = matched.iter().map(|(_, t)| t.clone()).collect();
    let mut wa = w.clone();
    wa.entries = matched
        .iter()
        .filter_map(|(o, t)| {
            guid.get(t.as_slice()).map(|g| Named {
                name: std::borrow::Cow::Owned(o.clone()),
                guid: g,
            })
        })
        .chain(w.entries.iter().filter(|e| !theirs.contains(&*e.name)).cloned())
        .collect();
    // the soldiers' textures renamed in the blocks their programs use
    let groups: HashMap<&[u8], &[u16]> = w.groups.iter().map(|(g, v)| (*g, v.as_slice())).collect();
    let mut blocks: BTreeSet<usize> = BTreeSet::new();
    for t in &theirs {
        if let Some(g) = guid.get(t.as_slice()) {
            for &i in groups.get(g).copied().unwrap_or_default() {
                if let Some(r) = w
                    .programs
                    .get(usize::from(i))
                    .and_then(|p| shaderdb::query::program_refs(p, true))
                {
                    blocks.insert(r[3] as usize);
                }
            }
        }
    }
    for bi in blocks {
        let Some(blk) = wa.params.get(bi).copied() else {
            continue;
        };
        let ren: Vec<(Vec<u8>, Vec<u8>)> = block_textures(blk, true)
            .iter()
            .filter_map(|t| soldier_texture(t.name).map(|n| (t.name.to_vec(), n)))
            .collect();
        if ren.is_empty() {
            continue;
        }
        let none: Option<&mut HashMap<Vec<u8>, usize>> = None;
        if let Ok(nb) = shaderdb::merge::retexture(blk, &ren, "soldier block", none) {
            let k = (&store).keep(&nb);
            if let Some(slot) = wa.params.get_mut(bi) {
                *slot = k;
            }
        }
    }
    let mut only: HashSet<Vec<u8>> = matched.iter().map(|(o, _)| o.clone()).collect();
    // the permutations the entry's mesh parts draw with: those on a layout one of its parts uses (a donor clone
    // carries its donor mesh's layouts too, which no part of ours draws: SC1b-2, the Dx9 soldiers SC1a kept on
    // their donors without saying)
    let mut before = perms(db, &only);
    for (n, set) in &mut before {
        let used = part_layouts_of(db, n);
        if !used.is_empty() {
            set.retain(|(_, lg, _, _)| used.contains(lg));
        }
    }
    // the skinning kinds our parts draw with that BF1943 did not compile: BF1943's programs of the material offered
    // as that kind (OPFOR's ww2_char_shaders.offer_kinds, the user's SC1b-2 ruling for the third-person weapons):
    // for a kind-1 (one-bone) need every part is single-bone by its kind; a kind-4 need only where OPFOR proved the
    // parts single-bone (`single_bone`)
    {
        let need: HashMap<Vec<u8>, Vec<(u8, u8)>> = before
            .iter()
            .map(|(n, set)| (n.clone(), set.iter().map(|(p, _, k, _)| (*p, *k)).collect()))
            .collect();
        let single: HashMap<Vec<u8>, bool> = only
            .iter()
            .map(|n| {
                let ones = need.get(n).is_none_or(|v| v.iter().all(|(_, k)| *k != 4));
                (n.clone(), ones || single_bone.contains(&n.to_ascii_lowercase()))
            })
            .collect();
        let entries: Vec<(Vec<u8>, Vec<u8>)> = only.iter().map(|n| (n.clone(), n.clone())).collect();
        let off = crate::plan::offer_kinds(&wa, &entries, &need, &single)?;
        for (i, key) in &off.added {
            let prog = *wa.programs.get(*i).ok_or("an offered program past the section")?;
            wa.programs.push(prog);
            wa.keys.push((&store).keep(key));
        }
        let gl: Vec<&[u8]> = wa.groups.iter().map(|(g, _)| *g).collect();
        wa.groups = gl
            .into_iter()
            .zip(&off.groups)
            .map(|(g, (_, v))| (g, v.iter().filter_map(|&i| u16::try_from(i).ok()).collect()))
            .collect();
        for (n, why) in &off.bad {
            rep.failed.insert(latin(n), why.clone());
            only.remove(n);
        }
    }
    // a mesh of ours under another name than BF1943's (the third-person weapons: `M1Garand_Mesh3p` of BF1943's
    // `M1Garand_Mesh`): its parts read with BF1943's layouts of the same parts (RX-BF43-5)
    let mut bf_layouts = job.bf_layouts.clone();
    {
        let have: HashSet<Vec<u8>> = bf_layouts.iter().map(|(k, _)| k.clone()).collect();
        let mut renamed: BTreeSet<(Vec<u8>, Vec<u8>)> = BTreeSet::new();
        for (o, t) in &matched {
            let (om, tm) = (mesh_of(o), mesh_of(t));
            if om != tm && only.contains(o) {
                renamed.insert((om, tm));
            }
        }
        for (om, tm) in renamed {
            let mut pre = tm.clone();
            pre.extend_from_slice(b"_lod");
            for (k, b) in &job.bf_layouts {
                if let Some(rest) = k.strip_prefix(pre.as_slice()) {
                    let mut alias = om.clone();
                    alias.extend_from_slice(b"_lod");
                    alias.extend_from_slice(rest);
                    if !have.contains(&alias) && !bf_layouts.iter().any(|(x, _)| *x == alias) {
                        bf_layouts.push((alias, b.clone()));
                    }
                }
            }
        }
    }
    let st: &dyn Store<'_> = &store;
    for _ in 0..3 {
        let snapshot = shaderdb::write(db);
        let mut trial =
            shaderdb::parse((&store).keep(&snapshot), parse_kind(job.dx), false).map_err(|e| e.to_string())?;
        let j = Job {
            filters: vec![String::new()],
            exclude: Vec::new(),
            keep_donor: if weapons_on { Vec::new() } else { job.keep_donor.clone() },
            only: Some(only.clone()),
            soldier: true,
            bf_layouts: bf_layouts.clone(),
            ..job.clone()
        };
        let r = translate::translate_db(&wa, &mut trial, st, &j, tex)?;
        let after = perms(&trial, &only);
        let lost: Vec<Vec<u8>> = only
            .iter()
            .filter(|n| !r.failed.contains_key(&latin(n)))
            .filter(|n| {
                before
                    .get(*n)
                    .is_some_and(|b| after.get(*n).is_none_or(|a| !b.is_subset(a)))
            })
            .cloned()
            .collect();
        if lost.is_empty() {
            *db = trial;
            // the entries an earlier round gave up ("would lose a permutation") stay reported (SC1b-2: they were
            // dropped from the report with the trial they failed in)
            let earlier = std::mem::take(&mut rep.failed);
            rep = r;
            rep.planned += earlier.len();
            rep.failed.extend(earlier);
            return Ok(rep);
        }
        for n in lost {
            let gone: BTreeSet<String> = before
                .get(&n)
                .into_iter()
                .flatten()
                .filter(|p| after.get(&n).is_none_or(|a| !a.contains(*p)))
                .map(|(pass, lg, kind, inst)| {
                    format!(
                        "pass {pass} layout {} kind {kind} instanced {inst}",
                        shaderdb::merge::hex(lg)
                    )
                })
                .collect();
            rep.failed.insert(
                latin(&n),
                format!(
                    "would lose a permutation its parts draw with ({}; the translation has {})",
                    gone.into_iter().collect::<Vec<_>>().join("; "),
                    after
                        .get(&n)
                        .into_iter()
                        .flatten()
                        .map(|(pass, lg, kind, inst)| format!(
                            "pass {pass} layout {} kind {kind} instanced {inst}",
                            shaderdb::merge::hex(lg)
                        ))
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            );
            only.remove(&n);
        }
        if only.is_empty() {
            break;
        }
    }
    Ok(rep)
}

/// A database with only `names`' entries of `db` (and their programs, shaders, blocks, layouts, fragments and the
/// mesh parts of their meshes): the merge of `db` into an empty database.
///
/// # Errors
/// The merge refusing.
pub fn subset(store: &ArenaStore, db: &ShaderDb<'_>, kind: &Kind, names: &BTreeSet<Vec<u8>>) -> Res<Vec<u8>> {
    let empty = ShaderDb {
        version: db.version,
        flag: db.flag,
        big_endian: false,
        ..ShaderDb::default()
    };
    let mut need: BTreeSet<String> = BTreeSet::new();
    for n in names {
        let m = mesh_of(n);
        need.insert(latin(if m.is_empty() { n } else { &m }).to_ascii_lowercase());
        need.insert(latin(n).to_ascii_lowercase());
    }
    need.extend(scene_part_meshes(db, names));
    let mut m = Merger::new(empty, kind.clone(), need.into_iter().collect(), false).map_err(|e| e.to_string())?;
    let st: &dyn Store<'_> = &store;
    m.add_donor_kept(st, db, kind, "scene").map_err(|e| e.to_string())?;
    let out = m.finish().map_err(|e| e.to_string())?;
    // exactly the scene's entries: the merge matches names as lower case (and a needed mesh may own other
    // materials), the engine finds an entry by its exact name (SHDB-NAME-1)
    let st2 = ArenaStore::new();
    let mut parsed = reparse(&st2, &out, kind.dx)?;
    keep_entries(&mut parsed, names);
    let problems = crate::check(&parsed);
    if !problems.is_empty() {
        return Err(format!("scene subset fails its checks: {}", problems.join("; ")));
    }
    Ok(shaderdb::write(&parsed))
}

/// The meshes (lower) of `db`'s parts that a scene entry in `names` draws: the entry's name is the part's mesh, `/`
/// and its material (`<mesh>/<material>`). [`mesh_of`] finds no mesh in a name like the 3D minimap's
/// `.../minimap_Mesh0-0/Terrains/MP_Ignition/Shaders/minimap_Ignition` (no `_mesh/objects/`), so without these the
/// subset kept none of the scene's part names (BC1-RENDER-1: the PC minimap databases had 0 of the Xbox's 73) and
/// the PC renderer found no layout for any minimap draw.
fn scene_part_meshes(db: &ShaderDb<'_>, names: &BTreeSet<Vec<u8>>) -> BTreeSet<String> {
    let lows: Vec<Vec<u8>> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    let mut out = BTreeSet::new();
    for p in &db.parts {
        let Some(pm) = shaderdb::query::part_mesh(&p.name) else {
            continue;
        };
        if lows
            .iter()
            .any(|n| n.len() > pm.len() && n.starts_with(&pm) && n.get(pm.len()) == Some(&b'/'))
        {
            out.insert(latin(&pm));
        }
    }
    out
}

/// Drops every entry not named in `keep` (exactly), with its group and programs; the groups renumbered.
fn keep_entries(db: &mut ShaderDb<'_>, keep: &BTreeSet<Vec<u8>>) {
    let kept: HashSet<Vec<u8>> = db
        .entries
        .iter()
        .filter(|e| keep.contains(&*e.name))
        .map(|e| e.guid.to_vec())
        .collect();
    db.entries.retain(|e| kept.contains(e.guid));
    let pairs: Vec<(&[u8], &[u8])> = db
        .programs
        .iter()
        .zip(&db.keys)
        .filter(|(_, k)| k.get(..16).is_some_and(|g| kept.contains(g)))
        .map(|(p, k)| (*p, *k))
        .collect();
    db.programs = pairs.iter().map(|x| x.0).collect();
    db.keys = pairs.iter().map(|x| x.1).collect();
    let mut by: HashMap<Vec<u8>, Vec<u16>> = HashMap::new();
    for (i, k) in db.keys.iter().enumerate() {
        by.entry(k.get(..16).unwrap_or_default().to_vec())
            .or_default()
            .push(i as u16);
    }
    db.groups.retain(|(g, _)| kept.contains(*g));
    for g in &mut db.groups {
        g.1 = by.remove(g.0).unwrap_or_default();
    }
}

/// Whether the PC entry `name` has programs and draws each on one of `layouts`.
fn template_layouts_within(db: &ShaderDb<'_>, name: &[u8], layouts: &[[u8; 16]]) -> bool {
    let Some(e) = db.entries.iter().find(|e| &*e.name == name) else {
        return false;
    };
    let progs = db
        .groups
        .iter()
        .find(|(g, _)| *g == e.guid)
        .map_or(&[][..], |(_, v)| v.as_slice());
    !progs.is_empty()
        && progs.iter().all(|&i| {
            db.keys
                .get(usize::from(i))
                .and_then(|k| k.get(0x20..0x30))
                .is_some_and(|l| layouts.iter().any(|p| p.as_slice() == l))
        })
}

/// An Xbox entry's draws: (renderer fragment name, layout GUID in PC byte order) of its programs.
fn xbox_draws(w: &ShaderDb<'_>, guid: &[u8]) -> HashSet<(Vec<u8>, Vec<u8>)> {
    let frag: HashMap<&[u8], &[u8]> = w.fragments.iter().map(|f| (f.guid, &*f.name)).collect();
    let progs = w
        .groups
        .iter()
        .find(|(g, _)| *g == guid)
        .map_or(&[][..], |(_, v)| v.as_slice());
    progs
        .iter()
        .filter_map(|&i| w.keys.get(usize::from(i)))
        .map(|k| {
            let f = k.get(0x10..0x20).unwrap_or_default();
            (
                frag.get(f).map_or_else(Vec::new, |n| n.to_vec()),
                swap_guid(k.get(0x20..0x30).unwrap_or_default()),
            )
        })
        .collect()
}

/// A PC entry's draws, as [`xbox_draws`].
fn pc_draws(db: &ShaderDb<'_>, guid: &[u8]) -> HashSet<(Vec<u8>, Vec<u8>)> {
    let frag: HashMap<&[u8], &[u8]> = db.fragments.iter().map(|f| (f.guid, &*f.name)).collect();
    let progs = db
        .groups
        .iter()
        .find(|(g, _)| *g == guid)
        .map_or(&[][..], |(_, v)| v.as_slice());
    progs
        .iter()
        .filter_map(|&i| db.keys.get(usize::from(i)))
        .map(|k| {
            let f = k.get(0x10..0x20).unwrap_or_default();
            (
                frag.get(f).map_or_else(Vec::new, |n| n.to_vec()),
                k.get(0x20..0x30).unwrap_or_default().to_vec(),
            )
        })
        .collect()
}

#[allow(clippy::too_many_lines)]
fn clone_missing<'a>(
    store: &'a ArenaStore,
    db: &ShaderDb<'a>,
    kind: &Kind,
    src: &Source<'_>,
    _dx: u32,
    scene: Option<&BTreeSet<Vec<u8>>>,
) -> Res<(Vec<u8>, usize)> {
    let groups: HashMap<&[u8], usize> = db.groups.iter().map(|(g, v)| (*g, v.len())).collect();
    let pcnt: HashMap<Vec<u8>, usize> = db
        .entries
        .iter()
        .map(|e| (e.name.to_vec(), groups.get(e.guid).copied().unwrap_or(999)))
        .collect();
    let gl: HashMap<&[u8], &[u16]> = db.groups.iter().map(|(g, v)| (*g, v.as_slice())).collect();
    let entry_lgs: HashMap<Vec<u8>, HashSet<Vec<u8>>> = db
        .entries
        .iter()
        .map(|e| {
            let s = gl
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
            (e.name.to_vec(), s)
        })
        .collect();
    let mut mesh_lgs: HashMap<String, HashSet<Vec<u8>>> = HashMap::new();
    for p in &db.parts {
        if p.name.ends_with(b"/Standard") {
            mesh_lgs
                .entry(part_base_mesh(&latin(&p.name)))
                .or_default()
                .insert(p.guid.to_vec());
        }
    }
    let base_tex = entry_textures(db);
    let mut by_sh: HashMap<Vec<u8>, Vec<Vec<u8>>> = HashMap::new();
    let mut by_bn: HashMap<Vec<u8>, Vec<Vec<u8>>> = HashMap::new();
    #[allow(clippy::type_complexity)]
    let mut pool: Vec<(
        Vec<u8>,
        bool,
        bool,
        BTreeMap<&'static str, Vec<Vec<u8>>>,
        HashSet<Vec<u8>>,
    )> = Vec::new();
    for e in &db.entries {
        let en = e.name.to_vec();
        let low = en.to_ascii_lowercase();
        let mo = mesh_of(&en);
        if !mo.is_empty() && en.len() > mo.len() + 1 && pcnt.get(&en).copied().unwrap_or(999) <= 24 {
            let shp = low[mo.len() + 1..].to_vec();
            let bn = shp.rsplit(|&c| c == b'/').next().unwrap_or_default().to_vec();
            by_sh.entry(shp).or_default().push(en.clone());
            by_bn.entry(bn).or_default().push(en.clone());
        }
        let km = kinds_of(base_tex.get(&en).map_or(&[][..], Vec::as_slice));
        if !km.is_empty() {
            let ls = latin(&low);
            pool.push((
                en.clone(),
                SKINNED_KWS.iter().any(|k| ls.contains(k)),
                CUTOUT_KWS.iter().any(|k| ls.contains(k)),
                km,
                entry_lgs.get(&en).cloned().unwrap_or_default(),
            ));
        }
    }
    pool.sort_by_key(|p| pcnt.get(&p.0).copied().unwrap_or(999));
    // an instanced undergrowth entry for the source's undergrowth (else any instanced object)
    let inst = |name: &[u8]| -> bool {
        db.entries
            .iter()
            .find(|e| &*e.name == name)
            .and_then(|e| gl.get(e.guid))
            .is_some_and(|v| {
                v.iter()
                    .any(|&i| db.keys.get(usize::from(i)).and_then(|k| k.get(0x34)) == Some(&1))
            })
    };
    let ug_donor: Option<Vec<u8>> = db
        .entries
        .iter()
        .map(|e| e.name.to_vec())
        .find(|n| n.to_ascii_lowercase().starts_with(b"objects/undergrowth/") && inst(n))
        .or_else(|| {
            db.entries
                .iter()
                .map(|e| e.name.to_vec())
                .find(|n| n.to_ascii_lowercase().starts_with(b"objects/") && inst(n))
        });

    let mut m = Merger::new(db.clone(), kind.clone(), Vec::new(), false).map_err(|e| e.to_string())?;
    let st: &dyn Store<'_> = &store;
    let mut have: HashSet<Vec<u8>> = db.entries.iter().map(|e| e.name.to_ascii_lowercase()).collect();
    let mut cur = db.programs.len();
    let mut n_cloned = 0;
    for e in &src.w.entries {
        let nm = e.name.to_vec();
        let nml = nm.to_ascii_lowercase();
        if have.contains(&nml) || cur >= 60_000 {
            continue;
        }
        if !(nml.starts_with(b"objects/") || nml.starts_with(b"characters/") || nml.starts_with(b"levels/")) {
            continue;
        }
        if scene.is_some_and(|s| !s.contains(&nm)) {
            continue;
        }
        let xk = kinds_of(src.tex.get(&nm).map_or(&[][..], Vec::as_slice));
        let ls = latin(&nml);
        let is_sk = SKINNED_KWS.iter().any(|k| ls.contains(k));
        let is_cut = CUTOUT_KWS.iter().any(|k| ls.contains(k));
        let mo = mesh_of(&nm);
        let wlgs = if mo.is_empty() {
            HashSet::new()
        } else {
            mesh_lgs.get(&latin(&mo)).cloned().unwrap_or_default()
        };
        let mut donor: Option<Vec<u8>> = None;
        if nml.starts_with(b"objects/undergrowth/") {
            donor.clone_from(&ug_donor);
        }
        if donor.is_none() && wlgs.is_empty() {
            // a meshless entry (a vegetation billboard): a base entry drawn with the same renderer fragments on the
            // same engine layouts (DICE's Systems/Overgrowth/DefaultBillboardShader for a billboard), not a texture
            // look-alike on another draw
            let want = xbox_draws(&src.w, e.guid);
            if !want.is_empty() {
                donor = db
                    .entries
                    .iter()
                    .filter(|d| pcnt.get(&*d.name).copied().unwrap_or(999) <= 24)
                    .find(|d| want.is_subset(&pc_draws(db, d.guid)))
                    .map(|d| d.name.to_vec());
            }
        }
        if donor.is_none() && !mo.is_empty() && nm.len() > mo.len() + 1 {
            let shp = nml[mo.len() + 1..].to_vec();
            let bn = shp.rsplit(|&c| c == b'/').next().unwrap_or_default().to_vec();
            let cands = by_sh
                .get(&shp)
                .filter(|c| !c.is_empty())
                .or_else(|| by_bn.get(&bn))
                .cloned()
                .unwrap_or_default();
            if !cands.is_empty() {
                donor = Some(if wlgs.is_empty() {
                    cands[0].clone()
                } else {
                    cands
                        .iter()
                        .find(|c| entry_lgs.get(*c).is_some_and(|l| !l.is_disjoint(&wlgs)))
                        .unwrap_or(&cands[0])
                        .clone()
                });
            }
        }
        if donor.is_none() {
            let mut best: Option<(&Vec<u8>, i32)> = None;
            for (den, dsk, dcut, dk, dl) in &pool {
                if pcnt.get(den).copied().unwrap_or(999) > 18 || *dsk != is_sk || *dcut != is_cut {
                    continue;
                }
                let sc = if !wlgs.is_empty() && !dl.is_disjoint(&wlgs) {
                    50
                } else {
                    0
                } + if xk.contains_key("color") && dk.contains_key("color") {
                    20
                } else {
                    0
                } + 10 * xk.keys().filter(|k| dk.contains_key(*k)).count() as i32;
                if best.is_none_or(|(_, b)| sc > b) {
                    best = Some((den, sc));
                    if sc >= 80 {
                        break;
                    }
                }
            }
            donor = best.map(|(d, _)| d.clone()).or_else(|| {
                pool.iter()
                    .find(|p| pcnt.get(&p.0).copied().unwrap_or(999) <= 16 && p.3.contains_key("color"))
                    .map(|p| p.0.clone())
            });
        }
        let Some(den) = donor else { continue };
        let dk = kinds_of(base_tex.get(&den).map_or(&[][..], Vec::as_slice));
        let mut remap: Vec<(String, String)> = Vec::new();
        for (k, dnames) in &dk {
            if let Some(xn) = xk.get(k) {
                for (j, dn) in dnames.iter().enumerate() {
                    let x = &xn[j.min(xn.len() - 1)];
                    if dn != x && x.len() < 126 && !remap.iter().any(|(a, _)| a.as_bytes() == dn.as_slice()) {
                        remap.push((latin(dn), latin(x)));
                    }
                }
            }
        }
        let (dname, nname) = (latin(&den), latin(&nm));
        let got = m
            .clone_entry_from_self(st, &dname, &nname, &remap, "bfbc1")
            .or_else(|_| m.clone_entry_from_self(st, &dname, &nname, &[], "bfbc1"));
        if let Ok(n) = got {
            have.insert(nml);
            cur += n;
            n_cloned += 1;
        }
    }
    Ok((m.finish().map_err(|e| e.to_string())?, n_cloned))
}

/// `ensure_terrain_templates`: the source's patch, strip and undergrowth-mask entries cloned from the base's own
/// templates (a tiled patch template of the renderer's patch fragment, a strip template on the strip layout); the
/// source's patch and strip entry names.
fn terrain_templates<'a>(
    store: &'a ArenaStore,
    db: &mut ShaderDb<'a>,
    kind: &Kind,
    w: &ShaderDb<'_>,
    dx: u32,
) -> Res<(BTreeSet<Vec<u8>>, BTreeSet<Vec<u8>>)> {
    let (pf, sf) = terrain_fragments(dx);
    let pl = patch_layouts(dx);
    let frag = |n: &str| {
        db.fragments
            .iter()
            .find(|f| &*f.name == n.as_bytes())
            .map(|f| f.guid.to_vec())
    };
    let gl: HashMap<&[u8], &[u16]> = db.groups.iter().map(|(g, v)| (*g, v.as_slice())).collect();
    let main_lgs = |guid: &[u8], fg: &[u8]| -> HashSet<Vec<u8>> {
        gl.get(guid)
            .copied()
            .unwrap_or_default()
            .iter()
            .filter_map(|&i| db.keys.get(usize::from(i)))
            .filter(|k| k.get(0x30) == Some(&0) && k.get(16..32) == Some(fg))
            .filter_map(|k| k.get(32..48).map(<[u8]>::to_vec))
            .collect()
    };
    let mut patch_tpl: Option<Vec<u8>> = None;
    if let Some(pfg) = frag(pf) {
        for e in &db.entries {
            if !e
                .name
                .to_ascii_lowercase()
                .windows(PATCHES.len())
                .any(|x| x.eq_ignore_ascii_case(PATCHES.as_bytes()))
            {
                continue;
            }
            let l = main_lgs(e.guid, &pfg);
            if l.contains(pl[0].as_slice()) && !l.contains(pl[1].as_slice()) {
                patch_tpl = Some(e.name.to_vec());
                break;
            }
            if patch_tpl.is_none() && l.contains(pl[0].as_slice()) {
                patch_tpl = Some(e.name.to_vec());
            }
        }
    }
    let mut strip_tpl: Option<Vec<u8>> = None;
    if let Some(sfg) = frag(sf) {
        strip_tpl = db
            .entries
            .iter()
            .find(|e| {
                e.name.to_ascii_lowercase().starts_with(b"terrains/")
                    && main_lgs(e.guid, &sfg).contains(STRIP_LAYOUT.as_slice())
            })
            .map(|e| e.name.to_vec());
    }
    let ug_tpl = db
        .entries
        .iter()
        .find(|e| {
            e.name
                .to_ascii_lowercase()
                .windows(UGMASK.len())
                .any(|x| x.eq_ignore_ascii_case(UGMASK.as_bytes()))
        })
        .map(|e| e.name.to_vec());
    // the source's strips (its entries on the strip layout, either byte order), patches, masks
    let xs = swap_guid(&STRIP_LAYOUT);
    let wgl: HashMap<&[u8], &[u16]> = w.groups.iter().map(|(g, v)| (*g, v.as_slice())).collect();
    let mut strips = BTreeSet::new();
    let mut patches = BTreeSet::new();
    let mut masks = BTreeSet::new();
    for e in &w.entries {
        let low = e.name.to_ascii_lowercase();
        if low.starts_with(b"terrains/")
            && wgl.get(e.guid).copied().unwrap_or_default().iter().any(|&i| {
                w.keys
                    .get(usize::from(i))
                    .and_then(|k| k.get(32..48))
                    .is_some_and(|g| g == STRIP_LAYOUT.as_slice() || g == xs.as_slice())
            })
        {
            strips.insert(e.name.to_vec());
        }
        if low
            .windows(PATCHES.len())
            .any(|x| x.eq_ignore_ascii_case(PATCHES.as_bytes()))
        {
            patches.insert(e.name.to_vec());
        }
        if low
            .windows(UGMASK.len())
            .any(|x| x.eq_ignore_ascii_case(UGMASK.as_bytes()))
        {
            masks.insert(e.name.to_vec());
        }
    }
    let have: HashSet<Vec<u8>> = db.entries.iter().map(|e| e.name.to_vec()).collect();
    let dtex = entry_textures(db);
    let wtex = entry_textures(w);
    let mut m = Merger::new(db.clone(), kind.clone(), Vec::new(), false).map_err(|e| e.to_string())?;
    let st: &dyn Store<'_> = &store;
    for (set, tpl) in [(&patches, &patch_tpl), (&strips, &strip_tpl), (&masks, &ug_tpl)] {
        let Some(t) = tpl else { continue };
        for en in set {
            if !have.contains(en) {
                clone_template(&mut m, st, t, en, &dtex, &wtex, "sc1_terrain_tpl");
            }
        }
    }
    let bytes = m.finish().map_err(|e| e.to_string())?;
    *db =
        shaderdb::parse((&store).keep(&bytes), parse_kind(dx), false).map_err(|e| format!("terrain templates: {e}"))?;
    Ok((patches, strips))
}

/// `template` cloned under `name` with the template's textures replaced by the source entry's, role for role (the
/// program a renderer keeps where the source's shader cannot be made then draws the source's own textures).
fn clone_template<'a>(
    m: &mut Merger<'a>,
    st: &dyn Store<'a>,
    template: &[u8],
    name: &[u8],
    dtex: &HashMap<Vec<u8>, Vec<(u8, u8, Vec<u8>)>>,
    wtex: &HashMap<Vec<u8>, Vec<(u8, u8, Vec<u8>)>>,
    label: &str,
) {
    let dk = kinds_of(dtex.get(template).map_or(&[][..], Vec::as_slice));
    let xk = kinds_of(wtex.get(name).map_or(&[][..], Vec::as_slice));
    let mut remap: Vec<(String, String)> = Vec::new();
    for (k, dnames) in &dk {
        if let Some(xn) = xk.get(k).filter(|x| !x.is_empty()) {
            for (j, dn) in dnames.iter().enumerate() {
                let x = &xn[j.min(xn.len() - 1)];
                if dn != x && x.len() < 126 && !remap.iter().any(|(a, _)| a.as_bytes() == dn.as_slice()) {
                    remap.push((latin(dn), latin(x)));
                }
            }
        }
    }
    let (t, n) = (latin(template), latin(name));
    if m.clone_entry_from_self(st, &t, &n, &remap, label).is_err() {
        let _ = m.clone_entry_from_self(st, &t, &n, &[], label);
    }
}

/// An entry's main-pass draws: (fragment name, or its GUID where the database names none; vertex layout GUID).
fn main_draws(db: &ShaderDb<'_>, guid: &[u8]) -> BTreeSet<(Vec<u8>, Vec<u8>)> {
    db.groups
        .iter()
        .filter(|(g, _)| *g == guid)
        .flat_map(|(_, v)| v.iter())
        .filter_map(|&i| db.keys.get(usize::from(i)))
        .filter(|k| k.get(0x30) == Some(&0))
        .filter_map(|k| {
            let fg = k.get(16..32)?;
            let frag = db
                .fragments
                .iter()
                .find(|f| f.guid == fg)
                .map_or_else(|| fg.to_vec(), |f| f.name.to_vec());
            Some((frag, k.get(32..48)?.to_vec()))
        })
        .collect()
}

/// A set of main-pass draws (see [`main_draws`]).
type Draws = BTreeSet<(Vec<u8>, Vec<u8>)>;

/// The source's meshless engine entries the database lacks (RX-BC1-2: a terrain's own water and undergrowth cache,
/// BFBC1's `Shaders/WaterRiver`), each with the database's entry DICE draws the same way, or `None`: the same
/// fragments on the PC twins of the source's vertex layouts. A console layout's PC twin is read from the engine
/// entries both databases have (BFBC1's and BFBC2's `Shaders/WaterOcean` / `WaterLakeOutlet`: the Xbox water vertex
/// `9e63db07...` is DICE's PC `fca15f81...`), else it is its own GUID in PC byte order (the undergrowth cache's
/// `Generate2d` layout). A terrain's own entry (`Terrains/MP_012/Shaders/MP12_Water`, `MP12_UGcache`) is preferred.
fn system_template_choice(
    db: &ShaderDb<'_>,
    w: &ShaderDb<'_>,
    engine: &BTreeSet<Vec<u8>>,
) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
    let have: HashMap<&[u8], &[u8]> = db.entries.iter().map(|e| (&*e.name, e.guid)).collect();
    let missing: Vec<&Named<'_>> = w
        .entries
        .iter()
        .filter(|e| engine.contains(&*e.name) && !have.contains_key(&*e.name))
        .collect();
    if missing.is_empty() {
        return Vec::new();
    }
    let is_engine = |low: &[u8]| ENGINE_ENTRIES.iter().any(|p| low.starts_with(p.as_bytes()));
    // the console layouts' PC twins, from the engine entries both have (one layout per fragment on each side)
    let pc_layouts: HashSet<&[u8]> = db.layouts.iter().filter_map(|r| r.get(..16)).collect();
    let mut twin: HashMap<Vec<u8>, Vec<u8>> = HashMap::new();
    for e in &w.entries {
        let Some(&pg) = have.get(&*e.name) else { continue };
        if !is_engine(&e.name.to_ascii_lowercase()) {
            continue;
        }
        let (xd, pd) = (main_draws(w, e.guid), main_draws(db, pg));
        for (f, xl) in &xd {
            let mut pcs = pd.iter().filter(|(pf, _)| pf == f);
            if let (Some((_, pl)), None) = (pcs.next(), pcs.next())
                && xd.iter().filter(|(xf, _)| xf == f).count() == 1
            {
                twin.entry(xl.clone()).or_insert_with(|| pl.clone());
            }
        }
    }
    let pc_of = |xl: &[u8]| -> Option<Vec<u8>> {
        twin.get(xl).cloned().or_else(|| {
            let s = swap_guid(xl);
            pc_layouts.contains(s.as_slice()).then_some(s)
        })
    };
    // the database's engine entries by their main-pass draws: a terrain's own entry first (DICE's level water /
    // cache), then the database's order
    let mut order: Vec<&Named<'_>> = db
        .entries
        .iter()
        .filter(|e| {
            let low = e.name.to_ascii_lowercase();
            is_engine(&low)
                && !low
                    .windows(PATCHES.len())
                    .any(|x| x.eq_ignore_ascii_case(PATCHES.as_bytes()))
                && !low
                    .windows(UGMASK.len())
                    .any(|x| x.eq_ignore_ascii_case(UGMASK.as_bytes()))
        })
        .collect();
    order.sort_by_key(|e| !e.name.to_ascii_lowercase().starts_with(b"terrains/"));
    let mut by_draws: BTreeMap<Draws, Vec<u8>> = BTreeMap::new();
    for e in order {
        let d = main_draws(db, e.guid);
        if !d.is_empty() {
            by_draws.entry(d).or_insert_with(|| e.name.to_vec());
        }
    }
    missing
        .into_iter()
        .map(|e| {
            let want: Option<Draws> = main_draws(w, e.guid)
                .into_iter()
                .map(|(f, xl)| pc_of(&xl).map(|pl| (f, pl)))
                .collect();
            let t = want.filter(|s| !s.is_empty()).and_then(|s| by_draws.get(&s).cloned());
            (e.name.to_vec(), t)
        })
        .collect()
}

/// [`system_template_choice`]'s entries cloned under their own names from their templates (textures role for role);
/// the source's programs are then translated over the clones like every engine entry ([`build`]'s systems pass).
/// Returns (entry, template) for each clone and the entries no DICE entry draws the same way (left out).
///
/// # Errors
/// The merged database does not parse back.
#[allow(clippy::type_complexity)]
fn system_templates<'a>(
    store: &'a ArenaStore,
    db: &mut ShaderDb<'a>,
    kind: &Kind,
    w: &ShaderDb<'_>,
    engine: &BTreeSet<Vec<u8>>,
    dx: u32,
) -> Res<(Vec<(Vec<u8>, Vec<u8>)>, Vec<Vec<u8>>)> {
    let choice = system_template_choice(db, w, engine);
    if choice.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let dtex = entry_textures(db);
    let wtex = entry_textures(w);
    let mut m = Merger::new(db.clone(), kind.clone(), Vec::new(), false).map_err(|e| e.to_string())?;
    let st: &dyn Store<'_> = &store;
    let (mut cloned, mut none) = (Vec::new(), Vec::new());
    for (name, t) in choice {
        match t {
            Some(t) => {
                clone_template(&mut m, st, &t, &name, &dtex, &wtex, "rx_bc1_system_tpl");
                cloned.push((name, t));
            }
            None => none.push(name),
        }
    }
    let bytes = m.finish().map_err(|e| e.to_string())?;
    *db =
        shaderdb::parse((&store).keep(&bytes), parse_kind(dx), false).map_err(|e| format!("system templates: {e}"))?;
    Ok((cloned, none))
}

/// `to_latin` for callers naming entries by `&str`.
#[must_use]
pub fn name_bytes(s: &str) -> Vec<u8> {
    to_latin(s)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "the tests' own fixtures")]
mod tests {
    use super::*;

    #[test]
    fn a_console_layout_as_the_mesh_converter_writes_it() {
        let mut b = vec![0u8; 73];
        b[..4].copy_from_slice(&[0x02, 0, 0, 0]);
        b[4..8].copy_from_slice(&[0x2B, 3, 12, 0]);
        b[8..12].copy_from_slice(&[0x04, 13, 0, 1]);
        b[64] = 3;
        b[69] = 16;
        let pc = pc_layout(&b, Variant::Own);
        assert_eq!(&pc[..12], &[0x02, 0, 0, 0, 0x08, 3, 8, 0, 0x04, 13, 0, 1]);
        assert_eq!(pc[69], 16);
        let s0 = pc_layout(&b, Variant::Stream0);
        assert_eq!(s0[64], 2);
        assert_eq!(&s0[65..70], &[0, 255, 255, 255, 16]);
    }

    /// The shader build draws a part with the layout the mesh converter writes its vertices in (round UG-LAYOUT): an
    /// undergrowth vertex of 20 bytes is 32, the Xbox-only stream-2 element is gone, the float twin's instance stream
    /// is three float4s.
    #[test]
    fn undergrowth_parts_take_the_mesh_converters_layout() {
        let mut b = vec![0u8; 73];
        let els: [[u8; 4]; 7] = [
            [0x08, 1, 0, 0],
            [0x2B, 4, 8, 0],
            [0x06, 0, 12, 0],
            [0x20, 0, 0, 2],
            [0x08, 8, 0, 1],
            [0x08, 9, 8, 1],
            [0x08, 10, 16, 1],
        ];
        for (i, e) in els.iter().enumerate() {
            b[4 * i..4 * i + 4].copy_from_slice(e);
        }
        b[64] = 7;
        b[65..73].copy_from_slice(&[0, 1, 2, 0xFF, 16, 24, 4, 0]);
        let own = pc_layout(&b, Variant::Own);
        assert_eq!(own, x360_frostbite::bfbc1::build_pc_layout_body(&b).unwrap());
        assert_eq!((own[64], &own[65..73]), (6, &[0, 1, 0xFF, 0xFF, 32, 24, 0, 0][..]));
        let float = pc_layout(&b, Variant::Float);
        assert_eq!(&float[12..24], &[0x04, 8, 0, 1, 0x04, 9, 16, 1, 0x04, 10, 32, 1]);
        assert_eq!(float[70], 48);
        let s0 = pc_layout(&b, Variant::Stream0);
        assert_eq!((s0[64], s0[69]), (3, 32));
    }

    /// BC1-RENDER-1: each console part drawn only on `Standard` gets a `StreamInstancingFloat` twin (DICE's rule);
    /// a stem the console already draws instanced (its twins come from the half rows) and a part with no console
    /// layout get none.
    #[test]
    fn standard_parts_get_a_float_twin() {
        let (l1, l2, missing) = ([1u8; 16], [2u8; 16], [9u8; 16]);
        let named = |n: &'static str, g: &'static [u8]| Named {
            name: std::borrow::Cow::Borrowed(n.as_bytes()),
            guid: g,
        };
        let l1s: &'static [u8] = Box::leak(Box::new(l1));
        let l2s: &'static [u8] = Box::leak(Box::new(l2));
        let ms: &'static [u8] = Box::leak(Box::new(missing));
        let parts = vec![
            named("Objects/A/A_Mesh_lod0/a_wood/Standard", l1s),
            named("Objects/A/A_Mesh_lod0/a_wood_ZOnly/Standard", l1s),
            named("Objects/B/B_Mesh_lod0/grass/Standard", l2s),
            named("Objects/B/B_Mesh_lod0/grass/StreamInstancingHalf", l2s),
            named("Objects/C/C_Mesh_lod0/c/Standard", ms),
            named("Levels/L/UI/minimap/minimap_Mesh0-0_lod0/t0/Standard", l1s),
        ];
        let body1 = [7u8; 73];
        let body2 = [8u8; 73];
        let mut layouts: HashMap<&[u8], &[u8]> = HashMap::new();
        layouts.insert(l1s, &body1);
        layouts.insert(l2s, &body2);
        let got: Vec<(String, u8)> = standard_float_twins(&parts, &layouts)
            .into_iter()
            .map(|(n, b)| (latin(&n), b[0]))
            .collect();
        assert_eq!(
            got,
            vec![
                ("Objects/A/A_Mesh_lod0/a_wood/StreamInstancingFloat".to_owned(), 7),
                ("Objects/A/A_Mesh_lod0/a_wood_ZOnly/StreamInstancingFloat".to_owned(), 7),
                (
                    "Levels/L/UI/minimap/minimap_Mesh0-0_lod0/t0/StreamInstancingFloat".to_owned(),
                    7
                ),
            ]
        );
    }

    /// BC1-RENDER-1: a scene subset keeps the part names of the meshes its entries draw, the 3D minimap's too
    /// (whose entry names [`mesh_of`] cannot split), and no other mesh's.
    #[test]
    fn a_scene_keeps_its_own_part_meshes() {
        let g: &[u8] = b"0123456789abcdef";
        let named = |n: &'static str| Named {
            name: std::borrow::Cow::Borrowed(n.as_bytes()),
            guid: g,
        };
        let db = ShaderDb {
            parts: vec![
                named("Levels/L/UI/minimap/minimap_Mesh0-0_lod0/testMinimapTerrainMesh0_0/Standard"),
                named("Levels/L/UI/minimap/combatArea_Mesh_lod0/minimap_combatArea0/Standard"),
                named("Objects/Other/Other_Mesh_lod0/p/Standard"),
            ],
            ..ShaderDb::default()
        };
        let names: BTreeSet<Vec<u8>> = [
            b"Levels/L/UI/minimap/minimap_Mesh0-0/Terrains/MP_L/Shaders/minimap_L".to_vec(),
            b"Levels/L/UI/minimap/combatArea_Mesh/Systems/UI/Shaders/Minimap_combat_area_1".to_vec(),
        ]
        .into_iter()
        .collect();
        assert!(!mesh_of(names.first().unwrap()).ends_with(b"minimap_mesh0-0"));
        let got: Vec<String> = scene_part_meshes(&db, &names).into_iter().collect();
        assert_eq!(
            got,
            vec![
                "levels/l/ui/minimap/combatarea_mesh".to_owned(),
                "levels/l/ui/minimap/minimap_mesh0-0".to_owned()
            ]
        );
    }

    #[test]
    fn part_meshes_drop_the_lod() {
        assert_eq!(
            part_base_mesh("Objects/A/A_Mesh_lod0/part1/Standard"),
            "objects/a/a_mesh"
        );
        assert_eq!(part_base_mesh("Objects/A/A_Mesh/part1/Standard"), "objects/a/a_mesh");
    }

    #[test]
    fn scr5a_material_map_matches_multi_material_ported_meshes() {
        let w = ShaderDb {
            entries: vec![
                Named {
                    name: std::borrow::Cow::Borrowed(b"Objects/Undergrowth/Bush_Mesh/Beach_grass_01"),
                    guid: b"1111111111111111",
                },
                Named {
                    name: std::borrow::Cow::Borrowed(b"Objects/Undergrowth/Bush_Mesh/Smallplant_01"),
                    guid: b"2222222222222222",
                },
            ],
            ..ShaderDb::default()
        };
        let db = ShaderDb {
            entries: vec![
                Named {
                    name: std::borrow::Cow::Borrowed(b"Objects/Undergrowth/Bush_Mesh/mp04_grass"),
                    guid: b"3333333333333333",
                },
                Named {
                    name: std::borrow::Cow::Borrowed(b"Objects/Undergrowth/Bush_Mesh/smalleaf"),
                    guid: b"4444444444444444",
                },
            ],
            parts: vec![Named {
                name: std::borrow::Cow::Borrowed(b"Objects/Undergrowth/Bush_Mesh_lod0/p0/Standard"),
                guid: b"5555555555555555",
            }],
            ..ShaderDb::default()
        };
        // 1-to-1 matcher skips the 2-material mesh
        assert_eq!(mesh_material_pairs(&w, &db).len(), 0);

        let mut map = HashMap::new();
        map.insert(b"mp04_grass".to_vec(), b"Beach_grass_01".to_vec());
        map.insert(b"smalleaf".to_vec(), b"Smallplant_01".to_vec());
        let paired = mesh_material_pairs_with_map(&w, &db, &map);
        assert_eq!(paired.len(), 2);
        assert_eq!(paired[0].1, b"Objects/Undergrowth/Bush_Mesh/Beach_grass_01");
        assert_eq!(paired[1].1, b"Objects/Undergrowth/Bush_Mesh/Smallplant_01");
    }

    /// A program key of a main pass (key byte 0x30 = 0) or a shadow pass (5) on a fragment and a vertex layout.
    fn key(frag: [u8; 16], layout: [u8; 16], pass: u8) -> Vec<u8> {
        let mut k = vec![0u8; 0x40];
        k[16..32].copy_from_slice(&frag);
        k[32..48].copy_from_slice(&layout);
        k[0x30] = pass;
        k
    }

    /// RX-BC1-2: a terrain's water and undergrowth cache the base lacks take DICE's own entry drawn the same way as
    /// their template: the water through the console water layout's PC twin (read from `Shaders/WaterOcean`, which
    /// both have), the cache through its layout GUID in PC byte order; a terrain's own entry is preferred over a
    /// shared one, and an entry no DICE entry draws the same way has none.
    #[test]
    fn rx_bc1_2_system_entries_take_the_entry_drawn_the_same_way() {
        let (zero, ocean_f, gen_f) = ([0u8; 16], [1u8; 16], [2u8; 16]);
        let (x_water, pc_water) = ([0x9e; 16], [0xfc; 16]);
        let pc_cache: [u8; 16] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let x_cache: [u8; 16] = swap_guid(&pc_cache).try_into().unwrap();
        let other: [u8; 16] = [0x77; 16];
        let gids: Vec<[u8; 16]> = (0..8u8).map(|i| [0xa0 + i; 16]).collect();
        let layout = |g: [u8; 16]| -> Vec<u8> { [g.as_slice(), &[0u8; 73]].concat() };
        let keys_pc = [
            key(ocean_f, pc_water, 0),
            key(zero, pc_water, 0),
            key(zero, pc_water, 5),
            key(gen_f, pc_cache, 0),
        ];
        let keys_x = [
            key(ocean_f, x_water, 0),
            key(zero, x_water, 0),
            key(gen_f, x_cache, 0),
            key(zero, other, 0),
        ];
        let lay_pc = [layout(pc_water), layout(pc_cache)];
        fn named<'a>(n: &'a str, g: &'a [u8]) -> Named<'a> {
            Named {
                name: std::borrow::Cow::Borrowed(n.as_bytes()),
                guid: g,
            }
        }
        let g: Vec<&[u8]> = gids.iter().map(<[u8; 16]>::as_slice).collect();
        let frags_pc = [
            named("Systems/Water/WaterOceanFragment", &[1u8; 16]),
            named("Systems/Terrain/Fragment/Generate2d", &[2u8; 16]),
        ];
        let db = ShaderDb {
            keys: keys_pc.iter().map(Vec::as_slice).collect(),
            layouts: lay_pc.iter().map(Vec::as_slice).collect(),
            fragments: frags_pc.to_vec(),
            entries: vec![
                named("Shaders/WaterOcean", g[0]),
                named("Shaders/WaterLakeOutlet", g[1]),
                named("Terrains/MP_012/Shaders/MP12_Water", g[2]),
                named("Terrains/MP_012/Shaders/MP12_UGcache", g[3]),
            ],
            groups: vec![(g[0], vec![0]), (g[1], vec![1, 2]), (g[2], vec![1]), (g[3], vec![3])],
            ..ShaderDb::default()
        };
        let w = ShaderDb {
            big_endian: true,
            keys: keys_x.iter().map(Vec::as_slice).collect(),
            fragments: frags_pc.to_vec(),
            entries: vec![
                named("Shaders/WaterOcean", g[4]),
                named("Terrains/MP_Harbour/Shaders/Harbor_Waterlake", g[5]),
                named("Terrains/MP_Harbour/Shaders/MP_Harbor__UgCashe", g[6]),
                named("Shaders/Unknown", g[7]),
            ],
            groups: vec![(g[4], vec![0]), (g[5], vec![1]), (g[6], vec![2]), (g[7], vec![3])],
            ..ShaderDb::default()
        };
        let engine: BTreeSet<Vec<u8>> = w.entries.iter().map(|e| e.name.to_vec()).collect();
        let got = system_template_choice(&db, &w, &engine);
        let got: Vec<(String, Option<String>)> = got.iter().map(|(n, t)| (latin(n), t.as_deref().map(latin))).collect();
        assert_eq!(
            got,
            vec![
                (
                    "Terrains/MP_Harbour/Shaders/Harbor_Waterlake".to_owned(),
                    Some("Terrains/MP_012/Shaders/MP12_Water".to_owned())
                ),
                (
                    "Terrains/MP_Harbour/Shaders/MP_Harbor__UgCashe".to_owned(),
                    Some("Terrains/MP_012/Shaders/MP12_UGcache".to_owned())
                ),
                ("Shaders/Unknown".to_owned(), None),
            ]
        );
    }
}
