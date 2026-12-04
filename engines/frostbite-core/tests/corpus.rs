//! The reader on the game's own files (ignored by a plain `cargo test`: no test in CI reads game data):
//!
//!   cargo test --release -p frostbite-core --test corpus -- --ignored --nocapture
//!
//! Every `.dbx` under the corpus folder's `levels` and `navkit\common` (the game's partitions, unpacked) is read
//! without a panic, and its XML is identical to `DbxEdit xml`'s for every file DbxEdit's recorded fingerprints cover
//! (`tests/data/dbx_xml_fingerprints.txt`: the bfbc2-tool-suite's `bfbc2-dbx-tools/tests/fingerprints_795745.txt`,
//! each SHA-1 of a file's bytes cut to its first 12 hex digits, so where a file lies does not matter).
//!
//! The corpus folder (round BFO-DATA5; Project OPFOR's `work` before it) is the retail game install's prepared levels
//! in the suite's data root, `<data root>\work\prepared-levels\bfbc2` (`bfbc2 prepare_level <level> --opfor <game
//! install>`, round BFO-DATA1), or the folder `FROSTBITE_CORPUS_ROOT` names (a prepared-levels source folder, or a
//! legacy root holding `work\levels`). The data root is found as the suite finds it (`bc2-gamefs` `dataroot`):
//! `BFBC2_DATA`, else `data_root` in the suite's settings file, else the nearest `_data` folder above this crate. The
//! fingerprinted files lie in `navkit\common`, `mp_005` and 12 more of the game's Dist levels (`sp_005 sp_01 sp_008
//! sp_003_B sp_04 sp_007 mp_004 sp_009 sp_02 sp_006 sp_03 sp_004_B`; the others add 16). The test passes with a note
//! when there is no such folder. Moved with the reader from the suite's `bc2-formats` (round XM3).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout, missing_docs)]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use frostbite_core::dbx;
use rayon::prelude::*;

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The suite's data root, in the suite's order (`bc2-gamefs` `dataroot::data_root`).
fn data_root() -> Option<PathBuf> {
    if let Some(d) = env_path("BFBC2_DATA") {
        return Some(d);
    }
    let settings = env_path("BFBC2_SETTINGS")
        .or_else(|| env_path("APPDATA").map(|a| a.join("bfbc2-tool-suite").join("settings.json")));
    if let Some(v) = settings
        .and_then(|f| std::fs::read(f).ok())
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .filter(|v| v.get("format").and_then(serde_json::Value::as_str) == Some("bfbc2-settings/1"))
        .and_then(|v| {
            v.get("data_root")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .filter(|s| !s.is_empty())
    {
        return Some(PathBuf::from(v));
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .map(|a| a.join("_data"))
        .find(|d| d.is_dir())
}

/// The folder holding `levels` and `navkit\common`.
fn corpus() -> Option<PathBuf> {
    let dir = match env_path("FROSTBITE_CORPUS_ROOT") {
        Some(p) if p.join("work").join("levels").is_dir() => p.join("work"),
        Some(p) => p,
        None => data_root()?.join("work").join("prepared-levels").join("bfbc2"),
    };
    dir.join("levels").is_dir().then_some(dir)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dbx")) {
            out.push(p);
        }
    }
}

fn sha1(data: &[u8]) -> String {
    let mut s = sha1_smol::Sha1::from(data).digest().to_string();
    s.truncate(12);
    s
}

#[test]
#[ignore = "reads the game's prepared levels in the suite's data root (about 1 GB of .dbx)"]
fn corpus_xml_matches_dbxedit() {
    let Some(root) = corpus() else {
        println!("skipped: no prepared levels (<data root>\\work\\prepared-levels\\bfbc2 or FROSTBITE_CORPUS_ROOT)");
        return;
    };
    println!("corpus: {}", root.display());
    let golden: HashMap<String, String> = include_str!("data/dbx_xml_fingerprints.txt")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let p: Vec<&str> = l.split_whitespace().collect();
            match p.as_slice() {
                [input, output] => Some(((*input).to_owned(), (*output).to_owned())),
                _ => None,
            }
        })
        .collect();
    let mut files = Vec::new();
    walk(&root.join("levels"), &mut files);
    walk(&root.join("navkit").join("common"), &mut files);
    let t = std::time::Instant::now();
    // (input sha1, parsed, xml sha1 or None)
    let rows: Vec<(String, bool, Option<String>)> = files
        .par_iter()
        .map(|f| {
            let data = std::fs::read(f).expect("a corpus file");
            let parsed = dbx::parse(&data).is_ok();
            let xml = dbx::to_xml(&data).ok().map(|x| sha1(x.as_bytes()));
            (sha1(&data), parsed, xml)
        })
        .collect();
    let mut seen = HashSet::new();
    let (mut checked, mut wrong, mut parsed) = (0, 0, 0);
    for (h, ok, xml) in &rows {
        if !seen.insert(h.clone()) {
            continue;
        }
        parsed += usize::from(*ok);
        if let (Some(want), Some(got)) = (golden.get(h), xml) {
            checked += 1;
            wrong += usize::from(want != got);
        }
    }
    println!(
        "{} files ({} distinct), {parsed} parsed; XML checked against DbxEdit for {checked}: {wrong} differ, in {:.1} s",
        files.len(),
        seen.len(),
        t.elapsed().as_secs_f64()
    );
    assert_eq!(wrong, 0);
    assert!(checked >= 31_000, "only {checked} fingerprinted files found");
}
