//! `scopes.py`'s cut of a BF1943 rifle's scope (the part `attachments.py` reads): BF1943's rifle meshes decoded
//! from its Xbox 360 copy (`scopes.Rifle`), a part's connected pieces (`pieces`), which triangles are the scope's
//! (`scope_mask`), and the k98's scope placed for BFBC2's Garand / Type 5 (`scope_geo`).

#![allow(
    clippy::indexing_slicing,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::cast_precision_loss,
    clippy::needless_range_loop,
    clippy::float_cmp,
    clippy::too_many_arguments,
    clippy::manual_midpoint,
    clippy::doc_markdown,
    clippy::map_unwrap_or,
    clippy::must_use_candidate,
    clippy::type_complexity,
    clippy::chunks_exact_to_as_chunks,
    clippy::items_after_statements,
    clippy::implicit_hasher,
    clippy::redundant_closure_for_method_calls,
    reason = "the Python reference's names, indexes (checked by its shapes) and float arithmetic (midpoints written out as it computes them), kept for review against it"
)]

use std::collections::HashMap;

use std::path::Path;

use x360_frostbite::effectport;
use x360_frostbite::meshconv::{self, Array, Values, Which};
use x360_frostbite::meshdata::{self, Kind};
use x360_frostbite::shapes;
use x360_frostbite::skinmesh::{self, SkinnedLod};

use super::geo::{self, Geo};
use super::{Ctx, Out, Src, fail};
use crate::Bf1943Error;

const B: &str = "Objects/Weapons/Handheld/Beach";
/// The k98's mesh and its scope band (z0, z1, y0, y1).
pub const K98: (&str, [f64; 4]) = (
    "Objects/Weapons/Handheld/Beach/K98/K98_Mesh",
    [0.24, 0.565, 1.22, 1.245],
);
/// The Springfield's.
pub const SPRINGFIELD: (&str, [f64; 4]) = (
    "Objects/Weapons/Handheld/Beach/US_Springfield1903/Springfield_Mesh",
    [0.22, 0.92, 1.222, 1.245],
);
/// BF1943's lens part (`GLASS`, `LENS_PART`).
pub const GLASS: &str = "jntWpn_1_Weapon_Glass";
/// The k98's scope on the Garand / Type 5: forward of the rear sight, down onto the receiver.
pub const SCOPE_SHIFT: [f64; 3] = [0.0, -0.017, 0.06];

/// One decoded part: name, positions, triangles, normals (three columns).
#[derive(Debug, Clone)]
pub struct DPart {
    /// Its name.
    pub name: String,
    /// Positions.
    pub pos: Vec<[f64; 3]>,
    /// Triangles.
    pub tris: Vec<[i64; 3]>,
    /// Normals' first three columns.
    pub nrm: Vec<[f64; 3]>,
    /// Texture coordinates.
    pub uv: Vec<[f64; 2]>,
}

fn array<'a>(d: &'a [Array], key: &str) -> Option<&'a Array> {
    d.iter().find(|a| a.key == key)
}

fn rows_f64(a: Option<&Array>, want: usize) -> Vec<Vec<f64>> {
    let Some(a) = a else { return Vec::new() };
    let vals: Vec<f64> = match &a.data {
        Values::F32(v) => v.iter().map(|&x| f64::from(x)).collect(),
        Values::U8(v) => v.iter().map(|&x| f64::from(x)).collect(),
        Values::I64(v) => v.iter().map(|&x| x as f64).collect(),
    };
    vals.chunks(a.cols.max(1))
        .map(|c| c.iter().take(want).copied().collect())
        .collect()
}

/// `cmesh.decode(b, layout, part, big)` as doubles: (positions, normals[:, :3], uvs, indices).
///
/// # Errors
/// A part the decoder refuses.
pub fn decode(b: &[u8], layout: &[u8], part: &str, big: bool) -> Result<DPart, Bf1943Error> {
    let d = meshconv::decode(b, layout, Which::Name(&latin1(part)), big)
        .map_err(|e| Bf1943Error::Pipeline(format!("{part}: decode: {e:?}")))?;
    let three = |v: Vec<Vec<f64>>| -> Vec<[f64; 3]> {
        v.into_iter()
            .map(|r| {
                [
                    r.first().copied().unwrap_or(0.0),
                    r.get(1).copied().unwrap_or(0.0),
                    r.get(2).copied().unwrap_or(0.0),
                ]
            })
            .collect()
    };
    let pos = three(rows_f64(array(&d, "positions"), 3));
    let nrm = three(rows_f64(array(&d, "normals"), 3));
    let uv = rows_f64(array(&d, "uvs"), 2)
        .into_iter()
        .map(|r| [r.first().copied().unwrap_or(0.0), r.get(1).copied().unwrap_or(0.0)])
        .collect();
    let tris = match array(&d, "indices").map(|a| &a.data) {
        Some(Values::I64(v)) => v.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
        _ => return fail(format!("{part}: no indices")),
    };
    Ok(DPart {
        name: part.to_owned(),
        pos,
        tris,
        nrm,
        uv,
    })
}

fn latin1(s: &str) -> Vec<u8> {
    s.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect()
}

/// BF1943's part layouts from its first level shader database (`next(k ... Dx9ShaderDatabase ... levels/)`).
///
/// # Errors
/// No such database, or one that does not read.
pub fn console_layouts(src: &Src) -> Result<HashMap<String, Vec<u8>>, Bf1943Error> {
    let Some(db) = src.first_where(&|k, t| t == "Dx9ShaderDatabase" && k.starts_with("levels/"))? else {
        return fail("BF1943: no level shader database");
    };
    let mut out = HashMap::new();
    for (n, rec) in meshconv::console_layouts(&src.data(&db)?) {
        // a dict built in order: the last record of a name wins
        out.insert(n.iter().map(|&c| char::from(c)).collect::<String>(), rec);
    }
    Ok(out)
}

/// `scopes.Rifle`: a BF1943 rifle mesh's LODs, decoded part by part (big-endian).
pub struct Rifle<'a> {
    /// The source.
    pub src: &'a Src,
    layouts: &'a HashMap<String, Vec<u8>>,
    /// The mesh's name.
    pub mesh: String,
}

impl<'a> Rifle<'a> {
    /// The rifle `mesh` of the source.
    #[must_use]
    pub fn new(src: &'a Src, layouts: &'a HashMap<String, Vec<u8>>, mesh: &str) -> Self {
        Self {
            src,
            layouts,
            mesh: mesh.to_owned(),
        }
    }

    /// `parts(lod)`: each part decoded, in the file's order.
    ///
    /// # Errors
    /// A LOD or layout missing, a part that does not decode.
    pub fn parts(&self, lod: usize) -> Result<Vec<DPart>, Bf1943Error> {
        let b = self
            .src
            .data(&format!("{}_lod{lod}_data.res", self.mesh).to_lowercase())?;
        let m = meshdata::parse_mesh(&b, true).map_err(|e| Bf1943Error::Pipeline(format!("{}: {e:?}", self.mesh)))?;
        let mut out = Vec::new();
        for q in &m.parts {
            let name: String = q.name.iter().map(|&c| char::from(c)).collect();
            let key = format!("{}_lod{lod}/{name}/standard", self.mesh).to_lowercase();
            let Some(lay) = self.layouts.get(&key) else {
                return fail(format!("KeyError: '{key}'"));
            };
            out.push(decode(&b, lay, &name, true)?);
        }
        Ok(out)
    }
}

fn key4(v: [f64; 3]) -> [u64; 3] {
    // np.round(v, 4) as a dict key: -0.0 and 0.0 are one key
    v.map(|x| {
        let r = geo::round4(x);
        if r == 0.0 { 0 } else { r.to_bits() }
    })
}

/// `pieces(pos, tris)`: a part's connected pieces (triangle indices), largest first, vertices joined by position.
#[must_use]
pub fn pieces(pos: &[[f64; 3]], tris: &[[i64; 3]]) -> Vec<Vec<usize>> {
    let mut key: HashMap<[u64; 3], usize> = HashMap::new();
    let canon: Vec<usize> = pos
        .iter()
        .enumerate()
        .map(|(i, v)| *key.entry(key4(*v)).or_insert(i))
        .collect();
    let mut up: Vec<usize> = (0..pos.len()).collect();
    fn find(up: &mut [usize], mut x: usize) -> usize {
        while up[x] != x {
            up[x] = up[up[x]];
            x = up[x];
        }
        x
    }
    let ct = |t: &[i64; 3]| t.map(|i| canon[usize::try_from(i).unwrap_or(0)]);
    for t in tris {
        let [a, b, c] = ct(t);
        for u in [b, c] {
            let (ra, ru) = (find(&mut up, a), find(&mut up, u));
            if ra != ru {
                up[ru] = ra;
            }
        }
    }
    let mut order: Vec<usize> = Vec::new();
    let mut out: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, t) in tris.iter().enumerate() {
        let r = find(&mut up, ct(t)[0]);
        out.entry(r)
            .or_insert_with(|| {
                order.push(r);
                Vec::new()
            })
            .push(i);
    }
    let mut v: Vec<Vec<usize>> = order.into_iter().filter_map(|r| out.remove(&r)).collect();
    v.sort_by_key(|p| std::cmp::Reverse(p.len()));
    v
}

/// `scope_mask(name, pos, tris, band)`: which of a part's triangles are the scope's.
#[must_use]
pub fn scope_mask(name: &str, pos: &[[f64; 3]], tris: &[[i64; 3]], band: [f64; 4]) -> Vec<bool> {
    if name == GLASS {
        return vec![true; tris.len()];
    }
    let [z0, z1, y0, y1] = band;
    let mut mask = vec![false; tris.len()];
    let at = |i: i64| pos[usize::try_from(i).unwrap_or(0)];
    for piece in pieces(pos, tris) {
        let vs: Vec<[f64; 3]> = piece.iter().flat_map(|&t| tris[t].map(at)).collect();
        let ymin = vs.iter().map(|v| v[1]).fold(f64::INFINITY, f64::min);
        let zmin = vs.iter().map(|v| v[2]).fold(f64::INFINITY, f64::min);
        let zmax = vs.iter().map(|v| v[2]).fold(f64::NEG_INFINITY, f64::max);
        if ymin >= y0 && zmin >= z0 && zmax <= z1 {
            for &t in &piece {
                mask[t] = true;
            }
        }
    }
    for (k, t) in tris.iter().enumerate() {
        let v = t.map(at);
        let mid = ((v[0][2] + v[1][2]) + v[2][2]) / 3.0;
        let ymin = v[0][1].min(v[1][1]).min(v[2][1]);
        mask[k] |= ymin >= y1 && mid >= z0 && mid <= z1;
    }
    mask
}

/// Which part of the scope `scope_geo` gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which3 {
    /// All of it.
    All,
    /// All but the lenses.
    Body,
    /// The lenses.
    Lens,
}

/// `scope_geo(src, rect, bone, part)`: the k98's scope (LOD 0) placed for BFBC2's Garand / Type 5, drawn with the
/// texture area `rect`.
///
/// # Errors
/// The k98 missing, or no lens part in its scope band.
pub fn scope_geo(
    src: &Src,
    layouts: &HashMap<String, Vec<u8>>,
    rect: [f64; 4],
    bone: i64,
    part: Which3,
) -> Result<Geo, Bf1943Error> {
    let (mesh, band) = K98;
    let r = Rifle::new(src, layouts, mesh);
    let mut ps: Vec<(bool, Geo)> = Vec::new();
    for d in r.parts(0)? {
        if d.name.ends_with("_ZOnly") {
            continue;
        }
        let mask = scope_mask(&d.name, &d.pos, &d.tris, band);
        if !mask.iter().any(|&m| m) {
            continue;
        }
        let t: Vec<[i64; 3]> = d.tris.iter().zip(&mask).filter(|(_, m)| **m).map(|(t, _)| *t).collect();
        let mut used: Vec<i64> = t.iter().flatten().copied().collect();
        used.sort_unstable();
        used.dedup();
        let mut remap = vec![-1i64; d.pos.len()];
        for (k, &u) in used.iter().enumerate() {
            remap[usize::try_from(u).unwrap_or(0)] = k as i64;
        }
        let ix = |u: i64| usize::try_from(u).unwrap_or(0);
        let pos: Vec<[f64; 3]> = used
            .iter()
            .map(|&u| {
                let p = d.pos[ix(u)];
                [p[0] + SCOPE_SHIFT[0], p[1] + SCOPE_SHIFT[1], p[2] + SCOPE_SHIFT[2]]
            })
            .collect();
        let nrm: Vec<[f64; 3]> = used.iter().map(|&u| d.nrm[ix(u)]).collect();
        let n = used.len();
        let tris: Vec<[i64; 3]> = t.iter().map(|tr| tr.map(|i| remap[ix(i)])).collect();
        ps.push((d.name == GLASS, geo::new(pos, nrm, vec![[0.0; 2]; n], tris, bone)));
    }
    if !ps.iter().any(|(l, _)| *l) {
        return fail(format!("{mesh}: no {GLASS} part in the scope band"));
    }
    let whole = geo::sum(ps.iter().map(|(_, g)| g));
    let lo: [f64; 3] = std::array::from_fn(|c| whole.pos.iter().map(|p| p[c]).fold(f64::INFINITY, f64::min));
    let hi: [f64; 3] = std::array::from_fn(|c| whole.pos.iter().map(|p| p[c]).fold(f64::NEG_INFINITY, f64::max));
    let mut g = geo::sum(
        ps.iter()
            .filter(|(lens, _)| part == Which3::All || (part == Which3::Lens) == *lens)
            .map(|(_, g)| g),
    );
    let [u0, v0, u1, v1] = rect;
    g.uv = g
        .pos
        .iter()
        .zip(&g.nrm)
        .map(|(p, n)| {
            if n[2].abs() > 0.8 {
                [(u0 + u1) / 2.0, (v0 + v1) / 2.0]
            } else {
                [
                    u0 + (p[2] - lo[2]) / (hi[2] - lo[2]) * (u1 - u0),
                    v0 + (p[1] - lo[1]) / (hi[1] - lo[1]) * (v1 - v0),
                ]
            }
        })
        .collect();
    Ok(g)
}

// ------------------------------------------------------------------------------------------------ the meshes

/// `RIFLES`: (BF1943 mesh, scope band, the unscoped mesh's name).
pub const RIFLES: [(&str, &str, [f64; 4], &str); 2] = [
    (
        "springfield",
        SPRINGFIELD.0,
        SPRINGFIELD.1,
        "Objects/Weapons/Handheld/Beach/US_Springfield1903_Iron/Springfield_Iron_Mesh",
    ),
    (
        "k98",
        K98.0,
        K98.1,
        "Objects/Weapons/Handheld/Beach/K98_Iron/K98_Iron_Mesh",
    ),
];

/// `scopes.Ported`: BFBC2's partitions with `bf1943_weapons`' ported ones (the `bf1943` root) in front, by name in
/// any case.
pub struct Ported<'a> {
    files: HashMap<String, Vec<u8>>,
    ctx: &'a Ctx<'a>,
}

impl<'a> Ported<'a> {
    /// The root folder `dir` (the WW2 build folder's `bf1943`) over the game copy.
    ///
    /// # Errors
    /// A file of the root that does not read.
    pub fn new(ctx: &'a Ctx<'a>, dir: &Path) -> Result<Self, Bf1943Error> {
        let mut files = HashMap::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if let Ok(rel) = p.strip_prefix(dir) {
                    let data = std::fs::read(&p).map_err(|e| Bf1943Error::Pipeline(format!("{}: {e}", p.display())))?;
                    files.insert(rel.to_string_lossy().replace('\\', "/").to_lowercase(), data);
                }
            }
        }
        Ok(Self { files, ctx })
    }

    /// The root as `bf1943_weapons` made it in this run (`families::weapons::build_all`'s files) over the game copy.
    #[must_use]
    pub fn of_files(ctx: &'a Ctx<'a>, root: &std::collections::BTreeMap<String, Vec<u8>>) -> Self {
        let files = root.iter().map(|(k, v)| (k.to_lowercase(), v.clone())).collect();
        Self { files, ctx }
    }

    /// `read(name)`.
    ///
    /// # Errors
    /// Neither has it.
    pub fn read(&self, name: &str) -> Result<Vec<u8>, Bf1943Error> {
        match self.files.get(&name.to_lowercase()) {
            Some(d) => Ok(d.clone()),
            None => self.ctx.stock(name),
        }
    }
}

fn lod_count(src: &Src, mesh: &str) -> usize {
    let pre = format!("{mesh}_lod").to_lowercase();
    effectport::Source::keys(src)
        .iter()
        .filter(|k| k.starts_with(&pre) && k.ends_with("_data.res"))
        .count()
}

/// `unscoped(rifle, band, ported, new)`: the ported LOD files with the scope's triangles made degenerate, and the
/// count cut per LOD.
///
/// # Errors
/// A ported LOD missing, or its parts not in BF1943's order.
pub fn unscoped(rifle: &Rifle<'_>, band: [f64; 4], p: &Ported<'_>) -> Result<(Vec<Vec<u8>>, Vec<usize>), Bf1943Error> {
    let (mut out, mut counts) = (Vec::new(), Vec::new());
    for lod in 0..lod_count(rifle.src, &rifle.mesh) {
        let mut b = p.read(&format!("{}_lod{lod}_data.res", rifle.mesh))?;
        let m = meshdata::parse_mesh(&b, false).map_err(|e| Bf1943Error::Pipeline(format!("{}: {e:?}", rifle.mesh)))?;
        let isz = if m.sizes[2] != 0 { 4 } else { 2 };
        let mut cut = 0;
        let parts = rifle.parts(lod)?;
        for (q, d) in m.parts.iter().zip(&parts) {
            let qn: String = q.name.iter().map(|&c| char::from(c)).collect();
            if qn != d.name {
                return fail(format!(
                    "{} LOD {lod}: the ported parts are not in BF1943's order",
                    rifle.mesh
                ));
            }
            let base = d.name.strip_suffix("_ZOnly").unwrap_or(&d.name);
            let mask = scope_mask(base, &d.pos, &d.tris, band);
            let at = m.data + m.sizes[0] as usize + q.counts[2] as usize * isz;
            for (t, &on) in mask.iter().enumerate().take(q.counts[0] as usize) {
                if !on {
                    continue;
                }
                let r = at + t * 3 * isz;
                let first = b[r..r + isz].to_vec();
                b[r + isz..r + 2 * isz].copy_from_slice(&first);
                b[r + 2 * isz..r + 3 * isz].copy_from_slice(&first);
                cut += 1;
            }
        }
        counts.push(cut);
        out.push(b);
    }
    Ok((out, counts))
}

/// `mesh_asset(P, stock, new)`: the unscoped mesh's partition and mesh set (the ported ones under the new name).
///
/// # Errors
/// A partition or mesh set missing or refused.
pub fn mesh_asset(p: &Ported<'_>, stock: &str, new: &str, out: &mut Out) -> Result<(), Bf1943Error> {
    let (bp, set_mesh, set_guid) = super::attachments::blueprint(&|n| p.read(n), new, stock)?;
    out.write(&format!("{new}.dbx"), bp);
    let mut ms = meshdata::parse_set(&p.read(&format!("{stock}.res"))?, Kind::Skinned, false, None)
        .map_err(|e| Bf1943Error::Pipeline(format!("{stock}: {e:?}")))?;
    let name = latin1(&format!("{set_mesh}/{set_guid}"));
    for l in &mut ms.lods {
        l.sets = l.sets.iter().map(|(_, sh)| (name.clone(), sh.clone())).collect();
    }
    out.write(
        &format!("{new}.res"),
        meshdata::write_set(&ms, Kind::Skinned).map_err(|e| Bf1943Error::Pipeline(format!("{new}: {e:?}")))?,
    );
    Ok(())
}

fn springfield_bayonet() -> Result<Geo, Bf1943Error> {
    use super::attachments::{BORE, bayonet};
    let lift = (BORE[1] - 0.0073 - 0.002) - 1.163;
    let (steel, walnut, dark) = (
        [0.505, 0.03, 0.635, 0.11],
        [0.30, 0.74, 0.47, 0.88],
        [0.53, 0.80, 0.57, 0.92],
    );
    bayonet(
        steel,
        [0.505, 0.06, 0.635, 0.08],
        walnut,
        [0.30, 0.86, 0.47, 0.88],
        dark,
        dark,
        [0.0, 1.2146],
        1.119,
        lift,
        true,
    )
}

fn s84_98() -> Geo {
    use super::attachments::{RIFLE, m1905_grip};
    let (wood, blade_r, dark) = (
        [0.27, 0.40, 0.47, 0.56],
        [0.795, 0.425, 0.87, 0.50],
        [0.33, 0.03, 0.39, 0.17],
    );
    let (z_pom, z_guard) = (1.040, 1.040 + 0.127);
    let (y1, y0) = (1.189, 1.189 - 0.026);
    let tip = z_guard + 0.006 + 0.252;
    let (spine, edge) = (y1 - 0.002, y1 - 0.024);
    let blade = [
        [z_guard + 0.006, spine],
        [tip - 0.035, spine],
        [tip, spine - 0.008],
        [tip - 0.030, edge + 0.004],
        [tip - 0.080, edge],
        [z_guard + 0.006, edge],
    ];
    let thick = |_z: f64, y: f64| 0.0005 + 0.0021 * (y - edge) / (spine - edge);
    let mut g = shapes::extrude(
        &blade,
        thick,
        blade_r,
        [z_guard + 0.006, spine, tip, edge],
        dark,
        true,
        0.0,
    );
    let guard = [
        [-0.0065, y1 + 0.001],
        [0.0065, y1 + 0.001],
        [0.0065, edge - 0.008],
        [-0.0065, edge - 0.008],
    ];
    g = geo::add(
        &g,
        &shapes::extrude(
            &guard,
            |_, _| 0.003,
            dark,
            [-0.0065, y1, 0.0065, edge - 0.008],
            dark,
            false,
            z_guard + 0.003,
        ),
    );
    g = geo::add(
        &g,
        &m1905_grip(z_pom, z_guard, y0, y1, wood, [0.27, 0.53, 0.47, 0.56], dark),
    );
    geo::with_bone(&geo::fix_winding(&g), RIFLE)
}

/// `bayonet_mesh(src, ix, key)`: a bayonet rifle's LODs, mesh set and partition - the unscoped mesh with the
/// bayonet added to its main part and the depth-only twin in every LOD.
///
/// # Errors
/// The ported work report or a layout missing, an edit refused.
pub fn bayonet_mesh(
    ctx: &Ctx<'_>,
    layouts: &HashMap<String, Vec<u8>>,
    p: &Ported<'_>,
    key: &str,
    out: &mut Out,
) -> Result<(), Bf1943Error> {
    let (new_mesh, g, main_part) = match key {
        "springfield" => (
            format!("{B}/US_Springfield1903_Bayonet/Springfield_Bayonet_Mesh"),
            springfield_bayonet()?,
            "jntWpn_1_main",
        ),
        _ => (
            format!("{B}/K98_Bayonet/K98_Bayonet_Mesh"),
            s84_98(),
            "jntWpn_1_TnTShader1",
        ),
    };
    let Some(&(_, mesh, band, _)) = RIFLES.iter().find(|r| r.0 == key) else {
        return fail(format!("no rifle {key}"));
    };
    let plan: serde_json::Value = serde_json::from_slice(&p.read(&format!("{key}.json"))?)
        .map_err(|e| Bf1943Error::Pipeline(format!("{key}.json: {e}")))?;
    let mut lay: HashMap<String, Vec<u8>> = HashMap::new();
    for (part, v) in plan["shader_plans"][mesh]["parts"].as_object().into_iter().flatten() {
        let d = &v["donor"];
        let k = format!(
            "{}_lod0/{}/standard",
            d[0].as_str().unwrap_or(""),
            d[1].as_str().unwrap_or("")
        )
        .to_lowercase();
        let l = ctx
            .ix
            .layout(&k)
            .ok_or_else(|| Bf1943Error::Pipeline(format!("KeyError: '{k}'")))?;
        lay.insert(part.clone(), l.to_vec());
    }
    let (lods, _) = unscoped(&Rifle::new(ctx.src, layouts, mesh), band, p)?;
    let tan = geo::tangents(&g).map_err(Bf1943Error::Pipeline)?;
    let (mut sizes, mut bounds) = (Vec::new(), Vec::new());
    for (lod, b) in lods.iter().enumerate() {
        let mut s = SkinnedLod::open(b, &|n| lay.get(n).cloned(), &format!("{new_mesh} LOD {lod}"))
            .map_err(Bf1943Error::Pipeline)?;
        let names: Vec<String> = s.parts.iter().map(|q| q.name()).collect();
        let part = if names.iter().any(|n| n == main_part) {
            main_part.to_owned()
        } else {
            let mut best: Option<(usize, String)> = None;
            for q in s
                .parts
                .iter()
                .filter(|q| !q.name().ends_with("_ZOnly") && !q.name().contains("Glass"))
            {
                if best.as_ref().is_none_or(|(n, _)| q.idx.len() / 3 > *n) {
                    best = Some((q.idx.len() / 3, q.name()));
                }
            }
            best.map(|b| b.1)
                .ok_or_else(|| Bf1943Error::Pipeline(format!("{new_mesh}: no part to add to")))?
        };
        s.add_to(&part, &super::attachments::ng(&g, &tan))
            .map_err(Bf1943Error::Pipeline)?;
        s.add_to(&format!("{part}_ZOnly"), &super::attachments::ng(&g, &tan))
            .map_err(Bf1943Error::Pipeline)?;
        let o = s.to_bytes().map_err(Bf1943Error::Pipeline)?;
        sizes.push(skinmesh::lod_size(&o).map_err(Bf1943Error::Pipeline)?);
        bounds.push(s.bounds().map_err(Bf1943Error::Pipeline)?);
        out.write(&format!("{new_mesh}_lod{lod}_data.res"), o);
    }
    let (bp, set_mesh, set_guid) = super::attachments::blueprint(&|n| p.read(n), &new_mesh, mesh)?;
    out.write(&format!("{new_mesh}.dbx"), bp);
    let mut ms = meshdata::parse_set(&p.read(&format!("{mesh}.res"))?, Kind::Skinned, false, None)
        .map_err(|e| Bf1943Error::Pipeline(format!("{mesh}: {e:?}")))?;
    let name = latin1(&format!("{set_mesh}/{set_guid}"));
    for (l, (size, bd)) in ms.lods.iter_mut().zip(sizes.iter().zip(&bounds)) {
        l.size = *size;
        l.bounds = bd.map(|v| v as f32);
        l.sets = l.sets.iter().map(|(_, sh)| (name.clone(), sh.clone())).collect();
    }
    out.write(
        &format!("{new_mesh}.res"),
        meshdata::write_set(&ms, Kind::Skinned).map_err(|e| Bf1943Error::Pipeline(format!("{new_mesh}: {e:?}")))?,
    );
    out.say(format!(
        "{new_mesh}: {} LODs, the bayonet ({} triangles) added to each",
        lods.len(),
        g.tris.len()
    ));
    Ok(())
}

/// The meshes of `scopes.py` (`build`, `bayonet_mesh` for both rifles, `iron_weapons`' mesh assets): the unscoped
/// Springfield and k98 and their bayonet versions. `ported`: the `bf1943` root.
///
/// # Errors
/// See the steps.
pub fn build_meshes(ctx: &Ctx<'_>, p: &Ported<'_>, out: &mut Out) -> Result<(), Bf1943Error> {
    let layouts = console_layouts(ctx.src)?;
    for &(_, mesh, band, new) in &RIFLES {
        let (lods, counts) = unscoped(&Rifle::new(ctx.src, &layouts, mesh), band, p)?;
        let n = lods.len();
        for (lod, b) in lods.into_iter().enumerate() {
            out.write(&format!("{new}_lod{lod}_data.res"), b);
        }
        out.say(format!("{new}: {n} LODs, scope triangles cut per LOD {counts:?}"));
    }
    for key in ["springfield", "k98"] {
        bayonet_mesh(ctx, &layouts, p, key, out)?;
    }
    for &(_, mesh, _, new) in &RIFLES {
        mesh_asset(p, mesh, new, out)?;
    }
    Ok(())
}
