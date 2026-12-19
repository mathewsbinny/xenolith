//! Xbox sources (round ONS-PORT-01b) over a synthetic STFS package and a toy container: the package set's pins, the
//! store's checked extraction from a package file and from a folder, the refusals, the port cache, and a recipe
//! assembled from `xbox` and `port` sources.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::many_single_char_names,
    clippy::unnecessary_literal_bound,
    clippy::cast_possible_truncation,
    missing_docs
)]

use std::cell::Cell;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use xenolith_recipe::hash::file_digest;
use xenolith_recipe::xbox::{
    Input, PackageSet, PinnedFile, PinnedPackage, PortCache, Porter, XboxSources, XboxStore, identify,
};
use xenolith_recipe::{
    ByteSink, Container, ContainerFile, Digest, DoneSink, Entry, HashAlgo, HashMemo, Op, Options, Recipe, Roots,
    Source, SourceKind, assemble, sha1_hex,
};

// ---- a read-only STFS package (one folder `levels`, files in consecutive blocks) ----

fn stfs(content_id: u8, name: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut h = vec![0u8; 0x1800];
    h[..4].copy_from_slice(b"LIVE");
    h[0x32C..0x340].copy_from_slice(&[content_id; 20]);
    h[0x340..0x344].copy_from_slice(&0x971Au32.to_be_bytes());
    h[0x344..0x348].copy_from_slice(&2u32.to_be_bytes());
    h[0x360..0x364].copy_from_slice(&0x4541_08A8u32.to_be_bytes());
    h[0x37B] = 1;
    h[0x37C..0x37E].copy_from_slice(&1u16.to_le_bytes());
    for (i, c) in name.encode_utf16().enumerate() {
        h[0x411 + 2 * i..0x413 + 2 * i].copy_from_slice(&c.to_be_bytes());
    }
    let base = 0xA000;
    let mut f = h;
    f.resize(base + 0x2000, 0); // the level-0 hash table, the file table
    let entry = |name: &[u8], flags: u8, start: u32, count: u32, parent: u16, size: u32| {
        let mut e = vec![0u8; 0x40];
        e[..name.len()].copy_from_slice(name);
        e[0x28] = flags | name.len() as u8;
        e[0x29..0x2C].copy_from_slice(&count.to_le_bytes()[..3]);
        e[0x2F..0x32].copy_from_slice(&start.to_le_bytes()[..3]);
        e[0x32..0x34].copy_from_slice(&parent.to_be_bytes());
        e[0x34..0x38].copy_from_slice(&size.to_be_bytes());
        e
    };
    let mut table = entry(b"levels", 0x80, 0, 0, 0xFFFF, 0);
    let mut block = 1u32;
    for (n, d) in files {
        let count = (d.len() as u32).div_ceil(0x1000).max(1);
        let at = base + 0x1000 * (block as usize + 1);
        f.resize(at + 0x1000 * count as usize, 0);
        f[at..at + d.len()].copy_from_slice(d);
        table.extend(entry(n.as_bytes(), 0x40, block, count, 0, d.len() as u32));
        block += count;
    }
    f[base + 0x1000..base + 0x1000 + table.len()].copy_from_slice(&table);
    let allocated = block;
    f[0x395..0x399].copy_from_slice(&allocated.to_be_bytes());
    f
}

// ---- a toy container: `TOY\n`, `name len` lines, `\n`, the bytes ----

struct Toy;

fn toy_bytes(items: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = b"TOY\n".to_vec();
    for (n, d) in items {
        out.extend_from_slice(format!("{n} {}\n", d.len()).as_bytes());
    }
    out.push(b'\n');
    for (_, d) in items {
        out.extend_from_slice(d);
    }
    out
}

struct ToyFile {
    names: Vec<(String, usize, usize)>,
    data: Vec<u8>,
}

impl ContainerFile for ToyFile {
    fn find(&self, name: &str) -> Option<usize> {
        self.names.iter().rposition(|(n, _, _)| n.eq_ignore_ascii_case(name))
    }

    fn stream(&mut self, wanted: &[usize], sink: &mut ByteSink<'_>, done: &mut DoneSink<'_>) -> Result<(), String> {
        for &i in wanted {
            let (_, off, len) = self.names[i];
            sink(i, self.data.get(off..off + len).ok_or("truncated")?)?;
            done(i)?;
        }
        Ok(())
    }
}

impl Container for Toy {
    fn id(&self) -> &str {
        "toy"
    }

    fn check(&self, _recipe: &Recipe) -> Result<(), String> {
        Ok(())
    }

    fn open(&self, path: &Path) -> Result<Box<dyn ContainerFile>, String> {
        let raw = fs::read(path).map_err(|e| e.to_string())?;
        let split = raw.windows(2).position(|w| w == b"\n\n").ok_or("not toy")? + 2;
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let mut names = Vec::new();
        let mut off = 0;
        for l in head.lines().skip(1).filter(|l| !l.is_empty()) {
            let (n, len) = l.rsplit_once(' ').ok_or("toy line")?;
            let len: usize = len.parse().map_err(|_| "toy len")?;
            names.push((n.to_owned(), off, len));
            off += len;
        }
        Ok(Box::new(ToyFile {
            names,
            data: raw[split..].to_vec(),
        }))
    }

    fn write(&self, recipe: &Recipe, staged: &[Option<(PathBuf, u64)>], out: &mut dyn Write) -> Result<(), String> {
        let mut items: Vec<(String, Vec<u8>)> = Vec::new();
        for (e, s) in recipe.entries.iter().zip(staged) {
            let mut d = Vec::new();
            if let Some((p, _)) = s {
                fs::File::open(p)
                    .and_then(|mut f| f.read_to_end(&mut d))
                    .map_err(|e| e.to_string())?;
            }
            items.push((e.name.clone(), d));
        }
        let refs: Vec<(&str, &[u8])> = items.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
        out.write_all(&toy_bytes(&refs)).map_err(|e| e.to_string())
    }
}

/// A toy porter: every entry of a toy file upper-cased; counts its runs.
struct Upper {
    versions: String,
    runs: Cell<usize>,
}

impl Porter for Upper {
    fn id(&self) -> &str {
        "upper"
    }

    fn versions(&self) -> &str {
        &self.versions
    }

    fn port(&self, input: &Path, out: &mut dyn Write) -> Result<(), String> {
        self.runs.set(self.runs.get() + 1);
        let mut f = Toy.open(input)?;
        let n = f.find("b.dat").map_or(0, |_| 2);
        let mut items: Vec<(String, Vec<u8>)> = vec![("a.dat".into(), Vec::new()), ("b.dat".into(), Vec::new())];
        let wanted: Vec<usize> = (0..n).collect();
        f.stream(
            &wanted,
            &mut |i, d| {
                items[i].1.extend_from_slice(&d.to_ascii_uppercase());
                Ok(())
            },
            &mut |_| Ok(()),
        )?;
        let refs: Vec<(&str, &[u8])> = items.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
        out.write_all(&toy_bytes(&refs)).map_err(|e| e.to_string())
    }
}

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("xrecipe-xbox-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn sha256(d: &[u8]) -> Digest {
    let mut h = xenolith_ledger::sha256::Sha256::default();
    h.update(d);
    Digest::new(HashAlgo::Sha256, &h.hexdigest())
}

const PKG: &str = "454108A800000003";

struct World {
    dir: PathBuf,
    pkg_file: PathBuf,
    set: PackageSet,
    bundle: Vec<u8>,
    hpd: Vec<u8>,
}

fn world(tag: &str) -> World {
    let dir = scratch(tag);
    let bundle = toy_bytes(&[("a.dat", b"alpha"), ("b.dat", b"bravo bytes")]);
    let hpd = b"path data".repeat(1000); // over one block
    let pkg = stfs(0x11, "Update #3", &[("a.toy", &bundle), ("p.hpd", &hpd)]);
    let pkg_file = dir.join(PKG);
    fs::write(&pkg_file, &pkg).unwrap();
    let (info, _) = identify(&pkg_file).unwrap();
    let set = PackageSet {
        id: "test-1".into(),
        packages: vec![PinnedPackage {
            id: PKG.into(),
            title_id: info.title_id,
            content_type: info.content_type,
            content_id: info.content_id,
            len: info.len,
            display_name: info.display_name,
        }],
        files: vec![
            PinnedFile {
                package: PKG.into(),
                path: "levels/a.toy".into(),
                sha256: sha256(&bundle),
                len: bundle.len() as u64,
            },
            PinnedFile {
                package: PKG.into(),
                path: "levels/p.hpd".into(),
                sha256: sha256(&hpd),
                len: hpd.len() as u64,
            },
        ],
    };
    World {
        dir,
        pkg_file,
        set,
        bundle,
        hpd,
    }
}

#[test]
fn identify_reads_the_header() {
    let w = world("identify");
    let (i, entries) = identify(&w.pkg_file).unwrap();
    assert_eq!(i.magic, "LIVE");
    assert_eq!(i.title_id, "454108A8");
    assert_eq!(i.content_type, "00000002");
    assert_eq!(i.content_id, "11".repeat(20));
    assert_eq!(i.display_name, "Update #3");
    assert_eq!(i.files, 2);
    assert_eq!(entries.len(), 3);
    let text = w.set.to_text();
    assert!(text.starts_with("# xbox-set 1\nset test-1\npackage 454108A800000003 454108A8 00000002 1111"));
    assert_eq!(PackageSet::parse(&text).unwrap(), w.set);
    let _ = fs::remove_dir_all(&w.dir);
}

#[test]
fn set_text_refusals() {
    let ok = "# xbox-set 1\nset s\npackage 454108A800000003 454108A8 00000002 ".to_owned()
        + &"ab".repeat(20)
        + " 10 Update #3\nfile 454108A800000003:levels/a.toy sha256:"
        + &"0".repeat(64)
        + " 5\n";
    let set = PackageSet::parse(&ok).unwrap();
    assert_eq!(set.packages[0].display_name, "Update #3");
    assert!(set.file("454108a800000003:LEVELS/A.TOY").is_some());
    for (bad, why) in [
        (ok.replace("# xbox-set 1", "# xbox-set 2"), "line 1"),
        (ok.replace("set s\n", ""), "no `set"),
        (ok.replace("levels/a.toy", "levels/../a.toy"), "line 4"),
        // a pinned path with a drive or a stream would leave the player's folder when joined (N3)
        (ok.replace(":levels/a.toy", ":C:/Windows/win.ini"), "line 4"),
        (ok.replace("levels/a.toy", "levels/a.toy:ads"), "line 4"),
        (ok.replace("levels/a.toy", "/levels/a.toy"), "line 4"),
        (ok.replace("sha256:", "sha1:"), "line 4"),
        (
            ok.replace("file 454108A800000003", "file 454108A800000002"),
            "no earlier line pins",
        ),
        (
            ok.clone() + "file 454108A800000003:levels/A.toy sha256:" + &"1".repeat(64) + " 5\n",
            "twice",
        ),
        (ok.replace(" 10 Update", " ten Update"), "length"),
        (ok + "bogus\n", "line 5"),
    ] {
        let e = PackageSet::parse(&bad).unwrap_err();
        assert!(e.contains(why), "{e} (wanted {why})");
    }
}

#[test]
fn store_takes_checked_files_from_a_package_or_a_folder() {
    let w = world("store");
    let store = XboxStore::new(&w.dir.join("store"));
    let inputs = [Input::open(&w.pkg_file).unwrap()];
    let rep = store.extract(&w.set, &inputs, &w.set.files).unwrap();
    assert!(rep.ok(), "{:?}", rep.refused);
    assert_eq!((rep.from_package, rep.kept), (2, 0));
    assert_eq!(rep.matched, vec![(PKG.to_owned(), w.pkg_file.clone())]);
    assert_eq!(fs::read(store.path_of(&w.set.files[0].sha256)).unwrap(), w.bundle);
    assert_eq!(fs::read(store.path_of(&w.set.files[1].sha256)).unwrap(), w.hpd);
    // again: kept, nothing read
    let rep = store.extract(&w.set, &inputs, &w.set.files).unwrap();
    assert_eq!((rep.from_package, rep.kept), (0, 2));

    // an extracted folder (names in another case) serves a fresh store
    let folder = w.dir.join("extracted");
    fs::create_dir_all(folder.join("Levels")).unwrap();
    fs::write(folder.join("Levels").join("A.TOY"), &w.bundle).unwrap();
    fs::write(folder.join("Levels").join("p.hpd"), &w.hpd).unwrap();
    let store2 = XboxStore::new(&w.dir.join("store2"));
    let rep = store2
        .extract(&w.set, &[Input::open(&folder).unwrap()], &w.set.files)
        .unwrap();
    assert!(rep.ok());
    assert_eq!(rep.from_folder, 2);

    // a folder whose file is another revision: refused, both hashes named, nothing filed
    fs::write(folder.join("Levels").join("p.hpd"), b"other bytes").unwrap();
    let store3 = XboxStore::new(&w.dir.join("store3"));
    let rep = store3
        .extract(&w.set, &[Input::open(&folder).unwrap()], &w.set.files)
        .unwrap();
    assert_eq!(rep.refused.len(), 1);
    let r = &rep.refused[0];
    assert_eq!(r.file, "454108A800000003:levels/p.hpd");
    assert!(
        r.what.contains(&w.set.files[1].sha256.text()) && r.what.contains("another revision"),
        "{r}"
    );
    assert!(!store3.path_of(&w.set.files[1].sha256).exists());
    let gone = store3.path_of(&w.set.files[1].sha256);
    let left = fs::read_dir(gone.parent().unwrap()).map_or(0, |d| {
        d.flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".part"))
            .count()
    });
    assert_eq!(left, 0, "no .part<pid> file is left");
    let _ = fs::remove_dir_all(&w.dir);
}

#[test]
fn another_revision_or_package_is_named_and_refused() {
    let w = world("revision");
    let store = XboxStore::new(&w.dir.join("store"));
    // the same package, another revision (another content id)
    let other = w.dir.join("other");
    fs::write(&other, stfs(0x22, "Update #3", &[("a.toy", b"old"), ("p.hpd", b"old")])).unwrap();
    let rep = store
        .extract(&w.set, &[Input::open(&other).unwrap()], &w.set.files)
        .unwrap();
    assert_eq!(rep.matched, vec![]);
    assert_eq!(rep.unknown.len(), 1);
    assert!(rep.unknown[0].1.contains("is revision 2222"), "{}", rep.unknown[0].1);
    assert_eq!(rep.refused.len(), 2);
    assert!(
        rep.refused[0]
            .what
            .contains("give package 454108A800000003 (\"Update #3\""),
        "{}",
        rep.refused[0]
    );
    // another package of the title
    let u2 = w.dir.join("u2");
    fs::write(&u2, stfs(0x33, "Update #2", &[("a.toy", b"old")])).unwrap();
    let rep = store
        .extract(&w.set, &[Input::open(&u2).unwrap()], &w.set.files)
        .unwrap();
    assert!(
        rep.unknown[0].1.contains("\"Update #2\"")
            && rep.unknown[0].1.contains("it reads 454108A800000003 \"Update #3\""),
        "{}",
        rep.unknown[0].1
    );
    assert!(!rep.ok());
    // not a package at all
    let junk = w.dir.join("junk");
    fs::write(&junk, vec![0u8; 0x2000]).unwrap();
    assert!(Input::open(&junk).unwrap_err().contains("not an Xbox 360 package"));
    assert!(Input::open(&w.dir.join("missing")).is_err());
    let _ = fs::remove_dir_all(&w.dir);
}

#[test]
fn port_cache_reuses_an_output_until_the_versions_change() {
    let w = world("cache");
    let store = XboxStore::new(&w.dir.join("store"));
    store
        .extract(&w.set, &[Input::open(&w.pkg_file).unwrap()], &w.set.files)
        .unwrap();
    let f = &w.set.files[0];
    let input = store.path_of(&f.sha256);
    let cache = PortCache::new(&w.dir.join("cache"));
    let p1 = Upper {
        versions: "a=1".into(),
        runs: Cell::new(0),
    };
    let a = cache.ensure(&p1, &input, &f.sha256).unwrap();
    assert!(!a.hit);
    let want = toy_bytes(&[("a.dat", b"ALPHA"), ("b.dat", b"BRAVO BYTES")]);
    assert_eq!(fs::read(&a.path).unwrap(), want);
    assert_eq!(a.sha256, sha256(&want));
    let b = cache.ensure(&p1, &input, &f.sha256).unwrap();
    assert!(b.hit);
    assert_eq!((b.path.clone(), b.sha256.clone()), (a.path.clone(), a.sha256.clone()));
    assert_eq!(p1.runs.get(), 1);
    // a stage bump: another key, ported again
    let p2 = Upper {
        versions: "a=2".into(),
        runs: Cell::new(0),
    };
    let c = cache.ensure(&p2, &input, &f.sha256).unwrap();
    assert!(!c.hit);
    assert_ne!(c.path, a.path);
    assert_eq!(c.sha256, a.sha256);
    // a cut output (its length no longer the record's) is made again
    fs::write(&a.path, b"cut").unwrap();
    let d = cache.ensure(&p1, &input, &f.sha256).unwrap();
    assert!(!d.hit);
    assert_eq!(fs::read(&d.path).unwrap(), want);
    let rec = fs::read_to_string(a.path.with_extension("txt")).unwrap();
    assert!(rec.starts_with("porter upper\nversions a=1\ninput sha256:"), "{rec}");
    let _ = fs::remove_dir_all(&w.dir);
}

fn recipe(w: &World, ported: &Digest) -> Recipe {
    let target = toy_bytes(&[("A.dat", b"ALPHA"), ("raw.dat", b"alpha"), ("b.dat", b"BRAVO BYTES")]);
    let mut r = Recipe::new("ons", "levels/x/t.toy", sha256(&target), target.len() as u64, "toy");
    r.container = "toy".into();
    r.sources = vec![
        Source {
            id: "X1".into(),
            kind: SourceKind::Xbox,
            path: format!("{PKG}:levels/a.toy"),
            hash: Some(w.set.files[0].sha256.clone()),
        },
        Source {
            id: "P1".into(),
            kind: SourceKind::Port,
            path: "X1".into(),
            hash: Some(ported.clone()),
        },
    ];
    let e = |src: usize, name: &str, from: Option<&str>, d: &[u8]| Entry {
        sha1: sha1_hex(d),
        op: Op::Copy {
            src,
            name: from.map(str::to_owned),
        },
        name: name.into(),
        meta: String::new(),
    };
    r.entries = vec![
        e(1, "A.dat", Some("a.dat"), b"ALPHA"),
        e(0, "raw.dat", Some("a.dat"), b"alpha"),
        e(1, "b.dat", None, b"BRAVO BYTES"),
    ];
    // what a derive writes is what the assembler reads
    Recipe::parse(&r.to_text()).unwrap()
}

#[test]
fn a_recipe_assembles_from_xbox_and_port_sources() {
    let w = world("assemble");
    let porter = Upper {
        versions: "a=1".into(),
        runs: Cell::new(0),
    };
    let port_hash = sha256(&toy_bytes(&[("a.dat", b"ALPHA"), ("b.dat", b"BRAVO BYTES")]));
    let src = XboxSources {
        roots: Roots::new(),
        set: &w.set,
        store: XboxStore::new(&w.dir.join("store")),
        cache: PortCache::new(&w.dir.join("cache")),
        porter: Some(&porter),
    };
    let r = recipe(&w, &port_hash);
    let inputs = [Input::open(&w.pkg_file).unwrap()];
    let prep = src.prepare(&[&r, &r], &inputs).unwrap();
    assert!(prep.ok(), "{prep:?}");
    assert_eq!((prep.ported, prep.port_hits, porter.runs.get()), (1, 0, 1));
    assert_eq!(prep.extract.from_package, 1); // only the file a recipe names
    let root = w.dir.join("out");
    let out = r.out_path(&root).unwrap();
    let mut memo = HashMemo::default();
    let stage_dir = w.dir.join("stage");
    let o = assemble(
        &r,
        &Toy,
        &src,
        &Options::new("ons", 2, xenolith_recipe::FileCheck::Require, &stage_dir),
        &mut memo,
        &root,
    )
    .unwrap();
    assert!(o.ok() && o.file_identical, "{:?}", o.failures);
    assert_eq!(file_digest(&out, HashAlgo::Sha256).unwrap().0, r.file);
    // a second run: the cache serves the port
    let prep = src.prepare(&[&r], &inputs).unwrap();
    assert_eq!((prep.port_hits, porter.runs.get()), (1, 1));

    // the porter writes other bytes than the recipe was derived with: named, per target and source
    let mut stale = r.clone();
    stale.sources[1].hash = Some(sha256(b"other"));
    let prep = src.prepare(&[&stale], &inputs).unwrap();
    assert!(!prep.ok());
    assert_eq!(prep.port_mismatch[0].1, "P1");
    assert!(prep.port_mismatch[0].2.contains("the recipe was derived with"));

    // a source the set does not pin, or pins with another hash: refused before anything is read
    let mut unpinned = r.clone();
    unpinned.sources[0].path = format!("{PKG}:levels/zzz.toy");
    assert!(
        src.prepare(&[&unpinned], &inputs)
            .unwrap_err()
            .contains("not in package set test-1")
    );
    let mut wrong = r.clone();
    wrong.sources[0].hash = Some(sha256(b"x"));
    assert!(
        src.prepare(&[&wrong], &inputs)
            .unwrap_err()
            .contains("package set test-1 pins")
    );

    // no porter in this build: refused, named
    let bare = XboxSources {
        roots: Roots::new(),
        set: &w.set,
        store: XboxStore::new(&w.dir.join("store")),
        cache: PortCache::new(&w.dir.join("cache")),
        porter: None,
    };
    assert!(bare.prepare(&[&r], &inputs).unwrap_err().contains("no porter"));
    let _ = fs::remove_dir_all(&w.dir);
}
