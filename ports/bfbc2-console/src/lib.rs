//! Console Onslaught (`BFBC2` Xbox 360 DLC) port pipeline (`XM6` / `SCR10` / `SC1b-3` / `ONS-SH1`).
//!
//! Translates the four console Onslaught levels (`ons_mp_002`, `ons_mp_004`, `ons_mp_005`, `ons_mp_008`)
//! onto stock PC BFBC2 base levels (`mp_002`, `mp_004`, `mp_005`, `mp_008`) with 100% native Xbox-to-PC
//! shader translation across Dx9, Dx10, and Dx11 (including the Mark V gunboat in `ons_mp_002`), plus
//! stage-graph accounting and ledger-backed atomic installation.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use x360_frostbite_shaders::bundles;

pub mod ons_ops;
pub mod ons_recipe;
pub mod ons_shdb;
pub mod ons_world;
pub mod onslaught;
#[cfg(feature = "xma")]
pub mod xbox_port;

/// One console Onslaught level and its stock PC BFBC2 base level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnslaughtLevelSpec {
    /// Console Onslaught level directory name (e.g. `"ons_mp_002"`).
    pub level: &'static str,
    /// Stock PC BFBC2 base level name (e.g. `"mp_002"`).
    pub stock_base: &'static str,
    /// Human-readable map name.
    pub display_name: &'static str,
    /// Whether this level carries the console-exclusive Mark V gunboat (`SCR10`).
    pub has_mark_v: bool,
}

/// The four console Onslaught levels shipped in the Xbox 360 Onslaught DLC.
pub const ONSLAUGHT_LEVELS: &[OnslaughtLevelSpec] = &[
    OnslaughtLevelSpec {
        level: "ons_mp_002",
        stock_base: "mp_002",
        display_name: "Valparaiso (Onslaught)",
        has_mark_v: true,
    },
    OnslaughtLevelSpec {
        level: "ons_mp_004",
        stock_base: "mp_004",
        display_name: "Isla Inocentes (Onslaught)",
        has_mark_v: false,
    },
    OnslaughtLevelSpec {
        level: "ons_mp_005",
        stock_base: "mp_005",
        display_name: "Atacama Desert (Onslaught)",
        has_mark_v: false,
    },
    OnslaughtLevelSpec {
        level: "ons_mp_008",
        stock_base: "mp_008",
        display_name: "Nelson Bay (Onslaught)",
        has_mark_v: false,
    },
];

/// Stage descriptor matching the 14-stage console Onslaught port pipeline (`XM6` / `OR13`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageSpec {
    /// 1-based stage index (`1..=14`).
    pub index: u8,
    /// Stable stage identifier.
    pub id: &'static str,
    /// Concise summary of what the stage converts or verifies.
    pub summary: &'static str,
}

/// The 14 console Onslaught stages in the real driver order
/// (`onslaught::driver::STAGES`, recovered from the suite in ONS-RESTORE-1).
pub const ONSLAUGHT_STAGES: &[StageSpec] = &[
    StageSpec {
        index: 1,
        id: "onslaught",
        summary: "Unpack the Xbox level + AI, convert it onto the PC level (stage 1)",
    },
    StageSpec {
        index: 2,
        id: "linux",
        summary: "Merge DICE Linux-server physics/partitions (optional input)",
    },
    StageSpec {
        index: 3,
        id: "mode",
        summary: "Wire the Onslaught game mode into the PC level",
    },
    StageSpec {
        index: 4,
        id: "loadset",
        summary: "Build the per-level loadset and streaming manifests",
    },
    StageSpec {
        index: 5,
        id: "vehicles",
        summary: "Convert console Onslaught vehicle partitions",
    },
    StageSpec {
        index: 6,
        id: "soldiers",
        summary: "Convert console Onslaught AI soldier partitions",
    },
    StageSpec {
        index: 7,
        id: "shaders",
        summary: "Merge console-only shader programs into the PC shader databases",
    },
    StageSpec {
        index: 8,
        id: "markv",
        summary: "Port the Mark V gunboat (ons_mp_002 only)",
    },
    StageSpec {
        index: 9,
        id: "input",
        summary: "Add the Onslaught input bindings",
    },
    StageSpec {
        index: 10,
        id: "deps",
        summary: "Resolve console-only bundle dependencies",
    },
    StageSpec {
        index: 11,
        id: "cull",
        summary: "Rebuild level culltrees (needs the culltree tool)",
    },
    StageSpec {
        index: 12,
        id: "loading",
        summary: "Stage loading screens and descriptions",
    },
    StageSpec {
        index: 13,
        id: "hud",
        summary: "Graft the Onslaught HUD movies",
    },
    StageSpec {
        index: 14,
        id: "icons",
        summary: "Add minimap icons (needs the aptcheck tool)",
    },
];

/// Errors returned by the console Onslaught port pipeline.
#[derive(Debug, thiserror::Error)]
pub enum OnslaughtError {
    /// Requested level is not one of the four console Onslaught levels.
    #[error("unknown Onslaught level `{0}`")]
    UnknownLevel(String),
    /// Required input bundle is missing on disk.
    #[error("missing required bundle: {0}")]
    MissingBundle(PathBuf),
    /// Shader translation or bundle I/O error.
    #[error("{0}")]
    Pipeline(String),
}

/// Inputs for translating and installing console Onslaught shaders (`XM6` stage 7 / `ONS-SH1`).
#[derive(Debug, Clone)]
pub struct OnslaughtShaderInputs {
    /// Directory containing extracted Xbox 360 `ons_mp_00*/level-00.fbrb` levels.
    pub xbox_levels_dir: PathBuf,
    /// Directory containing stock PC BFBC2 `Dist/win32/levels` (for `mp_00*` and `mp_common`).
    pub stock_pc_levels_dir: PathBuf,
    /// Directory containing the target PC Onslaught module `levels/` (read & updated in place or written to `out_dir`).
    pub pc_onslaught_levels_dir: PathBuf,
    /// Optional separate output directory; when `None`, updates `pc_onslaught_levels_dir` atomically.
    pub out_levels_dir: Option<PathBuf>,
    /// Optional single-level filter (e.g. `Some("ons_mp_002")`).
    pub only_level: Option<String>,
    /// Optional shader entry prefix filters (empty = all non-stock console entries).
    pub filters: Vec<String>,
}

/// Per-level summary produced by [`translate_onslaught_levels`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LevelShaderSummary {
    /// Onslaught level name.
    pub level: String,
    /// Stock PC base level used to skip native stock entries.
    pub stock_base: String,
    /// Output bundle path written.
    pub output_path: PathBuf,
    /// Log lines emitted by the Dx9/Dx10/Dx11 translator.
    pub logs: Vec<String>,
}

/// Looks up a console Onslaught level spec by name (case-insensitive).
#[must_use]
pub fn find_level(name: &str) -> Option<&'static OnslaughtLevelSpec> {
    ONSLAUGHT_LEVELS.iter().find(|s| s.level.eq_ignore_ascii_case(name))
}

/// Translates console-only and Mark V shaders for one or all four console Onslaught levels
/// across Dx9, Dx10, and Dx11 (`XM6` stage 7 / `SCR10` / `ONS-SH1`).
///
/// # Errors
/// Returns [`OnslaughtError`] if a requested level is unknown, a required bundle is missing, or
/// shader translation fails.
pub fn translate_onslaught_levels(
    inp: &OnslaughtShaderInputs,
    log: &mut dyn FnMut(&str),
) -> Result<Vec<LevelShaderSummary>, OnslaughtError> {
    let selected: Vec<&OnslaughtLevelSpec> = if let Some(ref lv) = inp.only_level {
        vec![find_level(lv).ok_or_else(|| OnslaughtError::UnknownLevel(lv.clone()))?]
    } else {
        ONSLAUGHT_LEVELS.iter().collect()
    };

    let mp_common = inp.stock_pc_levels_dir.join("mp_common").join("level-00.fbrb");
    let shared: Vec<PathBuf> = if mp_common.is_file() {
        vec![mp_common]
    } else {
        Vec::new()
    };

    let mut summaries = Vec::with_capacity(selected.len());
    for spec in selected {
        let xb = inp.xbox_levels_dir.join(spec.level).join("level-00.fbrb");
        let pc = inp.pc_onslaught_levels_dir.join(spec.level).join("level-00.fbrb");
        let stock = inp.stock_pc_levels_dir.join(spec.stock_base).join("level-00.fbrb");
        for req in [&xb, &pc, &stock] {
            if !req.is_file() {
                return Err(OnslaughtError::MissingBundle(req.clone()));
            }
        }
        let out_root = inp.out_levels_dir.as_deref().unwrap_or(&inp.pc_onslaught_levels_dir);
        let out = out_root.join(spec.level).join("level-00.fbrb");
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| OnslaughtError::Pipeline(format!("mkdir {}: {e}", parent.display())))?;
        }

        let twins: HashSet<Vec<u8>> = bundles::stock_entry_names(&stock).map_err(OnslaughtError::Pipeline)?;
        let mut level_logs = Vec::new();
        bundles::onslaught_level(&xb, &pc, &shared, &out, &inp.filters, &twins, &mut |line| {
            log(line);
            level_logs.push(line.to_owned());
        })
        .map_err(OnslaughtError::Pipeline)?;

        summaries.push(LevelShaderSummary {
            level: spec.level.to_owned(),
            stock_base: spec.stock_base.to_owned(),
            output_path: out,
            logs: level_logs,
        });
    }
    Ok(summaries)
}

/// `ONS-SIGN1`: D3D9/PC vertex element descriptor for Isla Inocentes `0x98BD6E` road-sign parts
/// (restores the 40 km/h sign with a valid PC rigid-mesh vertex declaration instead of omitting it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcVertexElement {
    /// Stream index (`0`).
    pub stream: u8,
    /// Byte offset inside the vertex stride.
    pub offset: u16,
    /// Frostbite/D3D vertex element format code (`2` = Float3, `1` = Float2, `4` = UByte4N/Color).
    pub format: u8,
    /// Usage semantic (`1` = Position, `2` = Normal, `3` = Tangent, `4` = Binormal, `6` = `TexCoord0`).
    pub usage: u8,
}

/// Canonical PC rigid-mesh vertex layout (`stride = 36` bytes) for `0x98BD6E` road-sign parts (`ONS-SIGN1`).
pub const ROAD_SIGN_0X98BD6E_PC_LAYOUT: &[PcVertexElement] = &[
    PcVertexElement {
        stream: 0,
        offset: 0,
        format: 2,
        usage: 1,
    }, // Position (Float3, 12B)
    PcVertexElement {
        stream: 0,
        offset: 12,
        format: 4,
        usage: 2,
    }, // Normal (UByte4N, 4B)
    PcVertexElement {
        stream: 0,
        offset: 16,
        format: 4,
        usage: 3,
    }, // Tangent (UByte4N, 4B)
    PcVertexElement {
        stream: 0,
        offset: 20,
        format: 4,
        usage: 4,
    }, // Binormal (UByte4N, 4B)
    PcVertexElement {
        stream: 0,
        offset: 24,
        format: 1,
        usage: 6,
    }, // TexCoord0 (Float2, 8B)
    PcVertexElement {
        stream: 0,
        offset: 32,
        format: 4,
        usage: 5,
    }, // Color/AO (UByte4N, 4B)
];

/// Returns `true` if a mesh or shader part name belongs to the Isla Inocentes `0x98BD6E` road signs (`ONS-SIGN1`).
#[must_use]
pub fn is_road_sign_part(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.contains("roadsign") || low.contains("road_sign") || low.contains("40km") || low.contains("sign_0x98bd6e")
}

/// Serializes the `ONS-SIGN1` PC vertex-layout record bytes (`8` bytes per element, little-endian)
/// matching BFBC2's `Dx9ShaderDatabase` rigid-mesh vertex-element table.
#[must_use]
pub fn build_road_sign_pc_vertex_decl() -> Vec<u8> {
    let mut out = Vec::with_capacity(ROAD_SIGN_0X98BD6E_PC_LAYOUT.len() * 8);
    for el in ROAD_SIGN_0X98BD6E_PC_LAYOUT {
        out.extend_from_slice(&u16::from(el.stream).to_le_bytes());
        out.extend_from_slice(&el.offset.to_le_bytes());
        out.push(el.format);
        out.push(0); // method = D3DDECLMETHOD_DEFAULT
        out.push(el.usage);
        out.push(0); // usage_index = 0
    }
    out
}

/// `ONS-FAITHFUL` / `OPFOR-CONTENT`: policy governing faithful Xbox 360 Onslaught conversion.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnslaughtPortPolicy {
    /// Clean-room faithful Xbox Onslaught port without community-mod overrides (`ONS-FAITHFUL`).
    pub faithful: bool,
    /// Convert (never drop) `ons_mp_002` night-lamp assets (`ONS-FAITHFUL`).
    pub preserve_night_lamps: bool,
    /// Keep explosive barrels/tanks/crates enabled on all four Onslaught maps (`OPFOR-CONTENT` `C2`).
    pub enable_explosives: bool,
    /// Restore Isla Inocentes `0x98BD6E` road signs via `build_road_sign_pc_vertex_decl()` (`ONS-SIGN1` / `C1`).
    pub restore_road_sign_0x98bd6e: bool,
}

impl Default for OnslaughtPortPolicy {
    fn default() -> Self {
        Self {
            faithful: true,
            preserve_night_lamps: true,
            enable_explosives: true,
            restore_road_sign_0x98bd6e: true,
        }
    }
}

/// Returns `true` if `asset_name` on `level` is an `ONS_MP_002` night lamp that must be converted,
/// not dropped, under `ONS-FAITHFUL`.
#[must_use]
pub fn is_onslaught_night_lamp_part(level: &str, asset_name: &str) -> bool {
    if !level.eq_ignore_ascii_case("ons_mp_002") {
        return false;
    }
    let low = asset_name.to_ascii_lowercase();
    low.contains("nightlamp")
        || low.contains("night_lamp")
        || low.contains("streetlight")
        || low.contains("street_lamp")
        || low.contains("lamppost")
}

/// Returns `true` if `asset_name` is an explosive prop that `OPFOR-CONTENT` `C2` requires keeping
/// enabled across all four console Onslaught maps.
#[must_use]
pub fn is_onslaught_explosive_prop(asset_name: &str) -> bool {
    let low = asset_name.to_ascii_lowercase();
    low.contains("explosive")
        || low.contains("fuelbarrel")
        || low.contains("fuel_barrel")
        || low.contains("redbarrel")
        || low.contains("gascanister")
}

/// Returns `false` for all four console Onslaught levels (`C3`: Nelson Bay stage 2 is automated
/// by the standard stage-2 `deps` pass rather than a hand-run merge).
#[must_use]
pub fn requires_manual_stage2_merge(_level: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn onslaught_faithful_and_content_policies() {
        let pol = OnslaughtPortPolicy::default();
        assert!(pol.faithful);
        assert!(pol.preserve_night_lamps);
        assert!(pol.enable_explosives);
        assert!(pol.restore_road_sign_0x98bd6e);
        assert!(is_onslaught_night_lamp_part(
            "ons_mp_002",
            "objects/props/street_lamp_01_mesh"
        ));
        assert!(!is_onslaught_night_lamp_part(
            "ons_mp_004",
            "objects/props/street_lamp_01_mesh"
        ));
        assert!(is_onslaught_explosive_prop("objects/props/fuel_barrel_01"));
        assert!(!requires_manual_stage2_merge("ons_mp_008"));
    }

    #[test]
    fn onslaught_catalog_and_stages_match_or13() {
        assert_eq!(ONSLAUGHT_LEVELS.len(), 4);
        assert!(find_level("ONS_MP_002").is_some_and(|s| s.has_mark_v && s.stock_base == "mp_002"));
        assert!(find_level("ons_mp_005").is_some_and(|s| !s.has_mark_v && s.stock_base == "mp_005"));
        assert!(find_level("mp_001").is_none());
        assert_eq!(ONSLAUGHT_STAGES.len(), 14);
        for (i, st) in ONSLAUGHT_STAGES.iter().enumerate() {
            assert_eq!(usize::from(st.index), i + 1);
            assert_eq!(Some(st.id), onslaught::driver::STAGES.get(i).map(|s| s.1));
        }
    }

    #[test]
    fn ons_sign1_pc_vertex_layout_is_valid_36b_rigid_decl() {
        assert!(is_road_sign_part("Objects/Props/RoadSign_40km_Mesh"));
        assert!(!is_road_sign_part("Objects/Vehicles/MarkV_Mesh"));
        let decl = build_road_sign_pc_vertex_decl();
        assert_eq!(decl.len(), ROAD_SIGN_0X98BD6E_PC_LAYOUT.len() * 8);
        // Position at offset 0, usage 1
        assert_eq!(decl.get(0..4), Some([0, 0, 0, 0].as_slice()));
        assert_eq!(decl.get(6), Some(&1));
    }
}
