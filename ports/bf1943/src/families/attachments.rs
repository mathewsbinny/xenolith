//! `attachments.py`: the bayonets, rifle grenades and scopes of the WW2 rifles (the `meshes` root). BFBC2's M1
//! Garand and Type 5 meshes carry 1-8 triangle stubs where DICE cut their bayonet, launcher and grenade parts;
//! each variant mesh is the stock one with those stubs filled: DICE's own bayonet from Battlefield 1943 (on the
//! Garand), the Type 30 from the CC-BY model (on the Type 5), the modelled M7 launcher and M1A2 adapter with the
//! game's grenade projectiles, the anti-tank and smoke rounds (`rifle_grenades.py`), and the k98's scope from
//! Battlefield 1943 (`scopes.scope_geo`) with its lens as a part of its own drawn with the M40's weapon glass.
//!
//! The defaults of the Python (`--bayonets dice --grenades modelled`) are what the rebuild ran; the preview page and
//! pictures are not made.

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
use std::fmt::Write as _;
use std::sync::LazyLock;

use frostbite_core::dbx::{self as fdbx, Body};
use regex::Regex;
use x360_frostbite::eigh3;
use x360_frostbite::meshdata::{self, Kind};
use x360_frostbite::shapes::{self, ddot};
use x360_frostbite::skinmesh::{self, NewGeo, SkinnedLod};
use x360_frostbite_shaders::meshview::{self, Index};

use super::anims::{self, dbxedit_run, xml};
use super::geo::{self, Geo, M3};
use super::scopes::{self, Which3};
use super::{Ctx, Out, Src, fail, rgrenades, ww2_guid};
use crate::Bf1943Error;
use x360_frostbite::granny::edit as gedit;

/// The weapons' folder.
pub const BEACH: &str = "Objects/Weapons/Handheld/Beach";
/// jntWpn_1: the rifle bone.
pub const RIFLE: i64 = 10;
/// jntWpn_7: the grenade bone.
pub const GRENADE_BONE: i64 = 40;
/// jntWpn_7's offset from jntWpn_1 with a grenade loaded.
pub const REST_7: [f64; 3] = [0.0, 0.0973, 1.4162];
/// The barrel's axis (x, y); both rifles.
pub const BORE: [f64; 2] = [0.0, 1.1985];
/// The muzzle face's z.
pub const MUZZLE: f64 = 1.1403;

const KNIFE_BLADE: [f64; 4] = [0.93, 0.04, 0.02, 0.28];
const KNIFE_SPINE: [f64; 4] = [0.60, 0.33, 0.94, 0.39];
const KNIFE_GRIP: [f64; 4] = [0.01, 0.31, 0.49, 0.66];
const KNIFE_GUARD: [f64; 4] = [0.505, 0.31, 0.575, 0.72];
const KNIFE_METAL: [f64; 4] = [0.20, 0.06, 0.60, 0.24];
const GARAND_M7: [f64; 4] = [0.565, 0.78, 0.615, 0.99];
const GARAND_M1A2_TUBE: [f64; 4] = [0.648, 0.03, 0.712, 0.355];
const GARAND_M1A2_PLAIN: [f64; 4] = [0.650, 0.035, 0.700, 0.09];
const GARAND_M1A2_CLAWS: [f64; 4] = [0.56, 0.47, 0.64, 0.60];

/// The Type 30 bayonet's model in bfo's `assets/ww2` (CC-BY, swordmanck).
pub const TYPE30_GLB: &str = "models/type30/late_wwii_arisaka_type_30.glb";
const TYPE30_LENGTH: f64 = 0.514;

type R = Result<Geo, Bf1943Error>;

fn perr(e: impl std::fmt::Display) -> Bf1943Error {
    Bf1943Error::Pipeline(e.to_string())
}

// ------------------------------------------------------------------------------------------------ models

fn disc(cz: f64, cy: f64, r: f64) -> Vec<[f64; 2]> {
    let n = 8.0;
    (0..8)
        .map(|k| {
            let a = 2.0 * std::f64::consts::PI * f64::from(k) / n;
            [cz + r * a.cos(), cy + r * a.sin()]
        })
        .collect()
}

fn slab<F: Fn(f64, f64) -> f64>(
    o: &[[f64; 2]],
    half: F,
    side: [f64; 4],
    bx: [f64; 4],
    edge: [f64; 4],
    axis_x: bool,
    center: f64,
) -> Geo {
    shapes::extrude(o, half, side, bx, edge, axis_x, center)
}

/// `m1905_grip(z_pom, z_guard, y0, y1, wood, wood_edge, steel)`: the M1905's grip - walnut panels on a steel tang,
/// the bird's-head pommel with its release button, two screws a side.
#[must_use]
pub fn m1905_grip(
    z_pom: f64,
    z_guard: f64,
    y0: f64,
    y1: f64,
    wood: [f64; 4],
    wood_edge: [f64; 4],
    steel: [f64; 4],
) -> Geo {
    let (zr, zf) = (z_pom + 0.020, z_guard - 0.006);
    let mid = (zr + zf) / 2.0;
    let panel = [
        [zf, y1 - 0.003],
        [zr, y1 - 0.003],
        [zr, y0 + 0.005],
        [zr + 0.012, y0 + 0.0015],
        [mid, y0 + 0.0005],
        [zf - 0.012, y0 + 0.0015],
        [zf, y0 + 0.004],
    ];
    let mut g = slab(&panel, |_, _| 0.0084, wood, [zr, y1, zf, y0], wood_edge, true, 0.0);
    let tang = [
        [z_guard - 0.002, y1],
        [zr - 0.002, y1],
        [zr - 0.002, y0 + 0.002],
        [z_guard - 0.002, y0 + 0.002],
    ];
    g = geo::add(
        &g,
        &slab(&tang, |_, _| 0.0035, steel, [zr, y1, z_guard, y0], steel, true, 0.0),
    );
    let pommel = [
        [zr, y1],
        [z_pom + 0.004, y1],
        [z_pom, y1 - 0.005],
        [z_pom - 0.002, y0 + 0.006],
        [z_pom + 0.001, y0 - 0.002],
        [z_pom + 0.008, y0 - 0.003],
        [zr, y0 + 0.004],
    ];
    g = geo::add(
        &g,
        &slab(&pommel, |_, _| 0.0092, steel, [z_pom, y1, zr, y0], steel, true, 0.0),
    );
    let ym = (y0 + y1) / 2.0;
    g = geo::add(
        &g,
        &slab(
            &disc(z_pom + 0.010, ym + 0.002, 0.0028),
            |_, _| 0.0012,
            steel,
            [z_pom, y1, zr, y0],
            steel,
            true,
            0.0092 + 0.0010,
        ),
    );
    for z in [zr + 0.020, zf - 0.020] {
        for side in [1.0, -1.0] {
            g = geo::add(
                &g,
                &slab(
                    &disc(z, ym, 0.0026),
                    |_, _| 0.0004,
                    steel,
                    [z_pom, y1, zr, y0],
                    steel,
                    true,
                    side * (0.0084 + 0.0003),
                ),
            );
        }
    }
    g
}

/// `bayonet(...)`: an M1905 fixed under the muzzle (rifle bone); `m1905` gives the real grip (`grip_style`).
///
/// # Errors
/// None in practice (the lathe's arguments are fixed).
#[allow(clippy::too_many_arguments, reason = "the reference's keywords")]
pub fn bayonet(
    blade_rect: [f64; 4],
    spine_rect: [f64; 4],
    grip_rect: [f64; 4],
    grip_edge: [f64; 4],
    guard_rect: [f64; 4],
    ring_rect: [f64; 4],
    bore: [f64; 2],
    muzzle: f64,
    lift: f64,
    m1905: bool,
) -> R {
    let (y_top, y_bot, z_guard, z_tip) = (1.164 + lift, 1.139 + lift, 1.140, 1.546);
    let blade = [
        [z_guard, y_top],
        [1.480, y_top],
        [z_tip, 1.1515 + lift],
        [1.515, 1.1435 + lift],
        [z_guard, y_bot],
    ];
    let thick = |_z: f64, y: f64| 0.0004 + 0.0024 * (y - y_bot) / (y_top - y_bot);
    let mut g = slab(
        &blade,
        thick,
        blade_rect,
        [z_guard, y_top, z_tip, y_bot],
        spine_rect,
        true,
        0.0,
    );
    let (z_pom, gy0, gy1) = (1.030, 1.135 + lift, 1.163 + lift);
    let grip = [
        [z_pom + 0.004, gy0],
        [z_guard - 0.008, gy0],
        [z_guard - 0.008, gy1],
        [z_pom + 0.004, gy1],
        [z_pom, gy1 - 0.005],
        [z_pom, gy0 + 0.005],
    ];
    g = if m1905 {
        geo::add(
            &g,
            &m1905_grip(z_pom, z_guard, gy0, gy1, grip_rect, grip_edge, guard_rect),
        )
    } else {
        geo::add(
            &g,
            &slab(
                &grip,
                |_, _| 0.0085,
                grip_rect,
                [z_pom, gy1, z_guard, gy0],
                grip_edge,
                true,
                0.0,
            ),
        )
    };
    let guard = [
        [-0.0075, 1.1905],
        [0.0075, 1.1905],
        [0.0075, 1.130 + lift],
        [-0.0075, 1.130 + lift],
    ];
    g = geo::add(
        &g,
        &slab(
            &guard,
            |_, _| 0.0045,
            guard_rect,
            [-0.0075, 1.1905, 0.0075, 1.130 + lift],
            guard_rect,
            false,
            z_guard - 0.0045,
        ),
    );
    let ring = [
        [z_guard - 0.009, 0.0083],
        [z_guard - 0.009, 0.0122],
        [z_guard + 0.002, 0.0122],
        [z_guard + 0.002, 0.0083],
    ];
    g = geo::add(&g, &geo::lathe(&ring, BORE, ring_rect, 16, true).map_err(perr)?);
    g = geo::moved(
        &g,
        [bore[0] - BORE[0], bore[1] - BORE[1], muzzle - MUZZLE],
        None,
        [0.0; 3],
    );
    Ok(geo::with_bone(&geo::fix_winding(&g), RIFLE))
}

/// `m7_launcher(rect)`: the M7 tube over the muzzle (rifle bone).
///
/// # Errors
/// None in practice (the lathe's arguments are fixed).
pub fn m7_launcher(rect: [f64; 4]) -> R {
    let prof = [
        [MUZZLE - 0.040, 0.0084],
        [MUZZLE - 0.040, 0.0126],
        [MUZZLE - 0.018, 0.0126],
        [MUZZLE - 0.016, 0.0112],
        [1.300, 0.0112],
        [1.300, 0.0082],
        [1.285, 0.0082],
    ];
    let g = geo::lathe(&prof, BORE, rect, 18, false).map_err(perr)?;
    Ok(geo::with_bone(&geo::fix_winding(&g), RIFLE))
}

fn m1a2_adapter(tube: [f64; 4], plain: [f64; 4], claw_rect: [f64; 4]) -> R {
    let (z0, z1) = (1.170, 1.300);
    let pi = std::f64::consts::PI;
    let about = [BORE[0], BORE[1], 0.0];
    let mut g = geo::lathe(&[[z0, 0.0118], [z0, 0.0136], [z1, 0.0136]], BORE, tube, 18, false).map_err(perr)?;
    let fin = [[0.0136, z0], [0.0300, z0], [0.0300, z0 + 0.032], [0.0136, z0 + 0.060]];
    let fo: Vec<[f64; 2]> = fin.iter().map(|&[r, z]| [z, r]).collect();
    for k in 0..4 {
        let f = geo::extrude(&fo, 0.0007, plain, [z0, 0.03, z0 + 0.06, 0.0136], plain, true, 0.0);
        let f = geo::moved(&f, about, None, [0.0; 3]);
        let rot = geo::rot_z(pi / 4.0 + f64::from(k) * pi / 2.0);
        g = geo::add(&g, &geo::moved(&f, [0.0; 3], Some(&rot), about));
    }
    g = geo::add(
        &g,
        &geo::lathe(
            &[[z1, 0.0136], [z1, 0.0215], [z1 + 0.012, 0.0215], [z1 + 0.012, 0.0080]],
            BORE,
            claw_rect,
            18,
            false,
        )
        .map_err(perr)?,
    );
    let claw = [
        [0.0205, z1 + 0.010],
        [0.0290, z1 + 0.030],
        [0.0300, z1 + 0.058],
        [0.0262, z1 + 0.074],
        [0.0244, z1 + 0.070],
        [0.0272, z1 + 0.056],
        [0.0262, z1 + 0.032],
        [0.0195, z1 + 0.016],
    ];
    let co: Vec<[f64; 2]> = claw.iter().map(|&[r, z]| [z, r]).collect();
    for k in 0..4 {
        let c = geo::extrude(
            &co,
            0.0035,
            claw_rect,
            [z1, 0.031, z1 + 0.075, 0.019],
            claw_rect,
            true,
            0.0,
        );
        let c = geo::moved(&c, about, None, [0.0; 3]);
        let rot = geo::rot_z(f64::from(k) * pi / 2.0);
        g = geo::add(&g, &geo::moved(&c, [0.0; 3], Some(&rot), about));
    }
    Ok(geo::with_bone(&geo::fix_winding(&g), GRENADE_BONE))
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn transpose(m: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| m[j][i]))
}

/// `_turn(a, b)`: the rotation taking unit vector a onto unit vector b.
fn turn(a: [f64; 3], b: [f64; 3]) -> M3 {
    let v = cross(a, b);
    let c = ddot(&a, &b);
    if ddot(&v, &v).sqrt() < 1e-9 {
        return if c > 0.0 {
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        } else {
            geo::rot_y(std::f64::consts::PI)
        };
    }
    let k: M3 = [[0.0, -v[2], v[1]], [v[2], 0.0, -v[0]], [-v[1], v[0], 0.0]];
    let kk = shapes::matmul(&k, &k);
    let d = 1.0 + c;
    std::array::from_fn(|i| std::array::from_fn(|j| ((if i == j { 1.0 } else { 0.0 }) + k[i][j]) + kk[i][j] / d))
}

/// `projectile(ix, name, fuze_at)`: a grenade projectile model laid along the bore, its fuze end back at z =
/// `fuze_at` (grenade bone): its long (principal) axis turned onto -z.
///
/// # Errors
/// The mesh missing from the game copy.
pub fn projectile(ix: &Index, name: &str, fuze_at: f64) -> R {
    let m = meshview::load_mesh(ix, name, 0).map_err(perr)?;
    let Some(q) = m.parts.first() else {
        return fail(format!("{name}: no parts"));
    };
    let p: Vec<[f64; 3]> = q.positions.iter().map(|v| v.map(f64::from)).collect();
    let n: Vec<[f64; 3]> = q
        .normals
        .as_ref()
        .map(|v| v.iter().map(|x| x.map(f64::from)).collect())
        .unwrap_or_default();
    let (c, cov) = centred_cov(&p);
    let mut axis = eigh3::principal_axis(&cov);
    if axis[2] <= 0.0 {
        axis = axis.map(|x| -x);
    }
    let rot = turn(axis, [0.0, 0.0, -1.0]);
    let rt = transpose(&rot);
    let pr = shapes::matmul(&c, &rt);
    let nr = if n.is_empty() { n } else { shapes::matmul(&n, &rt) };
    let zmin = pr.iter().map(|v| v[2]).fold(f64::INFINITY, f64::min);
    let pos: Vec<[f64; 3]> = pr
        .iter()
        .map(|v| [(v[0] - 0.0) + BORE[0], (v[1] - 0.0) + BORE[1], (v[2] - zmin) + fuze_at])
        .collect();
    let uv: Vec<[f64; 2]> = q
        .uvs
        .as_ref()
        .map(|v| v.iter().map(|x| x.map(f64::from)).collect())
        .unwrap_or_default();
    let tris: Vec<[i64; 3]> = q.indices.iter().map(|t| t.map(i64::from)).collect();
    Ok(geo::new(pos, nr, uv, tris, GRENADE_BONE))
}

/// `type30(guard_z, guard_top)`: the Type 30 bayonet (the model's middle copy), fixed under the muzzle on the rifle
/// bone, its parts projected onto `longknife_D`'s blade, grip and guard areas.
fn type30(glb: &[u8], guard_z: f64, guard_top: f64) -> R {
    let s = TYPE30_LENGTH / 0.631;
    let mut g = Geo::default();
    for p in super::glb::load(glb).map_err(perr)? {
        if !p.name.starts_with("sword mid") {
            continue;
        }
        let guard_x = -0.174 * s;
        let add = [0.0, guard_top - 0.052 * s, guard_z - guard_x];
        let pos: Vec<[f64; 3]> = p
            .positions
            .iter()
            .map(|m| [m[1] * s + add[0], m[2] * s + add[1], m[0] * s + add[2]])
            .collect();
        let nrm: Vec<[f64; 3]> = p
            .normals
            .as_ref()
            .map_or_else(Vec::new, |v| v.iter().map(|n| [n[1], n[2], n[0]]).collect());
        let col = |c: usize| -> (f64, f64) {
            let lo = pos.iter().map(|v| v[c]).fold(f64::INFINITY, f64::min);
            let hi = pos.iter().map(|v| v[c]).fold(f64::NEG_INFINITY, f64::max);
            (lo, hi)
        };
        let (zlo, zhi) = col(2);
        let (ylo, yhi) = col(1);
        let (xlo, xhi) = col(0);
        let uv: Vec<[f64; 2]> = pos
            .iter()
            .map(|v| {
                let (r, a, b) = match p.material {
                    Some(1) => (KNIFE_BLADE, (v[2] - zlo) / (zhi - zlo), (yhi - v[1]) / (yhi - ylo)),
                    Some(2) => (KNIFE_GRIP, (v[2] - zlo) / (zhi - zlo), (yhi - v[1]) / (yhi - ylo)),
                    _ => (
                        KNIFE_GUARD,
                        (v[0] - xlo) / (xhi - xlo).max(1e-9),
                        (yhi - v[1]) / (yhi - ylo),
                    ),
                };
                let [u0, v0, u1, v1] = r;
                [u0 + (u1 - u0) * a, v0 + (v1 - v0) * b]
            })
            .collect();
        g = geo::add(&g, &geo::new(pos, nrm, uv, p.indices.clone(), RIFLE));
    }
    Ok(g)
}

const BF1943_BAYONET_ANIM: &str = "animations/weapons/handheld/beach/m1garand_bayonet/1p/1p_idle1.res";
const BF1943_RGL_ANIM: &str = "animations/weapons/handheld/m1garand_rgl/1p/1p_idle1.res";

fn offset(src: &Src, anim: &str, bone: &str) -> Result<[f64; 3], Bf1943Error> {
    for t in anims::tracks(&src.data(anim)?, anim, true)? {
        if t.name == bone {
            let p = gedit::sample(&t.position, 0.0, &[0.0, 0.0, 0.0]);
            let q = gedit::sample(&t.orientation, 0.0, &[0.0, 0.0, 0.0, 1.0]);
            if (q.get(3).copied().unwrap_or(1.0).abs() - 1.0).abs() > 1e-3 {
                return fail(format!("{anim}: {bone} is turned ({q:?}); only an offset is applied"));
            }
            return Ok([p[0], p[1], p[2]]);
        }
    }
    fail(format!("{anim}: no track {bone}"))
}

/// `dice_models()`: DICE's bayonet parts from Battlefield 1943, placed as the rifle shows them.
fn dice_bayonets(src: &Src, layouts: &HashMap<String, Vec<u8>>) -> Result<(Geo, Geo), Bf1943Error> {
    let at6 = offset(src, BF1943_BAYONET_ANIM, "jntWpn_6")?;
    offset(src, BF1943_RGL_ANIM, "jntWpn_7")?;
    let one = |mesh: &str, part: &str| -> R {
        let res = format!("{BEACH}/{mesh}_lod0_data.res").to_lowercase();
        let key = format!("{BEACH}/{mesh}_lod0/{part}/standard").to_lowercase();
        let Some(lay) = layouts.get(&key) else {
            return fail(format!("KeyError: '{key}'"));
        };
        let d = scopes::decode(&src.data(&res)?, lay, part, true)?;
        let pos = d
            .pos
            .iter()
            .map(|v| [v[0] + at6[0], v[1] + at6[1], v[2] + at6[2]])
            .collect();
        Ok(geo::new(pos, d.nrm, d.uv, d.tris, RIFLE))
    };
    Ok((
        one("M1Garand/M1Garand_Mesh", "jntWpn_6_US_LongKnife_knife")?,
        one("Jap_Type5/Jap_Type5_Mesh", "jntWpn_6_Jap_Type5_M1_shader")?,
    ))
}

/// `models(ix)` with the rebuild's defaults: every part a variant fills, by name.
///
/// # Errors
/// A source mesh, animation or the Type 30's model missing.
pub fn models(ctx: &Ctx<'_>, type30_glb: &[u8]) -> Result<HashMap<&'static str, Geo>, Bf1943Error> {
    let ix = ctx.ix;
    let layouts = scopes::console_layouts(ctx.src)?;
    let mut m: HashMap<&'static str, Geo> = HashMap::new();
    m.insert(
        "us_launcher",
        geo::add(
            &m7_launcher(GARAND_M7)?,
            &m1a2_adapter(GARAND_M1A2_TUBE, GARAND_M1A2_PLAIN, GARAND_M1A2_CLAWS)?,
        ),
    );
    m.insert(
        "pineapple",
        projectile(
            ix,
            "Objects/Weapons/Projectiles/handgrenade_beach/US_Pineapple_Projectile_Mesh",
            1.300,
        )?,
    );
    let (bayonet, jp_dice) = dice_bayonets(ctx.src, &layouts)?;
    m.insert("bayonet", bayonet);
    let top = jp_dice.pos.iter().map(|v| v[1]).fold(f64::NEG_INFINITY, f64::max);
    let zs: Vec<f64> = jp_dice
        .pos
        .iter()
        .filter(|v| v[1] > top - 0.004)
        .map(|v| v[2])
        .collect();
    m.insert("jp_bayonet", type30(type30_glb, geo::median(&zs), top)?);
    m.insert(
        "us_scope",
        scopes::scope_geo(ctx.src, &layouts, GARAND_M7, RIFLE, Which3::Body)?,
    );
    m.insert(
        "jp_scope",
        scopes::scope_geo(ctx.src, &layouts, KNIFE_METAL, RIFLE, Which3::Body)?,
    );
    m.insert(
        "us_lens",
        scopes::scope_geo(ctx.src, &layouts, GARAND_M7, RIFLE, Which3::Lens)?,
    );
    m.insert(
        "jp_lens",
        scopes::scope_geo(ctx.src, &layouts, KNIFE_METAL, RIFLE, Which3::Lens)?,
    );
    m.insert("m7_only", m7_launcher(GARAND_M7)?);
    for (k, g) in rgrenades::models(ix)? {
        match k {
            "cup" => m.insert("jp_launcher", g),
            other => m.insert(other, g),
        };
    }
    let _ = KNIFE_SPINE;
    Ok(m)
}

/// `stored(g)`: grenade-bone vertices less the bone's animated offset.
pub fn stored(g: &Geo) -> Geo {
    let mut o = g.clone();
    for (p, b) in o.pos.iter_mut().zip(&g.bone) {
        if *b == GRENADE_BONE {
            *p = [p[0] - REST_7[0], p[1] - REST_7[1], p[2] - REST_7[2]];
        }
    }
    o
}

// ------------------------------------------------------------------------------------------------ meshes

/// One variant mesh: (new mesh, stock mesh, LODs, [(part, model)], depth-only part).
type Variant = (
    &'static str,
    &'static str,
    usize,
    &'static [(&'static str, &'static str)],
    &'static str,
);

const US_KNIFE: &str = "jntWpn_6_US_LongKnife_knife";
const US_RGL: &str = "jntWpn_7_M1Garand_rgl_M1Garand_Main";
const US_GREN: &str = "jntWpn_7_Grenade";
const JP_KNIFE: &str = "jntWpn_6_Jap_Type5_M1_shader";
const JP_GREN: &str = "jntWpn_7_Jap_Type97_Shader";
const US_Z: &str = "jntWpn_6_US_LongKnife_knife_ZOnly";
const JP_Z: &str = "jntWpn_1_Jap_Type5_ZOnly";
const GAR: &str = "M1Garand/M1Garand_Mesh";
const GAR3: &str = "M1Garand/M1Garand_Mesh3p";
const T5: &str = "Jap_Type5/Jap_Type5_Mesh";

/// `VARIANTS`.
pub const VARIANTS: &[Variant] = &[
    (
        "M1Garand_Bayonet/M1Garand_Bayonet_Mesh",
        GAR,
        1,
        &[(US_KNIFE, "bayonet")],
        US_Z,
    ),
    (
        "M1Garand_Bayonet/M1Garand_Bayonet_Mesh3p",
        GAR3,
        3,
        &[(US_KNIFE, "bayonet")],
        US_Z,
    ),
    (
        "M1Garand_rgl/M1Garand_rgl_Mesh",
        GAR,
        1,
        &[(US_RGL, "us_launcher"), (US_GREN, "pineapple")],
        US_Z,
    ),
    (
        "M1Garand_rgl/M1Garand_rgl_Mesh3p",
        GAR3,
        3,
        &[(US_RGL, "us_launcher"), (US_GREN, "pineapple")],
        US_Z,
    ),
    (
        "Jap_Type5_Bayonet/Jap_Type5_Bayonet_Mesh",
        T5,
        4,
        &[(JP_KNIFE, "jp_bayonet")],
        JP_Z,
    ),
    (
        "Type5_rgl/Jap_Type5_rgl_Mesh",
        T5,
        4,
        &[(JP_KNIFE, "jp_launcher"), (JP_GREN, "type97")],
        JP_Z,
    ),
    (
        "M1Garand_rgl_M9A1/M1Garand_rgl_M9A1_Mesh",
        GAR,
        1,
        &[(US_RGL, "m7_only"), (US_GREN, "m9a1")],
        US_Z,
    ),
    (
        "M1Garand_rgl_M9A1/M1Garand_rgl_M9A1_Mesh3p",
        GAR3,
        3,
        &[(US_RGL, "m7_only"), (US_GREN, "m9a1")],
        US_Z,
    ),
    (
        "M1Garand_rgl_M22/M1Garand_rgl_M22_Mesh",
        GAR,
        1,
        &[(US_RGL, "m7_only"), (US_GREN, "m22")],
        US_Z,
    ),
    (
        "M1Garand_rgl_M22/M1Garand_rgl_M22_Mesh3p",
        GAR3,
        3,
        &[(US_RGL, "m7_only"), (US_GREN, "m22")],
        US_Z,
    ),
    (
        "Type5_rgl_Type2/Jap_Type5_rgl_Type2_Mesh",
        T5,
        4,
        &[(JP_KNIFE, "jp_launcher"), (JP_GREN, "type2")],
        JP_Z,
    ),
    (
        "Type5_rgl_Type94/Jap_Type5_rgl_Type94_Mesh",
        T5,
        4,
        &[(JP_KNIFE, "jp_launcher"), (JP_GREN, "type94")],
        JP_Z,
    ),
    (
        "M1Garand_Scoped/M1Garand_Scoped_Mesh",
        GAR,
        1,
        &[(US_RGL, "us_scope")],
        US_Z,
    ),
    (
        "M1Garand_Scoped/M1Garand_Scoped_Mesh3p",
        GAR3,
        3,
        &[(US_RGL, "us_scope")],
        US_Z,
    ),
    (
        "Jap_Type5_Scoped/Jap_Type5_Scoped_Mesh",
        T5,
        4,
        &[(JP_KNIFE, "jp_scope")],
        JP_Z,
    ),
];

const LENS_PART: &str = "jntWpn_1_Glass";
const GLASS_MATERIAL: &str = "Objects/Weapons/Handheld/Vietnam/Common/Glass";
const GLASS_DONOR_LEVEL: &str = "nam_mp_002cq";
const GLASS_DONOR: &str =
    "Objects/Weapons/Handheld/Vietnam/NAM_sni_M40/NAM_sni_M40_Mesh/Objects/Weapons/Handheld/Vietnam/Common/Glass";
const GLASS_PART_DONOR_1P: &str =
    "Objects/Weapons/Handheld/Vietnam/NAM_sni_M40/NAM_sni_M40_Mesh_lod0/jntWpn_1_Glass/Standard";
const GLASS_PART_DONOR_3P: &str =
    "Objects/Weapons/Handheld/Vietnam/NAM_sni_M40/NAM_sni_M40_Mesh3p_lod0/jntWpn_1_Glass/Standard";
const GLASS_SURFACE: (&str, &str) = (
    "Glass",
    "objects/weapons/handheld/vietnam/common/glass/d5e095e2-6183-4a9e-845b-53a2ca894262",
);

/// `LENSES`: new mesh -> (scope model, lens model, the part whose header and layout the lens takes).
fn lens_of(new_rel: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match new_rel {
        "M1Garand_Scoped/M1Garand_Scoped_Mesh" | "M1Garand_Scoped/M1Garand_Scoped_Mesh3p" => {
            Some(("us_scope", "us_lens", "jntWpn_1_M1Garand_Main"))
        }
        "Jap_Type5_Scoped/Jap_Type5_Scoped_Mesh" => Some(("jp_scope", "jp_lens", "jntWpn_1_Jap_Type5")),
        _ => None,
    }
}

/// `glass_clone_list(lod0_parts)` as `json.dump(..., indent=1)` in text mode on Windows.
fn glass_clone_list(glassed: &[(String, bool)]) -> Vec<u8> {
    let mut o = String::from("{\n \"entries\": [");
    for (i, (new, third)) in glassed.iter().enumerate() {
        let donor = if *third {
            GLASS_DONOR.replacen("_Mesh/", "_Mesh3p/", 1)
        } else {
            GLASS_DONOR.to_owned()
        };
        let _ = write!(
            o,
            "{}\n  {{\n   \"donor_level\": \"{GLASS_DONOR_LEVEL}\",\n   \"donor\": \"{donor}\",\n   \"new\": \"{new}/{GLASS_MATERIAL}\",\n   \"textures\": {{}}\n  }}",
            if i == 0 { "" } else { "," }
        );
    }
    o.push_str(if glassed.is_empty() {
        "],\n \"parts\": ["
    } else {
        "\n ],\n \"parts\": ["
    });
    for (i, (new, third)) in glassed.iter().enumerate() {
        let d = if *third {
            GLASS_PART_DONOR_3P
        } else {
            GLASS_PART_DONOR_1P
        };
        let _ = write!(
            o,
            "{}\n  {{\n   \"part\": \"{new}_lod0/{LENS_PART}/Standard\",\n   \"donor\": \"{d}\",\n   \"donor_level\": \"{GLASS_DONOR_LEVEL}\"\n  }}",
            if i == 0 { "" } else { "," }
        );
    }
    o.push_str(if glassed.is_empty() { "]\n}" } else { "\n ]\n}" });
    o.replace('\n', "\r\n").into_bytes()
}

/// `glass_surface(data)`: the mesh partition with the M40's Glass surface added to its shader set's
/// `SurfaceShaders` (a copy of the last item).
fn glass_surface(data: &[u8], what: &str) -> Result<Vec<u8>, Bf1943Error> {
    let mut f = fdbx::parse(data).map_err(|e| perr(format!("{what}: {e:?}")))?;
    let Some(pi) = f.roots.first().map(|_| 0) else {
        return Ok(data.to_vec());
    };
    let kids = f.roots[pi].children().len();
    for ii in 0..kids {
        let inst = &f.roots[pi].children()[ii];
        if f.tag(inst) != "instance" || !f.attr(inst, "type").unwrap_or("").ends_with("MeshShaderSetAsset") {
            continue;
        }
        let Some(ai) = inst
            .children()
            .iter()
            .position(|c| f.attr(c, "name") == Some("SurfaceShaders"))
        else {
            return fail("the shader set has no SurfaceShaders to add the glass to");
        };
        let arr = &inst.children()[ai];
        if arr.children().is_empty() {
            return fail("the shader set has no SurfaceShaders to add the glass to");
        }
        let has = arr
            .children()
            .iter()
            .any(|c| f.child(c, "Name").is_some_and(|n| f.text(n) == GLASS_SURFACE.0));
        if has {
            return Ok(data.to_vec());
        }
        let mut item = arr.children()[arr.children().len() - 1].clone();
        let glass = f.intern(GLASS_SURFACE.0);
        let gref = f.intern(GLASS_SURFACE.1);
        let ref_k = f.intern("ref");
        let name_k = f.intern("name");
        let (nm, sh) = (f.intern("Name"), f.intern("Shader"));
        let Body::Container(ch) = &mut item.body else {
            return fail("a SurfaceShaders item without Name or Shader");
        };
        let mut seen = (false, false);
        for c in ch.iter_mut() {
            let n = c.attributes.iter().find(|(k, _)| *k == name_k).map(|(_, v)| *v);
            if n == Some(nm) && !seen.0 {
                seen.0 = true;
                c.body = Body::Text(glass);
            } else if n == Some(sh) && !seen.1 {
                seen.1 = true;
                for (k, v) in &mut c.attributes {
                    if *k == ref_k {
                        *v = gref;
                    }
                }
            }
        }
        if !(seen.0 && seen.1) {
            return fail("a SurfaceShaders item without Name or Shader");
        }
        let Body::Container(insts) = &mut f.roots[pi].body else {
            return fail("the partition holds no instances");
        };
        let Body::Container(arrs) = &mut insts[ii].body else {
            return fail("the shader set holds no fields");
        };
        let Body::Container(items) = &mut arrs[ai].body else {
            return fail("SurfaceShaders is not an array");
        };
        items.push(item);
        return fdbx::write(&f).map_err(|e| perr(format!("{what}: {e:?}")));
    }
    Ok(data.to_vec())
}

static PARTITION: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"<partition guid="([^"]+)""#).ok());
static INSTANCE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"<instance guid="([^"]+)" type="([^"]+)""#).ok());
static SHADER_SETS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"ref="([^"]+)/([0-9a-f-]{36})" name="ShaderSets"|<array name="ShaderSets">\s*<item ref="([^"]+)/([0-9a-f-]{36})""#)
        .ok()
});

/// `blueprint(ix, new, stock, work)`: the mesh partition under the new name; (bytes, the mesh whose shader set it
/// draws with, that shader set's guid).
///
/// # Errors
/// The partition missing, or DbxEdit refusing.
pub fn blueprint(
    read: &dyn Fn(&str) -> Result<Vec<u8>, Bf1943Error>,
    new: &str,
    stock: &str,
) -> Result<(Vec<u8>, String, String), Bf1943Error> {
    let data = read(&format!("{stock}.dbx"))?;
    let x = xml(&data, stock)?;
    let part = PARTITION
        .as_ref()
        .and_then(|r| r.captures(&x))
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_owned())
        .ok_or_else(|| perr("no match for <partition guid"))?;
    let insts: Vec<(String, String)> = INSTANCE
        .as_ref()
        .map(|r| {
            r.captures_iter(&x)
                .map(|c| (c[1].to_owned(), c[2].to_owned()))
                .collect()
        })
        .unwrap_or_default();
    let mut cmds = vec![
        format!("partguid={}", ww2_guid(new, &part)),
        format!("replace={stock}|{new}"),
    ];
    for (g, _) in &insts {
        for a in [g.clone(), g.to_lowercase()] {
            if x.contains(&format!("\"{a}\"")) {
                let to = if a == *g {
                    ww2_guid(new, g)
                } else {
                    ww2_guid(new, g).to_lowercase()
                };
                cmds.push(format!("replace={a}|{to}"));
            }
        }
    }
    let m = SHADER_SETS.as_ref().and_then(|r| r.captures(&x));
    let shader_set = insts
        .iter()
        .find(|(_, t)| t.ends_with("MeshShaderSetAsset"))
        .map(|(g, _)| g.clone());
    let (set_mesh, set_guid) = if let Some(ss) = shader_set {
        (new.to_owned(), ww2_guid(new, &ss))
    } else {
        let Some((other, og)) = m
            .as_ref()
            .and_then(|c| Some((c.get(3)?.as_str().to_owned(), c.get(4)?.as_str().to_owned())))
        else {
            return fail(format!("{stock}: no shader set of its own and none referenced"));
        };
        let partner = (new.ends_with("3p") && other == stock[..stock.len() - 2].to_lowercase())
            .then(|| new[..new.len() - 2].to_owned());
        let Some(partner) = partner else {
            return fail(format!(
                "{stock}: its shader set is in {other}, which is not its first-person mesh"
            ));
        };
        cmds.push(format!(
            "replace={other}/{og}|{}/{}",
            partner.to_lowercase(),
            ww2_guid(&partner, &og).to_lowercase()
        ));
        let sg = ww2_guid(&partner, &og);
        (partner, sg)
    };
    let d = dbxedit_run(&data, &cmds, new)?;
    Ok((d, set_mesh, set_guid))
}

/// The geometry and its tangent frame as the LOD editor takes them.
#[must_use]
pub fn ng<'a>(g: &'a Geo, tan: &'a (Vec<[f64; 3]>, Vec<[f64; 3]>)) -> NewGeo<'a> {
    NewGeo {
        pos: &g.pos,
        nrm: &g.nrm,
        uv: &g.uv,
        tris: &g.tris,
        bone: &g.bone,
        tan: &tan.0,
        bin: &tan.1,
    }
}

/// `build(ix, png)`: every variant's LODs, mesh partition and mesh set, and `shaders_scope_glass.json`, into `out`
/// (names relative to the `meshes` root).
///
/// # Errors
/// A stock mesh missing or an edit refused.
#[allow(clippy::too_many_lines, reason = "the reference's one loop")]
pub fn build(ctx: &Ctx<'_>, type30_glb: &[u8], out: &mut Out) -> Result<(), Bf1943Error> {
    let mods = models(ctx, type30_glb)?;
    let model = |k: &str| mods.get(k).ok_or_else(|| perr(format!("no model {k}")));
    let mut glassed: Vec<(String, bool)> = Vec::new();
    for &(new_rel, stock_rel, lods, fill, zonly) in VARIANTS {
        let new = format!("{BEACH}/{new_rel}");
        let stock = format!("{BEACH}/{stock_rel}");
        let lens = lens_of(new_rel);
        let (mut sizes, mut bounds) = (Vec::new(), Vec::new());
        let mut glass_at = 0usize;
        for lod in 0..lods {
            let b = ctx.stock(&format!("{stock}_lod{lod}_data.res"))?;
            let layout = |name: &str| {
                ctx.ix
                    .layout(&format!("{stock}_lod{lod}/{name}/standard").to_lowercase())
                    .map(<[u8]>::to_vec)
            };
            let mut s = SkinnedLod::open(&b, &layout, &format!("{stock} LOD {lod}")).map_err(perr)?;
            let mut added = Geo::default();
            for &(part, mname) in fill {
                let mut g = model(mname)?.clone();
                if let Some((scope, lens_m, _)) = lens
                    && lod > 0
                    && mname == scope
                {
                    g = geo::add(&g, model(lens_m)?);
                }
                let g = stored(&g);
                let tan = geo::tangents(&g).map_err(perr)?;
                s.replace(part, &ng(&g, &tan)).map_err(perr)?;
                added = geo::add(&added, &g);
            }
            if let Some((_, lens_m, like)) = lens
                && lod == 0
            {
                let g = stored(model(lens_m)?);
                let tan = geo::tangents(&g).map_err(perr)?;
                let lay = layout(like).ok_or_else(|| perr(format!("KeyError: '{like}'")))?;
                let at = s.part(zonly).map_err(perr)?;
                s.add_part(LENS_PART, &lay, &ng(&g, &tan), like, 0, Some(at))
                    .map_err(perr)?;
                added = geo::add(&added, &g);
                glass_at = s.part(LENS_PART).map_err(perr)?;
            }
            let tan = geo::tangents(&added).map_err(perr)?;
            s.add_to(zonly, &ng(&added, &tan)).map_err(perr)?;
            let o = s.to_bytes().map_err(perr)?;
            sizes.push(skinmesh::lod_size(&o).map_err(perr)?);
            bounds.push(s.bounds().map_err(perr)?);
            out.write(&format!("{new}_lod{lod}_data.res"), o);
        }
        let (mut bp, set_mesh, set_guid) = blueprint(&|n| ctx.stock(n), &new, &stock)?;
        if lens.is_some() {
            bp = glass_surface(&bp, &new)?;
            glassed.push((new.clone(), new.ends_with("3p")));
        }
        out.write(&format!("{new}.dbx"), bp);
        let mut ms = meshdata::parse_set(&ctx.stock(&format!("{stock}.res"))?, Kind::Skinned, false, None)
            .map_err(|e| perr(format!("{stock}: {e:?}")))?;
        let set_name = format!("{set_mesh}/{set_guid}")
            .chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
            .collect::<Vec<u8>>();
        for (k, (l, (size, bd))) in ms.lods.iter_mut().zip(sizes.iter().zip(&bounds)).enumerate() {
            l.size = *size;
            l.bounds = bd.map(|v| v as f32);
            l.sets = l.sets.iter().map(|(_, sh)| (set_name.clone(), sh.clone())).collect();
            if lens.is_some() && k == 0 {
                for (_, sh) in &mut l.sets {
                    sh.insert(glass_at, GLASS_MATERIAL.as_bytes().to_vec());
                }
                l.shaders += 1;
            }
        }
        out.write(
            &format!("{new}.res"),
            meshdata::write_set(&ms, Kind::Skinned).map_err(|e| perr(format!("{new}: {e:?}")))?,
        );
        out.say(format!(
            "{new}: {lods} LOD(s), sizes {sizes:?}; parts filled: {}",
            fill.iter()
                .map(|(p, m)| format!("{p} <- {m} ({} triangles)", mods.get(m).map_or(0, |g| g.tris.len())))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    out.write("shaders_scope_glass.json", glass_clone_list(&glassed));
    Ok(())
}

/// `c = p - p.mean(0); c.T @ c`: the centred points and their scatter matrix (row-major) as NumPy computes them (the
/// mean over axis 0 row by row; the product as OpenBLAS `dsyrk`: FMA chains in blocks of points). Pinned against
/// NumPy's own bits in the tests and matched on random sets up to 3,000 points (round BF43-P4G).
#[must_use]
pub fn centred_cov(p: &[[f64; 3]]) -> (Vec<[f64; 3]>, [f64; 9]) {
    let cnt = p.len() as f64;
    let mean: [f64; 3] = std::array::from_fn(|c| p.iter().fold(0.0, |s, v| s + v[c]) / cnt);
    let c: Vec<[f64; 3]> = p
        .iter()
        .map(|v| [v[0] - mean[0], v[1] - mean[1], v[2] - mean[2]])
        .collect();
    // OpenBLAS dsyrk (NumPy's `a.T @ a`): the points in blocks along k (GEMM_Q 384; a rest under twice that halved,
    // the first half the larger), each block's sum an FMA chain from 0, added in order to a zeroed C
    let mut blocks = Vec::new();
    let mut ls = 0;
    while ls < c.len() {
        let mut ml = c.len() - ls;
        if ml >= 2 * 384 {
            ml = 384;
        } else if ml > 384 {
            ml = ml.div_ceil(2);
        }
        blocks.push(ls..ls + ml);
        ls += ml;
    }
    let mut cov = [0.0f64; 9];
    for i in 0..3 {
        for j in 0..3 {
            // C zeroed (beta 0), then each block's sum added to it: a -0 sum stays +0
            let mut tot = 0.0f64;
            for r in &blocks {
                tot += c[r.clone()].iter().fold(0.0f64, |s, v| v[i].mul_add(v[j], s));
            }
            cov[i * 3 + j] = tot;
        }
    }
    (c, cov)
}

#[cfg(test)]
mod cov_tests {
    use super::centred_cov;

    fn bits(v: &[f64]) -> Vec<u64> {
        v.iter().map(|x| x.to_bits()).collect()
    }

    /// NumPy 2.5.4's `c.T @ c` (`c = a - a.mean(0)`) on edge cases, to the bit.
    #[test]
    fn cov_pinned_to_numpy() {
        let offset = [
            [1e6 + 0.1, 1e6 + 0.2, 1e6 + 0.3],
            [1e6 - 0.3, 1e6 + 0.7, 1e6 - 0.1],
            [1e6 + 0.25, 1e6 - 0.5, 1e6 + 0.125],
            [1e6, 1e6, 1e6 + 1e-9],
        ];
        assert_eq!(
            bits(&centred_cov(&offset).1),
            vec![
                0x3fc4_b851_eb92_e148,
                0xbfd4_7ae1_47b3_851e,
                0x3fb6_51eb_8510_7ae2,
                0xbfd4_7ae1_47b3_851e,
                0x3fe7_ae14_7ad8_51ec,
                0xbfba_e147_ae75_1eb8,
                0x3fb6_51eb_8510_7ae2,
                0xbfba_e147_ae75_1eb8,
                0x3fb6_d70a_3cc2_8f5d
            ]
        );
        assert_eq!(bits(&centred_cov(&[[0.5, -0.25, 3.0]]).1), vec![0; 9]);
        assert_eq!(
            bits(&centred_cov(&[[1e-200, 2e-200, 0.0], [-1e-200, 0.0, 3e-200]]).1),
            vec![0; 9]
        );
        // past one dsyrk block (384 points): 384, then the rest halved (197, 196)
        let many: Vec<[f64; 3]> = (0..777)
            .map(|i: i32| {
                [
                    f64::from((i * 37) % 101) * 0.013 - 0.6,
                    f64::from((i * i) % 53) * 0.021 + 1.0,
                    f64::from((i * 7) % 29) * -0.05 + 0.3,
                ]
            })
            .collect();
        assert_eq!(
            bits(&centred_cov(&many).1),
            vec![
                0x405b_ef23_7f38_af2d,
                0x3ff4_7668_a1bb_72cd,
                0x3fd6_e136_22e1_c3f4,
                0x3ff4_7668_a1bb_72cd,
                0x4056_7c42_748c_eb18,
                0xc008_1559_5920_7268,
                0x3fd6_e136_22e1_c3f4,
                0xc008_1559_5920_7268,
                0x4061_0466_5fa7_041c
            ]
        );
        let spread: Vec<[f64; 3]> = (0..17)
            .map(|i| {
                let f = f64::from(i);
                [f * 0.1, f64::from((i * i) % 7) * 0.3, -f * 0.7 + 0.05]
            })
            .collect();
        assert_eq!(
            bits(&centred_cov(&spread).1),
            vec![
                0x4010_51eb_851e_b852,
                0x3fd5_1eb8_51eb_851e,
                0xc03c_8f5c_28f5_c290,
                0x3fd5_1eb8_51eb_851e,
                0x400a_98ff_65cc_3299,
                0xc002_7ae1_47ae_147b,
                0xc03c_8f5c_28f5_c290,
                0xc002_7ae1_47ae_147b,
                0x4068_fd70_a3d7_0a3c
            ]
        );
    }
}
