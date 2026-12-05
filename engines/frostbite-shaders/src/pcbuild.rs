//! The PC side of a translated shader (`bfbc2-shader-tools/pcbuild.py`): reading back a compiled shader's constants
//! and resources (D3D9 `CTAB`, DXBC `RDEF`), and building what BFBC2's shader database stores beside the code - the
//! binding table (section 2), the register table (section 3), the Dx9 vertex declaration / Dx10-11 input
//! description (section 4 tail) and parameter blocks (section 1). Formats: `spec/formats/shaderdb.md` (SHDB-PB-1,
//! SHDB-BIND-1, SHDB-REG-1, SHDB-SH-2); the engine ids: `spec/transforms/shaders.md` XSH-BIND-1.

use crate::d3dc;
use crate::shaderdb::query::{TEXTURE_FIELD, TEXTURE_RECORD, block_textures};

/// `(name, register, register count)` of a compiled shader's float constants (`pcbuild.Consts`).
pub type Consts = Vec<(String, u32, u32)>;
/// A named block constant: (name, register, components used, value) (`pcbuild.Named`).
pub type NamedConst = (String, u32, u8, [f32; 4]);

/// `ENGINE`: engine parameter name -> id (every BFBC2 Dx9 database's binding tables against its constant tables).
#[must_use]
pub fn engine_id(name: &str) -> Option<u8> {
    Some(match name {
        "viewMatrix" => 0,
        "viewProjMatrix" => 2,
        "worldViewProjMatrix" => 6,
        "worldMatrix" => 8,
        "viewportZMinMax" => 22,
        "boneMatrices" | "boneVectors" => 23,
        "cameraPos" => 24,
        "time" => 25,
        "invScreenSize" => 26,
        "pointLightPos" => 27,
        "pointLightColor" => 28,
        "pointLightRadius" => 29,
        "outdoorLightDir" => 30,
        "outdoorLightHemisphereDir" => 31,
        "outdoorLightKeyColor" => 32,
        "outdoorLightKeySpecularColorAndHemisphereVisibility" => 33,
        "outdoorLightTopColor" => 34,
        "outdoorLightBottomColor" => 35,
        "outdoorLightShadowTransform" => 36,
        "outdoorLightShadowmapSizeAndInvSize" => 37,
        "transparentStartAndEndAndClamp" => 45,
        _ => return None,
    })
}

const INDEXED: [&str; 4] = [
    "pointLightPos",
    "pointLightColor",
    "pointLightRadius",
    "outdoorLightShadowTransform",
];

/// `ENGINE_NAMED`: block constants the engine writes by name at draw time (the terrain's; XSH-BIND-2).
pub const ENGINE_NAMED: [&str; 13] = [
    "heightmapScaleAndOffsetXZ",
    "heightmapDecalOffsetY",
    "heightmapPixelSizeAndAspect",
    "heightmapTexCoordScaleAndOffset",
    "heightmapWorldScaleY",
    "heightmapWorldOffsetXZ",
    "heightmapWorldScaleXZ",
    "dynamicMaskAtlasOffset",
    "dynamicMaskAtlasParams",
    "dynamicMaskTileBorderParams",
    "posScale",
    "posOffset",
    "posScaleAndOffsetXZ",
];

/// Block constants BFBC2's PC renderer writes by name for its systems' shaders (SC1b-2b, the engine contract; the
/// writers' addresses in BFBC2Game.exe): the overgrowth billboards (0x00C2C420: `fadeParams`, `parentCameraPos`,
/// `cameraDir`, `lodScale`, `billboardShadowOffset`, `billboardClipV`, `windDirAndPower`, `ttime`, `sunDir`,
/// `LodIndex`), the soot charts (0x00C3D050 / 0x00C40A20: `chartCount`, `chartOffset`, `fadeFactor`) and the
/// terrain decal masks' `z` (`DynamicDecalMask`, loaded by 0x00A29700, and `NullUgMask`: DICE's PC blocks name it, so
/// ours gets what DICE's own shader gets), and the material-mask overlays' world transform rows (RX-BC1-7:
/// `worldTrans1` - `worldTrans3`, resolved with `fadeFactor` by 0x00C3D2A0; DICE's PC `MatMask` programs name them in
/// their vertex block at 0 and read them as `constants[1..3]`, as BFBC1's console programs do). They count
/// only where the source's block leaves the constant at 0 (the placeholder the engine fills; a material that sets a
/// value keeps it), and each is
/// checked against DICE's own PC block of the same entry, which names the same constants.
pub const ENGINE_NAMED_SYSTEMS: [&str; 17] = [
    "fadeParams",
    "parentCameraPos",
    "cameraDir",
    "lodScale",
    "billboardShadowOffset",
    "billboardClipV",
    "windDirAndPower",
    "ttime",
    "sunDir",
    "LodIndex",
    "chartCount",
    "chartOffset",
    "fadeFactor",
    "z",
    "worldTrans1",
    "worldTrans2",
    "worldTrans3",
];

/// Block constants BFBC2's PC weather renderer writes by name (RX-BF43-2): the sky surface programs'
/// (`Systems/Weather/Shaders/Surface/Environment*`) parameter table built at 0x00BE33C0 (each name resolved to a
/// parameter handle, slot by slot) and written each frame through 0x005BB850 by 0x00BDDA10. DICE's own PC programs
/// read only the panoramic sky's part of it; the volumetric clouds' (`g_uv01Offset` .. `g_minSamplesAndMore`,
/// `g_zFadeParams`), which BF1943's console programs read, are registered and written all the same.
pub const ENGINE_NAMED_WEATHER: [&str; 36] = [
    "g_mainPassAndMore",
    "g_sunColorAndGain",
    "g_horizontalGainAndMore",
    "g_muAndSigma",
    "g_horizontalCoefficientsR",
    "g_horizontalCoefficientsG",
    "g_horizontalCoefficientsB",
    "g_haloColorAndHaloBleedGain",
    "g_haloBleedPowerAndMore",
    "g_hazeColorAndHazeFadeMin",
    "g_sunDirectionAndHazeFadeMax",
    "g_uv01Offset",
    "g_uv23Offset",
    "g_uv01Tiling",
    "g_uv23Tiling",
    "g_invVolTextureSizeAndScale",
    "g_ambientColorDenseAndGlowSize",
    "g_ambientColorThin",
    "g_shadingConstants",
    "g_alphaLevels",
    "g_gradient",
    "g_minSamplesAndMore",
    "g_panoramicUVRanges",
    "g_tileFactor",
    "g_additiveThreshhold",
    "g_panoramicTransparency",
    "g_panoramicRotation",
    "g_viewDistance",
    "g_zFadeParams",
    "g_screenSizeInv",
    "g_cloudMasks",
    "g_depthFactors",
    "g_fogMultiplierAndExponent",
    "g_fogSegments",
    "g_fogKs",
    "g_fogMs",
];

/// `ENGINE_TEXTURES`: textures a block names by parameter (the terrain's height map and mask atlases).
pub const ENGINE_TEXTURES: [&str; 4] = [
    "heightmap",
    "dynamicMaskTileMap",
    "dynamicMaskIndirectionMap",
    "maskTileMap",
];

/// `DXGI`: BFBC2 layout element format (section 7) -> `DXGI_FORMAT`.
#[must_use]
pub const fn dxgi(f: u8) -> Option<u32> {
    Some(match f {
        1 => 41,
        2 => 16,
        3 => 6,
        4 => 2,
        5 => 54,
        6 => 34,
        7 | 8 => 10,
        12 => 30,
        15 => 38,
        19 => 37,
        21 => 13,
        _ => return None,
    })
}

/// `INT_FORMATS`: DXGI formats declared as integer vertex inputs.
#[must_use]
pub const fn int_format(f: u32) -> Option<&'static str> {
    match f {
        30 => Some("uint4"),
        38 => Some("int4"),
        _ => None,
    }
}

/// DXGI vertex format -> `D3DDECLTYPE`, checked against every DICE Dx9 declaration of `mp_012gr` (SC1 audit:
/// FLOAT1..4 0-3, UBYTE4 5, SHORT2 6, UBYTE4N 8, SHORT2N 9, SHORT4N 10, `FLOAT16_2` 15, `FLOAT16_4` 16).
#[must_use]
pub const fn d3d9_decl_type(dxgi: u32) -> Option<u8> {
    Some(match dxgi {
        41 => 0,
        16 => 1,
        6 => 2,
        2 => 3,
        30 => 5,
        38 => 6,
        28 => 8,
        37 => 9,
        13 => 10,
        54 | 34 => 15,
        10 => 16,
        _ => return None,
    })
}

/// `name_hash`: Adler-32 of the lower-case name (SHDB-PB-2).
#[must_use]
pub fn name_hash(name: &str) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for c in name.bytes() {
        a = (a + u32::from(c.to_ascii_lowercase())) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

/// `engine_param`: (id, index) of an engine constant name, or `None` (a material constant).
#[must_use]
pub fn engine_param(name: &str) -> Option<(u8, u8)> {
    if !INDEXED.contains(&name)
        && let Some(id) = engine_id(name)
    {
        return Some((id, 0xff));
    }
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
    if base != name && INDEXED.contains(&base) {
        let idx: u8 = name.get(base.len()..)?.parse().ok()?;
        return Some((engine_id(base)?, idx));
    }
    None
}

fn u32le(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*b.get(o..o + 4)?.first_chunk::<4>()?))
}

fn u16le(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*b.get(o..o + 2)?.first_chunk::<2>()?))
}

fn cstr(b: &[u8], o: usize) -> Option<String> {
    let rest = b.get(o..)?;
    let n = rest.iter().position(|&c| c == 0)?;
    Some(String::from_utf8_lossy(rest.get(..n)?).into_owned())
}

/// A D3D9 constant table register set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegSet {
    /// `bool`.
    Bool,
    /// `int4`.
    Int4,
    /// `float4`.
    Float4,
    /// `sampler`.
    Sampler,
}

/// `ctab9(code)`: a D3D9 shader's constant table, `(name, register set, register, count)`.
#[must_use]
pub fn ctab9(code: &[u8]) -> Vec<(String, RegSet, u32, u32)> {
    let mut o = 4;
    while let Some(tok) = u32le(code, o) {
        if tok & 0xffff != 0xfffe {
            break;
        }
        let n = (tok >> 16) as usize;
        if code.get(o + 4..o + 8) == Some(b"CTAB") {
            let base = o + 8;
            let (Some(nconst), Some(cinfo)) = (u32le(code, base + 12), u32le(code, base + 16)) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for i in 0..nconst as usize {
                let r = base + cinfo as usize + 20 * i;
                let (Some(name), Some(rs), Some(ri), Some(rc)) = (
                    u32le(code, r),
                    u16le(code, r + 4),
                    u16le(code, r + 6),
                    u16le(code, r + 8),
                ) else {
                    return out;
                };
                let Some(nm) = cstr(code, base + name as usize) else {
                    return out;
                };
                let set = match rs {
                    0 => RegSet::Bool,
                    1 => RegSet::Int4,
                    2 => RegSet::Float4,
                    _ => RegSet::Sampler,
                };
                out.push((nm, set, u32::from(ri), u32::from(rc)));
            }
            return out;
        }
        o += 4 + 4 * n;
    }
    Vec::new()
}

fn chunk<'c>(dxbc: &'c [u8], four: &[u8; 4]) -> Option<&'c [u8]> {
    let n = u32le(dxbc, 28)? as usize;
    for i in 0..n {
        let off = u32le(dxbc, 32 + 4 * i)? as usize;
        if dxbc.get(off..off + 4)? == four {
            let size = u32le(dxbc, off + 4)? as usize;
            return dxbc.get(off + 8..off + 8 + size);
        }
    }
    None
}

/// A `$Globals` variable: (name, byte offset, size, used).
pub type CbVar = (String, u32, u32, bool);
/// A bound resource: (name, type, bind point, count).
pub type Resource = (String, u32, u32, u32);

/// `rdef(dxbc)`: (`$Globals`' variables, the bound resources).
#[must_use]
pub fn rdef(dxbc: &[u8]) -> (Vec<CbVar>, Vec<Resource>) {
    let Some(r) = chunk(dxbc, b"RDEF") else {
        return (Vec::new(), Vec::new());
    };
    let (Some(ncb), Some(cbo), Some(nb), Some(bo)) = (u32le(r, 0), u32le(r, 4), u32le(r, 8), u32le(r, 12)) else {
        return (Vec::new(), Vec::new());
    };
    let sm5 = r.get(28..32) == Some(b"RD11");
    let vsize = if sm5 { 40 } else { 24 };
    let mut globals = Vec::new();
    for i in 0..ncb as usize {
        let c = cbo as usize + 24 * i;
        let (Some(no), Some(nv), Some(vo)) = (u32le(r, c), u32le(r, c + 4), u32le(r, c + 8)) else {
            break;
        };
        if cstr(r, no as usize).as_deref() != Some("$Globals") {
            continue;
        }
        for j in 0..nv as usize {
            let v = vo as usize + vsize * j;
            let (Some(vn), Some(start), Some(sz), Some(vf)) =
                (u32le(r, v), u32le(r, v + 4), u32le(r, v + 8), u32le(r, v + 12))
            else {
                break;
            };
            if let Some(name) = cstr(r, vn as usize) {
                globals.push((name, start, sz, vf & 2 != 0));
            }
        }
    }
    let mut res = Vec::new();
    for i in 0..nb as usize {
        let b = bo as usize + 32 * i;
        let (Some(no), Some(typ), Some(bp), Some(bc)) =
            (u32le(r, b), u32le(r, b + 4), u32le(r, b + 20), u32le(r, b + 24))
        else {
            break;
        };
        if let Some(name) = cstr(r, no as usize) {
            res.push((name, typ, bp, bc));
        }
    }
    (globals, res)
}

/// `binding_table(consts, first, bone_div)`: section 2 bytes for the engine constants a shader declares.
#[must_use]
pub fn binding_table(consts: &[(String, u32, u32)], first: u32, bone_div: u32) -> Vec<u8> {
    let mut recs = Vec::new();
    for (name, reg, cnt) in consts {
        let Some((pid, idx)) = engine_param(name) else { continue };
        let n = if name == "boneMatrices" || name == "boneVectors" {
            cnt / bone_div.max(1)
        } else {
            1
        };
        recs.extend_from_slice(&[pid, (*reg).min(255) as u8, idx, n.min(255) as u8]);
    }
    let mut out = Vec::with_capacity(4 + recs.len());
    out.extend_from_slice(&((recs.len() / 4) as u16).to_le_bytes());
    out.extend_from_slice(&(first.min(0xffff) as u16).to_le_bytes());
    out.extend_from_slice(&recs);
    out
}

/// The engine's own textures and their (id, kind) in a register table (SHDB-REG-1; DICE's Dx9 and Dx10/11 alike:
/// the shadow map 38 / 0x40, the reflection cube 39 / 0x42 - every record of `mp_012gr`'s three databases).
#[must_use]
pub fn engine_texture_id(name: &str) -> Option<(u8, u8)> {
    match name {
        "texture_outdoorLightShadowmapTexture" => Some((38, 0x40)),
        "texture_outdoorLightReflectionEnvmap" => Some((39, 0x42)),
        _ => None,
    }
}

fn table(records: &[[u8; 4]]) -> Vec<u8> {
    let mut out = (records.len() as u32).to_le_bytes().to_vec();
    for r in records {
        out.extend_from_slice(r);
    }
    out
}

/// `resource_table_dxbc`: section 3 from a Dx10/11 shader's own resource slots (never a donor's).
///
/// # Errors
/// An engine texture bound as an array or past slot 255.
pub fn resource_table_dxbc(code: &[u8]) -> Result<Vec<u8>, String> {
    let mut recs = Vec::new();
    for (name, typ, slot, count) in rdef(code).1 {
        let Some((pid, kind)) = engine_texture_id(&name) else {
            continue;
        };
        if typ != 2 {
            continue;
        }
        if count != 1 || slot > 255 {
            return Err(format!("unsupported engine texture binding: {name} t{slot}[{count}]"));
        }
        recs.push([pid, kind, slot as u8, 0xff]);
    }
    Ok(table(&recs))
}

/// Section 3 from a Dx9 shader's own sampler registers (its `CTAB`).
#[must_use]
pub fn resource_table_dx9(code: &[u8]) -> Vec<u8> {
    let recs: Vec<[u8; 4]> = ctab9(code)
        .into_iter()
        .filter(|(_, rs, _, _)| *rs == RegSet::Sampler)
        .filter_map(|(n, _, reg, _)| engine_texture_id(&n).map(|(pid, kind)| [pid, kind, reg.min(255) as u8, 0xff]))
        .collect();
    table(&recs)
}

/// `consts_dx9`.
#[must_use]
pub fn consts_dx9(code: &[u8]) -> Consts {
    ctab9(code)
        .into_iter()
        .filter(|(_, rs, _, _)| *rs == RegSet::Float4)
        .map(|(n, _, r, c)| (n, r, c))
        .collect()
}

/// `consts_dxbc`.
#[must_use]
pub fn consts_dxbc(code: &[u8]) -> Consts {
    rdef(code)
        .0
        .into_iter()
        .map(|(n, off, size, _)| (n, off / 16, size.div_ceil(16)))
        .collect()
}

/// `globals_registers`: `$Globals`' size in float4 registers.
#[must_use]
pub fn globals_registers(code: &[u8]) -> u32 {
    rdef(code)
        .0
        .iter()
        .map(|(_, off, size, _)| (off + size).div_ceil(16))
        .max()
        .unwrap_or(0)
}

/// Registers a Dx9 shader's float constants reach (the end of the last).
#[must_use]
pub fn dx9_registers(consts: &[(String, u32, u32)]) -> u32 {
    consts.iter().map(|(_, r, c)| r + c).max().unwrap_or(0)
}

/// `dx9_decl`: `[(stream, offset, D3DDECLTYPE, usage index)]` -> the Dx9 section 4 tail (TEXCOORD usages, as DICE's).
#[must_use]
pub fn dx9_decl(elements: &[(u16, u16, u8, u8)]) -> Vec<u8> {
    let mut out = ((elements.len() + 1) as u32).to_le_bytes().to_vec();
    for &(s, o, t, ui) in elements {
        out.extend_from_slice(&s.to_le_bytes());
        out.extend_from_slice(&o.to_le_bytes());
        out.extend_from_slice(&[t, 0, 5, ui]);
    }
    out.extend_from_slice(&0xffu16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&[17, 0, 0, 0]);
    out
}

/// `dx11_layout`: `[(stream, offset, DXGI format, usage index, per instance)]` -> the Dx10/11 section 4 tail.
///
/// # Errors
/// The input signature could not be read.
pub fn dx11_layout(dxbc: &[u8], elements: &[(u32, u32, u32, u32, bool)]) -> Result<Vec<u8>, String> {
    let sig = d3dc::input_signature(dxbc).map_err(|e| e.to_string())?;
    let mut out = (sig.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(&sig);
    out.extend_from_slice(&(elements.len() as u32).to_le_bytes());
    for &(s, o, f, ui, inst) in elements {
        for v in [0, ui, f, s, o, u32::from(inst), u32::from(inst)] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out.extend_from_slice(&(elements.len() as u32).to_le_bytes());
    for _ in elements {
        out.extend_from_slice(b"TEXCOORD\0");
    }
    Ok(out)
}

/// One 60-byte sampler-state record (SHDB-PB-1).
pub const SAMPLER_STATE: usize = 60;

/// `block_texture_list(block, e)`: `(sampler register, cube flag, name)` of a block's texture records, read as
/// `pcbuild` reads them (no header check).
#[must_use]
pub fn block_texture_list(block: &[u8]) -> Vec<(u8, u8, Vec<u8>)> {
    let n = block.get(0x1b).copied().map_or(0, usize::from);
    (0..n)
        .filter_map(|k| {
            let o = 0x20 + TEXTURE_RECORD * k;
            let rec = block.get(o..o + 4 + TEXTURE_FIELD)?;
            let name = rec.get(4..)?;
            let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            Some((*rec.first()?, *rec.get(1)?, name.get(..end)?.to_vec()))
        })
        .collect()
}

/// `param_block`: a PC parameter block (SHDB-PB-1).
///
/// # Errors
/// A record whose name or register does not fit.
pub fn param_block(
    textures: &[(u8, u8, Vec<u8>)],
    constants: &[NamedConst],
    engine_textures: &[(String, u32)],
    samplers: &[u8],
    nsamp: u8,
    nregs: u32,
    first: Option<u32>,
) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    for (reg, cube, name) in textures {
        let nm = name.get(..name.len().min(0x7f)).unwrap_or_default();
        body.extend_from_slice(&[*reg, *cube, 0, 0]);
        body.extend_from_slice(nm);
        body.resize(body.len() + (0x80 - nm.len()) + 8, 0);
    }
    let tex_end = 0x20 + body.len();
    for (name, reg, comps, vals) in constants {
        if name.len() >= 0x20 || *reg > 255 || !(1..=4).contains(comps) {
            return Err(format!("constant record {name} c{reg} ({comps}) does not fit"));
        }
        body.extend_from_slice(name.as_bytes());
        body.resize(body.len() + (0x20 - name.len()), 0);
        body.extend_from_slice(&name_hash(name).to_le_bytes());
        body.extend_from_slice(&[*reg as u8, *comps, 0, 0]);
        for v in vals {
            body.extend_from_slice(&v.to_le_bytes());
        }
    }
    let const_end = 0x20 + body.len();
    for (name, slot) in engine_textures {
        if name.len() >= 0x20 {
            return Err(format!("engine texture record {name} does not fit"));
        }
        body.extend_from_slice(name.as_bytes());
        body.resize(body.len() + (0x20 - name.len()), 0);
        body.extend_from_slice(&name_hash(name).to_le_bytes());
        body.extend_from_slice(&(*slot as u16).to_le_bytes());
        body.extend_from_slice(&[0, 0]);
    }
    let eng_end = 0x20 + body.len();
    let mut total = eng_end + samplers.len();
    total += (16 - total % 16) % 16;
    let mut out = Vec::with_capacity(total);
    for v in [total, 0x20, 0x20, tex_end, const_end, eng_end] {
        out.extend_from_slice(&(v as u32).to_le_bytes());
    }
    let n = nregs.min(255) as u8;
    let f = first.map_or(n, |f| f.min(u32::from(n)) as u8);
    out.extend_from_slice(&[
        n,
        f,
        0,
        textures.len() as u8,
        constants.len() as u8,
        engine_textures.len() as u8,
        nsamp,
        0,
    ]);
    out.extend_from_slice(&body);
    out.extend_from_slice(samplers);
    out.resize(total, 0);
    Ok(out)
}

/// A block's sampler-state records and their count (`_samplers`).
#[must_use]
pub fn samplers(donor: &[u8], record_size: usize) -> (Vec<u8>, u8) {
    let ee = u32le(donor, 0x14).unwrap_or(0) as usize;
    let nsamp = donor.get(0x1e).copied().unwrap_or(0);
    let s = donor.get(ee..ee + record_size * usize::from(nsamp)).unwrap_or_default();
    (s.to_vec(), nsamp)
}

/// `program_block`: the donor's sampler states (`rec_size`-byte records), these textures, named constants and engine
/// textures; bytes 0x18 / 0x19 the shader's register count and first named register.
///
/// # Errors
/// As [`param_block`].
pub fn program_block(
    donor: &[u8],
    textures: &[(u8, u8, Vec<u8>)],
    nregs: u32,
    constants: &[NamedConst],
    engine_textures: &[(String, u32)],
    first: Option<u32>,
    rec_size: usize,
) -> Result<Vec<u8>, String> {
    let (samp, nsamp) = samplers(donor, rec_size);
    param_block(textures, constants, engine_textures, &samp, nsamp, nregs, first)
}

/// `own_block`: a shader's own block - the donor's with its register count set; with `constants` / `engine_textures`
/// rebuilt with them in place of the donor's records.
///
/// # Errors
/// As [`param_block`].
pub fn own_block(
    donor: &[u8],
    nregs: u32,
    constants: Option<&[NamedConst]>,
    first: Option<u32>,
    engine_textures: &[(String, u32)],
    rec_size: usize,
) -> Result<Vec<u8>, String> {
    if constants.is_none() && engine_textures.is_empty() {
        let mut b = donor.to_vec();
        let n = nregs.min(255) as u8;
        if let Some(x) = b.get_mut(0x18) {
            *x = n;
        }
        if let Some(x) = b.get_mut(0x19) {
            *x = first.map_or(n, |f| f.min(u32::from(n)) as u8);
        }
        return Ok(b);
    }
    let (samp, nsamp) = samplers(donor, rec_size);
    let textures: Vec<(u8, u8, Vec<u8>)> = block_textures(donor, false)
        .into_iter()
        .map(|t| (t.sampler, t.cube, t.name.to_vec()))
        .collect();
    param_block(
        &textures,
        constants.unwrap_or(&[]),
        engine_textures,
        &samp,
        nsamp,
        nregs,
        first,
    )
}

/// Xenos sampler filter (min, mag, mip) -> `D3D11_FILTER` (`wake_samplers.py`'s table).
const fn xenos_filter(f: (u8, u8, u8)) -> Option<u32> {
    Some(match f {
        (0, 0, 0) => 0x00,
        (0, 0, 1) => 0x01,
        (0, 1, 0) => 0x04,
        (0, 1, 1) => 0x05,
        (1, 0, 0) => 0x10,
        (1, 1, 0) => 0x14,
        (1, 1, 1) => 0x15,
        (4, 1 | 4, 1) | (4, 4, 0) => 0x55,
        _ => return None,
    })
}

/// Xenos address mode -> `D3D11_TEXTURE_ADDRESS_MODE` (wrap 1, mirror 2, clamp 3, border 4, mirror once 5).
const fn xenos_address(a: u8) -> Option<u32> {
    Some(match a {
        0 => 1,
        1 => 2,
        2 | 3 => 3,
        4 => 4,
        5 => 5,
        _ => return None,
    })
}

fn sampler_desc(filter: u32, u: u32, v: u32, w: u32, aniso: bool) -> Vec<u8> {
    let mut d = Vec::with_capacity(52);
    for x in [filter, u, v, w] {
        d.extend_from_slice(&x.to_le_bytes());
    }
    d.extend_from_slice(&0f32.to_le_bytes());
    d.extend_from_slice(&(if aniso { 16u32 } else { 1 }).to_le_bytes());
    d.extend_from_slice(&1u32.to_le_bytes());
    for x in [0f32, 0.0, 0.0, 0.0, 0.0, 3.402_823_5e38] {
        d.extend_from_slice(&x.to_le_bytes());
    }
    d
}

/// The sampler states of an Xbox 360 parameter block as PC records (`source_samplers`): the Xenos register ->
/// PC sampler slot map and the records.
/// - Dx10 / 11 (`dx9` false): 60-byte `D3D11_SAMPLER_DESC` records, one slot per distinct state from 1 (`wake_samplers`).
/// - Dx9 (`dx9` true): SM3 samples a texture through the sampler of its own register, so one 8-byte record per
///   register - `u8 register, min, mag, mip filter (D3DTEXTUREFILTERTYPE), address U, V, W (D3DTEXTUREADDRESS),
///   flag` - DICE's own Dx9 layout (SC1 audit: every program block of `mp_012gr`'s Dx9 database), the values as
///   DICE's Xbox -> PC Dx9 twins of `mp_005` map them (3,346 records: filter 0/1/4 -> 1/2/3, address 0/2 -> 1/3).
///
/// Empty where the block has a state this does not know (the PC donor's states are kept then).
#[must_use]
pub fn source_samplers(block: &[u8], dx9: bool) -> (std::collections::BTreeMap<i64, i64>, Vec<u8>) {
    let empty = (std::collections::BTreeMap::new(), Vec::new());
    let Some(start) = block
        .get(20..24)
        .and_then(|b| b.first_chunk::<4>())
        .map(|b| u32::from_be_bytes(*b) as usize)
    else {
        return empty;
    };
    let count = usize::from(block.get(30).copied().unwrap_or(0));
    if count == 0 || start + 8 * count > block.len() {
        return empty;
    }
    let mut mapping = std::collections::BTreeMap::new();
    let mut descs: Vec<Vec<u8>> = Vec::new();
    let mut recs = Vec::new();
    for i in 0..count {
        let Some(r) = block.get(start + 8 * i..start + 8 * i + 8) else {
            return empty;
        };
        let (reg, f0, f1, f2, u, v, w, reserved) = (r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7]);
        if mapping.contains_key(&i64::from(reg)) || reserved != 0 {
            return empty;
        }
        if dx9 {
            let (Some(a), Some(b), Some(c), Some(au), Some(av), Some(aw)) = (
                d3d9_filter(f0),
                d3d9_filter(f1),
                d3d9_filter(f2),
                d3d9_address(u),
                d3d9_address(v),
                d3d9_address(w),
            ) else {
                return empty;
            };
            mapping.insert(i64::from(reg), i64::from(reg));
            recs.extend_from_slice(&[reg, a, b, c, au, av, aw, 0]);
            continue;
        }
        let (Some(filt), Some(au), Some(av), Some(aw)) = (
            xenos_filter((f0, f1, f2)),
            xenos_address(u),
            xenos_address(v),
            xenos_address(w),
        ) else {
            return empty;
        };
        let desc = sampler_desc(filt, au, av, aw, f0 == 4);
        let slot = if let Some(k) = descs.iter().position(|d| *d == desc) {
            k + 1
        } else {
            descs.push(desc.clone());
            let slot = descs.len();
            if slot >= 16 {
                return empty;
            }
            recs.extend_from_slice(&(slot as u32).to_le_bytes());
            recs.extend_from_slice(&desc);
            recs.extend_from_slice(&[0; 4]);
            slot
        };
        mapping.insert(i64::from(reg), slot as i64);
    }
    (mapping, recs)
}

/// One Dx9 sampler-state record (SC1 audit; not the 60 bytes of Dx10 / 11).
pub const SAMPLER_STATE_DX9: usize = 8;

/// Xenos filter -> `D3DTEXTUREFILTERTYPE`, as DICE's `mp_005` twins map them (point, linear, anisotropic).
const fn d3d9_filter(f: u8) -> Option<u8> {
    match f {
        0 => Some(1),
        1 => Some(2),
        4 => Some(3),
        _ => None,
    }
}

/// Xenos address mode -> `D3DTEXTUREADDRESS`: repeat and clamp-to-edge as DICE's twins map them, mirrored repeat
/// to `MIRROR`; the other Xenos clamp modes (no twin shows them) are refused.
const fn d3d9_address(a: u8) -> Option<u8> {
    match a {
        0 => Some(1),
        1 => Some(2),
        2 => Some(3),
        _ => None,
    }
}

/// `apply_sampler_block`: a PC block with its sampler-state records replaced by `records` (60 bytes each), every
/// other record kept as it was.
#[must_use]
pub fn apply_sampler_block(block: &[u8], records: &[u8], record_size: usize) -> Vec<u8> {
    if records.is_empty() {
        return block.to_vec();
    }
    let start = u32le(block, 20).unwrap_or(0) as usize;
    let mut out = block.get(..start).unwrap_or(block).to_vec();
    out.extend_from_slice(records);
    out.resize(out.len() + (16 - out.len() % 16) % 16, 0);
    let n = out.len() as u32;
    if let Some(s) = out.get_mut(0..4) {
        s.copy_from_slice(&n.to_le_bytes());
    }
    if let Some(c) = out.get_mut(30) {
        *c = (records.len() / record_size.max(1)) as u8;
    }
    out
}

/// `named_registers`: the engine-named constants a compiled DXBC shader declares, at its registers.
#[must_use]
pub fn named_registers(code: &[u8], wanted: &std::collections::BTreeMap<String, (u8, [f32; 4])>) -> Vec<NamedConst> {
    let mut out: Vec<NamedConst> = rdef(code)
        .0
        .into_iter()
        .filter_map(|(name, off, _, _)| wanted.get(&name).map(|&(c, v)| (name, off / 16, c, v)))
        .collect();
    out.sort_by_key(|r| r.1);
    out
}

/// The engine-named constants a compiled Dx9 shader declares, at its registers.
#[must_use]
pub fn named_registers_dx9(
    consts: &[(String, u32, u32)],
    wanted: &std::collections::BTreeMap<String, (u8, [f32; 4])>,
) -> Vec<NamedConst> {
    let mut out: Vec<NamedConst> = consts
        .iter()
        .filter_map(|(name, r, _)| wanted.get(name).map(|&(c, v)| (name.clone(), *r, c, v)))
        .collect();
    out.sort_by_key(|r| r.1);
    out
}

/// `engine_texture_slots`: `(engine texture parameter, slot)` of a compiled DXBC shader's `texture_<name>` resources.
#[must_use]
pub fn engine_texture_slots(code: &[u8], names: &std::collections::BTreeSet<String>) -> Vec<(String, u32)> {
    let mut out: Vec<(String, u32)> = rdef(code)
        .1
        .into_iter()
        .filter(|(_, typ, _, _)| *typ == 2)
        .filter_map(|(n, _, bp, _)| {
            n.strip_prefix("texture_")
                .filter(|s| names.contains(*s))
                .map(|s| (s.to_owned(), bp))
        })
        .collect();
    out.sort_by_key(|r| r.1);
    out
}

/// The engine textures a compiled Dx9 shader samples, by its `CTAB` sampler registers.
#[must_use]
pub fn engine_texture_slots_dx9(code: &[u8], names: &std::collections::BTreeSet<String>) -> Vec<(String, u32)> {
    let mut out: Vec<(String, u32)> = ctab9(code)
        .into_iter()
        .filter(|(_, rs, _, _)| *rs == RegSet::Sampler)
        .filter_map(|(n, _, reg, _)| {
            n.strip_prefix("texture_")
                .filter(|s| names.contains(*s))
                .map(|s| (s.to_owned(), reg))
        })
        .collect();
    out.sort_by_key(|r| r.1);
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "the tests' own fixtures")]
mod tests {
    use super::*;

    #[test]
    fn name_hashes_are_adler32_of_the_lower_name() {
        assert_eq!(name_hash("z"), 0x007b_007b);
        assert_eq!(name_hash("heightmap"), 0x1273_03b8);
        assert_eq!(name_hash("heightmapScaleAndOffsetXZ"), 0x85b0_0a6c);
    }

    #[test]
    fn engine_params() {
        assert_eq!(engine_param("viewProjMatrix"), Some((2, 0xff)));
        assert_eq!(engine_param("outdoorLightShadowTransform2"), Some((36, 2)));
        assert_eq!(engine_param("outdoorLightShadowTransform"), None);
        assert_eq!(engine_param("diffuseColor"), None);
    }

    #[test]
    fn a_binding_table() {
        let t = binding_table(
            &[
                ("viewProjMatrix".into(), 0, 4),
                ("boneMatrices".into(), 4, 150),
                ("x".into(), 154, 1),
            ],
            154,
            3,
        );
        assert_eq!(t, [2, 0, 154, 0, 2, 0, 0xff, 1, 23, 4, 0xff, 50]);
    }

    #[test]
    fn a_param_block_is_padded_and_counted() {
        let b = param_block(
            &[(1, 0, b"tex".to_vec())],
            &[],
            &[("heightmap".into(), 2)],
            &[],
            0,
            12,
            Some(3),
        )
        .unwrap();
        assert_eq!(b.len() % 16, 0);
        assert_eq!(u32le(&b, 0).unwrap() as usize, b.len());
        assert_eq!(&b[0x18..0x20], &[12, 3, 0, 1, 0, 1, 0, 0]);
        assert_eq!(block_texture_list(&b), vec![(1, 0, b"tex".to_vec())]);
    }

    #[test]
    fn a_dx9_declaration_ends_with_the_end_element() {
        let d = dx9_decl(&[(0, 0, 2, 0)]);
        assert_eq!(d, [2, 0, 0, 0, 0, 0, 0, 0, 2, 0, 5, 0, 0xff, 0, 0, 0, 17, 0, 0, 0]);
    }
}
