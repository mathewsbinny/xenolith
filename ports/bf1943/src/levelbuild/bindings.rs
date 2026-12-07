//! The WW2 level build's bindings: Project OPFOR's `wake_install.py` constants (Wake's) and
//! `ww2_level_install.bindings` (another BF1943 level's: its roots after Wake's, its own build folder, its sky dome),
//! as data for [`super::index`], [`super::levelfiles`] and [`super::closure`]. Paths are built on the player's game
//! folder and the WW2 build folder (`work\ww2`) given at run time.

use std::collections::HashMap;

use super::closure::ClosureSpec;
use super::index::OursSpec;
use super::levelfiles::{LevelSpec, RemapSpec};
use super::pjoin;

/// `WW2_LEVELS`: every WW2 level.
pub const WW2_LEVELS: [&str; 4] = ["wake_island_s", "guadal_canal", "iwo_jima_s", "coral_sea"];

/// `OURS`: our builds, earliest first (a later build of the same name wins).
pub const OURS: [&str; 24] = [
    "bf1943",
    "bf1943_jp_bazooka",
    "bf1943_vehicles",
    "bf1943_objects",
    "bf1943_fx",
    "wake",
    "material_grid",
    "wake/textures_bf1943",
    "m1897",
    "type38",
    "rifle_grenades",
    "rifle_grenades/firings",
    "shingunto",
    "scopes",
    "meshes",
    "weapons",
    "melee",
    "duplicates",
    "type100",
    "soldiers",
    "kits",
    "anims",
    "vo",
    "install_ports",
];

/// `TEAMS`: the level's teams pointed at the WW2 teams.
pub const TEAMS: [(&str, &str); 2] = [
    ("objects/teams/us", "Objects/Teams/WW2_US"),
    ("objects/teams/ru", "Objects/Teams/WW2_JP"),
];

/// `REMAP`: references our ports make to what BFBC2 has under another name (or not at all: `None`), in order.
pub const REMAP: [(&str, Option<&str>); 15] = [
    (
        "effects/weapons/muzzleflashes/m/effect_muzzle_cannon_1p_m_01",
        Some("fx/weapons/muzzleflashes/specific/fx_muzz_cannon_1p"),
    ),
    (
        "effects/weapons/muzzleflashes/l/effect_muzzleflashgeneric_l_01",
        Some("fx/weapons/muzzleflashes/specific/fx_muzz_cannon_3p"),
    ),
    (
        "effects/weapons/muzzleflashes/m/effect_muzzle_hmg",
        Some("fx/weapons/muzzleflashes/specific/fx_muzz_hmg_3p"),
    ),
    (
        "objects/beach_objects/sp11_godrays/godray02",
        Some("objects/levelspecific_objects/sp_11/sp11_godrays/sp11_godrays"),
    ),
    (
        "objects/beach_objects/sp11_godrays/godray02_mesh",
        Some("objects/levelspecific_objects/sp_11/sp11_godrays/sp11_godrays_mesh"),
    ),
    (
        "objects/beach_objects/radar_dish_skeleton",
        Some("objects/beach_objects/radar_dish_2/radar_dish_2_skeleton"),
    ),
    ("animations/settings/quality/1p/highestquality", None),
    ("characters/skeletons/ske01_lodsettings", None),
    ("materials/materials", None),
    ("textures/effects/emittersystem/defaultnormalmap", None),
    (
        "terrains/mp_005/textures/mp05_skydome",
        Some("terrains/mp_003/textures/mp03_sky_01"),
    ),
    (
        "terrains/mp_005/textures/mp05_skydome_a",
        Some("terrains/mp_003/textures/mp03_sky_01_m"),
    ),
    (
        "weather/wake_island/staticdata_wake/wake_clouds",
        Some("weather/r_mp03/staticdata_r_mp03/r_mp03_clouds"),
    ),
    (
        "weather/wake_island/staticdata_wake/wake_outdoorlight",
        Some("weather/r_mp03/staticdata_r_mp03/r_mp03_outdoorlight"),
    ),
    (
        "weather/wake_island/staticdata_wake/wake_fog",
        Some("weather/r_mp03/staticdata_r_mp03/r_mp03_fog"),
    ),
];

/// `PORTED_EFFECT_FALLBACKS`, sorted.
pub const PORTED_EFFECT_FALLBACKS: [&str; 3] = [
    "effects/weapons/muzzleflashes/l/effect_muzzleflashgeneric_l_01",
    "effects/weapons/muzzleflashes/m/effect_muzzle_cannon_1p_m_01",
    "effects/weapons/muzzleflashes/m/effect_muzzle_hmg",
];

/// `REMAP_REFS`: single references (partition/instance) to set (`None`: null).
pub const REMAP_REFS: [(&str, Option<&str>); 1] = [(
    "objects/weapons/handheld/bu_sni_m95/bu_sni_m95/f37060dd-ced0-458a-9329-4b06ececfd5b",
    None,
)];

/// `LOADED`: the bundles the level loads with it (relative to the game folder).
pub const LOADED: [&str; 8] = [
    "Package/levels/nam_common/level-00.fbrb",
    "Package/levels/nam_common/ingame-00.fbrb",
    "Package/levels/nam_common/loader-00.fbrb",
    "Dist/win32/levels/mp_common/level-00.fbrb",
    "Dist/win32/levels/mp_common/ingame-00.fbrb",
    "Dist/win32/levels/mp_common/loader-00.fbrb",
    "Package/async/startup-00.fbrb",
    "Dist/win32/async/startup-00.fbrb",
];

/// `MASKED_BY`: the bundle whose deleted markers hide names of `MASKED`'s.
pub const MASKED_BY: &str = "Package/levels/nam_common/level-00.fbrb";
/// `MASKED`.
pub const MASKED: [&str; 1] = ["Dist/win32/levels/mp_common/level-00.fbrb"];
/// `ROOT_DONOR`: the level whose root files (and emitter atlases' format) the WW2 levels take.
pub const ROOT_DONOR: (&str, &str) = ("mp_005", "Dist/win32/levels/mp_005/level-00.fbrb");
/// `ROOT_FILES`: the level-root files the engine finds by the level's name (`ROOT_DONOR`'s under the level's name).
pub const ROOT_FILES: [&str; 7] = [
    "shaders.dbx",
    "EmitterSystem.dbx",
    "EmitterTextureAlpha.dbx",
    "emittertexturealpha.res",
    "EmitterTextureNormals.dbx",
    "emittertexturenormals.res",
    "animationsoundmap.dbx",
];
/// `ROOT_FILE_DONORS`: a root file from another donor (file, (level, bundle relative to the game folder)).
pub const ROOT_FILE_DONORS: [(&str, (&str, &str)); 1] = [(
    "animationsoundmap.dbx",
    ("nam_mp_002cq", "Package/levels/nam_mp_002cq/level-00.fbrb"),
)];
/// `VO_LEVEL`.
pub const VO_LEVEL: &str = "Package/levels/nam_mp_002cq/level-00.fbrb";

/// `ww2_level_install.SKY_DOMES`: BF1943's sky dome of each level.
fn sky_dome(lv: &str) -> Option<&'static str> {
    Some(match lv {
        "wake_island_s" => "objects/beach_objects/skydome/skydome",
        "guadal_canal" => "objects/beach_objects/skydome/gc_skydome",
        "iwo_jima_s" => "objects/beach_objects/skydome/ij_skydome",
        "coral_sea" => "objects/beach_objects/skydome/cs_skydome",
        _ => return None,
    })
}

/// One level's bindings.
#[derive(Debug, Clone)]
pub struct Binding {
    /// The player's game folder.
    pub game: String,
    /// `W`: the WW2 build folder.
    pub w: String,
    /// `LV`.
    pub lv: String,
    /// `NAME`.
    pub name: String,
    /// `LEVEL`.
    pub level: String,
    /// `LEVEL_ROOT`: the level's build folder under `w` (Wake's `wake`).
    pub level_root: String,
    /// `OURS` with the level's roots.
    pub ours: Vec<String>,
    /// `SKIP`.
    pub skip: HashMap<String, Vec<String>>,
    /// `SKY_DOME`.
    pub sky_dome: String,
}

/// `ww2_level_install.ours_for`: `OURS` with another level's roots (its effects and objects after Wake's ported
/// builds, its level folder after Wake's, its grid and textures after Wake's, its install ports for Wake's).
fn ours_for(lv: &str) -> Vec<String> {
    let mut out = Vec::new();
    for r in OURS {
        if r == "install_ports" {
            out.push(format!("install_ports_{lv}"));
            continue;
        }
        out.push(r.to_owned());
        match r {
            "bf1943_fx" => {
                out.push(format!("{lv}_fx"));
                out.push(format!("{lv}_objects"));
            }
            "wake" => out.push(lv.to_owned()),
            "material_grid" => out.push(format!("material_grid_{lv}")),
            "wake/textures_bf1943" => out.push(format!("{lv}/textures_bf1943")),
            _ => {}
        }
    }
    out
}

impl Binding {
    /// The bindings of a WW2 level (`None`: not one).
    #[must_use]
    pub fn of(game: &str, w: &str, lv: &str) -> Option<Self> {
        let sky = sky_dome(lv)?;
        let level = format!("levels/{lv}");
        let mut skip: HashMap<String, Vec<String>> = HashMap::new();
        skip.insert(
            "wake".into(),
            vec![
                "textures_bf1943/".into(),
                "_work/".into(),
                "levels/wake_island_s/shaders/".into(),
            ],
        );
        skip.insert("duplicates".into(), vec!["hud/".into()]);
        skip.insert("rifle_grenades".into(), vec!["firings/".into()]);
        let wake = lv == "wake_island_s";
        if !wake {
            skip.insert(
                lv.to_owned(),
                vec!["textures_bf1943/".into(), "_work/".into(), format!("{level}/shaders/")],
            );
        }
        Some(Self {
            game: game.to_owned(),
            w: w.to_owned(),
            lv: lv.to_owned(),
            name: lv.to_uppercase(),
            level,
            level_root: if wake { "wake".into() } else { lv.to_owned() },
            ours: if wake {
                OURS.iter().map(|s| (*s).to_owned()).collect()
            } else {
                ours_for(lv)
            },
            skip,
            sky_dome: sky.to_owned(),
        })
    }

    /// A path in the game folder.
    #[must_use]
    pub fn game_path(&self, rel: &str) -> String {
        pjoin(&self.game, rel)
    }

    /// `WW2_LEVELS` as strings.
    #[must_use]
    pub fn ww2_levels() -> Vec<String> {
        WW2_LEVELS.iter().map(|s| (*s).to_owned()).collect()
    }

    /// `LOADED`.
    #[must_use]
    pub fn loaded(&self) -> Vec<String> {
        LOADED.iter().map(|p| self.game_path(p)).collect()
    }

    /// `MASKED`.
    #[must_use]
    pub fn masked(&self) -> Vec<String> {
        MASKED.iter().map(|p| self.game_path(p)).collect()
    }

    /// `our_files`' spec.
    #[must_use]
    pub fn ours_spec(&self) -> OursSpec {
        OursSpec {
            w: self.w.clone(),
            roots: self.ours.clone(),
            skip: self.skip.clone(),
            vietnam_vo: false,
            stock_over_ours: Vec::new(),
        }
    }

    /// `_remap_spec()`.
    #[must_use]
    pub fn remap_spec() -> RemapSpec {
        RemapSpec {
            remap: REMAP
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
                .collect(),
            fallbacks: PORTED_EFFECT_FALLBACKS.iter().map(|s| (*s).to_owned()).collect(),
            refs: REMAP_REFS
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
                .collect(),
        }
    }

    /// `edit_level`'s spec (the sky's Option B on: BF1943's dome kept; no testing aids; BF1943's voice-over).
    #[must_use]
    pub fn level_spec(&self) -> LevelSpec {
        LevelSpec {
            level: self.level.clone(),
            name: self.name.clone(),
            lv: self.lv.clone(),
            w: self.w.clone(),
            teams: TEAMS.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect(),
            sky_dome: self.sky_dome.clone(),
            keep_dome: true,
            vietnam_vo: false,
            vo_level: self.game_path(VO_LEVEL),
            test_drop: vec![String::new()],
            test_spawn: None,
        }
    }

    /// `closure`'s spec.
    #[must_use]
    pub fn closure_spec(&self) -> ClosureSpec {
        let mut roots: Vec<String> = WW2_LEVELS
            .iter()
            .filter(|l| **l != "wake_island_s")
            .map(|s| (*s).to_owned())
            .chain(["wake".to_owned()])
            .collect();
        roots.sort();
        ClosureSpec {
            game: self.game.clone(),
            w: self.w.clone(),
            level: self.level.clone(),
            lv: self.lv.clone(),
            ww2_levels: Self::ww2_levels(),
            level_build_roots: roots,
            level_root: self.level_root.clone(),
            loaded_bundles: self.loaded(),
            masked: self.masked(),
            masked_by: self.game_path(MASKED_BY),
        }
    }
}
