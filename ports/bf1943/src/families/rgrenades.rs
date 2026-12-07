//! `rifle_grenades.py`'s models: the anti-tank and smoke rifle grenades (M9A1, M22 on the Garand's M7; Type 2 and
//! Type 94 in the Type 2 cup discharger on the Type 5's muzzle), the cup, and the Type 97 seated in it.

#![allow(
    clippy::indexing_slicing,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::cast_precision_loss,
    clippy::needless_range_loop,
    clippy::float_cmp,
    clippy::too_many_arguments,
    reason = "the Python reference's names, indexes (checked by its shapes) and float arithmetic, kept for review against it"
)]

use super::attachments::{BORE, GRENADE_BONE, MUZZLE, RIFLE, projectile};
use super::geo::{self, Geo};
use crate::Bf1943Error;
use x360_frostbite_shaders::meshview::Index;

const SIZE: f64 = 256.0;
const INSET: f64 = 3.0 / SIZE;
/// The plain dark steel bar of `longknife_D`.
pub const LONGKNIFE_DARK: [f64; 4] = [0.600, 0.335, 0.920, 0.395];
/// The Japanese rounds' rear, at the cup's floor.
pub const CUP_SEAT: f64 = MUZZLE + 0.031;
/// The US rounds' rear: the tail tube over the M7 launcher.
pub const M7_SEAT: f64 = MUZZLE + 0.035;
/// The Type 97 hand grenade's projectile mesh.
pub const TYPE97_MESH: &str = "Objects/Weapons/Projectiles/handgrenade_beach/Jap_Type97_gren_projectile_Mesh";

fn rect(k: &str) -> [f64; 4] {
    let [u0, v0, u1, v1] = match k {
        "od" => [0.00, 0.00, 0.25, 1.00],
        "grey" => [0.25, 0.00, 0.50, 1.00],
        "yellow" => [0.50, 0.00, 0.56, 1.00],
        "white" => [0.56, 0.00, 0.62, 1.00],
        "black" => [0.62, 0.00, 0.75, 1.00],
        "slots" => [0.75, 0.00, 1.00, 0.50],
        "canister" => [0.75, 0.50, 1.00, 0.75],
        _ => [0.75, 0.75, 1.00, 1.00],
    };
    [u0 + INSET, v0 + INSET, u1 - INSET, v1 - INSET]
}

type R = Result<Geo, Bf1943Error>;

fn lathe(prof: &[[f64; 2]], rect: [f64; 4], segments: usize, closed: bool) -> R {
    geo::lathe(prof, BORE, rect, segments, closed).map_err(Bf1943Error::Pipeline)
}

/// `turned(prof, rect, z0)`: a lathe about the bore from z0, 16 segments.
fn turned(prof: &[[f64; 2]], rect: [f64; 4], z0: f64) -> R {
    let p: Vec<[f64; 2]> = prof.iter().map(|&[z, r]| [z0 + z, r]).collect();
    lathe(&p, rect, 16, false)
}

fn fin_assembly(z0: f64, r: f64) -> R {
    let od = rect("od");
    let mut g = lathe(
        &[
            [z0, r - 0.0020],
            [z0, r - 0.0004],
            [z0 + 0.0015, r],
            [z0 + 0.0305, r],
            [z0 + 0.032, r - 0.0004],
            [z0 + 0.032, r - 0.0020],
        ],
        od,
        20,
        true,
    )?;
    g = geo::add(
        &g,
        &lathe(
            &[[z0 + 0.002, 0.0110], [z0 + 0.002, 0.0125], [z0 + 0.035, 0.0125]],
            od,
            14,
            false,
        )?,
    );
    let fin = [
        [0.0125, z0 + 0.034],
        [0.0125, z0 + 0.004],
        [r - 0.0018, z0 + 0.004],
        [r - 0.0018, z0 + 0.030],
    ];
    let outline: Vec<[f64; 2]> = fin.iter().map(|&[rr, z]| [z, rr]).collect();
    for k in 0..6 {
        let f = geo::extrude(&outline, 0.0006, od, [z0, r, z0 + 0.035, 0.0125], od, true, 0.0);
        let f = geo::moved(&f, [BORE[0], BORE[1], 0.0], None, [0.0; 3]);
        let rot = geo::rot_z(f64::from(k) * std::f64::consts::PI / 3.0);
        let f = geo::moved(&f, [0.0; 3], Some(&rot), [BORE[0], BORE[1], 0.0]);
        g = geo::add(&g, &f);
    }
    Ok(g)
}

fn done(g: &Geo) -> Geo {
    geo::with_bone(&geo::fix_winding(g), GRENADE_BONE)
}

fn m9a1(z0: f64) -> R {
    let od = rect("od");
    let mut g = fin_assembly(z0, 0.0255)?;
    g = geo::add(&g, &turned(&[[0.035, 0.0125], [0.130, 0.0125]], od, z0)?);
    g = geo::add(
        &g,
        &turned(
            &[[0.130, 0.0125], [0.140, 0.0240], [0.146, 0.0262], [0.152, 0.0255]],
            od,
            z0,
        )?,
    );
    let nose: Vec<[f64; 2]> = geo::linspace(0.0, std::f64::consts::PI / 2.0, 7)
        .into_iter()
        .map(|a| [0.152 + 0.098 + 0.0255 * a.sin(), 0.0255 * a.cos()])
        .collect();
    let mut prof = vec![[0.152, 0.0255], [0.250, 0.0255]];
    prof.extend_from_slice(&nose[1..]);
    g = geo::add(&g, &turned(&prof, od, z0)?);
    Ok(done(&g))
}

fn m22(z0: f64) -> R {
    let mut g = fin_assembly(z0, 0.0255)?;
    g = geo::add(&g, &turned(&[[0.035, 0.0125], [0.110, 0.0125]], rect("od"), z0)?);
    g = geo::add(
        &g,
        &turned(
            &[[0.110, 0.0125], [0.118, 0.0255], [0.124, 0.0262], [0.130, 0.0260]],
            rect("grey"),
            z0,
        )?,
    );
    g = geo::add(&g, &turned(&[[0.130, 0.0260], [0.205, 0.0260]], rect("grey"), z0)?);
    g = geo::add(&g, &turned(&[[0.205, 0.0260], [0.225, 0.0260]], rect("yellow"), z0)?);
    g = geo::add(&g, &turned(&[[0.225, 0.0260], [0.262, 0.0260]], rect("grey"), z0)?);
    let three = std::hint::black_box(3.0f64);
    let mut cap: Vec<[f64; 2]> = geo::linspace(0.0, std::f64::consts::PI / 2.0, 6)
        .into_iter()
        .map(|a| [0.262 + 0.032 * a.sin(), 0.0260 * (1.0 - 0.35 * a.sin().powf(three))])
        .collect();
    cap.push([0.300, 0.0]);
    g = geo::add(&g, &turned(&cap, rect("white"), z0)?);
    Ok(done(&g))
}

fn type2(z0: f64) -> R {
    let mut g = turned(&[[0.0, 0.004], [0.0, 0.0195], [0.068, 0.0195]], rect("slots"), z0)?;
    g = geo::add(&g, &turned(&[[0.068, 0.0200], [0.125, 0.0200]], rect("black"), z0)?);
    let mut ogive: Vec<[f64; 2]> = geo::linspace(0.0, std::f64::consts::PI / 2.0, 7)
        .into_iter()
        .map(|a| [0.125 + 0.040 * a.sin(), 0.006 + 0.014 * a.cos()])
        .collect();
    ogive.push([0.165, 0.0]);
    g = geo::add(&g, &turned(&ogive, rect("black"), z0)?);
    Ok(done(&g))
}

fn type94(z0: f64) -> R {
    let g = turned(
        &[
            [0.0, 0.0],
            [0.0, 0.0235],
            [0.008, 0.0235],
            [0.008, 0.0225],
            [0.112, 0.0225],
            [0.112, 0.0235],
            [0.120, 0.0235],
            [0.120, 0.0],
        ],
        rect("canister"),
        z0,
    )?;
    Ok(done(&g))
}

fn cup_discharger() -> R {
    let prof = [
        [MUZZLE - 0.050, 0.0098],
        [MUZZLE - 0.050, 0.0128],
        [MUZZLE + 0.004, 0.0128],
        [MUZZLE + 0.026, 0.0262],
        [MUZZLE + 0.095, 0.0262],
        [MUZZLE + 0.095, 0.0213],
        [MUZZLE + 0.030, 0.0213],
        [MUZZLE + 0.030, 0.0060],
    ];
    Ok(geo::with_bone(
        &geo::fix_winding(&lathe(&prof, LONGKNIFE_DARK, 20, false)?),
        RIFLE,
    ))
}

/// `models(ix)`: the rounds, the cup and the Type 97 seated in it, by name.
///
/// # Errors
/// The Type 97's mesh missing from the game copy.
pub fn models(ix: &Index) -> Result<Vec<(&'static str, Geo)>, Bf1943Error> {
    Ok(vec![
        ("m9a1", m9a1(M7_SEAT)?),
        ("m22", m22(M7_SEAT)?),
        ("type2", type2(CUP_SEAT)?),
        ("type94", type94(CUP_SEAT)?),
        ("cup", cup_discharger()?),
        ("type97", projectile(ix, TYPE97_MESH, CUP_SEAT)?),
    ])
}
