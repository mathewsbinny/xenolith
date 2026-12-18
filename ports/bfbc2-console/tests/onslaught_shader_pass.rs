//! The Onslaught shader pass (`xenolith port-onslaught`, [`translate_onslaught_levels`]) is idempotent (round
//! ONS-RESTORE-MERGE): run over its own output it writes the same bytes. Before the fix every run added the
//! translated shaders, their own blocks and binding tables again (battlefield-opfor runs the pass in place on each
//! Onslaught port step, so a Setup repair or re-install grew the 24 databases once more).
//!
//! Ignored by default (a few minutes per level; it needs the player's data). It skips, with a note, when an input is
//! missing:
//!
//! - `XENOLITH_ONS_SHADER_XBOX`: a folder of Xbox Onslaught levels (`ons_mp_00N/level-00.fbrb`, as the restored
//!   port's scratch `work\onslaught\build_<ons>\xbox\levels` holds them);
//! - `XENOLITH_ONS_PC`: the PC BFBC2 install;
//! - `XENOLITH_ONS_SHADER_LEVELS`: a module `levels` folder before the pass (`ons_mp_00N/level-00.fbrb`; read only);
//! - `XENOLITH_ONS_SCRATCH`: a scratch folder (deleted and made again).
//!
//! `cargo test -p xenolith-port-bfbc2-console --release --test onslaught_shader_pass -- --ignored`
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::path::{Path, PathBuf};

use xenolith_port_bfbc2_console::{ONSLAUGHT_LEVELS, OnslaughtShaderInputs, translate_onslaught_levels};

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.exists())
}

fn sha(p: &Path) -> String {
    xenolith_ledger::sha256::file(&p.to_string_lossy()).expect("hash")
}

/// One pass over `levels` in place, for `level`.
fn pass(xbox: &Path, stock: &Path, levels: &Path, level: &str) {
    let inp = OnslaughtShaderInputs {
        xbox_levels_dir: xbox.to_path_buf(),
        stock_pc_levels_dir: stock.to_path_buf(),
        pc_onslaught_levels_dir: levels.to_path_buf(),
        out_levels_dir: None,
        only_level: Some(level.to_owned()),
        filters: Vec::new(),
    };
    translate_onslaught_levels(&inp, &mut |l| eprintln!("{l}")).expect("the shader pass");
}

#[test]
#[ignore = "minutes per level; needs the player's Xbox levels and PC install"]
fn shader_pass_run_twice_writes_the_same_bytes() {
    let (Some(xbox), Some(pc), Some(levels), Some(scratch)) = (
        env_path("XENOLITH_ONS_SHADER_XBOX"),
        env_path("XENOLITH_ONS_PC"),
        env_path("XENOLITH_ONS_SHADER_LEVELS"),
        std::env::var_os("XENOLITH_ONS_SCRATCH").map(PathBuf::from),
    ) else {
        eprintln!(
            "skipped: set XENOLITH_ONS_SHADER_XBOX, XENOLITH_ONS_PC, XENOLITH_ONS_SHADER_LEVELS and XENOLITH_ONS_SCRATCH"
        );
        return;
    };
    let stock = pc.join("Dist").join("win32").join("levels");
    if scratch.exists() {
        std::fs::remove_dir_all(&scratch).expect("old scratch");
    }
    let mut ran = 0;
    for spec in ONSLAUGHT_LEVELS {
        let src = levels.join(spec.level).join("level-00.fbrb");
        if !src.is_file() || !xbox.join(spec.level).join("level-00.fbrb").is_file() {
            continue;
        }
        let work = scratch.join("levels");
        let dst = work.join(spec.level).join("level-00.fbrb");
        std::fs::create_dir_all(dst.parent().expect("parent")).expect("scratch");
        std::fs::copy(&src, &dst).expect("copy the level");
        pass(&xbox, &stock, &work, spec.level);
        let once = sha(&dst);
        assert_ne!(once, sha(&src), "{}: the first pass translates", spec.level);
        pass(&xbox, &stock, &work, spec.level);
        assert_eq!(sha(&dst), once, "{}: a second pass over its own output", spec.level);
        ran += 1;
    }
    std::fs::remove_dir_all(&scratch).expect("scratch");
    assert!(
        ran > 0,
        "no level found in XENOLITH_ONS_SHADER_LEVELS with its Xbox level"
    );
}
