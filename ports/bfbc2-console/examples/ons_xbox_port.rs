//! Developer proof tool for the Onslaught Xbox sources (round ONS-PORT-01b), not CI:
//!
//! ```text
//! ons_xbox_port --set <set file> --scratch <dir> --stages <apps/xenolith/src/stages.rs> <package file or folder>...
//! ```
//!
//! 1. every file of the set is filed into `<scratch>/store` from the inputs (checked by SHA-256);
//! 2. every pinned `.fbrb` is ported into two empty caches, `<scratch>/cache-a` and `cache-b` (two cold runs), and
//!    once more into `cache-a` (a cache hit): the outputs' SHA-256 must agree (the determinism proof);
//! 3. for each level's `level-00.fbrb`, a recipe of `copy` ops from a `port` source of an `xbox` source is assembled
//!    through [`XboxSources`] and must equal the ported bundle byte for byte; the same recipe with a wrong `xbox` hash
//!    must be refused before any read.
//!
//! One JSON line per step on stdout. The stage versions are read from the stage table's source (a developer tool; the
//! installer reads `xenolith contract`'s `stage_versions`).
#![allow(clippy::print_stdout, reason = "a developer tool's report")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use frostbite_recipe::{Fbrb, SourceIndex, derive_copies};
use xenolith_port_bfbc2_console::xbox_port::FbrbPorter;
use xenolith_recipe::text::{Digest, HashAlgo, Op, Source, SourceKind};
use xenolith_recipe::xbox::{Input, PackageSet, PortCache, Porter, XboxSources, XboxStore};
use xenolith_recipe::{HashMemo, Options, Roots, assemble};

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn stage_versions(stages_rs: &Path) -> Result<BTreeMap<String, u32>, String> {
    let t = std::fs::read_to_string(stages_rs).map_err(|e| format!("{}: {e}", stages_rs.display()))?;
    let re = regex::Regex::new(r#"stage\(\s*"([a-z0-9.\-]+)",\s*(\d+)"#).map_err(|e| e.to_string())?;
    Ok(re
        .captures_iter(&t)
        .filter_map(|c| Some((c.get(1)?.as_str().to_owned(), c.get(2)?.as_str().parse().ok()?)))
        .collect())
}

#[allow(clippy::too_many_lines, reason = "the proof's steps in order")]
fn run() -> Result<(), String> {
    let (mut set, mut scratch, mut stages, mut inputs) = (None, None, None, Vec::new());
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--set" => set = it.next().cloned(),
            "--scratch" => scratch = it.next().map(PathBuf::from),
            "--stages" => stages = it.next().map(PathBuf::from),
            other => inputs.push(Input::open(Path::new(other))?),
        }
    }
    let set_file = set.ok_or("--set <file>")?;
    let set = PackageSet::parse(&std::fs::read_to_string(&set_file).map_err(|e| format!("{set_file}: {e}"))?)?;
    let scratch = scratch.ok_or("--scratch <dir>")?;
    let porter = FbrbPorter::new(&stage_versions(&stages.ok_or("--stages <stages.rs>")?)?)?;
    println!(
        "{{\"step\":\"porter\",\"id\":\"{}\",\"versions\":\"{}\"}}",
        porter.id(),
        porter.versions()
    );

    // 1. the store
    let store = XboxStore::new(&scratch.join("store"));
    let t = Instant::now();
    let rep = store.extract(&set, &inputs, &set.files)?;
    println!(
        "{{\"step\":\"extract\",\"files\":{},\"kept\":{},\"from_package\":{},\"from_folder\":{},\"bytes\":{},\"refused\":{},\"unknown\":{},\"secs\":{:.1}}}",
        set.files.len(),
        rep.kept,
        rep.from_package,
        rep.from_folder,
        rep.bytes,
        rep.refused.len(),
        rep.unknown.len(),
        t.elapsed().as_secs_f64()
    );
    for r in &rep.refused {
        eprintln!("refused {r}");
    }
    if !rep.ok() {
        return Err("extract refused files".into());
    }

    // 2. ports: two cold caches, then a hit
    let (cache_a, cache_b) = (
        PortCache::new(&scratch.join("cache-a")),
        PortCache::new(&scratch.join("cache-b")),
    );
    let mut port_out: BTreeMap<String, Digest> = BTreeMap::new();
    let mut all_same = true;
    for f in set
        .files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".fbrb"))
    {
        let input = store.path_of(&f.sha256);
        let t1 = Instant::now();
        let a = cache_a.ensure(&porter, &input, &f.sha256)?;
        let s1 = t1.elapsed().as_secs_f64();
        let t2 = Instant::now();
        let b = cache_b.ensure(&porter, &input, &f.sha256)?;
        let s2 = t2.elapsed().as_secs_f64();
        let t3 = Instant::now();
        let c = cache_a.ensure(&porter, &input, &f.sha256)?;
        let s3 = t3.elapsed().as_secs_f64();
        let same = a.sha256 == b.sha256 && a.len == b.len && c.hit && c.sha256 == a.sha256 && !a.hit && !b.hit;
        // the cached bytes themselves, not only the records
        let (da, _) = xenolith_recipe::hash::file_digest(&a.path, HashAlgo::Sha256)?;
        let (db, _) = xenolith_recipe::hash::file_digest(&b.path, HashAlgo::Sha256)?;
        let same = same && da == a.sha256 && db == b.sha256;
        all_same &= same;
        println!(
            "{{\"step\":\"port\",\"file\":\"{}\",\"in_len\":{},\"out\":\"{}\",\"out_len\":{},\"identical\":{same},\"cold1_s\":{s1:.2},\"cold2_s\":{s2:.2},\"hit_s\":{s3:.3}}}",
            f.source_path(),
            f.len,
            a.sha256.text(),
            a.len
        );
        port_out.insert(f.source_path(), a.sha256);
    }

    // 3. assemble each level-00 from `copy` ops of a `port` source, through XboxSources
    let roots = Roots::new();
    let sources = XboxSources {
        roots,
        set: &set,
        store: store.clone(),
        cache: cache_a.clone(),
        porter: Some(&porter),
    };
    let mut memo = HashMemo::default();
    let mut assembled_ok = true;
    for f in set
        .files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with("/level-00.fbrb"))
    {
        let out_hash = port_out.get(&f.source_path()).ok_or("no port")?;
        let ported_file = cache_a.path(&porter, &f.sha256);
        let dir = ported_file.parent().ok_or("cache path")?;
        let name = ported_file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or("cache name")?;
        let mut idx = SourceIndex::default();
        idx.add_file(dir, &name, SourceKind::Ported)?;
        let target = f.path.clone();
        let mut r = derive_copies(&ported_file, "ons", &target, &idx, HashAlgo::Sha256, &|_| "none".into())?;
        r.version = 2;
        r.container = frostbite_recipe::ID.into();
        let made = r.entries.iter().filter(|e| matches!(e.op, Op::Made { .. })).count();
        r.sources = vec![
            Source {
                id: "X1".into(),
                kind: SourceKind::Xbox,
                path: f.source_path(),
                hash: Some(f.sha256.clone()),
            },
            Source {
                id: "P1".into(),
                kind: SourceKind::Port,
                path: "X1".into(),
                hash: Some(out_hash.clone()),
            },
        ];
        for e in &mut r.entries {
            if let Op::Copy { src, .. } = &mut e.op {
                *src = 1;
            }
        }
        // the text form round-trips (what 01e writes is what the assembler reads)
        let r = xenolith_recipe::Recipe::parse(&r.to_text())?;
        let prep = sources.prepare(&[&r], &inputs)?;
        let stage = scratch.join("stage");
        let out_root = scratch.join("assembled");
        let out = r.out_path(&out_root)?;
        let _ = std::fs::remove_file(&out);
        let t = Instant::now();
        let opts = Options::new(
            xenolith_port_bfbc2_console::ons_recipe::FAMILY,
            xenolith_recipe::FORMAT,
            xenolith_recipe::FileCheck::Require,
            &stage,
        );
        let o = assemble(&r, &Fbrb, &sources, &opts, &mut memo, &out_root)?;
        let identical =
            o.ok() && o.file_identical && xenolith_recipe::hash::file_digest(&out, HashAlgo::Sha256)?.0 == *out_hash;
        let _ = std::fs::remove_dir_all(&out_root);
        // a wrong pin: refused before any read, the source named
        let mut bad = r.clone();
        if let Some(s) = bad.sources.get_mut(0) {
            s.hash = Some(Digest::new(HashAlgo::Sha256, &"0".repeat(64)));
        }
        let refused = match sources.prepare(&[&bad], &inputs) {
            Err(e) => e.contains("package set") && e.contains(&f.path),
            Ok(_) => false,
        };
        assembled_ok &= identical && refused && made == 0 && prep.ok() && prep.port_hits == 1;
        println!(
            "{{\"step\":\"assemble\",\"target\":\"{target}\",\"entries\":{},\"made\":{made},\"port_hits\":{},\"identical\":{identical},\"wrong_pin_refused\":{refused},\"secs\":{:.1},\"failures\":{}}}",
            r.entries.len(),
            prep.port_hits,
            t.elapsed().as_secs_f64(),
            o.failures.len()
        );
    }
    println!("{{\"step\":\"done\",\"ports_identical\":{all_same},\"assembled_identical\":{assembled_ok}}}");
    if all_same && assembled_ok {
        Ok(())
    } else {
        Err("a check failed".into())
    }
}
