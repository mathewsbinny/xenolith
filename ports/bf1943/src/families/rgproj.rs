//! `rg_projectiles.py` (with `rifle_grenades.texture()`): the rifle grenades' flying rounds and firings (the
//! `rifle_grenades` root). Each round of `rifle_grenades.models()` (M9A1, M22 on the Garand's M7; Type 2, Type 94 in
//! the Type 5's cup), centred on its middle, replaces both parts of the pineapple's rigid projectile mesh under
//! `Objects/Weapons/Projectiles/RifleGrenades/<round>_Projectile_Mesh`, drawn with the rounds' paint texture
//! (`RifleGrenades_D`: paints with wear and grain from NumPy's PCG64) and a neutral normal map (`shaders_rg.json`).
//! Their firings (`firings/`): the 40 mm HE / smoke rounds' firings renamed, with the Garand rifle grenade's firing
//! function, the round's mesh and name on the bullet, and for the anti-tank rounds the RPG's material and damage and
//! the M18's smaller blast. The pictures and the shader list's dry run are not made.

#![allow(
    clippy::indexing_slicing,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    clippy::too_many_lines,
    reason = "the Python reference's names, indexes and float arithmetic in its own order, kept for review against it"
)]

use regex::Regex;
use x360_frostbite::meshdata::Kind;
use x360_frostbite::picture::Pic;

use super::anims::{self, xml};
use super::attachments::{BORE, RIFLE, ng};
use super::geo::{self, Geo};
use super::nprng::Rng;
use super::rifles::{dbxedit_xml, import_like};
use super::soldiers::perr;
use super::w97::{self, Levels};
use super::{Ctx, Out, fail};
use crate::Bf1943Error;

const DONOR: &str = "Objects/Weapons/Projectiles/handgrenade_beach/US_Pineapple_Projectile_Mesh";
const FOLDER: &str = "Objects/Weapons/Projectiles/RifleGrenades";
/// The rounds' paint texture (in the root, `.res`).
pub const TEXTURE: &str = "Objects/Weapons/Projectiles/RifleGrenades/RifleGrenades_D";
/// The grime pass's label for the rounds' paint.
pub const GRIME_LABEL: &str = "Rifle grenades (ours)";
const ROUNDS: [(&str, &str); 4] = [
    ("m9a1", "M9A1"),
    ("m22", "M22"),
    ("type2", "Type2"),
    ("type94", "Type94"),
];
const RGL: &str = "Objects/Weapons/Handheld/Beach/M1Garand_rgl/M1Garand_rgl_Firing";
const HE: &str = "objects/weapons/handheld/ul_rgl_hk416/ul_rgl_hk416_firing";
const SMOKE: &str = "objects/weapons/handheld/ul_rgl_hk416/ul_smk_hk416_firing";
const B: &str = "Objects/Weapons/Handheld/Beach";
const AT_BULLET: [(&str, &str); 3] = [
    ("Material", "MissileGrenade"),
    ("StartDamage", "450"),
    ("EndDamage", "450"),
];
const AT_BLAST: [(&str, &str); 10] = [
    ("Material", "RPG_explosion"),
    ("CoreRadius", "0.25"),
    ("BlastDamage", "80"),
    ("InnerBlastRadius", "0.25"),
    ("BlastRadius", "2"),
    ("BlastImpulse", "10000"),
    ("ShockwaveDamage", "1"),
    ("ShockwaveRadius", "10"),
    ("ShockwaveImpulse", "2000"),
    ("ShockwaveTime", "0.3"),
];
const SIZE: usize = 256;
/// `GRENADE_RECTS` and `PAINT`, in their order.
const PAINTS: [(&str, [f64; 4], [f64; 3]); 8] = [
    ("od", [0.00, 0.00, 0.25, 1.00], [92.0, 96.0, 58.0]),
    ("grey", [0.25, 0.00, 0.50, 1.00], [150.0, 151.0, 146.0]),
    ("yellow", [0.50, 0.00, 0.56, 1.00], [205.0, 170.0, 40.0]),
    ("white", [0.56, 0.00, 0.62, 1.00], [222.0, 220.0, 210.0]),
    ("black", [0.62, 0.00, 0.75, 1.00], [34.0, 34.0, 36.0]),
    ("slots", [0.75, 0.00, 1.00, 0.50], [128.0, 130.0, 128.0]),
    ("canister", [0.75, 0.50, 1.00, 0.75], [112.0, 116.0, 98.0]),
    ("steel", [0.75, 0.75, 1.00, 1.00], [52.0, 54.0, 58.0]),
];

fn firing_of(key: &str) -> (String, &'static str, bool) {
    match key {
        "m9a1" => (format!("{B}/M1Garand_rgl/M1Garand_rgl_Firing_M9A1"), HE, true),
        "m22" => (format!("{B}/M1Garand_rgl/M1Garand_rgl_Firing_M22"), SMOKE, false),
        "type2" => (format!("{B}/Type5_rgl/Type5_rgl_Firing_Type2"), HE, true),
        _ => (format!("{B}/Type5_rgl/Type5_rgl_Firing_Type94"), SMOKE, false),
    }
}

/// `rifle_grenades.texture()`: the grenades' paints with wear and grain (RGB, 256 x 256).
#[must_use]
pub fn texture() -> Pic {
    let mut rng = Rng::new(1897);
    let mut img = vec![0.0f64; SIZE * SIZE * 3];
    let s = SIZE as f64;
    for (k, [u0, v0, u1, v1], paint) in PAINTS {
        let (x0, x1, y0, y1) = (
            (u0 * s) as usize,
            (u1 * s) as usize,
            (v0 * s) as usize,
            (v1 * s) as usize,
        );
        let (h, w) = (y1 - y0, x1 - x0);
        let n6 = rng.normals(0.0, 6.0, h * w);
        let n3 = rng.normals(0.0, 3.0, h * w * 3);
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    img[((y0 + y) * SIZE + x0 + x) * 3 + c] = paint[c] + (n6[y * w + x] + n3[(y * w + x) * 3 + c]);
                }
            }
        }
        let chips = rng.randoms(h * w);
        for y in 0..h {
            for x in 0..w {
                if chips[y * w + x] < 0.004 {
                    for c in 0..3 {
                        let j = ((y0 + y) * SIZE + x0 + x) * 3 + c;
                        img[j] = img[j] * 0.6 + 40.0;
                    }
                }
            }
        }
        if k == "slots" {
            let period = w as f64 / 8.0;
            for y in 0..h {
                for x in 0..w {
                    if (x as f64 + y as f64 * 0.6) % period < 2.2 {
                        for c in 0..3 {
                            img[((y0 + y) * SIZE + x0 + x) * 3 + c] *= 0.35;
                        }
                    }
                }
            }
        }
    }
    Pic {
        w: SIZE,
        h: SIZE,
        ch: 3,
        px: img.iter().map(|v| v.clamp(0.0, 255.0) as u8).collect(),
    }
}

/// `round_geo(g)`: centred on its middle on the bore, on the rifle bone.
fn round_geo(g: &Geo) -> Geo {
    let lo = g.pos.iter().map(|v| v[2]).fold(f64::INFINITY, f64::min);
    let hi = g.pos.iter().map(|v| v[2]).fold(f64::NEG_INFINITY, f64::max);
    let c = [BORE[0], BORE[1], f64::midpoint(lo, hi)];
    let mut o = geo::with_bone(g, RIFLE);
    for v in &mut o.pos {
        *v = [v[0] - c[0], v[1] - c[1], v[2] - c[2]];
    }
    o
}

/// `build_mesh(ix, key, g, work)`: the round's LOD (rigid: no bone palette), mesh set and asset partition; returns
/// (the mesh, its reference).
fn build_mesh(ctx: &Ctx<'_>, name: &str, g: &Geo, out: &mut Out) -> Result<(String, String), Bf1943Error> {
    let read = |n: &str| ctx.stock(n);
    let new = format!("{FOLDER}/{name}_Projectile_Mesh");
    let (_, mut s) = w97::open_lod(ctx, DONOR, 0)?;
    let names: Vec<String> = s.parts.iter().map(x360_frostbite::skinmesh::LodPart::name).collect();
    let tan = geo::tangents(g).map_err(perr)?;
    for n in &names {
        s.replace(n, &ng(g, &tan)).map_err(perr)?;
        let i = s.part(n).map_err(perr)?;
        s.parts[i].info.bones = Vec::new();
    }
    let data = s.to_bytes().map_err(perr)?;
    let lods = vec![(data, s.bounds().map_err(perr)?)];
    w97::write_mesh(&read, &new, DONOR, Kind::Rigid, &lods, true, out)?;
    let (_, r) = w97::primary_ref(&read, DONOR, &new)?;
    Ok((new, r))
}

/// `instance(x, kind)`: (guid, the whole instance text) of each instance of a type.
fn instances_of(x: &str, kind: &str) -> Result<Vec<(String, String)>, Bf1943Error> {
    let r = Regex::new(&format!(
        r#"(?s)<instance guid="([^"]+)" type="GameSharedResources\.{kind}"[^>]*>.*?</instance>"#
    ))
    .map_err(perr)?;
    Ok(r.captures_iter(x).map(|c| (c[1].to_owned(), c[0].to_owned())).collect())
}

fn one(x: &str, kind: &str, what: &str) -> Result<(String, String), Bf1943Error> {
    let mut v = instances_of(x, kind)?;
    if v.len() != 1 {
        return fail(format!("{what}: {} {kind} instances", v.len()));
    }
    Ok(v.remove(0))
}

fn search1(pat: &str, s: &str, what: &str) -> Result<String, Bf1943Error> {
    Regex::new(pat)
        .map_err(perr)?
        .captures(s)
        .map(|c| c[1].to_owned())
        .map_or_else(|| fail(format!("{what}: no match for {pat}")), Ok)
}

/// `set_fields(body, values, where)`: each field's first value replaced.
fn set_fields(body: &str, values: &[(&str, &str)], what: &str) -> Result<String, Bf1943Error> {
    let mut b = body.to_owned();
    for (f, v) in values {
        let r = Regex::new(&format!(r#"(<field name="{f}">)[^<]*(</field>)"#)).map_err(perr)?;
        if !r.is_match(&b) {
            return fail(format!("{what}: no field {f}"));
        }
        b = r
            .replacen(&b, 1, |c: &regex::Captures<'_>| format!("{}{v}{}", &c[1], &c[2]))
            .into_owned();
    }
    Ok(b)
}

/// `build_firing(ix, key, mesh_ref, work)`.
fn build_firing(ctx: &Ctx<'_>, key: &str, round: &str, mesh_ref: &str, out: &mut Out) -> Result<(), Bf1943Error> {
    let (new, base, anti_tank) = firing_of(key);
    let mut tmp = Out::default();
    let copy = anims::edit(ctx, base, &new, &[], &mut tmp)?;
    let mut x = dbxedit_xml(&copy, &new)?;
    let rgl = xml(&ctx.stock(&format!("{}.dbx", RGL.to_lowercase()))?, RGL)?;
    let (fguid, fold) = one(&x, "FiringFunctionData", &new)?;
    let (_, frgl) = one(&rgl, "FiringFunctionData", RGL)?;
    let proj = search1(r#"<field ref="([0-9a-f-]{36})" name="ProjectileData" />"#, &fold, &new)?;
    let body = Regex::new(r#"<field ref="[0-9a-f-]{36}" name="ProjectileData" />"#)
        .map_err(perr)?
        .replace_all(
            &frgl,
            regex::NoExpand(&format!("<field ref=\"{proj}\" name=\"ProjectileData\" />")),
        )
        .into_owned();
    let body = Regex::new(r#"<instance guid="[^"]+""#)
        .map_err(perr)?
        .replacen(&body, 1, regex::NoExpand(&format!("<instance guid=\"{fguid}\"")))
        .into_owned();
    x = x.replace(&fold, &body);
    let (_, bold) = one(&x, "BulletEntityData", &new)?;
    let mut bnew = Regex::new(r#"<field ref="[^"]+" name="Mesh" />"#)
        .map_err(perr)?
        .replacen(
            &bold,
            1,
            regex::NoExpand(&format!("<field ref=\"{mesh_ref}\" name=\"Mesh\" />")),
        )
        .into_owned();
    bnew = set_fields(&bnew, &[("Name", &format!("{round}_RifleGrenade"))], &new)?;
    if anti_tank {
        bnew = set_fields(&bnew, &AT_BULLET, &new)?;
        let expl = search1(r#"<field ref="([0-9a-f-]{36})" name="Explosion" />"#, &bnew, &new)?;
        let Some((_, eold)) = instances_of(&x, "ExplosionEntityData")?
            .into_iter()
            .find(|(g, _)| g.to_lowercase() == expl.to_lowercase())
        else {
            return fail(format!("{new}: no explosion {expl}"));
        };
        x = x.replace(&eold, &set_fields(&eold, &AT_BLAST, &new)?);
    }
    x = x.replace(&bold, &bnew);
    let d = import_like(&x, &copy, &new)?;
    let y = xml(&d, &new)?;
    let (_, b) = one(&y, "BulletEntityData", &new)?;
    let material = search1(r#"<field name="Material">([^<]*)<"#, &b, &new)?;
    if !b.contains(&format!("ref=\"{mesh_ref}\" name=\"Mesh\"")) || (material == "MissileGrenade") != anti_tank {
        return fail(format!("{new}: check failed (mesh, material {material})"));
    }
    out.say(format!("  {new}: material {material}"));
    out.write(&format!("firings/{new}.dbx"), d);
    Ok(())
}

/// The `rifle_grenades` root (`rg_projectiles.main` less its pictures and dry run) into `out`.
///
/// # Errors
/// A stock mesh or partition missing, an edit refused, no donor database, the encoder refusing.
pub fn build(ctx: &Ctx<'_>, levels: &mut Levels, out: &mut Out) -> Result<(), Bf1943Error> {
    let models = super::rgrenades::models(ctx.ix)?;
    let tex = super::type38::texture(&texture(), false).ok_or_else(|| perr(format!("{TEXTURE}: texwrite")))?;
    out.write(&format!("{TEXTURE}.res"), tex);
    let renames = [
        (
            "Objects/Weapons/Handheld/Beach/US_Pineapple_Gren/Textures/Pinapple_CM".to_owned(),
            TEXTURE.to_owned(),
        ),
        (
            "Objects/Weapons/Handheld/Beach/US_Pineapple_Gren/Textures/Pinapple_NM".to_owned(),
            "Objects/Weapons/Common/Neutral_N".to_owned(),
        ),
    ];
    let (mut entries, mut parts) = (Vec::new(), Vec::new());
    for (key, round) in ROUNDS {
        let Some((_, g)) = models.iter().find(|(k, _)| *k == key) else {
            return fail(format!("rifle grenades: no model {key}"));
        };
        let g = round_geo(g);
        let (new, r) = build_mesh(ctx, round, &g, out)?;
        let (e, p) = levels.shader_list(&new, DONOR, &[("us_pinapple_shader", &renames)])?;
        entries.extend(e);
        parts.extend(p);
        out.say(format!("{new}: {} triangles", g.tris.len()));
        build_firing(ctx, key, round, &r, out)?;
    }
    out.write(
        "shaders_rg.json",
        w97::shader_json(entries, parts, &[TEXTURE.to_owned()]),
    );
    Ok(())
}
