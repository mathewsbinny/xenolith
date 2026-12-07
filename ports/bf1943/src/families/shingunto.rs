//! `shingunto.py`: the Shin Gunto repainted (the `shingunto` root). DICE's diffuse map leaves 87 % of its texels
//! empty (DXT1 1-bit alpha off); the repaint fills them region by region (each triangle rasterised in texture space,
//! its region from where it lies along the sword) and shades the paint with the normal map's relief: the blade's
//! steel continued row by row, brass, iron and bronze fittings, the handle wrap's cord and rayskin from the normal
//! map's lattice, the menuki flowers; the rest grown outward, then dark iron. The WW2 copy of the sword's mesh
//! draws it (the same LODs, its own shader set; `shaders_shingunto.json` clones the stock entry with the diffuse
//! renamed); `diffuse.npy` keeps the repaint for the pictures. The pictures and the dry run are not made.
//!
//! Every value is NumPy's: its PCG64 draws ([`super::nprng`]), `cumsum` box blurs ([`super::grime`]'s), a texel
//! times the light in `OpenBLAS` `dgemv`'s order, sequential three-channel sums, `quantile`'s linear interpolation.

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
    clippy::needless_range_loop,
    clippy::too_many_lines,
    reason = "the Python reference's names, indexes and float arithmetic in its own order, kept for review against it"
)]

use x360_frostbite::meshdata::Kind;
use x360_frostbite::picture::Pic;
use x360_frostbite::texwrite;
use x360_frostbite_shaders::meshview;

use super::grime::{self, Img, blur, dot3};
use super::nprng::Rng;
use super::soldiers::perr;
use super::w97::{self, Levels};
use super::{Ctx, Out, fail};
use crate::Bf1943Error;

const FOLDER: &str = "Objects/Weapons/Handheld/Beach/Jap_ShinGunto_Knife";
const PAINT_IRON: [f64; 3] = [54.0, 54.0, 58.0];
const PAINT_BRONZE: [f64; 3] = [76.0, 62.0, 46.0];
const PAINT_BRASS: [f64; 3] = [158.0, 124.0, 62.0];
const PAINT_CORD: [f64; 3] = [60.0, 41.0, 28.0];
const PAINT_SKIN: [f64; 3] = [206.0, 197.0, 172.0];
const BLADE: u8 = 1;
const HABAKI: u8 = 2;
const TSUBA: u8 = 3;
const FUCHI: u8 = 4;
const WRAP: u8 = 5;
const MENUKI: u8 = 6;
const KASHIRA: u8 = 7;
const WRAP_BOX: [f64; 4] = [0.0, 0.6, 0.77, 1.0];
const MENUKI_U: [f64; 3] = [0.451, 0.513, 0.574];
const MENUKI_V: f64 = 0.783;
const MENUKI_R: (f64, f64) = (0.028, 0.058);
const HABAKI_BOXES: [[f64; 4]; 2] = [[0.36, 0.14, 0.68, 0.33], [0.32, 0.10, 0.36, 0.34]];
/// The grime pass's label for the repaint.
pub const GRIME_LABEL: &str = "Shin Gunto repaint";

fn stock() -> String {
    format!("{FOLDER}/Jap_ShinGunto_knife_Mesh")
}
fn ww2_mesh() -> String {
    format!("{FOLDER}/Jap_ShinGunto_Knife_WW2_Mesh")
}
fn dm_name() -> String {
    format!("{FOLDER}/Textures/Jap_ShinGunto_Knife_Dm")
}
fn nm_name() -> String {
    format!("{FOLDER}/Textures/Jap_ShinGunto_Knife_Nm")
}
/// The repainted diffuse's name (in the `shingunto` root, `.res`).
#[must_use]
pub fn ww2_dm() -> String {
    format!("{FOLDER}/Textures/Jap_ShinGunto_WW2_Dm")
}

fn inside(b: [f64; 4], c: [f64; 2]) -> bool {
    b[0] < c[0] && c[0] < b[2] && b[1] < c[1] && c[1] < b[3]
}

/// `region(cz, cuv)`.
fn region(cz: f64, cuv: [f64; 2]) -> u8 {
    if HABAKI_BOXES.iter().any(|&b| inside(b, cuv)) {
        HABAKI
    } else if cz > 0.0 {
        BLADE
    } else if cz > -0.0115 {
        HABAKI
    } else if cz >= -0.040 {
        TSUBA
    } else if cz > -0.068 {
        FUCHI
    } else if cz >= -0.200 {
        if inside(WRAP_BOX, cuv) { WRAP } else { MENUKI }
    } else {
        KASHIRA
    }
}

/// `labels(p, w, h)`: each texel's region (0: no triangle).
fn labels(p: &meshview::Part, w: usize, h: usize) -> Result<Vec<u8>, Bf1943Error> {
    let Some(uvs) = p.uvs.as_ref() else {
        return fail("the sword has no texture coordinates");
    };
    let mut lab = vec![0u8; w * h];
    let (wf, hf) = (w as f64, h as f64);
    for t in &p.indices {
        let t = t.map(|i| i as usize);
        let q: [[f64; 2]; 3] = t.map(|i| [f64::from(uvs[i][0]) * wf, f64::from(uvs[i][1]) * hf]);
        let pz = t.map(|i| f64::from(p.positions[i][2]));
        let cz = (pz[0] + pz[1] + pz[2]) / 3.0;
        let cu = |k: usize| (f64::from(uvs[t[0]][k]) + f64::from(uvs[t[1]][k]) + f64::from(uvs[t[2]][k])) / 3.0;
        let r = region(cz, [cu(0), cu(1)]);
        let mn = |k: usize| q[0][k].min(q[1][k]).min(q[2][k]);
        let mx = |k: usize| q[0][k].max(q[1][k]).max(q[2][k]);
        let (x0, y0) = ((mn(0).floor() as i64).max(0), (mn(1).floor() as i64).max(0));
        let (x1, y1) = (
            (mx(0).ceil() as i64).min(w as i64 - 1),
            (mx(1).ceil() as i64).min(h as i64 - 1),
        );
        if x1 < x0 || y1 < y0 {
            continue;
        }
        let ([ax, ay], [bx, by], [cx, cy]) = (q[0], q[1], q[2]);
        let d = (by - cy) * (ax - cx) + (cx - bx) * (ay - cy);
        if d.abs() < 1e-9 {
            continue;
        }
        for y in y0..=y1 {
            let yy = y as f64 + 0.5;
            for x in x0..=x1 {
                let xx = x as f64 + 0.5;
                let l1 = ((by - cy) * (xx - cx) + (cx - bx) * (yy - cy)) / d;
                let l2 = ((cy - ay) * (xx - cx) + (ax - cx) * (yy - cy)) / d;
                if l1 >= -0.02 && l2 >= -0.02 && 1.0 - l1 - l2 >= -0.02 {
                    lab[y as usize * w + x as usize] = r;
                }
            }
        }
    }
    Ok(lab)
}

fn clip(x: f64, lo: f64, hi: f64) -> f64 {
    x.max(lo).min(hi)
}

/// `np.quantile(v, q)` (linear).
fn quantile(mut v: Vec<f64>, q: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    let vi = (v.len() - 1) as f64 * q;
    let pi = vi.floor();
    let i = pi as usize;
    let (a, b) = (v[i], v[(i + 1).min(v.len() - 1)]);
    let g = vi - pi;
    let diff = b - a;
    if g >= 0.5 { b - diff * (1.0 - g) } else { a + diff * g }
}

fn plane(h: usize, w: usize, v: Vec<f64>) -> Img {
    Img { h, w, c: 1, v }
}

/// `repaint(dm, nm, lab, empty)`: the diffuse with the empty texels (and the whole wrap) painted.
fn repaint(dm: &Img, nm: &Img, lab: &[u8], empty: &[bool]) -> Vec<u8> {
    let (h, w) = (dm.h, dm.w);
    let n_px = h * w;
    let l0 = [-0.35f64, 0.45, 0.82];
    let ln = (l0[0] * l0[0] + l0[1] * l0[1] + l0[2] * l0[2]).sqrt();
    let light = l0.map(|v| v / ln);
    let mut n = vec![[0.0f64; 3]; n_px];
    let mut shade = vec![0.0f64; n_px];
    for i in 0..n_px {
        let mut v = [0.0; 3];
        for k in 0..3 {
            v[k] = nm.v[i * 3 + k] / 127.5 - 1.0;
        }
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
        v = v.map(|x| x / l);
        n[i] = v;
        shade[i] = clip(0.42 + 0.72 * clip(dot3(v, light), 0.0, 1.0), 0.3, 1.15);
    }
    let mut rng = Rng::new(1945);
    let grain = rng.normals(0.0, 1.0, n_px);
    let mut out = dm.v.clone();
    let paint: Vec<bool> = (0..n_px).map(|i| empty[i] || lab[i] == WRAP).collect();
    let blade: Vec<bool> = lab.iter().map(|&l| l == BLADE).collect();
    let steel_ok: Vec<bool> = (0..n_px)
        .map(|i| blade[i] && !empty[i] && dm.v[i * 3] + dm.v[i * 3 + 1] + dm.v[i * 3 + 2] > 60.0)
        .collect();
    let median_of = |idx: &mut dyn Iterator<Item = usize>| -> [f64; 3] {
        let px: Vec<usize> = idx.collect();
        std::array::from_fn(|k| super::geo::median(&px.iter().map(|&i| dm.v[i * 3 + k]).collect::<Vec<_>>()))
    };
    let steel = if steel_ok.iter().any(|&b| b) {
        median_of(&mut (0..n_px).filter(|&i| steel_ok[i]))
    } else {
        [150.0, 152.0, 156.0]
    };
    let mut rows = vec![steel; h];
    for y in 0..h {
        if (0..w).filter(|&x| steel_ok[y * w + x]).count() > 8 {
            rows[y] = median_of(&mut (0..w).map(|x| y * w + x).filter(|&i| steel_ok[i]));
        }
    }
    let _discarded = rng.normals(0.0, 1.0, n_px);
    let streak = rng.normals(0.0, 4.0, h);
    for i in 0..n_px {
        if paint[i] && blade[i] {
            let y = i / w;
            for k in 0..3 {
                let fill = rows[y][k] + streak[y] + grain[i] * 2.0;
                out[i * 3 + k] = fill * (0.85 + 0.15 * shade[i]);
            }
        }
    }
    for (code, p) in [
        (HABAKI, PAINT_BRASS),
        (TSUBA, PAINT_IRON),
        (FUCHI, PAINT_BRONZE),
        (KASHIRA, PAINT_BRONZE),
        (MENUKI, PAINT_BRASS),
    ] {
        for i in 0..n_px {
            if paint[i] && lab[i] == code {
                for k in 0..3 {
                    out[i * 3 + k] = p[k] * shade[i] + grain[i] * 4.0;
                }
            }
        }
    }
    let tilt = plane(h, w, n.iter().map(|v| (v[0] * v[0] + v[1] * v[1]).sqrt()).collect());
    let cordness = blur(&blur(&tilt, 5), 2);
    let wrap: Vec<bool> = lab.iter().map(|&l| l == WRAP).collect();
    let t = if wrap.iter().any(|&b| b) {
        quantile((0..n_px).filter(|&i| wrap[i]).map(|i| cordness.v[i]).collect(), 0.45)
    } else {
        0.2
    };
    let nx = blur(&plane(h, w, n.iter().map(|v| v[0]).collect()), 2);
    let skin = blur(&plane(h, w, rng.randoms(n_px)), 1);
    for i in 0..n_px {
        if !wrap[i] {
            continue;
        }
        let (y, x) = (i / w, i % w);
        let cord = clip((cordness.v[i] - t) / 0.025 + 0.5, 0.0, 1.0);
        let twist = 0.92 + 0.10 * clip(nx.v[i] * 2.0, -1.0, 1.0);
        let skin_bump = 0.88 + 0.22 * skin.v[i];
        let (xx, yy) = (x as f64 + 0.5, y as f64 + 0.5);
        let mut disc = 0.0f64;
        for cu in MENUKI_U {
            let d = ((xx / w as f64 - cu) / MENUKI_R.0).hypot((yy / h as f64 - MENUKI_V) / MENUKI_R.1);
            disc = disc.max(clip((1.0 - d) / 0.12, 0.0, 1.0));
        }
        for k in 0..3 {
            let col = cord * PAINT_CORD[k] * shade[i] * twist + (1.0 - cord) * PAINT_SKIN[k] * skin_bump * shade[i];
            let col = disc * PAINT_BRASS[k] * shade[i] + (1.0 - disc) * col;
            out[i * 3 + k] = col + grain[i] * 3.0;
        }
    }
    let mut done: Vec<bool> = (0..n_px).map(|i| !(empty[i] && lab[i] == 0)).collect();
    for _ in 0..6 {
        let dn = blur(&plane(h, w, done.iter().map(|&b| f64::from(u8::from(b))).collect()), 1);
        let grow: Vec<bool> = (0..n_px).map(|i| !done[i] && dn.v[i] > 0.0).collect();
        if !grow.iter().any(|&b| b) {
            break;
        }
        let masked = Img {
            h,
            w,
            c: 3,
            v: (0..n_px * 3)
                .map(|j| out[j] * f64::from(u8::from(done[j / 3])))
                .collect(),
        };
        let acc = blur(&masked, 1);
        for i in 0..n_px {
            if grow[i] {
                let cnt = dn.v[i].max(1e-6);
                for k in 0..3 {
                    out[i * 3 + k] = acc.v[i * 3 + k] / cnt;
                }
                done[i] = true;
            }
        }
    }
    for i in 0..n_px {
        if !done[i] {
            out[i * 3..i * 3 + 3].copy_from_slice(&PAINT_IRON);
        }
    }
    out.iter().map(|&v| clip(v, 0.0, 255.0) as u8).collect()
}

/// `np.save(path, a)` of an `(h, w, 3)` `uint8` array (format 1.0).
fn npy(px: &[u8], h: usize, w: usize) -> Vec<u8> {
    let mut d = format!("{{'descr': '|u1', 'fortran_order': False, 'shape': ({h}, {w}, 3), }}");
    while (10 + d.len() + 1) % 64 != 0 {
        d.push(' ');
    }
    d.push('\n');
    let mut out = b"\x93NUMPY\x01\x00".to_vec();
    out.extend((d.len() as u16).to_le_bytes());
    out.extend(d.as_bytes());
    out.extend(px);
    out
}

/// The `shingunto` root (`shingunto.main` less its pictures and dry run) into `out`.
///
/// # Errors
/// A stock texture or mesh missing, no donor database, the encoder refusing.
pub fn build(ctx: &Ctx<'_>, levels: &mut Levels, out: &mut Out) -> Result<(), Bf1943Error> {
    let read = |n: &str| ctx.stock(n);
    let db = ctx.stock(&format!("{}.res", dm_name().to_lowercase()))?;
    let nb = ctx.stock(&format!("{}.res", nm_name().to_lowercase()))?;
    let dm = grime::decode(&db)?;
    let nm = grime::decode(&nb)?.rgb;
    let (h, w) = (dm.rgb.h, dm.rgb.w);
    let empty: Vec<bool> = match texwrite::alpha1(&db[texwrite::HEADER..], dm.header[4] as usize, dm.header[5] as usize)
    {
        Some(a) => (0..h * w)
            .map(|i| a[(i / w) * dm.header[4] as usize + i % w] == 0)
            .collect(),
        None => vec![false; h * w],
    };
    let mesh = meshview::load_mesh(ctx.ix, &stock().to_lowercase(), 0).map_err(perr)?;
    let Some(part) = mesh.parts.first() else {
        return fail(format!("{}: no part", stock()));
    };
    let lab = labels(part, w, h)?;
    let new = repaint(&dm.rgb, &nm, &lab, &empty);
    let pic = Pic {
        w,
        h,
        ch: 3,
        px: new.clone(),
    };
    let tex = super::type38::texture(&pic, false).ok_or_else(|| perr(format!("{}: texwrite", ww2_dm())))?;
    out.write(&format!("{}.res", ww2_dm()), tex);
    out.write("diffuse.npy", npy(&new, h, w));
    let empties = empty.iter().filter(|&&b| b).count();
    out.say(format!("empty texels {:.1}%", 100.0 * empties as f64 / (h * w) as f64));
    let mut lods = Vec::new();
    let mut k = 0;
    while let Some(b) = ctx.game_read(&format!("{}_lod{k}_data.res", stock()).to_lowercase()) {
        lods.push((b, [0.0; 6]));
        k += 1;
    }
    w97::write_mesh(&read, &ww2_mesh(), &stock(), Kind::Skinned, &lods, false, out)?;
    let renames = [(dm_name(), ww2_dm())];
    let (entries, parts) = levels.shader_list(&ww2_mesh(), &stock(), &[("jap_shingunto_knife", &renames)])?;
    out.say(format!(
        "{}: {k} LODs; shader entries {}, part layouts {}",
        ww2_mesh(),
        entries.len(),
        parts.len()
    ));
    out.write("shaders_shingunto.json", w97::shader_json(entries, parts, &[ww2_dm()]));
    Ok(())
}
