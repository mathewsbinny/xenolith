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
//!
//! Round ISK-1b adds what keeps the versions honest:
//! - each stage (and each validator in [`CHECKS`]) names the source files that implement it ([`Stage::sources`]);
//!   `tests/stage_sources.rs` hashes them against `tests/data/stage_sources.lock` and fails when one changes without a
//!   bump or a recorded `no-output-change` line, and fails on a converter source file that no owner claims and
//!   [`UNSTAGED`] does not list;
//! - `tests/stage_goldens.rs` runs each stage twice on synthetic fixtures (byte-equal, the determinism proof) and
//!   fails when an output hash changes while the stage's version did not;
//! - [`Stage::early_cutoff`] is false for a stage whose output is not proven deterministic, and `contract` lists those
//!   stages, so a consumer never skips the steps after one because its output hash matched.

/// `stage_schema` in the contract: the meaning of `stage_versions`, `check_versions`, `stage_no_early_cutoff` and
/// `build`. It goes up only if their meaning changes, never when a stage or check is added or bumped.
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
    /// Whether the stage's output is proven deterministic (same input, same bytes: `tests/stage_goldens.rs` and
    /// round ISK-1b's retail runs), so a consumer may skip the steps after it when its output hash is unchanged.
    pub early_cutoff: bool,
    /// The source files that implement it: workspace-relative globs (`*` within a path segment, `**` any number of
    /// segments; a leading `!` excludes), in groups so shared code is listed once. Shared code maps to every stage
    /// that uses it.
    #[allow(dead_code, reason = "read by tests/stage_sources.rs")]
    pub sources: &'static [&'static [&'static str]],
}

/// One validator: a read-only check of a stage's output. A bumped check re-validates cached outputs (a cheap
/// read-back) and re-converts only what fails; it never invalidates an output by itself.
#[derive(Clone, Copy, Debug)]
pub struct Check {
    /// Stable id, the same form as a stage's.
    pub id: &'static str,
    /// Version, from 1; bumped when the check accepts or refuses anything differently.
    pub version: u32,
    /// The features it needs.
    pub needs: Needs,
    /// Its source files, as [`Stage::sources`].
    #[allow(dead_code, reason = "read by tests/stage_sources.rs")]
    pub sources: &'static [&'static [&'static str]],
}

const fn stage(id: &'static str, version: u32, needs: Needs, sources: &'static [&'static [&'static str]]) -> Stage {
    Stage {
        id,
        version,
        needs,
        early_cutoff: true,
        sources,
    }
}

use Needs::{Frostbite, FrostbiteXma};

// Shared source groups (each maps to every stage that uses it).

/// The `FbRB` bundle reader and writer.
const FBRB: &[&str] = &[
    "engines/frostbite-core/src/fbrb/**",
    "engines/frostbite-core/src/zlib.rs",
    "engines/frostbite-core/src/lib.rs",
];
/// The DBX reader, writer and editor.
const DBX: &[&str] = &[
    "engines/frostbite-core/src/dbx/**",
    "engines/frostbite-core/src/dbxedit/**",
    "engines/frostbite-core/src/varint.rs",
    "engines/frostbite-core/src/xmlinst.rs",
];
/// The BFBC1 DBX upgrader (schema rules, cutscene partitions, sound-template wires, sector offsets) and its helpers.
const BFBC1_DBX: &[&str] = &[
    "engines/frostbite/src/bfbc1/dbx.rs",
    "engines/frostbite/src/bfbc1/mod.rs",
    "engines/frostbite/src/dbxvalues.rs",
];
/// `port-fbrb`'s per-entry dispatch (the inline kinds live in it too).
const PORT: &[&str] = &["engines/frostbite/src/bundle_port.rs"];
/// `MeshData`, mesh sets and the shared mesh math (with the terrain helpers and PC vertex layouts they call).
const MESH: &[&str] = &[
    "engines/frostbite/src/mesh.rs",
    "engines/frostbite/src/meshconv.rs",
    "engines/frostbite/src/meshdata.rs",
    "engines/frostbite/src/terrain.rs",
    "engines/frostbite/src/bfbc1/terrain.rs",
    "engines/frostbite/src/bfbc1/mod.rs",
];
/// Audio: Wave headers, EA-XAS, frames and SNS banks.
const AUDIO: &[&str] = &[
    "engines/frostbite/src/audio.rs",
    "engines/frostbite/src/audioframe.rs",
    "engines/frostbite/src/wave.rs",
    "engines/frostbite/src/wavport.rs",
    "engines/frostbite/src/sns.rs",
    "platform/x360-xma/src/**",
];
/// The Xenos microcode parser and HLSL translator.
const XENOS: &[&str] = &["platform/x360-xenos-shader/src/**"];

/// Every stage, each with what it writes and the commands that run it (design: `docs/explanation/architecture.md`,
/// "Stage versions"). BF1943 and Onslaught stages join in round ISK-5.
pub const STAGES: &[Stage] = &[
    // FbRB bundle reader/writer: every bundle any command writes
    stage("fbrb.container", 1, Frostbite, &[FBRB]),
    // BFBC1 DBX schema rules and defaults (port-fbrb --game bfbc1, upgrade-dbx)
    stage("dbx.upgrade.bfbc1", 1, Frostbite, &[DBX, BFBC1_DBX]),
    // BFBC1 cutscene partitions (port-fbrb --game bfbc1)
    stage("dbx.cutscene.bfbc1", 1, Frostbite, &[DBX, BFBC1_DBX]),
    // animation trees (port-fbrb)
    stage("anim.tree", 1, Frostbite, &[PORT]),
    // Xenos textures to PC textures (port-fbrb)
    stage(
        "texture.x360",
        1,
        Frostbite,
        &[&["engines/frostbite/src/texture.rs", "platform/x360-xenos-texture/src/**"]],
    ),
    // MeshData and mesh sets (port-fbrb)
    stage("mesh", 1, Frostbite, &[MESH]),
    // Havok 5.5 to 6.5 physics (port-fbrb --havok-exe/--havok-template)
    stage(
        "havok.550",
        1,
        Frostbite,
        &[
            &[
                "engines/frostbite/src/bfbc1/havok.rs",
                "engines/frostbite/src/bfbc1/mod.rs",
                "engines/frostbite/src/havok_port.rs",
                "engines/frostbite/src/hkclasses.rs",
                "middleware/havok/src/**",
            ],
            MESH,
        ],
    ),
    // terrain heightfields and layers (port-fbrb)
    stage(
        "terrain",
        1,
        Frostbite,
        &[
            &[
                "engines/frostbite/src/terrain.rs",
                "engines/frostbite/src/bfbc1/terrain.rs",
                "engines/frostbite/src/bfbc1/mod.rs",
            ],
            MESH,
        ],
    ),
    // wave banks and .sns audio (port-fbrb, repack-sns)
    stage("wave", 1, FrostbiteXma, &[AUDIO, DBX]),
    // sound templates and wires (port-fbrb, upgrade-bfbc1-sound-templates)
    stage("sound.template", 1, Frostbite, &[DBX, BFBC1_DBX]),
    // Granny models and animations (port-fbrb)
    stage("granny", 1, Frostbite, &[&["middleware/granny/src/**"]]),
    // console shader databases stripped from level bundles (port-fbrb)
    stage(
        "shaderdb.strip",
        1,
        Frostbite,
        &[&["engines/frostbite/src/shader_db.rs"], XENOS],
    ),
    // BFBC1 level bundles without their common bundle's entries (dedup-fbrb)
    stage(
        "dedup.bfbc1",
        1,
        Frostbite,
        &[
            &[
                "engines/frostbite/src/bfbc1/dedup.rs",
                "engines/frostbite/src/bfbc1/variant.rs",
                "engines/frostbite/src/bfbc1/mod.rs",
                "engines/frostbite/src/meshdata.rs",
                "apps/xenolith/src/cli.rs",
            ],
            DBX,
        ],
    ),
    // LevelDescription and LevelListQuery in the startup bundle (register-level)
    stage(
        "register-level",
        1,
        Frostbite,
        &[&["apps/xenolith/src/cli.rs", "ports/bf1943/src/leveldesc.rs"], DBX],
    ),
    // BFBC1 PC level shader databases (bfbc1-level-shaders, gunrack-shaders)
    stage(
        "shaders.bfbc1-level",
        1,
        Frostbite,
        &[
            &[
                "engines/frostbite-shaders/src/**",
                "!engines/frostbite-shaders/src/meshview/**",
                "!engines/frostbite-shaders/src/meshport.rs",
                "!engines/frostbite-shaders/src/meshindex.rs",
                "engines/frostbite/src/meshdata.rs",
                "apps/xenolith/src/cli.rs",
            ],
            DBX,
        ],
    ),
    // the Xenos microcode to HLSL translator every *-shaders command uses
    stage(
        "xenos.hlsl",
        1,
        Frostbite,
        &[XENOS, &["engines/frostbite-shaders/src/translate.rs"]],
    ),
    // streaming_sounds as PC EA-XAS (port-streaming-sounds)
    stage("streaming.xma", 1, FrostbiteXma, &[AUDIO]),
    // Kynapse .hpd in-place to runtime layout (upgrade-hpd)
    stage(
        "hpd.upgrade",
        1,
        Frostbite,
        &[&[
            "engines/frostbite/src/bfbc1/hpd.rs",
            "engines/frostbite/src/bfbc1/mod.rs",
        ]],
    ),
    // PathdataSectorOffsets partitions (make-sector-offsets)
    stage("sector-offsets", 1, Frostbite, &[DBX, BFBC1_DBX]),
    // APT movies (BIGF) big- to little-endian (port-fbrb SwfMovie / Apt entries) (ISK-1b)
    stage(
        "apt.bigf",
        1,
        Frostbite,
        &[&[
            "engines/frostbite/src/apt.rs",
            "engines/frostbite-core/src/apt.rs",
            "engines/frostbite-core/src/aptmodel.rs",
            "engines/frostbite-core/src/aptscan.rs",
            "engines/frostbite-core/src/bigf.rs",
        ]],
    ),
    // the Onslaught Xbox world route's level partition: the world swap, then the string table compacted (ons-recipe
    // derive --world xbox; ONS-PORT-01f, ONS-COMPACT-1). The rest of the Onslaught port joins in round ISK-5.
    stage(
        "onslaught.world",
        1,
        Frostbite,
        &[&["ports/bfbc2-console/src/ons_world.rs"], DBX],
    ),
    // port-fbrb's dispatch and option wiring, and the small kinds it converts inline: AimAnimation, WeatherSystem,
    // IrradianceVolume, OccluderMesh (ISK-1b)
    stage(
        "port.inline",
        1,
        Frostbite,
        &[
            &[
                "engines/frostbite/src/aimanim.rs",
                "engines/frostbite/src/lib.rs",
                "apps/xenolith/src/cli.rs",
            ],
            PORT,
        ],
    ),
];

/// Every validator, versioned apart from the stages (INSTALL-STEP-KEYS-0 §2.1). BC1-ANIM's anim-tree read-back joins
/// when it merges.
pub const CHECKS: &[Check] = &[
    // level partitions hiding common ones, and the references left null (shadow-check)
    Check {
        id: "shadow-check",
        version: 1,
        needs: Frostbite,
        sources: &[&["engines/frostbite/src/bfbc1/variant.rs"], FBRB, DBX],
    },
];

/// Converter-crate source files no stage or check owns, with the reason. A file listed here and claimed by an owner
/// fails the tripwire too. Test-only files (a `#[cfg(test)]` module's `#[path]` file) need no entry: the tripwire
/// skips them.
#[allow(dead_code, reason = "read by tests/stage_sources.rs")]
pub const UNSTAGED: &[(&str, &str)] = &[
    ("apps/xenolith/src/stages.rs", "this table: its versions are the record"),
    ("apps/xenolith/src/main.rs", "entry point"),
    ("apps/xenolith/src/app.rs", "GUI"),
    (
        "apps/xenolith/src/pipeline.rs",
        "GUI batch conversion (no installer runs it)",
    ),
    ("apps/xenolith/src/task.rs", "GUI"),
    ("apps/xenolith/src/theme.rs", "GUI"),
    ("engines/frostbite-shaders/src/meshview/**", "GUI mesh viewer"),
    (
        "engines/frostbite-shaders/src/meshport.rs",
        "BF1943 meshes and the mesh viewer (ISK-5)",
    ),
    ("engines/frostbite-shaders/src/meshindex.rs", "the mesh viewer's index"),
    (
        "platform/xenolith-ledger/src/**",
        "install ledger and hashing: no converter output",
    ),
    (
        "platform/x360-containers/src/**",
        "STFS / XEX / XISO readers: inspection and BF1943 menus",
    ),
    ("ports/bfbc1/src/**", "facade crate the app does not link"),
    ("ports/bfbc2-console/src/**", "Onslaught (ISK-5)"),
    (
        "!ports/bfbc2-console/src/ons_world.rs",
        "onslaught.world's (a leading `!` takes a file back out)",
    ),
    ("ports/bf1943/src/**", "BF1943 (ISK-5)"),
    (
        "!ports/bf1943/src/leveldesc.rs",
        "register-level's (a leading `!` takes a file back out)",
    ),
    ("engines/frostbite/src/dbxcatalogue.rs", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/dbxcatalogue/**", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/dbxport/**", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/decimate.rs", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/effectport.rs", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/eigh3.rs", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/emitteratlas.rs", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/menu_export.rs", "BF1943 menus (ISK-5)"),
    ("engines/frostbite/src/menu_port.rs", "BF1943 menus (ISK-5)"),
    ("engines/frostbite/src/physmat.rs", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/picture/**", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/pyfmt.rs", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/shapes.rs", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/skinmesh.rs", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/soundport.rs", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/texcheck.rs", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/texwrite.rs", "BF1943 (ISK-5)"),
    ("engines/frostbite/src/pe.rs", "PE reader no command uses"),
    (
        "platform/xenolith-recipe/src/**",
        "recipe format and assembler: a library bfo's Setup links, the exe runs none of it yet (stage \
         recipe.assemble joins the table with ONS-PORT-01e/01g)",
    ),
    (
        "engines/frostbite-recipe/src/**",
        "the recipe assembler's FbRB container: a library, as xenolith-recipe",
    ),
];

/// The workspace folders whose crates' `src/**/*.rs` the tripwire covers.
#[allow(dead_code, reason = "read by tests/stage_sources.rs")]
pub const SOURCE_ROOTS: &[&str] = &["apps", "engines", "middleware", "platform", "ports"];

/// The stages this build can run, as `(id, version)`, in table order.
pub fn built_in() -> impl Iterator<Item = (&'static str, u32)> {
    STAGES.iter().filter(|s| s.needs.built_in()).map(|s| (s.id, s.version))
}

/// The checks this build can run, as `(id, version)`, in table order.
pub fn checks_built_in() -> impl Iterator<Item = (&'static str, u32)> {
    CHECKS.iter().filter(|c| c.needs.built_in()).map(|c| (c.id, c.version))
}

/// The built-in stages whose output is not proven deterministic: a consumer re-runs everything after them.
pub fn no_early_cutoff() -> impl Iterator<Item = &'static str> {
    STAGES
        .iter()
        .filter(|s| s.needs.built_in() && !s.early_cutoff)
        .map(|s| s.id)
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
        let all = STAGES
            .iter()
            .map(|s| (s.id, s.version, s.sources))
            .chain(CHECKS.iter().map(|c| (c.id, c.version, c.sources)));
        for (id, version, sources) in all {
            assert!(id_ok(id), "bad id `{id}`");
            assert!(
                seen.insert(id),
                "`{id}` listed twice (stage and check ids share one space)"
            );
            assert!(version >= 1, "`{id}` has version 0");
            assert!(
                sources.iter().flat_map(|g| g.iter()).any(|p| !p.starts_with('!')),
                "`{id}` claims no source"
            );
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
        assert_eq!(checks_built_in().count() == CHECKS.len(), cfg!(feature = "frostbite"));
        assert!(no_early_cutoff().all(|id| ids.contains(&id)));
    }
}
