//! `bf1943_jp_bazooka.py`: the textures Battlefield 1943's Japanese bazooka draws with, converted for the PC (the
//! `bf1943_jp_bazooka` root). Its material (`M18_mesh_jap_Mesh`) samples the US bazooka's `US_M18_CM` / `US_M18_NM`
//! and BF1943's shared textures; the ones under the M18 folder are converted under the game's names. The picture of
//! the three bazookas is not made.

use std::collections::BTreeSet;

use super::kitbags::{entry_textures, parse_db};
use super::soldiers::perr;
use super::{Ctx, Out};
use crate::Bf1943Error;

const M18: &str = "Objects/Weapons/Handheld/Beach/M18";
const DB: &str = "levels/wake_island_s/shaders/single.res";

/// `material_textures(src)`: the (Japanese, US) meshes' texture names from Wake Island's database, each sorted.
fn material_textures(ctx: &Ctx<'_>) -> Result<[Vec<String>; 2], Bf1943Error> {
    let d = ctx.src.data(DB)?;
    let db = parse_db(&d, 9, DB)?;
    let of = |mesh: String| -> Vec<String> {
        let pre = format!("{}/", mesh.to_lowercase());
        let set: BTreeSet<String> = entry_textures(&db, &|n| n.to_lowercase().starts_with(&pre))
            .into_iter()
            .flat_map(|(_, refs)| refs.into_iter().map(|(_, _, t)| t))
            .collect();
        set.into_iter().collect()
    };
    Ok([
        of(format!("{M18}/M18_mesh_jap_Mesh")),
        of(format!("{M18}/M18_mesh_Mesh")),
    ])
}

/// The `bf1943_jp_bazooka` root (`bf1943_jp_bazooka.main` less its picture) into `out`.
///
/// # Errors
/// Wake Island's database missing or unread, or a texture the converter refuses.
pub fn build(ctx: &Ctx<'_>, out: &mut Out) -> Result<(), Bf1943Error> {
    let [jp, us] = material_textures(ctx)?;
    out.say(format!("{M18}/M18_mesh_jap_Mesh: {}", jp.join(", ")));
    out.say(format!("{M18}/M18_mesh_Mesh: {}", us.join(", ")));
    let pre = format!("{}/", M18.to_lowercase());
    for name in &jp {
        let rel = format!("{}.res", name.to_lowercase());
        if !rel.starts_with(&pre) {
            continue;
        }
        if !ctx.src.has(&rel) {
            out.say(format!("  {name}: not in BF1943's files"));
            continue;
        }
        let b = x360_frostbite::texture::convert(&ctx.src.data(&rel)?).map_err(|e| perr(format!("{name}: {e:?}")))?;
        out.say(format!("  {name}: converted"));
        out.write(&format!("{name}.res"), b);
    }
    Ok(())
}
