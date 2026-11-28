//! The reader on the game's own files (ignored by a plain `cargo test`: no test in CI reads game data):
//!
//!   cargo test --release -p frostbite-core --test corpus -- --ignored --nocapture
//!
//! Every `.dbx` under `<FROSTBITE_CORPUS_ROOT>\work\levels` and `work\navkit\common` (a BFBC2 game copy's
//! partitions, unpacked) is read without a panic, and its XML is identical to `DbxEdit xml`'s for every file DbxEdit's
//! recorded fingerprints cover (`tests/data/dbx_xml_fingerprints.txt`: the bfbc2-tool-suite's
//! `bfbc2-dbx-tools/tests/fingerprints_795745.txt`, each SHA-1 cut to its first 12 hex digits). The test passes with
//! a note when the variable names no such folder. Moved with the reader from the suite's `bc2-formats` (round XM3).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout, missing_docs)]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use frostbite_core::dbx;
use rayon::prelude::*;

fn opfor() -> Option<PathBuf> {
    std::env::var_os("FROSTBITE_CORPUS_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.join("work").join("levels").is_dir())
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
#[ignore = "reads a game copy's unpacked files (about 1 GB): FROSTBITE_CORPUS_ROOT"]
fn corpus_xml_matches_dbxedit() {
    let Some(root) = opfor() else {
        println!("skipped: FROSTBITE_CORPUS_ROOT names no folder with work\\levels");
        return;
    };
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
    walk(&root.join("work").join("levels"), &mut files);
    walk(&root.join("work").join("navkit").join("common"), &mut files);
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
