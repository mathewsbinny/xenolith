//! The translation driver: a PC database's entries that the Xbox 360 database also has, rebuilt with the Xbox
//! shaders translated (Xenos -> HLSL -> `d3dcompiler_47`) for Dx9, Dx10 or Dx11. A port of the driver that built
//! battlefield-opfor's deployed BFBC1 / BF1943 databases (Antigravity's `bfbc1_100pct_shaders.translate_db` /
//! `translate_dx9_patches`, over `bfbc2-shader-tools`), with round SC1's audit fixes:
//!
//! - **Dx9 is translated by the translator's shader-model-3 mode** ([`hlsl::Interface::sm3`]) instead of regex
//!   rewrites of the Dx10 text: texture sizes come from the bound textures (the script assumed 2048 x 2048, and 256
//!   for texel loads), the shadow map's from `outdoorLightShadowmapSizeAndInvSize` (DICE's own Dx9 convention).
//! - **Dx9 sampler states are Dx9 records** (8 bytes, D3D9 enums) keyed by the shader's own registers, translated
//!   from the Xbox block ([`crate::pcbuild::source_samplers`]); the script kept the donor's, keyed by the donor's registers.
//! - **No fabricated shaders**: the script replaced Dx9 terrain patches it could not compile with a made-up
//!   four-layer average ("`texture_Layer`" PS, 156 programs on `sp_01`) and dropped normal maps on the claim that DICE's
//!   Dx9 patches have none (DICE's have one: SC1 audit); here a program that does not compile keeps its entry on
//!   the donor and is reported.
//! - **No by-index fallback**: entries the plan refuses keep their donor and are reported (the script wired the
//!   Xbox vertex elements to the PC layout by index, the pairing XSH-FETCH-1 / XSH-FETCH-2 forbid).
//! - Interpolators past shader model 3's ten are packed by the components the pixel shader reads; more than 40 is
//!   refused (the script dropped the rest silently).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rayon::prelude::*;
use x360_xenos_shader::{hlsl, xenos};

use crate::d3dc;
use crate::dx9;
use crate::pcbuild::{self as pc, NamedConst};
use crate::plan;
use crate::shaderdb::merge::Store;
use crate::shaderdb::query::{block_constants, block_engine_textures, md5};
use crate::shaderdb::{Shader, ShaderDb};

/// The terrain strip layout GUID (BFBC2's, every renderer).
pub const STRIP_LAYOUT: [u8; 16] = [
    0xbc, 0xd3, 0x77, 0x55, 0xdf, 0xa1, 0x71, 0x4a, 0x6f, 0x0d, 0x12, 0x6a, 0xed, 0x6a, 0xd4, 0xed,
];
/// The terrain patch entries' name part.
pub const PATCHES: &str = "/PatchMaskShaders/";

/// The terrain patch layouts of a renderer (tiled, grid only).
#[must_use]
pub fn patch_layouts(dx: u32) -> [[u8; 16]; 2] {
    if dx == 9 {
        [
            [
                0xf6, 0xcc, 0xff, 0x1f, 0x24, 0x35, 0x22, 0x87, 0xd7, 0xca, 0xf6, 0xb4, 0x77, 0x99, 0xfa, 0xc4,
            ],
            [
                0x1b, 0xed, 0xdd, 0xdb, 0x2a, 0xad, 0x4d, 0xae, 0x76, 0x4a, 0x28, 0xe5, 0x4f, 0x18, 0x32, 0x63,
            ],
        ]
    } else {
        [
            [
                0x3d, 0x4f, 0xc7, 0x00, 0xfb, 0xe0, 0x98, 0x96, 0x5f, 0xbf, 0x73, 0x7f, 0xc0, 0x0c, 0xbf, 0xac,
            ],
            [
                0x52, 0xdc, 0x29, 0xa1, 0x9c, 0xa9, 0x5d, 0x0c, 0x5f, 0xb9, 0x72, 0x22, 0x7e, 0x2f, 0x7b, 0xf7,
            ],
        ]
    }
}

/// The terrain's renderer fragments (patch, strip).
#[must_use]
pub const fn terrain_fragments(dx: u32) -> (&'static str, &'static str) {
    if dx == 9 {
        (
            "Systems/Terrain/Fragment/MainBuffer",
            "Systems/Terrain/Fragment/DecalBuffer",
        )
    } else {
        (
            "Systems/Terrain/Fragment/MainVTex",
            "Systems/Terrain/Fragment/DecalBuffer",
        )
    }
}

/// A texture's header fields (TEX-HDR-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TexHeader {
    /// Format (TEX-FMT-1).
    pub format: u32,
    /// Flags (TEX-FLAG-1; bit 0 sRGB).
    pub flags: u32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
    /// Mip levels.
    pub mips: u32,
}

impl TexHeader {
    /// The header of a texture resource (`le` PC, else Xbox 360), or `None` for one shorter than it.
    #[must_use]
    pub fn read(data: &[u8], le: bool) -> Option<Self> {
        let w = |o: usize| -> Option<u32> {
            let b = *data.get(o..o + 4)?.first_chunk::<4>()?;
            Some(if le {
                u32::from_le_bytes(b)
            } else {
                u32::from_be_bytes(b)
            })
        };
        Some(Self {
            format: w(8)?,
            flags: w(12)?,
            width: w(16)?,
            height: w(20)?,
            mips: w(28)?,
        })
    }
}

/// Where the translation finds the textures a material binds (lower-case names, no `.res`).
pub trait Textures: Sync {
    /// The PC texture the level binds under this name.
    fn pc(&self, name: &[u8]) -> Option<TexHeader>;
    /// The console texture of the source game under this name.
    fn console(&self, name: &[u8]) -> Option<TexHeader>;
    /// Raw (not sRGB) on the console but sRGB on PC: sampled through `xsrgb` (`is_raw_on_srgb`).
    fn raw_on_srgb(&self, name: &[u8]) -> bool {
        matches!((self.console(name), self.pc(name)), (Some(c), Some(p)) if c.flags & 1 == 0 && p.flags & 1 != 0)
    }
}

/// PC texture formats sampled as one channel (`SINGLE_CHANNEL`: L8, read `.xxxw`).
const SINGLE_CHANNEL: [u32; 1] = [10];

/// What to translate (`translate_db`'s arguments).
#[derive(Debug, Clone, Default)]
pub struct Job {
    /// 9, 10 or 11.
    pub dx: u32,
    /// Entry name prefixes or parts (lower case) to take.
    pub filters: Vec<String>,
    /// ... and to leave (lower case).
    pub exclude: Vec<String>,
    /// Material leaves kept on their donor (`KEEP_DONOR`, lower case).
    pub keep_donor: Vec<String>,
    /// Only these entries.
    pub only: Option<HashSet<Vec<u8>>>,
    /// The source's mesh part layouts `{part (lower): record body}`.
    pub bf_layouts: Vec<(Vec<u8>, Vec<u8>)>,
    /// DICE's soldier layouts wired by meaning.
    pub soldier: bool,
    /// Emitters: DICE's `EmitterShaderFragmentVTex` programs kept (`plan::Options::emitter_vtex_dice`).
    pub emitter_vtex_dice: bool,
    /// Refuse a program that reads a constant neither BF1943's blocks give a value nor the PC engine writes by name
    /// (the engine system shaders: emitters, weather, decals, soot, water, undergrowth masks - SC1b-2). Such a
    /// constant would read 0 on PC; the entry keeps its donor and the names are reported (an engine contract).
    pub strict: bool,
}

/// What a translation did.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Entries rebuilt with translated programs.
    pub translated: usize,
    /// Entries planned.
    pub planned: usize,
    /// Entries kept on their donor, and why.
    pub failed: BTreeMap<String, String>,
    /// Translated programs whose Xbox sampler states this could not map (the donor's kept).
    pub donor_samplers: usize,
}

type Res<T> = Result<T, String>;

fn u32be(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4)
        .and_then(|s| s.first_chunk::<4>())
        .map_or(0, |s| u32::from_be_bytes(*s))
}

fn u32le(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4)
        .and_then(|s| s.first_chunk::<4>())
        .map_or(0, |s| u32::from_le_bytes(*s))
}

fn refs(db: &ShaderDb<'_>, i: usize) -> Res<[usize; 4]> {
    crate::shaderdb::merge::program_refs(db, i).map_err(|e| format!("program {i}: {e}"))
}

/// The four indices of an Xbox (big-endian) program.
fn xrefs(w: &ShaderDb<'_>, i: usize) -> [usize; 4] {
    let p = w.programs.get(i).copied().unwrap_or_default();
    [
        u32be(p, 0x20) as usize,
        u32be(p, 0x24) as usize,
        u32be(p, 0x28) as usize,
        u32be(p, 0x2c) as usize,
    ]
}

fn latin(b: &[u8]) -> String {
    b.iter().map(|&c| char::from(c)).collect()
}

/// Named block constants of the Xbox blocks the engine writes by name (`ENGINE_NAMED`): (vs regs, ps regs, info).
type NamedMaps = (
    HashMap<i64, String>,
    HashMap<i64, String>,
    BTreeMap<String, (u8, [f32; 4])>,
);

/// The engine-named block constants of a program's blocks (`ENGINE_NAMED`; with `all`, a meshless engine entry's:
/// every block constant, the engine's draw-time parameters such as an emitter's `g_*` ones). `contract`: further
/// names the PC engine writes by name for this entry (`engine_contract`), counted like `ENGINE_NAMED_SYSTEMS`: only
/// where BF1943's block leaves the constant at 0.
fn named_maps(
    w: &ShaderDb<'_>,
    vs_blocks: [usize; 2],
    ps_blocks: [usize; 2],
    all: bool,
    contract: &HashSet<String>,
) -> NamedMaps {
    let (mut nv, mut np, mut info) = (HashMap::new(), HashMap::new(), BTreeMap::new());
    for (blocks, named) in [(vs_blocks, &mut nv), (ps_blocks, &mut np)] {
        for b in blocks {
            for c in block_constants(w.params.get(b).copied().unwrap_or_default(), true) {
                let n = latin(c.name);
                let system = (pc::ENGINE_NAMED_SYSTEMS.contains(&n.as_str()) || contract.contains(&n))
                    && c.values.iter().all(|&v| v == 0.0);
                if all || pc::ENGINE_NAMED.contains(&n.as_str()) || system {
                    named.entry(i64::from(c.register)).or_insert_with(|| n.clone());
                    info.entry(n).or_insert((c.components, c.values));
                }
            }
        }
    }
    (nv, np, info)
}

/// The engine contract of a BF1943 system entry under `Job::strict` (RX-BF43-2): the block constants BFBC2's PC
/// engine writes by name for it. Evidence of two kinds: DICE's own PC programs of the same entry (the templates the
/// plan put BF1943's programs on) name them in their blocks at 0 - the emitters' `g_*` (registered by 0x00BBA3A0),
/// the ocean's, the half-res sky's - and the weather renderer's parameter table (`ENGINE_NAMED_WEATHER`) for the sky
/// surface entries, whose volumetric-cloud constants no DICE PC program reads.
fn engine_contract(db: &ShaderDb<'_>, entry: &[u8], programs: &[plan::Program]) -> HashSet<String> {
    let mut out = HashSet::new();
    for p in programs {
        let Ok([v, f, b1, b2]) = refs(db, p.template) else {
            continue;
        };
        let own = [
            db.vs.get(v).map(|s| s.param as usize),
            db.ps.get(f).map(|s| s.param as usize),
        ];
        for b in own.into_iter().flatten().chain([b1, b2]) {
            // DICE's placeholders (left at 0 for the engine to fill); a constant DICE gives a value is material data
            for c in block_constants(db.params.get(b).copied().unwrap_or_default(), false) {
                if c.values.iter().all(|&x| x == 0.0) {
                    out.insert(latin(c.name));
                }
            }
        }
    }
    if entry.starts_with(b"Systems/Weather/Shaders/Surface/") {
        out.extend(pc::ENGINE_NAMED_WEATHER.iter().map(|s| (*s).to_owned()));
    }
    out
}

fn engine_textures(w: &ShaderDb<'_>, b: usize) -> Vec<(String, u16)> {
    block_engine_textures(w.params.get(b).copied().unwrap_or_default(), true)
        .into_iter()
        .map(|(n, r)| (latin(n), r))
        .collect()
}

/// The sampler registers a shader's code really fetches from (its texture fetches with a destination; `setTexLOD`
/// only sets the LOD). fxc binds only these, so only these count against shader model 3's 16 samplers (SC1b-2:
/// CT1's X4509 - every constant-table sampler was counted, so a shader fetching 16 or fewer kept its s16+ registers).
#[must_use]
pub fn fetched_samplers(sh: &xenos::Shader) -> BTreeSet<i64> {
    sh.instructions
        .iter()
        .filter_map(|i| match &i.kind {
            xenos::InstrKind::Fetch(f) => match &f.kind {
                xenos::FetchKind::Texture(t) if t.has_dest && f.op != "setTexLOD" => Some(i64::from(t.const_index)),
                _ => None,
            },
            xenos::InstrKind::Alu(_) => None,
        })
        .collect()
}

/// A flat tangent-space normal in every encoding a normal map is read with (`.xyz * 2 - 1`, DXN `.xy`, `DXT5nm`
/// `.wy`): what a layer whose normal map is cut reads instead.
pub const FLAT_NORMAL: &str = "float4(0.5, 0.5, 1.0, 0.5)";

/// Neutral constant substituted when a secondary micro-detail map is cut (`SCR9` tier 3).
pub const NEUTRAL_DETAIL: &str = "float4(0.5, 0.5, 0.5, 0.5)";

/// Neutral constant substituted when a secondary specular/gloss map is cut (`SCR9` tier 3).
pub const NEUTRAL_SPECULAR: &str = "float4(0.25, 0.25, 0.25, 0.25)";

/// Neutral constant substituted when a lowest-weight terrain blend layer's diffuse fetch is collapsed
/// as a last resort (`SCR9` tier 4).
pub const NEUTRAL_LAYER_DIFFUSE: &str = "float4(0.35, 0.35, 0.32, 1.0)";

/// A normal or bump map by its texture name (`SCR9` tier 2 audit: `_n`, `_nrm`, `_normal`, `_norm`,
/// `_nm`, `_bump`, `_ddn`, `_normalmap`, plus `_n_d` / `_nrm_` tokens).
fn is_normal_map(name: &[u8]) -> bool {
    let l = name.to_ascii_lowercase();
    let leaf = l.rsplit(|&c| c == b'/').next().unwrap_or_default();
    let stem = leaf.strip_suffix(b".res").unwrap_or(leaf);
    stem.ends_with(b"_n")
        || stem.ends_with(b"_nrm")
        || stem.ends_with(b"_normal")
        || stem.ends_with(b"_norm")
        || stem.ends_with(b"_nm")
        || stem.ends_with(b"_bump")
        || stem.ends_with(b"_ddn")
        || stem.ends_with(b"_normalmap")
        || stem.ends_with(b"_n_d")
        || stem.windows(5).any(|w| w == b"_nrm_")
        || stem.windows(8).any(|w| w == b"_normal_")
}

/// Secondary micro-detail or specular/gloss texture (`SCR9` tier 3).
fn is_detail_or_specular_map(name: &[u8]) -> Option<&'static str> {
    let l = name.to_ascii_lowercase();
    let leaf = l.rsplit(|&c| c == b'/').next().unwrap_or_default();
    let stem = leaf.strip_suffix(b".res").unwrap_or(leaf);
    if stem.ends_with(b"_s")
        || stem.ends_with(b"_spec")
        || stem.ends_with(b"_specular")
        || stem.ends_with(b"_g")
        || stem.ends_with(b"_gloss")
        || stem.windows(6).any(|w| w == b"_spec_")
    {
        return Some(NEUTRAL_SPECULAR);
    }
    if stem.ends_with(b"_detail")
        || stem.ends_with(b"_det")
        || stem.ends_with(b"_micro")
        || stem.ends_with(b"_ao")
        || stem.windows(8).any(|w| w == b"_detail_")
        || stem.windows(7).any(|w| w == b"_micro_")
    {
        return Some(NEUTRAL_DETAIL);
    }
    None
}

/// Essential terrain maps that tier 4 must never collapse (mask atlas, height, light, shadow, macro).
fn is_protected_terrain_map(name: &[u8]) -> bool {
    let l = name.to_ascii_lowercase();
    const PROTECTED: &[&[u8]] = &[
        b"mask",
        b"splat",
        b"blend",
        b"weight",
        b"intencity",
        b"intensity",
        b"colormap",
        b"color_map",
        b"macro",
        b"height",
        b"light",
        b"shadow",
        b"cloud",
        b"fog",
        b"water",
        b"road",
        b"env",
    ];
    PROTECTED.iter().any(|p| l.windows(p.len()).any(|w| w == *p))
}

/// What [`sm3_registers`] decided for a Dx9 pixel shader.
#[derive(Debug, Default, Clone)]
pub struct Sm3Fit {
    /// Xenos sampler register -> SM3 register (every constant-table sampler, fetched ones first below 16).
    pub map: BTreeMap<i64, i64>,
    /// Lossless sampler aliases (`SCR9` tier 1): duplicate Xenos fetch register -> canonical Xenos register
    /// binding the exact same texture asset and compatible sampler state.
    pub alias: BTreeMap<i64, i64>,
    /// Cut textures: texture variable -> neutral/flat constant expression its fetches read instead.
    pub cut: HashMap<String, String>,
    /// The Xenos registers of aliased or cut textures (their duplicate/cut bindings dropped).
    pub cut_regs: BTreeSet<i64>,
}

/// SM3's sampler registers for a pixel shader (`SCR2` + `SCR9a/b/c`).
///
/// Applies the 4-tier reduction ladder in order, stopping the instant live fetched samplers `<= 16`:
/// 1. **Lossless deduplication:** alias samplers binding the exact same texture asset + compatible
///    sampler state onto one canonical `sN` register.
/// 2. **Audited normal-map cut:** keep the first normal map (lowest register), substitute [`FLAT_NORMAL`]
///    for secondary normal/bump maps.
/// 3. **Secondary detail / specular cuts:** substitute neutral constants for micro-detail/specular maps.
/// 4. **Lowest-weight terrain layer fallback (last resort):** collapse the highest-register non-protected
///    layer diffuse fetch to [`NEUTRAL_LAYER_DIFFUSE`], keeping mask atlas, primary layers, and
///    height/light/shadow maps intact.
///
/// # Errors
/// More than 16 samplers fetched even after all 4 reduction tiers.
pub fn sm3_registers(ps: &xenos::Shader, texl: &[(u8, u8, Vec<u8>)], samp_recs: &[u8]) -> Res<Sm3Fit> {
    let declared: BTreeMap<i64, String> = ps
        .constants()
        .iter()
        .filter(|c| c.regset.is("sampler"))
        .map(|c| (i64::from(c.reg), c.name.clone()))
        .collect();
    let fetched = fetched_samplers(ps);
    sm3_plan_with_states(&declared, &fetched, texl, samp_recs)
}

/// Core SM3 sampler-register planner (`SCR2` / `SCR9a-c`) without sampler-state records.
///
/// # Errors
/// More than 16 samplers fetched even after the reduction ladder.
pub fn sm3_plan(
    declared: &BTreeMap<i64, String>,
    live_fetched: &BTreeSet<i64>,
    texl: &[(u8, u8, Vec<u8>)],
) -> Res<Sm3Fit> {
    sm3_plan_with_states(declared, live_fetched, texl, &[])
}

/// Core SM3 sampler-register planner with sampler-state records (`SCR9a/b/c`).
///
/// # Errors
/// More than 16 samplers fetched even after all 4 reduction tiers.
pub fn sm3_plan_with_states(
    declared: &BTreeMap<i64, String>,
    live_fetched: &BTreeSet<i64>,
    texl: &[(u8, u8, Vec<u8>)],
    samp_recs: &[u8],
) -> Res<Sm3Fit> {
    let mut fetched = live_fetched.clone();
    let mut fit = Sm3Fit::default();

    let state_by_reg: HashMap<i64, [u8; 7]> = samp_recs
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| (i64::from(c[0]), [c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
        .collect();
    let tex_by_reg: HashMap<i64, &[u8]> = texl.iter().map(|t| (i64::from(t.0), t.2.as_slice())).collect();

    // Tier 1: Lossless deduplication — alias samplers with identical texture path + compatible sampler state.
    if fetched.len() > 16 {
        let mut seen: HashMap<(Vec<u8>, Option<[u8; 7]>), i64> = HashMap::new();
        let regs: Vec<i64> = fetched.iter().copied().collect();
        for r in regs {
            if fetched.len() <= 16 {
                break;
            }
            let Some(&path) = tex_by_reg.get(&r) else {
                continue;
            };
            if path.is_empty() {
                continue;
            }
            let key = (path.to_ascii_lowercase(), state_by_reg.get(&r).copied());
            if let Some(&canon) = seen.get(&key) {
                if declared.contains_key(&canon) {
                    fit.alias.insert(r, canon);
                    fit.cut_regs.insert(r);
                    fetched.remove(&r);
                }
            } else {
                seen.insert(key, r);
            }
        }
    }

    // Tier 2: Audited normal/bump map cut — keep lowest-register normal map, cut secondary ones to FLAT_NORMAL.
    if fetched.len() > 16 {
        let mut normals: Vec<i64> = texl
            .iter()
            .filter(|t| is_normal_map(&t.2) && fetched.contains(&i64::from(t.0)))
            .map(|t| i64::from(t.0))
            .collect();
        normals.sort_unstable();
        normals.dedup();
        // Cut highest-register secondary normals first, stopping the instant fetched <= 16
        for r in normals.into_iter().skip(1).rev() {
            if fetched.len() <= 16 {
                break;
            }
            if let Some(n) = declared.get(&r) {
                let tex = format!("texture_{}", n.strip_prefix("sampler_").unwrap_or(n));
                fit.cut.insert(tex, FLAT_NORMAL.to_owned());
                fit.cut_regs.insert(r);
                fetched.remove(&r);
            }
        }
    }

    // Tier 3: Secondary detail / specular map cuts — substitute neutral constants.
    if fetched.len() > 16 {
        let mut extras: Vec<(i64, &'static str)> = texl
            .iter()
            .filter(|t| fetched.contains(&i64::from(t.0)))
            .filter_map(|t| is_detail_or_specular_map(&t.2).map(|c| (i64::from(t.0), c)))
            .collect();
        extras.sort_unstable_by_key(|&(r, _)| r);
        extras.dedup_by_key(|(r, _)| *r);
        for (r, neutral) in extras.into_iter().rev() {
            if fetched.len() <= 16 {
                break;
            }
            if let Some(n) = declared.get(&r) {
                let tex = format!("texture_{}", n.strip_prefix("sampler_").unwrap_or(n));
                fit.cut.insert(tex, neutral.to_owned());
                fit.cut_regs.insert(r);
                fetched.remove(&r);
            }
        }
    }

    // Tier 4 (last resort): Collapse lowest-weight (highest-register) non-protected terrain layer diffuse
    // fetches to a neutral constant color, preserving mask atlas, primary layers, and height/light/shadow maps.
    if fetched.len() > 16 {
        let mut layers: Vec<i64> = texl
            .iter()
            .filter(|t| {
                let r = i64::from(t.0);
                fetched.contains(&r) && !is_normal_map(&t.2) && !is_protected_terrain_map(&t.2)
            })
            .map(|t| i64::from(t.0))
            .collect();
        layers.sort_unstable();
        layers.dedup();
        // Keep the first 2 primary layers intact; collapse highest-register tail layers first
        for r in layers.into_iter().skip(2).rev() {
            if fetched.len() <= 16 {
                break;
            }
            if let Some(n) = declared.get(&r) {
                let tex = format!("texture_{}", n.strip_prefix("sampler_").unwrap_or(n));
                fit.cut.insert(tex, NEUTRAL_LAYER_DIFFUSE.to_owned());
                fit.cut_regs.insert(r);
                fetched.remove(&r);
            }
        }
    }

    if fetched.len() > 16 {
        return Err(format!(
            "CompileError: ps_3_0: {} samplers fetched after 4-tier SCR9 reduction ladder; ps_3_0 has 16",
            fetched.len()
        ));
    }

    let mut free: Vec<i64> = (0..16).filter(|r| !fetched.contains(r)).collect();
    free.reverse();
    for &r in &fetched {
        let to = if r < 16 {
            r
        } else {
            free.pop().ok_or("CompileError: ps_3_0: no free sampler register")?
        };
        fit.map.insert(r, to);
    }
    // the texture list's other registers and the unfetched declarations: free registers, else s15 (never fetched
    // there, so fxc drops them before binding)
    let rest: BTreeSet<i64> = declared
        .keys()
        .copied()
        .chain(texl.iter().map(|t| i64::from(t.0)))
        .filter(|r| !fetched.contains(r))
        .collect();
    for r in rest {
        let to = if r < 16 && !fit.map.values().any(|&v| v == r) && !fetched.contains(&r) {
            free.retain(|&f| f != r);
            r
        } else {
            free.pop().unwrap_or(15)
        };
        fit.map.insert(r, to);
    }
    Ok(fit)
}

/// A Dx9 program's textures and sampler records moved to its SM3 registers; the cut textures' bindings dropped.
fn sm3_remap(texl: &mut Vec<(u8, u8, Vec<u8>)>, recs: &mut Vec<u8>, fit: &Sm3Fit) {
    let cut = |r: u8| fit.cut_regs.contains(&i64::from(r));
    texl.retain(|t| !cut(t.0));
    let mut kept = Vec::with_capacity(recs.len());
    for r in recs.chunks(8) {
        if r.len() == 8 && !cut(r[0]) {
            kept.extend_from_slice(r);
        }
    }
    *recs = kept;
    let to = |r: u8| fit.map.get(&i64::from(r)).map_or(r, |&x| u8::try_from(x).unwrap_or(r));
    for t in texl.iter_mut() {
        t.0 = to(t.0);
    }
    for r in recs.as_chunks_mut::<8>().0 {
        r[0] = to(r[0]);
    }
}

/// One program's translation inputs, shared by programs of the same key.
#[derive(Clone)]
#[expect(clippy::struct_excessive_bools, reason = "a work item's independent switches")]
struct Work {
    vs: hlsl::Interface,
    ps: hlsl::Interface,
    bvs: usize,
    bps: usize,
    patch: bool,
    strip: bool,
    cutout: Option<f64>,
    dx9_patch: bool,
    strict: bool,
}

/// A compiled program's code and what was read back from it.
struct Compiled {
    vcode: Vec<u8>,
    pcode: Vec<u8>,
    vconsts: pc::Consts,
    pconsts: pc::Consts,
    vn: u32,
    pn: u32,
    vrec: Vec<NamedConst>,
    prec: Vec<NamedConst>,
    etex: Vec<(String, u32)>,
    vetex: Vec<(String, u32)>,
}

impl Compiled {
    fn vfirst(&self) -> Option<u32> {
        self.vrec.iter().map(|r| r.1).min()
    }
    fn pfirst(&self) -> Option<u32> {
        self.prec.iter().map(|r| r.1).min()
    }
}

/// `pc_patch_position`: DICE's Dx10 / 11 terrain patch position contract (the height map fetched in the VS).
fn pc_patch_position(v: &str) -> Res<String> {
    for need in [
        "vin.t0",
        "heightmapTexCoordScaleAndOffset",
        "texture_heightmap",
        "sampler0",
        "posScale",
        "posOffset",
        "viewProjMatrix",
    ] {
        if !v.contains(need) {
            return Err(format!("TranslateError: patch VS missing {need}"));
        }
    }
    Ok(v.replacen(
        "    return o;",
        "\n    float2 pcGrid = float2(vin.t0.xy);\n    float2 pcHeightUV = mad(pcGrid, heightmapTexCoordScaleAndOffset.xy,\n                           heightmapTexCoordScaleAndOffset.zw);\n    float pcHeight = texture_heightmap.SampleLevel(sampler0, pcHeightUV, 0.0).x;\n    float3 pcWorld = mad(float3(pcGrid.x, pcHeight, pcGrid.y), posScale.xyz, posOffset.xyz);\n    float4 pcPoint = float4(pcWorld, 1.0);\n    o.pos = float4(dot(pcPoint, viewProjMatrix[0]), dot(pcPoint, viewProjMatrix[1]),\n                   dot(pcPoint, viewProjMatrix[2]), dot(pcPoint, viewProjMatrix[3]));\n    return o;",
        1,
    ))
}

/// `pc_strip_position`: DICE's terrain strip position contract (the decal offset).
fn pc_strip_position(v: &str) -> Res<String> {
    for need in ["vin.t0", "heightmapDecalOffsetY", "viewProjMatrix"] {
        if !v.contains(need) {
            return Err(format!("TranslateError: strip VS missing {need}"));
        }
    }
    Ok(v.replacen(
        "    return o;",
        "\n    float4 pcPoint = float4(vin.t0.x, vin.t0.y + heightmapDecalOffsetY.x, vin.t0.z, 1.0);\n    o.pos = float4(dot(pcPoint, viewProjMatrix[0]), dot(pcPoint, viewProjMatrix[1]),\n                   dot(pcPoint, viewProjMatrix[2]), dot(pcPoint, viewProjMatrix[3]));\n    return o;",
        1,
    ))
}

/// The constants a translated shader reads at 0 because nothing gives them a value: the translator's
/// `// material constant <name>: no value given, 0` names whose `m_<name>_<k>` is used past its declaration.
fn unvalued_reads(src: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for l in src.lines() {
        let Some(rest) = l.trim().strip_prefix("// material constant ") else {
            continue;
        };
        let Some(name) = rest.strip_suffix(": no value given, 0") else {
            continue;
        };
        let pre = format!("m_{name}_");
        let uses = src
            .lines()
            .filter(|x| x.contains(&pre) && !x.trim_start().starts_with("static const float4"))
            .count();
        if uses > 0 {
            out.insert(name.to_owned());
        }
    }
    out
}

/// The HLSL of a work item: translated, the PC position contract and alpha test added, packed for SM3.
fn sources(
    w: &ShaderDb<'_>,
    it: &Work,
    trees: &HashMap<(bool, usize), Result<xenos::Shader, String>>,
) -> Res<(String, String)> {
    let _ = w;
    let tree = |px: bool, i: usize| -> Res<&xenos::Shader> {
        match trees.get(&(px, i)) {
            Some(Ok(t)) => Ok(t),
            Some(Err(e)) => Err(e.clone()),
            None => Err(format!("shader {i} not parsed")),
        }
    };
    let mut v = hlsl::translate(tree(false, it.bvs)?, &it.vs).map_err(|e| format!("TranslateError: {e}"))?;
    let mut p = hlsl::translate(tree(true, it.bps)?, &it.ps).map_err(|e| format!("TranslateError: {e}"))?;
    if it.strict {
        let mut miss = unvalued_reads(&v);
        miss.extend(unvalued_reads(&p));
        if !miss.is_empty() {
            return Err(format!(
                "EngineContract: reads constants BF1943's blocks give no value and the PC engine does not write by name: {}",
                miss.into_iter().collect::<Vec<_>>().join(", ")
            ));
        }
    }
    if it.dx9_patch {
        v = dx9::patch_position(&v)?;
    } else if it.patch {
        v = pc_patch_position(&v)?;
    } else if it.strip && v.contains("heightmapDecalOffsetY") {
        // the strips' decal offset (DICE's PC strip contract); a system drawn on the strip layout whose source
        // never offsets (Systems/Terrain/Surface/DynamicDecalMask: DICE's PC block names no decal offset either,
        // its VS places the mask quad from posScaleAndOffsetXZ / z) keeps its own position (SC1b-2b)
        v = pc_strip_position(&v)?;
    }
    if let Some(c) = it.cutout {
        p = p.replacen(
            "    return po;",
            &format!("    if (!(po.c0.w > {c:?})) discard;\n    return po;"),
            1,
        );
    }
    if it.vs.sm3 {
        match dx9::pack_interpolators(&v, &p) {
            Ok(vp) => (v, p) = vp,
            Err(e) => {
                if let Some(dir) = std::env::var_os("XENOLITH_HLSL_DUMP") {
                    let id: String = md5(v.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
                    let d = std::path::Path::new(&dir);
                    let _ = std::fs::write(d.join(format!("pack_vs_{id}.hlsl")), &v);
                    let _ = std::fs::write(d.join(format!("pack_ps_{id}.hlsl")), &p);
                }
                return Err(e);
            }
        }
    }
    // XENOLITH_HLSL_KEEP=<folder>: every translated pair is written there (`vs_<md5>.hlsl` / `ps_<md5>.hlsl`, the
    // pixel shader named by its vertex shader's md5), for reading a translation that compiles but draws wrong
    if let Some(dir) = std::env::var_os("XENOLITH_HLSL_KEEP") {
        let id: String = md5(v.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        let pid: String = md5(p.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        let d = std::path::Path::new(&dir);
        let sm = if it.vs.sm3 { "sm3" } else { "sm4" };
        let _ = std::fs::write(d.join(format!("{sm}_vs_{id}.hlsl")), &v);
        let _ = std::fs::write(d.join(format!("{sm}_ps_{pid}_for_{id}.hlsl")), &p);
    }
    Ok((v, p))
}

fn compile(src: &str, profile: &str, dx9: bool) -> Res<Vec<u8>> {
    let got = compile_once(src, profile, dx9);
    // XENOLITH_HLSL_DUMP=<folder>: a source that fails is written there (md5-named) for diagnosis
    if got.is_err()
        && let Some(dir) = std::env::var_os("XENOLITH_HLSL_DUMP")
    {
        let id: String = md5(src.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{profile}_{id}.hlsl")), src);
    }
    got
}

/// SM3's guarded reciprocals (`hlsl::sm3_helpers`) with the divisor itself kept off 0: fxc evaluates both arms of
/// the select, so `1.0 / a` of a constant-folded 0 still makes an infinite literal (X4579; BF1943's emitter vertex
/// shaders, RX-BF43-2). The value is the same (the guarded arm is only taken for a non-zero `a`).
fn sm3_guard_divisors(src: &str) -> Option<String> {
    let out = src
        .replace(
            "(a == 0.0 ? 3.402823466e+38 : 1.0 / a)",
            "(a == 0.0 ? 3.402823466e+38 : 1.0 / (a == 0.0 ? 1.0 : a))",
        )
        .replace(
            "(a == 0.0 ? 3.402823466e+38 : rsqrt(a))",
            "(a == 0.0 ? 3.402823466e+38 : rsqrt(a == 0.0 ? 1.0 : a))",
        );
    (out != src).then_some(out)
}

/// RX-BC1-7: the stand-in where fxc's constant folding carries `FLT_MAX` on into an overflow (X4579 after
/// [`sm3_guard_divisors`]: BFBC1's undergrowth masks scale a folded `rsq(0)` by -2, its small stones a reciprocal
/// by a material factor): 2^100, as far past every value the programs compute as `FLT_MAX` is, and a finite product
/// of any factor below 2^27.
const SM3_INFINITY_FOLDABLE: &str = "1.2676506002282294e+30";

/// The source with [`SM3_INFINITY_FOLDABLE`] for every SM3 stand-in for an infinity (`FLT_MAX`: the helpers'
/// guarded reciprocals, the translator's infinite constants); None where it names none.
fn sm3_foldable_infinity(src: &str) -> Option<String> {
    src.contains(hlsl::FLT_MAX)
        .then(|| src.replace(hlsl::FLT_MAX, SM3_INFINITY_FOLDABLE))
}

fn compile_once(src: &str, profile: &str, dx9: bool) -> Res<Vec<u8>> {
    match d3dc::compile(src, profile, d3dc::OPTIMIZATION_LEVEL3) {
        Ok(c) => Ok(c),
        // only a shader that fails this way is compiled from the guarded form: every other keeps its bytes; a
        // shader still folding to an infinity then takes the smaller stand-in (RX-BC1-7)
        Err(e) if dx9 && e.0.contains("X4579") => {
            match sm3_guard_divisors(src).or_else(|| sm3_foldable_infinity(src)) {
                Some(g) => compile_once(&g, profile, dx9),
                None => Err(format!("CompileError: {e}")),
            }
        }
        Err(e) if dx9 && e.0.contains("X4505") => {
            // SM3's temp-register limit: the compiler's flow-control preference (as the script retried)
            // SC1b-1 / SC1b-2 / SCR8b: then the lower optimisation levels, which schedule fetches less eagerly
            // (each the same code, only its register allocation differs)
            d3dc::compile(src, profile, d3dc::OPTIMIZATION_LEVEL3 | d3dc::PREFER_FLOW_CONTROL)
                .or_else(|_| d3dc::compile(src, profile, d3dc::PREFER_FLOW_CONTROL))
                .or_else(|_| d3dc::compile(src, profile, d3dc::OPTIMIZATION_LEVEL2 | d3dc::PREFER_FLOW_CONTROL))
                .or_else(|_| d3dc::compile(src, profile, d3dc::OPTIMIZATION_LEVEL2))
                .or_else(|_| d3dc::compile(src, profile, d3dc::OPTIMIZATION_LEVEL1 | d3dc::PREFER_FLOW_CONTROL))
                .or_else(|_| d3dc::compile(src, profile, d3dc::OPTIMIZATION_LEVEL1))
                .or_else(|_| d3dc::compile(src, profile, d3dc::OPTIMIZATION_LEVEL0))
                .or_else(|_| d3dc::compile(src, profile, d3dc::OPTIMIZATION_LEVEL0 | d3dc::PREFER_FLOW_CONTROL))
                .map_err(|e| format!("CompileError: {e}"))
        }
        Err(e) => Err(format!("CompileError: {e}")),
    }
}

/// A work item's sources compiled; a Dx9 pixel shader fxc cannot fit in shader model 3's temporaries (X4505,
/// after every retry) is translated again with its branch fetches on gradients carried from the interpolated
/// coordinates (`hlsl::Interface::grad_from_base`, SC1b-2b), so its layer branches are real branches - no layer,
/// normal map or LOD given up. Every shader that compiled as it was keeps its translation byte for byte.
fn build_work(
    dx: u32,
    w: &ShaderDb<'_>,
    it: &Work,
    trees: &HashMap<(bool, usize), Result<xenos::Shader, String>>,
    (named, etex, vse): (&BTreeMap<String, (u8, [f32; 4])>, &BTreeSet<String>, &BTreeSet<String>),
) -> Res<Compiled> {
    let (v, p) = sources(w, it, trees)?;
    match compile_work(dx, &v, &p, named, etex, vse) {
        Err(e) if dx == 9 && e.contains("X4505") => {
            let mut g = it.clone();
            g.ps.grad_from_base = true;
            let (v, p) = sources(w, &g, trees)?;
            match compile_work(dx, &v, &p, named, etex, vse) {
                Err(e2) if e2.contains("X4505") => {
                    // SCR8a: force sequential per-layer branching so SM3 reuses temp registers across layers
                    let branched = dx9::force_branch_layers(&p);
                    if branched == p {
                        Err(e2)
                    } else {
                        compile_work(dx, &v, &branched, named, etex, vse)
                    }
                }
                r => r,
            }
        }
        r => r,
    }
}

fn compile_work(
    dx: u32,
    vsrc: &str,
    psrc: &str,
    named: &BTreeMap<String, (u8, [f32; 4])>,
    etex: &BTreeSet<String>,
    vs_engine: &BTreeSet<String>,
) -> Res<Compiled> {
    let (vp, pp) = match dx {
        9 => ("vs_3_0", "ps_3_0"),
        11 => ("vs_5_0", "ps_5_0"),
        _ => ("vs_4_0", "ps_4_0"),
    };
    let vcode = compile(vsrc, vp, dx == 9)?;
    let pcode = compile(psrc, pp, dx == 9)?;
    Ok(if dx == 9 {
        let (vconsts, pconsts) = (pc::consts_dx9(&vcode), pc::consts_dx9(&pcode));
        Compiled {
            vn: pc::dx9_registers(&vconsts),
            pn: pc::dx9_registers(&pconsts),
            vrec: pc::named_registers_dx9(&vconsts, named),
            prec: pc::named_registers_dx9(&pconsts, named),
            etex: pc::engine_texture_slots_dx9(&pcode, etex),
            vetex: pc::engine_texture_slots_dx9(&vcode, vs_engine),
            vconsts,
            pconsts,
            vcode,
            pcode,
        }
    } else {
        Compiled {
            vconsts: pc::consts_dxbc(&vcode),
            pconsts: pc::consts_dxbc(&pcode),
            vn: pc::globals_registers(&vcode),
            pn: pc::globals_registers(&pcode),
            vrec: pc::named_registers(&vcode, named),
            prec: pc::named_registers(&pcode, named),
            etex: pc::engine_texture_slots(&pcode, etex),
            vetex: pc::engine_texture_slots(&vcode, vs_engine),
            vcode,
            pcode,
        }
    })
}

/// The database being rebuilt, its lookup tables and the arena its new records live in.
struct Out<'a, 's> {
    db: &'s mut ShaderDb<'a>,
    store: &'s dyn Store<'a>,
    param_ix: HashMap<&'a [u8], usize>,
    regs_ix: HashMap<&'a [u8], usize>,
    empty_block: usize,
    dx: u32,
    prev: Prev,
}

/// ONS-RESTORE-MERGE: the shaders of the programs a translation replaces, by content ([`shader_digest`]), each
/// digest's indices in ascending order. A shader the translation makes again, byte for byte (its code, input
/// description, own parameter block, binding and register tables), takes the replaced one's index instead of a new
/// copy: run over its own output, the pass made every shader, block and binding table once more and left the first
/// run's unreferenced (bfo's Onslaught shader pass: `ONS_MP_002` Dx9 19.98 MB, one run 22.49, two 24.91, three
/// 27.33). A shader of a DICE template is never the same bytes as a translation compiled from the Xbox code, so a
/// first run is unchanged.
#[derive(Default)]
struct Prev {
    vs: HashMap<[u8; 16], std::collections::VecDeque<usize>>,
    ps: HashMap<[u8; 16], std::collections::VecDeque<usize>>,
}

impl Prev {
    /// The pool of the shaders the programs `programs` of `db` use.
    fn of(db: &ShaderDb<'_>, programs: &BTreeSet<usize>) -> Self {
        let (mut vs, mut ps) = (BTreeSet::new(), BTreeSet::new());
        for &i in programs {
            if let Ok([v, p, _, _]) = refs(db, i) {
                vs.insert(v);
                ps.insert(p);
            }
        }
        let mut out = Self::default();
        for (set, map, list) in [(vs, &mut out.vs, &db.vs), (ps, &mut out.ps, &db.ps)] {
            for i in set {
                if let Some(d) = list.get(i).and_then(|s| stored_digest(db, s)) {
                    map.entry(d).or_default().push_back(i);
                }
            }
        }
        out
    }
}

/// A shader's content digest: GUID, code, input description and the bytes of its parameter block, binding table and
/// register table (not their indices).
fn shader_digest(guid: &[u8], code: &[u8], tail: &[u8], param: &[u8], binding: &[u8], regs: &[u8]) -> [u8; 16] {
    let mut all =
        Vec::with_capacity(guid.len() + code.len() + tail.len() + param.len() + binding.len() + regs.len() + 48);
    for part in [guid, code, tail, param, binding, regs] {
        all.extend_from_slice(&(part.len() as u64).to_le_bytes());
        all.extend_from_slice(part);
    }
    md5(&all)
}

/// [`shader_digest`] of a shader stored in `db` (`None` when an index is past its section).
fn stored_digest(db: &ShaderDb<'_>, s: &Shader<'_>) -> Option<[u8; 16]> {
    Some(shader_digest(
        s.guid,
        s.code,
        s.tail,
        db.params.get(s.param as usize)?,
        db.bindings.get(s.binding as usize)?,
        db.regs.get(s.regs as usize)?,
    ))
}

impl<'a> Out<'a, '_> {
    /// The replaced shader of digest `d` in `pool` ([`Prev`]), taken once.
    fn reuse(pool: &mut HashMap<[u8; 16], std::collections::VecDeque<usize>>, d: &[u8; 16]) -> Option<usize> {
        pool.get_mut(d).and_then(std::collections::VecDeque::pop_front)
    }
    fn keep(&self, b: &[u8]) -> &'a [u8] {
        self.store.keep(b)
    }
    fn param(&mut self, b: &[u8]) -> usize {
        if let Some(&i) = self.param_ix.get(b) {
            return i;
        }
        let k = self.keep(b);
        self.db.params.push(k);
        self.param_ix.insert(k, self.db.params.len() - 1);
        self.db.params.len() - 1
    }
    fn own_param(&mut self, b: &[u8]) -> usize {
        let k = self.keep(b);
        self.db.params.push(k);
        self.param_ix.entry(k).or_insert(self.db.params.len() - 1);
        self.db.params.len() - 1
    }
    fn regs(&mut self, t: &[u8]) -> usize {
        if let Some(&i) = self.regs_ix.get(t) {
            return i;
        }
        let k = self.keep(t);
        self.db.regs.push(k);
        self.regs_ix.insert(k, self.db.regs.len() - 1);
        self.db.regs.len() - 1
    }
    fn binding(&mut self, b: &[u8]) -> usize {
        let k = self.keep(b);
        self.db.bindings.push(k);
        self.db.bindings.len() - 1
    }
    fn rec_size(&self) -> usize {
        if self.dx == 9 {
            pc::SAMPLER_STATE_DX9
        } else {
            pc::SAMPLER_STATE
        }
    }
    fn reg_table(&self, code: &[u8]) -> Res<Vec<u8>> {
        if self.dx == 9 {
            Ok(pc::resource_table_dx9(code))
        } else {
            pc::resource_table_dxbc(code)
        }
    }
    fn stored(&self, code: &[u8]) -> Vec<u8> {
        if self.dx == 9 {
            let mut v = vec![0u8];
            v.extend_from_slice(code);
            v
        } else {
            code.to_vec()
        }
    }
}

/// Dx9: the sampler records a translated pixel shader needs - the Xbox block's material samplers translated, and
/// for each engine texture it binds (its register table), the donor's own record for that engine texture moved to
/// this shader's register (the shadow map's point / clamp / flag-1 state, the reflection cube's).
fn dx9_records(src: &[u8], donor_ps_regs: &[u8], donor_block: &[u8], own_regs: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len());
    let mut have = HashSet::new();
    for r in src.as_chunks::<8>().0 {
        if r[0] < 16 {
            out.extend_from_slice(r);
            have.insert(r[0]);
        }
    }
    let donor_slot = |pid: u8| -> Option<u8> {
        let n = u32le(donor_ps_regs, 0) as usize;
        (0..n).find_map(|k| {
            let r = donor_ps_regs.get(4 + 4 * k..8 + 4 * k)?;
            (r[0] == pid).then_some(r[2])
        })
    };
    let ee = u32le(donor_block, 0x14) as usize;
    let nd = usize::from(donor_block.get(0x1e).copied().unwrap_or(0));
    let donor_rec = |slot: u8| -> Option<&[u8]> {
        (0..nd).find_map(|k| {
            let r = donor_block.get(ee + 8 * k..ee + 8 * k + 8)?;
            (r[0] == slot).then_some(r)
        })
    };
    let n = u32le(own_regs, 0) as usize;
    for k in 0..n {
        let Some(r) = own_regs.get(4 + 4 * k..8 + 4 * k) else {
            break;
        };
        let (pid, slot) = (r[0], r[2]);
        if have.contains(&slot) {
            continue;
        }
        if let Some(rec) = donor_slot(pid).and_then(donor_rec) {
            out.push(slot);
            out.extend_from_slice(rec.get(1..8).unwrap_or(&[0; 7]));
        }
    }
    out
}

/// One program to make: what [`commit`] writes.
struct Make<'p> {
    template: usize,
    source: usize,
    refs: [usize; 4],
    inputs: Vec<(u32, u32, u32, u32, bool)>,
    kind: u8,
    inst: bool,
    strip: bool,
    patch: bool,
    perm0: u8,
    key: Vec<u8>,
    pid: [u8; 16],
    tex: Vec<(u8, u8, Vec<u8>)>,
    recs: Vec<u8>,
    work: usize,
    vtail: Option<&'p [u8]>,
}

/// `w` with an alias for every PC entry of `db` the Xbox database names only in another case: the Xbox entry's GUID
/// under the PC spelling (BFBC1's weapons and Cobra: the PC entry lower-cases the material path or the mesh folder;
/// Frostbite resolves resource names without case). A lower name two Xbox entries share is left unaliased.
#[must_use]
pub fn case_aliases<'w>(w: &ShaderDb<'w>, db: &ShaderDb<'_>) -> ShaderDb<'w> {
    let exact: HashSet<&[u8]> = w.entries.iter().map(|e| &*e.name).collect();
    let mut by_low: HashMap<Vec<u8>, Option<&'w [u8]>> = HashMap::new();
    for e in &w.entries {
        by_low
            .entry(e.name.to_ascii_lowercase())
            .and_modify(|g| *g = None)
            .or_insert(Some(e.guid));
    }
    let mut out = w.clone();
    for e in &db.entries {
        if exact.contains(&*e.name) {
            continue;
        }
        if let Some(Some(g)) = by_low.get(&e.name.to_ascii_lowercase()) {
            out.entries.push(crate::shaderdb::Named {
                name: std::borrow::Cow::Owned(e.name.to_vec()),
                guid: g,
            });
        }
    }
    out
}

/// Translates `job`'s entries of `db` (PC) from `w` (the Xbox 360 database of the same level); see the module.
/// Entries the Xbox database names only in another case are translated from it ([`case_aliases`]).
///
/// # Errors
/// A record the plan cannot read, or the rebuilt database failing its checks.
pub fn translate_db<'a>(
    w: &ShaderDb<'_>,
    db: &mut ShaderDb<'a>,
    store: &dyn Store<'a>,
    job: &Job,
    tex: &dyn Textures,
) -> Res<Report> {
    let aliased = case_aliases(w, db);
    let w = &aliased;
    let dx = job.dx;
    let low = |v: &[String]| {
        v.iter()
            .map(|s| s.to_ascii_lowercase().into_bytes())
            .collect::<Vec<_>>()
    };
    let (pf, sf) = terrain_fragments(dx);
    let opts = plan::Options {
        dx,
        filters: low(&job.filters),
        exclude: low(&job.exclude),
        keep_donor: low(&job.keep_donor),
        only: job.only.clone(),
        dice_twins: HashSet::new(),
        bf_layouts: job.bf_layouts.clone(),
        strip_layout: STRIP_LAYOUT.to_vec(),
        patch_layouts: patch_layouts(dx).iter().map(|g| g.to_vec()).collect(),
        patches: PATCHES.as_bytes().to_vec(),
        terrain_fragments: (pf.as_bytes().to_vec(), sf.as_bytes().to_vec()),
        soldier: job.soldier,
        emitter_vtex_dice: job.emitter_vtex_dice,
        meshless: true,
        strict_meshless: job.strict,
    };
    let mut none = || Ok(HashMap::new());
    let todo = plan::plan(w, db, &opts, &mut none).map_err(|e| format!("plan: {e}"))?;
    let mut rep = Report {
        planned: todo.len(),
        ..Report::default()
    };
    let mut makes: Vec<(usize, Vec<Make<'_>>)> = Vec::new();
    let mut works: Vec<Work> = Vec::new();
    let mut work_ix: HashMap<String, usize> = HashMap::new();
    let mut ctx: Vec<(BTreeMap<String, (u8, [f32; 4])>, BTreeSet<String>, BTreeSet<String>)> = Vec::new();

    // the Xbox shaders the plan reads
    let mut want: BTreeSet<(bool, usize)> = BTreeSet::new();
    for e in &todo {
        for p in &e.programs {
            want.insert((false, p.refs[0] as usize));
            want.insert((true, p.refs[1] as usize));
        }
    }
    let trees = parse_trees(w, &want);
    let cutout_cache: std::cell::RefCell<HashMap<usize, bool>> = std::cell::RefCell::new(HashMap::new());

    for (ei, e) in todo.iter().enumerate() {
        let mut list = Vec::new();
        let mut err: Option<String> = None;
        let contract = if job.strict {
            engine_contract(db, &e.name, &e.programs)
        } else {
            HashSet::new()
        };
        for p in &e.programs {
            match plan_program(w, db, dx, p, tex, &trees, &cutout_cache, (job.strict, &contract)) {
                Ok((mut work, named, etex, vs_engine, mut mk)) => {
                    work.strict = job.strict || p.meshless;
                    let k = work_key(&work, &mk) + if work.strict { "|strict" } else { "" };
                    let wi = *work_ix.entry(k).or_insert_with(|| {
                        works.push(work);
                        ctx.push((named, etex, vs_engine));
                        works.len() - 1
                    });
                    mk.work = wi;
                    list.push(mk);
                }
                Err(x) => {
                    err = Some(x);
                    break;
                }
            }
            if let Err(f) = &p.fragment {
                err = Some(format!("{f:?}"));
                break;
            }
        }
        if err.is_none()
            && let Some(f) = &e.error
        {
            err = Some(format!("{f:?}"));
        }
        if let Some(x) = err {
            rep.failed.insert(latin(&e.name), x);
            continue;
        }
        makes.push((ei, list));
    }

    // translate and compile every distinct program on all cores
    let built: Vec<Res<Compiled>> = works
        .par_iter()
        .zip(ctx.par_iter())
        .map(|(it, (named, etex, vse))| build_work(dx, w, it, &trees, (named, etex, vse)))
        .collect();

    let empty_block = db
        .params
        .iter()
        .position(|p| p.len() == 32 && p.get(0x18) == Some(&0) && p.get(0x1b..0x1f) == Some(&[0, 0, 0, 0]))
        .ok_or("no empty parameter block in the PC database")?;
    let pg: HashMap<Vec<u8>, Vec<u16>> = db.groups.iter().map(|(g, v)| (g.to_vec(), v.clone())).collect();
    let replaced: BTreeSet<usize> = todo
        .iter()
        .filter_map(|e| pg.get(&e.guid))
        .flatten()
        .map(|&i| usize::from(i))
        .collect();
    let mut out = Out {
        param_ix: db.params.iter().enumerate().rev().map(|(i, p)| (*p, i)).collect(),
        regs_ix: db.regs.iter().enumerate().rev().map(|(i, p)| (*p, i)).collect(),
        prev: Prev::of(db, &replaced),
        db,
        store,
        empty_block,
        dx,
    };
    let mut drop: HashSet<usize> = HashSet::new();
    let mut new: Vec<(&'a [u8], &'a [u8])> = Vec::new();
    let mut vs_objs: HashMap<String, usize> = HashMap::new();
    let mut ps_objs: HashMap<String, usize> = HashMap::new();
    for (ei, list) in makes {
        let e = &todo[ei];
        match commit(&mut out, w, &list, &built, &mut vs_objs, &mut ps_objs, &mut rep) {
            Ok(recs) => {
                if let Some(g) = pg.get(&e.guid) {
                    // a meshless entry keeps its template's programs on the layouts it translated none for (the
                    // emitters' VTex programs with --emitter-vtex dice); every other entry is replaced whole
                    let meshless = e.programs.first().is_some_and(|p| p.meshless);
                    let made: HashSet<&[u8]> = e.programs.iter().map(|p| p.layout.as_slice()).collect();
                    drop.extend(g.iter().map(|&i| usize::from(i)).filter(|&i| {
                        !meshless
                            || out
                                .db
                                .keys
                                .get(i)
                                .and_then(|k| k.get(0x20..0x30))
                                .is_none_or(|l| made.contains(l))
                    }));
                }
                new.extend(recs);
                rep.translated += 1;
            }
            Err(x) => {
                rep.failed.insert(latin(&e.name), x);
            }
        }
    }
    finish(out.db, &drop, new)?;
    Ok(rep)
}

fn parse_trees(
    w: &ShaderDb<'_>,
    want: &BTreeSet<(bool, usize)>,
) -> HashMap<(bool, usize), Result<xenos::Shader, String>> {
    let items: Vec<(bool, usize)> = want.iter().copied().collect();
    items
        .par_iter()
        .map(|&(px, i)| {
            let code = if px { w.ps.get(i) } else { w.vs.get(i) }.map(|s| s.code);
            let t = code
                .ok_or_else(|| format!("XenosError: shader {i} past the section"))
                .and_then(|c| xenos::parse(c, Some(px)).map_err(|e| format!("XenosError: {e}")));
            ((px, i), t)
        })
        .collect()
}

/// Whether a source program's input on vertex stream `stream` is read per instance: stream 0 never; another stream
/// at the rate DICE's template program reads it, else per instance (Xenos instancing: undergrowth's instance rows).
/// A terrain patch reads every stream per vertex (RX-BC1-1): DICE's PC patch programs have no per-instance element
/// (2,484 patch program keys in the Dx11 databases of the 14 donor levels; the second mask atlas pair, `TEXCOORD2`
/// `R16G16B16A16_SNORM` on stream 2 at 0, is per vertex in the 422 that read it), so a patch whose template reads no stream 2
/// itself must not take the instancing default - D3D11 refused the input layout of every such draw.
fn per_instance(patch: bool, stream: u32, rates: &BTreeMap<u32, bool>) -> bool {
    stream > 0 && !patch && rates.get(&stream).copied().unwrap_or(true)
}

fn work_key(it: &Work, mk: &Make<'_>) -> String {
    let mut types: Vec<(i64, String)> = it.vs.vs_inputs.clone();
    types.sort();
    let mut samp: Vec<(i64, i64)> = it.ps.sampler_registers.iter().map(|(a, b)| (*a, *b)).collect();
    samp.sort_unstable();
    let mut derived = it.vs.derived_inputs.clone();
    derived.sort();
    format!(
        "{}|{}|{}|{:?}|{}|{}|{:?}|{:?}|{}|{}|{}|{}",
        it.bvs,
        it.bps,
        it.vs.instanced,
        mk.refs,
        mk.kind,
        it.dx9_patch,
        types,
        it.cutout,
        it.patch,
        it.strip,
        mk.tex.len(),
        samp.len()
    ) + &format!("{samp:?}")
        + &if derived.is_empty() {
            String::new()
        } else {
            format!("|{derived:?}")
        }
}

#[allow(clippy::type_complexity, clippy::too_many_lines)]
#[expect(
    clippy::too_many_arguments,
    reason = "internal program planner taking translation context"
)]
fn plan_program<'p>(
    w: &ShaderDb<'_>,
    db: &ShaderDb<'_>,
    dx: u32,
    p: &plan::Program,
    tex: &dyn Textures,
    trees: &HashMap<(bool, usize), Result<xenos::Shader, String>>,
    cutout_cache: &std::cell::RefCell<HashMap<usize, bool>>,
    (strict, contract): (bool, &HashSet<String>),
) -> Res<(
    Work,
    BTreeMap<String, (u8, [f32; 4])>,
    BTreeSet<String>,
    BTreeSet<String>,
    Make<'p>,
)> {
    let [bvs, bps, bb1, bb2] = p.refs.map(|x| x as usize);
    let sm3 = dx == 9;
    let block2 = w
        .params
        .get(bb2)
        .copied()
        .ok_or("IndexError: Xbox block past its section")?;
    let texl = pc::block_texture_list(block2);
    let (mut samp_map, mut samp_recs) = pc::source_samplers(block2, sm3);
    if !samp_map.is_empty() && texl.iter().any(|(r, _, _)| !samp_map.contains_key(&i64::from(*r))) {
        (samp_map, samp_recs) = (BTreeMap::new(), Vec::new());
    }
    let vsh = match trees.get(&(false, bvs)) {
        Some(Ok(t)) => t,
        Some(Err(e)) => return Err(e.clone()),
        None => return Err("vertex shader not parsed".into()),
    };
    // a source program reading another vertex stream itself (Xenos instancing: undergrowth's instance rows) takes
    // that stream at the rate DICE's template program reads it, and no instance matrix is made for it
    let own_streams = p.inputs.iter().any(|i| i.0 > 0);
    let rates: BTreeMap<u32, bool> = if own_streams {
        let tvs = refs(db, p.template)?[0];
        db.vs
            .get(tvs)
            .and_then(|s| plan::stream_rates(s.tail).ok())
            .unwrap_or_default()
    } else {
        BTreeMap::new()
    };
    let mut inputs: Vec<(u32, u32, u32, u32, bool)> = p
        .inputs
        .iter()
        .map(|&(s, o, f, u)| (s, o, f, u, per_instance(p.patch, s, &rates)))
        .collect();
    let types: Vec<(i64, String)> = inputs
        .iter()
        .map(|&(_, _, f, u, _)| (i64::from(u), pc::int_format(f).unwrap_or("float4").to_owned()))
        .collect();
    let src_prog = w
        .programs
        .get(p.source)
        .copied()
        .ok_or("IndexError: Xbox program past its section")?;
    let state = (u32be(src_prog, 16), u32be(src_prog, 20));
    let mut cutout = None;
    if state.0 & 0x10 != 0 && state.0 & 1 == 0 {
        let r = f64::from(state.1 & 0xff) / 255.0;
        cutout = Some(if r > 0.0 { r } else { 0.5 });
    } else if state.0 & 0x20 != 0 && state.0 & 1 == 0 {
        // alpha to coverage (state bit 0x20): the PC renderers test it at the half (RQ-DX9's d3d9 reference 127;
        // DICE's Dx10 / 11 shaders discard at 0.5) - DICE's Dx9 shaders carry no discard, so the template's code
        // alone left a Dx9 translation opaque (SC1b-2b: Fill_Tree's leaf cards)
        cutout = Some(0.5);
    } else {
        let tps = refs(db, p.template)?[1];
        let d = *cutout_cache
            .borrow_mut()
            .entry(tps)
            .or_insert_with(|| db.ps.get(tps).is_some_and(|s| plan::discards_code(s.code)));
        if d && !(p.strip || p.patch) {
            cutout = Some(0.5);
        }
    }
    let wvs = w.vs.get(bvs).ok_or("IndexError: Xbox VS past its section")?;
    let wps = w.ps.get(bps).ok_or("IndexError: Xbox PS past its section")?;
    let (named_vs, named_ps, named_info) = named_maps(
        w,
        [wvs.param as usize, bb1],
        [wps.param as usize, bb2],
        p.meshless && !strict,
        contract,
    );
    let engine: BTreeSet<String> = engine_textures(w, bb2)
        .into_iter()
        .map(|(n, _)| n)
        .filter(|n| pc::ENGINE_TEXTURES.contains(&n.as_str()))
        .collect();
    let vct: HashMap<String, i64> = vsh
        .constants()
        .iter()
        .filter(|c| c.regset.is("sampler"))
        .map(|c| (c.name.clone(), i64::from(c.reg)))
        .collect();
    let mut vs_fetch: HashMap<i64, i64> = HashMap::new();
    let mut vs_engine = BTreeSet::new();
    for b in [wvs.param as usize, bb1] {
        for (en, reg) in engine_textures(w, b) {
            if pc::ENGINE_TEXTURES.contains(&en.as_str())
                && let Some(&r) = vct.get(&format!("sampler_{en}"))
            {
                vs_fetch.insert(i64::from(reg), r);
                vs_engine.insert(en);
            }
        }
    }
    let mut ps_if = hlsl::Interface::new(
        vsh.header
            .interpolators
            .iter()
            .map(|i| i64::from(i.usage_index))
            .collect(),
    );
    ps_if.interpolators.sort_unstable();
    ps_if.vs_inputs = types;
    // the source's vertex elements the plan found no PC element for (a stream the engine does not feed: the plan
    // admits only those) read zero
    ps_if.absent_inputs = vsh
        .header
        .vertex_elements
        .iter()
        .map(|e| i64::from(e.usage_index))
        .filter(|u| !p.inputs.iter().any(|i| i64::from(i.3) == *u) && !p.derived.iter().any(|d| i64::from(d.0) == *u))
        .collect();
    // inputs made from others (a vertex re-laid in DICE's layout: plan::relaid_map)
    ps_if.derived_inputs = p
        .derived
        .iter()
        .map(|&(u, d)| {
            let e = match d {
                plan::Derived::Binormal { normal, tangent, position } => format!(
                    "float4(cross(float4(vin.t{tangent}).xyz, float4(vin.t{normal}).xyz) * float4(vin.t{position}).w, 1.0)"
                ),
                plan::Derived::PositionW1 => format!("float4(float4(vin.t{u}).xyz, 1.0)"),
            };
            (i64::from(u), e)
        })
        .collect();
    ps_if.instanced = p.instanced && !own_streams;
    ps_if.bones_as_world = p.kind == 9;
    for b in [bb1, bb2] {
        for c in block_constants(w.params.get(b).copied().unwrap_or_default(), true) {
            let vals: Vec<f64> = c.values.iter().map(|&x| f64::from(x)).collect();
            ps_if
                .material
                .entry(latin(c.name))
                .or_insert_with(|| vec![vals.clone()]);
            ps_if.material_regs.entry(i64::from(c.register)).or_insert(vals);
        }
    }
    for (reg, cube, tn) in &texl {
        let lowname = tn.to_ascii_lowercase();
        let hdr = tex.pc(&lowname);
        if hdr.is_some_and(|h| SINGLE_CHANNEL.contains(&h.format)) {
            ps_if.sampler_fix.insert(i64::from(*reg), "xxxw".into());
        } else if *cube == 0 && tex.raw_on_srgb(&lowname) {
            ps_if.sampler_fix.insert(i64::from(*reg), "xsrgb({})".into());
        }
        if sm3
            && *cube == 0
            && let Some(h) = hdr
        {
            ps_if
                .texture_dims
                .insert(i64::from(*reg), (h.width, h.height, h.mips.max(1)));
        }
    }
    ps_if.pc_shadow_atlas = true;
    ps_if.sampler_registers = samp_map.clone().into_iter().collect();
    let mut texl = texl;
    if sm3 && let Some(Ok(pst)) = trees.get(&(true, bps)) {
        let fit = sm3_registers(pst, &texl, &samp_recs)?;
        ps_if.sampler_registers = fit.map.clone().into_iter().collect();
        ps_if.fetch_registers.extend(fit.alias.clone());
        ps_if.fetch_override.extend(fit.cut.clone());
        sm3_remap(&mut texl, &mut samp_recs, &fit);
    }
    ps_if.named_vs = named_vs;
    ps_if.named_ps = named_ps;
    ps_if.sm3 = sm3;
    let mut vs_if = ps_if.clone();
    if !vs_fetch.is_empty() {
        vs_if.sampler_registers = vs_fetch.values().map(|&r| (r, 0)).collect();
        vs_if.fetch_registers = vs_fetch;
    }
    if p.instanced && !own_streams {
        // the instance rows as the layout holds them: float4 (DXGI 2) at 0 / 16 / 32, or a StreamInstancingHalf
        // layout's half4 (DXGI 10) at 0 / 8 / 16
        let rec = db
            .layouts
            .iter()
            .find(|r| r.get(..16) == Some(p.layout.as_slice()))
            .map(|r| &r[16..]);
        let half = plan::instancing_kind(rec).map_err(|e| format!("{e:?}"))? == 2;
        let (step, fmt) = if half { (8, 10) } else { (16, 2) };
        for (j, sem) in hlsl::INSTANCE_SEMANTICS.iter().enumerate() {
            inputs.push((1, step * j as u32, fmt, *sem, true));
        }
    }
    let work = Work {
        vs: vs_if,
        ps: ps_if,
        bvs,
        bps,
        patch: p.patch,
        strip: p.strip,
        cutout,
        dx9_patch: false,
        strict: false,
    };
    let mk = Make {
        template: p.template,
        source: p.source,
        refs: [bvs, bps, bb1, bb2],
        inputs,
        kind: p.kind,
        inst: p.instanced,
        strip: p.strip,
        patch: p.patch,
        perm0: p.perm.first().copied().unwrap_or(0),
        key: p.key.clone(),
        pid: p.pid,
        tex: texl,
        recs: samp_recs,
        work: 0,
        vtail: None,
    };
    Ok((work, named_info, engine, vs_engine, mk))
}

#[allow(clippy::too_many_lines)]
fn commit<'a>(
    out: &mut Out<'a, '_>,
    w: &ShaderDb<'_>,
    list: &[Make<'_>],
    built: &[Res<Compiled>],
    vs_objs: &mut HashMap<String, usize>,
    ps_objs: &mut HashMap<String, usize>,
    rep: &mut Report,
) -> Res<Vec<(&'a [u8], &'a [u8])>> {
    let rs = out.rec_size();
    // every program of the entry must have compiled, else the entry keeps its donor
    for m in list {
        if let Some(Err(e)) = built.get(m.work) {
            return Err(e.clone());
        }
    }
    let mut made: HashSet<[u8; 16]> = HashSet::new();
    let mut recs = Vec::new();
    for m in list {
        let Some(Ok(c)) = built.get(m.work) else {
            return Err("not compiled".into());
        };
        let [tvs, tps, _tb1, tb2] = refs(out.db, m.template)?;
        let tvs_param = out.db.vs.get(tvs).ok_or("template VS past its section")?.param as usize;
        let tps_s = out.db.ps.get(tps).ok_or("template PS past its section")?.clone();
        let tb2_block = *out.db.params.get(tb2).ok_or("template block past its section")?;
        let vk = format!(
            "{}|{}|{:?}|{}|{:?}|{:?}",
            m.refs[0], m.inst, m.inputs, m.kind, m.work, m.vtail
        );
        let vi = if let Some(&i) = vs_objs.get(&vk) {
            i
        } else {
            let vfirst = c.vfirst();
            let bt = pc::binding_table(
                &c.vconsts,
                vfirst.unwrap_or(c.vn),
                if matches!(m.kind, 1 | 4) { 3 } else { 1 },
            );
            let donor = *out
                .db
                .params
                .get(tvs_param)
                .ok_or("template VS block past its section")?;
            let vrec = (!c.vrec.is_empty() || m.strip || m.patch).then_some(c.vrec.as_slice());
            let own = pc::own_block(donor, c.vn, vrec, vfirst, &c.vetex, rs)?;
            let tail = if let Some(t) = m.vtail {
                t.to_vec()
            } else if out.dx == 9 {
                let els: Vec<(u16, u16, u8, u8)> = m
                    .inputs
                    .iter()
                    .map(|&(s, o, f, u, _)| (s as u16, o as u16, pc::d3d9_decl_type(f).unwrap_or(3), u as u8))
                    .collect();
                pc::dx9_decl(&els)
            } else {
                pc::dx11_layout(&c.vcode, &m.inputs)?
            };
            let code = out.stored(&c.vcode);
            let mut g = code.clone();
            g.extend_from_slice(&tail);
            let rt = out.reg_table(&c.vcode)?;
            let guid = md5(&g);
            let i = if let Some(i) = Out::reuse(&mut out.prev.vs, &shader_digest(&guid, &code, &tail, &own, &bt, &rt)) {
                i
            } else {
                let bi = out.binding(&bt);
                let pi = out.own_param(&own);
                let ri = out.regs(&rt);
                let sh = Shader {
                    guid: out.keep(&guid),
                    code: out.keep(&code),
                    param: pi as u32,
                    binding: bi as u32,
                    regs: ri as u32,
                    tail: out.keep(&tail),
                };
                out.db.vs.push(sh);
                out.db.vs.len() - 1
            };
            vs_objs.insert(vk, i);
            i
        };
        let rt_p = out.reg_table(&c.pcode)?;
        let src_recs: Vec<u8> = if out.dx == 9 && !m.recs.is_empty() {
            let donor_regs = out.db.regs.get(tps_s.regs as usize).copied().unwrap_or_default();
            dx9_records(&m.recs, donor_regs, tb2_block, &rt_p)
        } else {
            m.recs.clone()
        };
        if src_recs.is_empty() && !m.tex.is_empty() {
            rep.donor_samplers += 1;
        }
        let pk = format!("{}|{:?}", m.work, src_recs);
        let pi_s = if let Some(&i) = ps_objs.get(&pk) {
            i
        } else {
            let pfirst = c.pfirst();
            let bt = pc::binding_table(&c.pconsts, pfirst.unwrap_or(c.pn), 1);
            let donor = *out
                .db
                .params
                .get(tps_s.param as usize)
                .ok_or("template PS block past its section")?;
            let mut own = pc::own_block(donor, c.pn, None, pfirst, &[], rs)?;
            if !src_recs.is_empty() {
                own = pc::apply_sampler_block(&own, &src_recs, rs);
            }
            let code = out.stored(&c.pcode);
            let guid = md5(&code);
            let i = if let Some(i) = Out::reuse(&mut out.prev.ps, &shader_digest(&guid, &code, &[], &own, &bt, &rt_p)) {
                i
            } else {
                let bi = out.binding(&bt);
                let pi = out.own_param(&own);
                let ri = out.regs(&rt_p);
                let sh = Shader {
                    guid: out.keep(&guid),
                    code: out.keep(&code),
                    param: pi as u32,
                    binding: bi as u32,
                    regs: ri as u32,
                    tail: &[],
                };
                out.db.ps.push(sh);
                out.db.ps.len() - 1
            };
            ps_objs.insert(pk, i);
            i
        };
        let mut blk = if !m.tex.is_empty() || !c.prec.is_empty() || !c.etex.is_empty() || m.strip || m.patch {
            pc::program_block(tb2_block, &m.tex, c.pn, &c.prec, &c.etex, c.pfirst(), rs)?
        } else {
            tb2_block.to_vec()
        };
        if !src_recs.is_empty() {
            blk = pc::apply_sampler_block(&blk, &src_recs, rs);
        }
        let bi = out.param(&blk);
        if made.contains(&m.pid) {
            continue;
        }
        made.insert(m.pid);
        let mut rec = out
            .db
            .programs
            .get(m.template)
            .ok_or("template program past its section")?
            .to_vec();
        if m.perm0 == 0 || m.strip || m.patch {
            let sp = w.programs.get(m.source).copied().unwrap_or_default();
            rec[16..20].copy_from_slice(&u32be(sp, 16).to_le_bytes());
            rec[20..24].copy_from_slice(&u32be(sp, 20).to_le_bytes());
        }
        rec[..16].copy_from_slice(&m.pid);
        for (k, v) in [vi, pi_s, out.empty_block, bi].into_iter().enumerate() {
            rec[0x20 + 4 * k..0x24 + 4 * k].copy_from_slice(&(v as u32).to_le_bytes());
        }
        recs.push((out.keep(&rec), out.keep(&m.key)));
    }
    Ok(recs)
}

/// The programs re-sorted with the dropped ones out and the new ones in, the groups rebuilt, the checks run.
fn finish<'a>(db: &mut ShaderDb<'a>, drop: &HashSet<usize>, new: Vec<(&'a [u8], &'a [u8])>) -> Res<()> {
    let mut all: Vec<(&'a [u8], &'a [u8])> = db
        .programs
        .iter()
        .zip(&db.keys)
        .enumerate()
        .filter(|(i, _)| !drop.contains(i))
        .map(|(_, (p, k))| (*p, *k))
        .collect();
    all.extend(new);
    all.sort_by(|a, b| a.0.get(..16).cmp(&b.0.get(..16)));
    db.programs = all.iter().map(|r| r.0).collect();
    db.keys = all.iter().map(|r| r.1).collect();
    let mut by: HashMap<&[u8], Vec<u16>> = HashMap::new();
    for (i, k) in db.keys.iter().enumerate() {
        by.entry(k.get(..16).unwrap_or_default()).or_default().push(i as u16);
    }
    for g in &mut db.groups {
        g.1 = by.remove(g.0).unwrap_or_default();
    }
    if db.programs.len() > 0xffff {
        return Err(format!("{} programs: past the u16 group index", db.programs.len()));
    }
    let problems = crate::check(db);
    if !problems.is_empty() {
        return Err(format!(
            "check failed: {}",
            problems.iter().take(5).cloned().collect::<Vec<_>>().join("; ")
        ));
    }
    Ok(())
}

/// The program key byte of the point-light permutation (0 no light, 1 `pointLight0`), in BFBC2's keys and BF1943's
/// alike (as [`plan`] reads it).
const KEY_POINT_LIGHT: usize = 0x38;

/// DX9-EMIT: of BF1943's main programs of a patch entry, the one of the template program's point-light permutation
/// (key byte 0x38), `None` when BF1943 has none of it. DICE's Dx9 no-light patch programs bind no point light (the
/// engine ids 27 - 29); the renderer writes those from the draw's light list, which a no-light draw does not have:
/// 0x009AF940's `pointLightColor` case read through its null pointer (0x009AFB8D, BF1943 on Dx9).
fn patch_main(w: &ShaderDb<'_>, main: &[usize], template_key: &[u8]) -> Option<usize> {
    let want = *template_key.get(KEY_POINT_LIGHT)?;
    main.iter()
        .copied()
        .find(|&i| w.keys.get(i).and_then(|k| k.get(KEY_POINT_LIGHT)) == Some(&want))
}

/// Dx9 terrain patches (`translate_dx9_patches`): DICE's Dx9 patch programs (fragment `MainBuffer`, the height as
/// vertex stream 1) rebuilt with the Xbox patch shaders - one per template program, main pass from the Xbox main
/// program of the template's point-light permutation ([`patch_main`]; the first main program when BF1943 has none of
/// it), depth-only from its depth program; the vertex declaration the template's.
///
/// # Errors
/// As [`translate_db`].
#[allow(clippy::too_many_lines)]
pub fn translate_dx9_patches<'a>(
    w: &ShaderDb<'_>,
    db: &mut ShaderDb<'a>,
    store: &dyn Store<'a>,
    entries: &BTreeSet<Vec<u8>>,
    tex: &dyn Textures,
) -> Res<Report> {
    let mut rep = Report::default();
    let wnames: HashMap<&[u8], &[u8]> = w.entries.iter().map(|e| (&*e.name, e.guid)).collect();
    let wg: HashMap<&[u8], &[u16]> = w.groups.iter().map(|(g, v)| (*g, v.as_slice())).collect();
    let dnames: HashMap<Vec<u8>, Vec<u8>> = db.entries.iter().map(|e| (e.name.to_vec(), e.guid.to_vec())).collect();
    let pg: HashMap<Vec<u8>, Vec<u16>> = db.groups.iter().map(|(g, v)| (g.to_vec(), v.clone())).collect();
    let tails: Vec<&'a [u8]> = db.vs.iter().map(|s| s.tail).collect();
    let mut want = BTreeSet::new();
    let mut per: Vec<(Vec<u8>, Vec<u8>, Vec<(usize, usize)>)> = Vec::new();
    for en in entries {
        rep.planned += 1;
        let (Some(eg), Some(dg)) = (wnames.get(en.as_slice()), dnames.get(en)) else {
            continue;
        };
        let Some(dprogs) = pg.get(dg).filter(|v| !v.is_empty()) else {
            continue;
        };
        let wprogs = wg.get(eg).copied().unwrap_or_default();
        let pass = |i: u16| w.keys.get(usize::from(i)).and_then(|k| k.get(0x30)).copied();
        let main: Vec<usize> = wprogs
            .iter()
            .filter(|&&i| pass(i) == Some(0))
            .map(|&i| usize::from(i))
            .collect();
        let z: Vec<usize> = wprogs
            .iter()
            .filter(|&&i| pass(i) == Some(5))
            .map(|&i| usize::from(i))
            .collect();
        let Some(&m0) = main.first() else { continue };
        let mut items = Vec::new();
        for &ti in dprogs {
            let ti = usize::from(ti);
            let tkey = db.keys.get(ti).copied().unwrap_or_default();
            let tpass = tkey.get(0x30).copied().unwrap_or(0);
            let bi = if tpass == 5 {
                z.first().copied().unwrap_or(m0)
            } else {
                patch_main(w, &main, tkey).unwrap_or(m0)
            };
            let r = xrefs(w, bi);
            want.insert((false, r[0]));
            want.insert((true, r[1]));
            items.push((ti, bi));
        }
        per.push((en.clone(), dg.clone(), items));
    }
    let trees = parse_trees(w, &want);
    let mut works: Vec<Work> = Vec::new();
    let mut ctx = Vec::new();
    let mut work_ix: HashMap<String, usize> = HashMap::new();
    let mut makes: Vec<(Vec<u8>, Vec<u8>, Result<Vec<Make<'_>>, String>)> = Vec::new();
    for (en, dg, items) in &per {
        let mut list = Vec::new();
        let mut err = None;
        for &(ti, bi) in items {
            let [bvs, bps, bb1, bb2] = xrefs(w, bi);
            let Some(Ok(vsh)) = trees.get(&(false, bvs)) else {
                err = Some("XenosError: patch vertex shader".to_owned());
                break;
            };
            let block2 = w.params.get(bb2).copied().unwrap_or_default();
            let texl = pc::block_texture_list(block2);
            let (mut samp_map, mut samp_recs) = pc::source_samplers(block2, true);
            if !samp_map.is_empty() && texl.iter().any(|(r, _, _)| !samp_map.contains_key(&i64::from(*r))) {
                (samp_map, samp_recs) = (BTreeMap::new(), Vec::new());
            }
            let _ = samp_map;
            let wvs = w.vs.get(bvs).map_or(0, |s| s.param as usize);
            let wps = w.ps.get(bps).map_or(0, |s| s.param as usize);
            let (named_vs, named_ps, named_info) = named_maps(w, [wvs, bb1], [wps, bb2], false, &HashSet::new());
            let engine: BTreeSet<String> = engine_textures(w, bb2)
                .into_iter()
                .map(|(n, _)| n)
                .filter(|n| pc::ENGINE_TEXTURES.contains(&n.as_str()))
                .collect();
            let mut iface = hlsl::Interface::new(
                vsh.header
                    .interpolators
                    .iter()
                    .map(|i| i64::from(i.usage_index))
                    .collect(),
            );
            iface.interpolators.sort_unstable();
            let mut vin: BTreeMap<i64, String> = vsh
                .header
                .vertex_elements
                .iter()
                .map(|e| (i64::from(e.usage_index), "float4".to_owned()))
                .collect();
            vin.entry(0).or_insert_with(|| "float4".into());
            vin.entry(1).or_insert_with(|| "float4".into());
            iface.vs_inputs = vin.into_iter().collect();
            for b in [bb1, bb2] {
                for c in block_constants(w.params.get(b).copied().unwrap_or_default(), true) {
                    let vals: Vec<f64> = c.values.iter().map(|&x| f64::from(x)).collect();
                    iface
                        .material
                        .entry(latin(c.name))
                        .or_insert_with(|| vec![vals.clone()]);
                    iface.material_regs.entry(i64::from(c.register)).or_insert(vals);
                }
            }
            for (reg, cube, tn) in &texl {
                let lowname = tn.to_ascii_lowercase();
                let hdr = tex.pc(&lowname);
                if hdr.is_some_and(|h| SINGLE_CHANNEL.contains(&h.format)) {
                    iface.sampler_fix.insert(i64::from(*reg), "xxxw".into());
                } else if *cube == 0 && tex.raw_on_srgb(&lowname) {
                    iface.sampler_fix.insert(i64::from(*reg), "xsrgb({})".into());
                }
                if *cube == 0
                    && let Some(h) = hdr
                {
                    iface
                        .texture_dims
                        .insert(i64::from(*reg), (h.width, h.height, h.mips.max(1)));
                }
            }
            iface.pc_shadow_atlas = true;
            iface.named_vs = named_vs;
            iface.named_ps = named_ps;
            iface.sm3 = true;
            let mut texl = texl;
            if let Some(Ok(pst)) = trees.get(&(true, bps)) {
                match sm3_registers(pst, &texl, &samp_recs) {
                    Ok(fit) => {
                        iface.sampler_registers = fit.map.clone().into_iter().collect();
                        iface.fetch_registers.extend(fit.alias.clone());
                        iface.fetch_override.extend(fit.cut.clone());
                        sm3_remap(&mut texl, &mut samp_recs, &fit);
                    }
                    Err(e) => {
                        err = Some(e);
                        break;
                    }
                }
            }
            let mut viface = iface.clone();
            // the patch VS's height-map fetch constant -> its sampler register (as the object path's vs_fetch)
            let vct: HashMap<String, i64> = vsh
                .constants()
                .iter()
                .filter(|c| c.regset.is("sampler"))
                .map(|c| (c.name.clone(), i64::from(c.reg)))
                .collect();
            let mut vs_fetch: HashMap<i64, i64> = HashMap::new();
            for b in [wvs, bb1] {
                for (en, reg) in engine_textures(w, b) {
                    if pc::ENGINE_TEXTURES.contains(&en.as_str())
                        && let Some(&r) = vct.get(&format!("sampler_{en}"))
                    {
                        vs_fetch.insert(i64::from(reg), r);
                    }
                }
            }
            if !vs_fetch.is_empty() {
                viface.sampler_registers = vs_fetch.values().map(|&r| (r, 0)).collect();
                viface.fetch_registers = vs_fetch;
            }
            // DICE's Dx9 patches stream the height (v1.x, SHORT4N: h = v1.x * 0.5 + 0.5; SC1 disassembly of mp_012gr)
            viface.fetch_override.insert(
                "texture_heightmap".into(),
                "float4(vin.t1.x * 0.5 + 0.5, 0.0, 0.0, 0.0)".into(),
            );
            let tvs = match refs(db, ti) {
                Ok(r) => r[0],
                Err(e) => {
                    err = Some(e);
                    break;
                }
            };
            let tail = tails.get(tvs).copied();
            let work = Work {
                vs: viface,
                ps: iface,
                bvs,
                bps,
                patch: true,
                strip: false,
                cutout: None,
                dx9_patch: true,
                strict: false,
            };
            let mk = Make {
                template: ti,
                source: bi,
                refs: [bvs, bps, bb1, bb2],
                inputs: Vec::new(),
                kind: 0,
                inst: false,
                strip: false,
                patch: true,
                perm0: 0,
                key: db.keys.get(ti).map_or_default(|k| k.to_vec()),
                pid: {
                    let mut v = b"sc1_dx9_patch:".to_vec();
                    v.extend_from_slice(en);
                    v.extend_from_slice(db.keys.get(ti).copied().unwrap_or_default());
                    md5(&v)
                },
                tex: texl,
                recs: samp_recs,
                work: 0,
                vtail: tail,
            };
            let k = work_key(&work, &mk) + &format!("{tail:?}");
            let wi = *work_ix.entry(k).or_insert_with(|| {
                works.push(work);
                ctx.push((named_info, engine, BTreeSet::new()));
                works.len() - 1
            });
            list.push(Make { work: wi, ..mk });
        }
        makes.push((en.clone(), dg.clone(), err.map_or(Ok(list), Err)));
    }
    let built: Vec<Res<Compiled>> = works
        .par_iter()
        .zip(ctx.par_iter())
        .map(|(it, (named, etex, vse))| build_work(9, w, it, &trees, (named, etex, vse)))
        .collect();
    let empty_block = db
        .params
        .iter()
        .position(|p| p.len() == 32 && p.get(0x18) == Some(&0) && p.get(0x1b..0x1f) == Some(&[0, 0, 0, 0]))
        .ok_or("no empty parameter block in the PC database")?;
    let mut out = Out {
        param_ix: db.params.iter().enumerate().rev().map(|(i, p)| (*p, i)).collect(),
        regs_ix: db.regs.iter().enumerate().rev().map(|(i, p)| (*p, i)).collect(),
        db,
        store,
        empty_block,
        dx: 9,
        prev: Prev::default(),
    };
    let mut drop = HashSet::new();
    let mut new = Vec::new();
    let (mut vs_objs, mut ps_objs) = (HashMap::new(), HashMap::new());
    for (en, dg, list) in makes {
        let r = list.and_then(|l| commit(&mut out, w, &l, &built, &mut vs_objs, &mut ps_objs, &mut rep));
        match r {
            Ok(recs) => {
                if let Some(g) = pg.get(&dg) {
                    drop.extend(g.iter().map(|&i| usize::from(i)));
                }
                new.extend(recs);
                rep.translated += 1;
            }
            Err(x) => {
                rep.failed.insert(latin(&en), x);
            }
        }
    }
    finish(out.db, &drop, new)?;
    Ok(rep)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "the tests' own fixtures")]
mod sc1b_tests {
    use std::borrow::Cow;

    use super::*;
    use crate::shaderdb::Named;

    fn named(n: &str, g: u8) -> Named<'static> {
        Named {
            name: Cow::Owned(n.as_bytes().to_vec()),
            guid: Box::leak(Box::new([g; 16])),
        }
    }

    #[test]
    fn a_pc_name_in_another_case_reads_the_xbox_entry() {
        let w = ShaderDb {
            entries: vec![
                named("M/Objects/W/Shaders/BrushedMetal", 1),
                named("A/x", 2),
                named("A/X", 3),
            ],
            ..ShaderDb::default()
        };
        let db = ShaderDb {
            entries: vec![
                named("M/objects/w/shaders/brushedmetal", 9),
                named("a/x", 8),
                named("A/x", 7),
            ],
            ..ShaderDb::default()
        };
        let a = case_aliases(&w, &db);
        let find = |n: &str| a.entries.iter().find(|e| &*e.name == n.as_bytes()).map(|e| e.guid[0]);
        // aliased to the one Xbox spelling
        assert_eq!(find("M/objects/w/shaders/brushedmetal"), Some(1));
        // a lower name two Xbox entries share stays unaliased; an exact name is not doubled
        assert_eq!(find("a/x"), None);
        assert_eq!(a.entries.iter().filter(|e| &*e.name == b"A/x").count(), 1);
    }

    #[test]
    fn normal_maps_by_name() {
        assert!(is_normal_map(b"Textures/Terrain/Mud/Mud_01_N"));
        assert!(is_normal_map(b"textures/terrain/rock/rock_02_n"));
        assert!(is_normal_map(b"textures/terrain/rock/rock_02_bump"));
        assert!(is_normal_map(b"textures/terrain/rock/rock_02_ddn.res"));
        assert!(is_normal_map(b"textures/terrain/rock/rock_02_nm"));
        assert!(!is_normal_map(b"Textures/Terrain/Rock/Rock_06_C"));
        assert!(!is_normal_map(b"Terrains/MP_Harbour/Textures/Harbour_Intencity_RG"));
    }

    #[test]
    #[allow(clippy::expect_used)]
    fn scr9_four_tier_sampler_reduction_ladder_stops_at_16() {
        // Tier 1: lossless dedup aliases duplicate texture + compatible state without cutting any normal map
        let mut decl = BTreeMap::new();
        let mut live = BTreeSet::new();
        let mut texl = Vec::new();
        let mut recs = Vec::new();
        for r in 0..17u8 {
            decl.insert(i64::from(r), format!("sampler_t{r}"));
            live.insert(i64::from(r));
            let path = if r == 16 || r == 2 {
                b"Textures/Terrain/Mud/Mud_01_C".to_vec()
            } else {
                format!("Textures/Terrain/Layer_{r}_C").into_bytes()
            };
            texl.push((r, 0, path));
            recs.extend_from_slice(&[r, 1, 2, 3, 4, 5, 6, 7]);
        }
        let fit1 = sm3_plan_with_states(&decl, &live, &texl, &recs).expect("tier 1 dedup fits");
        assert_eq!(fit1.alias.get(&16), Some(&2));
        assert!(fit1.cut.is_empty(), "lossless dedup should not cut any texture");

        // Tiers 2 -> 3 -> 4: 19 unique textures (1 mask + 1 primary normal + 1 secondary normal + 1 detail + 15 diffuse layers)
        let mut decl2 = BTreeMap::new();
        let mut live2 = BTreeSet::new();
        let mut texl2 = Vec::new();
        let names: Vec<Vec<u8>> = vec![
            b"Terrains/X/Mask_Atlas".to_vec(),
            b"Terrains/X/Height_Map".to_vec(),
            b"Textures/Terrain/L0_C".to_vec(),
            b"Textures/Terrain/L1_C".to_vec(),
            b"Textures/Terrain/L0_N".to_vec(),
            b"Textures/Terrain/L1_bump".to_vec(),
            b"Textures/Terrain/Micro_detail".to_vec(),
            b"Textures/Terrain/L2_C".to_vec(),
            b"Textures/Terrain/L3_C".to_vec(),
            b"Textures/Terrain/L4_C".to_vec(),
            b"Textures/Terrain/L5_C".to_vec(),
            b"Textures/Terrain/L6_C".to_vec(),
            b"Textures/Terrain/L7_C".to_vec(),
            b"Textures/Terrain/L8_C".to_vec(),
            b"Textures/Terrain/L9_C".to_vec(),
            b"Textures/Terrain/L10_C".to_vec(),
            b"Textures/Terrain/L11_C".to_vec(),
            b"Textures/Terrain/L12_C".to_vec(),
            b"Textures/Terrain/L13_C".to_vec(),
        ];
        for (i, n) in names.into_iter().enumerate() {
            let r = i as u8;
            decl2.insert(i64::from(r), format!("sampler_t{r}"));
            live2.insert(i64::from(r));
            texl2.push((r, 0, n));
        }
        let fit2 = sm3_plan(&decl2, &live2, &texl2).expect("tiers 2-4 fit 19 -> 16");
        // Secondary normal (r=5), detail (r=6), and highest-register diffuse layer (r=18) cut; mask/height/primary layers kept
        assert_eq!(fit2.cut_regs.len(), 3);
        assert!(fit2.cut_regs.contains(&5));
        assert!(fit2.cut_regs.contains(&6));
        assert!(fit2.cut_regs.contains(&18));
        assert!(!fit2.cut_regs.contains(&0));
        assert!(!fit2.cut_regs.contains(&1));
        assert!(!fit2.cut_regs.contains(&2));
        assert!(!fit2.cut_regs.contains(&3));
        assert!(!fit2.cut_regs.contains(&4));
    }

    #[test]
    fn sm3_sampler_map_remaps_live_tfetch_above_s15_without_x4509() {
        // 20 constant-table samplers declared (s0..s19), but only 4 live tfetch samplers including s17 & s19.
        let declared: BTreeMap<i64, String> = (0..20i64).map(|r| (r, format!("sampler_t{r}"))).collect();
        let fetched = BTreeSet::from([0, 5, 17, 19]);

        let fit = sm3_plan(&declared, &fetched, &[]).unwrap();
        assert_eq!(fit.map.get(&0), Some(&0));
        assert_eq!(fit.map.get(&5), Some(&5));
        assert!(fit.map.get(&17).is_some_and(|&r| r < 16 && r != 0 && r != 5));
        assert!(fit.map.get(&19).is_some_and(|&r| r < 16 && r != 0 && r != 5));
        assert_ne!(fit.map.get(&17), fit.map.get(&19));

        // 18 live fetched samplers with 3 normal maps -> keeps lowest normal map (s10), cuts s16 & s17
        let fetched_over: BTreeSet<i64> = (0..18i64).collect();
        let texl = vec![
            (10u8, 0u8, b"Textures/Terrain/Mud_N".to_vec()),
            (16u8, 0u8, b"Textures/Terrain/Rock_N".to_vec()),
            (17u8, 0u8, b"Textures/Terrain/Sand_normal".to_vec()),
        ];
        let fit2 = sm3_plan(&declared, &fetched_over, &texl).unwrap();
        assert!(fit2.cut_regs.contains(&16));
        assert!(fit2.cut_regs.contains(&17));
        assert!(!fit2.cut_regs.contains(&10));
        assert!(fit2.map.values().all(|&r| r < 16));
    }

    #[test]
    fn scr3_identifies_billboard_and_impostor_entries() {
        assert!(plan::is_billboard_entry(
            b"Objects/Vegetation/Palm/Palm_Billboard_Shader"
        ));
        assert!(plan::is_billboard_entry(b"Systems/Overgrowth/DefaultBillboardShader"));
        assert!(plan::is_billboard_entry(b"Objects/Trees/Pine_Impostor"));
        assert!(!plan::is_billboard_entry(b"Objects/Props/Crate/Crate_Shader"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ONS-RESTORE-MERGE: the replaced programs' shaders pool by content (code, tail and the bytes of their blocks,
    /// not the indices), lowest index first, each taken once; a shader only other programs use is not in the pool.
    #[test]
    fn replaced_shaders_are_reused_by_content_once_each() {
        let prog = |vs: u32, ps: u32| -> &'static [u8] {
            let mut r = vec![0u8; 0x30];
            r[0x20..0x24].copy_from_slice(&vs.to_le_bytes());
            r[0x24..0x28].copy_from_slice(&ps.to_le_bytes());
            Box::leak(r.into_boxed_slice())
        };
        let sh = |code: &'static [u8], param: u32| Shader {
            guid: b"0123456789abcdef",
            code,
            param,
            binding: 0,
            regs: 0,
            tail: b"",
        };
        // params 0 and 1 hold the same bytes: shaders 0 and 1 have the same content, shader 2 other code, shader 3
        // another block
        let db = ShaderDb {
            params: vec![b"blockA", b"blockA", b"blockB"],
            bindings: vec![b"bind"],
            regs: vec![b"regs"],
            vs: vec![sh(b"code", 0), sh(b"code", 1), sh(b"other", 0), sh(b"code", 2)],
            ps: vec![sh(b"pix", 0)],
            programs: vec![prog(1, 0), prog(0, 0), prog(3, 0), prog(2, 0)],
            ..ShaderDb::default()
        };
        let mut prev = Prev::of(&db, &[0, 1, 2].into_iter().collect());
        let d = |code: &[u8], param: &[u8]| shader_digest(b"0123456789abcdef", code, b"", param, b"bind", b"regs");
        assert_eq!(Out::reuse(&mut prev.vs, &d(b"code", b"blockA")), Some(0));
        assert_eq!(Out::reuse(&mut prev.vs, &d(b"code", b"blockA")), Some(1));
        assert_eq!(Out::reuse(&mut prev.vs, &d(b"code", b"blockA")), None);
        assert_eq!(Out::reuse(&mut prev.vs, &d(b"code", b"blockB")), Some(3));
        // shader 2 belongs to program 3 only, which is not replaced
        assert_eq!(Out::reuse(&mut prev.vs, &d(b"other", b"blockA")), None);
        assert_eq!(Out::reuse(&mut prev.ps, &d(b"pix", b"blockA")), Some(0));
        // a length prefix keeps the fields apart
        assert_ne!(d(b"codeb", b"lockA"), d(b"code", b"blockA"));
    }

    /// DX9-EMIT: a Dx9 patch template program takes BF1943's main program of its own point-light permutation (key
    /// byte 0x38), wherever it is among the entry's programs; none of it -> `None` (the caller's first main program).
    #[test]
    fn dx9_emit_patch_main_follows_the_point_light_permutation() {
        let key = |pl: u8| -> &'static [u8] {
            let mut k = vec![0u8; crate::shaderdb::KEY_SIZE_117];
            k[KEY_POINT_LIGHT] = pl;
            Box::leak(k.into_boxed_slice())
        };
        let w = ShaderDb {
            big_endian: true,
            version: 117,
            keys: vec![key(1), key(0), key(0)],
            ..ShaderDb::default()
        };
        let mut t = vec![0u8; crate::shaderdb::KEY_SIZE];
        assert_eq!(patch_main(&w, &[0, 1], &t), Some(1));
        t[KEY_POINT_LIGHT] = 1;
        assert_eq!(patch_main(&w, &[0, 1], &t), Some(0));
        assert_eq!(patch_main(&w, &[1, 2], &t), None);
        assert_eq!(patch_main(&w, &[0, 1], &t[..KEY_POINT_LIGHT]), None);
    }

    /// RX-BC1-1: a patch's stream 2 (`TEXCOORD2`, the second mask atlas pair) is per vertex even when its template
    /// reads no stream 2; another program's undeclared stream keeps the instancing default, a declared one its rate.
    #[test]
    fn rx_bc1_1_patch_streams_are_per_vertex() {
        let none = BTreeMap::new();
        assert!(!per_instance(true, 2, &none));
        assert!(!per_instance(true, 1, &none));
        assert!(!per_instance(false, 0, &none));
        assert!(per_instance(false, 1, &none));
        let rates = BTreeMap::from([(1, false), (2, true)]);
        assert!(!per_instance(false, 1, &rates));
        assert!(per_instance(false, 2, &rates));
        assert!(!per_instance(true, 2, &rates));
    }

    /// An Xbox (big-endian) parameter block of named constants `(name, register, values)`.
    fn xbox_block(consts: &[(&str, u8, [f32; 4])]) -> &'static [u8] {
        let mut b = vec![0u8; 0x20];
        for (n, reg, vals) in consts {
            let mut rec = n.as_bytes().to_vec();
            rec.resize(0x24, 0);
            rec.extend([*reg, 4, 0, 0]);
            for v in vals {
                rec.extend(v.to_be_bytes());
            }
            b.extend(rec);
        }
        let size = u32::try_from(b.len()).unwrap_or_default();
        let end = 0x20 + 0x38 * u32::try_from(consts.len()).unwrap_or_default();
        b[..4].copy_from_slice(&size.to_be_bytes());
        b[12..16].copy_from_slice(&0x20u32.to_be_bytes());
        b[16..20].copy_from_slice(&end.to_be_bytes());
        b[0x1c] = u8::try_from(consts.len()).unwrap_or_default();
        Box::leak(b.into_boxed_slice())
    }

    /// RX-BF43-2: under the strict system check, a BF1943 block constant left at 0 counts as engine-written when the
    /// entry's contract names it; one BF1943 gives a value, or the contract does not name, does not.
    #[test]
    fn rx_bf43_2_contract_names_are_engine_written_at_zero() {
        let blk = xbox_block(&[
            ("g_alphaLevels", 10, [0.0; 4]),
            ("g_material", 11, [0.0; 4]),
            ("g_valued", 12, [1.0, 0.0, 0.0, 0.0]),
            ("fadeParams", 13, [0.0; 4]),
        ]);
        assert_eq!(block_constants(blk, true).len(), 4);
        let w = ShaderDb {
            params: vec![blk],
            ..ShaderDb::default()
        };
        let contract: HashSet<String> = ["g_alphaLevels", "g_valued"].iter().map(|s| (*s).to_owned()).collect();
        let (vs, ps, info) = named_maps(&w, [0, 9], [9, 9], false, &contract);
        assert_eq!(vs.get(&10).map(String::as_str), Some("g_alphaLevels"));
        assert_eq!(vs.get(&13).map(String::as_str), Some("fadeParams"));
        assert!(!vs.contains_key(&11) && !vs.contains_key(&12));
        assert!(ps.is_empty());
        assert!(info.contains_key("g_alphaLevels"));
        let (vs, ..) = named_maps(&w, [0, 9], [9, 9], false, &HashSet::new());
        assert!(!vs.contains_key(&10));
        // the weather renderer's table counts for the sky surface entries only
        let db = ShaderDb::default();
        let sky = engine_contract(&db, b"Systems/Weather/Shaders/Surface/EnvironmentMain", &[]);
        assert!(sky.contains("g_alphaLevels") && sky.contains("g_zFadeParams"));
        assert!(engine_contract(&db, b"Systems/Emitter/Shaders/Simple", &[]).is_empty());
    }

    /// RX-BF43-2: the X4579 retry rewrites both SM3 reciprocal helpers, and only once.
    #[test]
    fn rx_bf43_2_sm3_divisors_are_guarded_once() {
        let h = hlsl::sm3_helpers();
        let g = sm3_guard_divisors(&h).unwrap_or_default();
        assert!(g.contains("1.0 / (a == 0.0 ? 1.0 : a)") && g.contains("rsqrt(a == 0.0 ? 1.0 : a)"));
        assert!(sm3_guard_divisors(&g).is_none());
    }

    /// RX-BC1-7: past the guarded divisors, an X4579 shader takes the smaller stand-in everywhere it names one;
    /// 2^100 itself, and a product of it with a factor below 2^27 still fits a float.
    #[test]
    fn rx_bc1_7_foldable_infinity_replaces_every_stand_in() {
        let h = sm3_guard_divisors(&hlsl::sm3_helpers()).unwrap_or_default();
        let f = sm3_foldable_infinity(&h).unwrap_or_default();
        assert!(!f.contains(hlsl::FLT_MAX) && f.contains(SM3_INFINITY_FOLDABLE));
        assert!(sm3_foldable_infinity(&f).is_none());
        let v: f32 = SM3_INFINITY_FOLDABLE.parse().unwrap_or_default();
        assert!((f64::from(v) - 2f64.powi(100)).abs() < 1e20 && (v * 1.3e8).is_finite());
    }
}
