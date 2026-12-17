//! The stage table (round ISK-1a): one integer output version for each output-producing stage, reported by
//! `xenolith contract` as `stage_versions`, so an installer can key its caches on what a stage writes rather than on
//! the whole executable.
//!
//! A stage is a converter kind inside `port-fbrb` or a whole command. Its version goes up by one in the same commit
//! that changes the bytes the stage writes (`docs/how-to/bump-a-stage-version.md`). A change that alters no output
//! keeps the version. Ids are never reused or renamed: a retired stage leaves the table, and a new one starts at 1.
//!
//! Only the stages this build can run are reported: a build without the `frostbite` feature has none, and one without
//! `xma` leaves out the stages whose bytes depend on the XMA decoder. A consumer that finds a stage missing falls back
//! to keying on the executable's content (`build.exe_sha256`).

/// `stage_schema` in the contract: the meaning of `stage_versions` and `build`. It goes up only if their meaning
/// changes, never when a stage is added or bumped.
pub const STAGE_SCHEMA: u32 = 1;

/// The Cargo features a stage needs to be built in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needs {
    /// The `frostbite` feature.
    Frostbite,
    /// The `frostbite` and `xma` features (output made with the XMA decoder).
    FrostbiteXma,
}

impl Needs {
    /// Whether this build has the features.
    #[must_use]
    pub const fn built_in(self) -> bool {
        match self {
            Self::Frostbite => cfg!(feature = "frostbite"),
            Self::FrostbiteXma => cfg!(all(feature = "frostbite", feature = "xma")),
        }
    }
}

/// One output-producing stage.
#[derive(Clone, Copy, Debug)]
pub struct Stage {
    /// Stable id: lower-case letters and digits in words joined by `.` or `-`, starting with a letter.
    pub id: &'static str,
    /// Output version, from 1; bumped when the stage's output bytes change.
    pub version: u32,
    /// The features it needs.
    pub needs: Needs,
}

const fn stage(id: &'static str, version: u32, needs: Needs) -> Stage {
    Stage { id, version, needs }
}

use Needs::{Frostbite, FrostbiteXma};

/// Every stage, each with what it writes and the commands that run it (design: `docs/explanation/architecture.md`,
/// "Stage versions"). BF1943 and Onslaught stages join in round ISK-5.
pub const STAGES: &[Stage] = &[
    // FbRB bundle reader/writer: every bundle any command writes
    stage("fbrb.container", 1, Frostbite),
    // BFBC1 DBX schema rules and defaults (port-fbrb --game bfbc1, upgrade-dbx)
    stage("dbx.upgrade.bfbc1", 1, Frostbite),
    // BFBC1 cutscene partitions (port-fbrb --game bfbc1)
    stage("dbx.cutscene.bfbc1", 1, Frostbite),
    // animation trees (port-fbrb)
    stage("anim.tree", 1, Frostbite),
    // Xenos textures to PC textures (port-fbrb)
    stage("texture.x360", 1, Frostbite),
    // MeshData and mesh sets (port-fbrb)
    stage("mesh", 1, Frostbite),
    // Havok 5.5 to 6.5 physics (port-fbrb --havok-exe/--havok-template)
    stage("havok.550", 1, Frostbite),
    // terrain heightfields and layers (port-fbrb)
    stage("terrain", 1, Frostbite),
    // wave banks and .sns audio (port-fbrb, repack-sns)
    stage("wave", 1, FrostbiteXma),
    // sound templates and wires (port-fbrb, upgrade-bfbc1-sound-templates)
    stage("sound.template", 1, Frostbite),
    // Granny models and animations (port-fbrb)
    stage("granny", 1, Frostbite),
    // console shader databases stripped from level bundles (port-fbrb)
    stage("shaderdb.strip", 1, Frostbite),
    // BFBC1 level bundles without their common bundle's entries (dedup-fbrb)
    stage("dedup.bfbc1", 1, Frostbite),
    // LevelDescription and LevelListQuery in the startup bundle (register-level)
    stage("register-level", 1, Frostbite),
    // BFBC1 PC level shader databases (bfbc1-level-shaders, gunrack-shaders)
    stage("shaders.bfbc1-level", 1, Frostbite),
    // the Xenos microcode to HLSL translator every *-shaders command uses
    stage("xenos.hlsl", 1, Frostbite),
    // streaming_sounds as PC EA-XAS (port-streaming-sounds)
    stage("streaming.xma", 1, FrostbiteXma),
    // Kynapse .hpd in-place to runtime layout (upgrade-hpd)
    stage("hpd.upgrade", 1, Frostbite),
    // PathdataSectorOffsets partitions (make-sector-offsets)
    stage("sector-offsets", 1, Frostbite),
];

/// The stages this build can run, as `(id, version)`, in table order.
pub fn built_in() -> impl Iterator<Item = (&'static str, u32)> {
    STAGES.iter().filter(|s| s.needs.built_in()).map(|s| (s.id, s.version))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id_ok(id: &str) -> bool {
        id.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
            && id
                .split(['.', '-'])
                .all(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
    }

    #[test]
    fn ids_are_unique_and_well_formed() {
        let mut seen = std::collections::BTreeSet::new();
        for s in STAGES {
            assert!(id_ok(s.id), "bad stage id `{}`", s.id);
            assert!(seen.insert(s.id), "stage `{}` listed twice", s.id);
            assert!(s.version >= 1, "stage `{}` has version 0", s.id);
        }
        assert!(!id_ok("Dbx.upgrade") && !id_ok("a..b") && !id_ok("1x") && !id_ok("a_b"));
    }

    #[test]
    fn design_stages_are_present() {
        // INSTALL-STEP-KEYS-0 §2.1: the ids battlefield-opfor keys on; removing one breaks its cache keys
        for id in [
            "fbrb.container",
            "dbx.upgrade.bfbc1",
            "dbx.cutscene.bfbc1",
            "anim.tree",
            "texture.x360",
            "mesh",
            "havok.550",
            "terrain",
            "wave",
            "sound.template",
            "granny",
            "shaderdb.strip",
            "dedup.bfbc1",
            "register-level",
            "shaders.bfbc1-level",
            "xenos.hlsl",
            "streaming.xma",
            "hpd.upgrade",
            "sector-offsets",
        ] {
            assert!(STAGES.iter().any(|s| s.id == id), "stage `{id}` missing");
        }
    }

    #[test]
    fn built_in_follows_features() {
        let ids: Vec<&str> = built_in().map(|(id, _)| id).collect();
        assert_eq!(ids.contains(&"mesh"), cfg!(feature = "frostbite"));
        assert_eq!(ids.contains(&"wave"), cfg!(all(feature = "frostbite", feature = "xma")));
        assert_eq!(
            ids.contains(&"streaming.xma"),
            cfg!(all(feature = "frostbite", feature = "xma"))
        );
        let all = cfg!(all(feature = "frostbite", feature = "xma"));
        assert_eq!(ids.len() == STAGES.len(), all);
    }
}
