//! `type38.py`: the Arisaka Type 38 from the CC-BY model ("Type 38 Arisaka rifle" by Snijboer), fitted onto the
//! ported Battlefield 1943 k98 (its mesh, skeleton bones and animations) in three versions - iron sights, the k98's
//! scope 2 cm left, the Type 30 bayonet at the muzzle - into the `type38` root: each version's four LODs (LOD 0
//! whole, LODs 1 - 3 decimated), mesh partition and mesh set, the 2048 x 2048 atlas textures (`_D`, `_N`, `_S`),
//! the three weapons and `shaders_type38.json` (the shader entries to clone at install).
//!
//! Every value is the Python's: NumPy's sums (pairwise along a contiguous run, row after row along axis 0), its
//! OpenBLAS products ([`shapes::matmul`]; a picture times a 3-vector as `dgemv`), `pow` as the C runtime's,
//! Pillow's decoders ([`decode`]) and resampling ([`resample`]), `texwrite`'s DXT1 and `decimate`'s collapses. The
//! pictures and the dry run of the shader list (a check only) are not made; `grime.py` weathers `_D` afterwards in
//! the rebuild (its `.orig` is this file).

#![allow(
    clippy::indexing_slicing,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::needless_range_loop,
    clippy::float_cmp,
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::doc_markdown,
    clippy::type_complexity,
    clippy::suboptimal_flops,
    clippy::unreadable_literal,
    clippy::chunks_exact_to_as_chunks,
    clippy::manual_midpoint,
    reason = "the Python reference's names, indexes (checked by its shapes) and float arithmetic in its own order, \
              kept for review against it"
)]

use std::collections::HashMap;
use std::path::Path;

use x360_frostbite::decimate;
use x360_frostbite::meshdata::{self, Kind};
use x360_frostbite::picture::resample::{self, Filter};
use x360_frostbite::picture::{Pic, decode, pairwise_sum};
use x360_frostbite::shapes::{self, ddot};
use x360_frostbite::skinmesh::{self, SkinnedLod};
use x360_frostbite::texcheck;
use x360_frostbite::texwrite;

use super::anims::{self, M3, Read, Skeleton, V3, dbxedit_run, reference_with, xml};
use super::attachments::{blueprint, ng};
use super::geo::{self, Geo};
use super::iron::TYPE38_IRON_TREE;
use super::rifles::{self, GARAND_WEAPON};
use super::scopes::{self, GLASS};
use super::{Ctx, Out, PyJson, SOLDIER, fail};
use crate::Bf1943Error;
use x360_frostbite::granny::edit::{self as gedit, Key};

/// The Type 38's model in bfo's `assets/ww2` (reassembled from its parts).
pub const TYPE38_GLB: &str = "models/type38/type_38_arisaka_rifle.glb";

const B: &str = "Objects/Weapons/Handheld/Beach";
const K98_MESH: &str = "Objects/Weapons/Handheld/Beach/K98/K98_Mesh";
const K98_WEAPON: &str = "Objects/Weapons/Handheld/Beach/K98/K98";
const K98_TREE: &str = "Objects/Weapons/Handheld/Beach/K98/K98_AnimTree_1P";
const K98_ANIMS: &str = "animations/weapons/handheld/beach/k98/1p/";
const FOLDER: &str = "Objects/Weapons/Handheld/Beach/Jap_Type38";
const TEX: &str = "Objects/Weapons/Handheld/Beach/Jap_Type38/Type38_";

/// `VERSIONS`: (key, mesh, weapon, weapon name).
const VERSIONS: [(&str, &str, &str, &str); 3] = [
    ("iron", "Type38_Mesh", "Type38", "Type38"),
    ("scoped", "Type38_Scoped_Mesh", "Type38_Scoped", "Type38_Scoped"),
    ("bayonet", "Type38_Bayonet_Mesh", "Type38_Bayonet", "Type38_Bayonet"),
];

const RIFLE: i64 = 10;
const BOLT: i64 = 100;
const CLIP: i64 = 30;
const ROUNDS: i64 = 43;
const CASE: i64 = 42;
const MODEL_BOLT: usize = 11;
const FAR_BONES: [i64; 2] = [RIFLE, BOLT];
const LOD_TRIS: [Option<i64>; 4] = [None, Some(3100), Some(1350), Some(730)];
const SCOPE_SHIFT: V3 = [0.02, 0.0, 0.0];
const FAR_COST: f64 = 1e-6;
const SIGHT_DROP: f64 = -0.006;
const STRIP: f64 = 0.875;
const HANDLE_ROOT: f64 = -0.012;
const SIGHT_BASE: (f64, f64, f64) = (1.1695, 1.1804, 1.2360);
const BLADE: (f64, f64, f64, f64, f64) = (1.2395, 0.0009, 1.1712, 1.1745, 1.1795);
const BARREL_TOP: f64 = 1.2259;
const BASE_TOP: f64 = 1.2316;
const BASE_NARROW: f64 = 0.45;

const ACC_ASSET: &str = "objects/weapons/handheld/vietnam/common/accessories_main/ee38015c-91c5-4435-a95b-e2cfb2ac7588";
const GLASS_ASSET: &str = "objects/weapons/handheld/vietnam/common/glass/d5e095e2-6183-4a9e-845b-53a2ca894262";
const SET_ACC: &str = "Objects/Weapons/Handheld/Vietnam/Common/Accessories_main";
const SET_GLASS: &str = "Objects/Weapons/Handheld/Vietnam/Common/Glass";
const SET_ZONLY: &str = "objects/weapons/handheld/vietnam/nam_shg_870/rem870_main";
const N870: &str = "Objects/Weapons/Handheld/Vietnam/NAM_shg_870/NAM_shg_870_Mesh";
const M40: &str = "Objects/Weapons/Handheld/Vietnam/NAM_sni_M40/NAM_sni_M40_Mesh";
const LAYOUT_MAIN: &str =
    "Objects/Weapons/Handheld/Vietnam/NAM_shg_870/NAM_shg_870_Mesh_lod0/jntWpn_1_Accessories_main";
const LAYOUT_ZONLY: &str =
    "Objects/Weapons/Handheld/Vietnam/NAM_shg_870/NAM_shg_870_Mesh_lod0/jntWpn_2_Rem870_main_ZOnly";
const LAYOUT_GLASS: &str = "Objects/Weapons/Handheld/Vietnam/NAM_sni_M40/NAM_sni_M40_Mesh_lod0/jntWpn_1_Glass";
const WW2_LEVELS: [&str; 4] = ["wake_island_s", "guadal_canal", "iwo_jima_s", "coral_sea"];

fn perr(e: impl std::fmt::Display) -> Bf1943Error {
    Bf1943Error::Pipeline(e.to_string())
}

fn add3(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub3(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// `x.mean(0)` of rows: summed row after row from +0, then divided.
fn mean0(rows: &[V3]) -> V3 {
    let n = rows.len() as f64;
    let s = rows.iter().fold([0.0; 3], |s, r| add3(s, *r));
    [s[0] / n, s[1] / n, s[2] / n]
}

/// `a @ b` of 3 x 3 matrices as OpenBLAS `dgemm` computes it: `fma(a2, b2, fma(a1, b1, a0 * b0))`.
fn mm(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| a[i][2].mul_add(b[2][j], a[i][1].mul_add(b[1][j], a[i][0] * b[0][j])))
    })
}

/// `a @ v` as OpenBLAS `dgemv` computes it: `fma(a2, v2, fma(a0, v0, a1 * v1))`.
fn mv(a: &M3, v: &V3) -> V3 {
    std::array::from_fn(|i| a[i][2].mul_add(v[2], a[i][0].mul_add(v[0], a[i][1] * v[1])))
}

/// `winchester1897._quat(q)`: the unit quaternion's rotation matrix (its length `np.linalg.norm`: `ddot`).
fn quat_matrix(q: &[f64]) -> M3 {
    let n = ddot(q, q).sqrt();
    let g = |i: usize| q.get(i).copied().unwrap_or(0.0) / n;
    let (x, y, z, w) = (g(0), g(1), g(2), g(3));
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

fn eye() -> M3 {
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
}

fn transpose(m: &M3) -> M3 {
    std::array::from_fn(|r| std::array::from_fn(|c| m[c][r]))
}

/// `g.pos[used]` ...: the triangles `t` kept, their vertices renumbered in index order (`np.unique`).
fn subset(g: &Geo, t: &[[i64; 3]]) -> Geo {
    let mut used: Vec<usize> = t.iter().flatten().map(|&i| i as usize).collect();
    used.sort_unstable();
    used.dedup();
    let mut ren = vec![-1i64; g.pos.len()];
    for (k, &u) in used.iter().enumerate() {
        ren[u] = k as i64;
    }
    Geo {
        pos: used.iter().map(|&u| g.pos[u]).collect(),
        nrm: used.iter().map(|&u| g.nrm[u]).collect(),
        uv: used.iter().map(|&u| g.uv[u]).collect(),
        tris: t.iter().map(|tr| tr.map(|i| ren[i as usize])).collect(),
        bone: used.iter().map(|&u| g.bone[u]).collect(),
    }
}

// ------------------------------------------------------------------------------------------------ the poser

/// Tracks by bone name: (position keys, orientation keys), the last of a name kept.
type Tracks = HashMap<String, (Vec<Key>, Vec<Key>)>;

/// `winchester1897.Poser` on the ported k98's animations (`K98Poser`).
pub struct Poser {
    sk: Skeleton,
    root: V3,
}

impl Poser {
    /// The soldier skeleton (`ske01`).
    ///
    /// # Errors
    /// The skeleton missing.
    pub fn new(read: &Read<'_>) -> Result<Self, Bf1943Error> {
        let sk = Skeleton::of(&read(SOLDIER)?)?;
        let Some(iw) = sk.inverse_world(RIFLE as usize) else {
            return fail("ske01: no jntWpn_1");
        };
        let root = [-iw[3][0], -iw[3][1], -iw[3][2]];
        Ok(Self { sk, root })
    }

    /// `tracks(anim)`: the k98's animation's tracks.
    ///
    /// # Errors
    /// The animation missing or not read.
    pub fn tracks(read: &Read<'_>, anim: &str) -> Result<Tracks, Bf1943Error> {
        let name = format!("{K98_ANIMS}{anim}.res");
        let mut out = Tracks::new();
        for t in anims::tracks(&read(&name)?, &name, true)? {
            out.insert(t.name, (t.position, t.orientation));
        }
        Ok(out)
    }

    /// `frame(tracks, bone, t)`: the bone's (rotation, offset) in the gun bone's frame.
    fn frame(&self, tracks: &Tracks, bone: i64, t: f64) -> (M3, V3) {
        let name = self.sk.name(bone as usize).unwrap_or("");
        let Some((pk, ok)) = tracks.get(name).filter(|_| bone != RIFLE) else {
            return (eye(), [0.0; 3]);
        };
        let parent = self.sk.parent(bone as usize);
        let (r0, t0) = if parent == RIFLE {
            (eye(), [0.0; 3])
        } else {
            self.frame(tracks, parent, t)
        };
        let p = if pk.is_empty() {
            vec![0.0; 3]
        } else {
            gedit::sample(pk, t, &[0.0, 0.0, 0.0])
        };
        let q = if ok.is_empty() {
            vec![0.0, 0.0, 0.0, 1.0]
        } else {
            gedit::sample(ok, t, &[0.0, 0.0, 0.0, 1.0])
        };
        let r = quat_matrix(&q);
        let p = [p[0], p[1], p[2]];
        (mm(&r0, &r), add3(mv(&r0, &p), t0))
    }

    /// `place(pos, bones, tracks, t, inverse)`: stored -> shown (or shown -> stored).
    fn place(&self, pos: &[V3], bones: &[i64], tracks: &Tracks, t: f64, inverse: bool) -> Vec<V3> {
        let mut out = pos.to_vec();
        let mut seen: Vec<i64> = bones.to_vec();
        seen.sort_unstable();
        seen.dedup();
        for b in seen {
            let (r, off) = self.frame(tracks, b, t);
            let idx: Vec<usize> = (0..bones.len()).filter(|&i| bones[i] == b).collect();
            let rows: Vec<V3> = idx
                .iter()
                .map(|&i| {
                    if inverse {
                        sub3(sub3(out[i], off), self.root)
                    } else {
                        sub3(out[i], self.root)
                    }
                })
                .collect();
            let m = if inverse { r } else { transpose(&r) };
            let got = shapes::matmul(&rows, &m);
            for (&i, v) in idx.iter().zip(got) {
                out[i] = if inverse {
                    add3(v, self.root)
                } else {
                    add3(add3(v, off), self.root)
                };
            }
        }
        out
    }

    /// `winchester1897.stored(g, poser, tracks)`: shown -> written, each vertex less its bone's idle placement.
    fn stored(&self, g: &Geo, tracks: &Tracks) -> Geo {
        let pos = self.place(&g.pos, &g.bone, tracks, 0.0, true);
        let mut nrm = g.nrm.clone();
        let mut seen: Vec<i64> = g.bone.clone();
        seen.sort_unstable();
        seen.dedup();
        for b in seen {
            let (r, _) = self.frame(tracks, b, 0.0);
            let idx: Vec<usize> = (0..g.bone.len()).filter(|&i| g.bone[i] == b).collect();
            let rows: Vec<V3> = idx.iter().map(|&i| nrm[i]).collect();
            for (&i, v) in idx.iter().zip(shapes::matmul(&rows, &r)) {
                nrm[i] = v;
            }
        }
        Geo {
            pos,
            nrm,
            uv: g.uv.clone(),
            tris: g.tris.clone(),
            bone: g.bone.clone(),
        }
    }
}

// ------------------------------------------------------------------------------------------------ the k98

/// `k98_lod(ix, P, lod)`: the ported k98 LOD opened with the Thompson's layouts.
fn k98_lod(ctx: &Ctx<'_>, read: &Read<'_>, lod: usize) -> Result<SkinnedLod, Bf1943Error> {
    let b = read(&format!("{K98_MESH}_lod{lod}_data.res"))?;
    let th = "objects/weapons/handheld/beach/thompson/thompson_mesh_lod0/";
    let layout = |n: &str| {
        let part = if n.to_lowercase().ends_with("_zonly") {
            "jntwpn_1_main1_zonly"
        } else {
            "jntwpn_1_main1"
        };
        ctx.ix.layout(&format!("{th}{part}/standard")).map(<[u8]>::to_vec)
    };
    SkinnedLod::open(&b, &layout, &format!("{K98_MESH} LOD {lod}")).map_err(perr)
}

fn floats(d: Option<skinmesh::Decoded>, k: usize, what: &str) -> Result<Vec<Vec<f64>>, Bf1943Error> {
    match d {
        Some(skinmesh::Decoded::Floats(w, v)) if w >= k => Ok(v.chunks_exact(w).map(|c| c[..k].to_vec()).collect()),
        _ => fail(format!("{what}: no float element")),
    }
}

/// `decoded(s, part)`: positions, normals, texture coordinates, triangles (the mesh's winding undone) and bones.
fn decoded(s: &SkinnedLod, part: &str) -> Result<Geo, Bf1943Error> {
    let i = s.part(part).map_err(perr)?;
    let p = &s.parts[i];
    let dec = |u: u8| skinmesh::decode(&p.rows, p.n, p.stride, &p.els, u).map_err(|()| perr(format!("{part}: decode")));
    let pos = floats(dec(skinmesh::POS)?, 3, part)?;
    let nrm = floats(dec(skinmesh::NORMAL)?, 3, part)?;
    let uv = floats(dec(skinmesh::TEX)?, 2, part)?;
    let Some(skinmesh::Decoded::Bytes(z, ix)) = dec(skinmesh::INDICES)? else {
        return fail(format!("{part}: no blend indices"));
    };
    let bone = ix
        .chunks_exact(z.max(1))
        .map(|c| p.info.bones.get(usize::from(c[0])).map(|&b| i64::from(b)).ok_or(()))
        .collect::<Result<Vec<i64>, ()>>()
        .map_err(|()| perr(format!("{part}: a blend index past its bones")))?;
    let tris = p
        .idx
        .chunks_exact(3)
        .map(|t| {
            if s.winding > 0 {
                [t[0], t[1], t[2]]
            } else {
                [t[2], t[1], t[0]]
            }
        })
        .collect();
    Ok(Geo {
        pos: pos.iter().map(|v| [v[0], v[1], v[2]]).collect(),
        nrm: nrm.iter().map(|v| [v[0], v[1], v[2]]).collect(),
        uv: uv.iter().map(|v| [v[0], v[1]]).collect(),
        tris,
        bone,
    })
}

/// `k98_texture(P, name)`: the k98's map decoded (its first level, three channels).
fn k98_texture(read: &Read<'_>, name: &str) -> Result<Pic, Bf1943Error> {
    let b = read(&format!("objects/weapons/handheld/beach/k98/textures/{name}.res"))?;
    if b.len() < texwrite::HEADER {
        return fail(format!("{name}: short"));
    }
    let u = |k: usize| u32::from_le_bytes([b[4 * k], b[4 * k + 1], b[4 * k + 2], b[4 * k + 3]]);
    let (fmt, w, h) = (u(2), u(4) as usize, u(5) as usize);
    let Some((rows, cols, px)) = texcheck::decode(&b[texwrite::HEADER..], w as i64, h as i64, fmt) else {
        return fail(format!("{name}: not decoded"));
    };
    let mut out = Vec::with_capacity(w * h * 3);
    for y in 0..h.min(rows) {
        for x in 0..w.min(cols) {
            out.extend(px[y * cols + x].map(|v| v as u8));
        }
    }
    Ok(Pic { w, h, ch: 3, px: out })
}

// ------------------------------------------------------------------------------------------------ the model

const SCALE: f64 = 1.276 / 4747.0;

fn turn(p: &[V3]) -> Vec<V3> {
    p.iter()
        .map(|v| {
            let s = [v[0] * SCALE, v[1] * SCALE, v[2] * SCALE];
            [-s[2], s[1], s[0]]
        })
        .collect()
}

fn turn_n(n: &[V3]) -> Vec<V3> {
    n.iter().map(|v| [-v[2], v[1], v[0]]).collect()
}

/// `knob(bolt)`: the vertices within 12 mm of the outermost (-x), their mean.
fn knob(bolt: &[V3]) -> V3 {
    let lo = bolt.iter().map(|v| v[0]).fold(f64::INFINITY, f64::min) + 0.012;
    let sel: Vec<V3> = bolt.iter().filter(|v| v[0] < lo).copied().collect();
    mean0(&sel)
}

/// `bore(p)`: the muzzle ring's centre height and the muzzle's z.
fn bore(p: &[V3]) -> (f64, f64) {
    let zmax = p.iter().map(|v| v[2]).fold(f64::NEG_INFINITY, f64::max);
    let f: Vec<f64> = p
        .iter()
        .filter(|v| v[2] > zmax - 0.002 && v[0].abs() < 0.002)
        .map(|v| v[1])
        .collect();
    let hi = f.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let lo = f.iter().copied().fold(f64::INFINITY, f64::min);
    ((hi + lo) / 2.0, zmax)
}

fn of_bone(p: &[V3], bones: &[i64], b: i64) -> Vec<V3> {
    p.iter().zip(bones).filter(|(_, x)| **x == b).map(|(v, _)| *v).collect()
}

/// `bent_handle(pos, k98_knob)`.
fn bent_handle(pos: &[V3], k98_knob: V3) -> Vec<V3> {
    let t_knob = knob(pos);
    let mut d = sub3(k98_knob, t_knob);
    d[2] = 0.0;
    pos.iter()
        .map(|v| {
            let w = ((HANDLE_ROOT - v[0]) / (HANDLE_ROOT - t_knob[0])).clamp(0.0, 1.0);
            let w = w * w * (3.0 - 2.0 * w);
            add3(*v, [w * d[0], w * d[1], w * d[2]])
        })
        .collect()
}

/// One glTF primitive's geometry as `gltf.load` gives it.
fn prim_geo(p: &super::glb::Prim) -> Result<(Vec<V3>, Vec<V3>, Vec<[f64; 2]>), Bf1943Error> {
    let (Some(n), Some(uv)) = (p.normals.clone(), p.uvs.clone()) else {
        return fail(format!("{}: no normals or texture coordinates", p.name));
    };
    Ok((p.positions.clone(), n, uv))
}

/// `model_geo(parts, off, k98_knob)`.
fn model_geo(parts: &[super::glb::Prim], off: V3, k98_knob: V3) -> Result<Geo, Bf1943Error> {
    let mut g = Geo::default();
    for (i, p) in parts.iter().enumerate() {
        let bone = if i == MODEL_BOLT { BOLT } else { RIFLE };
        let (pp, nn, uv) = prim_geo(p)?;
        let mut pos: Vec<V3> = turn(&pp).into_iter().map(|v| add3(v, off)).collect();
        if i == MODEL_BOLT {
            pos = bent_handle(&pos, k98_knob);
        }
        g.extend(&geo::new(pos, turn_n(&nn), uv, p.indices.clone(), bone));
    }
    front_blade(g)
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(v: V3) -> f64 {
    ddot(&v, &v).sqrt()
}

/// `front_blade(g)`: the model's wire-frame front sight replaced by a plain blade on a narrowed base.
fn front_blade(g: Geo) -> Result<Geo, Bf1943Error> {
    let (z0, z1, top) = SIGHT_BASE;
    let tri_v = |t: &[i64; 3]| t.map(|i| g.pos[i as usize]);
    let mut gone = vec![false; g.tris.len()];
    let mut xs: Vec<f64> = Vec::new();
    for (k, t) in g.tris.iter().enumerate() {
        let v = tri_v(t);
        let zmin = v[0][2].min(v[1][2]).min(v[2][2]);
        let zmax = v[0][2].max(v[1][2]).max(v[2][2]);
        let xabs = v[0][0].abs().max(v[1][0].abs()).max(v[2][0].abs());
        let ymin = v[0][1].min(v[1][1]).min(v[2][1]);
        let ymax = v[0][1].max(v[1][1]).max(v[2][1]);
        let bx = zmin > z0 - 0.002 && zmax < z1 + 0.002 && xabs < 0.013;
        gone[k] = bx && ymin >= top - 0.001 && ymax > top + 0.0002;
        if gone[k] {
            xs.extend(v.iter().map(|p| p[0]));
        }
    }
    let n_gone = gone.iter().filter(|x| **x).count();
    if !(60..=120).contains(&n_gone) {
        return fail(format!(
            "Type 38 front sight: {n_gone} ear / post triangles where about 90 were measured"
        ));
    }
    let gone_uv: Vec<[f64; 2]> = g
        .tris
        .iter()
        .zip(&gone)
        .filter(|(_, x)| **x)
        .flat_map(|(t, _)| t.map(|i| g.uv[i as usize]))
        .collect();
    let cnt = gone_uv.len() as f64;
    let s = gone_uv.iter().fold([0.0, 0.0], |s, u| [s[0] + u[0], s[1] + u[1]]);
    let uv = [s[0] / cnt, s[1] / cnt];
    let tris: Vec<[i64; 3]> = g
        .tris
        .iter()
        .zip(&gone)
        .filter(|(_, x)| !**x)
        .map(|(t, _)| *t)
        .collect();
    let mut p = g.pos.clone();
    let mut base = vec![false; p.len()];
    for t in &tris {
        for &i in t {
            base[i as usize] = true;
        }
    }
    let k = (BASE_TOP - BARREL_TOP) / (top - BARREL_TOP);
    for (i, v) in p.iter_mut().enumerate() {
        if base[i] && v[2] > z0 - 0.0005 && v[2] < z1 + 0.0005 && v[0].abs() < 0.0105 && v[1] > BARREL_TOP + 0.0003 {
            v[0] *= BASE_NARROW;
            v[1] = BARREL_TOP + (v[1] - BARREL_TOP) * k;
        }
    }
    let xa = xs.iter().copied().fold(f64::INFINITY, f64::min) * BASE_NARROW;
    let xb = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max) * BASE_NARROW;
    let (tip, half, zb, zt, zf) = BLADE;
    let y0 = BASE_TOP + 0.0001;
    let faces: [(Vec<V3>, Option<V3>); 5] = [
        (
            vec![[xa, y0, z0], [xb, y0, z0], [xb, y0, z1], [xa, y0, z1]],
            Some([0.0, 1.0, 0.0]),
        ),
        (
            vec![[-half, y0, zb], [0.0, tip, zb], [half, y0, zb]],
            Some([0.0, 0.0, -1.0]),
        ),
        (
            vec![[-half, y0, zb], [-half, y0, zf], [0.0, tip, zt], [0.0, tip, zb]],
            None,
        ),
        (
            vec![[half, y0, zb], [0.0, tip, zb], [0.0, tip, zt], [half, y0, zf]],
            None,
        ),
        (
            vec![[-half, y0, zf], [half, y0, zf], [0.0, tip, zt]],
            Some([0.0, 0.6, 0.8]),
        ),
    ];
    let mut out = Geo {
        pos: p,
        nrm: g.nrm,
        uv: g.uv,
        tris,
        bone: g.bone,
    };
    let mut add = Geo::default();
    for (v, face_n) in faces {
        let n = match face_n {
            None => {
                let mut c = cross(sub3(v[1], v[0]), sub3(v[2], v[0]));
                let l = norm(c);
                c = [c[0] / l, c[1] / l, c[2] / l];
                let xm = pairwise_sum(&v.iter().map(|q| q[0]).collect::<Vec<f64>>()) / v.len() as f64;
                if c[0] * xm < 0.0 {
                    c = [-c[0], -c[1], -c[2]];
                }
                let l = norm(c);
                [c[0] / l, c[1] / l, c[2] / l]
            }
            Some(f) => {
                let l = norm(f);
                [f[0] / l, f[1] / l, f[2] / l]
            }
        };
        let tris: Vec<[i64; 3]> = if v.len() == 4 {
            vec![[0, 1, 2], [0, 2, 3]]
        } else {
            vec![[0, 1, 2]]
        };
        let m = v.len();
        add.extend(&geo::new(v.clone(), vec![n; m], vec![uv; m], tris.clone(), RIFLE));
        let neg = [-n[0], -n[1], -n[2]];
        add.extend(&geo::new(
            v,
            vec![neg; m],
            vec![uv; m],
            tris.iter().map(|t| [t[2], t[1], t[0]]).collect(),
            RIFLE,
        ));
    }
    out.extend(&add);
    Ok(out)
}

/// `bayonet_geo(muzzle_z, bore_y, barrel_top, slots)`: the Type 30 under the muzzle, on the gun bone.
fn bayonet_geo(glb: &[u8], muzzle_z: f64, barrel_top: f64, slots: &[[f64; 4]; 3]) -> Result<Geo, Bf1943Error> {
    let mut g = Geo::default();
    for p in super::glb::load(glb).map_err(perr)? {
        if !p.name.starts_with("sword mid") {
            continue;
        }
        let (q, nn, uvs) = prim_geo(&p)?;
        let pos: Vec<V3> = q.iter().map(|v| [v[1], v[2], v[0]]).collect();
        let n: Vec<V3> = nn.iter().map(|v| [v[1], v[2], v[0]]).collect();
        let m = p.material.unwrap_or(0) as usize;
        let [u0, v0, u1, v1] = *slots.get(m).ok_or_else(|| perr(format!("no slot for material {m}")))?;
        let uv: Vec<[f64; 2]> = uvs
            .iter()
            .map(|t| [u0 + t[0] * (u1 - u0), v0 + t[1] * (v1 - v0)])
            .collect();
        g.extend(&geo::new(pos, n, uv, p.indices.clone(), RIFLE));
    }
    let guard: Vec<&V3> = g.pos.iter().filter(|v| v[2] > -0.181 && v[2] < -0.168).collect();
    let gy = guard.iter().map(|v| v[1]).fold(f64::NEG_INFINITY, f64::max);
    let gz = guard.iter().map(|v| v[2]).fold(f64::NEG_INFINITY, f64::max);
    let by = [0.0, barrel_top - gy, muzzle_z - 0.012 - gz];
    for v in &mut g.pos {
        *v = add3(*v, by);
    }
    Ok(g)
}

// ------------------------------------------------------------------------------------------------ textures

/// The picture's pixels as floats times a 3-vector (`img @ w`: OpenBLAS `dgemv`, per pixel
/// `fma(c2, w2, fma(c0, w0, c1 * w1))`).
fn dot3(c: [f64; 3], w: [f64; 3]) -> f64 {
    c[2].mul_add(w[2], c[0].mul_add(w[0], c[1] * w[1]))
}

fn to_u8(v: f64) -> u8 {
    v.clamp(0.0, 255.0) as u8
}

/// `clean_steel(img, level)`.
fn clean_steel(img: &Pic, level: f64) -> Pic {
    let lum: Vec<f64> = img
        .px
        .chunks_exact(img.ch)
        .map(|c| {
            dot3(
                [f64::from(c[0]), f64::from(c[1]), f64::from(c[2])],
                [0.299, 0.587, 0.114],
            )
        })
        .collect();
    let mean = pairwise_sum(&lum) / lum.len() as f64;
    let mut px = Vec::with_capacity(lum.len() * 3);
    for l in lum {
        let v = level + (l - mean) * 0.5;
        px.extend([to_u8(v * 0.96), to_u8(v * 0.99), to_u8(v * 1.04)]);
    }
    Pic {
        w: img.w,
        h: img.h,
        ch: 3,
        px,
    }
}

const AO_MEAN: f64 = 0.83;

/// `winchester1897.specular(orm)`.
fn specular(orm: &Pic) -> Pic {
    let chan = |k: usize| -> Vec<f64> { orm.px.chunks_exact(3).map(|c| f64::from(c[k]) / 255.0).collect() };
    let (mut ao, rough, metal) = (chan(0), chan(1), chan(2));
    let m = pairwise_sum(&ao) / ao.len() as f64;
    if m < AO_MEAN {
        let d = (1.0 - m).max(1e-6);
        for a in &mut ao {
            *a = 1.0 - (1.0 - *a) * (1.0 - AO_MEAN) / d;
        }
    }
    let mut px = Vec::with_capacity(orm.px.len());
    for i in 0..ao.len() {
        let spec = (1.0 - rough[i]).powf(1.5) * (0.25 + 0.75 * metal[i]);
        px.extend([to_u8(spec * 255.0), to_u8(ao[i] * 255.0), to_u8(ao[i] * 255.0)]);
    }
    Pic {
        w: orm.w,
        h: orm.h,
        ch: 3,
        px,
    }
}

const ACC_DIFFUSE: f64 = 0.128;
const DICE_DIFFUSE_LUM: f64 = 0.0135;

/// `winchester1897.dice_diffuse(img)`.
fn dice_diffuse(img: &Pic) -> Pic {
    let lin: Vec<[f64; 3]> = img
        .px
        .chunks_exact(3)
        .map(|c| [0, 1, 2].map(|k| (f64::from(c[k]) / 255.0).powf(2.2)))
        .collect();
    let lum: Vec<f64> = lin.iter().map(|c| dot3(*c, [0.2126, 0.7152, 0.0722])).collect();
    let used: Vec<f64> = lum.iter().copied().filter(|l| *l > 0.0005).collect();
    if used.is_empty() {
        return img.clone();
    }
    let k = DICE_DIFFUSE_LUM / ACC_DIFFUSE / (pairwise_sum(&used) / used.len() as f64);
    if k <= 1.0 {
        return img.clone();
    }
    let px = lin
        .iter()
        .flat_map(|c| c.map(|v| to_u8((v * k).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5)))
        .collect();
    Pic {
        w: img.w,
        h: img.h,
        ch: 3,
        px,
    }
}

fn fill(p: &mut Pic, y0: usize, y1: usize, x0: usize, x1: usize, v: [u8; 3]) {
    for y in y0..y1 {
        for x in x0..x1 {
            let at = (y * p.w + x) * 3;
            p.px[at..at + 3].copy_from_slice(&v);
        }
    }
}

fn paste(dst: &mut Pic, y0: usize, x0: usize, src: &Pic) {
    for y in 0..src.h {
        let at = ((y0 + y) * dst.w + x0) * 3;
        dst.px[at..at + src.w * 3].copy_from_slice(&src.px[y * src.w * 3..(y + 1) * src.w * 3]);
    }
}

/// The glTF document and binary chunk.
fn glb_doc(b: &[u8]) -> Result<(serde_json::Value, &[u8]), Bf1943Error> {
    let (mut o, mut doc, mut bin): (usize, Option<serde_json::Value>, &[u8]) = (12, None, &[]);
    while o + 8 <= b.len() {
        let n = u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as usize;
        let chunk = b
            .get(o + 8..o + 8 + n)
            .ok_or_else(|| perr("glb: a chunk past the end"))?;
        match &b[o + 4..o + 8] {
            b"JSON" => doc = Some(serde_json::from_slice(chunk).map_err(perr)?),
            b"BIN\0" => bin = chunk,
            _ => {}
        }
        o += 8 + n;
    }
    Ok((doc.ok_or_else(|| perr("glb: no JSON"))?, bin))
}

/// `winchester1897._image(doc, binary, index)`: a texture's image as Pillow's RGB.
fn image(doc: &serde_json::Value, bin: &[u8], index: u64) -> Result<Pic, Bf1943Error> {
    let src = doc["textures"][index as usize]["source"]
        .as_u64()
        .ok_or_else(|| perr("glb: no texture"))?;
    let img = &doc["images"][src as usize];
    let v = &doc["bufferViews"][img["bufferView"].as_u64().ok_or_else(|| perr("glb: no view"))? as usize];
    let off = v["byteOffset"].as_u64().unwrap_or(0) as usize;
    let len = v["byteLength"].as_u64().ok_or_else(|| perr("glb: no length"))? as usize;
    let data = bin
        .get(off..off + len)
        .ok_or_else(|| perr("glb: an image past the end"))?;
    if data.starts_with(&[0xFF, 0xD8]) {
        decode::jpeg(data).map_err(perr)
    } else {
        decode::png(data).map_err(perr)
    }
}

/// The atlas maps and the slots.
pub struct Atlas {
    /// `_D` before [`dice_diffuse`], `_N`, `_S`.
    pub d: Pic,
    /// `_N`.
    pub n: Pic,
    /// `_S`.
    pub s: Pic,
    /// The bayonet's three areas (u0, v0, u1, v1).
    pub slots: [[f64; 4]; 3],
    /// The k98 patch: its pixels in the k98's maps (x0, y0, x1, y1), its place (x0, top, w, h), the k98's (w, h).
    pub k98: ([i64; 4], [usize; 4], [usize; 2]),
}

/// `atlas(P, k98_uv_box)`.
fn atlas(read: &Read<'_>, model: &[u8], bayonet: &[u8], k98_box: [f64; 4]) -> Result<Atlas, Bf1943Error> {
    let (doc, bin) = glb_doc(model)?;
    let mat = &doc["materials"][0];
    let tex = |v: &serde_json::Value| v["index"].as_u64().ok_or_else(|| perr("glb: no texture index"));
    let base = image(&doc, bin, tex(&mat["pbrMetallicRoughness"]["baseColorTexture"])?)?;
    let nrm = image(&doc, bin, tex(&mat["normalTexture"])?)?;
    let orm = image(
        &doc,
        bin,
        tex(&mat["pbrMetallicRoughness"]["metallicRoughnessTexture"])?,
    )?;
    let (mut d, mut n, mut s) = (base, nrm, specular(&orm));
    let size = d.h;
    let top = (STRIP * size as f64) as usize;
    let hgt = size - top;
    fill(&mut d, top, size, 0, size, [0, 0, 0]);
    fill(&mut n, top, size, 0, size, [128, 128, 255]);
    fill(&mut s, top, size, 0, size, [0, 255, 255]);
    let (bdoc, bbin) = glb_doc(bayonet)?;
    let mut slots = [[0.0; 4]; 3];
    for k in 0..3 {
        let img = image(
            &bdoc,
            bbin,
            tex(&bdoc["materials"][k]["pbrMetallicRoughness"]["baseColorTexture"])?,
        )?;
        let img = if img.w == hgt && img.h == hgt {
            img
        } else {
            resample::resize(&img, hgt, hgt, Filter::Lanczos)
        };
        let img = if k < 2 {
            clean_steel(&img, if k == 1 { 112.0 } else { 70.0 })
        } else {
            img
        };
        let x0 = k * hgt;
        paste(&mut d, top, x0, &img);
        fill(
            &mut s,
            top,
            size,
            x0,
            x0 + hgt,
            if k == 1 { [110, 255, 255] } else { [40, 255, 255] },
        );
        slots[k] = [
            x0 as f64 / size as f64,
            top as f64 / size as f64,
            (x0 + hgt) as f64 / size as f64,
            1.0,
        ];
    }
    let (cm, nm) = (k98_texture(read, "k98_cm")?, k98_texture(read, "k98_nm")?);
    let (kh, kw) = (cm.h, cm.w);
    let [u0, v0, u1, v1] = k98_box;
    let px = [
        (u0 * kw as f64).floor() as i64,
        (v0 * kh as f64).floor() as i64,
        (u1 * kw as f64).ceil() as i64,
        (v1 * kh as f64).ceil() as i64,
    ];
    let (pw, ph) = ((px[2] - px[0]) as f64, (px[3] - px[1]) as f64);
    let room = (size - 3 * hgt) as f64;
    let sc = (room / pw).min(hgt as f64 / ph);
    let tw = ((pw * sc) as usize).max(1);
    let th = ((ph * sc) as usize).max(1);
    let x0 = 3 * hgt;
    for (src, dst) in [(&cm, &mut d), (&nm, &mut n)] {
        let crop = resample::crop(src, px[0] as usize, px[1] as usize, px[2] as usize, px[3] as usize);
        let patch = resample::resize(&crop, tw, th, Filter::Lanczos);
        paste(dst, top, x0, &patch);
    }
    fill(&mut s, top, top + th, x0, x0 + tw, [150, 255, 255]);
    Ok(Atlas {
        d,
        n,
        s,
        slots,
        k98: (px, [x0, top, tw, th], [kw, kh]),
    })
}

/// `metal_area(D)`: the darkest, least varied 64 x 64 block above the strip.
fn metal_area(d: &Pic) -> Result<[f64; 4], Bf1943Error> {
    let size = d.h;
    let top = (STRIP * size as f64) as usize;
    let g: Vec<f64> = d.px[..top * d.w * 3]
        .chunks_exact(3)
        .map(|c| ((0.0 + f64::from(c[0])) + f64::from(c[1]) + f64::from(c[2])) / 3.0)
        .collect();
    let w = d.w;
    let mut best: Option<(f64, usize, usize)> = None;
    let mut blk = vec![0.0; 64 * 64];
    for y in (0..top - 64).step_by(32) {
        for x in (0..size - 64).step_by(32) {
            for r in 0..64 {
                blk[r * 64..(r + 1) * 64].copy_from_slice(&g[(y + r) * w + x..(y + r) * w + x + 64]);
            }
            let m = pairwise_sum(&blk) / 4096.0;
            if 25.0 < m && m < 70.0 {
                let sq: Vec<f64> = blk.iter().map(|v| (v - m) * (v - m)).collect();
                let score = (pairwise_sum(&sq) / 4096.0).sqrt();
                if best.is_none_or(|b| score < b.0) {
                    best = Some((score, x, y));
                }
            }
        }
    }
    let Some((_, x, y)) = best else {
        return fail("no plain dark-metal area in the colour map");
    };
    let s = size as f64;
    Ok([x as f64 / s, y as f64 / s, (x + 64) as f64 / s, (y + 64) as f64 / s])
}

/// `k98_extras` and `extras_box`: the k98's clip, rounds and ejected case (LOD 0) - their texture box in the k98's
/// maps, and (given the atlas slot) the geometry with the coordinates moved into it.
fn extras(lod0: &Geo) -> (Vec<[i64; 3]>, [f64; 4]) {
    let keep = |b: i64| [CLIP, ROUNDS, CASE].contains(&b);
    let t: Vec<[i64; 3]> = lod0
        .tris
        .iter()
        .filter(|t| t.iter().all(|&i| keep(lod0.bone[i as usize])))
        .copied()
        .collect();
    let sel: Vec<[f64; 2]> = lod0
        .uv
        .iter()
        .zip(&lod0.bone)
        .filter(|(_, b)| keep(**b))
        .map(|(u, _)| *u)
        .collect();
    let lo = [0, 1].map(|k| sel.iter().map(|u| u[k]).fold(f64::INFINITY, f64::min));
    let hi = [0, 1].map(|k| sel.iter().map(|u| u[k]).fold(f64::NEG_INFINITY, f64::max));
    (t, [lo[0], lo[1], hi[0], hi[1]])
}

fn k98_extras(lod0: &Geo, size: usize, slot: &([i64; 4], [usize; 4], [usize; 2])) -> Geo {
    let (t, _) = extras(lod0);
    let mut g = subset(lod0, &t);
    let (px, [x0, top, tw, th], [kw, kh]) = *slot;
    let s = size as f64;
    for uv in &mut g.uv {
        let u = (uv[0] * kw as f64 - px[0] as f64) / (px[2] - px[0]) as f64;
        let v = (uv[1] * kh as f64 - px[1] as f64) / (px[3] - px[1]) as f64;
        *uv = [(x0 as f64 + u * tw as f64) / s, (top as f64 + v * th as f64) / s];
    }
    g
}

/// `scope_parts(ix, P, metal)`: the k98's scope (tube, rings, screws on the metal area) and its lenses, 2 cm left.
fn scope_parts(lod0: &Geo, glass: &Geo, metal: [f64; 4]) -> (Geo, Geo) {
    let band = scopes::K98.1;
    let mask = scopes::scope_mask("jntWpn_1_TnTShader1", &lod0.pos, &lod0.tris, band);
    let t: Vec<[i64; 3]> = lod0
        .tris
        .iter()
        .zip(&mask)
        .filter(|(_, m)| **m)
        .map(|(t, _)| *t)
        .collect();
    let mut body = subset(lod0, &t);
    for v in &mut body.pos {
        *v = add3(*v, SCOPE_SHIFT);
    }
    let lo = [0, 1, 2].map(|k| body.pos.iter().map(|v| v[k]).fold(f64::INFINITY, f64::min));
    let hi = [0, 1, 2].map(|k| body.pos.iter().map(|v| v[k]).fold(f64::NEG_INFINITY, f64::max));
    let [u0, v0, u1, v1] = metal;
    body.uv = body
        .pos
        .iter()
        .map(|p| {
            [
                u0 + (p[2] - lo[2]) / (hi[2] - lo[2]) * (u1 - u0),
                v0 + (p[1] - lo[1]) / (hi[1] - lo[1]) * (v1 - v0),
            ]
        })
        .collect();
    body.bone = vec![RIFLE; body.pos.len()];
    let mut gl = glass.clone();
    for v in &mut gl.pos {
        *v = add3(*v, SCOPE_SHIFT);
    }
    gl.bone = vec![RIFLE; gl.pos.len()];
    (body, gl)
}

// ------------------------------------------------------------------------------------------------ mesh files

fn stub() -> Geo {
    geo::new(
        vec![[0.0; 3]; 3],
        vec![[0.0, 1.0, 0.0]; 3],
        vec![[0.0; 2]; 3],
        vec![[0, 1, 2]],
        RIFLE,
    )
}

/// `far(g)`: the gun and bolt bones only.
fn far(g: &Geo) -> Geo {
    let t: Vec<[i64; 3]> = g
        .tris
        .iter()
        .filter(|t| t.iter().all(|&i| FAR_BONES.contains(&g.bone[i as usize])))
        .copied()
        .collect();
    subset(g, &t)
}

/// `pruned(g)`: without the pieces smaller than 3 cm across.
fn pruned(g: &Geo) -> Geo {
    let mut keep = vec![false; g.tris.len()];
    for piece in scopes::pieces(&g.pos, &g.tris) {
        let vs: Vec<V3> = piece
            .iter()
            .flat_map(|&t| g.tris[t].map(|i| g.pos[i as usize]))
            .collect();
        let ptp = [0, 1, 2].map(|k| {
            vs.iter().map(|v| v[k]).fold(f64::NEG_INFINITY, f64::max)
                - vs.iter().map(|v| v[k]).fold(f64::INFINITY, f64::min)
        });
        if norm(ptp) >= 0.03 {
            for &t in &piece {
                keep[t] = true;
            }
        }
    }
    let t: Vec<[i64; 3]> = g.tris.iter().zip(&keep).filter(|(_, k)| **k).map(|(t, _)| *t).collect();
    subset(g, &t)
}

/// `lod_geos(g)`.
fn lod_geos(g: &Geo) -> Result<Vec<Geo>, Bf1943Error> {
    let mut out = Vec::new();
    for (lod, target) in LOD_TRIS.iter().enumerate() {
        let Some(target) = *target else {
            out.push(g.clone());
            continue;
        };
        let src = if lod == 1 { g.clone() } else { pruned(&far(g)) };
        let d = decimate::decimate(
            &src.pos,
            &src.tris,
            &src.bone,
            target,
            10.0,
            (lod != 1).then_some(FAR_COST),
        )
        .map_err(perr)?;
        out.push(Geo {
            pos: d.used.iter().map(|&u| src.pos[u]).collect(),
            nrm: d.used.iter().map(|&u| src.nrm[u]).collect(),
            uv: d.used.iter().map(|&u| src.uv[u]).collect(),
            tris: d.tris.iter().map(|t| t.map(|i| i as i64)).collect(),
            bone: d.used.iter().map(|&u| src.bone[u]).collect(),
        });
    }
    Ok(out)
}

/// One built LOD: its bytes, bounds, triangles and part names.
type Lod = (Vec<u8>, [f64; 6], usize, Vec<String>);

/// `build_lods(ix, P, g, glass)`: every part rewritten in its new layout.
fn build_lods(ctx: &Ctx<'_>, read: &Read<'_>, g: &Geo, glass: Option<&Geo>) -> Result<Vec<Lod>, Bf1943Error> {
    let lay = |n: &str| {
        ctx.ix
            .layout(&format!("{n}/standard").to_lowercase())
            .map(<[u8]>::to_vec)
            .ok_or_else(|| perr(format!("KeyError: '{n}/standard'")))
    };
    let (lay_main, lay_z, lay_g) = (lay(LAYOUT_MAIN)?, lay(LAYOUT_ZONLY)?, lay(LAYOUT_GLASS)?);
    let mut out = Vec::new();
    for (lod, d) in lod_geos(g)?.into_iter().enumerate() {
        let mut s = k98_lod(ctx, read, lod)?;
        for p in &mut s.parts {
            p.changed = true;
        }
        let names: Vec<String> = s.parts.iter().map(skinmesh::LodPart::name).collect();
        for (i, name) in names.iter().enumerate() {
            let (layout, geo_) = if name.ends_with("_ZOnly") {
                (&lay_z, d.clone())
            } else if name == GLASS {
                (&lay_g, glass.filter(|_| lod == 0).cloned().unwrap_or_else(stub))
            } else {
                (&lay_main, d.clone())
            };
            let (els, stride) =
                x360_frostbite::meshconv::elements(layout).ok_or_else(|| perr(format!("{name}: layout")))?;
            let p = &mut s.parts[i];
            p.layout.clone_from(layout);
            p.els = els;
            p.stride = stride;
            let tan = geo::tangents(&geo_).map_err(perr)?;
            s.replace(name, &ng(&geo_, &tan)).map_err(perr)?;
        }
        let bytes = s.to_bytes().map_err(perr)?;
        let bounds = s.bounds().map_err(perr)?;
        out.push((bytes, bounds, d.tris.len(), names));
    }
    Ok(out)
}

fn latin1(s: &str) -> Vec<u8> {
    s.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect()
}

/// `write_mesh(ix, P, new, lods, work)`.
fn write_mesh(read: &Read<'_>, new: &str, lods: &[Lod], out: &mut Out) -> Result<(), Bf1943Error> {
    for (k, (data, ..)) in lods.iter().enumerate() {
        out.write(&format!("{new}_lod{k}_data.res"), data.clone());
    }
    let (bp, set_mesh, set_guid) = blueprint(read, new, K98_MESH)?;
    let x = xml(&bp, new)?;
    let re = regex::Regex::new(r#"<field name="Name">([^<]*)</field>\s*<field ref="([^"]+)" name="Shader""#)
        .map_err(perr)?;
    let old: HashMap<String, String> = re
        .captures_iter(&x)
        .map(|c| (c[1].to_owned(), c[2].to_owned()))
        .collect();
    let (Some(tnt), Some(gl)) = (old.get("TnTShader1"), old.get("Weapon_Glass")) else {
        return fail(format!("{new}: KeyError (the k98's surface shaders)"));
    };
    let cmds = vec![
        format!("replace={tnt}|{ACC_ASSET}"),
        format!("replace={gl}|{GLASS_ASSET}"),
    ];
    let dst = dbxedit_run(&bp, &cmds, new)?;
    let y = xml(&dst, new)?;
    if !y.contains(ACC_ASSET) || !y.contains(GLASS_ASSET) || y.contains("k98_main") {
        return fail(format!("{new}.dbx: surface shaders not repointed"));
    }
    out.write(&format!("{new}.dbx"), dst);
    let mut ms = meshdata::parse_set(&read(&format!("{K98_MESH}.res"))?, Kind::Skinned, false, None)
        .map_err(|e| perr(format!("{K98_MESH}: {e:?}")))?;
    let set_name = latin1(&format!("{set_mesh}/{set_guid}"));
    for (l, (data, bounds, _, names)) in ms.lods.iter_mut().zip(lods) {
        l.size = skinmesh::lod_size(data).map_err(perr)?;
        l.bounds = bounds.map(|v| v as f32);
        let slot: Vec<Vec<u8>> = names
            .iter()
            .map(|n| {
                if n.ends_with("_ZOnly") {
                    SET_ZONLY
                } else if n == GLASS {
                    SET_GLASS
                } else {
                    SET_ACC
                }
                .as_bytes()
                .to_vec()
            })
            .collect();
        if l.sets.iter().any(|(_, sh)| sh.len() != slot.len()) {
            return fail(format!("{new}: {} parts, the k98 set has other counts", slot.len()));
        }
        l.sets = l.sets.iter().map(|_| (set_name.clone(), slot.clone())).collect();
    }
    out.write(
        &format!("{new}.res"),
        meshdata::write_set(&ms, Kind::Skinned).map_err(|e| perr(format!("{new}: {e:?}")))?,
    );
    Ok(())
}

// ------------------------------------------------------------------------------------------------ shaders

/// A level's Dx9 database names: (entries, parts), as the database holds them.
type DbNames = (Vec<String>, Vec<String>);

/// `wake_shaders.stock_levels()` with their bundles: BFBC2's own levels sorted, Package over Dist.
fn stock_levels(game: &Path) -> Vec<(String, String)> {
    let mut out: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for top in [
        game.join("Dist").join("win32").join("levels"),
        game.join("Package").join("levels"),
    ] {
        let Ok(rd) = std::fs::read_dir(&top) else { continue };
        for e in rd.flatten() {
            let p = e.path().join("level-00.fbrb");
            if p.is_file() {
                out.insert(
                    e.file_name().to_string_lossy().to_lowercase(),
                    p.to_string_lossy().into_owned(),
                );
            }
        }
    }
    out.into_iter()
        .filter(|(lv, _)| !WW2_LEVELS.contains(&lv.as_str()) && !lv.starts_with("ons_") && !lv.starts_with("opfor_"))
        .collect()
}

/// A level's Dx9 database (`shaderdb.load('level:' + lv, 9)`): its names, or `None` where load raises.
fn level_db(lv: &str, bundle: &str) -> Option<DbNames> {
    use x360_frostbite::fbrb;
    let h = fbrb::entries_path(bundle).ok()?;
    let dbs: Vec<(String, String)> = h
        .entries
        .iter()
        .filter(|e| e.type_name.ends_with("ShaderDatabase") && !e.is_deleted())
        .map(|e| (e.name.clone(), e.type_name.clone()))
        .collect();
    let name = x360_frostbite_shaders::shaderdb::open::pick_database(bundle, &dbs, 9, None, lv)?.ok()?;
    let data = fbrb::read_path_uncached(bundle, &[name.as_str()])
        .ok()?
        .into_iter()
        .next()?;
    let be = x360_frostbite_shaders::shaderdb::is_big_endian(&data);
    let db = x360_frostbite_shaders::shaderdb::parse(&data, 9, be).ok()?;
    let s = |n: &x360_frostbite_shaders::shaderdb::Named<'_>| n.name.iter().map(|&c| char::from(c)).collect::<String>();
    Some((db.entries.iter().map(s).collect(), db.parts.iter().map(s).collect()))
}

/// `donor_db(prefix)`: the first stock level whose Dx9 database has entries under `prefix`.
fn donor_db<'a>(
    levels: &[(String, String)],
    dbs: &'a mut HashMap<String, Option<DbNames>>,
    prefix: &str,
) -> Result<(String, &'a DbNames), Bf1943Error> {
    let want = format!("{prefix}/");
    let mut hit = None;
    for (lv, bundle) in levels {
        let d = dbs.entry(lv.clone()).or_insert_with(|| level_db(lv, bundle));
        if d.as_ref().is_some_and(|(e, _)| e.iter().any(|n| n.starts_with(&want))) {
            hit = Some(lv.clone());
            break;
        }
    }
    let Some(lv) = hit else {
        return fail(format!("{prefix}: no level database has its shader entries"));
    };
    let d = dbs
        .get(&lv)
        .and_then(Option::as_ref)
        .ok_or_else(|| perr("donor database"))?;
    Ok((lv, d))
}

/// `shader_list(lods_names)` as `json.dump(..., indent=1)` writes it (`shaders_type38.json`).
fn shader_list(game: &Path, lods_names: &[(String, Vec<Vec<String>>)]) -> Result<Vec<u8>, Bf1943Error> {
    let levels = stock_levels(game);
    let mut dbs: HashMap<String, Option<DbNames>> = HashMap::new();
    let (lv870, d870) = {
        let (lv, d) = donor_db(&levels, &mut dbs, N870)?;
        (lv, d.clone())
    };
    let (lv24, d24) = {
        let (lv, d) = donor_db(&levels, &mut dbs, M40)?;
        (lv, d.clone())
    };
    let find = |d: &DbNames, want: String| -> Result<String, Bf1943Error> {
        let w = want.to_lowercase();
        d.0.iter()
            .find(|n| n.to_lowercase() == w)
            .cloned()
            .ok_or_else(|| perr(format!("StopIteration: {want}")))
    };
    let acc = find(
        &d870,
        format!("{N870}/objects/weapons/handheld/vietnam/common/accessories_main"),
    )?;
    let glass = find(&d24, format!("{M40}/objects/weapons/handheld/vietnam/common/glass"))?;
    let rem = find(&d870, format!("{N870}/{SET_ZONLY}"))?;
    let variants = |d: &DbNames, layout: &str| -> Vec<String> {
        let w = format!("{}/", layout.to_lowercase());
        d.1.iter()
            .filter(|n| n.to_lowercase().starts_with(&w))
            .cloned()
            .collect()
    };
    let (v_main, v_z, v_g) = (
        variants(&d870, LAYOUT_MAIN),
        variants(&d870, LAYOUT_ZONLY),
        variants(&d24, LAYOUT_GLASS),
    );
    let o = |kv: Vec<(&str, PyJson)>| PyJson::Obj(kv.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    let (mut entries, mut parts) = (Vec::new(), Vec::new());
    for (mesh, names) in lods_names {
        let acc_tex = PyJson::Obj(
            ["D", "N", "S"]
                .iter()
                .map(|k| {
                    (
                        format!("Objects/Weapons/Handheld/Vietnam/Common/Accesories_{k}"),
                        PyJson::s(format!("{TEX}{k}")),
                    )
                })
                .collect(),
        );
        entries.push(o(vec![
            ("donor_level", PyJson::s(&lv870)),
            ("donor", PyJson::s(&acc)),
            ("new", PyJson::s(format!("{mesh}/{}", &acc[N870.len() + 1..]))),
            ("textures", acc_tex),
        ]));
        entries.push(o(vec![
            ("donor_level", PyJson::s(&lv24)),
            ("donor", PyJson::s(&glass)),
            ("new", PyJson::s(format!("{mesh}/{}", &glass[M40.len() + 1..]))),
            ("textures", PyJson::Obj(Vec::new())),
        ]));
        entries.push(o(vec![
            ("donor_level", PyJson::s(&lv870)),
            ("donor", PyJson::s(&rem)),
            ("new", PyJson::s(format!("{mesh}/{}", &rem[N870.len() + 1..]))),
            ("textures", PyJson::Obj(Vec::new())),
        ]));
        for (lod, pnames) in names.iter().enumerate() {
            for pn in pnames {
                let (vs, lv) = if pn.ends_with("_ZOnly") {
                    (&v_z, &lv870)
                } else if pn == GLASS {
                    (&v_g, &lv24)
                } else {
                    (&v_main, &lv870)
                };
                for v in vs {
                    let tail = v.rsplit('/').next().unwrap_or("");
                    parts.push(o(vec![
                        ("part", PyJson::s(format!("{mesh}_lod{lod}/{pn}/{tail}"))),
                        ("donor", PyJson::s(v)),
                        ("donor_level", PyJson::s(lv)),
                    ]));
                }
            }
        }
    }
    let doc = o(vec![
        ("entries", PyJson::List(entries)),
        ("parts", PyJson::List(parts)),
        ("textures", PyJson::strs(&["D", "N", "S"].map(|k| format!("{TEX}{k}")))),
    ]);
    Ok(doc.dump(1).into_bytes())
}

// ------------------------------------------------------------------------------------------------ weapons

/// `weapon_partitions(ix, P)`: the ported k98 weapon on each version's mesh, named; the iron-sight ones with the
/// Type 38's iron tree and the Garand's zoom.
fn weapon_partitions(read: &Read<'_>, out: &mut Out) -> Result<(), Bf1943Error> {
    let mesh_old = reference_with(read, K98_MESH, None)?;
    for (key, mesh, weapon, name) in VERSIONS {
        let (mesh, weapon) = (format!("{FOLDER}/{mesh}"), format!("{FOLDER}/{weapon}"));
        let mesh_new = reference_with(read, K98_MESH, Some(&mesh))?;
        let mut cmds = vec![
            format!("replace={mesh_old}|{mesh_new}"),
            rifles::named(read, K98_WEAPON, &weapon, name)?,
        ];
        let mut want = vec![mesh_new];
        if key != "scoped" {
            let tree_new = reference_with(read, K98_TREE, Some(TYPE38_IRON_TREE))?;
            cmds.push(format!("replace={}|{tree_new}", reference_with(read, K98_TREE, None)?));
            want.push(tree_new);
        }
        let mut d = anims::edit_with(read, K98_WEAPON, &weapon, &cmds, &[], out)?;
        if key != "scoped" {
            d = rifles::zoom_like(&d, read, GARAND_WEAPON, None, &weapon)?;
            out.write(&format!("{weapon}.dbx"), d.clone());
        }
        rifles::check(&d, &weapon, name, &want, None, out)?;
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------ main

/// The `type38` root (`type38.main` less its pictures) into `out`. `read`: `scopes.Ported` (the `bf1943` root over
/// the game copy); `model` and `bayonet`: the Type 38's and Type 30's glTF binaries; `game`: the game copy (its
/// levels' shader databases for the shader list).
///
/// # Errors
/// See the steps.
pub fn build(
    ctx: &Ctx<'_>,
    read: &Read<'_>,
    model: &[u8],
    bayonet: &[u8],
    game: &Path,
    out: &mut Out,
) -> Result<(), Bf1943Error> {
    let poser = Poser::new(read)?;
    let idle = Poser::tracks(read, "1P_Idle1")?;
    let s0 = k98_lod(ctx, read, 0)?;
    let k = decoded(&s0, "jntWpn_1_TnTShader1")?;
    let glass_k98 = decoded(&s0, GLASS)?;
    let k98_shown = poser.place(&k.pos, &k.bone, &idle, 0.0, false);
    let parts = super::glb::load(model).map_err(perr)?;
    let t38: Vec<Vec<V3>> = parts.iter().map(|p| turn(&p.positions)).collect();
    let kz = knob(&of_bone(&k98_shown, &k.bone, BOLT));
    let tz = knob(t38.get(MODEL_BOLT).ok_or_else(|| perr("the model has no bolt mesh"))?);
    let (ky, _) = bore(&of_bone(&k98_shown, &k.bone, RIFLE));
    let all: Vec<V3> = t38.concat();
    let (ty, _) = bore(&all);
    let off = [0.0, ky - ty + SIGHT_DROP, kz[2] - tz[2]];
    out.say(format!("fit: up {:+.4}, forward {:+.4}", off[1], off[2]));
    let (_, kbox) = extras(&k);
    let at = atlas(read, model, bayonet, kbox)?;
    let size = at.d.h;
    let body = model_geo(&parts, off, kz)?;
    let body_rifle = of_bone(&body.pos, &body.bone, RIFLE);
    let (by, muzzle) = bore(&body_rifle);
    let barrel_top = body
        .pos
        .iter()
        .filter(|v| v[2] > muzzle - 0.01 && v[0].abs() < 0.004 && v[1] < by + 0.02)
        .map(|v| v[1])
        .fold(f64::NEG_INFINITY, f64::max);
    let ex = k98_extras(&k, size, &at.k98);
    let metal = metal_area(&at.d)?;
    let (scope, glass) = scope_parts(&k, &glass_k98, metal);
    let sc_shown = Geo {
        pos: poser.place(&scope.pos, &scope.bone, &idle, 0.0, false),
        ..scope
    };
    let shown: [(&str, Geo); 3] = [
        ("iron", body.clone()),
        ("scoped", geo::add(&body, &sc_shown)),
        (
            "bayonet",
            geo::add(&body, &bayonet_geo(bayonet, muzzle, barrel_top, &at.slots)?),
        ),
    ];
    let mut lods_names: Vec<(String, Vec<Vec<String>>)> = Vec::new();
    for (key, mesh, _, _) in VERSIONS {
        let Some((_, g)) = shown.iter().find(|(k, _)| *k == key) else {
            continue;
        };
        let g = geo::add(&poser.stored(g, &idle), &ex);
        let lods = build_lods(ctx, read, &g, (key == "scoped").then_some(&glass))?;
        let mesh = format!("{FOLDER}/{mesh}");
        write_mesh(read, &mesh, &lods, out)?;
        out.say(format!(
            "{mesh}: LOD triangles {:?}, {:?} bytes",
            lods.iter().map(|l| l.2).collect::<Vec<_>>(),
            lods.iter().map(|l| l.0.len()).collect::<Vec<_>>()
        ));
        lods_names.push((mesh, lods.into_iter().map(|l| l.3).collect()));
    }
    for (k, img) in [("D", dice_diffuse(&at.d)), ("N", at.n.clone()), ("S", at.s.clone())] {
        let normal = k == "N";
        let tex = texture(&img, normal).ok_or_else(|| perr(format!("{TEX}{k}: texwrite")))?;
        out.write(&format!("{TEX}{k}.res"), tex);
    }
    out.write("shaders_type38.json", shader_list(game, &lods_names)?);
    weapon_partitions(read, out)?;
    let _ = B;
    Ok(())
}

/// `texwrite.texture(img, 'normal' | 'color')`: DXT1, every level down to 1 x 1.
#[must_use]
pub fn texture(img: &Pic, normal: bool) -> Option<Vec<u8>> {
    let im = texwrite::Image {
        w: img.w,
        h: img.h,
        ch: img.ch,
        px: img.px.clone(),
    };
    let lv = texwrite::levels(&im, normal, 3)?;
    let data: Vec<Vec<u8>> = lv
        .iter()
        .map(|l| texwrite::Prepared::new(l, texwrite::Encoding::Dxt1).map(|p| p.encode()))
        .collect::<Option<Vec<_>>>()?;
    let refs: Vec<&[u8]> = data.iter().map(Vec::as_slice).collect();
    texwrite::resource(
        if normal { 18 } else { 0 },
        u32::from(!normal),
        img.w as u32,
        img.h as u32,
        &refs,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: M3 = [[0.1, -0.7, 0.3], [1.3, 0.2, -0.9], [0.05, 0.77, 0.4]];
    const BM: M3 = [[0.9, 0.11, -0.2], [0.33, -1.4, 0.6], [0.7, 0.25, 1.1]];

    #[test]
    fn products_pinned_to_numpy() {
        // NumPy 2.5 / OpenBLAS 0.3.34 on the oracle machine: `a @ b`, `a @ v`, a picture times a 3-vector
        let mm_bits: [u64; 9] = [
            0x3fb1_a9fb_e76c_8b43,
            0x3ff1_0e56_0418_9374,
            0xbfbc_28f5_c28f_5c24,
            0x3fe3_645a_1cac_0833,
            0xbfd7_2b02_0c49_ba5e,
            0xbff2_147a_e147_ae15,
            0x3fe2_87fc_b923_a29d,
            0xbfef_1eb8_51eb_851f,
            0x3fec_8b43_9581_0626,
        ];
        let got: Vec<u64> = mm(&A, &BM).iter().flatten().map(|v| v.to_bits()).collect();
        assert_eq!(got, mm_bits);
        let mv_bits: [u64; 3] = [0x3fe7_ced9_1687_2b02, 0xbfe1_db22_d0e5_6042, 0xbfb7_03af_b7e9_0ff5];
        assert_eq!(mv(&A, &[0.31, -0.62, 0.93]).map(f64::to_bits), mv_bits);
        let w = [0.299, 0.587, 0.114];
        assert_eq!(dot3([200.0, 13.0, 77.0], w).to_bits(), 0x4053_0d60_4189_374c);
        assert_eq!(dot3([3.0, 250.0, 128.0], w).to_bits(), 0x4064_47a5_e353_f7cf);
    }

    #[test]
    fn subset_renumbers_in_index_order() {
        let g = geo::new(
            vec![[0.0; 3], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [3.0, 0.0, 0.0]],
            vec![[0.0, 1.0, 0.0]; 4],
            vec![[0.0; 2]; 4],
            vec![[0, 1, 2], [3, 2, 1]],
            RIFLE,
        );
        let s = subset(&g, &[[3, 2, 1]]);
        assert_eq!(s.tris, vec![[2, 1, 0]]);
        assert_eq!(s.pos.len(), 3);
    }
}
