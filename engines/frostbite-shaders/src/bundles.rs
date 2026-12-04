//! The bundle steps an install runs (`xenolith bfbc1-level-shaders`, `gunrack-shaders`, `bf1943-level-shaders`):
//! read the ported PC bundle and the Xbox 360 original, build the PC databases ([`crate::build`]) and write them
//! back with a `shaders.dbx` that names them as DICE's PC files do (`<Name>/Dx9_Single`, `Dx10_Single`,
//! `Dx11_Single` on render paths `ShaderRenderPath_Dx9/10/11`), every console shader database stripped.

use std::collections::{BTreeSet, HashMap, HashSet};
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
            let (map, le) = match e.type_name.as_str() {
                "ITexture" => (&mut self.pc, true),
                "XenonTexture" => (&mut self.console, false),
                _ => continue,
            };
            if let Some(h) = TexHeader::read(&e.data, le) {
                map.entry(strip_res(&e.name).into_bytes()).or_insert(h);
            }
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
        "Dx{dx}: {} entries, {} programs | objects {}/{} | strips {}/{} | patches {}/{} | systems {}/{} | matched {}/{} | weapons {}/{} | cloned {} | parts {} | layouts made {} | donor sampler states {}",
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
pub fn bf1943_level(
    xbox: &Path,
    pc: &Path,
    shared: &[PathBuf],
    out: &Path,
    weapons: bool,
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
        .ok_or("no Xbox shaders/single.res in the BF1943 level")?;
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
    write(out, &pa)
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
    let job_filters: Vec<String> = if filters.is_empty() {
        vec!["objects/".into(), "characters/".into(), "terrains/".into()]
    } else {
        filters.iter().map(|f| f.to_ascii_lowercase()).collect()
    };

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
            let base = pa.entries[i].data.clone();
            let store = shaderdb::merge::ArenaStore::new();
            let st: &dyn shaderdb::merge::Store<'_> = &&store;
            let mut db = shaderdb::parse(st.keep(&base), dx, false).map_err(|e| format!("pc dx{dx}: {e}"))?;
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
                continue;
            }
            let job = crate::translate::Job {
                dx,
                filters: job_filters.clone(),
                only: Some(only),
                keep_donor: Vec::new(),
                ..crate::translate::Job::default()
            };
            let rep = crate::translate::translate_db(&w, &mut db, st, &job, &tex)?;
            let sum = Summary {
                entries: db.entries.len(),
                programs: db.programs.len(),
                objects: rep,
                ..Summary::default()
            };
            log(&format!("{db_name} {}", describe(dx, &sum)));
            for f in failures(&sum) {
                log(&format!("  {f}"));
            }
            pa.entries[i].data = shaderdb::write(&db);
        }
    }
    write(out, &pa)
}

/// A database's coverage line for the proof: entries, programs, shaders by compiler, the checks.
///
/// # Errors
/// A database that does not read.
pub fn stats(data: &[u8], dx: u32) -> Res<String> {
    let db = shaderdb::parse(data, if dx == 9 { 9 } else { 10 }, is_big_endian(data)).map_err(|e| e.to_string())?;
    let mut by: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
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
    use super::{entry_report, first_error_code, one_line};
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
