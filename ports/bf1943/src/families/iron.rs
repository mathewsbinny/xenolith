//! `scopes.py`'s iron sights (round BF43-P4G): the unscoped Springfield's and k98's weapons and 1p trees, and the
//! Type 38's iron tree. Each iron tree's zoomed slots hold the rifle's own idle, fire and zoom-in with the soldier
//! (Hips: arms and rifle together) turned and moved so the bore runs along the camera's axis over the rear sight's top
//! and the front post's tip (`sight_correction`); the zoomed delta slots take the XM8's. The weapons take the
//! Garand's zoom (`weapons.zoom_like`: no zoom mesh, its zoom levels).
//!
//! The maths is `scopes.py`'s with NumPy's operations written out in its order: matrix products as sums over the
//! inner index from 0, `np.linalg.norm` as the square root of the dot product, `np.cross` and `np.trace` by their
//! definitions. The results go through `%.6f` (the Hips rest position) and 15-bit quantized quaternions.

#![allow(
    clippy::indexing_slicing,
    clippy::many_single_char_names,
    clippy::similar_names,
    reason = "fixed 3 x 3 arrays and the Python reference's names, kept for review against it"
)]

use std::collections::HashMap;

use x360_frostbite::granny::edit::Key;

use super::anims::{self, M3, Skeleton, V3, edit_with, mm, mv, py_dot_norm, reference_with, tmv, tr, xml};
use super::rifles::{self, BEACH, GARAND_WEAPON};
use super::scopes::{Ported, RIFLES};
use super::{Ctx, Out, SOLDIER, fail};
use crate::Bf1943Error;
use x360_frostbite::shapes::ddot;

const H: &str = "animations/weapons/handheld";
/// The Type 38's iron tree (`type38.py`'s iron and bayonet versions): the k98's, its own sight line.
pub const TYPE38_IRON_TREE: &str = "Objects/Weapons/Handheld/Beach/Jap_Type38/Type38_Iron_AnimTree_1P";

/// A rifle's sight line in its model space (`FRONT_POST`): the rear sight's top (z, y, x), the front post's tip
/// (z, y), the clearance above both.
#[derive(Debug, Clone, Copy)]
pub struct Sight {
    /// The rear sight: z, y, x (x 0 but the Type 38's ring).
    pub rear: (f64, f64, f64),
    /// The front post's tip: z, y.
    pub front: (f64, f64),
    /// The axis this far above both.
    pub clear: f64,
}

/// `FRONT_POST[key]`.
#[must_use]
pub fn front_post(key: &str) -> Option<Sight> {
    Some(match key {
        "springfield" => Sight {
            rear: (0.585, 1.2436, 0.0),
            front: (1.0977, 1.2437),
            clear: 0.0015,
        },
        "k98" => Sight {
            rear: (0.58, 1.2479, 0.0),
            front: (1.2015, 1.2464),
            clear: 0.0015,
        },
        "type38" => Sight {
            rear: (0.527, 1.2400, 0.0006),
            front: (1.173, 1.2395),
            clear: 0.0,
        },
        _ => return None,
    })
}

/// `IRON[key]`: (ported weapon, its 1p tree, its zoom animation, the new weapon, the new tree, the weapon name).
fn iron(key: &str) -> Option<(String, String, String, String, String, &'static str)> {
    let b = |s: &str| format!("{BEACH}/{s}");
    Some(match key {
        "springfield" => (
            b("US_Springfield1903/Springfield1903"),
            b("US_Springfield1903/Springfield_AnimTree_1P"),
            "animations/weapons/handheld/beach/us_springfield/1p/1p_zoominout".to_owned(),
            b("US_Springfield1903_Iron/Springfield1903_Iron"),
            b("US_Springfield1903_Iron/Springfield_Iron_AnimTree_1P"),
            "M1903_Iron",
        ),
        "k98" => (
            b("K98/K98"),
            b("K98/K98_AnimTree_1P"),
            "animations/weapons/handheld/beach/k98/1p/1p_zoominout".to_owned(),
            b("K98_Iron/K98_Iron"),
            b("K98_Iron/K98_Iron_AnimTree_1P"),
            "K98_Iron",
        ),
        _ => return None,
    })
}

/// `BAYONETS[key]`: (the bayonet mesh, its weapon, the weapon name).
fn bayonet(key: &str) -> Option<(String, String, &'static str)> {
    let b = |s: &str| format!("{BEACH}/{s}");
    Some(match key {
        "springfield" => (
            b("US_Springfield1903_Bayonet/Springfield_Bayonet_Mesh"),
            b("US_Springfield1903_Bayonet/Springfield1903_Bayonet"),
            "M1903_Bayonet",
        ),
        "k98" => (
            b("K98_Bayonet/K98_Bayonet_Mesh"),
            b("K98_Bayonet/K98_Bayonet"),
            "K98_Bayonet",
        ),
        _ => return None,
    })
}

/// `IRON_ZOOM`: the zoomed slots of the ported trees -> the Garand's iron-sight ones.
fn iron_zoom() -> [(String, String); 4] {
    let p = |a: &str, b: &str| (format!("{H}/{a}"), format!("{H}/{b}"));
    [
        p("scope/1p/1p_zoomfire", "m1garand/1p/1p_zoomfire"),
        p("scope/1p/1p_zoomidle1", "m1garand/1p/1p_zoomidle1"),
        p("scope/1p/1p_zoomidle1delta", "us_rif_xm8/1p/1p_zoomidle1delta"),
        p("scope/1p/1p_zoomwalkdelta", "us_rif_xm8/1p/1p_zoomwalkdelta"),
    ]
}

/// `a @ b` of two 3-vectors: `OpenBLAS` `ddot`.
fn dot(a: &V3, b: &V3) -> f64 {
    ddot(a, b)
}

fn col(m: &M3, j: usize) -> V3 {
    [m[0][j], m[1][j], m[2][j]]
}

/// `sight_points(sight)`: the (rear, front) model-space points, each its clearance above the sight.
#[must_use]
pub fn sight_points(s: &Sight) -> (V3, V3) {
    let (rz, ry, rx) = s.rear;
    ([rx, ry + s.clear, rz], [0.0, s.front.1 + s.clear, s.front.0])
}

/// `sight_correction(sk, world, sight)`: (R, t), the rigid motion of the soldier that puts the rifle's sight line on
/// the camera's axis at the post's present distance, the rifle upright to the camera (the rifle hangs on `jntWpn_1`).
///
/// # Errors
/// A bone missing from the skeleton.
pub fn sight_correction(sk: &Skeleton, world: &[(M3, V3)], sight: &Sight) -> Result<(M3, V3), Bf1943Error> {
    let (a, b) = sk.skin(world, sk.index("jntWpn_1")?);
    let Some(&(rc, tc)) = world.get(sk.index("cameraJoint")?) else {
        return fail("no camera pose");
    };
    let (rear, front) = sight_points(sight);
    let post = (front[2], front[1]);
    let mut f = mv(&a, &[front[0] - rear[0], front[1] - rear[1], front[2] - rear[2]]);
    let n = py_dot_norm(&f);
    f = [f[0] / n, f[1] / n, f[2] / n];
    let mut u = mv(&a, &[0.0, 1.0, 0.0]);
    let uf = dot(&u, &f);
    u = [u[0] - f[0] * uf, u[1] - f[1] * uf, u[2] - f[2] * uf];
    let n = py_dot_norm(&u);
    u = [u[0] / n, u[1] / n, u[2] / n];
    let c = [
        u[1] * f[2] - u[2] * f[1],
        u[2] * f[0] - u[0] * f[2],
        u[0] * f[1] - u[1] * f[0],
    ];
    let g: M3 = [[c[0], u[0], f[0]], [c[1], u[1], f[1]], [c[2], u[2], f[2]]];
    let r = mm(&rc, &tr(&g));
    let pw = mv(&a, &[0.0, post.1, post.0]);
    let post_w = [pw[0] + b[0], pw[1] + b[1], pw[2] + b[2]];
    let axis = col(&rc, 2);
    let dist = dot(&[post_w[0] - tc[0], post_w[1] - tc[1], post_w[2] - tc[2]], &axis);
    let rp = mv(&r, &post_w);
    let t = [
        tc[0] + axis[0] * dist - rp[0],
        tc[1] + axis[1] * dist - rp[1],
        tc[2] + axis[2] * dist - rp[2],
    ];
    Ok((r, t))
}

/// `_quat_of(m)`: (x, y, z, w) of a rotation matrix (column vectors).
#[must_use]
pub fn quat_of(m: &M3) -> [f64; 4] {
    let t = m[0][0] + m[1][1] + m[2][2];
    if t > 0.0 {
        let s = 2.0 * (t + 1.0).sqrt();
        return [
            (m[2][1] - m[1][2]) / s,
            (m[0][2] - m[2][0]) / s,
            (m[1][0] - m[0][1]) / s,
            s / 4.0,
        ];
    }
    let mut i = 0;
    for k in 1..3 {
        if m[k][k] > m[i][i] {
            i = k;
        }
    }
    let (j, k) = ((i + 1) % 3, (i + 2) % 3);
    let s = 2.0 * (1.0 + m[i][i] - m[j][j] - m[k][k]).sqrt();
    let mut q = [0.0; 4];
    q[i] = s / 4.0;
    q[j] = (m[j][i] + m[i][j]) / s;
    q[k] = (m[k][i] + m[i][k]) / s;
    q[3] = (m[k][j] - m[j][k]) / s;
    q
}

type Tracks = HashMap<String, (Vec<Key>, Vec<Key>)>;

/// `weapon_preview.tracks(files, anim)`: every animation's tracks by bone (a later one of a name wins).
fn tracks_of(data: &[u8], what: &str) -> Result<Tracks, Bf1943Error> {
    Ok(anims::tracks(data, what, true)?
        .into_iter()
        .map(|t| (t.name, (t.position, t.orientation)))
        .collect())
}

/// `'%.6f' % v` read back as Python's `float()` reads it.
fn six(v: f64) -> f64 {
    format!("{v:.6}").parse().unwrap_or(v)
}

/// `sighted(P, sk, anim, new, post, at_end, work)`: `anim` with Hips moved by [`sight_correction`] (computed at its
/// first frame, or its last for the zoom-in), written as `new` (resource and partition). Returns (the post's distance
/// from the camera axis afterwards in mm, the rotation applied in degrees).
///
/// # Errors
/// A resource or partition missing, a curve the edits do not take.
pub fn sighted(
    p: &Ported<'_>,
    sk: &Skeleton,
    anim: &str,
    new: &str,
    sight: &Sight,
    at_end: bool,
    out: &mut Out,
) -> Result<(f64, f64), Bf1943Error> {
    let data = p.read(&format!("{anim}.res"))?;
    let t_ref = if at_end { anims::duration(&data, anim)? } else { 0.0 };
    let tr_ = tracks_of(&data, anim)?;
    let w = sk.pose(&tr_, t_ref);
    let (r, t) = sight_correction(sk, &w, sight)?;
    let (hi, ri) = (sk.index("Hips")?, sk.index("grannyRootBone")?);
    let ((rr, rt), (_, th)) = (w[ri], w[hi]);
    let rth = mv(&r, &th);
    let v = tmv(
        &rr,
        &[rth[0] + t[0] - rt[0], rth[1] + t[1] - rt[1], rth[2] + t[2] - rt[2]],
    );
    let shifted = anims::shift(
        &data,
        "Hips",
        Some([six(v[0]), six(v[1]), six(v[2])]),
        None,
        false,
        anim,
    )?;
    let keys = anims::orientation_keys(&data, "Hips", anim)?;
    let mut quats = Vec::with_capacity(keys.len());
    for (tk, _) in &keys {
        let wk = sk.pose(&tr_, *tk);
        quats.push(quat_of(&mm(&mm(&tr(&wk[ri].0), &r), &wk[hi].0)));
    }
    let made = anims::set_orientations(&shifted, "Hips", &quats, anim)?;
    out.write(&format!("{new}.res"), made.clone());
    edit_with(&|n| p.read(n), anim, new, &[], &[], out)?;
    // the check: the written animation posed again
    let w2 = sk.pose(&tracks_of(&made, new)?, t_ref);
    let (a, b) = sk.skin(&w2, sk.index("jntWpn_1")?);
    let Some(&(rc, tc)) = w2.get(sk.index("cameraJoint")?) else {
        return fail("no camera pose");
    };
    let (_, front) = sight_points(sight);
    let pw = mv(&a, &[0.0, front[1], front[2]]);
    let c = tmv(&rc, &[pw[0] + b[0] - tc[0], pw[1] + b[1] - tc[1], pw[2] + b[2] - tc[2]]);
    let cos = ((r[0][0] + r[1][1] + r[2][2] - 1.0) / 2.0).clamp(-1.0, 1.0);
    Ok((c[0].hypot(c[1]) * 1000.0, cos.acos().to_degrees()))
}

/// `iron_tree(P, tree, zoom, new_tree, post, work)`: `new_tree`, `tree` with its zoomed slots on the rifle's own idle,
/// fire and zoom-in moved onto its sight line ([`sighted`]), the zoomed delta slots on the XM8's. Returns the swap
/// count.
///
/// # Errors
/// A post left over 1 mm off the axis, a slot of another kind, the swaps not made.
pub fn iron_tree(
    p: &Ported<'_>,
    sk: &Skeleton,
    tree: &str,
    zoom: &str,
    new_tree: &str,
    sight: &Sight,
    out: &mut Out,
) -> Result<usize, Bf1943Error> {
    let read = |n: &str| p.read(n);
    let folder = new_tree
        .rsplit_once('/')
        .map_or(new_tree, |x| x.0)
        .split_once("/Beach/")
        .map_or("", |x| x.1);
    let own = zoom.rsplit_once('/').map_or(zoom, |x| x.0);
    let mut made: Vec<(String, (String, String))> = Vec::new();
    for (slot, src, leaf, at_end) in [
        (
            format!("{H}/scope/1p/1p_zoomidle1"),
            format!("{own}/1p_idle1"),
            "1P_ZoomIdle1_Sighted",
            false,
        ),
        (
            format!("{H}/scope/1p/1p_zoomfire"),
            format!("{own}/1p_fire"),
            "1P_ZoomFire_Sighted",
            false,
        ),
        (zoom.to_owned(), zoom.to_owned(), "1P_ZoomInOut_Sighted", true),
    ] {
        let new = format!("Animations/Weapons/Handheld/Beach/{folder}/1p/{leaf}");
        let (off, deg) = sighted(p, sk, &src, &new, sight, at_end, out)?;
        if off > 1.0 {
            return fail(format!(
                "{new}: the post {off:.2} mm off the camera axis after the correction"
            ));
        }
        let tail: Vec<&str> = src.rsplitn(3, '/').collect();
        out.say(format!(
            "  {new}: from {}/{}, turned {deg:.1} deg, post {off:.2} mm off the axis",
            tail.get(1).unwrap_or(&""),
            tail.first().unwrap_or(&"")
        ));
        made.push((slot, (src, new)));
    }
    let made_of = |k: &str| made.iter().find(|(s, _)| s == k).map(|(_, v)| v.clone());
    // slot -> the animation in it: IRON_ZOOM's order, then the zoom-in
    let mut pairs: Vec<(String, String)> = iron_zoom()
        .into_iter()
        .map(|(k, v)| {
            let a = made_of(&k).map_or(v, |m| m.0);
            (k, a)
        })
        .collect();
    let zsrc = made_of(zoom).map_or_else(String::new, |m| m.0);
    match pairs.iter_mut().find(|(k, _)| k == zoom) {
        Some(e) => e.1 = zsrc,
        None => pairs.push((zoom.to_owned(), zsrc)),
    }
    let kind =
        |n: &str| -> Result<String, Bf1943Error> { anims::anim_kind(&xml(&p.read(&format!("{n}.dbx"))?, n)?, n) };
    for (k, v) in &pairs {
        let (a, b) = (kind(k)?, kind(v)?);
        if a != b {
            return fail(format!("{new_tree}: a {b} in place of a {a} ({k})"));
        }
    }
    let mut swaps: Vec<(String, String)> = Vec::new();
    for (k, v) in &pairs {
        let key = reference_with(&read, k, None)?;
        let val = match made_of(k) {
            Some((src, new)) => reference_with(&read, &src, Some(&new))?,
            None => reference_with(&read, v, None)?,
        };
        match swaps.iter_mut().find(|(a, _)| *a == key) {
            Some(e) => e.1 = val,
            None => swaps.push((key, val)),
        }
    }
    let cmds: Vec<String> = swaps.iter().map(|(k, v)| format!("replace={k}|{v}")).collect();
    let x = xml(&edit_with(&read, tree, new_tree, &cmds, &[], out)?, new_tree)?;
    if swaps.iter().any(|(k, _)| x.contains(k.as_str())) || !swaps.iter().all(|(_, v)| x.contains(v.as_str())) {
        return fail(format!("{new_tree}: zoom animations not swapped"));
    }
    out.write(&format!("{new_tree}.res"), p.read(&format!("{tree}.res"))?);
    out.say(format!(
        "{new_tree}: zoomed on its own sight line (rear sight {:.4} at {:.3}, front post {:.4} at {:.3}, {:.1} mm over both)",
        sight.rear.1,
        sight.rear.0,
        sight.front.1,
        sight.front.0,
        sight.clear * 1000.0
    ));
    Ok(swaps.len())
}

/// `iron_weapons(ix)`: the unscoped rifles' weapons (the ported weapon on the unscoped mesh, the Garand's zoom, an
/// iron tree) and their bayonet versions, then the Type 38's iron tree on the k98's.
///
/// # Errors
/// See the steps.
pub fn iron_weapons(p: &Ported<'_>, out: &mut Out) -> Result<(), Bf1943Error> {
    let read = |n: &str| p.read(n);
    let sk = Skeleton::of(&p.read(SOLDIER)?)?;
    for key in ["springfield", "k98"] {
        let (Some((weapon, tree, zoom, new_weapon, new_tree, name)), Some(sight)) = (iron(key), front_post(key)) else {
            return fail(format!("no rifle {key}"));
        };
        let Some(&(_, mesh, _, new_mesh)) = RIFLES.iter().find(|r| r.0 == key) else {
            return fail(format!("no rifle {key}"));
        };
        let n_swaps = iron_tree(p, &sk, &tree, &zoom, &new_tree, &sight, out)?;
        let mesh_new = reference_with(&read, mesh, Some(new_mesh))?;
        let tree_new = reference_with(&read, &tree, Some(&new_tree))?;
        let cmds = vec![
            format!("replace={}|{mesh_new}", reference_with(&read, mesh, None)?),
            format!("replace={}|{tree_new}", reference_with(&read, &tree, None)?),
            rifles::named(&read, &weapon, &new_weapon, name)?,
        ];
        let d = edit_with(&read, &weapon, &new_weapon, &cmds, &[], out)?;
        let d = rifles::zoom_like(&d, &read, GARAND_WEAPON, None, &new_weapon)?;
        out.write(&format!("{new_weapon}.dbx"), d.clone());
        rifles::check(&d, &new_weapon, name, &[mesh_new, tree_new.clone()], None, out)?;
        if !xml(&d, &new_weapon)?.contains("ref=\"null\" name=\"MeshZoom1p\"") {
            return fail(format!("{new_weapon}: still a zoom mesh"));
        }
        out.say(format!(
            "{new_weapon}: {name}, unscoped mesh, iron-sight zoom ({n_swaps} zoomed slots: its own animations on its sight line, the XM8's deltas)"
        ));
        if let Some((b_mesh, b_weapon, b_name)) = bayonet(key) {
            let b_new = reference_with(&read, mesh, Some(&b_mesh))?;
            let cmds = vec![
                format!("replace={}|{b_new}", reference_with(&read, mesh, None)?),
                format!("replace={}|{tree_new}", reference_with(&read, &tree, None)?),
                rifles::named(&read, &weapon, &b_weapon, b_name)?,
            ];
            let d = edit_with(&read, &weapon, &b_weapon, &cmds, &[], out)?;
            let d = rifles::zoom_like(&d, &read, GARAND_WEAPON, None, &b_weapon)?;
            out.write(&format!("{b_weapon}.dbx"), d.clone());
            rifles::check(&d, &b_weapon, b_name, &[b_new, tree_new], None, out)?;
            out.say(format!(
                "{b_weapon}: {b_name}, the bayonet mesh, the unscoped rifle's tree and zoom"
            ));
        }
    }
    let Some((_, k98_tree, k98_zoom, _, _, _)) = iron("k98") else {
        return fail("no k98");
    };
    let Some(t38) = front_post("type38") else {
        return fail("no type38 sight");
    };
    iron_tree(p, &sk, &k98_tree, &k98_zoom, TYPE38_IRON_TREE, &t38, out)?;
    Ok(())
}

/// The whole `scopes` root (`scopes.main` less its pictures): the unscoped meshes, the bayonet meshes, the iron-sight
/// weapons and trees.
///
/// # Errors
/// See the steps.
pub fn build_scopes(ctx: &Ctx<'_>, p: &Ported<'_>, out: &mut Out) -> Result<(), Bf1943Error> {
    super::scopes::build_meshes(ctx, p, out)?;
    iron_weapons(p, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rot_z(a: f64) -> M3 {
        let (s, c) = a.sin_cos();
        [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]]
    }

    #[test]
    fn quat_of_identity_and_turns() {
        assert_eq!(
            quat_of(&[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]),
            [0.0, 0.0, 0.0, 1.0]
        );
        let q = quat_of(&rot_z(std::f64::consts::FRAC_PI_2));
        assert!((q[2] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-15);
        assert!((q[3] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-15);
        // the trace-negative branch: a half turn about x
        let q = quat_of(&[[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]]);
        assert_eq!(q, [1.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn six_rounds_as_percent_f() {
        assert_eq!(six(0.123_456_75), 0.123_457);
        assert_eq!(six(-0.000_000_4), 0.0);
        assert!(six(-0.000_000_4).is_sign_negative());
    }

    #[test]
    fn sight_points_carry_the_clearance() {
        let (r, f) = sight_points(&front_post("type38").unwrap_or(Sight {
            rear: (0.0, 0.0, 0.0),
            front: (0.0, 0.0),
            clear: 0.0,
        }));
        assert_eq!(r, [0.0006, 1.24, 0.527]);
        assert_eq!(f, [0.0, 1.2395, 1.173]);
    }
}
