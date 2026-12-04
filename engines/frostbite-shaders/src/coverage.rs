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
    // a character before the name tests below (RX-TOOLS-1, AUD-BC1: Sweetwater's head meshes were filed under
    // water by their name)
    if m.starts_with("characters/") {
        return "soldiers";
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
    let extra: BTreeMap<String, String> = extra.iter().map(|m| (m.clone(), String::new())).collect();
    coverage_with_twins(arc, stock, &HashMap::new(), &extra)
}

/// [`coverage_with`] with SHA-1 twin verification (`CV4`): when `stock_hashes` maps a stock mesh-set name to its
/// DICE PC SHA-1 hex digest, a mesh set in `arc` is counted as a hash-identical DICE twin (`native` in the renderer
/// table, and included in the returned twin count) only when its bytes match `stock_hashes`. A same-named mesh whose
/// bytes differ from stock stays in `own` so its shader status is audited. `extra` ([`coverage_with`]'s shared
/// mesh sets) maps each name to its SHA-1 ([`mesh_hashes`] of the shared bundle; empty: not known), so a shared mesh
/// set is hash-checked as the bundle's own are (RX-TOOLS-1: `--meshes-of` never was, and BF1943's `ww2_common` DICE
/// twins counted as 530 "missing").
///
/// # Errors
/// A database that does not read.
#[allow(clippy::too_many_lines)]
pub fn coverage_with_twins(
    arc: &Bundle,
    stock: &HashSet<String>,
    stock_hashes: &HashMap<String, String>,
    extra: &BTreeMap<String, String>,
) -> Result<(usize, usize, Vec<(u32, usize, Table)>), String> {
    coverage_opts(arc, stock, stock_hashes, extra, &Opts::default())
}

/// What [`coverage_opts`] counts apart from the level's shaders (RX-BF43-4 / RX-BF43-5): none by default.
#[derive(Debug, Clone, Default)]
pub struct Opts {
    /// The meshes the level draws as DICE's own, by hash or field proof (`bundles::dice_twins` against DICE's
    /// bundles): `native`, as hash-identical stock twins are.
    pub dice_twins: HashSet<String>,
    /// Each mesh's materials as its mesh set (the one the level's stack resolves) names them, lower: an entry of
    /// the mesh no set names is never looked up by a draw - `orphan`, left out of the count.
    pub drawn: HashMap<String, HashSet<Vec<u8>>>,
    /// The ruling's hand-held weapons with no BF1943 Xbox source ([`NO_XBOX_SOURCE`]): their DICE programs count
    /// as `native-weapon` (BFBC2's weapon shader), left out of the 100 % count.
    pub native_weapons: bool,
}

/// The user's ruling (RX-BF43-5): the WW2 hand-held weapon materials that have no BF1943 Xbox source draw on
/// BFBC2's own weapon shaders (native), never translated - `(entry part, lower; why)`, on BF1943's weapon meshes
/// ([`WW2_WEAPON_ROOTS`]). The Type 38, the M1897 and the Type 100 carry DICE's BFBC2 (Vietnam) materials; the scopes'
/// and iron sights' `Glass` and the first-person M1 Garands' `Metal` are DICE's materials on BF1943's models, which
/// BF1943's database has no entry for.
pub const NO_XBOX_SOURCE: [(&str, &str); 6] = [
    ("/jap_type38/", "Type 38: DICE's BFBC2 materials, no BF1943 Xbox entry"),
    (
        "/us_shg_m1897/",
        "M1897: DICE's BFBC2 Remington 870 materials, no BF1943 Xbox entry",
    ),
    (
        "/jap_type100_flamethrower/",
        "Type 100 flamethrower: DICE's BFBC2 materials, no BF1943 Xbox entry",
    ),
    (
        "/vietnam/common/glass",
        "scope / iron-sight glass: DICE's Vietnam glass material, no BF1943 Xbox entry",
    ),
    (
        "/laserdesignator/shaders/glass",
        "binocular glass: DICE's material, no BF1943 Xbox entry",
    ),
    (
        "/beach/m1garand/shaders/metal",
        "first-person M1 Garand Metal: DICE's material, no BF1943 Xbox entry",
    ),
];

/// The meshes [`NO_XBOX_SOURCE`] applies to (lower prefixes): BF1943's hand-held weapons and binoculars, not DICE's
/// own Vietnam weapons and gadgets a level also draws.
pub const WW2_WEAPON_ROOTS: [&str; 2] = [
    "objects/weapons/handheld/beach/",
    "objects/weapons/handheld/binoculars/",
];

/// The ruling's reason a weapon entry has no BF1943 Xbox source ([`NO_XBOX_SOURCE`]), if it is one.
#[must_use]
pub fn no_xbox_source(entry: &str) -> Option<&'static str> {
    let l = entry.to_ascii_lowercase();
    if !WW2_WEAPON_ROOTS.iter().any(|r| l.starts_with(r)) {
        return None;
    }
    NO_XBOX_SOURCE.iter().find(|(k, _)| l.contains(k)).map(|(_, why)| *why)
}

/// [`coverage_with_twins`] with [`Opts`].
///
/// # Errors
/// A database that does not read.
#[allow(clippy::too_many_lines)]
pub fn coverage_opts(
    arc: &Bundle,
    stock: &HashSet<String>,
    stock_hashes: &HashMap<String, String>,
    extra: &BTreeMap<String, String>,
    opts: &Opts,
) -> Result<(usize, usize, Vec<(u32, usize, Table)>), String> {
    let mut own: BTreeMap<String, &'static str> = BTreeMap::new();
    let mut native_twins: BTreeMap<String, &'static str> = BTreeMap::new();
    let mut twins = 0usize;
    let mut arc_hashes = if stock_hashes.is_empty() {
        BTreeMap::new()
    } else {
        mesh_hashes(arc)
    };
    // the bundle's own bytes decide a name it holds too
    for (m, sha) in extra.iter().filter(|(_, sha)| !sha.is_empty()) {
        arc_hashes.entry(m.clone()).or_insert_with(|| sha.clone());
    }
    let mine: Vec<String> = arc
        .entries
        .iter()
        .filter(|e| is_mesh_set(e))
        .map(|e| strip_res(&e.name))
        .chain(extra.keys().cloned())
        .collect::<std::collections::BTreeSet<String>>()
        .into_iter()
        .collect();
    for m in mine {
        if opts.dice_twins.contains(&m) {
            twins += 1;
            native_twins.insert(m.clone(), group(&m, &m, ""));
        } else if let Some(stock_sha) = stock_hashes.get(&m) {
            if arc_hashes.get(&m).is_some_and(|h| h.eq_ignore_ascii_case(stock_sha)) {
                twins += 1;
                native_twins.insert(m.clone(), group(&m, &m, ""));
            } else {
                let g = group(&m, &m, "");
                own.insert(m, g);
            }
        } else if stock.contains(&m) {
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
        for g in native_twins.values() {
            *table.entry(g).or_default().entry("native").or_default() += 1;
        }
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
                let mut mesh = String::from_utf8_lossy(&entry_mesh(&en.name)).into_owned();
                if !own.contains_key(&mesh) {
                    // a mesh under levels/ whose shader path starts with another root (the minimap meshes'
                    // Terrains/<T>/Shaders/...): the longest own mesh the entry name starts with
                    let low = String::from_utf8_lossy(&en.name).to_ascii_lowercase();
                    if let Some(m) = low
                        .match_indices('/')
                        .map(|(i, _)| &low[..i])
                        .rfind(|p| own.contains_key(*p))
                    {
                        m.clone_into(&mut mesh);
                    }
                }
                if !own.contains_key(&mesh) {
                    if std::env::var_os("SC1_LIST").is_some() && mesh.contains("/ui/") {
                        eprintln!(
                            "Dx{dx} entry of no own mesh {mesh} ({})",
                            String::from_utf8_lossy(&en.name)
                        );
                    }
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
                let mut st = match (d, o) {
                    (0, 0) => "no-programs",
                    (_, 0) => "donor",
                    (0, _) => "translated",
                    _ => "mixed",
                };
                let name = String::from_utf8_lossy(&en.name).into_owned();
                let g = group(&name, &mesh, name.get(mesh.len()..).unwrap_or_default());
                let material = name
                    .get(mesh.len() + 1..)
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .into_bytes();
                let mut why = String::new();
                if opts.drawn.get(&mesh).is_some_and(|m| !m.contains(&material)) {
                    // no mesh set of the mesh names this material: no draw looks the entry up
                    st = "orphan";
                } else if st == "donor"
                    && opts.native_weapons
                    && let Some(w) = no_xbox_source(&name)
                {
                    st = "native-weapon";
                    why = format!(" ({w})");
                }
                if st != "translated" && std::env::var_os("SC1_LIST").is_some() {
                    eprintln!("Dx{dx} {st} {g} {name}{why}");
                }
                *table.entry(g).or_default().entry(st).or_default() += 1;
            }
        }
        for (m, g) in &own {
            if !covered.contains(m) {
                if std::env::var_os("SC1_LIST").is_some() {
                    eprintln!("Dx{dx} missing {g} {m}");
                }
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

/// The mesh-set names (lower, no `.res`) and SHA-1 hex digests of a bundle (`CV4` twin identity hash).
#[must_use]
pub fn mesh_hashes(arc: &Bundle) -> BTreeMap<String, String> {
    arc.entries
        .iter()
        .filter(|e| is_mesh_set(e))
        .map(|e| {
            let sha = sha1_smol::Sha1::from(&e.data).digest().to_string();
            (strip_res(&e.name), sha)
        })
        .collect()
}

/// The PC databases [`inventory`] reads, in its order: (renderer, entry index in the bundle, routed). A database is
/// read for the renderer a `shaders.dbx` of the bundle routes it to; one no route names at all (a UI scene's: the
/// Gunrack's, the 3D minimap's) for its type's renderer, as unrouted (RX-TOOLS-1: such databases were skipped).
#[must_use]
pub fn inventoried(arc: &Bundle) -> Vec<(u32, usize, bool)> {
    let routes = routes(arc);
    let mut out = Vec::new();
    for dx in [9u32, 10, 11] {
        let want = format!("ShaderRenderPath_Dx{dx}");
        let ext = format!("Dx{dx}ShaderDatabase");
        for (k, e) in arc.entries.iter().enumerate() {
            if e.type_name != ext || is_big_endian(&e.data) {
                continue;
            }
            let coll = strip_res(&e.name);
            let unrouted = !routes.iter().any(|(n, _)| *n == coll);
            if unrouted || routes.iter().any(|(n, p)| *p == want && *n == coll) {
                out.push((dx, k, !unrouted));
            }
        }
    }
    out
}

/// `shader-inventory`: every entry of every PC database of the bundle ([`inventoried`]) that is not fully ours
/// (some program DICE-compiled), one tab-separated line each: API, status (`donor` / `mixed`), collection (an
/// unrouted database's marked ` (unrouted)`), entry, its mesh (`-` for none). Every shaded thing counts, not only
/// meshes: terrain, water, sky, decals.
///
/// # Errors
/// A database that does not read.
pub fn inventory(arc: &Bundle) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for (dx, k, routed) in inventoried(arc) {
        let Some(e) = arc.entries.get(k) else { continue };
        let coll = strip_res(&e.name);
        let label = if routed {
            coll.clone()
        } else {
            format!("{coll} (unrouted)")
        };
        let db =
            shaderdb::parse(&e.data, if dx == 9 { 9 } else { 10 }, false).map_err(|x| format!("{}: {x}", e.name))?;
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
                "Dx{dx}\t{}\t{label}\t{}\t{}",
                if o == 0 { "donor" } else { "mixed" },
                String::from_utf8_lossy(&en.name),
                if mesh.is_empty() { "-".to_owned() } else { mesh }
            ));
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

/// `shader-constants` (SC1b-2, the engine contract): for each entry whose name holds `part` (lower) in a bundle's
/// database of `dx` (0: the Xbox 360 one), each program's pass and kind, then its vertex and pixel shader's constant
/// table (name, register, count) and, for Xenos code, the float constant registers its ALU instructions read
/// (`read c..`: literals excluded). One line each.
///
/// # Errors
/// A database that does not read.
pub fn entry_constants(arc: &Bundle, dx: u32, part: &str) -> Result<Vec<String>, String> {
    use x360_xenos_shader::xenos;
    let mut out = Vec::new();
    let part = part.to_ascii_lowercase();
    for e in &arc.entries {
        let be = is_big_endian(&e.data);
        let ok = if dx == 0 {
            e.type_name.contains("ShaderDatabase") && be
        } else {
            e.type_name == format!("Dx{dx}ShaderDatabase") && !be
        };
        if !ok {
            continue;
        }
        let db = shaderdb::parse(&e.data, if dx == 9 || dx == 0 { 9 } else { 10 }, be).map_err(|x| x.to_string())?;
        let groups: HashMap<&[u8], &[u16]> = db.groups.iter().map(|(g, v)| (*g, v.as_slice())).collect();
        for en in &db.entries {
            let name = String::from_utf8_lossy(&en.name).into_owned();
            if !name.to_ascii_lowercase().contains(&part) {
                continue;
            }
            out.push(format!("== {name}"));
            for &i in groups.get(en.guid).copied().unwrap_or_default() {
                let i = usize::from(i);
                let k = db.keys.get(i).copied().unwrap_or_default();
                let Ok([v, f, _, _]) = shaderdb::merge::program_refs(&db, i) else {
                    continue;
                };
                for bi in [2usize, 3] {
                    let Some(&p) = db.programs.get(i) else { break };
                    let Some(r) = shaderdb::query::program_refs(p, be) else {
                        break;
                    };
                    if let Some(blk) = db.params.get(r[bi] as usize) {
                        let named: Vec<String> = shaderdb::query::block_constants(blk, be)
                            .iter()
                            .map(|c| {
                                format!(
                                    "{}@c{}={:?}/{}",
                                    String::from_utf8_lossy(c.name),
                                    c.register,
                                    c.values,
                                    c.components
                                )
                            })
                            .collect();
                        out.push(format!("    program block {} constants: {}", bi - 1, named.join(" ")));
                    }
                }
                out.push(format!(
                    "  program {i}: pass {} kind {} instanced {} variant {}",
                    k.get(0x30).copied().unwrap_or(0),
                    k.get(0x33).copied().unwrap_or(0),
                    k.get(0x34).copied().unwrap_or(0),
                    k.get(0x38).copied().unwrap_or(0)
                ));
                for (what, sh, px) in [("vs", db.vs.get(v), false), ("ps", db.ps.get(f), true)] {
                    let Some(sh) = sh else { continue };
                    let code = sh.code;
                    // the binding table: (parameter id, register, index, count) records the engine writes
                    if let Some(bt) = db.bindings.get(sh.binding as usize) {
                        let u16_at = |o: usize| -> usize {
                            bt.get(o..o + 2).map_or(0, |x| {
                                usize::from(if be {
                                    u16::from_be_bytes([x[0], x[1]])
                                } else {
                                    u16::from_le_bytes([x[0], x[1]])
                                })
                            })
                        };
                        let (k, first) = (u16_at(0), u16_at(2));
                        let recs: Vec<String> = (0..k)
                            .filter_map(|j| bt.get(4 + 4 * j..8 + 4 * j))
                            .map(|r| format!("id{}@c{}[{}]x{}", r[0], r[1], r[2], r[3]))
                            .collect();
                        out.push(format!("    {what} binding first c{first}: {}", recs.join(" ")));
                    }
                    // the shader's own block's named constants (what an engine system writes by name)
                    if let Some(blk) = db.params.get(sh.param as usize) {
                        let named: Vec<String> = shaderdb::query::block_constants(blk, be)
                            .iter()
                            .map(|c| {
                                format!(
                                    "{}@c{}={:?}/{}",
                                    String::from_utf8_lossy(c.name),
                                    c.register,
                                    c.values,
                                    c.components
                                )
                            })
                            .collect();
                        out.push(format!("    {what} own block constants: {}", named.join(" ")));
                    }
                    if be {
                        match xenos::parse(code, Some(px)) {
                            Ok(sh) => {
                                let ct: Vec<String> = sh
                                    .constants()
                                    .iter()
                                    .map(|c| format!("{}:{:?}@{}x{}", c.name, c.regset, c.reg, c.count))
                                    .collect();
                                let lits: std::collections::BTreeSet<i64> = sh.literals.iter().map(|l| l.0).collect();
                                let mut read = std::collections::BTreeSet::new();
                                for ins in &sh.instructions {
                                    if let xenos::InstrKind::Alu(a) = &ins.kind {
                                        for o in a.vector_operands.iter().chain(&a.scalar_operands) {
                                            if o.file == xenos::File::Const && !lits.contains(&i64::from(o.index)) {
                                                read.insert(o.index);
                                            }
                                        }
                                    }
                                }
                                out.push(format!("    {what} ctab {} | read c{read:?}", ct.join(" ")));
                            }
                            Err(x) => out.push(format!("    {what} xenos error {x}")),
                        }
                    } else if dx == 9 {
                        let body = code.get(1..).unwrap_or_default();
                        let ct: Vec<String> = crate::pcbuild::consts_dx9(body)
                            .iter()
                            .map(|(n, r, c)| format!("{n}@{r}x{c}"))
                            .collect();
                        out.push(format!("    {what} ctab {}", ct.join(" ")));
                    }
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "the tests' own fixtures")]
mod tests {
    use super::{coverage_with_twins, group, inventoried, inventory, mesh_hashes, no_xbox_source};
    use crate::shaderdb::{self, Named, Shader, ShaderDb};
    use std::collections::{BTreeMap, HashMap, HashSet};
    use x360_frostbite::fbrb::{Bundle, BundleEntry};

    #[test]
    fn no_xbox_source_is_the_ruling_on_bf1943_weapons_alone() {
        let b = "Objects/Weapons/Handheld/Beach/";
        assert!(
            no_xbox_source(&format!(
                "{b}Jap_Type38/Type38_Mesh/Objects/Weapons/Handheld/Vietnam/Common/Glass"
            ))
            .is_some()
        );
        assert!(
            no_xbox_source(&format!(
                "{b}M1Garand_rgl/M1Garand_rgl_Mesh/Objects/Weapons/Handheld/Beach/M1Garand/Shaders/Metal"
            ))
            .is_some()
        );
        // BF1943's own material on its own model: translated, not native
        assert!(
            no_xbox_source(&format!(
                "{b}M1Garand/M1Garand_Mesh3p/Objects/Weapons/Handheld/Beach/M1Garand/Shaders/M1Garand_Main"
            ))
            .is_none()
        );
        // DICE's own Vietnam gadget: not this ruling's
        assert!(
            no_xbox_source(
                "Objects/Weapons/Handheld/Vietnam/NAM_gadget_Defib/NAM_gadget_Defib_Mesh/Objects/Weapons/Handheld/Vietnam/Common/Glass"
            )
            .is_none()
        );
    }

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
        // RX-TOOLS-1: a character's name is not its group (Sweetwater's heads are soldiers, not water)
        assert_eq!(
            group(
                "Characters/US/Sweetwater/Sweetwater_Head_Mesh/Skin",
                "characters/us/sweetwater/sweetwater_head_mesh",
                "/Skin"
            ),
            "soldiers"
        );
        assert_eq!(
            group("Objects/Water/Ocean_Mesh/W", "objects/water/ocean_mesh", "/W"),
            "water"
        );
    }

    #[test]
    fn hash_identical_dice_twins_count_as_native() {
        let stock_arc = Bundle::new(vec![
            BundleEntry::new("Objects/Props/Crate_Mesh.res", "RigidMeshSet", b"same-bytes".to_vec()),
            BundleEntry::new(
                "Objects/Props/Barrel_Mesh.res",
                "RigidMeshSet",
                b"stock-barrel".to_vec(),
            ),
        ]);
        let stock_hashes: HashMap<String, String> = mesh_hashes(&stock_arc).into_iter().collect();

        let mod_arc = Bundle::new(vec![
            BundleEntry::new("Objects/Props/Crate_Mesh.res", "RigidMeshSet", b"same-bytes".to_vec()),
            BundleEntry::new(
                "Objects/Props/Barrel_Mesh.res",
                "RigidMeshSet",
                b"ported-barrel".to_vec(),
            ),
        ]);
        let (own, twins, tables) =
            coverage_with_twins(&mod_arc, &HashSet::new(), &stock_hashes, &BTreeMap::new()).unwrap();
        assert_eq!(twins, 1, "only hash-identical Crate_Mesh is a DICE twin");
        assert_eq!(own, 1, "modified Barrel_Mesh remains in own for audit");
        let dx9 = &tables[0].2;
        assert_eq!(dx9["objects/architecture"].get("native"), Some(&1));
        assert_eq!(dx9["objects/architecture"].get("console-only"), Some(&1));
    }

    /// RX-TOOLS-1 (AUD-BF43's 530 "missing"): the shared bundle's mesh sets (`--meshes-of`) are hash-checked as the
    /// bundle's own: a hash-identical DICE twin is native, a changed one stays own (here: no database, console-only).
    #[test]
    fn shared_mesh_sets_are_hash_checked() {
        let stock = Bundle::new(vec![
            BundleEntry::new("Objects/A/Twin_Mesh.res", "RigidMeshSet", b"dice".to_vec()),
            BundleEntry::new("Objects/A/Changed_Mesh.res", "RigidMeshSet", b"dice".to_vec()),
        ]);
        let stock_hashes: HashMap<String, String> = mesh_hashes(&stock).into_iter().collect();
        let shared = Bundle::new(vec![
            BundleEntry::new("Objects/A/Twin_Mesh.res", "RigidMeshSet", b"dice".to_vec()),
            BundleEntry::new("Objects/A/Changed_Mesh.res", "RigidMeshSet", b"ours".to_vec()),
            BundleEntry::new("Objects/A/New_Mesh.res", "RigidMeshSet", b"new".to_vec()),
        ]);
        let extra = mesh_hashes(&shared);
        let level = Bundle::new(vec![]);
        let (own, twins, tables) = coverage_with_twins(&level, &HashSet::new(), &stock_hashes, &extra).unwrap();
        assert_eq!((own, twins), (2, 1), "Twin is DICE's; Changed and New are own");
        let dx11 = &tables[2].2;
        assert_eq!(dx11["objects/architecture"].get("native"), Some(&1));
        assert_eq!(dx11["objects/architecture"].get("console-only"), Some(&2));
        // names alone (no hash known) are own, as before
        let names: BTreeMap<String, String> = extra.keys().map(|k| (k.clone(), String::new())).collect();
        let (own, twins, _) = coverage_with_twins(&level, &HashSet::new(), &stock_hashes, &names).unwrap();
        assert_eq!((own, twins), (3, 0));
    }

    /// RX-TOOLS-1 (AUD-BC1): a database no `shaders.dbx` routes (the Gunrack's, the 3D minimap's) is inventoried by
    /// its type's renderer, marked unrouted, instead of skipped.
    #[test]
    fn unrouted_scene_databases_are_inventoried() {
        let code = b"DXBC....Microsoft (R) HLSL Shader Compiler 9.27.952.3022 end".to_vec();
        let mut program = vec![0u8; shaderdb::PROGRAM_SIZE];
        program[0x20..0x24].copy_from_slice(&0u32.to_le_bytes());
        let key = vec![0u8; shaderdb::KEY_SIZE];
        let shader = Shader {
            guid: &[3; 16],
            code: &code,
            param: 0,
            binding: 0,
            regs: 0,
            tail: &[],
        };
        let db = ShaderDb {
            version: 120,
            // one empty parameter block, binding table and register table for the shaders to name
            params: vec![&[4, 0, 0, 0]],
            bindings: vec![&[0; 4]],
            regs: vec![&[0; 4]],
            // a Dx10 / 11 vertex input: no signature bytes, no elements, no names
            vs: vec![Shader {
                tail: &[0; 12],
                ..shader.clone()
            }],
            ps: vec![shader],
            programs: vec![&program],
            keys: vec![&key],
            entries: vec![Named {
                name: b"UI/Gunrack/M16_Mesh/Shaders/Metal".as_slice().into(),
                guid: &[5; 16],
            }],
            groups: vec![(&[5; 16], vec![0])],
            ..ShaderDb::default()
        };
        let arc = Bundle::new(vec![BundleEntry::new(
            "UI/Gunrack/Shaders/Dx11_Single.res",
            "Dx11ShaderDatabase",
            shaderdb::write(&db),
        )]);
        assert_eq!(inventoried(&arc), vec![(11, 0, false)]);
        let lines = inventory(&arc).unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with(
                "Dx11\tdonor\tui/gunrack/shaders/dx11_single (unrouted)\tUI/Gunrack/M16_Mesh/Shaders/Metal\t"
            ),
            "{lines:?}"
        );
    }
}
