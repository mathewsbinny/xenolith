//! `type100.py`: the Type 100 Flamethrower, Vietnam's M2 with its fuel tanks changed toward the Japanese Type 100's
//! (the `type100` root). In each third-person LOD the M2's two tanks on the back bone come out; two tall outer tanks
//! (copies of the M2's tall one, narrowed, their body texture squeezed onto the plain paint) and a bulging middle
//! tank (a lathe) go in, normals recomputed welded by position; the caps follow the outer tops and the gauge the
//! middle one. The first-person mesh is the M2's under the new name; the weapon is the M2's partition named Type100
//! Flamethrower on the new meshes; `shaders_type100.json` lists the M2's entries under the new names. The pictures
//! and the shader list's dry run are not made.

#![allow(
    clippy::indexing_slicing,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::float_cmp,
    clippy::suboptimal_flops,
    clippy::manual_midpoint,
    reason = "the Python reference's names, indexes and float arithmetic in its own order, kept for review against it"
)]

use std::collections::HashMap;

use x360_frostbite::meshdata::Kind;

use super::anims::xml;
use super::attachments::ng;
use super::geo::{self, Geo, M3};
use super::scopes::pieces;
use super::soldiers::perr;
use super::type38::{decoded, subset};
use super::w97::{self, Levels, Lod};
use super::{Ctx, Out, fail, ww2_guid};
use crate::Bf1943Error;

const V: &str = "Objects/Weapons/Handheld/Vietnam/NAM_Flamethrower_M1";
const F: &str = "Objects/Weapons/Handheld/Beach/Jap_Type100_Flamethrower";
const NAME: &str = "Type100 Flamethrower";
const BACK: i64 = 143;
const PARTS3: [(&str, &str); 3] = [
    ("jntWpn_1_Flamethrower_main", "jntWpn_1_Flamethrower_main_ZOnly"),
    ("jntWpn_1_Flamethrower_main_3P", "jntWpn_1_Flamethrower_main_3P_ZOnly"),
    ("jntWpn_1_Flamethrower_main_3P", "jntWpn_1_Flamethrower_main_3P_ZOnly"),
];
/// The M2's tanks' axes (x, z): left, right.
const M2_TANKS: [(f64, f64); 2] = [(-0.238, -0.115), (-0.063, -0.115)];
const MID_X: f64 = -0.1485;
const SPREAD: f64 = 0.12;
const OUTER_R: f64 = 0.068;
const OUTER_Y: (f64, f64) = (1.165, 1.600);
const MID_R: f64 = 0.060;
const MID_Y: (f64, f64) = (1.130, 1.500);
const MID_Z: f64 = -0.130;
const TANK_Z: f64 = -0.115;
const PLAIN: [f64; 4] = [0.79, 0.83, 0.99, 0.99];
const ISLAND: [f64; 4] = [0.0, 0.36, 0.0, 0.545];
const MID_DETAIL: [(usize, usize); 3] = [(12, 12), (8, 8), (6, 5)];

fn stock1() -> String {
    format!("{V}/Flamethrower_Mesh")
}
fn stock3() -> String {
    format!("{V}/Flamethrower_Mesh3P")
}
fn new1() -> String {
    format!("{F}/Type100_Flamethrower_Mesh")
}
fn new3() -> String {
    format!("{F}/Type100_Flamethrower_Mesh3p")
}

/// A piece moved onto a new tank: its triangles, the tank (0 left, 1 right), the axis (x, z), the top.
type Move<'a> = (&'a Vec<usize>, usize, (f64, f64), f64);

/// `classify(g)`: the M2's tanks' triangles (left, right), the small pieces on their tops (`on_left`, `on_right`), the
/// gauge, and the rest.
#[derive(Default)]
struct Classes {
    left: Vec<usize>,
    right: Vec<usize>,
    on_left: Vec<usize>,
    on_right: Vec<usize>,
    gauge: Vec<usize>,
    rest: Vec<usize>,
}

fn classify(g: &Geo) -> Classes {
    let mut out = Classes::default();
    for piece in pieces(&g.pos, &g.tris) {
        let mut used: Vec<usize> = piece.iter().flat_map(|&t| g.tris[t].map(|i| i as usize)).collect();
        used.sort_unstable();
        used.dedup();
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for &u in &used {
            for k in 0..3 {
                lo[k] = lo[k].min(g.pos[u][k]);
                hi[k] = hi[k].max(g.pos[u][k]);
            }
        }
        let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
        if g.bone[g.tris[piece[0]][0] as usize] != BACK {
            out.rest.extend(piece);
            continue;
        }
        let d = |s: usize| (c[0] - M2_TANKS[s].0).hypot(c[2] - M2_TANKS[s].1);
        let side = usize::from(d(1) < d(0));
        let near = d(side) < 0.03;
        let ptp = (0..3).map(|k| hi[k] - lo[k]).fold(f64::NEG_INFINITY, f64::max);
        if near && hi[1] - lo[1] > 0.25 {
            if side == 0 {
                out.left.extend(piece);
            } else {
                out.right.extend(piece);
            }
        } else if near && ptp < 0.08 && lo[1] > 1.58 {
            if side == 1 && hi[1] > 1.64 {
                out.gauge.extend(piece);
            } else if side == 0 {
                out.on_left.extend(piece);
            } else {
                out.on_right.extend(piece);
            }
        } else {
            out.rest.extend(piece);
        }
    }
    out
}

fn sub(g: &Geo, idx: &[usize]) -> Geo {
    let t: Vec<[i64; 3]> = idx.iter().map(|&i| g.tris[i]).collect();
    subset(g, &t)
}

fn min_max(p: &[[f64; 3]]) -> ([f64; 3], [f64; 3]) {
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for v in p {
        for k in 0..3 {
            lo[k] = lo[k].min(v[k]);
            hi[k] = hi[k].max(v[k]);
        }
    }
    (lo, hi)
}

/// `tank(template, axis_new, y_new, radius)` with a constant radius.
fn tank(t: &Geo, axis: (f64, f64), y_new: (f64, f64), radius: f64) -> Geo {
    let (lo, hi) = min_max(&t.pos);
    let (cx, cz) = ((lo[0] + hi[0]) / 2.0, (lo[2] + hi[2]) / 2.0);
    let r0 = (hi[0] - lo[0]).max(hi[2] - lo[2]) / 2.0;
    let k = radius / r0;
    let pos = t
        .pos
        .iter()
        .map(|p| {
            let (dx, dz) = (p[0] - cx, p[2] - cz);
            let tt = (p[1] - lo[1]) / (hi[1] - lo[1]);
            [axis.0 + dx * k, y_new.0 + tt * (y_new.1 - y_new.0), axis.1 + dz * k]
        })
        .collect();
    let mut uv = t.uv.clone();
    let [u0, u1, v0, v1] = ISLAND;
    let body: Vec<bool> = uv
        .iter()
        .map(|w| w[0] >= u0 && w[0] <= u1 && w[1] >= v0 && w[1] <= v1)
        .collect();
    if body.iter().any(|&b| b) {
        for kk in 0..2 {
            let vals: Vec<f64> = uv.iter().zip(&body).filter(|(_, b)| **b).map(|(w, _)| w[kk]).collect();
            let mn = vals.iter().copied().fold(f64::INFINITY, f64::min);
            let mx = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let ptp = (mx - mn).max(1e-9);
            for (w, b) in uv.iter_mut().zip(&body) {
                if *b {
                    w[kk] = PLAIN[kk] + (w[kk] - mn) / ptp * (PLAIN[kk + 2] - PLAIN[kk]);
                }
            }
        }
    }
    Geo {
        pos,
        nrm: t.nrm.clone(),
        uv,
        tris: t.tris.clone(),
        bone: t.bone.clone(),
    }
}

fn rot_x(a: f64) -> M3 {
    let (c, s) = (a.cos(), a.sin());
    [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]]
}

/// `mid_tank(segments, points)`.
fn mid_tank(segments: usize, points: usize) -> Result<Geo, Bf1943Error> {
    let h = MID_Y.1 - MID_Y.0;
    let mut prof: Vec<[f64; 2]> = geo::linspace(0.0, 1.0, points)
        .into_iter()
        .map(|t| {
            [
                t * h,
                MID_R * (std::f64::consts::PI * 0.95 * t.powf(0.8)).sin().powf(0.55),
            ]
        })
        .collect();
    prof.push([h, 0.0]);
    let g = geo::lathe(&prof, [0.0, 0.0], PLAIN, segments, false).map_err(perr)?;
    let g = geo::moved(&g, [0.0; 3], Some(&rot_x(-std::f64::consts::PI / 2.0)), [0.0; 3]);
    let g = geo::moved(&g, [MID_X, MID_Y.0, MID_Z], None, [0.0; 3]);
    Ok(geo::with_bone(&g, BACK))
}

/// `np.round(x, 5)` as a key (-0 and 0 one key).
fn key5(v: [f64; 3]) -> [u64; 3] {
    v.map(|x| {
        let r = (x * 100_000.0).round_ties_even() / 100_000.0;
        if r == 0.0 { 0 } else { r.to_bits() }
    })
}

/// `renormal(g)`: face normals summed per welded position (`np.add.at` in triangle order, corner by corner),
/// normalised, turned to the old normals' side.
fn renormal(g: &Geo) -> Geo {
    let mut ids: HashMap<[u64; 3], usize> = HashMap::new();
    let key: Vec<usize> = g
        .pos
        .iter()
        .map(|p| {
            let n = ids.len();
            *ids.entry(key5(*p)).or_insert(n)
        })
        .collect();
    let fns: Vec<[f64; 3]> = g
        .tris
        .iter()
        .map(|t| {
            let (a, b, c) = (g.pos[t[0] as usize], g.pos[t[1] as usize], g.pos[t[2] as usize]);
            let (u, w) = (
                [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
                [c[0] - a[0], c[1] - a[1], c[2] - a[2]],
            );
            [
                u[1] * w[2] - u[2] * w[1],
                u[2] * w[0] - u[0] * w[2],
                u[0] * w[1] - u[1] * w[0],
            ]
        })
        .collect();
    let mut acc = vec![[0.0f64; 3]; ids.len()];
    for k in 0..3 {
        for (t, f) in g.tris.iter().zip(&fns) {
            let a = &mut acc[key[t[k] as usize]];
            for q in 0..3 {
                a[q] += f[q];
            }
        }
    }
    let nrm = key
        .iter()
        .zip(&g.nrm)
        .map(|(&kk, old)| {
            let n = acc[kk];
            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-12);
            let n = [n[0] / l, n[1] / l, n[2] / l];
            if n[0] * old[0] + n[1] * old[1] + n[2] * old[2] < 0.0 {
                [-n[0], -n[1], -n[2]]
            } else {
                n
            }
        })
        .collect();
    Geo {
        pos: g.pos.clone(),
        nrm,
        uv: g.uv.clone(),
        tris: g.tris.clone(),
        bone: g.bone.clone(),
    }
}

/// `reshape(g, k)`: LOD k's pack with the Type 100's tanks, and its report.
fn reshape(g: &Geo, k: usize) -> Result<(Geo, String), Bf1943Error> {
    let c = classify(g);
    if c.left.is_empty() || c.right.is_empty() {
        return fail("the M2 tanks were not found");
    }
    let template = sub(g, &c.right);
    let old = [sub(g, &c.left), sub(g, &c.right)];
    let (left_ax, right_ax) = ((MID_X - SPREAD, TANK_Z), (MID_X + SPREAD, TANK_Z));
    let mid = mid_tank(MID_DETAIL[k].0, MID_DETAIL[k].1)?;
    let new = geo::sum([
        &renormal(&tank(&template, left_ax, OUTER_Y, OUTER_R)),
        &renormal(&tank(&template, right_ax, OUTER_Y, OUTER_R)),
        &renormal(&mid),
    ]);
    let mut kept = sub(g, &c.rest);
    let moves: [Move<'_>; 3] = [
        (&c.on_left, 0, left_ax, OUTER_Y.1),
        (&c.on_right, 1, right_ax, OUTER_Y.1),
        (&c.gauge, 1, (MID_X, MID_Z), MID_Y.1),
    ];
    let mut moved = 0;
    for (tris, src, ax, top) in moves {
        if tris.is_empty() {
            continue;
        }
        moved += 1;
        let piece = sub(g, tris);
        let (lo, hi) = min_max(&old[src].pos);
        let (ocx, ocz, otop) = ((lo[0] + hi[0]) / 2.0, (lo[2] + hi[2]) / 2.0, hi[1]);
        kept = geo::add(
            &kept,
            &geo::moved(&piece, [ax.0 - ocx, top - otop, ax.1 - ocz], None, [0.0; 3]),
        );
    }
    let report = format!(
        "{} + {} M2 tank triangles out, 2 x {} + {} in; {moved} cap / gauge pieces moved",
        c.left.len(),
        c.right.len(),
        template.tris.len(),
        mid.tris.len()
    );
    Ok((geo::add(&kept, &new), report))
}

/// `weapon(ix, work)`: the M2's weapon partition under the new name on the new meshes, named.
fn weapon(ctx: &Ctx<'_>, out: &mut Out) -> Result<(), Bf1943Error> {
    let read = |n: &str| ctx.stock(n);
    let (stock_weapon, weapon) = (format!("{V}/NAM_Flamethower_M1"), format!("{F}/Type100_Flamethrower"));
    let data = ctx.stock(&format!("{stock_weapon}.dbx"))?;
    let x = xml(&data, &stock_weapon)?;
    let mut more = Vec::new();
    let mut refs = Vec::new();
    for (stock, new) in [(stock1(), new1()), (stock3(), new3())] {
        let (old_ref, new_ref) = w97::primary_ref(&read, &stock, &new)?;
        if !x.contains(&format!("ref=\"{old_ref}\"")) {
            return fail(format!("{stock_weapon}: no reference to {old_ref}"));
        }
        more.push(format!("replace={old_ref}|{new_ref}"));
        refs.push(new_ref);
    }
    let wd = super::rifles::instances(&x)
        .into_iter()
        .find(|(_, t, _)| t.ends_with("SoldierWeaponData"))
        .map(|(g, _, _)| g)
        .map_or_else(|| fail(format!("{stock_weapon}: no SoldierWeaponData")), Ok)?;
    more.push(format!("setfield={}|Name|{NAME}", ww2_guid(&weapon, &wd)));
    let d = w97::copy_partition(&data, &x, &stock_weapon, &weapon, &more)?;
    let y = xml(&d, &weapon)?;
    if refs.iter().any(|r| !y.contains(&format!("ref=\"{r}\""))) || y.contains("nam_flamethrower_m1/flamethrower_mesh")
    {
        return fail(format!("{weapon}: the M2's meshes left"));
    }
    out.write(&format!("{weapon}.dbx"), d);
    Ok(())
}

/// The `type100` root (`type100.main` less its pictures and the shader list's dry run) into `out`; `levels`: the
/// stock levels' databases (the shader list's donors).
///
/// # Errors
/// A stock mesh or partition missing, an edit refused, no donor database.
pub fn build(ctx: &Ctx<'_>, levels: &mut Levels, out: &mut Out) -> Result<(), Bf1943Error> {
    let read = |n: &str| ctx.stock(n);
    let mut lods3: Vec<Lod> = Vec::new();
    for (k, (main, zonly)) in PARTS3.iter().enumerate() {
        let (_, mut s) = w97::open_lod(ctx, &stock3(), k)?;
        let (g, report) = reshape(&decoded(&s, main)?, k)?;
        let tan = geo::tangents(&g).map_err(perr)?;
        s.replace(main, &ng(&g, &tan)).map_err(perr)?;
        s.replace(zonly, &ng(&g, &tan)).map_err(perr)?;
        let data = s.to_bytes().map_err(perr)?;
        out.say(format!("third person LOD {k}: {report}; {} bytes", data.len()));
        lods3.push((data, s.bounds().map_err(perr)?));
    }
    let (b1, s1) = w97::open_lod(ctx, &stock1(), 0)?;
    let lods1 = vec![(b1, s1.bounds().map_err(perr)?)];
    w97::write_mesh(&read, &new1(), &stock1(), Kind::Skinned, &lods1, true, out)?;
    w97::write_mesh(&read, &new3(), &stock3(), Kind::Skinned, &lods3, true, out)?;
    weapon(ctx, out)?;
    let (mut entries, mut parts) = (Vec::new(), Vec::new());
    for (new, stock) in [(new1(), stock1()), (new3(), stock3())] {
        let (e, p) = levels.shader_list(&new, &stock, &[])?;
        entries.extend(e);
        parts.extend(p);
    }
    out.say(format!(
        "shaders: {} entries, {} part layouts",
        entries.len(),
        parts.len()
    ));
    out.write("shaders_type100.json", w97::shader_json(entries, parts, &[]));
    Ok(())
}
