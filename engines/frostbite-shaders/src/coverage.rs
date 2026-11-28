//! `shader-coverage` (round SC1, CA0's method in Rust): for each PC renderer, a bundle's own mesh sets by content
//! group and status. A shader is DICE's when its code names DICE's compiler (HLSL 9.27.952.3022); ours name
//! `d3dcompiler_47`'s (10.1).

use std::collections::{BTreeMap, HashMap, HashSet};

use x360_frostbite::dbx;
use x360_frostbite::fbrb::{Bundle, BundleEntry};

use crate::shaderdb::{self, is_big_endian};

fn strip_res(p: &str) -> String {
    let l = p.to_ascii_lowercase().replace('\\', "/");
    l.strip_suffix(".res").map(str::to_owned).unwrap_or(l)
}

/// An entry's mesh (lower): the translator's `mesh_of`, and a soldier's (`<mesh>_Mesh/Characters/...`), which
/// `mesh_of` cuts at the material's last folder (`SC1a`'s "missing 9": every WW2 soldier mesh set counted as having
/// no entry though its entries are there).
#[must_use]
pub fn entry_mesh(name: &[u8]) -> Vec<u8> {
    let low = name.to_ascii_lowercase();
    let at = |p: &[u8]| low.windows(p.len()).position(|x| x == p);
    match at(b"_mesh/characters/") {
        Some(k) if at(b"_mesh/objects/").is_none_or(|o| k < o) => low[..k + 5].to_vec(),
        _ => crate::plan::mesh_of(name),
    }
}

fn is_mesh_set(e: &BundleEntry) -> bool {
    matches!(
        e.type_name.as_str(),
        "RigidMeshSet" | "SkinnedMeshSet" | "CompositeMeshSet" | "TreeMeshSet"
    )
}

/// CA0's content groups (`summ.group`), by entry name, mesh and material.
#[must_use]
pub fn group(name: &str, mesh: &str, shader: &str) -> &'static str {
    let n = format!("{name}|{shader}").to_ascii_lowercase();
    let m = mesh.to_ascii_lowercase();
    if n.contains("patchmask")
        || m.starts_with("terrains/")
        || (n.contains("/terrain") && n.contains("shaders"))
        || m.contains("terrain")
    {
        return "terrain";
    }
    if n.contains("water") || n.contains("ocean") || n.contains("caustic") {
        return "water";
    }
    if n.contains("sky") {
        return "sky";
    }
    if n.contains("undergrowth") || m.contains("grass") {
        return "undergrowth";
    }
    if n.contains("vegetation") || m.contains("tree") || n.contains("billboard") || n.contains("impostor") {
        return "vegetation";
    }
    if m.starts_with("characters/") {
        return "soldiers";
    }
    if m.contains("weapons/handheld")
        || m.contains("weapons/common")
        || (m.starts_with("objects/weapons/") && !m.contains("stationary") && !m.contains("projectile"))
    {
        return "weapons-handheld";
    }
    if m.contains("vehicles/air") || m.contains("corsair") || m.contains("zero") || m.contains("b25") {
        return "aircraft";
    }
    if m.contains("vehicles/") || m.contains("aircraftcarrier") || m.contains("stationary") {
        return "vehicles";
    }
    if m.contains("mesh_particles") || n.contains("effects") || n.contains("particle") || m.contains("projectile") {
        return "effects";
    }
    if n.contains("decal") || n.contains("road") || n.contains("strip") {
        return "decals/roads";
    }
    if m.starts_with("scenes/ui") || m.contains("ui/") || n.contains("minimap") {
        return "ui";
    }
    "objects/architecture"
}

/// The render-path groups of every `shaders.dbx` in the bundle: (group name lower, path).
#[must_use]
pub fn routes(arc: &Bundle) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for e in &arc.entries {
        if !e.name.to_ascii_lowercase().ends_with("shaders.dbx") {
            continue;
        }
        let Ok(xml) = dbx::to_xml(&e.data) else { continue };
        for c in xml.split("<complex>").skip(1) {
            let f = |k: &str| {
                c.split(&format!("<field name=\"{k}\">"))
                    .nth(1)
                    .and_then(|s| s.split("</field>").next())
                    .map(str::to_owned)
            };
            if let (Some(n), Some(p)) = (f("Name"), f("Path")) {
                out.push((n.to_ascii_lowercase(), p));
            }
        }
    }
    out
}

/// One renderer's table: group -> status -> entries (mesh sets for `missing` / `console-only`).
pub type Table = BTreeMap<&'static str, BTreeMap<&'static str, usize>>;

/// The coverage of a bundle: own mesh sets (stock-named twins left out), then per renderer the table of
/// **translated** (every program ours), **donor** (DICE's code), **mixed**, **missing** (a mesh set with no entry
/// in a database the bundle's `shaders.dbx` routes to that renderer) and **console-only** (no PC database routed).
///
/// # Errors
/// A database that does not read.
#[allow(clippy::too_many_lines)]
pub fn coverage(arc: &Bundle, stock: &HashSet<String>) -> Result<(usize, usize, Vec<(u32, usize, Table)>), String> {
    coverage_with(arc, stock, &[])
}

/// [`coverage`] with more mesh sets counted as the bundle's own: those of a shared bundle the level's databases draw
/// (`extra`, lower, no `.res`: BF1943's `ww2_common`, which holds 546 mesh sets and no database - SC1b-2).
///
/// # Errors
/// A database that does not read.
#[allow(clippy::too_many_lines)]
pub fn coverage_with(
    arc: &Bundle,
    stock: &HashSet<String>,
    extra: &[String],
) -> Result<(usize, usize, Vec<(u32, usize, Table)>), String> {
    let mut own: BTreeMap<String, &'static str> = BTreeMap::new();
    let mut twins = 0usize;
    let mine: Vec<String> = arc
        .entries
        .iter()
        .filter(|e| is_mesh_set(e))
        .map(|e| strip_res(&e.name))
        .chain(extra.iter().cloned())
        .collect::<std::collections::BTreeSet<String>>()
        .into_iter()
        .collect();
    for m in mine {
        if stock.contains(&m) {
            twins += 1;
        } else {
            let g = group(&m, &m, "");
            own.insert(m, g);
        }
    }
    let routes = routes(arc);
    let mut out = Vec::new();
    for dx in [9u32, 10, 11] {
        let want = format!("ShaderRenderPath_Dx{dx}");
        let ext = format!("Dx{dx}ShaderDatabase");
        let routed: Vec<&BundleEntry> = arc
            .entries
            .iter()
            .filter(|e| e.type_name == ext && !is_big_endian(&e.data))
            .filter(|e| routes.iter().any(|(n, p)| *p == want && strip_res(&e.name) == *n))
            .collect();
        let mut table: Table = BTreeMap::new();
        if routed.is_empty() {
            for g in own.values() {
                *table.entry(g).or_default().entry("console-only").or_default() += 1;
            }
            out.push((dx, 0, table));
            continue;
        }
        let mut covered: HashSet<String> = HashSet::new();
        for e in &routed {
            let db = shaderdb::parse(&e.data, if dx == 9 { 9 } else { 10 }, false)
                .map_err(|x| format!("{}: {x}", e.name))?;
            let dice = |code: &[u8]| crate::compiler_of(code).as_deref() == Some(crate::DICE_COMPILER);
            let cv: Vec<bool> = db.vs.iter().map(|s| dice(s.code)).collect();
            let cp: Vec<bool> = db.ps.iter().map(|s| dice(s.code)).collect();
            let groups: HashMap<&[u8], &[u16]> = db.groups.iter().map(|(g, v)| (*g, v.as_slice())).collect();
            for en in &db.entries {
                let mesh = String::from_utf8_lossy(&entry_mesh(&en.name)).into_owned();
                if !own.contains_key(&mesh) {
                    continue;
                }
                covered.insert(mesh.clone());
                let (mut d, mut o) = (0, 0);
                for &i in groups.get(en.guid).copied().unwrap_or_default() {
                    if let Ok([v, f, _, _]) = shaderdb::merge::program_refs(&db, usize::from(i)) {
                        for is_dice in [cv.get(v).copied().unwrap_or(false), cp.get(f).copied().unwrap_or(false)] {
                            if is_dice {
                                d += 1;
                            } else {
                                o += 1;
                            }
                        }
                    }
                }
                let st = match (d, o) {
                    (0, 0) => "no-programs",
                    (_, 0) => "donor",
                    (0, _) => "translated",
                    _ => "mixed",
                };
                let name = String::from_utf8_lossy(&en.name).into_owned();
                let g = group(&name, &mesh, name.get(mesh.len()..).unwrap_or_default());
                if st != "translated" && std::env::var_os("SC1_LIST").is_some() {
                    eprintln!("Dx{dx} {st} {g} {name}");
                }
                *table.entry(g).or_default().entry(st).or_default() += 1;
            }
        }
        for (m, g) in &own {
            if !covered.contains(m) {
                *table.entry(g).or_default().entry("missing").or_default() += 1;
            }
        }
        out.push((dx, routed.len(), table));
    }
    Ok((own.len(), twins, out))
}

/// The mesh-set names (lower, no `.res`) of a bundle: the stock list [`coverage`] leaves out as twins.
#[must_use]
pub fn mesh_names(arc: &Bundle) -> Vec<String> {
    arc.entries
        .iter()
        .filter(|e| is_mesh_set(e))
        .map(|e| strip_res(&e.name))
        .collect()
}

/// `shader-inventory`: every entry of every PC database the bundle's `shaders.dbx` routes that is not fully ours
/// (some program DICE-compiled), one tab-separated line each: API, status (`donor` / `mixed`), collection, entry,
/// its mesh (`-` for none). Every shaded thing counts, not only meshes: terrain, water, sky, decals.
///
/// # Errors
/// A database that does not read.
pub fn inventory(arc: &Bundle) -> Result<Vec<String>, String> {
    let routes = routes(arc);
    let mut out = Vec::new();
    for dx in [9u32, 10, 11] {
        let want = format!("ShaderRenderPath_Dx{dx}");
        let ext = format!("Dx{dx}ShaderDatabase");
        for e in arc
            .entries
            .iter()
            .filter(|e| e.type_name == ext && !is_big_endian(&e.data))
        {
            let coll = strip_res(&e.name);
            if !routes.iter().any(|(n, p)| *p == want && *n == coll) {
                continue;
            }
            let db = shaderdb::parse(&e.data, if dx == 9 { 9 } else { 10 }, false)
                .map_err(|x| format!("{}: {x}", e.name))?;
            let dice = |code: &[u8]| crate::compiler_of(code).as_deref() == Some(crate::DICE_COMPILER);
            let cv: Vec<bool> = db.vs.iter().map(|s| dice(s.code)).collect();
            let cp: Vec<bool> = db.ps.iter().map(|s| dice(s.code)).collect();
            let groups: HashMap<&[u8], &[u16]> = db.groups.iter().map(|(g, v)| (*g, v.as_slice())).collect();
            for en in &db.entries {
                let (mut d, mut o) = (0, 0);
                for &i in groups.get(en.guid).copied().unwrap_or_default() {
                    if let Ok([v, f, _, _]) = shaderdb::merge::program_refs(&db, usize::from(i)) {
                        for is in [cv.get(v).copied().unwrap_or(false), cp.get(f).copied().unwrap_or(false)] {
                            if is {
                                d += 1;
                            } else {
                                o += 1;
                            }
                        }
                    }
                }
                if d == 0 {
                    continue;
                }
                let mesh = String::from_utf8_lossy(&entry_mesh(&en.name)).into_owned();
                out.push(format!(
                    "Dx{dx}\t{}\t{coll}\t{}\t{}",
                    if o == 0 { "donor" } else { "mixed" },
                    String::from_utf8_lossy(&en.name),
                    if mesh.is_empty() { "-".to_owned() } else { mesh }
                ));
            }
        }
    }
    Ok(out)
}

/// The entry names of every Xbox 360 shader database in a bundle (the source names an inventory joins against).
#[must_use]
pub fn xbox_entries(arc: &Bundle) -> Vec<String> {
    let mut out = Vec::new();
    for e in arc
        .entries
        .iter()
        .filter(|e| e.type_name.contains("ShaderDatabase") && is_big_endian(&e.data))
    {
        if let Ok(db) = shaderdb::parse(&e.data, 9, true) {
            out.extend(db.entries.iter().map(|n| String::from_utf8_lossy(&n.name).into_owned()));
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "the tests' own fixtures")]
mod tests {
    use super::group;

    #[test]
    fn groups_as_ca0() {
        assert_eq!(
            group(
                "Objects/Weapons/Handheld/X/X_Mesh/S",
                "objects/weapons/handheld/x/x_mesh",
                "/S"
            ),
            "weapons-handheld"
        );
        assert_eq!(group("Characters/US/A_Mesh/S", "characters/us/a_mesh", ""), "soldiers");
        assert_eq!(group("Terrains/A/PatchMaskShaders/B", "terrains/a", ""), "terrain");
    }
}
