//! `xenolith contract` from the built binary (round ISK-1a): one line of JSON whose `stage_versions`, `stage_schema`
//! and `build` an installer keys its caches on.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::process::Command;

#[test]
fn contract_prints_stage_versions_and_build_facts() {
    let exe = env!("CARGO_BIN_EXE_xenolith");
    let out = Command::new(exe).arg("contract").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.lines().count(), 1, "one line of JSON");
    let c: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(c["schema"], "xenolith-cli-contract/1");
    assert_eq!(c["stage_schema"], 1);
    let versions = c["stage_versions"].as_object().unwrap();
    assert_eq!(versions.is_empty(), !cfg!(feature = "frostbite"));
    assert!(versions.values().all(|v| v.as_u64().is_some_and(|n| n >= 1)));
    // the hash is of the binary that answered, not of the test
    let want = xenolith_ledger::sha256::file(exe).unwrap();
    assert_eq!(c["build"]["exe_sha256"], want.as_str());
    assert!(c["build"]["clean"].is_boolean());
}
