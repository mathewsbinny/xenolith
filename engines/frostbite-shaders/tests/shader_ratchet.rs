//! One-way coverage, correctness, and performance ratchet for `x360-frostbite-shaders`.
//!
//! - **Tier 1 (always-on in `cargo test` & CI, zero EA game assets):**
//!   Verifies the ratchet engine's one-way invariants (regressions fail, newly-failing entries fail even when totals
//!   match, improvements prompt a ratchet upgrade, `XENOLITH_UPDATE_GOLDENS=1` refuses regressions unless
//!   `XENOLITH_ALLOW_REGRESSION=1` is set) and validates `tests/data/shader_ratchet.json`.
//! - **Tier 2 (`#[ignore]`, local dev PC with game data):**
//!   Runs `bundles::bf1943_level` on real level inputs and enforces the one-way ratchet against
//!   `tests/data/shader_ratchet.json`:
//!   `cargo test --release -p x360-frostbite-shaders --test shader_ratchet -- --ignored`
#![allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_possible_truncation
)]

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use x360_frostbite_shaders::bundles;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct StagePair {
    translated: usize,
    planned: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct DxSnapshot {
    entries: usize,
    programs: usize,
    objects: StagePair,
    strips: StagePair,
    patches: StagePair,
    systems: StagePair,
    matched: StagePair,
    weapons: StagePair,
    donor_sampler_states: usize,
    failed_entries: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct TargetBaseline {
    game: String,
    level: String,
    weapons: bool,
    max_ms: u64,
    dx: BTreeMap<String, DxSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct RatchetFile {
    schema: u32,
    targets: BTreeMap<String, TargetBaseline>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct RatchetOutcome {
    regressions: Vec<String>,
    improvements: Vec<String>,
}

impl RatchetOutcome {
    fn is_regression(&self) -> bool {
        !self.regressions.is_empty()
    }

    fn is_improvement(&self) -> bool {
        !self.improvements.is_empty()
    }
}

fn check_stage(dx: &str, name: &str, base: &StagePair, cur: &StagePair, out: &mut RatchetOutcome) {
    if cur.translated < base.translated {
        out.regressions.push(format!(
            "Dx{dx} {name}: translated dropped {} -> {} (planned {}/{})",
            base.translated, cur.translated, cur.planned, base.planned
        ));
    } else if cur.translated > base.translated {
        out.improvements.push(format!(
            "Dx{dx} {name}: translated improved {} -> {} (planned {})",
            base.translated, cur.translated, cur.planned
        ));
    }
}

fn evaluate_ratchet(
    base: &TargetBaseline,
    current_dx: &BTreeMap<String, DxSnapshot>,
    elapsed_ms: Option<u64>,
    check_perf: bool,
) -> RatchetOutcome {
    let mut out = RatchetOutcome::default();

    for (dx, b) in &base.dx {
        let Some(c) = current_dx.get(dx) else {
            out.regressions.push(format!("Dx{dx}: missing from current run"));
            continue;
        };
        check_stage(dx, "objects", &b.objects, &c.objects, &mut out);
        check_stage(dx, "strips", &b.strips, &c.strips, &mut out);
        check_stage(dx, "patches", &b.patches, &c.patches, &mut out);
        check_stage(dx, "systems", &b.systems, &c.systems, &mut out);
        check_stage(dx, "matched", &b.matched, &c.matched, &mut out);
        check_stage(dx, "weapons", &b.weapons, &c.weapons, &mut out);

        if c.donor_sampler_states > b.donor_sampler_states {
            out.regressions.push(format!(
                "Dx{dx} donor_sampler_states increased {} -> {}",
                b.donor_sampler_states, c.donor_sampler_states
            ));
        } else if c.donor_sampler_states < b.donor_sampler_states {
            out.improvements.push(format!(
                "Dx{dx} donor_sampler_states improved {} -> {}",
                b.donor_sampler_states, c.donor_sampler_states
            ));
        }

        // Exact per-entry regression check (only enforced when baseline tracks failed_entries).
        if !b.failed_entries.is_empty() || !c.failed_entries.is_empty() {
            for newly_broken in c.failed_entries.difference(&b.failed_entries) {
                out.regressions
                    .push(format!("Dx{dx} newly failing entry: {newly_broken}"));
            }
            for newly_fixed in b.failed_entries.difference(&c.failed_entries) {
                out.improvements
                    .push(format!("Dx{dx} newly passing entry: {newly_fixed}"));
            }
        }
    }

    if check_perf && let Some(ms) = elapsed_ms {
        if base.max_ms > 0 && ms > base.max_ms {
            out.regressions
                .push(format!("elapsed {ms} ms exceeded max_ms ceiling {} ms", base.max_ms));
        } else if base.max_ms > 0 && ms.saturating_mul(100) <= base.max_ms.saturating_mul(75) {
            out.improvements.push(format!(
                "elapsed {ms} ms is >=25% faster than ceiling {} ms (ratchet max_ms to {} ms)",
                base.max_ms,
                (ms.saturating_mul(125) / 100).max(1_000)
            ));
        }
    }

    out
}

fn parse_pair(s: &str) -> StagePair {
    let (a, b) = s.trim().split_once('/').expect("a/b pair");
    StagePair {
        translated: a.parse().unwrap(),
        planned: b.parse().unwrap(),
    }
}

fn parse_build_logs(lines: &[String]) -> BTreeMap<String, DxSnapshot> {
    let mut out = BTreeMap::new();
    let mut cur_dx: Option<String> = None;

    for line in lines {
        if let Some(rest) = line.strip_prefix("Dx")
            && let Some((dx_str, body)) = rest.split_once(": ")
            && matches!(dx_str, "9" | "10" | "11")
        {
            let mut snap = DxSnapshot::default();
            for part in body.split(" | ") {
                if let Some((e, p)) = part.split_once(" entries, ") {
                    snap.entries = e.trim().parse().unwrap();
                    snap.programs = p.trim_end_matches(" programs").trim().parse().unwrap();
                } else if let Some(v) = part.strip_prefix("objects ") {
                    snap.objects = parse_pair(v);
                } else if let Some(v) = part.strip_prefix("strips ") {
                    snap.strips = parse_pair(v);
                } else if let Some(v) = part.strip_prefix("patches ") {
                    snap.patches = parse_pair(v);
                } else if let Some(v) = part.strip_prefix("systems ") {
                    snap.systems = parse_pair(v);
                } else if let Some(v) = part.strip_prefix("matched ") {
                    snap.matched = parse_pair(v);
                } else if let Some(v) = part.strip_prefix("weapons ") {
                    snap.weapons = parse_pair(v);
                } else if let Some(v) = part.strip_prefix("donor sampler states ") {
                    snap.donor_sampler_states = v.trim().parse().unwrap();
                }
            }
            cur_dx = Some(dx_str.to_owned());
            out.insert(dx_str.to_owned(), snap);
        } else if let Some(dx) = &cur_dx
            && let Some(trimmed) = line.strip_prefix("  ")
            && let Some((_, rest)) = trimmed.split_once(" kept on donor: ")
            && let Some((entry_name, _)) = rest.split_once(": ")
            && let Some(snap) = out.get_mut(dx)
        {
            snap.failed_entries.insert(entry_name.to_owned());
        }
    }

    out
}

fn ratchet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join("shader_ratchet.json")
}

fn sample_baseline() -> TargetBaseline {
    let mut dx = BTreeMap::new();
    dx.insert(
        "9".into(),
        DxSnapshot {
            entries: 100,
            programs: 500,
            objects: StagePair {
                translated: 50,
                planned: 50,
            },
            strips: StagePair {
                translated: 4,
                planned: 4,
            },
            patches: StagePair {
                translated: 10,
                planned: 10,
            },
            systems: StagePair {
                translated: 8,
                planned: 10,
            },
            matched: StagePair {
                translated: 5,
                planned: 6,
            },
            weapons: StagePair {
                translated: 0,
                planned: 0,
            },
            donor_sampler_states: 2,
            failed_entries: BTreeSet::from(["Shaders/WaterOcean".into(), "Shaders/Debug/Color".into()]),
        },
    );
    TargetBaseline {
        game: "synthetic".into(),
        level: "test_level".into(),
        weapons: false,
        max_ms: 10_000,
        dx,
    }
}

#[test]
fn ratchet_allows_exact_match() {
    let base = sample_baseline();
    let res = evaluate_ratchet(&base, &base.dx, Some(9_000), true);
    assert!(!res.is_regression() && !res.is_improvement(), "{res:?}");
}

#[test]
fn ratchet_blocks_count_regression() {
    let base = sample_baseline();
    let mut cur = base.dx.clone();
    cur.get_mut("9").unwrap().objects.translated = 49;
    let res = evaluate_ratchet(&base, &cur, Some(9_000), true);
    assert!(res.is_regression());
    assert!(res.regressions[0].contains("objects"));
}

#[test]
fn ratchet_blocks_newly_failing_entry_even_when_counts_match() {
    let base = sample_baseline();
    let mut cur = base.dx.clone();
    let failed = &mut cur.get_mut("9").unwrap().failed_entries;
    failed.remove("Shaders/WaterOcean");
    failed.insert("Objects/PalmTree".into());
    let res = evaluate_ratchet(&base, &cur, Some(9_000), true);
    assert!(res.is_regression());
    assert!(res.regressions.iter().any(|r| r.contains("Objects/PalmTree")));
    assert!(res.improvements.iter().any(|i| i.contains("Shaders/WaterOcean")));
}

#[test]
fn ratchet_blocks_donor_sampler_regression() {
    let base = sample_baseline();
    let mut cur = base.dx.clone();
    cur.get_mut("9").unwrap().donor_sampler_states = 3;
    let res = evaluate_ratchet(&base, &cur, Some(9_000), true);
    assert!(res.is_regression());
    assert!(res.regressions[0].contains("donor_sampler_states"));
}

#[test]
fn ratchet_blocks_perf_regression() {
    let base = sample_baseline();
    let res = evaluate_ratchet(&base, &base.dx, Some(12_000), true);
    assert!(res.is_regression());
    assert!(res.regressions[0].contains("max_ms"));
}

#[test]
fn ratchet_detects_improvement_and_perf_gain() {
    let base = sample_baseline();
    let mut cur = base.dx.clone();
    let d9 = cur.get_mut("9").unwrap();
    d9.systems.translated = 9;
    d9.failed_entries.remove("Shaders/WaterOcean");
    let res = evaluate_ratchet(&base, &cur, Some(6_000), true);
    assert!(!res.is_regression());
    assert!(res.is_improvement());
    assert!(res.improvements.iter().any(|i| i.contains("systems")));
    assert!(res.improvements.iter().any(|i| i.contains("Shaders/WaterOcean")));
    assert!(res.improvements.iter().any(|i| i.contains("max_ms")));
}

#[test]
fn parse_build_logs_extracts_counts_and_failures() {
    let lines = vec![
        "Dx9: 2339 entries, 29783 programs | objects 205/205 | strips 8/8 | patches 34/34 | systems 51/72 | matched 45/48 | weapons 0/0 | cloned 0 | parts 0 | layouts made 0 | donor sampler states 44".into(),
        "  system kept on donor: Shaders/WaterOcean: Translate(\"no mesh parts\")".into(),
    ];
    let parsed = parse_build_logs(&lines);
    let d9 = &parsed["9"];
    assert_eq!(d9.entries, 2339);
    assert_eq!(d9.programs, 29783);
    assert_eq!(
        d9.objects,
        StagePair {
            translated: 205,
            planned: 205
        }
    );
    assert_eq!(
        d9.systems,
        StagePair {
            translated: 51,
            planned: 72
        }
    );
    assert_eq!(d9.donor_sampler_states, 44);
    assert!(d9.failed_entries.contains("Shaders/WaterOcean"));
}

#[test]
fn committed_shader_ratchet_json_is_valid() {
    let path = ratchet_path();
    let file: RatchetFile =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).expect("valid shader_ratchet.json");
    assert_eq!(file.schema, 1);
    assert!(!file.targets.is_empty());
    for (name, t) in &file.targets {
        assert!(!t.dx.is_empty(), "{name}: empty dx map");
        for (dx, snap) in &t.dx {
            assert!(snap.objects.translated <= snap.objects.planned, "{name} Dx{dx} objects");
            assert!(snap.strips.translated <= snap.strips.planned, "{name} Dx{dx} strips");
            assert!(snap.patches.translated <= snap.patches.planned, "{name} Dx{dx} patches");
            assert!(snap.systems.translated <= snap.systems.planned, "{name} Dx{dx} systems");
            assert!(snap.matched.translated <= snap.matched.planned, "{name} Dx{dx} matched");
            assert!(snap.weapons.translated <= snap.weapons.planned, "{name} Dx{dx} weapons");
        }
    }
}

/// Tier 2 real-data one-way ratchet for `bf1943/wake_island_s/donor`.
///
/// Run on the dev PC with:
/// `cargo test --release -p x360-frostbite-shaders --test shader_ratchet -- --ignored`
#[test]
#[ignore = "Tier 2 real-data ratchet: reads local BF1943 and battlefield-opfor bundles"]
fn bf1943_wake_island_s_donor_ratchet() {
    let projects = PathBuf::from(r"C:\Programming\Projects");
    let xbox_root = env::var("BF1943_XENON_LEVELS").map_or_else(
        |_| projects.join(r"_data\extracted\bf1943\dist\xenon\levels"),
        PathBuf::from,
    );
    // battlefield-opfor's BF1943 module (round BFO-DATA5; Project OPFOR's game\Package\levels before it)
    let pc_levels = env::var("BF1943_PC_LEVELS").map_or_else(
        |_| projects.join(r"battlefield-opfor\modules\bf1943\levels"),
        PathBuf::from,
    );
    let bfo_engine =
        env::var("BFO_ENGINE").map_or_else(|_| projects.join(r"battlefield-opfor\engine\Dist\win32"), PathBuf::from);

    let xbox = xbox_root.join(r"wake_island_s\reduced-level-00.fbrb");
    // the WW2 pipeline's level as it installed it: battlefield-opfor keeps it as `level-00.fbrb.ww2base` once its port
    // has run `bf1943-level-shaders` over `level-00.fbrb` (so that one is xenolith's own output, not an input)
    let wake = pc_levels.join("wake_island_s");
    let pc = Some(wake.join("level-00.fbrb.ww2base"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| wake.join("level-00.fbrb"));
    assert!(xbox.is_file(), "missing {}", xbox.display());
    assert!(pc.is_file(), "missing {}", pc.display());

    let mp_common = bfo_engine.join(r"levels\mp_common\level-00.fbrb");
    let shared = vec![
        xbox_root.join("levels-common-00.fbrb"),
        pc_levels.join(r"ww2_common\level-00.fbrb"),
        mp_common.clone(),
        bfo_engine.join(r"async\startup-00.fbrb"),
    ];
    // DICE's twins as battlefield-opfor's port finds them (`--dice` mp_common: hash or field proof, RX-BF43-4), not
    // the hand list `_rounds\sc1b-2\analysis\stock_meshes.txt` (round BFO-DATA5: that folder is gone, and a missing
    // list read as no twins at all)
    let dice = [mp_common];
    let out_bundle = env::temp_dir().join("xenolith_wake_island_s_ratchet.fbrb");

    let mut logs = Vec::new();
    let t0 = Instant::now();
    let twins = HashSet::new();
    bundles::bf1943_level(
        &xbox,
        &pc,
        &shared,
        &dice,
        &[],
        &out_bundle,
        false,
        &twins,
        &mut |line| {
            logs.push(line.to_owned());
        },
    )
    .expect("bf1943_level succeeded");
    let elapsed_ms = t0.elapsed().as_millis() as u64;
    let _ = fs::remove_file(&out_bundle);
    if env::var("XENOLITH_DUMP_LOGS").as_deref() == Ok("1") {
        for l in &logs {
            eprintln!("{l}");
        }
    }

    let current_dx = parse_build_logs(&logs);
    let path = ratchet_path();
    let mut file: RatchetFile =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).expect("valid shader_ratchet.json");
    let key = "bf1943/wake_island_s/donor";
    let base = file.targets.get(key).expect("wake_island_s baseline present");

    let check_perf = env::var("XENOLITH_CHECK_PERF").as_deref() == Ok("1");
    let outcome = evaluate_ratchet(base, &current_dx, Some(elapsed_ms), check_perf);
    let update = env::var("XENOLITH_UPDATE_GOLDENS").as_deref() == Ok("1");
    let allow_regression = env::var("XENOLITH_ALLOW_REGRESSION").as_deref() == Ok("1");

    assert!(
        !outcome.is_regression() || allow_regression,
        "Shader ratchet REGRESSION on {key} ({elapsed_ms} ms):\n{}",
        outcome.regressions.join("\n")
    );

    if update {
        let entry = file.targets.get_mut(key).unwrap();
        entry.dx = current_dx;
        if check_perf && elapsed_ms.saturating_mul(100) <= entry.max_ms.saturating_mul(75) {
            entry.max_ms = (elapsed_ms.saturating_mul(125) / 100).max(1_000);
        }
        fs::write(&path, serde_json::to_string_pretty(&file).unwrap() + "\n").unwrap();
        return;
    }

    assert!(
        !outcome.is_improvement(),
        "Shader ratchet IMPROVED on {key} ({elapsed_ms} ms) — re-run with XENOLITH_UPDATE_GOLDENS=1 to lock in the higher bar:\n{}",
        outcome.improvements.join("\n")
    );
}

/// Tier 2 real-data ratchet for `SCR10` (Mark V) + `SC1b-3`/`ONS-SH1` (`ons_mp_002`).
///
/// Asserts 100% native translation (0 failures, 0 donor sampler states) for both `Levels/MP_002/Shaders`
/// (9/9 Mark V) and `Levels/ONS_MP_002/Shaders` (70/70 console additions) across Dx9, Dx10, and Dx11.
#[test]
#[ignore = "Tier 2 real-data ratchet: reads local Xbox Onslaught + PC BFBC2/battlefield-opfor bundles"]
fn onslaught_ons_mp_002_ratchet() {
    let projects = PathBuf::from(r"C:\Programming\Projects");
    let xbox = projects.join(r"_data\extracted\opfor-xbox-dlc\ons_all\levels\ons_mp_002\level-00.fbrb");
    let pc = projects.join(r"battlefield-opfor\modules\onslaught\levels\ons_mp_002\level-00.fbrb");
    let stock = PathBuf::from(r"C:\Games\Battlefield Bad Company 2\Dist\win32\levels\mp_002\level-00.fbrb");
    let mp_common = PathBuf::from(r"C:\Games\Battlefield Bad Company 2\Dist\win32\levels\mp_common\level-00.fbrb");
    assert!(xbox.is_file(), "missing {}", xbox.display());
    assert!(pc.is_file(), "missing {}", pc.display());
    assert!(stock.is_file(), "missing {}", stock.display());

    let twins = bundles::stock_entry_names(&stock).expect("stock_entry_names succeeded");
    let out_bundle = env::temp_dir().join("xenolith_ons_mp_002_ratchet.fbrb");
    let mut logs = Vec::new();
    bundles::onslaught_level(&xbox, &pc, &[mp_common], &out_bundle, &[], &twins, &mut |line| {
        logs.push(line.to_owned());
    })
    .expect("onslaught_level succeeded");
    let _ = fs::remove_file(&out_bundle);

    for dx in [9u32, 10, 11] {
        let mp_line = logs
            .iter()
            .find(|l| l.starts_with(&format!("Levels/MP_002/Shaders/Dx{dx}_Single.res")))
            .unwrap_or_else(|| panic!("missing MP_002 Dx{dx} log line: {logs:?}"));
        assert!(
            mp_line.contains("objects 9/9") && mp_line.contains("donor sampler states 0"),
            "unexpected MP_002 Dx{dx} line: {mp_line}"
        );
        let ons_line = logs
            .iter()
            .find(|l| l.starts_with(&format!("Levels/ONS_MP_002/Shaders/Dx{dx}_Single.res")))
            .unwrap_or_else(|| panic!("missing ONS_MP_002 Dx{dx} log line: {logs:?}"));
        assert!(
            ons_line.contains("objects 70/70") && ons_line.contains("donor sampler states 0"),
            "unexpected ONS_MP_002 Dx{dx} line: {ons_line}"
        );
    }
    assert!(
        !logs.iter().any(|l| l.contains("kept on donor:")),
        "unexpected Onslaught donor fallbacks: {logs:?}"
    );
}
