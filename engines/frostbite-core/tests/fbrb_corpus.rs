//! The bundle reader on the game's own bundles (ignored by a plain `cargo test`: no test in CI reads game data):
//!
//! ```text
//! cargo test --release -p frostbite-core --test fbrb_corpus -- --ignored --nocapture
//! ```
//!
//! Every `.fbrb` of a game copy (read only) is opened and every entry extracted without an error or a panic; each
//! entry's data has its header's size. The copy (round BFO-DATA5; Project OPFOR's `game` and `work\ww2` before it) is
//! battlefield-opfor's `engine` and `modules` (the retail game's bundles and the converted BF1943, BFBC1, Onslaught,
//! Vietnam and extra-mode levels): `BFO_ROOT`, else the nearest `battlefield-opfor` folder beside this repository or
//! above it. `FROSTBITE_CORPUS_ROOT` names another folder: a legacy root (`game` and `work\ww2` read), or any folder
//! (every bundle below it read). The suite's prepared levels hold no bundles (they are their unpacked partitions,
//! `tests/corpus.rs`). The test passes with a note when there is no such folder. Moved with the reader from the
//! suite's `bc2-formats` (round XM3).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    clippy::cast_precision_loss,
    missing_docs
)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use frostbite_core::fbrb;
use rayon::prelude::*;

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The folders whose bundles are read.
fn corpus() -> Option<Vec<PathBuf>> {
    if let Some(p) = env_path("FROSTBITE_CORPUS_ROOT") {
        if p.join("game").is_dir() {
            return Some(vec![p.join("game"), p.join("work").join("ww2")]);
        }
        return p.is_dir().then(|| vec![p]);
    }
    let bfo = env_path("BFO_ROOT").or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .map(|a| a.join("battlefield-opfor"))
            .find(|d| d.join("engine").is_dir())
    })?;
    (bfo.join("engine").is_dir() && bfo.join("modules").is_dir())
        .then(|| vec![bfo.join("engine"), bfo.join("modules")])
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("fbrb")) {
            out.push(p);
        }
    }
}

#[test]
#[ignore = "reads every bundle of battlefield-opfor (about 20 GB): BFO_ROOT or FROSTBITE_CORPUS_ROOT"]
fn every_bundle_extracts() {
    let Some(roots) = corpus() else {
        println!("skipped: no battlefield-opfor (BFO_ROOT) and no FROSTBITE_CORPUS_ROOT folder");
        return;
    };
    let t = std::time::Instant::now();
    let mut files = Vec::new();
    for r in &roots {
        println!("corpus: {}", r.display());
        walk(r, &mut files);
    }
    assert!(files.len() > 1000, "only {} bundles found", files.len());
    let (entries, bytes) = (AtomicU64::new(0), AtomicU64::new(0));
    // four at a time keeps the memory in hand (each bundle is held whole while it is checked: up to 600 MB)
    let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
    let bad: Vec<String> = pool.install(|| {
        files
            .par_iter()
            .filter_map(|f| match fbrb::extract_path_uncached(f) {
                Ok((h, data)) => {
                    entries.fetch_add(h.entries.len() as u64, Ordering::Relaxed);
                    let mut wrong = 0;
                    for (e, d) in h.entries.iter().zip(&data) {
                        bytes.fetch_add(d.len() as u64, Ordering::Relaxed);
                        wrong += usize::from(!e.is_deleted() && d.len() as u64 != u64::from(e.size));
                    }
                    (wrong > 0).then(|| format!("{}: {wrong} entries of the wrong size", f.display()))
                }
                Err(e) => Some(format!("{}: {e}", f.display())),
            })
            .collect()
    });
    for b in bad.iter().take(20) {
        println!("  {b}");
    }
    println!(
        "{} bundles, {} entries, {:.2} GB of entry data, {} refused, in {:.1} s",
        files.len(),
        entries.load(Ordering::Relaxed),
        bytes.load(Ordering::Relaxed) as f64 / 1e9,
        bad.len(),
        t.elapsed().as_secs_f64()
    );
    assert_eq!(bad, Vec::<String>::new());
}
