//! End-to-end pure-Rust Frostbite `FbRB` level/asset bundle porting orchestrator.
//!
//! Walks an Xbox 360 [`Bundle`], dispatches each entry in parallel via Rayon to the
//! appropriate `x360-frostbite`, `x360-granny`, or `x360-havok` converter, preserves
//! passthrough entries (such as `{binary}` DBX partitions and tombstones) byte-for-byte,
//! and repacks the converted entries into a PC-ready `FbRB` bundle alongside a structured
//! [`BundlePortReport`].
#![deny(unsafe_code)]

use std::collections::{BTreeMap, HashMap};

use rayon::prelude::*;

use crate::fbrb::{Bundle, BundleEntry, FbrbError, PackError};
use crate::{aimanim, apt, bfbc1, dbx, havok_port, meshconv, meshdata, shader_db, sns, terrain, texture, wavport};

/// Source console platform for bundle porting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourcePlatform {
    /// Microsoft Xbox 360 (Xenon / Xenos, big-endian).
    Xbox360,
    /// Sony `PlayStation` 3 (Cell / RSX, big-endian — reserved for future converters).
    Ps3,
}

impl SourcePlatform {
    /// Parse a CLI/config platform tag (`"x360"`, `"xbox360"`, `"xenon"`, `"ps3"`).
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "x360" | "xbox360" | "xenon" => Some(Self::Xbox360),
            "ps3" | "cell" => Some(Self::Ps3),
            _ => None,
        }
    }

    /// Canonical lowercase platform slug.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Xbox360 => "x360",
            Self::Ps3 => "ps3",
        }
    }
}

/// Explicit Frostbite 1.x source game profile (replaces implicit `"bf1943"` defaults and boolean flags).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GameProfile {
    /// Battlefield: Bad Company 1 (Frostbite 1.0 -> 1.5 upgrade path).
    Bfbc1,
    /// Battlefield 1943 (Frostbite 1.0/1.5 console).
    Bf1943,
    /// Battlefield: Bad Company 2 console (Frostbite 1.5).
    Bfbc2,
}

impl GameProfile {
    /// Parse a CLI/config game tag (`"bfbc1"`, `"bf1943"`, `"bfbc2"`).
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "bfbc1" | "bc1" => Some(Self::Bfbc1),
            "bf1943" | "1943" => Some(Self::Bf1943),
            "bfbc2" | "bc2" => Some(Self::Bfbc2),
            _ => None,
        }
    }

    /// Canonical lowercase game slug.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bfbc1 => "bfbc1",
            Self::Bf1943 => "bf1943",
            Self::Bfbc2 => "bfbc2",
        }
    }
}

/// Configuration options for [`port_archive`] and [`port_fbrb_bytes`].
#[allow(clippy::struct_excessive_bools)]
pub struct PortOptions<'a> {
    /// Explicit source console platform (`Xbox360` or `Ps3`).
    pub platform: SourcePlatform,
    /// Explicit source game profile (`Bfbc1`, `Bf1943`, or `Bfbc2`).
    pub game: GameProfile,
    /// Source game tag forwarded to [`wavport::convert`] (synced with [`Self::game`]).
    pub source_game: &'a str,
    /// Passed to [`terrain::heightfield`] (`false` for BF1943/BFBC1, `true` for BFBC2).
    pub bfbc2_heightfield: bool,
    /// Whether to apply BFBC1 (Frostbite 1.0 -> 1.5) DBX, heightfield, and Havok upgrades.
    pub bfbc1_upgrade: bool,
    /// Whether to gzip-compress the output `FbRB` payload.
    pub compress_output: bool,
    /// Whether to structurally convert EA APT `BIGF` (`SwfMovie`) entries from BE to LE.
    pub convert_apt: bool,
    /// Whether to strip `SPDB`/`SDBG`/`PRIV` debug chunks when repacking `DXBC` `ShaderDatabase` entries.
    pub strip_shader_debug: bool,
    /// Optional Havok `hkClass` reflection table for same-version `hkPackfile` endian conversion.
    pub havok_classes: Option<&'a x360_havok::convert::Classes>,
    /// Optional Havok `4.6.1 -> 5.5.0` structural porting context (BFBC1 / BF1943 physics).
    pub havok_port: Option<&'a havok_port::HavokPortContext<'a>>,
    /// Optional `ske01` bone-index remap (`old_index -> new_index`) threaded consistently
    /// through Granny2, `AimAnimation`, skinned `MeshData`, and DBX `BoneId` fields.
    pub bone_map: Option<&'a HashMap<u32, u32>>,
    /// Optional external streaming audio archive (e.g. BFBC1 `streaming_sounds-00.fbrb`)
    /// used to resolve header-only `Wave` stubs (`<stem>_wave.res` -> `<stem>_waveDataSns_{0,1,2}.res`).
    pub streaming_sounds: Option<&'a Bundle>,
}

impl PortOptions<'_> {
    /// Construct explicit porting options for a specific `(GameProfile, SourcePlatform)`.
    ///
    /// Prefer this over [`Default::default`] so game-specific and platform-specific behavior is
    /// always declared explicitly at call sites.
    #[must_use]
    pub fn for_game(game: GameProfile, platform: SourcePlatform) -> Self {
        Self {
            platform,
            game,
            source_game: game.as_str(),
            bfbc2_heightfield: matches!(game, GameProfile::Bfbc2),
            bfbc1_upgrade: matches!(game, GameProfile::Bfbc1),
            compress_output: true,
            convert_apt: true,
            strip_shader_debug: false,
            havok_classes: None,
            havok_port: None,
            bone_map: None,
            streaming_sounds: None,
        }
    }
}

impl Default for PortOptions<'_> {
    fn default() -> Self {
        Self::for_game(GameProfile::Bf1943, SourcePlatform::Xbox360)
    }
}

/// Summary report produced by [`port_archive`] and [`port_fbrb_bytes`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BundlePortReport {
    /// Total number of entries processed.
    pub total_entries: usize,
    /// Number of entries converted from Xbox 360 to PC format.
    pub converted: usize,
    /// Number of entries passed through unchanged (DBX, tombstones, non-console assets).
    pub passthrough: usize,
    /// Number of recognized console entries that could not be converted (original bytes kept).
    pub skipped: usize,
    /// Count of converted entries grouped by resource type (deterministic sorted order).
    pub by_kind: BTreeMap<String, usize>,
    /// Non-fatal `(entry_path, reason)` warnings for skipped entries.
    pub warnings: Vec<(String, String)>,
    /// Entries left out of the PC bundle because BFBC2 PC's own copy must serve ([`PC_OWNED_PARTITIONS`]).
    pub dropped: Vec<String>,
}

/// Console partitions a ported bundle never carries: BFBC2 PC ships the same partition (the same partition and
/// instance GUIDs) in `mp_common`, and a level stacks its own bundles over `mp_common`, so a ported copy would replace
/// DICE's PC data for every seat in that level.
///
/// - `Objects/Soldiers/Common/DefaultHaloAimer.dbx` (partition `1F8A5AB4-5677-446C-A995-88588A409DBF`, FIX-01): the
///   console games' copy is the pad aimer (BF1943 2 instances, yaw / pitch 4 / 1.5; BFBC1 4.5 / 1.5) where BFBC2
///   PC's has 7 instances (yaw 50 / 105, pitch 50 / 60). Over `mp_common` it would set the mouse turn rate to the
///   pad's and leave 5 of DICE's 7 aimer instances unresolved. The pad's tuning is applied at run time from the
///   player's own console data instead (bfo `extract-console-aimer`, the host's pad aimer).
pub const PC_OWNED_PARTITIONS: &[&str] = &["objects/soldiers/common/defaulthaloaimer.dbx"];

/// Whether `name` (a bundle entry name) is one of [`PC_OWNED_PARTITIONS`] (any case, either slash).
#[must_use]
pub fn is_pc_owned_partition(name: &str) -> bool {
    let n = name.replace('\\', "/").to_ascii_lowercase();
    PC_OWNED_PARTITIONS.contains(&n.as_str())
}

enum EntryStatus {
    Converted(&'static str),
    Passthrough,
    Skipped(String),
}

type LayoutMap = BTreeMap<Vec<u8>, (Vec<u8>, Vec<u8>)>;
type StreamMap<'a> = BTreeMap<String, &'a [u8]>;

fn lookup_wave_streams<'a>(path: &str, streams: &StreamMap<'a>) -> [Option<&'a [u8]>; 3] {
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    let Some(stem) = lower.strip_suffix("_wave.res") else {
        return [None, None, None];
    };
    let s0 = streams.get(&format!("{stem}_wavedatasns_0.res")).copied();
    let s1 = streams
        .get(&format!("{stem}_wavedatasns_1.res"))
        .or_else(|| streams.get(&format!("{stem}_wavedatasns.res")))
        .copied();
    let s2 = streams.get(&format!("{stem}_wavedatasns_2.res")).copied();
    [s0, s1, s2]
}

#[allow(clippy::too_many_lines)]
fn convert_one(
    entry: &BundleEntry,
    opts: &PortOptions<'_>,
    layouts: &LayoutMap,
    streams: &StreamMap<'_>,
) -> (BundleEntry, EntryStatus) {
    if entry.data.is_empty() || entry.flags == 0 {
        return (entry.clone(), EntryStatus::Passthrough);
    }

    let mut out = entry.clone();
    match entry.type_name.as_str() {
        "XenonTexture" => match texture::convert(&entry.data) {
            Ok(pc) => {
                "ITexture".clone_into(&mut out.type_name);
                out.data = pc;
                (out, EntryStatus::Converted("XenonTexture -> ITexture"))
            }
            Err(e) => (out, EntryStatus::Skipped(format!("XenonTexture: {e}"))),
        },
        "TerrainHeightfield" => {
            if opts.bfbc1_upgrade {
                match bfbc1::upgrade_heightfield(&entry.data) {
                    Ok((pc, _)) => {
                        out.data = pc;
                        (out, EntryStatus::Converted("TerrainHeightfield (FB1.0 -> 1.5)"))
                    }
                    Err(e) => (out, EntryStatus::Skipped(format!("TerrainHeightfield: {e}"))),
                }
            } else {
                match terrain::heightfield(&entry.data, opts.bfbc2_heightfield) {
                    Ok(pc) => {
                        out.data = pc;
                        (out, EntryStatus::Converted("TerrainHeightfield"))
                    }
                    Err(e) => (out, EntryStatus::Skipped(format!("TerrainHeightfield: {e:?}"))),
                }
            }
        }
        "WaterMesh" => match terrain::water_mesh(&entry.data) {
            Ok(pc) => {
                out.data = pc;
                (out, EntryStatus::Converted("WaterMesh"))
            }
            Err(e) => (out, EntryStatus::Skipped(format!("WaterMesh: {e:?}"))),
        },
        "TerrainMaterialMap" => match terrain::material_map(&entry.data) {
            Ok(pc) => {
                out.data = pc;
                (out, EntryStatus::Converted("TerrainMaterialMap"))
            }
            Err(e) => (out, EntryStatus::Skipped(format!("TerrainMaterialMap: {e:?}"))),
        },
        "VisualTerrain" => match terrain::visual_terrain(&entry.data) {
            Ok(pc) => {
                out.data = pc;
                (out, EntryStatus::Converted("VisualTerrain"))
            }
            Err(e) => (out, EntryStatus::Skipped(format!("VisualTerrain: {e:?}"))),
        },
        "VisualWater" => match terrain::visual_water(&entry.data) {
            Ok(pc) => {
                out.data = pc;
                (out, EntryStatus::Converted("VisualWater"))
            }
            Err(e) => (out, EntryStatus::Skipped(format!("VisualWater: {e:?}"))),
        },
        "SootMesh" => match terrain::soot_mesh(&entry.data) {
            Ok(pc) => {
                out.data = pc;
                (out, EntryStatus::Converted("SootMesh"))
            }
            Err(e) => (out, EntryStatus::Skipped(format!("SootMesh: {e:?}"))),
        },
        "Wave" => {
            let sns_slices = lookup_wave_streams(&entry.name, streams);
            if let Some(pc) = wavport::convert(&entry.data, opts.source_game, &sns_slices, 0) {
                out.data = pc;
                (out, EntryStatus::Converted("Wave -> EA-XAS"))
            } else if let Some(pc_stub) = wavport::convert_streaming_stub(&entry.data, opts.source_game, 0) {
                out.data = pc_stub;
                (out, EntryStatus::Converted("Wave -> PC Streaming Header"))
            } else {
                (
                    out,
                    EntryStatus::Skipped("Wave: unsupported codec or malformed".to_owned()),
                )
            }
        }
        "Sns" | "WaveDataSns" if entry.data.starts_with(b"\x48\x00\x00\x0c") => {
            match sns::repack_sps_bank(&entry.data) {
                Ok((pc, rep)) if rep.converted > 0 => {
                    out.data = pc;
                    (out, EntryStatus::Converted("SNS Bank -> EA-XAS"))
                }
                Ok(_) => (out, EntryStatus::Passthrough),
                Err(e) => (out, EntryStatus::Skipped(format!("SNS: {e}"))),
            }
        }
        "ShaderDatabase" => {
            let repack_opts = shader_db::RepackOptions {
                strip_debug: opts.strip_shader_debug,
                replacements: BTreeMap::new(),
            };
            match shader_db::repack_dxbc_database(&entry.data, &repack_opts) {
                Ok((pc, rep)) if rep.total_dxbc > 0 && (rep.replaced > 0 || rep.stripped_chunks > 0) => {
                    out.data = pc;
                    (out, EntryStatus::Converted("ShaderDatabase (DXBC)"))
                }
                Ok(_) => (out, EntryStatus::Passthrough),
                Err(e) => (out, EntryStatus::Skipped(format!("ShaderDatabase: {e}"))),
            }
        }
        "AimAnimation" => {
            let mapped = if let Some(bm) = opts.bone_map {
                let f = |b: u8| bm.get(&u32::from(b)).and_then(|&v| u8::try_from(v).ok());
                aimanim::to_pc(&entry.data, Some(&f))
            } else {
                aimanim::to_pc(&entry.data, None)
            };
            match mapped {
                Ok(pc) => {
                    out.data = pc;
                    (out, EntryStatus::Converted("AimAnimation"))
                }
                Err(e) => (out, EntryStatus::Skipped(format!("AimAnimation: {e}"))),
            }
        }
        "SwfMovie" | "Apt" if opts.convert_apt && entry.data.starts_with(b"BIGF") => {
            match apt::convert_bigf_be_to_le(&entry.data) {
                Ok(pc) => {
                    out.data = pc;
                    (out, EntryStatus::Converted("SwfMovie (APT BE -> LE)"))
                }
                Err(e) => (out, EntryStatus::Skipped(format!("SwfMovie: {e}"))),
            }
        }
        "GrannyModel" | "GrannyAnimation" | "DeltaAnimation" => {
            match x360_granny::convert::to_pc(&entry.data, opts.bone_map) {
                Ok(pc) => {
                    out.data = pc;
                    (out, EntryStatus::Converted("Granny2 -> PC"))
                }
                Err(e) => (out, EntryStatus::Skipped(format!("Granny2: {e}"))),
            }
        }
        "WeatherSystem" if entry.data.len() == 4 => {
            out.data = 0x48u32.to_le_bytes().to_vec();
            (out, EntryStatus::Converted("WeatherSystem -> PC v72"))
        }
        "AnimTreeInfo" if entry.data.len() >= 20 => {
            if let Some(pc) = convert_anim_tree_info(&entry.data) {
                out.data = pc;
                (out, EntryStatus::Converted("AnimTreeInfo v6 -> PC"))
            } else {
                (
                    out,
                    EntryStatus::Skipped("AnimTreeInfo: unsupported version/layout".to_owned()),
                )
            }
        }
        "IrradianceVolume" if entry.data.len() >= 36 => {
            out.data = convert_irradiance_volume(&entry.data);
            (out, EntryStatus::Converted("IrradianceVolume -> PC"))
        }
        "OccluderMesh" if entry.data.len() >= 44 => {
            out.data = convert_occluder_mesh(&entry.data);
            (out, EntryStatus::Converted("OccluderMesh -> PC"))
        }
        "ImpulseResponse" if entry.data.starts_with(b"irf1") => {
            // Frostbite 1.x `irf1` convolution reverb banks are big-endian on both Xbox 360 and PC.
            (out, EntryStatus::Passthrough)
        }
        "RigidMeshSet" | "CompositeMeshSet" | "SkinnedMeshSet" | "TreeMeshSet" => {
            if let Some(kind) = meshdata::Kind::of(&entry.type_name) {
                let flag_hint = match kind {
                    meshdata::Kind::Rigid | meshdata::Kind::Skinned => Some(false),
                    meshdata::Kind::Composite | meshdata::Kind::Tree => Some(true),
                };
                let parsed = meshdata::parse_set(&entry.data, kind, true, flag_hint)
                    .or_else(|_| meshdata::parse_set(&entry.data, kind, true, None));
                match parsed.and_then(|set| meshdata::write_set(&set, kind)) {
                    Ok(pc) => {
                        out.data = pc;
                        (out, EntryStatus::Converted("MeshSet -> PC"))
                    }
                    Err(_) => (
                        out,
                        EntryStatus::Skipped(format!("{}: unsupported MeshSet layout", entry.type_name)),
                    ),
                }
            } else {
                (out, EntryStatus::Passthrough)
            }
        }
        "MeshData" => {
            if let Ok(hdr) = meshdata::parse_mesh(&entry.data, true) {
                let norm_path = entry.name.replace('\\', "/").to_ascii_lowercase();
                let lod_pref = norm_path.strip_suffix("_data.res").unwrap_or(&norm_path);
                let mut pairs: Vec<(&[u8], &[u8])> = Vec::with_capacity(hdr.parts.len());
                let mut key_buf: Vec<u8> = Vec::with_capacity(128);
                let mut all_found = !hdr.parts.is_empty();
                for part in &hdr.parts {
                    let pname = part.name.to_ascii_lowercase();
                    let ptail = pname.rsplit(|&b| b == b'|').next().unwrap_or(&pname);
                    let ptail_base = ptail.strip_suffix(b"_zonly").unwrap_or(ptail);
                    let pname_base = pname.strip_suffix(b"_zonly").unwrap_or(&pname);
                    let found = lookup_mesh_layout(layouts, &mut key_buf, lod_pref.as_bytes(), ptail, b"/standard")
                        .or_else(|| lookup_mesh_layout(layouts, &mut key_buf, lod_pref.as_bytes(), ptail, b""))
                        .or_else(|| {
                            lookup_mesh_layout(layouts, &mut key_buf, lod_pref.as_bytes(), &pname, b"/standard")
                        })
                        .or_else(|| lookup_mesh_layout(layouts, &mut key_buf, lod_pref.as_bytes(), &pname, b""))
                        .or_else(|| lookup_mesh_layout(layouts, &mut key_buf, lod_pref.as_bytes(), ptail_base, b""))
                        .or_else(|| lookup_mesh_layout(layouts, &mut key_buf, lod_pref.as_bytes(), pname_base, b""))
                        .or_else(|| layouts.get(&pname))
                        .or_else(|| layouts.get(&part.name));
                    if let Some((c_lay, p_lay)) = found {
                        pairs.push((c_lay.as_slice(), p_lay.as_slice()));
                    } else {
                        all_found = false;
                        break;
                    }
                }
                if all_found {
                    match meshconv::convert(&entry.data, &pairs, opts.bone_map) {
                        Ok(pc) => {
                            out.data = pc;
                            (out, EntryStatus::Converted("MeshData -> PC"))
                        }
                        Err(e) => (out, EntryStatus::Skipped(format!("MeshData: {e:?}"))),
                    }
                } else {
                    (
                        out,
                        EntryStatus::Skipped("MeshData: missing console vertex layout in ShaderDatabase".to_owned()),
                    )
                }
            } else {
                (out, EntryStatus::Skipped("MeshData: invalid BE header".to_owned()))
            }
        }
        _ if x360_havok::port::find_magic(&entry.data).is_some() => {
            if let Some(ctx) = opts.havok_port
                && entry.data.windows(11).any(|w| w == b"Havok-4.6.1")
            {
                match bfbc1::port_havok_461_to_550_pc(&entry.data, ctx) {
                    Ok(pc) => {
                        out.data = pc;
                        (out, EntryStatus::Converted("Havok 4.6.1 -> 5.5.0 PC"))
                    }
                    Err(e) => (out, EntryStatus::Skipped(format!("Havok 4.6.1: {e}"))),
                }
            } else if opts.bfbc1_upgrade && entry.data.starts_with(&x360_havok::convert::MAGIC) {
                match bfbc1::upgrade_havok_packfile(&entry.data, bfbc1::FB15_HAVOK_SDK, opts.havok_classes) {
                    Ok((pc, rep)) if rep.endian_converted || rep.sdk_patched => {
                        out.data = pc;
                        (out, EntryStatus::Converted("Havok hkPackfile (FB1.0 -> 1.5)"))
                    }
                    Ok(_) => (out, EntryStatus::Passthrough),
                    Err(e) => (out, EntryStatus::Skipped(format!("Havok: {e}"))),
                }
            } else if let Some(classes) = opts.havok_classes
                && let Some(off) = x360_havok::port::find_magic(&entry.data)
            {
                match x360_havok::convert::convert_packfile(&entry.data, off, classes) {
                    Ok(pc_pack) => {
                        if off > 0 {
                            match x360_havok::convert::convert_wrapper(&entry.data, off) {
                                Ok(mut pc_wrap) => {
                                    let pack_slice = pc_pack.get(off..).unwrap_or(&pc_pack);
                                    pc_wrap.extend_from_slice(pack_slice);
                                    out.data = pc_wrap;
                                    (out, EntryStatus::Converted("Havok hkPackfile"))
                                }
                                Err(e) => (out, EntryStatus::Skipped(format!("Havok wrapper: {e:?}"))),
                            }
                        } else {
                            out.data = pc_pack;
                            (out, EntryStatus::Converted("Havok hkPackfile"))
                        }
                    }
                    Err(e) => (out, EntryStatus::Skipped(format!("Havok: {e}"))),
                }
            } else {
                (
                    out,
                    EntryStatus::Skipped("Havok hkPackfile: no hkClass/HavokPortContext supplied".to_owned()),
                )
            }
        }
        _ if opts.bfbc1_upgrade && dbx::is_binary(&entry.data) => {
            let mut rules = bfbc1::DbxSchemaRules::bfbc1_to_fb15();
            if let Some(bm) = opts.bone_map {
                #[allow(clippy::iter_over_hash_type, reason = "inserting into deterministic BTreeMap")]
                for (&old, &new) in bm {
                    rules.bone_id_map.insert(old as i32, new as i32);
                }
            }
            match bfbc1::upgrade_dbx_bytes(&entry.data, &rules) {
                Ok((upgraded, rep)) if rep.changed() => {
                    out.data = upgraded;
                    (out, EntryStatus::Converted("DBX Schema (FB1.0 -> 1.5)"))
                }
                Ok(_) => (out, EntryStatus::Passthrough),
                Err(e) => (out, EntryStatus::Skipped(format!("DBX: {e}"))),
            }
        }
        _ => (out, EntryStatus::Passthrough),
    }
}

/// Converts all recognized Xbox 360 entries inside `arc` in parallel, preserving entry order.
#[must_use]
pub fn port_archive(arc: &Bundle, opts: &PortOptions<'_>) -> (Bundle, BundlePortReport) {
    let mut layouts = LayoutMap::new();
    let mut streams = StreamMap::new();
    for entry in &arc.entries {
        if (entry.type_name == "ShaderDatabase"
            || entry.type_name == "Dx9ShaderDatabase"
            || entry.type_name == "Dx10ShaderDatabase"
            || entry.type_name == "Dx11ShaderDatabase")
            && !entry.data.is_empty()
        {
            for (name, console_body) in meshconv::console_layouts(&entry.data) {
                if let Some(pc_body) = bfbc1::build_pc_layout_body(&console_body) {
                    let lower = name.to_ascii_lowercase();
                    if let Some(slash) = lower.iter().rposition(|&b| b == b'/')
                        && let Some(parent) = lower.get(..slash)
                    {
                        layouts
                            .entry(parent.to_vec())
                            .or_insert_with(|| (console_body.clone(), pc_body.clone()));
                    }
                    layouts.entry(lower).or_insert((console_body, pc_body));
                }
            }
        }
        if !entry.data.is_empty() && entry.name.to_ascii_lowercase().contains("wavedatasns") {
            let key = entry.name.replace('\\', "/").to_ascii_lowercase();
            streams.insert(key, entry.data.as_slice());
        }
    }
    if let Some(ext_arc) = opts.streaming_sounds {
        for entry in &ext_arc.entries {
            if !entry.data.is_empty() && entry.name.to_ascii_lowercase().contains("wavedatasns") {
                let key = entry.name.replace('\\', "/").to_ascii_lowercase();
                streams.entry(key).or_insert(entry.data.as_slice());
            }
        }
    }

    let results: Vec<(BundleEntry, EntryStatus)> = arc
        .entries
        .par_iter()
        .map(|entry| convert_one(entry, opts, &layouts, &streams))
        .collect();

    let mut report = BundlePortReport {
        total_entries: results.len(),
        ..BundlePortReport::default()
    };
    let mut entries = Vec::with_capacity(results.len());
    for (entry, status) in results {
        if is_pc_owned_partition(&entry.name) {
            report.dropped.push(entry.name);
            continue;
        }
        match status {
            EntryStatus::Converted(kind) => {
                report.converted += 1;
                *report.by_kind.entry(kind.to_owned()).or_insert(0) += 1;
            }
            EntryStatus::Passthrough => {
                report.passthrough += 1;
            }
            EntryStatus::Skipped(reason) => {
                report.skipped += 1;
                report.warnings.push((entry.name.clone(), reason));
            }
        }
        entries.push(entry);
    }

    let out_arc = Bundle {
        version: arc.version,
        layout: arc.layout,
        entries,
    };
    (out_arc, report)
}

/// Parses raw console `FbRB` bytes, ports all supported entries to PC format, and repacks the
/// resulting `FbRB` archive.
///
/// # Errors
/// Returns [`BundleIoError`] if parsing the input archive or packing the output archive fails.
pub fn port_fbrb_bytes(raw: &[u8], opts: &PortOptions<'_>) -> Result<(Vec<u8>, BundlePortReport), BundleIoError> {
    let arc = Bundle::parse(raw)?;
    let (ported, report) = port_archive(&arc, opts);
    let bytes = ported.to_bytes_zipped(opts.compress_output)?;
    Ok((bytes, report))
}

/// Why a bundle could not be read ([`FbrbError`]) or written ([`PackError`]).
#[derive(Debug, thiserror::Error)]
pub enum BundleIoError {
    /// The input bundle is damaged or could not be read.
    #[error(transparent)]
    Read(#[from] FbrbError),
    /// The output bundle could not be packed.
    #[error(transparent)]
    Write(#[from] PackError),
}

fn read_be_u32(d: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = d.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(b))
}

fn read_be_u16(d: &[u8], off: usize) -> Option<u16> {
    let b: [u8; 2] = d.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_be_bytes(b))
}

fn swap_u32_be_to_le_in_place(buf: &mut [u8]) {
    for chunk in buf.as_chunks_mut::<4>().0 {
        chunk.reverse();
    }
}

fn swap_u16_be_to_le_in_place(buf: &mut [u8]) {
    for chunk in buf.as_chunks_mut::<2>().0 {
        chunk.reverse();
    }
}

fn convert_anim_tree_info(d: &[u8]) -> Option<Vec<u8>> {
    let ver = read_be_u32(d, 0)?;
    let base = read_be_u32(d, 4)?;
    let s0 = read_be_u32(d, 8)? as usize;
    let s1 = read_be_u32(d, 12)? as usize;
    let s2 = read_be_u32(d, 16)? as usize;
    if ver != 6 || 20usize.saturating_add(s0).saturating_add(s1).saturating_add(s2) != d.len() {
        return None;
    }
    let mut pc = d.to_vec();
    swap_u32_be_to_le_in_place(&mut pc);

    // Walk Section 0 node pointer table (`0x18`: node_count, `0x24`: node_ptrs[])
    let sec0_end = 20 + s0;
    if s0 >= 16 && d.len() >= 0x24 {
        let node_cnt = read_be_u32(d, 0x18).unwrap_or(0) as usize;
        let mut node_offs: Vec<usize> = Vec::with_capacity(node_cnt.min(sec0_end / 4));
        for i in 0..node_cnt {
            let po = 0x24 + i * 4;
            if po + 4 > sec0_end {
                break;
            }
            if let Some(nptr) = read_be_u32(d, po)
                && nptr >= base
            {
                let noff = 0x14 + (nptr - base) as usize;
                if noff < sec0_end {
                    node_offs.push(noff);
                }
            }
        }
        for (idx, &noff) in node_offs.iter().enumerate() {
            // Node +0x14: 3 x u16 + 2 x u8
            if noff + 0x1C <= sec0_end {
                for k in 0..3 {
                    let o = noff + 0x14 + k * 2;
                    if let (Some(v), Some(dst)) = (read_be_u16(d, o), pc.get_mut(o..o + 2)) {
                        dst.copy_from_slice(&v.to_le_bytes());
                    }
                }
                if let (Some(src), Some(dst)) = (d.get(noff + 0x1A..noff + 0x1C), pc.get_mut(noff + 0x1A..noff + 0x1C))
                {
                    dst.copy_from_slice(src);
                }
            }
            // The record's typed fields and the elements of its arrays (the header's pairs and every u32 / f32
            // are right after the whole-record swap); BC1-FIX-08 replaced a u16 swap of everything past +0x3C,
            // which split the pairs' and the arrays' u32 / f32 words into exchanged halves.
            let next_off = node_offs.get(idx + 1).copied().unwrap_or(sec0_end);
            if next_off <= sec0_end {
                fix_anim_node_fields(d, &mut pc, noff, next_off);
                fix_anim_node_arrays(d, &mut pc, base, noff, next_off);
            }
        }
    }
    Some(pc)
}

/// The u16 words (child node indices and parameter indices) and the single bytes in each compiled node type's
/// fixed part, past the 0x20-byte header (spec formats/animtree.md ATREE-NODE-4). The whole-record u32 swap leaves a
/// pair of u16 words exchanged and a byte at the wrong place in its word, so these are rewritten from the console
/// bytes. Type 8 (`TripleStateNodeInfo`) has a different layout on BFBC1 and is rebuilt by [`relayout_triple_state`].
fn anim_node_u16_fields(ty: u32) -> (&'static [usize], &'static [usize]) {
    match ty {
        1 | 6 => (&[0x30, 0x32], &[]),
        2 => (&[0x3C, 0x3E], &[]),
        4 | 10 | 19 => (&[0x20, 0x22], &[]),
        5 => (&[0x24, 0x26], &[]),
        7 | 13 => (&[0x28, 0x2A, 0x2C, 0x2E], &[]),
        9 => (&[0x2C, 0x2E, 0x30, 0x32], &[]),
        11 => (&[0x20, 0x22, 0x24, 0x26, 0x28, 0x2A, 0x2C, 0x2E], &[]),
        12 => (&[0x20, 0x22, 0x24, 0x26, 0x28, 0x2A], &[]),
        14 | 21 => (&[0x20, 0x22, 0x24, 0x26], &[]),
        15 => (&[0x20, 0x22, 0x24], &[0x26, 0x27]),
        16 | 17 => (&[0xC4, 0xC6], &[]),
        24 => (&[0x70, 0x72], &[0x74, 0x75, 0x76, 0x77]),
        25 => (&[0x28, 0x2A], &[]),
        _ => (&[], &[]),
    }
}

/// The arrays a node type keeps behind (pointer, u32 count) pairs of its fixed part (ATREE-NODE-4): the pointer's
/// offset, the element size, and the element's u16 and u8 fields (every other word is a u32 or f32). Read from DICE's
/// PC trees against BFBC1's console trees, which lay them out alike (BC1-FIX-08, `atree_arrays.json`): the If node's
/// bool / int / float conditions (a parameter, a comparison byte, then the values), the Selector's groups (a child
/// and a parameter, then the float group's two limits), the switches' child lists, the Transition's (child, three
/// u32), the `RandomSelector`'s (two f32 times, a child, a u32) and the `XorSelector`'s (child, parameter).
fn anim_node_arrays(ty: u32) -> &'static [(usize, usize, &'static [usize], &'static [usize])] {
    match ty {
        2 => &[
            (0x20, 4, &[0], &[2, 3]),
            (0x28, 16, &[0], &[2, 3]),
            (0x30, 16, &[0], &[2, 3]),
        ],
        3 => &[
            (0x20, 2, &[0], &[]),
            (0x28, 4, &[0, 2], &[]),
            (0x30, 12, &[0, 2], &[]),
            (0x38, 12, &[0, 2], &[]),
        ],
        4 => &[(0x24, 2, &[0], &[])],
        6 | 7 => &[(0x20, 2, &[0], &[])],
        13 => &[(0x20, 16, &[0], &[])],
        23 => &[(0x20, 16, &[8], &[]), (0x28, 16, &[8], &[])],
        25 => &[(0x20, 4, &[0, 2], &[])],
        _ => &[],
    }
}

/// Rewrite the u16 / u8 fields of a node's array elements ([`anim_node_arrays`]) from the console bytes; an array
/// must lie inside the node's record.
fn fix_anim_node_arrays(d: &[u8], pc: &mut [u8], base: u32, noff: usize, next_off: usize) {
    let Some(ty) = read_be_u32(d, noff) else {
        return;
    };
    for &(field, esz, words, bytes) in anim_node_arrays(ty) {
        let (Some(ptr), Some(count)) = (read_be_u32(d, noff + field), read_be_u32(d, noff + field + 4)) else {
            continue;
        };
        if count == 0 || ptr < base {
            continue;
        }
        let start = 0x14 + (ptr - base) as usize;
        let len = esz.saturating_mul(count as usize);
        if start < noff + 0x20 || start.saturating_add(len) > next_off {
            continue;
        }
        for e in (start..start + len).step_by(esz) {
            for &f in words {
                if let (Some(v), Some(dst)) = (read_be_u16(d, e + f), pc.get_mut(e + f..e + f + 2)) {
                    dst.copy_from_slice(&v.to_le_bytes());
                }
            }
            for &f in bytes {
                if let (Some(&b), Some(dst)) = (d.get(e + f), pc.get_mut(e + f)) {
                    *dst = b;
                }
            }
        }
    }
}

/// Rewrite one node's typed u16 / u8 fields (and BFBC1's `TripleStateNodeInfo` and `TurnNodeInfo`) from the console
/// bytes `d` into `pc`.
fn fix_anim_node_fields(d: &[u8], pc: &mut [u8], noff: usize, next_off: usize) {
    let Some(ty) = read_be_u32(d, noff) else {
        return;
    };
    if ty == 8 {
        relayout_triple_state(d, pc, noff, next_off);
        return;
    }
    if ty == 22 {
        relayout_turn(d, pc, noff, next_off);
        return;
    }
    if ty == 16 {
        fix_weapon_hands_ik(d, pc, noff, next_off);
    }
    if ty == 4
        && noff + 0x34 <= next_off
        && let (Some(&invert), Some(dst)) = (d.get(noff + 0x30), pc.get_mut(noff + 0x30..noff + 0x34))
    {
        // BFBC1's `Invert` is a byte at +0x30 (BE word 0x01000000); BFBC2 reads a u32 (0 / 1, ATREE-NODE-4)
        dst.copy_from_slice(&u32::from(invert).to_le_bytes());
    }
    let (words, bytes) = anim_node_u16_fields(ty);
    for &f in words {
        let o = noff + f;
        if o + 2 <= next_off
            && let (Some(v), Some(dst)) = (read_be_u16(d, o), pc.get_mut(o..o + 2))
        {
            dst.copy_from_slice(&v.to_le_bytes());
        }
    }
    for &f in bytes {
        let o = noff + f;
        if o < next_off
            && let (Some(&b), Some(dst)) = (d.get(o), pc.get_mut(o))
        {
            *dst = b;
        }
    }
}

/// BFBC1's `TripleStateNodeInfo` (0x40 bytes) carries two floats before its children: +0x20
/// `PreNodeNormalizedBlendOutTime`, +0x24 `PostNodeNormalizedBlendOutTime`, then +0x28 / +0x2A / +0x2C / +0x2E the
/// pre, loop, post and else nodes, +0x30 `ActivateNodeParameter` and +0x32 `ContinuousTime`. BFBC2's runtime reads
/// the four children at +0x20 - +0x26, the parameter at +0x28 and the flags `CrossFadeEnabled` / `ContinuousTime` at
/// +0x2A / +0x2B (ATREE-NODE-4), so left in place the floats' halves became child indices far past the tree's nodes.
/// `CrossFadeEnabled` (BFBC2 only) stays off: DICE's own BFBC2 trees never set it (0 of the 2,511 `TripleState` nodes
/// of `mp_common` and `sp_common`), while BFBC1 gives 383 of its 877 a normalized blend-out time, a pattern DICE's
/// data has no counterpart for (BC1-FIX-08; BFBC2 fades by the header's blend times, ATREE-NODE-2).
fn relayout_triple_state(d: &[u8], pc: &mut [u8], noff: usize, next_off: usize) {
    if noff + 0x40 > next_off || next_off > d.len() || next_off > pc.len() {
        return;
    }
    let mut rec = [0u8; 0x20];
    for (k, dst) in rec.as_chunks_mut::<2>().0.iter_mut().take(5).enumerate() {
        if let Some(v) = read_be_u16(d, noff + 0x28 + k * 2) {
            *dst = v.to_le_bytes();
        }
    }
    // +0x0A CrossFadeEnabled: 0, as in every DICE node; BFBC1's blend-out times have no BFBC2 field
    rec[0x0B] = d.get(noff + 0x32).copied().unwrap_or(0);
    if let Some(dst) = pc.get_mut(noff + 0x20..noff + 0x40) {
        dst.copy_from_slice(&rec);
    }
}

/// `WeaponHandsIkNodeInfo` past its transforms and child (+0xC4): +0x114 / +0x115 two flag bytes (0x01 0x01 in DICE's
/// and BFBC1's nodes alike, so a u32 swap moved them to +0x116 / +0x117), and +0x110 a pointer to a (pointer, count)
/// array of 0x20-byte records whose +0x10 is a u16 (6 in DICE's 0x170-byte nodes, BE `00060000` in BFBC1's).
fn fix_weapon_hands_ik(d: &[u8], pc: &mut [u8], noff: usize, next_off: usize) {
    if noff + 0x118 > next_off {
        return;
    }
    for o in [noff + 0x114, noff + 0x115, noff + 0x116, noff + 0x117] {
        if let (Some(&b), Some(dst)) = (d.get(o), pc.get_mut(o)) {
            *dst = b;
        }
    }
    let base = read_be_u32(d, 4).unwrap_or(0);
    let off = |p: u32| (p >= base).then(|| 0x14 + (p - base) as usize);
    let Some(outer) = read_be_u32(d, noff + 0x110).filter(|&p| p != 0).and_then(off) else {
        return;
    };
    let (Some(start), Some(count)) = (
        read_be_u32(d, outer).and_then(off),
        read_be_u32(d, outer + 4).map(|c| c as usize),
    ) else {
        return;
    };
    if outer + 8 > next_off || start < noff + 0x118 || start.saturating_add(count.saturating_mul(0x20)) > next_off {
        return;
    }
    for e in (start..start + count * 0x20).step_by(0x20) {
        if let (Some(v), Some(dst)) = (read_be_u16(d, e + 0x10), pc.get_mut(e + 0x10..e + 0x12)) {
            dst.copy_from_slice(&v.to_le_bytes());
        }
    }
}

/// BFBC1's `TurnNodeInfo` names three children (`Idle`, `TurnLeft`, `TurnRight`, +0x20 - +0x24), three parameters
/// (speed, angle, time, +0x26 - +0x2A) and a float (+0x2C, 90.0). BFBC2's (0xF3E770) has four turn animations at
/// +0x20 - +0x26 (`TurnLeft`, `TurnRight`, `TurnLeftLong`, `TurnRightLong`: the short pair below 45 degrees of the
/// angle parameter at +0x2A, the long pair above), the speed, angle and time parameters at +0x28 - +0x2C. Left as it
/// was, BFBC1's speed parameter index became the fourth child and the float the time parameter. BFBC1 has no long
/// turns, so the long slots name its `Idle` (distinct from the short pair, whose weights the long branch clears).
fn relayout_turn(d: &[u8], pc: &mut [u8], noff: usize, next_off: usize) {
    if noff + 0x30 > next_off || next_off > d.len() || next_off > pc.len() {
        return;
    }
    let w = |o: usize| read_be_u16(d, noff + o).unwrap_or(0xFFFF);
    let (idle, left, right) = (w(0x20), w(0x22), w(0x24));
    let (speed, angle, time) = (w(0x26), w(0x28), w(0x2A));
    let words = [left, right, idle, idle, speed, angle, time, 0];
    if let Some(dst) = pc.get_mut(noff + 0x20..noff + 0x30) {
        for (chunk, v) in dst.as_chunks_mut::<2>().0.iter_mut().zip(words) {
            *chunk = v.to_le_bytes();
        }
    }
}

/// Convert an Xbox 360 `IrradianceVolume` resource to PC little-endian (`CV3`).
///
/// Swaps the 36-byte header (6 `f32` AABB bounds + 3 `u32` grid dimensions) from BE to LE while
/// preserving the trailing `dx * dy * dz` `u8` voxel bytes.
#[must_use]
pub fn convert_irradiance_volume(d: &[u8]) -> Vec<u8> {
    let mut pc = d.to_vec();
    if let Some(hdr) = pc.get_mut(..36) {
        swap_u32_be_to_le_in_place(hdr);
    }
    pc
}

/// Convert an Xbox 360 `OccluderMesh` resource to PC little-endian (`CV3`).
///
/// Layout: `0x00..0x18` 6 `f32` AABB, `0x18` `u32` payload size, `0x1C` `u16` vertex/index counts,
/// `0x20..0x2C` 3 `u32` relative offsets (`vert_off`, `idx_off`, `edge_off` relative to `0x1C`),
/// `0x2C..0x1C+idx_off` 32-bit words, and `0x1C+idx_off..` `u16` indices.
#[must_use]
pub fn convert_occluder_mesh(d: &[u8]) -> Vec<u8> {
    // 0x00..0x18: 6 f32 AABB; 0x18: u32 payload_size; 0x1C: u16 v_cnt, u16 i_cnt;
    // 0x20..0x2C: u32 vert_off, idx_off, edge_off (relative to 0x1C);
    // 0x1C+edge_off..0x1C+idx_off: u32/f32 words; 0x1C+idx_off..end: u16 indices.
    let mut pc = d.to_vec();
    if let Some(aabb_hdr) = pc.get_mut(..28) {
        swap_u32_be_to_le_in_place(aabb_hdr);
    }
    if let Some(counts) = pc.get_mut(28..32) {
        swap_u16_be_to_le_in_place(counts);
    }
    let idx_off = read_be_u32(d, 36).unwrap_or(0) as usize;
    if let Some(offs) = pc.get_mut(32..44) {
        swap_u32_be_to_le_in_place(offs);
    }
    let idx_abs = 28usize.saturating_add(idx_off).min(d.len());
    if let Some(words) = pc.get_mut(44..idx_abs) {
        swap_u32_be_to_le_in_place(words);
    }
    if let Some(indices) = pc.get_mut(idx_abs..) {
        swap_u16_be_to_le_in_place(indices);
    }
    pc
}

fn lookup_mesh_layout<'a>(
    layouts: &'a BTreeMap<Vec<u8>, (Vec<u8>, Vec<u8>)>,
    buf: &mut Vec<u8>,
    prefix: &[u8],
    name: &[u8],
    suffix: &[u8],
) -> Option<&'a (Vec<u8>, Vec<u8>)> {
    buf.clear();
    buf.extend_from_slice(prefix);
    buf.push(b'/');
    buf.extend_from_slice(name);
    buf.extend_from_slice(suffix);
    layouts.get(buf.as_slice())
}

/// Returns `true` if `name` is one of BF1943's native undergrowth mesh resources (`SCR4b` / `AUD-D5`:
/// `Objects/Undergrowth/Beach_grass_01_Mesh*` or `Objects/Undergrowth/Fern02_Mesh*`) that OPFOR's
/// `UG_STANDIN` step previously replaced with non-BF1943 1-part geometry.
#[must_use]
pub fn is_bf1943_undergrowth_mesh(name: &str) -> bool {
    let low = name.to_ascii_lowercase().replace('\\', "/");
    low.starts_with("objects/undergrowth/beach_grass_01_mesh") || low.starts_with("objects/undergrowth/fern02_mesh")
}

/// Summary of a [`port_bf1943_undergrowth_meshes`] run (`SCR4b`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UndergrowthPortReport {
    /// Undergrowth mesh resources converted from Xbox 360 -> PC LE (`RigidMeshSet`, `MeshData`, `SootMesh`).
    pub converted: usize,
    /// Undergrowth mesh resources that could not be converted (skipped).
    pub skipped: usize,
}

/// Ports BF1943's native 2-part undergrowth meshes (`Beach_grass_01_Mesh`, `Fern02_Mesh`) from Xbox
/// `levels-common-00.fbrb` into a PC BF1943 `level-00.fbrb` using `xbox_level`'s console shader
/// database for vertex layout resolution (`SCR4b` / `O6` out).
#[must_use]
pub fn port_bf1943_undergrowth_meshes(
    xbox_common: &Bundle,
    xbox_level: &Bundle,
    pc_level: &mut Bundle,
) -> UndergrowthPortReport {
    let mut layouts = LayoutMap::new();
    for entry in &xbox_level.entries {
        if matches!(
            entry.type_name.as_str(),
            "ShaderDatabase" | "Dx9ShaderDatabase" | "Dx10ShaderDatabase" | "Dx11ShaderDatabase"
        ) && !entry.data.is_empty()
        {
            for (name, console_body) in meshconv::console_layouts(&entry.data) {
                if let Some(pc_body) = bfbc1::build_pc_layout_body(&console_body) {
                    let lower = name.to_ascii_lowercase();
                    if let Some(slash) = lower.iter().rposition(|&b| b == b'/')
                        && let Some(parent) = lower.get(..slash)
                    {
                        layouts
                            .entry(parent.to_vec())
                            .or_insert_with(|| (console_body.clone(), pc_body.clone()));
                    }
                    layouts.entry(lower).or_insert((console_body, pc_body));
                }
            }
        }
    }

    let streams = StreamMap::new();
    let opts = PortOptions::default();
    let mut existing: HashMap<String, usize> = pc_level
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.name.to_ascii_lowercase().replace('\\', "/"), i))
        .collect();
    let mut rep = UndergrowthPortReport::default();

    for entry in &xbox_common.entries {
        if entry.flags == 0 || !is_bf1943_undergrowth_mesh(&entry.name) {
            continue;
        }
        let (converted_entry, status) = convert_one(entry, &opts, &layouts, &streams);
        match status {
            EntryStatus::Converted(_) | EntryStatus::Passthrough => {
                let key = converted_entry.name.to_ascii_lowercase().replace('\\', "/");
                if let Some(&idx) = existing.get(&key) {
                    if let Some(slot) = pc_level.entries.get_mut(idx) {
                        *slot = converted_entry;
                    }
                } else {
                    existing.insert(key, pc_level.entries.len());
                    pc_level.entries.push(converted_entry);
                }
                rep.converted += 1;
            }
            EntryStatus::Skipped(_) => {
                rep.skipped += 1;
            }
        }
    }
    rep
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dbx::{self, DbxFile, Element};

    /// Each game's profile flags (moved from `ports/bfbc1`'s facade test, round TEST-PRUNE2): BFBC1 upgrades its
    /// Frostbite 1.0 data and has no BFBC2 height field; BFBC2 the reverse; BF1943 neither.
    #[test]
    fn each_games_profile_flags() {
        for (game, upgrade, heightfield) in [
            (GameProfile::Bfbc1, true, false),
            (GameProfile::Bfbc2, false, true),
            (GameProfile::Bf1943, false, false),
        ] {
            let o = PortOptions::for_game(game, SourcePlatform::Xbox360);
            assert_eq!((o.game, o.platform), (game, SourcePlatform::Xbox360));
            assert_eq!(o.source_game, game.as_str());
            assert_eq!(
                (o.bfbc1_upgrade, o.bfbc2_heightfield),
                (upgrade, heightfield),
                "{game:?}"
            );
        }
    }

    /// A console `AnimTreeInfo` with two nodes: a BFBC1 `TripleStateNodeInfo` (two floats, then the pre / loop /
    /// post / else children 1, 1, 0xFFFF, 0xFFFF and parameter 3) and an `AutoEndingLoopNodeInfo` (child 0, else
    /// none, parameter 5, restart byte 1).
    #[test]
    #[allow(clippy::indexing_slicing)]
    fn anim_tree_info_rewrites_node_words_and_bfbc1_triple_state() {
        const BASE: u32 = 0x1000_0000;
        let mut a = vec![0u8; 0x90];
        a[0..4].copy_from_slice(&(BASE + 0x10).to_be_bytes());
        a[4..8].copy_from_slice(&2u32.to_be_bytes());
        a[0x10..0x14].copy_from_slice(&(BASE + 0x20).to_be_bytes());
        a[0x14..0x18].copy_from_slice(&(BASE + 0x60).to_be_bytes());
        let n0 = 0x20;
        a[n0..n0 + 4].copy_from_slice(&8u32.to_be_bytes());
        a[n0 + 0x14..n0 + 0x18].copy_from_slice(&[0, 0, 0xFF, 0xFF]);
        a[n0 + 0x1A] = 1;
        a[n0 + 0x20..n0 + 0x24].copy_from_slice(&0.35f32.to_be_bytes());
        a[n0 + 0x24..n0 + 0x28].copy_from_slice(&0.6f32.to_be_bytes());
        for (k, v) in [1u16, 1, 0xFFFF, 0xFFFF, 3].iter().enumerate() {
            a[n0 + 0x28 + k * 2..n0 + 0x2A + k * 2].copy_from_slice(&v.to_be_bytes());
        }
        let n1 = 0x60;
        a[n1..n1 + 4].copy_from_slice(&15u32.to_be_bytes());
        a[n1 + 0x14..n1 + 0x18].copy_from_slice(&[0, 1, 0, 0]);
        a[n1 + 0x1A] = 1;
        for (k, v) in [0u16, 0xFFFF, 5].iter().enumerate() {
            a[n1 + 0x20 + k * 2..n1 + 0x22 + k * 2].copy_from_slice(&v.to_be_bytes());
        }
        a[n1 + 0x26] = 1;
        let mut d = Vec::new();
        for v in [6u32, BASE, 0x90, 0, 0] {
            d.extend(v.to_be_bytes());
        }
        d.extend(&a);
        let pc = convert_anim_tree_info(&d).unwrap_or_default();
        let u16_at = |o: usize| u16::from_le_bytes([pc[20 + o], pc[21 + o]]);
        // TripleState: children at +0x20 - +0x26, parameter +0x28, CrossFadeEnabled +0x2A, ContinuousTime +0x2B
        assert_eq!(
            [
                u16_at(n0 + 0x20),
                u16_at(n0 + 0x22),
                u16_at(n0 + 0x24),
                u16_at(n0 + 0x26),
                u16_at(n0 + 0x28)
            ],
            [1, 1, 0xFFFF, 0xFFFF, 3]
        );
        assert_eq!((pc[20 + n0 + 0x2A], pc[20 + n0 + 0x2B]), (0, 0));
        assert!(pc[20 + n0 + 0x2C..20 + n0 + 0x40].iter().all(|&b| b == 0));
        // AutoEndingLoop: the words in place (not exchanged in pairs), the byte at +0x26
        assert_eq!(
            [u16_at(n1 + 0x20), u16_at(n1 + 0x22), u16_at(n1 + 0x24)],
            [0, 0xFFFF, 5]
        );
        assert_eq!(pc[20 + n1 + 0x26], 1);
        assert_eq!((u16_at(n1 + 0x14), u16_at(n1 + 0x16)), (1, 0));
    }

    #[test]
    #[allow(clippy::indexing_slicing)]
    fn anim_tree_info_ports_bfbc1_arrays_pairs_turn_and_invert() {
        const BASE: u32 = 0x1000_0000;
        let be16 = |a: &mut Vec<u8>, o: usize, v: u16| a[o..o + 2].copy_from_slice(&v.to_be_bytes());
        let be32 = |a: &mut Vec<u8>, o: usize, v: u32| a[o..o + 4].copy_from_slice(&v.to_be_bytes());
        let mut a = vec![0u8; 0x140];
        be32(&mut a, 0, BASE + 0x10);
        be32(&mut a, 4, 4);
        let (n0, n1, n2, n3) = (0x20usize, 0x70usize, 0xA0usize, 0xE0usize);
        for (k, n) in [n0, n1, n2, n3].into_iter().enumerate() {
            be32(&mut a, 0x10 + 4 * k, BASE + n as u32);
        }
        // If: one bool condition (parameter 5, value 1) at +0x40, one header pair (2, 7) at +0x48
        be32(&mut a, n0, 2);
        be32(&mut a, n0 + 4, BASE + (n0 + 0x48) as u32);
        be32(&mut a, n0 + 8, 1);
        be32(&mut a, n0 + 0x20, BASE + (n0 + 0x40) as u32);
        be32(&mut a, n0 + 0x24, 1);
        be16(&mut a, n0 + 0x3C, 1);
        be16(&mut a, n0 + 0x3E, 0xFFFF);
        be16(&mut a, n0 + 0x40, 5);
        a[n0 + 0x42] = 1;
        be32(&mut a, n0 + 0x48, 2);
        be32(&mut a, n0 + 0x4C, 7);
        // BFBC1 Turn: Idle 0x0B, TurnLeft 0x0C, TurnRight 0x0D; speed 5, angle 8, time 9; 90.0
        be32(&mut a, n1, 22);
        for (k, v) in [0x0Bu16, 0x0C, 0x0D, 5, 8, 9].into_iter().enumerate() {
            be16(&mut a, n1 + 0x20 + 2 * k, v);
        }
        be32(&mut a, n1 + 0x2C, 90.0f32.to_bits());
        // WeightFactor: child 3, Invert as BFBC1's byte
        be32(&mut a, n2, 4);
        be16(&mut a, n2 + 0x20, 3);
        a[n2 + 0x30] = 1;
        // RandomSelector: one random node (10.0 s, 20.0 s, node 7, 1) at +0x40
        be32(&mut a, n3, 23);
        be32(&mut a, n3 + 0x28, BASE + (n3 + 0x40) as u32);
        be32(&mut a, n3 + 0x2C, 1);
        be32(&mut a, n3 + 0x40, 10.0f32.to_bits());
        be32(&mut a, n3 + 0x44, 20.0f32.to_bits());
        be16(&mut a, n3 + 0x48, 7);
        be32(&mut a, n3 + 0x4C, 1);
        let mut d = Vec::new();
        for v in [6u32, BASE, a.len() as u32, 0, 0] {
            d.extend(v.to_be_bytes());
        }
        d.extend(&a);
        let pc = convert_anim_tree_info(&d).unwrap_or_default();
        let u16_at = |o: usize| u16::from_le_bytes([pc[20 + o], pc[21 + o]]);
        let u32_at = |o: usize| u32::from_le_bytes([pc[20 + o], pc[21 + o], pc[22 + o], pc[23 + o]]);
        // If: Then / Else in place, the condition's parameter and value byte, the pair as two u32
        assert_eq!((u16_at(n0 + 0x3C), u16_at(n0 + 0x3E)), (1, 0xFFFF));
        assert_eq!((u16_at(n0 + 0x40), pc[20 + n0 + 0x42], pc[20 + n0 + 0x43]), (5, 1, 0));
        assert_eq!((u32_at(n0 + 0x48), u32_at(n0 + 0x4C)), (2, 7));
        // Turn: left, right, then BFBC1's idle in the long slots; speed, angle, time
        let turn: Vec<u16> = (0..7).map(|k| u16_at(n1 + 0x20 + 2 * k)).collect();
        assert_eq!(turn, [0x0C, 0x0D, 0x0B, 0x0B, 5, 8, 9]);
        // WeightFactor: Invert a u32 1
        assert_eq!((u16_at(n2 + 0x20), u32_at(n2 + 0x30)), (3, 1));
        // RandomSelector: the times stay floats, the node a u16, the last word a u32
        assert_eq!(f32::from_bits(u32_at(n3 + 0x40)), 10.0);
        assert_eq!(f32::from_bits(u32_at(n3 + 0x44)), 20.0);
        assert_eq!((u16_at(n3 + 0x48), u32_at(n3 + 0x4C)), (7, 1));
    }

    /// FIX-01: a console bundle's `DefaultHaloAimer` (DICE's partition GUID, the pad's values) is left out of the PC
    /// bundle so `mp_common`'s serves; the game's other aimers (BF1943's beach and knife copies) are kept.
    #[test]
    fn console_default_halo_aimer_is_never_emitted() {
        let mut f = DbxFile::default();
        let part = Element::container(
            &mut f,
            "partition",
            &[("guid", "1F8A5AB4-5677-446C-A995-88588A409DBF")],
            Vec::new(),
        );
        f.roots.push(part);
        let aimer = dbx::write(&f).unwrap_or_default();
        let arc = Bundle::new(vec![
            BundleEntry::new(
                "Objects/soldiers/common/defaulthaloaimer.dbx",
                "<non-resource>",
                aimer.clone(),
            ),
            BundleEntry::new(
                "Objects/soldiers/common/beach/defaulthaloaimer.dbx",
                "<non-resource>",
                aimer.clone(),
            ),
            BundleEntry::new(
                "Objects/soldiers/common/defaultknifehaloaimer.dbx",
                "<non-resource>",
                aimer,
            ),
        ]);
        for game in [GameProfile::Bf1943, GameProfile::Bfbc1, GameProfile::Bfbc2] {
            let (out, report) = port_archive(&arc, &PortOptions::for_game(game, SourcePlatform::Xbox360));
            assert_eq!(
                report.dropped,
                ["Objects/soldiers/common/defaulthaloaimer.dbx"],
                "{game:?}"
            );
            let names: Vec<&str> = out.entries.iter().map(|e| e.name.as_str()).collect();
            assert_eq!(
                names,
                [
                    "Objects/soldiers/common/beach/defaulthaloaimer.dbx",
                    "Objects/soldiers/common/defaultknifehaloaimer.dbx"
                ],
                "{game:?}"
            );
        }
        assert!(is_pc_owned_partition("Objects\\Soldiers\\Common\\DefaultHaloAimer.dbx"));
        assert!(!is_pc_owned_partition("Objects/Soldiers/Common/DefaultHaloAimer.res"));
    }

    #[test]
    fn ports_mixed_fbrb_bundle_end_to_end() {
        // 1. Minimal 8x8 L8 XenonTexture
        let mut tex = Vec::new();
        for v in [3u32, 0, 10, 0, 8, 8, 0, 1] {
            tex.extend(v.to_be_bytes());
        }
        tex.extend([0u8; 60]);
        tex.extend(vec![7u8; 4096]);

        // 2. Binary DBX passthrough
        let mut f = DbxFile::default();
        let part = Element::container(&mut f, "partition", &[("guid", "TEST")], Vec::new());
        f.roots.push(part);
        let dbx_bytes = dbx::write(&f).unwrap_or_default();

        // 3. Deleted marker
        let arc = Bundle::new(vec![
            BundleEntry::new("textures/test.res", "XenonTexture", tex),
            BundleEntry::new("levels/test.dbx", "<non-resource>", dbx_bytes.clone()),
            BundleEntry::marker("deleted/slot"),
        ]);

        let raw_in = arc.to_bytes_zipped(false).ok();
        assert!(raw_in.is_some());
        if let Some(raw) = raw_in {
            let res = port_fbrb_bytes(&raw, &PortOptions::default()).ok();
            assert!(res.is_some());
            if let Some((out_bytes, report)) = res {
                assert_eq!(report.total_entries, 3);
                assert_eq!(report.converted, 1);
                assert_eq!(report.passthrough, 2);
                assert_eq!(report.skipped, 0);
                assert_eq!(report.by_kind.get("XenonTexture -> ITexture"), Some(&1));

                let reparsed = Bundle::parse(&out_bytes).ok();
                assert!(reparsed.is_some());
                if let Some(p) = reparsed {
                    assert_eq!(p.entries.first().map(|e| e.type_name.as_str()), Some("ITexture"));
                    assert_eq!(p.entries.first().map(|e| e.data.len()), Some(texture::HEADER + 64));
                    assert_eq!(p.entries.get(1).map(|e| e.data.as_slice()), Some(dbx_bytes.as_slice()));
                }
            }
        }
    }

    #[test]
    fn ports_bf1943_irradiance_and_occluder_to_pc_le() {
        // IrradianceVolume: 6 f32 AABB + 3 u32 dims (2x2x2) + 8 voxel bytes
        let mut irr = Vec::new();
        for f in [-1.0f32, -2.0, -3.0, 1.0, 2.0, 3.0] {
            irr.extend_from_slice(&f.to_be_bytes());
        }
        for dim in [2u32, 2, 2] {
            irr.extend_from_slice(&dim.to_be_bytes());
        }
        irr.extend_from_slice(&[10, 20, 30, 40, 50, 60, 70, 80]);

        // OccluderMesh: 6 f32 AABB + u32 payload_size + u16 v_cnt + u16 i_cnt + 3 u32 offsets + 3 f32 vert + 3 u16 idx
        let mut occ = Vec::new();
        for f in [-5.0f32, 0.0, -5.0, 5.0, 4.0, 5.0] {
            occ.extend_from_slice(&f.to_be_bytes());
        }
        occ.extend_from_slice(&34u32.to_be_bytes()); // payload_size
        occ.extend_from_slice(&1u16.to_be_bytes()); // v_cnt
        occ.extend_from_slice(&3u16.to_be_bytes()); // i_cnt
        occ.extend_from_slice(&16u32.to_be_bytes()); // vert_off (0x1C + 16 = 0x2C = 44)
        occ.extend_from_slice(&28u32.to_be_bytes()); // idx_off  (0x1C + 28 = 56)
        occ.extend_from_slice(&16u32.to_be_bytes()); // edge_off
        for f in [1.5f32, 2.5, 3.5] {
            occ.extend_from_slice(&f.to_be_bytes());
        }
        for idx in [0u16, 1, 2] {
            occ.extend_from_slice(&idx.to_be_bytes());
        }

        let arc = Bundle::new(vec![
            BundleEntry::new("objects/hut_irradiance.res", "IrradianceVolume", irr),
            BundleEntry::new("objects/hut_occludermesh.res", "OccluderMesh", occ),
        ]);
        let raw = arc.to_bytes_zipped(false).unwrap_or_default();
        let (out_bytes, report) = port_fbrb_bytes(&raw, &PortOptions::default()).unwrap_or_default();
        assert_eq!(report.converted, 2);
        assert_eq!(report.by_kind.get("IrradianceVolume -> PC"), Some(&1));
        assert_eq!(report.by_kind.get("OccluderMesh -> PC"), Some(&1));

        let parsed = Bundle::parse(&out_bytes).unwrap_or_default();
        let pc_irr = parsed.entries.first().map_or_default(|e| e.data.as_slice());
        assert_eq!(
            f32::from_le_bytes(pc_irr.get(0..4).and_then(|s| s.try_into().ok()).unwrap_or([0; 4])),
            -1.0
        );
        assert_eq!(
            u32::from_le_bytes(pc_irr.get(24..28).and_then(|s| s.try_into().ok()).unwrap_or([0; 4])),
            2
        );
        assert_eq!(pc_irr.get(36..44), Some([10, 20, 30, 40, 50, 60, 70, 80].as_slice()));

        let pc_occ = parsed.entries.get(1).map_or_default(|e| e.data.as_slice());
        assert_eq!(
            u16::from_le_bytes(pc_occ.get(28..30).and_then(|s| s.try_into().ok()).unwrap_or([0; 2])),
            1
        );
        assert_eq!(
            u16::from_le_bytes(pc_occ.get(30..32).and_then(|s| s.try_into().ok()).unwrap_or([0; 2])),
            3
        );
        assert_eq!(
            f32::from_le_bytes(pc_occ.get(44..48).and_then(|s| s.try_into().ok()).unwrap_or([0; 4])),
            1.5
        );
        assert_eq!(
            u16::from_le_bytes(pc_occ.get(56..58).and_then(|s| s.try_into().ok()).unwrap_or([0; 2])),
            0
        );
        assert_eq!(
            u16::from_le_bytes(pc_occ.get(60..62).and_then(|s| s.try_into().ok()).unwrap_or([0; 2])),
            2
        );
    }

    #[test]
    fn scr4b_undergrowth_mesh_filter_matches_beach_grass_and_fern02() {
        assert!(is_bf1943_undergrowth_mesh(
            "Objects/Undergrowth/Beach_grass_01_Mesh.res"
        ));
        assert!(is_bf1943_undergrowth_mesh(
            "Objects/Undergrowth/Beach_grass_01_Mesh_lod0_data.res"
        ));
        assert!(is_bf1943_undergrowth_mesh("Objects/Undergrowth/Fern02_Mesh.res"));
        assert!(is_bf1943_undergrowth_mesh(
            "Objects/Undergrowth/Fern02_Mesh_lod0_Soot.res"
        ));
        assert!(!is_bf1943_undergrowth_mesh("Objects/Undergrowth/Palm_01_Mesh.res"));
    }
}
