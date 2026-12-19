//! Real-data proofs and measurements of the assembler (round ONS-PORT-01a); not part of CI.
//!
//! ```text
//! recipe_proof v1 <recipes dir> <BFBC2 folder> <modules/bf1943/ported> <made store> <scratch dir>
//!     assembles every format-1 recipe (BF1943's) into <scratch>, one target at a time (deleted after hashing),
//!     and prints one JSON line per target and a total
//! recipe_proof extract-made <recipes dir> <installed module dir> <made store>
//!     fills a made store from installed bundles (BF43-SETUP-01's stand-in for producers not yet ported): each
//!     recipe's made entries copied out of `<module>/<target>`, SHA-1-checked; prints counts
//! recipe_proof rederive <recipes dir> <installed module dir> <BFBC2 folder> <ported dir> <out recipes dir>
//!     derives copy-only format-1 recipes (`derive_copies`) of the installed targets, from the sources the shipped
//!     recipes name (made groups kept by name), and writes them to <out>
//! recipe_proof bench <scratch dir> <MiB>
//!     writes a stored synthetic source bundle of about <MiB> (64 entries), assembles a zipped target copying all of
//!     it twice (Report, then Require against the first digest), and prints the times; the caller watches the
//!     process's peak working set
//! ```
#![allow(
    clippy::print_stdout,
    clippy::indexing_slicing,
    clippy::many_single_char_names,
    clippy::cast_precision_loss,
    clippy::too_many_lines,
    missing_docs,
    reason = "a developer tool, not CI"
)]

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use frostbite_core::fbrb::stream::pack_rows_stream;
use frostbite_core::fbrb::{Layout, Manifest, ManifestLine, Padding, SourceRow};
use frostbite_recipe::{Fbrb, layout_text};
use xenolith_recipe::text::{Digest, Entry, HashAlgo, Op, Recipe, Source, SourceKind};
use xenolith_recipe::{FileCheck, HashMemo, Options, Roots, assemble};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("v1") if args.len() == 6 => v1(&args[1..]),
        Some("extract-made") if args.len() == 4 => {
            extract_made(Path::new(&args[1]), Path::new(&args[2]), Path::new(&args[3]))
        }
        Some("rederive") if args.len() == 6 => rederive(&args[1..]),
        Some("bench") if args.len() == 3 => bench(Path::new(&args[1]), args[2].parse().unwrap_or(600)),
        _ => Err("usage: see the file's doc comment".into()),
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn extract_made(recipes: &Path, module: &Path, store: &Path) -> Result<(), String> {
    use xenolith_recipe::ContainerFile;
    let mut files: Vec<PathBuf> = fs::read_dir(recipes)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .collect();
    files.sort();
    let (mut copied, mut had, mut wrong, mut absent) = (0usize, 0usize, 0usize, 0usize);
    for f in files {
        let r = xenolith_recipe::read_file(&f)?;
        let installed = module.join(&r.target);
        let mut b = frostbite_recipe::FbrbFile::open(&installed)?;
        let mut want: std::collections::BTreeMap<usize, String> = std::collections::BTreeMap::new();
        for e in &r.entries {
            if !matches!(e.op, Op::Made { .. }) {
                continue;
            }
            if xenolith_recipe::made_path(store, &e.sha1).is_file() {
                had += 1;
                continue;
            }
            match b.find(&e.name) {
                Some(i) => {
                    want.insert(i, e.sha1.clone());
                }
                None => absent += 1,
            }
        }
        fs::create_dir_all(store).map_err(|e| e.to_string())?;
        let tmp = |i: usize| store.join(format!("incoming{i}.tmp"));
        let mut open: std::collections::HashMap<usize, (BufWriter<File>, sha1_smol::Sha1)> =
            std::collections::HashMap::new();
        let mut results: Vec<(usize, String)> = Vec::new();
        let cell = std::cell::RefCell::new(&mut open);
        b.stream(
            &want.keys().copied().collect::<Vec<_>>(),
            &mut |i, d| {
                let mut c = cell.borrow_mut();
                if let std::collections::hash_map::Entry::Vacant(v) = c.entry(i) {
                    v.insert((
                        BufWriter::new(File::create(tmp(i)).map_err(|e| e.to_string())?),
                        sha1_smol::Sha1::new(),
                    ));
                }
                if let Some((w, h)) = c.get_mut(&i) {
                    w.write_all(d).map_err(|e| e.to_string())?;
                    h.update(d);
                }
                Ok(())
            },
            &mut |i| {
                let taken = cell.borrow_mut().remove(&i);
                let h = if let Some((mut w, h)) = taken {
                    w.flush().map_err(|e| e.to_string())?;
                    h.digest().to_string()
                } else {
                    File::create(tmp(i)).map_err(|e| e.to_string())?;
                    sha1_smol::Sha1::new().digest().to_string()
                };
                let sha = want.get(&i).cloned().unwrap_or_default();
                if h == sha {
                    let p = xenolith_recipe::made_path(store, &sha);
                    fs::create_dir_all(p.parent().ok_or("parent")?).map_err(|e| e.to_string())?;
                    fs::rename(tmp(i), &p).map_err(|e| e.to_string())?;
                } else {
                    let _ = fs::remove_file(tmp(i));
                }
                results.push((i, h));
                Ok(())
            },
        )?;
        for (i, h) in results {
            if want.get(&i) == Some(&h) {
                copied += 1;
            } else {
                wrong += 1;
            }
        }
    }
    println!("{{\"copied\":{copied},\"already\":{had},\"differs_in_install\":{wrong},\"absent_in_install\":{absent}}}");
    Ok(())
}

fn rederive(a: &[String]) -> Result<(), String> {
    let (recipes, module, stock, ported, out) = (
        Path::new(&a[0]),
        Path::new(&a[1]),
        Path::new(&a[2]),
        Path::new(&a[3]),
        Path::new(&a[4]),
    );
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let mut files: Vec<PathBuf> = fs::read_dir(recipes)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .collect();
    files.sort();
    let shipped: Vec<Recipe> = files
        .iter()
        .map(|f| xenolith_recipe::read_file(f))
        .collect::<Result<_, _>>()?;
    let mut ix = frostbite_recipe::SourceIndex::default();
    let mut groups: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for r in &shipped {
        for s in &r.sources {
            let root = if s.kind == SourceKind::Stock { stock } else { ported };
            ix.add_file(root, &s.path, s.kind)?;
        }
        for e in &r.entries {
            if let Op::Made { group } = &e.op {
                groups.insert(e.name.to_ascii_lowercase(), group.clone());
            }
        }
    }
    let group = |n: &str| {
        groups
            .get(&n.to_ascii_lowercase())
            .cloned()
            .unwrap_or_else(|| "objects".into())
    };
    let t0 = Instant::now();
    for r in &shipped {
        let d = frostbite_recipe::derive_copies(
            &module.join(&r.target),
            "bf1943",
            &r.target,
            &ix,
            HashAlgo::Sha1,
            &group,
        )?;
        let text = d.to_v1_text()?;
        fs::write(out.join(xenolith_recipe::recipe_file_name(&r.target)), text).map_err(|e| e.to_string())?;
        let c = d.op_counts();
        println!(
            "{{\"target\":\"{}\",\"entries\":{},\"copy\":{},\"made\":{},\"x\":{},\"same_file_as_shipped\":{}}}",
            d.target,
            d.entries.len(),
            c.get("copy").unwrap_or(&0),
            c.get("made").unwrap_or(&0),
            c.get("x").unwrap_or(&0),
            d.file == r.file
        );
    }
    println!("{{\"derive_secs\":{:.1}}}", t0.elapsed().as_secs_f64());
    Ok(())
}

fn v1(a: &[String]) -> Result<(), String> {
    let (recipes, stock, ported, made, scratch) = (
        Path::new(&a[0]),
        Path::new(&a[1]),
        Path::new(&a[2]),
        Path::new(&a[3]),
        Path::new(&a[4]),
    );
    fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    let roots = Roots::new()
        .with(SourceKind::Stock, stock)
        .with(SourceKind::Ported, ported);
    let mut files: Vec<PathBuf> = fs::read_dir(recipes)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .collect();
    files.sort();
    let mut memo = HashMemo::default();
    let (mut targets, mut entries, mut identical, mut ok) = (0usize, 0usize, 0usize, 0usize);
    let t0 = Instant::now();
    for f in files {
        let r = xenolith_recipe::read_file(&f)?;
        let out_root = scratch.join("target");
        let stage = scratch.join("stage");
        // BF1943's format-1 recipes: their tests and hand-made files carry placeholder file hashes, so the file is
        // reported, not required (the caller's choice, not the file's)
        let mut opts = Options::new("bf1943", 1, FileCheck::Report, &stage);
        opts.made = Some(made);
        let t = Instant::now();
        let o = match assemble(&r, &Fbrb, &roots, &opts, &mut memo, &out_root) {
            Ok(o) => o,
            Err(e) => {
                println!(
                    "{{\"target\":\"{}\",\"entries\":{},\"ok\":false,\"refused\":\"{}\"}}",
                    r.target,
                    r.entries.len(),
                    e.replace('"', "'")
                );
                targets += 1;
                entries += r.entries.len();
                continue;
            }
        };
        let secs = t.elapsed().as_secs_f64();
        targets += 1;
        entries += r.entries.len();
        identical += usize::from(o.file_identical);
        ok += usize::from(o.ok());
        let counts: Vec<String> = o.staged.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect();
        let missing: Vec<String> = o.missing_made.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect();
        println!(
            "{{\"target\":\"{}\",\"entries\":{},\"ok\":{},\"file_identical\":{},\"secs\":{secs:.2},\"stage_mb\":{:.1},\"staged\":{{{}}},\"missing_made\":{{{}}},\"failures\":{}}}",
            r.target,
            r.entries.len(),
            o.ok(),
            o.file_identical,
            o.stage_bytes as f64 / 1_048_576.0,
            counts.join(","),
            missing.join(","),
            o.failures.len()
        );
        for fl in o.failures.iter().take(5) {
            println!("  failure: {fl}");
        }
        let _ = fs::remove_dir_all(&out_root);
    }
    println!(
        "{{\"total\":{{\"targets\":{targets},\"entries\":{entries},\"ok\":{ok},\"file_identical\":{identical},\"secs\":{:.1}}}}}",
        t0.elapsed().as_secs_f64()
    );
    Ok(())
}

/// xorshift bytes, every other MiB a repeating pattern (half compressible, as a level's mix of textures and DBX).
fn fill(seed: u64, len: usize, w: &mut dyn Write) -> Result<(), String> {
    let mut s = seed | 1;
    let mut buf = vec![0u8; 1 << 20];
    let mut left = len;
    let mut block = 0usize;
    while left > 0 {
        let n = left.min(buf.len());
        if block.is_multiple_of(2) {
            for c in buf.as_chunks_mut::<8>().0 {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                *c = s.to_le_bytes();
            }
        } else {
            for (i, b) in buf.iter_mut().enumerate() {
                *b = (i % 251) as u8;
            }
        }
        w.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        left -= n;
        block += 1;
    }
    Ok(())
}

fn bench(scratch: &Path, mib: usize) -> Result<(), String> {
    let gen_dir = scratch.join("gen");
    let stock = scratch.join("stock");
    fs::create_dir_all(&gen_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(stock.join("Package")).map_err(|e| e.to_string())?;
    let n = 64usize;
    let each = mib * 1_048_576 / n;
    let t = Instant::now();
    let mut lines = Vec::new();
    let mut rows = Vec::new();
    let mut entries = Vec::new();
    for i in 0..n {
        let p = gen_dir.join(format!("e{i}.bin"));
        // sizes vary a little so offsets are not all aligned
        let len = each + i * 4097;
        let mut w = BufWriter::new(File::create(&p).map_err(|e| e.to_string())?);
        let mut h = xenolith_recipe::hash::HashingWriter::new(&mut w, HashAlgo::Sha1);
        fill(i as u64 + 7, len, &mut h)?;
        let (_, d, _) = h.finish();
        w.flush().map_err(|e| e.to_string())?;
        let name = format!("Levels/Bench/e{i:02}.res");
        let size = u32::try_from(len).map_err(|_| "entry too large")?;
        lines.push(ManifestLine {
            name: name.clone(),
            type_name: "ITexture".into(),
            flags: 0x1_0000,
            size2: size,
            size: Some(size),
        });
        rows.push(SourceRow {
            src: Some(p),
            len,
            size2: size,
        });
        entries.push(Entry {
            op: Op::Copy { src: 0, name: None },
            sha1: d.hex,
            name,
            meta: format!("ITexture|00010000|{size}|{size}"),
        });
    }
    let src_layout = Layout {
        zipped: false,
        padding: Some(Padding::Gap64),
        header_align: 1,
        plen_size2: false,
        size2_minus64: false,
    };
    let src_path = stock.join("Package/bench-00.fbrb");
    {
        let mut w = BufWriter::new(File::create(&src_path).map_err(|e| e.to_string())?);
        pack_rows_stream(
            &Manifest {
                layout: src_layout,
                lines,
            },
            &rows,
            &mut w,
        )
        .map_err(|e| match e {
            frostbite_core::fbrb::stream::StreamError::Pack(e) => e.to_string(),
            frostbite_core::fbrb::stream::StreamError::Write(e) => e.to_string(),
        })?;
        w.flush().map_err(|e| e.to_string())?;
    }
    let _ = fs::remove_dir_all(&gen_dir);
    let src_len = fs::metadata(&src_path).map_err(|e| e.to_string())?.len();
    println!(
        "{{\"generate_secs\":{:.1},\"source_bytes\":{src_len}}}",
        t.elapsed().as_secs_f64()
    );
    let mut r = Recipe::new(
        "ons",
        "levels/bench/level-00.fbrb",
        Digest::new(HashAlgo::Sha256, &"0".repeat(64)),
        0,
        &layout_text(&Layout::default()),
    );
    r.sources.push(Source {
        id: "S1".into(),
        kind: SourceKind::Stock,
        path: "Package/bench-00.fbrb".into(),
        hash: Some(xenolith_recipe::hash::file_digest(&src_path, HashAlgo::Sha256)?.0),
    });
    r.entries = entries;
    let r = Recipe::parse(&r.to_text())?;
    let roots = Roots::new().with(SourceKind::Stock, &stock);
    let stage = scratch.join("stage");
    let out = scratch.join("out");
    let mut memo = HashMemo::default();
    let opts = Options::new("ons", 2, FileCheck::Report, &stage);
    let t = Instant::now();
    let o = assemble(&r, &Fbrb, &roots, &opts, &mut memo, &out)?;
    let first = t.elapsed().as_secs_f64();
    let (d, len) = o.file.clone().ok_or("no file")?;
    println!(
        "{{\"run\":1,\"secs\":{first:.1},\"written\":{},\"failures\":{},\"out_bytes\":{len},\"stage_mb\":{:.0},\"sources_hashed\":{}}}",
        o.written,
        o.failures.len(),
        o.stage_bytes as f64 / 1_048_576.0,
        o.sources_hashed
    );
    // again, the digest now required: the same bytes, the source's hash from the memo
    let mut r2 = r.clone();
    r2.file = d;
    r2.file_len = len;
    let opts = Options::new("ons", 2, FileCheck::Require, &stage);
    let t = Instant::now();
    let o2 = assemble(&r2, &Fbrb, &roots, &opts, &mut memo, &out)?;
    println!(
        "{{\"run\":2,\"secs\":{:.1},\"ok\":{},\"file_identical\":{},\"memo_hits\":{}}}",
        t.elapsed().as_secs_f64(),
        o2.ok(),
        o2.file_identical,
        memo.hits
    );
    let _ = fs::remove_dir_all(scratch.join("out"));
    let _ = fs::remove_dir_all(&stock);
    Ok(())
}
