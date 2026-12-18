//! Developer tool for Xbox package sets (round ONS-PORT-01b), not CI:
//!
//! ```text
//! xbox_set info <package file>...                        header values and the file table (path, size)
//! xbox_set pin --set <id> --out <set file> [--prefix <p>]... <package id>=<package file>...
//!                                                        pins the packages and the SHA-256 of their files under
//!                                                        the prefixes (lower-case, `/`-separated; none: all)
//! xbox_set extract --set <set file> --store <dir> [--only <prefix>]... <package file or folder>...
//!                                                        files the set's files into the store, checked
//! ```
#![allow(clippy::print_stdout, reason = "a developer tool's report")]

use std::path::Path;

use xenolith_recipe::xbox::{Input, PackageSet, PinnedFile, PinnedPackage, XboxStore, hash_package_files, identify};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("info") => info(args.get(1..).unwrap_or_default()),
        Some("pin") => pin(args.get(1..).unwrap_or_default()),
        Some("extract") => extract(args.get(1..).unwrap_or_default()),
        _ => Err("xbox_set info|pin|extract ... (see the source's doc comment)".into()),
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn info(paths: &[String]) -> Result<(), String> {
    for p in paths {
        let (i, entries) = identify(Path::new(p))?;
        println!(
            "package {p}\n  magic {} title {} ({}) type {} content {} media {} version {} base {} len {} files {}\n  name {}",
            i.magic,
            i.title_id,
            i.title_name,
            i.content_type,
            i.content_id,
            i.media_id,
            i.version,
            i.base_version,
            i.len,
            i.files,
            i.display_name
        );
        for e in entries.iter().filter(|e| !e.dir) {
            println!("  {} {}", String::from_utf8_lossy(&e.path), e.size);
        }
    }
    Ok(())
}

fn pin(args: &[String]) -> Result<(), String> {
    let (mut id, mut out, mut prefixes, mut pkgs) = (None, None, Vec::new(), Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--set" => id = it.next().cloned(),
            "--out" => out = it.next().cloned(),
            "--prefix" => prefixes.push(it.next().ok_or("--prefix <p>")?.to_ascii_lowercase()),
            other => pkgs.push(other.split_once('=').ok_or(format!("`{other}`: <id>=<file>"))?),
        }
    }
    let mut set = PackageSet {
        id: id.ok_or("--set <id>")?,
        ..PackageSet::default()
    };
    let pre: Vec<&str> = prefixes.iter().map(String::as_str).collect();
    for (pid, file) in pkgs {
        let (i, _) = identify(Path::new(file))?;
        set.packages.push(PinnedPackage {
            id: pid.to_ascii_uppercase(),
            title_id: i.title_id,
            content_type: i.content_type,
            content_id: i.content_id,
            len: i.len,
            display_name: i.display_name,
        });
        let t = std::time::Instant::now();
        let files = hash_package_files(Path::new(file), &pre)?;
        eprintln!(
            "{pid}: {} files hashed in {:.1} s",
            files.len(),
            t.elapsed().as_secs_f64()
        );
        for (path, sha256, len) in files {
            set.files.push(PinnedFile {
                package: pid.to_ascii_uppercase(),
                path,
                sha256,
                len,
            });
        }
    }
    let text = set.to_text();
    PackageSet::parse(&text).map_err(|e| format!("written set does not read back: {e}"))?;
    std::fs::write(out.ok_or("--out <file>")?, text).map_err(|e| e.to_string())
}

fn extract(args: &[String]) -> Result<(), String> {
    let (mut set, mut store, mut only, mut inputs) = (None, None, Vec::new(), Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--set" => set = it.next().cloned(),
            "--store" => store = it.next().cloned(),
            "--only" => only.push(it.next().ok_or("--only <prefix>")?.to_ascii_lowercase()),
            other => inputs.push(Input::open(Path::new(other))?),
        }
    }
    let set_file = set.ok_or("--set <file>")?;
    let set = PackageSet::parse(&std::fs::read_to_string(&set_file).map_err(|e| format!("{set_file}: {e}"))?)?;
    let wanted: Vec<PinnedFile> = set
        .files
        .iter()
        .filter(|f| {
            let low = f.source_path().to_ascii_lowercase();
            only.is_empty() || only.iter().any(|o| low.starts_with(o))
        })
        .cloned()
        .collect();
    let store = XboxStore::new(Path::new(&store.ok_or("--store <dir>")?));
    let t = std::time::Instant::now();
    let rep = store.extract(&set, &inputs, &wanted)?;
    println!(
        "wanted {} kept {} from_package {} from_folder {} bytes {} refused {} secs {:.1}",
        wanted.len(),
        rep.kept,
        rep.from_package,
        rep.from_folder,
        rep.bytes,
        rep.refused.len(),
        t.elapsed().as_secs_f64()
    );
    for (p, path) in &rep.matched {
        println!("matched {p} {}", path.display());
    }
    for (path, why) in &rep.unknown {
        println!("unknown {}: {why}", path.display());
    }
    for r in &rep.refused {
        println!("refused {r}");
    }
    if rep.ok() { Ok(()) } else { Err("files refused".into()) }
}
