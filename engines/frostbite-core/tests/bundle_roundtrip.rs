//! Bundles read whole and written back ([`Bundle::parse`] then [`Bundle::to_bytes`]), and their partitions read and
//! written back, on real files (ignored by a plain `cargo test`: no test in CI reads game data):
//!
//! ```text
//! [FROSTBITE_ROUNDTRIP_DIRS=<folder>;<folder>] cargo test --release -p frostbite-core --test bundle_roundtrip -- --ignored --nocapture
//! ```
//!
//! It is part of the BFBC2 Tool Suite's game tier (`bc2tools test game`, round SUITE-NIGHT, TEST-DATA2), with the
//! suite's defaults: the folders are `FROSTBITE_ROUNDTRIP_DIRS` when set, else the retail BFBC2 install's
//! `Dist/win32/menu` and `Dist/win32/levels/mp_005` (`BFBC2_RETAIL`, else `<system drive>\Games\Battlefield Bad
//! Company 2`, the suite data registry's `bfbc2-retail`). With neither it prints `game tier: SKIPPED: <why>` and
//! passes; `XENOLITH_GAME_TIER_STRICT=1` makes that a failure.
//!
//! For every `.fbrb` under the folders, one at a time: the written bundle's header lists the same entries with the
//! same name, type, flags, offset, size and size2, the same zipped byte and payload-length word, and the same data;
//! a stored bundle comes back byte for byte (its header member may differ only in the gzip header's own bytes,
//! FBRB-HDR-4). Every `{binary}` partition comes back byte for byte through [`EditDbx`] and through DbxEdit's XML
//! and import against itself ([`dbxedit::reimport`]). Round XM3's proof that xenolith's bundles and partitions read
//! and write by the suite's rules.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    clippy::cast_precision_loss,
    missing_docs
)]

use std::io::Cursor;
use std::path::{Path, PathBuf};

use frostbite_core::dbx::{self, edit::EditDbx};
use frostbite_core::dbxedit;
use frostbite_core::fbrb::{self, Bundle};

/// The folders to read, `;`-separated.
const DIRS_VAR: &str = "FROSTBITE_ROUNDTRIP_DIRS";
/// A retail BFBC2 install (the folder with `BFBC2Game.exe`), as the suite names it.
const RETAIL_VAR: &str = "BFBC2_RETAIL";
/// Set to `1`: no data fails the test instead of skipping it.
const STRICT_VAR: &str = "XENOLITH_GAME_TIER_STRICT";
/// The retail install's folders read by default: the menu's 17 bundles and one level's 4 (round XM3 read both).
const RETAIL_DIRS: [&str; 2] = ["Dist/win32/menu", "Dist/win32/levels/mp_005"];

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The retail BFBC2 install: `BFBC2_RETAIL` (it must hold `BFBC2Game.exe`), else the installer's default folder when
/// it holds one. Never written.
fn retail() -> Option<PathBuf> {
    if let Some(p) = env_path(RETAIL_VAR) {
        assert!(
            p.join("BFBC2Game.exe").is_file(),
            "game tier: {RETAIL_VAR}={} holds no BFBC2Game.exe",
            p.display()
        );
        return Some(p);
    }
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned());
    Some(PathBuf::from(format!(r"{drive}\Games\Battlefield Bad Company 2")))
        .filter(|p| p.join("BFBC2Game.exe").is_file())
}

/// The folders to read: `FROSTBITE_ROUNDTRIP_DIRS` (each must exist), else [`RETAIL_DIRS`] below [`retail`] that
/// exist; an error naming why when there are none.
fn folders() -> Result<Vec<PathBuf>, String> {
    if let Some(v) = std::env::var_os(DIRS_VAR).filter(|v| !v.is_empty()) {
        let dirs: Vec<PathBuf> = v
            .to_string_lossy()
            .split(';')
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .collect();
        for d in &dirs {
            assert!(d.is_dir(), "game tier: {DIRS_VAR} names {}, not a folder", d.display());
        }
        return Ok(dirs);
    }
    let Some(r) = retail() else {
        return Err(format!(
            "{DIRS_VAR} and {RETAIL_VAR} are unset and the default retail BFBC2 folder holds no BFBC2Game.exe"
        ));
    };
    let dirs: Vec<PathBuf> = RETAIL_DIRS.iter().map(|d| r.join(d)).filter(|d| d.is_dir()).collect();
    if dirs.is_empty() {
        return Err(format!(
            "{DIRS_VAR} is unset and {} holds none of {RETAIL_DIRS:?}",
            r.display()
        ));
    }
    println!(
        "game tier: {DIRS_VAR} unset, reading the retail install {}",
        r.display()
    );
    Ok(dirs)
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

type Row = (String, String, u32, u32, u32, u32);

fn rows(h: &fbrb::Header) -> Vec<Row> {
    h.entries
        .iter()
        .map(|e| (e.name.clone(), e.type_name.clone(), e.flags, e.offset, e.size, e.size2))
        .collect()
}

#[derive(Default, Debug)]
struct Tally {
    bundles: usize,
    entries: usize,
    stored: usize,
    stored_byte_exact: usize,
    zipped_payload_identical: usize,
    field_mismatch: Vec<String>,
    dbx: usize,
    dbx_edit_exact: usize,
    dbx_reimport_exact: usize,
    dbx_fail: Vec<String>,
    refused: Vec<String>,
}

fn check(path: &Path, t: &mut Tally) {
    let raw = std::fs::read(path).expect("a bundle");
    let b = match Bundle::parse(&raw) {
        Ok(b) => b,
        Err(e) => {
            t.refused.push(format!("{}: {e}", path.display()));
            return;
        }
    };
    let out = b.to_bytes().expect("packed");
    let h0 = fbrb::read_header(&mut Cursor::new(&raw)).expect("a header");
    let h1 = fbrb::read_header(&mut Cursor::new(&out)).expect("the written header");
    t.bundles += 1;
    t.entries += h0.entries.len();
    let again = Bundle::parse(&out).expect("the written bundle");
    let same_data = again.entries.iter().zip(&b.entries).all(|(a, z)| a.data == z.data);
    if rows(&h0) != rows(&h1) || h0.zipped != h1.zipped || h0.payload_len != h1.payload_len || !same_data {
        t.field_mismatch.push(format!(
            "{}: rows {} zipped {} plen {:?}/{:?} data {}",
            path.display(),
            rows(&h0) == rows(&h1),
            h0.zipped == h1.zipped,
            h0.payload_len,
            h1.payload_len,
            same_data
        ));
    }
    if h0.zipped {
        // the decompressed payloads: every byte between and after the entries too
        let p0 = fbrb::read_payload(&mut Cursor::new(&raw), &h0, &h0.entries.iter().collect::<Vec<_>>());
        let p1 = fbrb::read_payload(&mut Cursor::new(&out), &h1, &h1.entries.iter().collect::<Vec<_>>());
        if p0.ok() == p1.ok() {
            t.zipped_payload_identical += 1;
        }
    } else {
        t.stored += 1;
        let s0 = usize::try_from(h0.payload_start).unwrap();
        let s1 = usize::try_from(h1.payload_start).unwrap();
        if raw.get(s0..) == out.get(s1..) && s0 == s1 {
            t.stored_byte_exact += 1;
        }
    }
    for e in &b.entries {
        if !dbx::is_binary(&e.data) {
            continue;
        }
        t.dbx += 1;
        match EditDbx::parse(&e.data).and_then(|d| d.write()) {
            Ok(w) if w == e.data => t.dbx_edit_exact += 1,
            Ok(_) => t
                .dbx_fail
                .push(format!("{} {}: EditDbx differs", path.display(), e.name)),
            Err(x) => t.dbx_fail.push(format!("{} {}: EditDbx {x}", path.display(), e.name)),
        }
        match dbx::to_xml(&e.data) {
            Ok(xml) => match dbxedit::reimport(&xml, &e.data) {
                Ok((w, _)) if w == e.data => t.dbx_reimport_exact += 1,
                Ok(_) => t
                    .dbx_fail
                    .push(format!("{} {}: reimport differs", path.display(), e.name)),
                Err(x) => t
                    .dbx_fail
                    .push(format!("{} {}: reimport {x:?}", path.display(), e.name)),
            },
            Err(x) => t.dbx_fail.push(format!("{} {}: to_xml {x}", path.display(), e.name)),
        }
    }
}

#[test]
#[ignore = "game tier: reads real bundles (FROSTBITE_ROUNDTRIP_DIRS, else the retail BFBC2's menu and mp_005)"]
fn bundles_and_partitions_round_trip() {
    let dirs = match folders() {
        Ok(d) => d,
        Err(why) => {
            assert!(
                !std::env::var(STRICT_VAR).is_ok_and(|v| v.trim() == "1"),
                "game tier ({STRICT_VAR}=1): {why}"
            );
            println!("game tier: SKIPPED: {why}");
            return;
        }
    };
    for folder in &dirs {
        let dir = folder.display();
        let mut files = Vec::new();
        walk(folder, &mut files);
        files.sort();
        let mut t = Tally::default();
        let start = std::time::Instant::now();
        for f in &files {
            check(f, &mut t);
        }
        println!(
            "{dir}: {} bundles ({} entries), {} stored ({} byte for byte), {} zipped ({} payloads identical); {} \
             partitions: {} byte for byte through EditDbx, {} through to_xml + reimport; {:.0} s",
            t.bundles,
            t.entries,
            t.stored,
            t.stored_byte_exact,
            t.bundles - t.stored,
            t.zipped_payload_identical,
            t.dbx,
            t.dbx_edit_exact,
            t.dbx_reimport_exact,
            start.elapsed().as_secs_f64()
        );
        for m in t.field_mismatch.iter().chain(&t.refused).chain(&t.dbx_fail).take(30) {
            println!("  {m}");
        }
        println!(
            "  RESULT {dir}: field_mismatch={} refused={} dbx_fail={}",
            t.field_mismatch.len(),
            t.refused.len(),
            t.dbx_fail.len()
        );
        // round TEST-PRUNE1: the tally was only printed, so a bundle or partition that did not come back still passed
        assert!(
            t.field_mismatch.is_empty() && t.refused.is_empty() && t.dbx_fail.is_empty(),
            "{dir}: {} header or data mismatches, {} bundles refused, {} partitions that did not come back",
            t.field_mismatch.len(),
            t.refused.len(),
            t.dbx_fail.len()
        );
        assert_eq!(t.stored_byte_exact, t.stored, "{dir}: stored bundles byte for byte");
        assert_eq!(
            t.zipped_payload_identical,
            t.bundles - t.stored,
            "{dir}: zipped bundles' payloads identical"
        );
        assert_eq!(
            (t.dbx_edit_exact, t.dbx_reimport_exact),
            (t.dbx, t.dbx),
            "{dir}: partitions byte for byte"
        );
    }
}
