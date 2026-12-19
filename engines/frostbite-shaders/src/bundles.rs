//! The bundle steps an install runs (`xenolith bfbc1-level-shaders`, `gunrack-shaders`, `bf1943-level-shaders`):
//! read the ported PC bundle and the Xbox 360 original, build the PC databases ([`crate::build`]) and write them
//! back with a `shaders.dbx` that names them as DICE's PC files do (`<Name>/Dx9_Single`, `Dx10_Single`,
//! `Dx11_Single` on render paths `ShaderRenderPath_Dx9/10/11`), every console shader database stripped.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use x360_frostbite::fbrb::{Bundle, BundleEntry};
use x360_frostbite::{dbx, dbxedit};

use crate::build::{self, Donor, Inputs, Summary};
use crate::shaderdb::{self, is_big_endian};
use crate::translate::{TexHeader, Textures};

type Res<T> = Result<T, String>;

/// The stock BFBC2 levels whose databases entries may be merged from, in the deployed builder's order.
pub const DONOR_LEVELS: [&str; 18] = [
    "sp_01", "sp_02", "sp_03", "sp_04", "sp_05", "sp_06", "sp_07", "sp_08", "sp_09", "mp_001", "mp_002", "mp_003",
    "mp_004", "mp_005", "mp_006", "mp_007", "mp_008", "mp_009gr",
];

/// Retired `KEEP_DONOR` list (`SCR6b` / `SCR6c`, shader-100 ruling): BF1943's rotors, propellers,
/// and glass all translate natively across Dx9, Dx10, and Dx11 with zero engine-contract failures,
/// so no materials are forced onto BFBC2 donors.
pub const BF1943_KEEP_DONOR: [&str; 0] = [];

/// Reads a bundle.
///
/// # Errors
/// The file does not read or is not an FBRB.
pub fn read(path: &Path) -> Res<Bundle> {
    let raw = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    Bundle::parse(&raw).map_err(|e| format!("{}: {e}", path.display()))
}

/// Writes a bundle (gzip payload, as the installs write them).
///
/// # Errors
/// The bundle does not encode or the file does not write.
pub fn write(path: &Path, arc: &Bundle) -> Res<()> {
    let bytes = arc.to_bytes_zipped(true).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("fbrb.sc1tmp");
    fs::write(&tmp, &bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("rename {}: {e}", path.display()))
}

fn strip_res(p: &str) -> String {
    let l = p.to_ascii_lowercase().replace('\\', "/");
    l.strip_suffix(".res").map(str::to_owned).unwrap_or(l)
}

/// Texture headers by lower-case name: the PC (`ITexture`) and console (`XenonTexture`) textures of the bundles.
#[derive(Default)]
pub struct TexIndex {
    pc: HashMap<Vec<u8>, TexHeader>,
    console: HashMap<Vec<u8>, TexHeader>,
}

impl TexIndex {
    /// Adds a bundle's textures; a name seen before keeps its first header (the level's own bundles go first).
    pub fn add(&mut self, arc: &Bundle) {
        for e in &arc.entries {
            let _ = self.add_entry(&e.type_name, &e.name, &e.data);
        }
    }

    /// Adds one entry (an `ITexture` or `XenonTexture`; any other type is left out) as [`TexIndex::add`] does;
    /// whether its header is now the one its name finds (a texture's first entry).
    pub fn add_entry(&mut self, type_name: &str, name: &str, data: &[u8]) -> bool {
        let (map, le) = match type_name {
            "ITexture" => (&mut self.pc, true),
            "XenonTexture" => (&mut self.console, false),
            _ => return false,
        };
        let Some(h) = TexHeader::read(data, le) else {
            return false;
        };
        match map.entry(strip_res(name).into_bytes()) {
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(h);
                true
            }
            std::collections::hash_map::Entry::Occupied(_) => false,
        }
    }
}

impl Textures for TexIndex {
    fn pc(&self, name: &[u8]) -> Option<TexHeader> {
        self.pc.get(name).copied()
    }
    fn console(&self, name: &[u8]) -> Option<TexHeader> {
        self.console.get(name).copied()
    }
}

/// One bundle's meshes as [`dice_twins`] compares them: each mesh set and mesh data entry (lower name, no `.res`) by
/// its SHA-1, a mesh set with its LODs' shader sets.
#[derive(Default)]
pub struct MeshIndex {
    sets: HashMap<String, MeshSetHash>,
    data: HashMap<String, [u8; 20]>,
}

/// A mesh set's SHA-1 and its LODs' shader sets `(set name, materials)`.
type MeshSetHash = ([u8; 20], Vec<Vec<(Vec<u8>, Vec<Vec<u8>>)>>);

impl MeshIndex {
    /// The bundle's mesh sets and mesh data (a PC bundle: little-endian).
    #[must_use]
    pub fn of(arc: &Bundle) -> Self {
        let mut ix = Self::default();
        for e in &arc.entries {
            if let Some(k) = x360_frostbite::meshdata::Kind::of(&e.type_name) {
                let lods = x360_frostbite::meshdata::parse_set(&e.data, k, false, None)
                    .map_or_else(|_| Vec::new(), |m| m.lods.into_iter().map(|l| l.sets).collect());
                let sha = sha1_smol::Sha1::from(&e.data).digest().bytes();
                ix.sets.insert(strip_res(&e.name), (sha, lods));
            } else if e.type_name == "MeshData" {
                ix.data
                    .insert(strip_res(&e.name), sha1_smol::Sha1::from(&e.data).digest().bytes());
            }
        }
        ix
    }

    /// Each mesh set's materials (lower), every LOD and set: the entries its draws look up (`<mesh>/<material>`).
    #[must_use]
    pub fn drawn(&self) -> HashMap<String, HashSet<Vec<u8>>> {
        self.sets
            .iter()
            .map(|(m, (_, lods))| {
                let mats = lods
                    .iter()
                    .flatten()
                    .flat_map(|(_, shs)| shs.iter().map(|x| x.to_ascii_lowercase()))
                    .collect();
                (m.clone(), mats)
            })
            .collect()
    }
}

/// Why a mesh a level draws is DICE's own ([`dice_twins`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Twin {
    /// The level's stack resolves it to DICE's copy: no bundle above DICE's holds one.
    DiceOnly,
    /// The copy the stack resolves to is byte-identical to DICE's, its LOD data too.
    Identical,
    /// Its LOD data byte-identical to DICE's and every shader set of DICE's copy in it (field proof: DICE's geometry
    /// and DICE's materials, with sets added beside them).
    Geometry,
}

/// RX-BF43-4: the meshes of DICE's bundles (`dice`, indices into `stack`) that the level's bundle stack (`stack`:
/// the level first, then the shared bundles in the order the game resolves them) draws as DICE's own - by hash
/// ([`Twin::DiceOnly`], [`Twin::Identical`]) or field proof ([`Twin::Geometry`]). DICE's shaders are the ground
/// truth for those: no BF1943 material is put on them (`Inputs::twins`).
#[must_use]
pub fn dice_twins(stack: &[MeshIndex], dice: &[usize]) -> BTreeMap<Vec<u8>, Twin> {
    let mut out = BTreeMap::new();
    for &d in dice {
        let Some(dix) = stack.get(d) else { continue };
        for (m, (dsha, dsets)) in &dix.sets {
            let Some((at, ix)) = stack.iter().enumerate().find(|(_, ix)| ix.sets.contains_key(m)) else {
                continue;
            };
            let twin = if dice.contains(&at) {
                Some(Twin::DiceOnly)
            } else {
                let Some((sha, sets)) = ix.sets.get(m) else { continue };
                let pre = format!("{m}_lod");
                let lods: Vec<(&String, &[u8; 20])> = dix.data.iter().filter(|(n, _)| n.starts_with(&pre)).collect();
                let geometry = !lods.is_empty()
                    && lods
                        .iter()
                        .all(|(n, dh)| stack.iter().find_map(|ix| ix.data.get(*n)).is_some_and(|h| h == *dh));
                if sha == dsha && (geometry || lods.is_empty()) {
                    Some(Twin::Identical)
                } else if geometry
                    && dsets.len() <= sets.len()
                    && dsets.iter().zip(sets).all(|(dl, l)| dl.iter().all(|s| l.contains(s)))
                {
                    Some(Twin::Geometry)
                } else {
                    None
                }
            };
            if let Some(t) = twin {
                out.entry(m.clone().into_bytes()).or_insert(t);
            }
        }
    }
    out
}

fn is_shader_db(e: &BundleEntry) -> bool {
    matches!(
        e.type_name.as_str(),
        "ShaderDatabase" | "Dx9ShaderDatabase" | "Dx10ShaderDatabase" | "Dx11ShaderDatabase"
    )
}

/// A stock BFBC2 level's `level-00.fbrb` under the game folder `bfbc2` (`Dist/win32/levels` or `Package/levels`).
#[must_use]
pub fn stock_level(bfbc2: &Path, lv: &str) -> Option<PathBuf> {
    [
        bfbc2.join("Dist").join("win32").join("levels"),
        bfbc2.join("Package").join("levels"),
    ]
    .into_iter()
    .map(|d| d.join(lv).join("level-00.fbrb"))
    .find(|p| p.is_file())
}

/// Every stock donor's databases, extracted once into `cache` (`<level>_dx<N>.res`): the builder reads one at a
/// time.
///
/// # Errors
/// A stock level that does not read.
pub fn cache_donors(bfbc2: &Path, cache: &Path) -> Res<()> {
    fs::create_dir_all(cache).map_err(|e| e.to_string())?;
    for lv in std::iter::once("mp_012gr").chain(DONOR_LEVELS) {
        if (9..=11).all(|dx| cache.join(format!("{lv}_dx{dx}.res")).is_file()) {
            continue;
        }
        let Some(p) = stock_level(bfbc2, lv) else { continue };
        let arc = read(&p)?;
        for e in arc.entries.iter().filter(|e| is_shader_db(e)) {
            let l = e.name.to_ascii_lowercase();
            for dx in 9..=11 {
                if l.ends_with(&format!("/dx{dx}_single.res")) {
                    fs::write(cache.join(format!("{lv}_dx{dx}.res")), &e.data).map_err(|e| e.to_string())?;
                }
            }
        }
    }
    Ok(())
}

fn cached(cache: &Path, lv: &str, dx: u32) -> PathBuf {
    cache.join(format!("{lv}_dx{dx}.res"))
}

/// A DICE-style `shaders.dbx` for the collection `name` (e.g. `Levels/MP_Beachhead_Day1/Shaders`), keeping the
/// partition and instance GUIDs of the bundle's existing one.
///
/// # Errors
/// The existing file does not read.
pub fn shaders_dbx(existing: &[u8], name: Option<&str>) -> Res<(Vec<u8>, String)> {
    let xml = dbx::to_xml(existing).map_err(|e| format!("shaders.dbx: {e}"))?;
    let grab = |pre: &str| {
        xml.split(pre)
            .nth(1)
            .and_then(|s| s.split('"').next())
            .map(str::to_owned)
    };
    let part = grab("partition guid=\"").ok_or("shaders.dbx: no partition guid")?;
    let prim = grab("primaryInstance=\"").ok_or("shaders.dbx: no primary instance")?;
    let inst = grab("<instance guid=\"").ok_or("shaders.dbx: no instance")?;
    let nm = name.map(str::to_owned).or_else(|| {
        xml.split("<field name=\"Name\">")
            .nth(1)
            .and_then(|s| s.split("</field>").next())
            .map(str::to_owned)
    });
    let nm = nm.ok_or("shaders.dbx: no Name")?;
    let mut x = format!(
        "<?xml version=\"1.0\"?>\n<partition guid=\"{part}\" primaryInstance=\"{prim}\" exportMode=\"All\">\n\t<instance guid=\"{inst}\" type=\"Render.ShaderDatabaseCollection\" id=\"Shaders\">\n\t\t<field name=\"Name\">{nm}</field>\n\t\t<field name=\"MemoryReportGroup\">MemoryReportGroup_default</field>\n\t\t<array name=\"Groups\">\n"
    );
    for dx in [9, 10, 11] {
        x.push_str(&format!(
            "\t\t\t<complex>\n\t\t\t\t<field name=\"Name\">{nm}/Dx{dx}_Single</field>\n\t\t\t\t<field name=\"Path\">ShaderRenderPath_Dx{dx}</field>\n\t\t\t</complex>\n"
        ));
    }
    x.push_str("\t\t</array>\n\t</instance>\n</partition>\n");
    let built = dbxedit::reimport(&x, existing)
        .map_err(|e| format!("shaders.dbx: {e}"))?
        .0;
    Ok((built, nm))
}

/// One renderer's database of a level or scene.
#[allow(clippy::too_many_arguments)]
fn build_one(
    dx: u32,
    base: &[u8],
    donors: &[&str],
    cache: &Path,
    xenon: &[u8],
    tex: &TexIndex,
    scene: Option<BTreeSet<Vec<u8>>>,
    keep_donor: &[&str],
    emitter_vtex_dice: bool,
) -> Res<(Vec<u8>, Summary)> {
    let mut each = |f: &mut dyn FnMut(&Donor)| {
        for lv in donors {
            if let Ok(bytes) = fs::read(cached(cache, lv, dx)) {
                f(&Donor {
                    label: (*lv).to_owned(),
                    bytes,
                });
            }
        }
    };
    let mut inp = Inputs {
        dx,
        base,
        donors: &mut each,
        xenon,
        textures: tex,
        scene,
        keep_donor: keep_donor.iter().map(|s| (*s).to_owned()).collect(),
        soldier: false,
        weapons: false,
        emitter_vtex_dice,
        twins: HashSet::new(),
        single_bone: HashSet::new(),
    };
    build::build(&mut inp)
}

/// A line of what a database build did.
#[must_use]
pub fn describe(dx: u32, s: &Summary) -> String {
    format!(
        "Dx{dx}: {} entries, {} programs | objects {}/{} | strips {}/{} | patches {}/{} | systems {}/{} | matched {}/{} | weapons {}/{} | cloned {} | system clones {} | parts {} | layouts made {} | donor sampler states {}",
        s.entries,
        s.programs,
        s.objects.translated,
        s.objects.planned,
        s.strips.translated,
        s.strips.planned,
        s.patches.translated,
        s.patches.planned,
        s.systems.translated,
        s.systems.planned,
        s.matched.translated,
        s.matched.planned,
        s.weapons.translated,
        s.weapons.planned,
        s.cloned,
        s.system_clones.len(),
        s.parts,
        s.layouts_made,
        s.objects.donor_samplers + s.strips.donor_samplers + s.patches.donor_samplers + s.systems.donor_samplers,
    )
}

/// A failure reason on one line (`SCR1`): preserves every compiler error line in full (warnings such as
/// `X4008` are dropped when an actual `error` line follows so the root cause is never truncated or hidden).
#[must_use]
pub fn one_line(why: &str) -> String {
    let lines: Vec<&str> = why.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let errors: Vec<&str> = lines.iter().copied().filter(|l| l.contains("error")).collect();
    if errors.is_empty() || lines.first().is_some_and(|l| l.contains("error")) {
        return lines.join(" | ");
    }
    // the first line's head ("CompileError: ps_3_0 main") before the errors it was followed by
    let head: Vec<&str> = lines.first().map_or("", |l| *l).splitn(3, ": ").take(2).collect();
    format!("{}: {}", head.join(": "), errors.join(" | "))
}

/// Extract the first HLSL/FXC error code (e.g. `X4505`, `X4509`) from a compiler message (`SCR1`).
///
/// Prefers `error XNNNN` over earlier `warning X4008` lines so classifiers bucket on the actual
/// failing error rather than a leading warning.
#[must_use]
pub fn first_error_code(msg: &str) -> Option<String> {
    let find_code = |s: &str| -> Option<String> {
        let bytes = s.as_bytes();
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'X'
                && let Some(digits) = bytes.get(i + 1..i + 5)
                && digits.iter().all(u8::is_ascii_digit)
            {
                return Some(String::from_utf8_lossy(&bytes[i..i + 5]).into_owned());
            }
        }
        None
    };
    for line in msg.lines() {
        if let Some(pos) = line.find("error ")
            && let Some(code) = find_code(&line[pos..])
        {
            return Some(code);
        }
    }
    find_code(msg)
}

/// The failures of a build, one per line.
#[must_use]
pub fn failures(s: &Summary) -> Vec<String> {
    let mut v = Vec::new();
    for (what, r) in [
        ("object", &s.objects),
        ("strip", &s.strips),
        ("patch", &s.patches),
        ("matched", &s.matched),
        ("weapon", &s.weapons),
        ("system", &s.systems),
    ] {
        for (e, why) in &r.failed {
            v.push(format!("{what} kept on donor: {e}: {}", one_line(why)));
        }
    }
    for (e, t) in &s.system_clones {
        v.push(format!("system cloned from {t}: {e}"));
    }
    for e in &s.system_unmatched {
        v.push(format!("system missing (no DICE entry drawn the same way): {e}"));
    }
    v
}

/// `bfbc1-level-shaders`: a ported BFBC1 level's PC databases rebuilt from its Xbox one (see [`crate::build`]);
/// the bundle written to `out` with them as `<Name>/Dx{9,10,11}_Single.res` and the rewritten `shaders.dbx`.
///
/// # Errors
/// A bundle that does not read, a missing Xbox database, a build failing.
pub fn bfbc1_level(
    xbox: &Path,
    pc: &Path,
    bfbc2: &Path,
    cache: &Path,
    out: &Path,
    emitter_vtex_dice: bool,
    log: &mut dyn FnMut(&str),
) -> Res<()> {
    cache_donors(bfbc2, cache)?;
    let win32 = bfbc2.join("Dist").join("win32");
    let xa = read(xbox)?;
    // the level's database (`levels/<lv>/shaders/single.res`) and its scenes' (the minimap's
    // `levels/<lv>/ui/minimap/minimap_final/shaders/single.res`): (collection prefix lower, bytes)
    let mut dbs: Vec<(String, Vec<u8>)> = xa
        .entries
        .iter()
        .filter(|e| is_shader_db(e) && is_big_endian(&e.data))
        .filter_map(|e| {
            e.name
                .to_ascii_lowercase()
                .strip_suffix("/shaders/single.res")
                .map(|p| (p.to_owned(), e.data.clone()))
        })
        .collect();
    dbs.sort_by_key(|(p, _)| p.matches('/').count());
    let Some((level_prefix, _)) = dbs
        .first()
        .filter(|(p, _)| p.starts_with("levels/") && p.matches('/').count() == 1)
        .cloned()
    else {
        return Err("no Xbox levels/<lv>/shaders/single.res in the Xbox level".into());
    };
    let mut pa = read(pc)?;
    let mut tex = TexIndex::default();
    tex.add(&pa);
    for rel in [
        "levels/sp_common/level-00.fbrb",
        "levels/mp_common/level-00.fbrb",
        "async/startup-00.fbrb",
        "overlay-00.fbrb",
    ] {
        if let Ok(a) = read(&win32.join(rel)) {
            tex.add(&a);
        }
    }
    tex.add(&xa);
    drop(xa);
    let mut new: Vec<BundleEntry> = Vec::new();
    let mut dbx_new: Vec<(usize, Vec<u8>)> = Vec::new();
    for (prefix, xenon) in &dbs {
        let key = pa
            .entries
            .iter()
            .position(|e| e.name.eq_ignore_ascii_case(&format!("{prefix}/shaders.dbx")))
            .ok_or_else(|| format!("no {prefix}/shaders.dbx in the PC level"))?;
        let (dbx_bytes, name) = shaders_dbx(&pa.entries[key].data, None)?;
        let scene: Option<BTreeSet<Vec<u8>>> = (prefix != &level_prefix).then(|| {
            shaderdb::parse(xenon, 9, true).map_or_default(|w| w.entries.iter().map(|e| e.name.to_vec()).collect())
        });
        for dx in [9u32, 10, 11] {
            let base = fs::read(cached(cache, "mp_012gr", dx)).map_err(|e| format!("mp_012gr Dx{dx}: {e}"))?;
            let (b, s) = build_one(
                dx,
                &base,
                &DONOR_LEVELS,
                cache,
                xenon,
                &tex,
                scene.clone(),
                &[],
                emitter_vtex_dice,
            )?;
            log(&format!("{prefix} {}", describe(dx, &s)));
            for f in failures(&s) {
                log(&format!("  {f}"));
            }
            new.push(
                BundleEntry::new(format!("{name}/Dx{dx}_Single.res"), format!("Dx{dx}ShaderDatabase"), b)
                    .with_flags(pa.entries[key].flags),
            );
        }
        dbx_new.push((key, dbx_bytes));
    }
    for (k, v) in dbx_new {
        pa.entries[k].data = v;
    }
    pa.entries
        .retain(|e| !is_shader_db(e) && !matches!(e.type_name.as_str(), "XenonVertexShader" | "XenonPixelShader"));
    pa.entries.extend(new);
    write(out, &pa)
}

/// `gunrack-shaders`: every Gunrack scene of BFBC1's main menu gets its own PC databases, built for exactly its
/// meshes from its own Xbox database (replacing the one whole-level donor copy), and its `shaders.dbx` naming them.
///
/// # Errors
/// As [`bfbc1_level`].
pub fn gunrack(xbox: &Path, pc: &Path, bfbc2: &Path, cache: &Path, out: &Path, log: &mut dyn FnMut(&str)) -> Res<()> {
    cache_donors(bfbc2, cache)?;
    let win32 = bfbc2.join("Dist").join("win32");
    let xa = read(xbox)?;
    let mut pa = read(pc)?;
    let mut tex = TexIndex::default();
    tex.add(&pa);
    for rel in [
        "levels/mp_common/level-00.fbrb",
        "async/startup-00.fbrb",
        "overlay-00.fbrb",
    ] {
        if let Ok(a) = read(&win32.join(rel)) {
            tex.add(&a);
        }
    }
    tex.add(&xa);
    let scenes: Vec<(String, Vec<u8>)> = xa
        .entries
        .iter()
        .filter(|e| is_shader_db(e) && is_big_endian(&e.data))
        .filter_map(|e| {
            let l = e.name.to_ascii_lowercase();
            let stem = l
                .strip_prefix("scenes/ui/gunrack/")?
                .strip_suffix("/shaders/single.res")?;
            Some((stem.to_owned(), e.data.clone()))
        })
        .collect();
    drop(xa);
    log(&format!("{} Gunrack scenes", scenes.len()));
    let mut new = Vec::new();
    let mut dbx_new: HashMap<usize, Vec<u8>> = HashMap::new();
    for dx in [9u32, 10, 11] {
        let base = fs::read(cached(cache, "mp_012gr", dx)).map_err(|e| format!("mp_012gr Dx{dx}: {e}"))?;
        for (stem, xenon) in &scenes {
            let w = shaderdb::parse(xenon, 9, true).map_err(|e| format!("{stem}: {e}"))?;
            let names: BTreeSet<Vec<u8>> = w.entries.iter().map(|e| e.name.to_vec()).collect();
            let (b, s) = build_one(dx, &base, &DONOR_LEVELS, cache, xenon, &tex, Some(names), &[], false)?;
            log(&format!("{stem} {}", describe(dx, &s)));
            for f in failures(&s) {
                log(&format!("  {f}"));
            }
            let key = pa
                .entries
                .iter()
                .position(|e| {
                    e.name
                        .eq_ignore_ascii_case(&format!("scenes/ui/gunrack/{stem}/shaders.dbx"))
                })
                .ok_or_else(|| format!("{stem}: no shaders.dbx in the PC bundle"))?;
            let (db_bytes, name) = shaders_dbx(&pa.entries[key].data, None)?;
            dbx_new.insert(key, db_bytes);
            new.push(BundleEntry::new(
                format!("{name}/Dx{dx}_Single.res"),
                format!("Dx{dx}ShaderDatabase"),
                b,
            ));
        }
    }
    for (k, v) in dbx_new {
        pa.entries[k].data = v;
    }
    pa.entries.retain(|e| !is_shader_db(e));
    pa.entries.extend(new);
    write(out, &pa)
}

/// `bf1943-level-shaders`: a BF1943 level's installed PC databases (OPFOR's WW2 pipeline: parts, layouts and
/// entries in place) with every entry BF1943's database has translated on Dx9, Dx10 and Dx11 (objects with their
/// hand-held weapons, characters, level parts, terrain strips and patches), the `KEEP_DONOR` materials kept.
///
/// # Errors
/// As [`bfbc1_level`].
#[expect(
    clippy::too_many_arguments,
    reason = "the level, its stack, DICE's bundles and the switches"
)]
pub fn bf1943_level(
    xbox: &Path,
    pc: &Path,
    shared: &[PathBuf],
    dice: &[PathBuf],
    textures_from: &[PathBuf],
    out: &Path,
    weapons: bool,
    twins: &HashSet<Vec<u8>>,
    log: &mut dyn FnMut(&str),
) -> Res<()> {
    bf1943_level_with(
        xbox,
        pc,
        shared,
        dice,
        textures_from,
        out,
        weapons,
        twins,
        &mut |_| Ok(Vec::new()),
        log,
    )
}

/// An edit of a level's PC bundle made before it is written (the BF1943 port's data fixes, e.g. BF43-FIX-09's
/// firing inputs): the lines it reports.
pub type LevelEdit<'a> = dyn FnMut(&mut Bundle) -> Res<Vec<String>> + 'a;

/// [`bf1943_level`] with `edit` run on the level's bundle just before it is written (its lines logged).
///
/// # Errors
/// As [`bf1943_level`], and `edit`'s.
#[expect(
    clippy::too_many_arguments,
    reason = "the level, its stack, DICE's bundles, the switches and the edit"
)]
pub fn bf1943_level_with(
    xbox: &Path,
    pc: &Path,
    shared: &[PathBuf],
    dice: &[PathBuf],
    textures_from: &[PathBuf],
    out: &Path,
    weapons: bool,
    twins: &HashSet<Vec<u8>>,
    edit: &mut LevelEdit<'_>,
    log: &mut dyn FnMut(&str),
) -> Res<()> {
    let xa = read(xbox)?;
    let xenon = xa
        .entries
        .iter()
        .find(|e| {
            is_shader_db(e) && e.name.to_ascii_lowercase().ends_with("/shaders/single.res") && is_big_endian(&e.data)
        })
        .map(|e| e.data.clone())
        .ok_or("no Xbox shaders/single.res in the BF1943 level")?;
    let mut pa = read(pc)?;
    let mut tex = TexIndex::default();
    tex.add(&pa);
    // the level's mesh stack (the level, then the shared bundles as the game resolves them; DICE's bundles marked)
    let mut stack = vec![MeshIndex::of(&pa)];
    let mut dice_at: Vec<usize> = Vec::new();
    let mut dice_tex = TexIndex::default();
    for p in shared.iter().chain(dice.iter().filter(|d| !shared.contains(d))) {
        if let Ok(a) = read(p) {
            tex.add(&a);
            if dice.contains(p) {
                dice_at.push(stack.len());
                dice_tex.add(&a);
            }
            stack.push(MeshIndex::of(&a));
        }
    }
    // the textures the level's stack holds; then the converted bundles of the user's own copy (`textures_from`),
    // read after the stack, so their headers stand for the textures copied from them below
    let held: HashSet<Vec<u8>> = tex.pc.keys().cloned().collect();
    let mut extra_tex: Vec<Bundle> = Vec::new();
    for p in textures_from {
        if let Ok(a) = read(p) {
            tex.add(&a);
            extra_tex.push(a);
        }
    }
    tex.add(&xa);
    let found = dice_twins(&stack, &dice_at);
    drop(stack);
    if !dice.is_empty() {
        let n = |t: Twin| found.values().filter(|x| **x == t).count();
        log(&format!(
            "DICE twins: {} (resolved to DICE's copy {}, byte-identical {}, DICE's geometry and sets {})",
            found.len(),
            n(Twin::DiceOnly),
            n(Twin::Identical),
            n(Twin::Geometry)
        ));
    }
    let mut twins = twins.clone();
    twins.extend(found.into_keys());
    drop(xa);
    // BF43-FIX-12: BF1943's own textures that a same-named DICE texture of the stack shadowed are BF1943's again
    // (the translation reads their headers, the level gets their converted copies below)
    let shadowed = shadowed_textures(&xenon, &twins, &tex, &dice_tex, &extra_tex);
    if !shadowed.is_empty() {
        log(&format!(
            "textures: {} of BF1943's own shadowed by a different same-named texture of the stack, BF1943's taken: {}",
            shadowed.len(),
            shadowed
                .keys()
                .map(|k| String::from_utf8_lossy(k).into_owned())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for (name, h) in &shadowed {
        tex.pc.insert(name.clone(), *h);
    }
    // the soldier entries OPFOR's pipeline translated on Dx10 (all ours there): its skinning-kind offers are proven
    let mut single_bone: HashSet<Vec<u8>> = HashSet::new();
    if let Some(e) = pa
        .entries
        .iter()
        .find(|e| e.type_name == "Dx10ShaderDatabase" && !is_big_endian(&e.data))
        && let Ok(d10) = shaderdb::parse(&e.data, 10, false)
    {
        let dice = build::dice_entries(&d10);
        single_bone.extend(
            d10.entries
                .iter()
                .filter(|n| n.name.to_ascii_lowercase().starts_with(b"characters/") && !dice.contains(&*n.name))
                .map(|n| n.name.to_ascii_lowercase()),
        );
    }
    for dx in [9u32, 10, 11] {
        let Some(i) = pa
            .entries
            .iter()
            .position(|e| e.type_name == format!("Dx{dx}ShaderDatabase") && !is_big_endian(&e.data))
        else {
            return Err(format!("no Dx{dx} database in {}", pc.display()));
        };
        let base = pa.entries[i].data.clone();
        let mut none = |_: &mut dyn FnMut(&Donor)| {};
        let mut inp = Inputs {
            dx,
            base: &base,
            donors: &mut none,
            xenon: &xenon,
            textures: &tex,
            scene: None,
            keep_donor: BF1943_KEEP_DONOR.iter().map(|s| (*s).to_owned()).collect(),
            soldier: true,
            weapons,
            emitter_vtex_dice: false,
            twins: twins.clone(),
            single_bone: single_bone.clone(),
        };
        let (b, s) = build::build_onto(&mut inp)?;
        log(&describe(dx, &s));
        for f in failures(&s) {
            log(&format!("  {f}"));
        }
        pa.entries[i].data = b;
    }
    if !textures_from.is_empty() {
        let replace: HashSet<Vec<u8>> = shadowed.into_keys().collect();
        let (added, unresolved) = close_textures(&mut pa, &held, &extra_tex, &replace);
        log(&format!(
            "textures: {added} copied into the level from the converted bundles, {} still unresolved{}",
            unresolved.len(),
            if unresolved.is_empty() {
                String::new()
            } else {
                format!(": {}", unresolved.join(", "))
            }
        ));
    }
    for line in edit(&mut pa)? {
        log(&line);
    }
    write(out, &pa)
}

/// BF43-FIX-12: the textures BF1943's own materials bind (the entries of its Xbox database `xenon`, DICE twins'
/// meshes left out) under a name whose copy in the level's stack is DICE's (`dice`: the same header as DICE's bundles'
/// copy) but other art than BF1943's: the converted copy in `from` (port-fbrb's conversion of BF1943's data) is larger
/// in a dimension or of another aspect. BF1943's Xbox textures are DICE's PC art at half size or less where the two
/// games share art (those keep DICE's PC copy); a larger or reshaped one is BF1943's own. The Corsair's propeller
/// binds `Textures/Vehicles/AH60/Ah60Blackhawk_TailRotor`, which BF1943 holds as a 256x256 DXT5 three-blade disc with
/// its alpha and DICE's `mp_common` as a 128x128 DXT1 four-blade blur with none, so the translated (alpha-blended) disc
/// drew DICE's opaque texture: a black square with yellow blades. A name a twin's material binds too keeps DICE's copy
/// (twins keep DICE's textures, RX-BF43-4 / -7). Returns lower name (no `.res`) -> the converted copy's header.
#[must_use]
pub fn shadowed_textures(
    xenon: &[u8],
    twins: &HashSet<Vec<u8>>,
    stack: &TexIndex,
    dice: &TexIndex,
    from: &[Bundle],
) -> BTreeMap<Vec<u8>, TexHeader> {
    let mut out = BTreeMap::new();
    let Ok(db) = shaderdb::parse(xenon, 9, true) else {
        return out;
    };
    let groups: HashMap<&[u8], &[u16]> = db.groups.iter().map(|(g, v)| (*g, v.as_slice())).collect();
    let (mut own, mut twin) = (BTreeSet::new(), BTreeSet::new());
    for e in &db.entries {
        let is_twin = twins.contains(&crate::plan::mesh_of(&e.name));
        for &i in groups.get(e.guid).copied().unwrap_or_default() {
            let Some(refs) = db
                .programs
                .get(usize::from(i))
                .and_then(|p| shaderdb::query::program_refs(p, true))
            else {
                continue;
            };
            for b in [refs[2], refs[3]] {
                let Some(blk) = db.params.get(b as usize) else { continue };
                for t in shaderdb::query::block_textures(blk, true) {
                    let low = t.name.to_ascii_lowercase();
                    if low.contains(&b'/') {
                        if is_twin { &mut twin } else { &mut own }.insert(low);
                    }
                }
            }
        }
    }
    for low in own.difference(&twin) {
        let Some(have) = stack.pc.get(low) else { continue };
        if dice.pc.get(low) != Some(have) {
            continue;
        }
        let theirs = from.iter().find_map(|b| {
            b.entries
                .iter()
                .find(|e| e.type_name == "ITexture" && strip_res(&e.name).as_bytes() == low.as_slice())
                .and_then(|e| TexHeader::read(&e.data, true))
        });
        if let Some(h) = theirs
            && (h.width > have.width
                || h.height > have.height
                || u64::from(h.width) * u64::from(have.height) != u64::from(h.height) * u64::from(have.width))
        {
            out.insert(low.clone(), h);
        }
    }
    out
}

/// RX-BF43-7: the textures a level's PC databases bind (`Textures/...`, every renderer) that no bundle of its stack
/// holds (`held`, lower, no `.res`) copied into the level from `from` (port-fbrb's conversion of the user's own
/// console data: BF1943's `levels-common-00` and the level's `reduced-level-00`), the first copy found; returns how
/// many were copied and the names still unresolved. A name in `replace` ([`shadowed_textures`]) is copied even though
/// the stack holds it, replacing the level's own entry of that name.
pub fn close_textures(
    level: &mut Bundle,
    held: &HashSet<Vec<u8>>,
    from: &[Bundle],
    replace: &HashSet<Vec<u8>>,
) -> (usize, Vec<String>) {
    let mut bound: BTreeMap<Vec<u8>, String> = BTreeMap::new();
    for e in level
        .entries
        .iter()
        .filter(|e| is_shader_db(e) && !is_big_endian(&e.data))
    {
        let kind = if e.type_name == "Dx9ShaderDatabase" { 9 } else { 10 };
        let Ok(db) = shaderdb::parse(&e.data, kind, false) else {
            continue;
        };
        for blk in &db.params {
            for t in shaderdb::query::block_textures(blk, false) {
                let name = String::from_utf8_lossy(t.name).into_owned();
                if name.contains('/') {
                    bound.entry(name.to_ascii_lowercase().into_bytes()).or_insert(name);
                }
            }
        }
    }
    let mut have: HashSet<Vec<u8>> = level
        .entries
        .iter()
        .filter(|e| e.type_name == "ITexture")
        .map(|e| strip_res(&e.name).into_bytes())
        .collect();
    have.extend(held.iter().cloned());
    for r in replace {
        have.remove(r);
    }
    let mut added = 0usize;
    let mut unresolved = Vec::new();
    for (low, name) in bound {
        if have.contains(&low) {
            continue;
        }
        let copy = from.iter().find_map(|b| {
            b.entries
                .iter()
                .find(|e| e.type_name == "ITexture" && strip_res(&e.name).as_bytes() == low.as_slice())
        });
        match copy {
            Some(e) => {
                // a shadowed name: the level's own copy (DICE's, carried in by the WW2 pipeline) gives way
                level
                    .entries
                    .retain(|x| !(x.type_name == "ITexture" && strip_res(&x.name).as_bytes() == low.as_slice()));
                level.entries.push(e.clone());
                have.insert(low);
                added += 1;
            }
            None => unresolved.push(name),
        }
    }
    (added, unresolved)
}

/// Reads every lowercase shader database entry name from a stock PC level bundle so
/// [`onslaught_level`] can skip native stock PC entries and translate only the console additions.
///
/// # Errors
/// Bundle read or shader database parse error.
pub fn stock_entry_names(stock_fbrb: &Path) -> Res<HashSet<Vec<u8>>> {
    let arc = read(stock_fbrb)?;
    let mut names = HashSet::new();
    for dx in [9u32, 10, 11] {
        for e in arc
            .entries
            .iter()
            .filter(|e| e.type_name == format!("Dx{dx}ShaderDatabase") && !is_big_endian(&e.data))
        {
            let db = shaderdb::parse(&e.data, dx, false)
                .map_err(|err| format!("stock {} dx{dx}: {err}", stock_fbrb.display()))?;
            for entry in &db.entries {
                names.insert(entry.name.to_ascii_lowercase());
            }
        }
    }
    Ok(names)
}

/// Translates Xbox 360 Onslaught / Mark V (`SCR10` / `SC1b-3` / `ONS-SH1`) shader programs onto a PC
/// Onslaught `level-00.fbrb` bundle across Dx9, Dx10, and Dx11.
///
/// When `filters` is non-empty (e.g. `["Objects/Vehicles/Sea/MarkV/"]` for `SCR10`), only entries whose
/// lowercase name starts with one of the filter prefixes are translated; stock PC BFBC2 entries remain
/// untouched. When `filters` is empty, all non-stock entries matching the Xbox database are translated.
///
/// # Errors
/// Missing Xbox or PC shader database, or bundle read/write error.
pub fn onslaught_level(
    xbox: &Path,
    pc: &Path,
    shared: &[PathBuf],
    out: &Path,
    filters: &[String],
    twins: &HashSet<Vec<u8>>,
    log: &mut dyn FnMut(&str),
) -> Res<()> {
    let xa = read(xbox)?;
    let xenon = xa
        .entries
        .iter()
        .find(|e| {
            is_shader_db(e) && e.name.to_ascii_lowercase().ends_with("/shaders/single.res") && is_big_endian(&e.data)
        })
        .map(|e| e.data.clone())
        .ok_or("no Xbox shaders/single.res in the Onslaught level")?;
    let mut pa = read(pc)?;
    let mut tex = TexIndex::default();
    tex.add(&pa);
    for p in shared {
        if let Ok(a) = read(p) {
            tex.add(&a);
        }
    }
    tex.add(&xa);
    drop(xa);

    let w = shaderdb::parse(&xenon, 0, true).map_err(|e| format!("xbox shaderdb: {e}"))?;

    for dx in [9u32, 10, 11] {
        let indices: Vec<usize> = pa
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.type_name == format!("Dx{dx}ShaderDatabase") && !is_big_endian(&e.data))
            .map(|(i, _)| i)
            .collect();
        if indices.is_empty() {
            return Err(format!("no Dx{dx} database in {}", pc.display()));
        }
        for i in indices {
            let db_name = pa.entries[i].name.clone();
            if let Some((data, line, fails)) = onslaught_db(&w, &pa.entries[i].data, dx, filters, twins, &tex)? {
                log(&format!("{db_name} {line}"));
                for f in fails {
                    log(&format!("  {f}"));
                }
                pa.entries[i].data = data;
            }
        }
    }
    write(out, &pa)
}

/// One PC database of an Onslaught level translated as [`onslaught_level`] does (round ONS-PORT-01d: the recipe's
/// `shdb` op runs it on its own): the console entries (the `filters`' prefixes, default `objects/`, `characters/`,
/// `terrains/`; no stock `twins` entry or mesh name) of `base`, a Dx`dx` database, translated from the Xbox 360
/// database `w`. `None` when the database has no such entry (left as it is); else the database, its coverage line and
/// the coverage failures.
///
/// # Errors
/// A database that does not parse, a translation that fails.
pub fn onslaught_db(
    w: &shaderdb::ShaderDb<'_>,
    base: &[u8],
    dx: u32,
    filters: &[String],
    twins: &HashSet<Vec<u8>>,
    tex: &dyn Textures,
) -> Res<Option<(Vec<u8>, String, Vec<String>)>> {
    let job_filters: Vec<String> = if filters.is_empty() {
        vec!["objects/".into(), "characters/".into(), "terrains/".into()]
    } else {
        filters.iter().map(|f| f.to_ascii_lowercase()).collect()
    };
    let store = shaderdb::merge::ArenaStore::new();
    let st: &dyn shaderdb::merge::Store<'_> = &&store;
    let mut db = shaderdb::parse(st.keep(base), dx, false).map_err(|e| format!("pc dx{dx}: {e}"))?;
    let only: HashSet<Vec<u8>> = db
        .entries
        .iter()
        .filter(|e| {
            let low = e.name.to_ascii_lowercase();
            let matches_filter = job_filters.iter().any(|f| low.starts_with(f.as_bytes()));
            if !matches_filter {
                return false;
            }
            if !twins.is_empty() {
                if twins.contains(&low) {
                    return false;
                }
                let mesh = crate::plan::mesh_of(&e.name).to_ascii_lowercase();
                if twins.contains(&mesh) {
                    return false;
                }
            }
            true
        })
        .map(|e| e.name.to_vec())
        .collect();
    if only.is_empty() {
        return Ok(None);
    }
    let job = crate::translate::Job {
        dx,
        filters: job_filters,
        only: Some(only),
        keep_donor: Vec::new(),
        ..crate::translate::Job::default()
    };
    let rep = crate::translate::translate_db(w, &mut db, st, &job, tex)?;
    let sum = Summary {
        entries: db.entries.len(),
        programs: db.programs.len(),
        objects: rep,
        ..Summary::default()
    };
    Ok(Some((shaderdb::write(&db), describe(dx, &sum), failures(&sum))))
}

/// A database's coverage line for the proof: entries, programs, shaders by compiler, the checks.
///
/// # Errors
/// A database that does not read.
pub fn stats(data: &[u8], dx: u32) -> Res<String> {
    let db = shaderdb::parse(data, if dx == 9 { 9 } else { 10 }, is_big_endian(data)).map_err(|e| e.to_string())?;
    let mut by: BTreeMap<String, usize> = BTreeMap::new();
    for s in db.vs.iter().chain(&db.ps) {
        *by.entry(crate::compiler_of(s.code).unwrap_or_else(|| "?".into()))
            .or_default() += 1;
    }
    let problems = crate::check(&db);
    Ok(format!(
        "entries {} programs {} vs {} ps {} layouts {} parts {} compilers {by:?} check {}",
        db.entries.len(),
        db.programs.len(),
        db.vs.len(),
        db.ps.len(),
        db.layouts.len(),
        db.parts.len(),
        if problems.is_empty() {
            "ok".to_owned()
        } else {
            problems.join("; ")
        }
    ))
}

/// `shaderdb-entry`: each program of the entries whose name contains `sub` (any case): its key (fragment by name,
/// layout GUID and elements, permutation), the vertex shader's input elements and both shaders' constants and
/// textures - an Xbox 360 database read through its Xenos constant tables, a PC one through its CTAB / RDEF.
///
/// # Errors
/// A database that does not parse.
pub fn entry_report(data: &[u8], dx: u32, sub: &str) -> Res<Vec<String>> {
    let be = is_big_endian(data);
    let db = shaderdb::parse(data, if dx == 9 { 9 } else { 10 }, be).map_err(|e| e.to_string())?;
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let frag: HashMap<&[u8], String> = db
        .fragments
        .iter()
        .map(|f| (f.guid, String::from_utf8_lossy(&f.name).into_owned()))
        .collect();
    let lays: HashMap<&[u8], &[u8]> = db
        .layouts
        .iter()
        .map(|r| (&r[..16.min(r.len())], &r[16.min(r.len())..]))
        .collect();
    let groups: HashMap<&[u8], &[u16]> = db.groups.iter().map(|(g, v)| (*g, v.as_slice())).collect();
    let want = sub.to_ascii_lowercase();
    let mut out = Vec::new();
    for e in &db.entries {
        // an empty part names every entry (RX-TOOLS-1: `windows(0)` panicked on it)
        if !want.is_empty()
            && !e
                .name
                .to_ascii_lowercase()
                .windows(want.len())
                .any(|x| x == want.as_bytes())
        {
            continue;
        }
        out.push(format!("== {}", String::from_utf8_lossy(&e.name)));
        for &i in groups.get(e.guid).copied().unwrap_or_default() {
            let i = usize::from(i);
            let (Some(k), Some(p)) = (db.keys.get(i), db.programs.get(i)) else {
                continue;
            };
            let Some([v, f, b1, b2]) = shaderdb::query::program_refs(p, be) else {
                continue;
            };
            let lg = k.get(0x20..0x30).unwrap_or_default();
            out.push(format!(
                "  prog {i} frag {} layout {} perm {} elements {}",
                frag.get(k.get(0x10..0x20).unwrap_or_default())
                    .cloned()
                    .unwrap_or_else(|| "0".into()),
                hex(lg),
                hex(k.get(0x30..k.len().min(0x38)).unwrap_or_default()),
                lays.get(lg).map_or_else(String::new, |r| hex(&r[..r.len().min(48)]))
            ));
            let (vs, ps) = (db.vs.get(v as usize), db.ps.get(f as usize));
            for (what, s, px) in [("VS", vs, false), ("PS", ps, true)] {
                let Some(s) = s else { continue };
                let names: Vec<String> = if be {
                    match x360_xenos_shader::xenos::parse(s.code, Some(px)) {
                        Ok(t) => t
                            .constants()
                            .iter()
                            .map(|c| {
                                format!(
                                    "{}@{}{}x{}",
                                    c.name,
                                    if c.regset.is("sampler") { "s" } else { "c" },
                                    c.reg,
                                    c.count
                                )
                            })
                            .collect(),
                        Err(x) => vec![format!("xenos error {x}")],
                    }
                } else if dx == 9 {
                    // a Dx9 database's shader code leads with its flag byte
                    crate::pcbuild::ctab9(s.code.get(1..).unwrap_or_default())
                        .into_iter()
                        .map(|(n, rs, r, c)| format!("{n}@{rs:?}{r}x{c}"))
                        .collect()
                } else {
                    let (cb, res) = crate::pcbuild::rdef(s.code);
                    cb.into_iter()
                        .map(|(n, o, sz, used)| format!("{n}@{o}+{sz}{}", if used { "" } else { "(unused)" }))
                        .chain(res.into_iter().map(|(n, t, b, c)| format!("res {n} t{t} @{b}x{c}")))
                        .collect()
                };
                out.push(format!("    {what} {}", names.join(" ")));
                if !px && be {
                    out.push(format!("    VS tail {}", hex(&s.tail[..s.tail.len().min(160)])));
                } else if !px && dx != 9 {
                    match crate::plan::input_elements(s.tail) {
                        Ok(m) => out.push(format!(
                            "    VS inputs (semantic, DXGI, stream, offset, per-instance) {m:?}"
                        )),
                        Err(_) => out.push("    VS inputs unreadable".into()),
                    }
                }
            }
            let own = [vs.map(|s| s.param), ps.map(|s| s.param)];
            for (what, b) in [("b1", Some(b1)), ("b2", Some(b2)), ("vs", own[0]), ("ps", own[1])] {
                let Some(b) = b else { continue };
                if let Some(blk) = db.params.get(b as usize) {
                    let t: Vec<String> = shaderdb::query::block_textures(blk, be)
                        .iter()
                        .map(|t| String::from_utf8_lossy(t.name).into_owned())
                        .collect();
                    if !t.is_empty() {
                        out.push(format!("    block {what} {b} textures {}", t.join(" ")));
                    }
                    let c: Vec<String> = shaderdb::query::block_constants(blk, be)
                        .iter()
                        .map(|c| {
                            format!(
                                "{}@c{}x{}={:?}",
                                String::from_utf8_lossy(c.name),
                                c.register,
                                c.components,
                                c.values
                            )
                        })
                        .collect();
                    if !c.is_empty() {
                        out.push(format!("    block {what} {b} constants {}", c.join(" ")));
                    }
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "the tests' own fixtures")]
mod tests {
    use super::{MeshIndex, Twin, dice_twins, entry_report, first_error_code, one_line};
    use crate::shaderdb::{self, Named, ShaderDb};

    /// RX-TOOLS-1 (AUD-BF43's `shaderdb-entry` panic): an empty entry part names every entry instead of panicking
    /// in `windows(0)`; a part still filters.
    #[test]
    fn an_empty_entry_part_lists_every_entry() {
        let mut db = ShaderDb {
            version: 120,
            ..ShaderDb::default()
        };
        for (name, g) in [
            (b"Meshes/A/Shaders/A".as_slice(), &[1u8; 16]),
            (b"Meshes/B/Shaders/B", &[2u8; 16]),
        ] {
            db.entries.push(Named {
                name: name.into(),
                guid: g,
            });
            db.groups.push((g, vec![]));
        }
        let bytes = shaderdb::write(&db);
        let all = entry_report(&bytes, 11, "").expect("reads");
        assert_eq!(all.iter().filter(|l| l.starts_with("== ")).count(), 2, "{all:?}");
        let one = entry_report(&bytes, 11, "meshes/b").expect("reads");
        assert_eq!(one, vec!["== Meshes/B/Shaders/B".to_owned()]);
    }

    #[test]
    fn dice_twins_by_the_stack_by_hash_and_by_field_proof() {
        let set = |sha: u8, mats: &[&str]| {
            (
                [sha; 20],
                vec![vec![(
                    b"s".to_vec(),
                    mats.iter().map(|m| m.as_bytes().to_vec()).collect(),
                )]],
            )
        };
        let mut dice = MeshIndex::default();
        for m in ["a_mesh", "b_mesh", "c_mesh", "d_mesh", "e_mesh"] {
            dice.sets.insert(m.into(), set(1, &["dice/m"]));
            dice.data.insert(format!("{m}_lod0_data"), [7; 20]);
        }
        let mut level = MeshIndex::default();
        // b: byte-identical, its LOD data resolved to DICE's
        level.sets.insert("b_mesh".into(), set(1, &["dice/m"]));
        // c: DICE's LOD data and DICE's sets, one set added (PillboxBunker)
        let mut c = set(2, &["dice/m"]);
        c.1[0].push((b"bc1".to_vec(), vec![b"bc1/m".to_vec()]));
        level.sets.insert("c_mesh".into(), c);
        // d: its own geometry and material (DragonTeeth)
        level.sets.insert("d_mesh".into(), set(3, &["bf/m"]));
        level.data.insert("d_mesh_lod0_data".into(), [8; 20]);
        // e: DICE's set bytes over other LOD data
        level.sets.insert("e_mesh".into(), set(1, &["dice/m"]));
        level.data.insert("e_mesh_lod0_data".into(), [9; 20]);
        let t = dice_twins(&[level, dice], &[1]);
        assert_eq!(t.get(b"a_mesh".as_slice()), Some(&Twin::DiceOnly));
        assert_eq!(t.get(b"b_mesh".as_slice()), Some(&Twin::Identical));
        assert_eq!(t.get(b"c_mesh".as_slice()), Some(&Twin::Geometry));
        assert_eq!(t.get(b"d_mesh".as_slice()), None);
        assert_eq!(t.get(b"e_mesh".as_slice()), None);
    }

    #[test]
    fn scr1_keeps_full_compiler_errors_and_buckets_on_first_error_not_x4008() {
        let padding = "a".repeat(700);
        let msg = format!(
            "CompileError: ps_3_0 main: warning X4008: floating point division by zero\n\
             translated.hlsl(42,5): error X4505: maximum temp register index exceeded ({padding})"
        );
        let line = one_line(&msg);
        assert!(line.len() > 650, "must not truncate compiler diagnostics at 600 chars");
        assert!(line.contains("error X4505"));
        assert!(!line.contains("warning X4008"));
        assert_eq!(first_error_code(&msg).as_deref(), Some("X4505"));
    }
}
