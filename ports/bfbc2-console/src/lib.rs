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

/// Canonical 14-stage console Onslaught pipeline (`OR13` -> `XM6`).
pub const ONSLAUGHT_STAGES: &[StageSpec] = &[
    StageSpec { index: 1, id: "extract", summary: "Extract Xbox 360 Onslaught DLC bundles" },
    StageSpec { index: 2, id: "deps", summary: "Resolve console-only bundle dependencies" },
    StageSpec { index: 3, id: "soldiers", summary: "Convert console Onslaught AI soldier partitions" },
    StageSpec { index: 4, id: "vehicles", summary: "Convert console Onslaught vehicle partitions" },
    StageSpec { index: 5, id: "markv", summary: "Port Mark V gunboat meshes, physics, and seats" },
    StageSpec { index: 6, id: "squads", summary: "Wire Onslaught AI squad spawns and fireteams" },
    StageSpec { index: 7, id: "shaders", summary: "Translate console-only & Mark V shaders (Dx9/10/11)" },
    StageSpec { index: 8, id: "sectoroff", summary: "Compute and inject HPD SectorOffsets" },
    StageSpec { index: 9, id: "cull", summary: "Rebuild level culltrees for Onslaught placements" },
    StageSpec { index: 10, id: "mode", summary: "Wire Onslaught game-mode logic and objectives" },
    StageSpec { index: 11, id: "loading", summary: "Stage Onslaught loading screens and descriptions" },
    StageSpec { index: 12, id: "loadset", summary: "Build per-level loadset and streaming manifests" },
    StageSpec { index: 13, id: "hud-icons-input", summary: "Graft Onslaught HUD, minimap icons, and input" },
    StageSpec { index: 14, id: "audit-napisal", summary: "Apply Napisal fixes and run OR13 parity audit" },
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
    ONSLAUGHT_LEVELS
        .iter()
        .find(|s| s.level.eq_ignore_ascii_case(name))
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
        let out_root = inp
            .out_levels_dir
            .as_deref()
            .unwrap_or(&inp.pc_onslaught_levels_dir);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn onslaught_catalog_and_stages_match_or13() {
        assert_eq!(ONSLAUGHT_LEVELS.len(), 4);
        assert!(find_level("ONS_MP_002").is_some_and(|s| s.has_mark_v && s.stock_base == "mp_002"));
        assert!(find_level("ons_mp_005").is_some_and(|s| !s.has_mark_v && s.stock_base == "mp_005"));
        assert!(find_level("mp_001").is_none());
        assert_eq!(ONSLAUGHT_STAGES.len(), 14);
        for (i, st) in ONSLAUGHT_STAGES.iter().enumerate() {
            assert_eq!(usize::from(st.index), i + 1);
        }
    }
}
