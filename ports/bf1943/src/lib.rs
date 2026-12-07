//! Battlefield 1943 / WW2 level build, shared bundles, native shader translation, and
//! native soldier sound port (`XM7` / `CV12b` / `CV12d`).
//!
//! Consolidates the four BF1943 multiplayer levels (`wake_island_s`, `guadal_canal`,
//! `iwo_jima_s`, `coral_sea`) and shared bundles (`ww2_common`, `mp_common`) behind a
//! single pure-Rust workspace crate in `xenolith/ports/bf1943` backed by `x360-frostbite`,
//! `x360-frostbite-shaders`, and `xenolith-ledger`.

pub mod families;
pub mod fire_inputs;
pub mod levelbuild;
pub mod leveldesc;
pub mod loadscreen;
pub mod made;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use x360_frostbite::fbrb::Bundle;
use x360_frostbite::wavport::{SoldierSoundReport, port_bf1943_soldier_sounds};
use x360_frostbite_shaders::bundles;

/// One Battlefield 1943 level descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bf1943LevelSpec {
    /// Level directory name (e.g. `"wake_island_s"`).
    pub level: &'static str,
    /// Human-readable map name.
    pub display_name: &'static str,
    /// Xbox 360 primary bundle filename (`reduced-level-00.fbrb` or `level-00.fbrb`).
    pub xbox_bundle: &'static str,
    /// Whether this map is air-superiority (`coral_sea`).
    pub air_superiority: bool,
}

/// The four playable Battlefield 1943 multiplayer levels.
pub const BF1943_LEVELS: &[Bf1943LevelSpec] = &[
    Bf1943LevelSpec {
        level: "wake_island_s",
        display_name: "Wake Island",
        xbox_bundle: "reduced-level-00.fbrb",
        air_superiority: false,
    },
    Bf1943LevelSpec {
        level: "guadal_canal",
        display_name: "Guadalcanal",
        xbox_bundle: "reduced-level-00.fbrb",
        air_superiority: false,
    },
    Bf1943LevelSpec {
        level: "iwo_jima_s",
        display_name: "Iwo Jima",
        xbox_bundle: "reduced-level-00.fbrb",
        air_superiority: false,
    },
    Bf1943LevelSpec {
        level: "coral_sea",
        display_name: "Coral Sea",
        xbox_bundle: "reduced-level-00.fbrb",
        air_superiority: true,
    },
];

/// Errors returned by the BF1943 port pipeline.
#[derive(Debug, thiserror::Error)]
pub enum Bf1943Error {
    /// Requested level is not one of the four BF1943 maps.
    #[error("unknown BF1943 level `{0}`")]
    UnknownLevel(String),
    /// Required input bundle is missing on disk.
    #[error("missing required bundle: {0}")]
    MissingBundle(PathBuf),
    /// Conversion, shader translation, or bundle I/O error.
    #[error("{0}")]
    Pipeline(String),
}

/// Inputs for running BF1943 level shader translation and native soldier sound porting (`XM7`).
#[derive(Debug, Clone)]
pub struct Bf1943PortInputs {
    /// Extracted Xbox 360 BF1943 `dist/xenon/levels/` directory.
    pub xbox_levels_dir: PathBuf,
    /// Target PC `modules/bf1943/levels/` directory.
    pub pc_levels_dir: PathBuf,
    /// Optional separate output `levels/` directory; when `None`, updates `pc_levels_dir`.
    pub out_levels_dir: Option<PathBuf>,
    /// Optional single-level filter (e.g. `Some("wake_island_s")`).
    pub only_level: Option<String>,
    /// Whether to translate weapon shaders too (`--weapons`).
    pub weapons: bool,
    /// Whether to port BF1943 native soldier sounds into `ww2_common/level-00.fbrb` (`CV12b`).
    pub port_soldier_sounds: bool,
}

/// Summary of a [`run_bf1943_port`] run.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Bf1943PortSummary {
    /// Levels whose Dx9/Dx10/Dx11 shader databases were translated.
    pub levels_translated: Vec<String>,
    /// Number of BF1943 soldier sound waves converted (`CV12b`).
    pub soldier_waves_converted: usize,
    /// Number of BF1943 soldier sound DBXs copied (`CV12b`).
    pub soldier_dbxs_copied: usize,
    /// Whether `DefaultSoldierSound_Vietnam.dbx` was rewired to BF1943's native chains.
    pub soldier_vietnam_rewired: bool,
}

/// The BF1943 port's data fixes made on a level's PC bundle as it is built (`bf1943-level-shaders`): the
/// countermeasure-button firings' input action by the seats that mount them ([`fire_inputs`], BF43-FIX-09). The
/// lines name each change and each countermeasure firing left as it is.
///
/// # Errors
/// A firing partition that does not parse or write.
pub fn level_edits(b: &mut Bundle) -> Result<Vec<String>, String> {
    let rep = fire_inputs::fix_bundle(b)?;
    let fixed = rep.fixed.into_iter().map(|f| {
        format!(
            "fire input: {} ({}) FireInputAction {} -> {}",
            f.entry, f.guid, f.from, f.to
        )
    });
    let left = rep.unresolved.into_iter().map(|u| {
        format!(
            "fire input left: {} ({}) countermeasure on {}, mounting seats {:?}",
            u.entry, u.guid, u.action, u.seats
        )
    });
    Ok(fixed.chain(left).collect())
}

/// Looks up a BF1943 level spec by name (case-insensitive).
#[must_use]
pub fn find_level(name: &str) -> Option<&'static Bf1943LevelSpec> {
    BF1943_LEVELS.iter().find(|s| s.level.eq_ignore_ascii_case(name))
}

/// Resolves an Xbox BF1943 level bundle path (`reduced-level-00.fbrb` with `level-00.fbrb` fallback).
#[must_use]
pub fn resolve_xbox_level_bundle(xbox_levels_dir: &Path, spec: &Bf1943LevelSpec) -> Option<PathBuf> {
    let dir = xbox_levels_dir.join(spec.level);
    let primary = dir.join(spec.xbox_bundle);
    if primary.is_file() {
        return Some(primary);
    }
    let fallback = dir.join("level-00.fbrb");
    fallback.is_file().then_some(fallback)
}

/// Ports BF1943 native soldier sounds (`CV12b`) and translates Dx9/Dx10/Dx11 shaders across one or
/// all four BF1943 levels (`XM7`).
///
/// # Errors
/// Returns [`Bf1943Error`] if a requested level is unknown, a required bundle is missing, or
/// translation/sound porting fails.
pub fn run_bf1943_port(inp: &Bf1943PortInputs, log: &mut dyn FnMut(&str)) -> Result<Bf1943PortSummary, Bf1943Error> {
    let selected: Vec<&Bf1943LevelSpec> = if let Some(ref lv) = inp.only_level {
        vec![find_level(lv).ok_or_else(|| Bf1943Error::UnknownLevel(lv.clone()))?]
    } else {
        BF1943_LEVELS.iter().collect()
    };

    let out_root = inp.out_levels_dir.as_deref().unwrap_or(&inp.pc_levels_dir);
    let mut summary = Bf1943PortSummary::default();

    // 1. Port native BF1943 soldier sounds into ww2_common/level-00.fbrb (CV12b)
    if inp.port_soldier_sounds {
        let xb_common = inp.xbox_levels_dir.join("levels-common-00.fbrb");
        let pc_ww2 = inp.pc_levels_dir.join("ww2_common").join("level-00.fbrb");
        if xb_common.is_file() && pc_ww2.is_file() {
            let xb_raw = fs::read(&xb_common)
                .map_err(|e| Bf1943Error::Pipeline(format!("read {}: {e}", xb_common.display())))?;
            let pc_raw =
                fs::read(&pc_ww2).map_err(|e| Bf1943Error::Pipeline(format!("read {}: {e}", pc_ww2.display())))?;
            let xb_arc = Bundle::parse(&xb_raw).map_err(|e| Bf1943Error::Pipeline(e.to_string()))?;
            let mut pc_arc = Bundle::parse(&pc_raw).map_err(|e| Bf1943Error::Pipeline(e.to_string()))?;
            let rep: SoldierSoundReport =
                port_bf1943_soldier_sounds(&xb_arc, &mut pc_arc).map_err(Bf1943Error::Pipeline)?;
            let out_ww2 = out_root.join("ww2_common").join("level-00.fbrb");
            if let Some(parent) = out_ww2.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| Bf1943Error::Pipeline(format!("mkdir {}: {e}", parent.display())))?;
            }
            let bytes = pc_arc
                .to_bytes_zipped(true)
                .map_err(|e| Bf1943Error::Pipeline(e.to_string()))?;
            fs::write(&out_ww2, &bytes)
                .map_err(|e| Bf1943Error::Pipeline(format!("write {}: {e}", out_ww2.display())))?;
            summary.soldier_waves_converted = rep.waves_converted;
            summary.soldier_dbxs_copied = rep.dbxs_copied;
            summary.soldier_vietnam_rewired = rep.vietnam_rewired;
            log(&format!(
                "CV12b ww2_common soldier sounds: {} waves converted ({} failed), {} dbxs, vietnam_rewired={}",
                rep.waves_converted, rep.waves_failed, rep.dbxs_copied, rep.vietnam_rewired
            ));
        }
    }

    // 2. Translate Dx9/Dx10/Dx11 level shaders for each selected BF1943 map
    let shared: Vec<PathBuf> = [
        inp.pc_levels_dir.join("ww2_common").join("level-00.fbrb"),
        inp.pc_levels_dir.join("mp_common").join("level-00.fbrb"),
        inp.xbox_levels_dir.join("levels-common-00.fbrb"),
    ]
    .into_iter()
    .filter(|p| p.is_file())
    .collect();

    let twins: HashSet<Vec<u8>> = HashSet::new();
    // DICE's own meshes the levels draw are found against DICE's mp_common (RX-BF43-4)
    let dice: Vec<PathBuf> = [inp.pc_levels_dir.join("mp_common").join("level-00.fbrb")]
        .into_iter()
        .filter(|p| p.is_file())
        .collect();
    for spec in selected {
        let xb = resolve_xbox_level_bundle(&inp.xbox_levels_dir, spec)
            .ok_or_else(|| Bf1943Error::MissingBundle(inp.xbox_levels_dir.join(spec.level).join(spec.xbox_bundle)))?;
        let pc = inp.pc_levels_dir.join(spec.level).join("level-00.fbrb");
        if !pc.is_file() {
            return Err(Bf1943Error::MissingBundle(pc));
        }
        let out = out_root.join(spec.level).join("level-00.fbrb");
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| Bf1943Error::Pipeline(format!("mkdir {}: {e}", parent.display())))?;
        }
        bundles::bf1943_level_with(
            &xb,
            &pc,
            &shared,
            &dice,
            &[],
            &out,
            inp.weapons,
            &twins,
            &mut level_edits,
            log,
        )
        .map_err(Bf1943Error::Pipeline)?;
        summary.levels_translated.push(spec.level.to_owned());
    }

    Ok(summary)
}

/// `OPFOR-CONTENT` `C7`: canonical BF1943 Pacific faction team 1 label (replaces leaked Vietnam team name).
pub const PACIFIC_TEAM1_NAME: &str = "USMC";
/// `OPFOR-CONTENT` `C7`: canonical BF1943 Pacific faction team 2 label (replaces leaked Vietnam team name).
pub const PACIFIC_TEAM2_NAME: &str = "IJN";

/// `OPFOR-CONTENT` `C7`: fallback PC input concept for stationary tripod / window MGs when the
/// Xbox DBX leaves an input concept null or unmapped (`ConceptFire` / `ConceptYaw` / `ConceptPitch`).
#[must_use]
pub fn resolve_mg_input_concept(concept: Option<&str>, axis: &str) -> &'static str {
    match concept.map(str::trim) {
        Some(c) if !c.is_empty() && !c.eq_ignore_ascii_case("ConceptUndefined") => {
            if c.eq_ignore_ascii_case("ConceptFire") {
                "ConceptFire"
            } else if c.eq_ignore_ascii_case("ConceptYaw") {
                "ConceptYaw"
            } else if c.eq_ignore_ascii_case("ConceptPitch") {
                "ConceptPitch"
            } else {
                "ConceptFire"
            }
        }
        _ => match axis {
            "yaw" => "ConceptYaw",
            "pitch" => "ConceptPitch",
            _ => "ConceptFire",
        },
    }
}

/// `OPFOR-CONTENT` `C9`: sanitize Havok `hkVector4` w-lane values (replaces NaN/Inf/denormal w-lanes
/// produced by Xbox-to-PC packfile conversion with `0.0` for directions or `1.0` for positions).
#[must_use]
pub fn sanitize_havok_w_lane(v: [f32; 4], is_position: bool) -> [f32; 4] {
    let w = if v[3].is_finite() && (v[3] == 0.0 || v[3].abs() >= 1e-6) {
        v[3]
    } else if is_position {
        1.0
    } else {
        0.0
    };
    [v[0], v[1], v[2], w]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bf1943_catalog_lists_all_four_maps() {
        assert_eq!(BF1943_LEVELS.len(), 4);
        assert!(find_level("WAKE_ISLAND_S").is_some_and(|s| !s.air_superiority));
        assert!(find_level("coral_sea").is_some_and(|s| s.air_superiority));
        assert!(find_level("sp_01").is_none());
    }

    #[test]
    fn opfor_content_c7_and_c9_helpers() {
        assert_eq!(PACIFIC_TEAM1_NAME, "USMC");
        assert_eq!(PACIFIC_TEAM2_NAME, "IJN");
        assert_eq!(resolve_mg_input_concept(None, "fire"), "ConceptFire");
        assert_eq!(resolve_mg_input_concept(Some("ConceptUndefined"), "yaw"), "ConceptYaw");
        assert_eq!(resolve_mg_input_concept(Some(""), "pitch"), "ConceptPitch");
        assert_eq!(
            sanitize_havok_w_lane([1.0, 2.0, 3.0, f32::NAN], true),
            [1.0, 2.0, 3.0, 1.0]
        );
        assert_eq!(
            sanitize_havok_w_lane([0.0, 1.0, 0.0, f32::INFINITY], false),
            [0.0, 1.0, 0.0, 0.0]
        );
        assert_eq!(
            sanitize_havok_w_lane([1.0, 0.0, 0.0, 1e-40], false),
            [1.0, 0.0, 0.0, 0.0]
        );
    }
}
