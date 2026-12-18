//! Real-data proof of the `dbx` op (round ONS-PORT-01c); a developer tool, not CI. Reads only.
//!
//! ```text
//! dbx_proof <reference module> <BFBC2 folder> <ported dir> <raw Xbox dir> <out.json> [<samples dir>]
//! ```
//!
//! Every `.dbx` entry of the reference's level bundles (`levels/<lv>` and `dist/levels/<lv>` of the four Onslaught
//! levels) whose SHA-1 no stock PC bundle (`Package`, `Dist`; streaming banks left out), raw Xbox bundle or ported
//! Xbox bundle holds is a *made* partition. Each is derived against every base candidate by name (the ported Xbox
//! partition of its name, the stock one - its own PC level's first - and both again under the PC name
//! `Levels/MP_00N` for `Levels/ONS_MP_00N`) and against none; the smallest delta that reproduces it wins (derive
//! applies its own output before it hands it back). A partition whose partition GUID is the port's
//! `uuid5(opfor-linux:<name>)`, or named `materials_linux`, is of Linux origin and derived values-only.
//!
//! The JSON gives the counts (made, reproduced, exceptions with their reasons), the base kinds chosen, the delta
//! sizes, and the size of each target's recipe text (every entry line, the dbx bodies; other made entries as one
//! line each) raw and gzip-compressed. `<samples dir>` gets a few bodies to read (they hold DICE values: scratch).
#![allow(
    clippy::print_stdout,
    clippy::indexing_slicing,
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    clippy::type_complexity,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::case_sensitive_file_extension_comparisons,
    clippy::manual_let_else,
    clippy::iter_over_hash_type,
    clippy::uninlined_format_args,
    clippy::format_push_string,
    clippy::unnecessary_sort_by,
    missing_docs,
    reason = "a developer tool, not CI"
)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use frostbite_recipe::FbrbFile;
use frostbite_recipe::dbx::{self, BaseRef, DeriveOptions, uuid5};
use serde_json::json;
use xenolith_recipe::{ContainerFile, sha1_hex};

const LEVELS: [&str; 4] = ["ons_mp_002", "ons_mp_004", "ons_mp_005", "ons_mp_008"];

fn bundles(top: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(top) else { return };
    let mut v: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    v.sort();
    for p in v {
        if p.is_dir() {
            bundles(&p, out);
        } else {
            let n = p
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if n.ends_with(".fbrb") && !n.starts_with("streaming_") {
                out.push(p);
            }
        }
    }
}

/// The `.dbx` entries of a bundle: `(index, name, bytes)` for those `keep` says yes to (by name and SHA-1), the
/// SHA-1 of every one given to `seen`.
fn dbx_entries(
    path: &Path,
    seen: &mut dyn FnMut(usize, &str, &[u8]),
    keep: &dyn Fn(&str, &str) -> bool,
) -> Result<Vec<(usize, String, Vec<u8>)>, String> {
    let mut f = FbrbFile::open(path)?;
    let entries = f.header().entries.clone();
    let wanted: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.is_deleted() && e.name.to_ascii_lowercase().ends_with(".dbx"))
        .map(|(i, _)| i)
        .collect();
    let mut buf: HashMap<usize, Vec<u8>> = HashMap::new();
    let mut out = Vec::new();
    let mut done = Vec::new();
    f.stream(
        &wanted,
        &mut |i, d| {
            buf.entry(i).or_default().extend_from_slice(d);
            Ok(())
        },
        &mut |i| {
            done.push(i);
            Ok(())
        },
    )?;
    for i in done {
        let data = buf.remove(&i).unwrap_or_default();
        let name = &entries[i].name;
        let h = sha1_hex(&data);
        seen(i, &h, &data);
        if keep(name, &h) {
            out.push((i, name.clone(), data));
        }
    }
    Ok(out)
}

fn is_linux(name: &str, data: &[u8]) -> bool {
    let low = name.to_ascii_lowercase();
    if low.contains("materials_linux") {
        return true;
    }
    let g = uuid5(&format!("opfor-linux:{low}"));
    let needle = g.as_bytes();
    data.windows(needle.len()).take(64 * 1024).any(|w| w == needle)
}

fn gz(b: &[u8]) -> usize {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let _ = e.write_all(b);
    e.finish().map(|v| v.len()).unwrap_or(0)
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 5 {
        eprintln!("usage: see the file's doc comment");
        std::process::exit(2);
    }
    if let Err(e) = run(&a) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run(a: &[String]) -> Result<(), String> {
    let t0 = Instant::now();
    let (reference, stock, ported, xbox) = (Path::new(&a[0]), Path::new(&a[1]), Path::new(&a[2]), Path::new(&a[3]));
    let samples = a.get(5).map(PathBuf::from);
    // 1. every partition the player's bytes hold: hashes, and the bases by name
    let mut known: HashSet<String> = HashSet::new();
    let mut base_files: Vec<(String, PathBuf)> = Vec::new();
    let mut by_name: HashMap<String, Vec<(usize, usize)>> = HashMap::new(); // lower name -> (file, entry)
    let mut orig: HashMap<(usize, usize), String> = HashMap::new();
    // every base partition by its partition GUID and primary instance (as stored): the GUID ancestry of seeded ones
    let mut by_guid: Vec<(Vec<u8>, (usize, usize))> = Vec::new();
    let mut scan = |kind: &str, top: &Path, index: bool| -> Result<usize, String> {
        let mut v = Vec::new();
        bundles(top, &mut v);
        let mut n = 0;
        for p in v {
            let fi = base_files.len();
            base_files.push((kind.to_owned(), p.clone()));
            let f = match FbrbFile::open(&p) {
                Ok(f) => f,
                Err(_) => continue,
            };
            if index {
                for (i, e) in f.header().entries.iter().enumerate() {
                    let low = e.name.to_ascii_lowercase();
                    if !e.is_deleted() && low.ends_with(".dbx") {
                        by_name.entry(low).or_default().push((fi, i));
                        orig.insert((fi, i), e.name.clone());
                    }
                }
            }
            drop(f);
            dbx_entries(
                &p,
                &mut |i, h, data| {
                    known.insert(h.to_owned());
                    n += 1;
                    if index && let Some((g, prim)) = dbx::partition_guids(data) {
                        for x in [g, prim] {
                            if !x.is_empty() {
                                by_guid.push((x, (fi, i)));
                            }
                        }
                    }
                },
                &|_, _| false,
            )
            .map_err(|e| format!("{}: {e}", p.display()))?;
        }
        Ok(n)
    };
    let n_ported = scan("ported", ported, true)?;
    let n_package = scan("stock", &stock.join("Package"), true)?;
    let n_dist = scan("stock", &stock.join("Dist"), true)?;
    let n_xbox = scan("xbox", xbox, false)?;
    let t_index = t0.elapsed().as_secs_f64();
    println!("indexed: ported {n_ported}, stock {n_package}+{n_dist}, xbox {n_xbox} partitions in {t_index:.0} s");

    // 2. per level: the made partitions, their bases, the deltas
    let mut levels = serde_json::Map::new();
    let mut exceptions = Vec::new();
    let mut total = BTreeMap::<&str, usize>::new();
    let mut base_kinds = BTreeMap::<String, usize>::new();
    let mut largest: Vec<(usize, String, String)> = Vec::new();
    let mut linux_list = Vec::new();
    let mut sums = dbx::Stats::default();
    let mut sample_n = 0;
    let mut cats: BTreeMap<&str, (usize, usize, String)> = BTreeMap::new();
    for lv in LEVELS {
        let pc = lv.trim_start_matches("ons_");
        let mut refs = Vec::new();
        bundles(&reference.join("levels").join(lv), &mut refs);
        bundles(&reference.join("dist/levels").join(lv), &mut refs);
        let mut lv_json = serde_json::Map::new();
        let (mut lv_made, mut lv_ok, mut lv_bytes, mut lv_recipe_raw, mut lv_recipe_gz, mut lv_body_gz) =
            (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
        for rp in refs {
            let rel = rp
                .strip_prefix(reference)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let made = dbx_entries(&rp, &mut |_, _, _| {}, &|_, h| !known.contains(h))?;
            // the bases these partitions may use, read once per base bundle
            let cands = |name: &str| -> Vec<(String, (usize, usize))> {
                let low = name.to_ascii_lowercase();
                let renamed = low.replace(&format!("levels/{lv}"), &format!("levels/{pc}"));
                let mut c = Vec::new();
                let mut names = vec![("same", low.clone())];
                if renamed != low {
                    names.push(("renamed", renamed.clone()));
                }
                // a Linux partition's platform siblings (`materials_linux` -> `materials_win32`, `materials_xenon`)
                if low.contains("_linux") {
                    for n in [&low, &renamed] {
                        for plat in ["_win32", "_xenon"] {
                            names.push(("sibling", n.replace("_linux", plat)));
                        }
                    }
                }
                for (tag, n) in &names {
                    let tag = *tag;
                    let Some(locs) = by_name.get(n.as_str()) else { continue };
                    if let Some(&l) = locs.iter().find(|l| base_files[l.0].0 == "ported") {
                        c.push((format!("ported-{tag}"), l));
                    }
                    let own = format!("/levels/{pc}/");
                    let stock_locs: Vec<_> = locs.iter().filter(|l| base_files[l.0].0 == "stock").collect();
                    let pick = stock_locs
                        .iter()
                        .find(|l| {
                            base_files[l.0]
                                .1
                                .to_string_lossy()
                                .replace('\\', "/")
                                .to_ascii_lowercase()
                                .contains(&own)
                        })
                        .or_else(|| stock_locs.first());
                    if let Some(&&l) = pick {
                        c.push((format!("stock-{tag}"), l));
                    }
                }
                c
            };
            // a partition no name finds: the base partition whose GUID a port seed turned into this one's
            let ancestry = |name: &str, data: &[u8]| -> Vec<(String, (usize, usize))> {
                let Some((g, prim)) = dbx::partition_guids(data) else {
                    return Vec::new();
                };
                let stem = name.to_ascii_lowercase();
                let stem = stem.strip_suffix(".dbx").unwrap_or(&stem).to_owned();
                let want: Vec<String> = [g, prim]
                    .iter()
                    .filter(|x| !x.is_empty())
                    .map(|x| String::from_utf8_lossy(x).to_ascii_uppercase())
                    .collect();
                let mut out = Vec::new();
                for (old, loc) in &by_guid {
                    let old = String::from_utf8_lossy(old);
                    for seed in [
                        format!("opfor-soldier:{stem}:{old}"),
                        format!("opfor:gamemodes/onslaught:{old}"),
                    ] {
                        if want.contains(&uuid5(&seed)) && !out.iter().any(|(_, l)| l == loc) {
                            let kind = if base_files[loc.0].0 == "ported" {
                                "ported-ancestor"
                            } else {
                                "stock-ancestor"
                            };
                            out.push((kind.to_owned(), *loc));
                        }
                    }
                }
                out
            };
            let mut anc: HashMap<String, Vec<(String, (usize, usize))>> = HashMap::new();
            for (_, n, data) in &made {
                if cands(n).is_empty() {
                    let a = ancestry(n, data);
                    if !a.is_empty() {
                        anc.insert(n.clone(), a);
                    }
                }
            }
            let cands = |name: &str| -> Vec<(String, (usize, usize))> {
                let mut c = cands(name);
                c.extend(anc.get(name).cloned().unwrap_or_default());
                c
            };
            let mut want: BTreeMap<usize, HashSet<usize>> = BTreeMap::new();
            for (_, n, _) in &made {
                for (_, (f, i)) in cands(n) {
                    want.entry(f).or_default().insert(i);
                }
            }
            let mut base_bytes: HashMap<(usize, usize), Vec<u8>> = HashMap::new();
            for (f, idx) in &want {
                let p = &base_files[*f].1;
                let mut file = FbrbFile::open(p)?;
                let w: Vec<usize> = idx.iter().copied().collect();
                let mut buf: HashMap<usize, Vec<u8>> = HashMap::new();
                file.stream(
                    &w,
                    &mut |i, d| {
                        buf.entry(i).or_default().extend_from_slice(d);
                        Ok(())
                    },
                    &mut |_| Ok(()),
                )?;
                for (i, b) in buf {
                    base_bytes.insert((*f, i), b);
                }
            }
            // the recipe text of this target (entry lines; dbx bodies)
            let header = FbrbFile::open(&rp)?.header().clone();
            let made_names: HashMap<String, usize> = made
                .iter()
                .enumerate()
                .map(|(k, (i, _, _))| (header.entries[*i].name.clone(), k))
                .collect();
            let mut bodies = String::new();
            let mut deltas: HashMap<usize, String> = HashMap::new();
            for (k, (_, name, data)) in made.iter().enumerate() {
                lv_made += 1;
                let linux = is_linux(name, data);
                let mut best: Option<(String, dbx::Delta)> = None;
                let mut errs = Vec::new();
                let singles: Vec<(String, BaseRef, &[u8])> = cands(name)
                    .into_iter()
                    .filter_map(|(kind, loc)| {
                        let b = base_bytes.get(&loc)?;
                        let src = if kind.starts_with("ported") { "P1" } else { "S1" };
                        Some((
                            kind,
                            BaseRef::Source(src.into(), orig.get(&loc).cloned().unwrap_or_default()),
                            b.as_slice(),
                        ))
                    })
                    .collect();
                let mut tries: Vec<(String, Vec<BaseRef>, Vec<&[u8]>)> = singles
                    .iter()
                    .map(|(k, r, b)| (k.clone(), vec![r.clone()], vec![*b]))
                    .collect();
                // two bases: the first ported candidate with the first stock one, both orders
                let p = singles.iter().find(|s| s.0.starts_with("ported"));
                let s1 = singles.iter().find(|s| s.0.starts_with("stock"));
                if let (Some(p), Some(s1)) = (p, s1) {
                    tries.push((
                        format!("{}+{}", p.0, s1.0),
                        vec![p.1.clone(), s1.1.clone()],
                        vec![p.2, s1.2],
                    ));
                    tries.push((
                        format!("{}+{}", s1.0, p.0),
                        vec![s1.1.clone(), p.1.clone()],
                        vec![s1.2, p.2],
                    ));
                }
                tries.push(("new".into(), vec![], vec![]));
                for (kind, refs, bytes) in tries {
                    let o = DeriveOptions {
                        name,
                        bases: refs,
                        linux,
                    };
                    match dbx::derive(&bytes, data, &o) {
                        Ok(d) => {
                            if best.as_ref().is_none_or(|(_, b)| d.stats.bytes < b.stats.bytes) {
                                best = Some((kind, d));
                            }
                        }
                        Err(e) => errs.push(format!("{kind}: {e}")),
                    }
                }
                let Some((kind, d)) = best else {
                    // a refusal by the values-only rule: does the same partition reproduce without it?
                    let plain = dbx::derive(
                        &[],
                        data,
                        &DeriveOptions {
                            name,
                            bases: vec![],
                            linux: false,
                        },
                    );
                    let without = linux && plain.is_ok();
                    // what the rule refused: the heads of the lines holding a long number list or raw bytes
                    let mut refused = Vec::new();
                    if let Ok(p) = &plain {
                        for l in &p.lines {
                            let (head, val) = l.split_once(" : ").unwrap_or((l, ""));
                            let n = val.split(' ').count().saturating_sub(1);
                            if val.starts_with("!!") || (val.starts_with('#') && n > dbx::MAX_VALUES) {
                                let size = val.split(' ').next().unwrap_or_default();
                                refused.push(format!("{} : {size} x{n}", head.trim_start()));
                            }
                        }
                    }
                    exceptions.push(
                        json!({"target": rel, "entry": name, "linux": linux, "bytes": data.len(),
                        "reproduces_without_values_only_rule": without, "refused_values": refused, "errors": errs}),
                    );
                    continue;
                };
                if let (Some(dir), Ok(pat)) = (&samples, std::env::var("DBX_PROOF_DUMP"))
                    && pat
                        .split(',')
                        .any(|p| name.to_ascii_lowercase().ends_with(&p.to_ascii_lowercase()))
                {
                    let _ = fs::create_dir_all(dir);
                    let f = dir.join(format!("dump-{rel}-{}.txt", name).replace(['/', '\\'], "_"));
                    let _ = fs::write(f, d.lines.join("\n"));
                }
                lv_ok += 1;
                lv_bytes += d.stats.bytes;
                *base_kinds.entry(kind.clone()).or_default() += 1;
                if linux {
                    linux_list.push(json!({"entry": name, "base": kind, "delta_bytes": d.stats.bytes,
                        "values_only": dbx::values_only(&d.lines).is_empty()}));
                }
                let s = &d.stats;
                for (f, v) in [
                    (&mut sums.copied, s.copied),
                    (&mut sums.runs, s.runs),
                    (&mut sums.kept, s.kept),
                    (&mut sums.written, s.written),
                    (&mut sums.base_strings, s.base_strings),
                    (&mut sums.string_runs, s.string_runs),
                    (&mut sums.new_strings, s.new_strings),
                    (&mut sums.seeded_strings, s.seeded_strings),
                    (&mut sums.lines, s.lines),
                    (&mut sums.bytes, s.bytes),
                ] {
                    *f += v;
                }
                largest.push((s.bytes, name.clone(), kind.clone()));
                let low = name.to_ascii_lowercase();
                let cat = if low.contains("culltree") {
                    "cull trees"
                } else if low.contains("materials_") {
                    "materials"
                } else if low.contains("havokasset") {
                    "havok assets"
                } else if !low.trim_start_matches("levels/").contains('/') {
                    "level partitions"
                } else if low.contains("/fx/") {
                    "fx"
                } else if low.starts_with("objects/soldiers/") || low.starts_with("gamemodes/") {
                    "soldiers + game mode"
                } else {
                    "other"
                };
                let c = cats.entry(cat).or_insert((0, 0, String::new()));
                c.0 += 1;
                c.1 += s.bytes;
                c.2.push_str(&d.lines.join("\n"));
                c.2.push('\n');
                let id = format!("D{}", k + 1);
                bodies.push_str(&format!("@{id} dbx\n{}\n@end\n", d.lines.join("\n")));
                deltas.insert(k, id);
                if let Some(dir) = &samples
                    && sample_n < 6
                    && (s.kept > 0 || s.seeded_strings > 0 || linux)
                    && s.bytes < 6000
                {
                    let _ = fs::create_dir_all(dir);
                    let f = dir.join(format!("{sample_n}-{}.txt", name.replace(['/', '\\'], "_")));
                    let _ = fs::write(f, d.lines.join("\n"));
                    sample_n += 1;
                }
            }
            let mut text = format!(
                "# ons-recipe 2\nset onslaught-r1\ntarget {rel}\nfile sha256:{} 0\nlayout x\n",
                "0".repeat(64)
            );
            text.push_str("src S1 stock Package/levels/mp_00n/level-00.fbrb sha256:x\nsrc P1 port X1\n");
            for e in &header.entries {
                let op = match made_names.get(&e.name).and_then(|k| deltas.get(k)) {
                    Some(id) => format!("dbx {id}"),
                    None => "copy S1".into(),
                };
                text.push_str(&format!(
                    "e {op}|{}|{}|{}\n",
                    "0".repeat(40),
                    e.name,
                    frostbite_recipe::meta_of(e)
                ));
            }
            text.push_str(&bodies);
            let (raw, z, bz) = (text.len(), gz(text.as_bytes()), gz(bodies.as_bytes()));
            lv_recipe_raw += raw;
            lv_recipe_gz += z;
            lv_body_gz += bz;
            lv_json.insert(
                rel.clone(),
                json!({"made_dbx": made.len(), "recipe_bytes": raw, "recipe_gz": z, "dbx_bodies_gz": bz}),
            );
            println!("{rel}: {} made partitions, recipe {raw} B ({z} B gz)", made.len());
        }
        *total.entry("made").or_default() += lv_made;
        *total.entry("reproduced").or_default() += lv_ok;
        *total.entry("delta_bytes").or_default() += lv_bytes;
        *total.entry("recipe_bytes").or_default() += lv_recipe_raw;
        *total.entry("recipe_gz").or_default() += lv_recipe_gz;
        *total.entry("dbx_bodies_gz").or_default() += lv_body_gz;
        levels.insert(
            lv.into(),
            json!({"made": lv_made, "reproduced": lv_ok, "delta_bytes": lv_bytes,
            "recipe_bytes": lv_recipe_raw, "recipe_gz": lv_recipe_gz, "dbx_bodies_gz": lv_body_gz, "targets": lv_json}),
        );
    }
    largest.sort_by(|x, y| y.0.cmp(&x.0));
    largest.truncate(15);
    let out = json!({
        "indexed": {"ported": n_ported, "stock_package": n_package, "stock_dist": n_dist, "xbox_raw": n_xbox, "secs": t_index},
        "total": total,
        "base_kinds": base_kinds,
        "stats": {"copied": sums.copied, "runs": sums.runs, "kept": sums.kept, "written": sums.written,
            "base_strings": sums.base_strings, "string_runs": sums.string_runs, "new_strings": sums.new_strings,
            "seeded_strings": sums.seeded_strings, "lines": sums.lines, "bytes": sums.bytes},
        "linux_origin": linux_list,
        "exceptions": exceptions,
        "by_kind": cats.iter().map(|(k, (n, b, t))| (k.to_string(), json!({"partitions": n, "delta_bytes": b, "gz": gz(t.as_bytes())}))).collect::<serde_json::Map<_, _>>(),
        "largest": largest.iter().map(|(b, n, k)| json!({"bytes": b, "entry": n, "base": k})).collect::<Vec<_>>(),
        "levels": levels,
        "secs": t0.elapsed().as_secs_f64(),
    });
    fs::write(&a[4], serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    println!("{}", serde_json::to_string(&out["total"]).unwrap_or_default());
    Ok(())
}
