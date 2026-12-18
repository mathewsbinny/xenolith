//! End-to-end check of the restored console Onslaught port (round ONS-RESTORE-1): the 14 stages on the real inputs,
//! every output file's SHA-256 against `tests/data/onslaught_module_sha256.json`.
//!
//! Ignored by default (it runs for an hour or more and needs the player's data). It skips, with a note, when an
//! input is missing:
//!
//! - `XENOLITH_ONS_XBOX`: the Xbox Onslaught content package (STFS file `454108A800000003`);
//! - `XENOLITH_ONS_PC`: the PC BFBC2 install;
//! - `XENOLITH_ONS_TOOL`: the suite's `bfbc2.exe` (stages 11 and 14);
//! - `XENOLITH_ONS_SCRATCH`: a scratch root of at most 51 characters (deleted and made again);
//! - `XENOLITH_ONS_LINUX` (optional): DICE's Linux server `levels` folder. The goldens hold one set with it and one
//!   without; the set used follows whether it is given.
//!
//! `cargo test -p xenolith-port-bfbc2-console --release --test onslaught_e2e -- --ignored`
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    missing_docs
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use xenolith_port_bfbc2_console::onslaught::driver::{Inputs, run};

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.exists())
}

fn hashes(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).expect("read the module").flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p
                    .strip_prefix(root)
                    .expect("inside")
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_lowercase();
                let sha = xenolith_ledger::sha256::file(&p.to_string_lossy()).expect("hash");
                out.insert(rel, sha);
            }
        }
    }
    out
}

fn golden(set: &str) -> BTreeMap<String, String> {
    let text = include_str!("data/onslaught_module_sha256.json");
    let v: serde_json::Value = serde_json::from_str(text).expect("golden JSON");
    v[set]
        .as_object()
        .expect("golden set")
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned()))
        .collect()
}

#[test]
fn golden_file_is_well_formed() {
    for set in ["with_linux", "without_linux"] {
        let g = golden(set);
        assert!(!g.is_empty(), "{set}");
        assert!(
            g.keys().all(|k| !k.contains("ons_mp_005gr")),
            "{set}: 005gr is never built"
        );
        assert!(
            g.values()
                .all(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())),
            "{set}"
        );
    }
}

#[test]
#[ignore = "an hour or more; needs the player's Xbox DLC and PC install"]
fn restored_port_matches_golden_hashes() {
    let (Some(xbox), Some(pc), Some(tool), Some(scratch)) = (
        env_path("XENOLITH_ONS_XBOX"),
        env_path("XENOLITH_ONS_PC"),
        env_path("XENOLITH_ONS_TOOL"),
        std::env::var_os("XENOLITH_ONS_SCRATCH").map(PathBuf::from),
    ) else {
        eprintln!("skipped: set XENOLITH_ONS_XBOX, XENOLITH_ONS_PC, XENOLITH_ONS_TOOL and XENOLITH_ONS_SCRATCH");
        return;
    };
    let linux = env_path("XENOLITH_ONS_LINUX");
    let set = if linux.is_some() { "with_linux" } else { "without_linux" };
    if scratch.exists() {
        // the mirror's junctions point into the install: unlink them before deleting the rest
        let mut stack = vec![scratch.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).expect("scratch").flatten() {
                let p = e.path();
                let meta = std::fs::symlink_metadata(&p).expect("meta");
                if meta.is_symlink() || junction(&p) {
                    std::fs::remove_dir(&p).expect("unlink");
                } else if meta.is_dir() {
                    stack.push(p);
                }
            }
        }
        std::fs::remove_dir_all(&scratch).expect("old scratch");
    }
    let out = scratch.join("module");
    let tool = tool.to_string_lossy().into_owned();
    let inp = Inputs {
        xbox_package: xbox,
        pc_game: pc,
        linux_levels: linux,
        scratch: scratch.join("s"),
        out: out.clone(),
        levels: Vec::new(),
        culltree: Some(vec![tool.clone(), "culltree".to_owned()]),
        aptcheck: Some(vec![tool, "aptcheck".to_owned()]),
        last_stage: 14,
    };
    run(&inp, &mut |l| eprintln!("{l}")).expect("the port");
    let got = hashes(&out);
    let want = golden(set);
    let diffs: Vec<String> = want
        .keys()
        .chain(got.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|k| want.get(*k) != got.get(*k))
        .map(|k| format!("{k}: want {:?}, got {:?}", want.get(k), got.get(k)))
        .collect();
    assert!(
        diffs.is_empty(),
        "{set}: {} files differ:\n{}",
        diffs.len(),
        diffs.join("\n")
    );
}

#[cfg(windows)]
fn junction(p: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_attributes() & 0x400 != 0)
}

#[cfg(not(windows))]
fn junction(_: &Path) -> bool {
    false
}
