//! `winchester1897.py`: the Winchester Model 1897 trench gun from the CC-BY model ("Winchester Model 1897" by buh),
//! fitted onto Vietnam's Remington 870 so it uses the 870's skeleton and animations (the `m1897` root). The model is
//! turned half a turn about y and moved onto the 870 (`FIT`); the slide group rides the pump bone, the rest the gun
//! bone, each stored less its bone's idle placement. The first-person LOD: the 870's accessories part becomes the
//! 1897, its main part a one-triangle stub, its depth-only part the 1897 again; the three third-person LODs are the
//! same decimated. Textures: the model's two materials side by side in one 2048 x 1024 atlas (`_D` lifted to DICE's
//! diffuse level, `_N`, `_S` from metalness, roughness and occlusion); the shader entries are the 870's retextured
//! (`shaders_m1897.json`); the weapon and its slug / frag variants are the 870's partitions named M1897 on the new
//! meshes. The pictures are not made; the grime pass runs after (its `.orig` is this `_D`).

#![allow(
    clippy::indexing_slicing,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::too_many_lines,
    reason = "the Python reference's names, indexes and float arithmetic in its own order, kept for review against it"
)]

use x360_frostbite::decimate;
use x360_frostbite::meshdata::Kind;
use x360_frostbite::picture::Pic;

use super::anims::{Read, xml};
use super::attachments::ng;
use super::geo::{self, Geo};
use super::soldiers::perr;
use super::type38::{Poser, dice_diffuse, glb_doc, image, paste, specular, texture};
use super::w97::{self, Levels, Lod};
use super::{Ctx, Out, fail, ww2_guid};
use crate::Bf1943Error;

/// The model in bfo's `assets/ww2` (reassembled from its parts).
pub const M1897_GLB: &str = "models/m1897/winchester_model_1897.glb";
const STOCK: &str = "Objects/Weapons/Handheld/Vietnam/NAM_shg_870/NAM_shg_870_Mesh";
const NEW: &str = "Objects/Weapons/Handheld/Beach/US_shg_M1897/US_shg_M1897_Mesh";
const TEX: &str = "Objects/Weapons/Handheld/Beach/US_shg_M1897/M1897_";
const MAIN: &str = "jntWpn_2_Rem870_main";
const ZONLY: &str = "jntWpn_2_Rem870_main_ZOnly";
const ACC: &str = "jntWpn_1_Accessories_main";
const FIT: [f64; 3] = [0.0, 1.1704, 0.3375];
const ANIMS: &str = "animations/weapons/handheld/vietnam/nam_shg_870/1p/";
const RIFLE: i64 = 10;
const PUMP: i64 = 43;
const LEFT: i64 = 1;
const RIGHT: i64 = 0;
const LODS_3P: [i64; 3] = [2500, 1000, 450];
const WEAPON_STOCK: &str = "Objects/Weapons/Handheld/Vietnam/NAM_shg_870/NAM_shg_870";
const WEAPON: &str = "Objects/Weapons/Handheld/Beach/US_shg_M1897/US_shg_M1897";
const WEAPON_NAME: &str = "M1897";
const VARIANTS: [&str; 2] = ["_Slug", "_Frag"];
/// The grime pass's label for the M1897.
pub const GRIME_LABEL: &str = "M1897 (free model)";

/// The maps' names in the root (`<TEX>D.res`, ...).
#[must_use]
pub fn map(k: &str) -> String {
    format!("{TEX}{k}.res")
}

/// `geometry(load_1897())`: the 1897 as it shows, atlas texture coordinates, each vertex's bone; the shell left
/// out.
fn geometry(model: &[u8]) -> Result<Geo, Bf1943Error> {
    let parts = super::glb::load(model).map_err(perr)?;
    let mut g = Geo::default();
    for p in parts {
        if p.name.starts_with("12 cal") {
            continue;
        }
        let pos: Vec<[f64; 3]> = p
            .positions
            .iter()
            .map(|v| [-v[0] + FIT[0], v[1] + FIT[1], -v[2] + FIT[2]])
            .collect();
        let nrm: Vec<[f64; 3]> = p
            .normals
            .as_ref()
            .map_or_else(Vec::new, |n| n.iter().map(|v| [-v[0], v[1], -v[2]]).collect());
        let right = p.material == Some(RIGHT);
        let uv: Vec<[f64; 2]> = p.uvs.as_ref().map_or_else(Vec::new, |u| {
            u.iter()
                .map(|v| [v[0] / 2.0 + if right { 0.5 } else { 0.0 }, v[1]])
                .collect()
        });
        let bone = if p.name.starts_with("m 97 add1") { PUMP } else { RIFLE };
        g.extend(&geo::new(pos, nrm, uv, p.indices.clone(), bone));
    }
    Ok(g)
}

/// `stub()`: one degenerate triangle at the weapon root.
fn stub() -> Geo {
    geo::new(
        vec![[0.0; 3]; 3],
        vec![[0.0, 1.0, 0.0]; 3],
        vec![[0.0; 2]; 3],
        vec![[0, 1, 2]],
        RIFLE,
    )
}

fn put(s: &mut x360_frostbite::skinmesh::SkinnedLod, part: &str, g: &Geo) -> Result<(), Bf1943Error> {
    let tan = geo::tangents(g).map_err(perr)?;
    s.replace(part, &ng(g, &tan)).map_err(perr)
}

/// `build_1p` and `build_3p`.
fn build_lods(ctx: &Ctx<'_>, g: &Geo) -> Result<(Vec<Lod>, Vec<Lod>), Bf1943Error> {
    let (_, mut s) = w97::open_lod(ctx, STOCK, 0)?;
    put(&mut s, ACC, g)?;
    put(&mut s, MAIN, &stub())?;
    put(&mut s, ZONLY, g)?;
    let lods1 = vec![(s.to_bytes().map_err(perr)?, s.bounds().map_err(perr)?)];
    let mut lods3 = Vec::new();
    for (lod, target) in LODS_3P.iter().enumerate() {
        let d = decimate::decimate(&g.pos, &g.tris, &g.bone, *target, 10.0, None).map_err(perr)?;
        let d = Geo {
            pos: d.used.iter().map(|&u| g.pos[u]).collect(),
            nrm: d.used.iter().map(|&u| g.nrm[u]).collect(),
            uv: d.used.iter().map(|&u| g.uv[u]).collect(),
            tris: d.tris.iter().map(|t| t.map(|i| i as i64)).collect(),
            bone: d.used.iter().map(|&u| g.bone[u]).collect(),
        };
        let (_, mut s) = w97::open_lod(ctx, &format!("{STOCK}3p"), lod)?;
        if lod == 0 {
            put(&mut s, ACC, &d)?;
            put(&mut s, "jntWpn_4_Rem870_main", &stub())?;
            put(&mut s, "jntWpn_4_Rem870_main_ZOnly", &d)?;
        } else {
            put(&mut s, "jntWpn_4_Rem870_main_3P", &d)?;
            put(&mut s, "jntWpn_4_Rem870_main_3P_ZOnly", &d)?;
        }
        lods3.push((s.to_bytes().map_err(perr)?, s.bounds().map_err(perr)?));
    }
    Ok((lods1, lods3))
}

fn hstack(a: &Pic, b: &Pic) -> Result<Pic, Bf1943Error> {
    if a.h != b.h || a.ch != 3 || b.ch != 3 {
        return fail("m1897: the materials' maps differ in height");
    }
    let mut p = Pic {
        w: a.w + b.w,
        h: a.h,
        ch: 3,
        px: vec![0; (a.w + b.w) * a.h * 3],
    };
    paste(&mut p, 0, 0, a);
    paste(&mut p, 0, a.w, b);
    Ok(p)
}

/// `atlas()`: (D, N, S), `.007` left, `.008` right.
fn atlas(model: &[u8]) -> Result<[Pic; 3], Bf1943Error> {
    let (doc, bin) = glb_doc(model)?;
    let tex = |v: &serde_json::Value| v["index"].as_u64().ok_or_else(|| perr("glb: no texture index"));
    let maps = |m: i64| -> Result<[Pic; 3], Bf1943Error> {
        let mat = &doc["materials"][m as usize];
        let pbr = &mat["pbrMetallicRoughness"];
        Ok([
            image(&doc, bin, tex(&pbr["baseColorTexture"])?)?,
            image(&doc, bin, tex(&mat["normalTexture"])?)?,
            image(&doc, bin, tex(&pbr["metallicRoughnessTexture"])?)?,
        ])
    };
    let (l, r) = (maps(LEFT)?, maps(RIGHT)?);
    Ok([
        dice_diffuse(&hstack(&l[0], &r[0])?),
        hstack(&l[1], &r[1])?,
        hstack(&specular(&l[2]), &specular(&r[2]))?,
    ])
}

/// `_copy_weapon(ix, stock, new, mesh_refs, more)`.
fn copy_weapon(read: &Read<'_>, stock: &str, new: &str, swaps: &[(String, String)]) -> Result<Vec<u8>, Bf1943Error> {
    let data = read(&format!("{stock}.dbx"))?;
    let x = xml(&data, stock)?;
    let mut more = Vec::new();
    for (old, to) in swaps {
        if !x.contains(&format!("ref=\"{old}\"")) {
            return fail(format!("{stock}: no reference to {old}"));
        }
        more.push(format!("replace={old}|{to}"));
    }
    let wd = super::rifles::instances(&x)
        .into_iter()
        .find(|(_, t, _)| t.ends_with("SoldierWeaponData"))
        .map(|(g, _, _)| g)
        .map_or_else(|| fail(format!("{stock}: no SoldierWeaponData")), Ok)?;
    more.push(format!("setfield={}|Name|{WEAPON_NAME}", ww2_guid(new, &wd)));
    let d = w97::copy_partition(&data, &x, stock, new, &more)?;
    let y = xml(&d, new)?;
    if swaps.iter().any(|(_, r)| !y.contains(&format!("ref=\"{r}\""))) || y.contains("nam_shg_870_mesh") {
        return fail(format!("{new}: references missing or the 870's left"));
    }
    Ok(d)
}

/// `weapon(ix)`: the 870's weapon and its slug / frag variants under the M1897's names on the 1897's meshes.
fn weapon(read: &Read<'_>, out: &mut Out) -> Result<(), Bf1943Error> {
    let mut refs = Vec::new();
    for (stock, new) in [
        (STOCK.to_owned(), NEW.to_owned()),
        (format!("{STOCK}3p"), format!("{NEW}3p")),
    ] {
        refs.push(w97::primary_ref(read, &stock, &new)?);
    }
    let stock_x = xml(&read(&format!("{WEAPON_STOCK}.dbx"))?, WEAPON_STOCK)?;
    let mut variants = Vec::new();
    for v in VARIANTS {
        let new = format!("{WEAPON}{v}");
        let d = copy_weapon(read, &format!("{WEAPON_STOCK}{v}"), &new, &refs)?;
        let pat = format!(
            r#"ref="({}/[0-9a-f-]{{36}})""#,
            regex::escape(&format!("{WEAPON_STOCK}{v}").to_lowercase())
        );
        let mut olds: Vec<String> = regex::Regex::new(&pat)
            .map_err(perr)?
            .captures_iter(&stock_x)
            .map(|c| c[1].to_owned())
            .collect();
        olds.sort();
        olds.dedup();
        let [old] = olds.as_slice() else {
            return fail(format!(
                "{WEAPON_STOCK}: {} references to {WEAPON_STOCK}{v}",
                olds.len()
            ));
        };
        let og = old.rsplit('/').next().unwrap_or("").to_uppercase();
        let to = format!("{}/{}", new.to_lowercase(), ww2_guid(&new, &og).to_lowercase());
        if !xml(&d, &new)?.contains(&format!(
            "<instance guid=\"{}\"",
            to.rsplit('/').next().unwrap_or("").to_uppercase()
        )) {
            return fail(format!("{new}: no instance {to}"));
        }
        out.write(&format!("{new}.dbx"), d);
        variants.push((old.clone(), to));
    }
    let mut swaps = refs;
    swaps.extend(variants);
    let d = copy_weapon(read, WEAPON_STOCK, WEAPON, &swaps)?;
    out.write(&format!("{WEAPON}.dbx"), d);
    Ok(())
}

/// The `m1897` root (`winchester1897.main` less its pictures) into `out`; `model`: the CC-BY model's glTF binary.
///
/// # Errors
/// A stock mesh, animation or partition missing, the model or its maps unread, an edit refused, no donor database.
#[allow(clippy::many_single_char_names, reason = "winchester1897.py's names")]
pub fn build(ctx: &Ctx<'_>, model: &[u8], levels: &mut Levels, out: &mut Out) -> Result<(), Bf1943Error> {
    let read = |n: &str| ctx.stock(n);
    let poser = Poser::new(&read)?;
    let idle = Poser::tracks_in(&read, ANIMS, "1p_idle1")?;
    let shown = geometry(model)?;
    let g = poser.stored(&shown, &idle);
    let (lods1, lods3) = build_lods(ctx, &g)?;
    out.say(format!(
        "first person: {} triangles, {} vertices; {} bytes",
        g.tris.len(),
        g.pos.len(),
        lods1[0].0.len()
    ));
    w97::write_mesh(&read, NEW, STOCK, Kind::Skinned, &lods1, true, out)?;
    w97::write_mesh(
        &read,
        &format!("{NEW}3p"),
        &format!("{STOCK}3p"),
        Kind::Skinned,
        &lods3,
        true,
        out,
    )?;
    let [d, n, s] = atlas(model)?;
    for (k, img) in [("D", d), ("N", n), ("S", s)] {
        let t = texture(&img, k == "N").ok_or_else(|| perr(format!("{TEX}{k}: texwrite")))?;
        out.write(&map(k), t);
    }
    let acc: Vec<(String, String)> = ["D", "N", "S"]
        .iter()
        .map(|k| {
            (
                format!("Objects/Weapons/Handheld/Vietnam/Common/Accesories_{k}"),
                format!("{TEX}{k}"),
            )
        })
        .collect();
    let far = vec![(
        "Objects/Weapons/Handheld/Vietnam/NAM_shg_870/870MCS_D".to_owned(),
        format!("{TEX}D"),
    )];
    let (mut entries, mut parts) = (Vec::new(), Vec::new());
    for (new, stock) in [
        (NEW.to_owned(), STOCK.to_owned()),
        (format!("{NEW}3p"), format!("{STOCK}3p")),
    ] {
        let (e, p) = levels.shader_list(&new, &stock, &[("accessories_main", &acc), ("rem870_main_3p", &far)])?;
        entries.extend(e);
        parts.extend(p);
    }
    out.write(
        "shaders_m1897.json",
        w97::shader_json(entries, parts, &["D", "N", "S"].map(|k| format!("{TEX}{k}"))),
    );
    weapon(&read, out)
}
