//! The assembler over a toy container (no FbRB): every op kind, every check, the refusals.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::many_single_char_names,
    clippy::unnecessary_literal_bound,
    clippy::map_unwrap_or,
    clippy::assert_is_empty,
    missing_docs
)]

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use xenolith_recipe::hash::file_digest;
use xenolith_recipe::{
    ByteSink, Container, ContainerFile, Digest, DoneSink, Entry, FileCheck, HashAlgo, HashMemo, Op, OpCx, OpHandler,
    Options, Recipe, Roots, Source, SourceKind, assemble, made_path, sha1_hex,
};

/// A toy container: `TOY\n`, one `name len` line per entry, `\n`, then the entries' bytes back to back.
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
    names: Vec<(String, u64, u64)>,
    data: fs::File,
}

impl ContainerFile for ToyFile {
    fn find(&self, name: &str) -> Option<usize> {
        self.names.iter().rposition(|(n, _, _)| n.eq_ignore_ascii_case(name))
    }

    fn stream(&mut self, wanted: &[usize], sink: &mut ByteSink<'_>, done: &mut DoneSink<'_>) -> Result<(), String> {
        let mut all = Vec::new();
        self.data.read_to_end(&mut all).map_err(|e| e.to_string())?;
        for &i in wanted {
            let (_, off, len) = self.names[i];
            let d = all
                .get(off as usize..(off + len) as usize)
                .ok_or("truncated toy file")?;
            // in two pieces, as a real container's chunks would come
            let (a, b) = d.split_at(d.len() / 2);
            sink(i, a)?;
            sink(i, b)?;
            done(i)?;
        }
        Ok(())
    }
}

impl Container for Toy {
    fn id(&self) -> &str {
        "toy"
    }

    fn check(&self, recipe: &Recipe) -> Result<(), String> {
        if recipe.layout != "toy" {
            return Err(format!("layout `{}`", recipe.layout));
        }
        Ok(())
    }

    fn open(&self, path: &Path) -> Result<Box<dyn ContainerFile>, String> {
        let raw = fs::read(path).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&raw);
        let mut lines = text.split('\n');
        if lines.next() != Some("TOY") {
            return Err("not a toy file".into());
        }
        let mut names = Vec::new();
        let mut head = 4u64;
        let mut off = 0u64;
        for l in lines.by_ref() {
            head += l.len() as u64 + 1;
            if l.is_empty() {
                break;
            }
            let (n, len) = l.rsplit_once(' ').ok_or("toy line")?;
            let len: u64 = len.parse().map_err(|_| "toy len")?;
            names.push((n.to_owned(), off, len));
            off += len;
        }
        let mut data = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut skip = vec![0u8; head as usize];
        data.read_exact(&mut skip).map_err(|e| e.to_string())?;
        Ok(Box::new(ToyFile { names, data }))
    }

    fn write(&self, recipe: &Recipe, staged: &[Option<(PathBuf, u64)>], out: &mut dyn Write) -> Result<(), String> {
        let mut items: Vec<(String, Vec<u8>)> = Vec::new();
        for (e, s) in recipe.entries.iter().zip(staged) {
            let d = match s {
                Some((p, _)) => fs::read(p).map_err(|e| e.to_string())?,
                None => Vec::new(),
            };
            items.push((e.name.clone(), d));
        }
        let refs: Vec<(&str, &[u8])> = items.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
        out.write_all(&toy_bytes(&refs)).map_err(|e| e.to_string())
    }
}

/// `upper` ops: the source entry named by the argument (`<source id>:<name>`), upper-cased.
struct Upper;

impl OpHandler for Upper {
    fn kind(&self) -> &str {
        "upper"
    }

    fn produce(&self, cx: &OpCx<'_>, entry: &Entry, out: &mut dyn Write) -> Result<(), String> {
        let Op::Ext { arg, .. } = &entry.op else {
            return Err("not mine".into());
        };
        let mut buf = Vec::new();
        if let Some(staged) = cx.staged(arg) {
            buf = fs::read(staged).map_err(|e| e.to_string())?;
        } else {
            let (src, name) = arg.split_once(':').ok_or("upper <src>:<name>")?;
            cx.read_source_entry(src, name, &mut buf)?;
        }
        let tail = cx.body("U1").map(|b| b.lines.join("")).unwrap_or_default();
        out.write_all(&buf.to_ascii_uppercase()).map_err(|e| e.to_string())?;
        out.write_all(tail.as_bytes()).map_err(|e| e.to_string())
    }
}

struct Fixture {
    dir: PathBuf,
    stock: PathBuf,
    made: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("xrecipe-toy-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let stock = dir.join("stock");
        let made = dir.join("made");
        fs::create_dir_all(stock.join("Package")).unwrap();
        fs::write(
            stock.join("Package/a.toy"),
            toy_bytes(&[("A/one", b"one bytes"), ("A/two", b"two"), ("A/empty", b"")]),
        )
        .unwrap();
        fs::write(
            stock.join("Package/b.toy"),
            toy_bytes(&[("B/other", b"renamed source")]),
        )
        .unwrap();
        let p = made_path(&made, &sha1_hex(b"made by a producer"));
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, b"made by a producer").unwrap();
        Self { dir, stock, made }
    }

    fn roots(&self) -> Roots {
        Roots::new().with(SourceKind::Stock, &self.stock)
    }

    fn sha256(&self, rel: &str) -> Digest {
        file_digest(&self.stock.join(rel), HashAlgo::Sha256).unwrap().0
    }

    /// The recipe and the bytes the target must have.
    fn recipe(&self) -> (Recipe, Vec<u8>) {
        let want = toy_bytes(&[
            ("A/two", b"two"),
            ("New/made", b"made by a producer"),
            ("New/renamed", b"renamed source"),
            ("Gone", b""),
            ("A/one", b"one bytes"),
            ("New/upper", b"ONE BYTES!"),
            ("A/empty", b""),
        ]);
        let file = Digest::new(HashAlgo::Sha256, &xenolith_ledger::sha256::hex(&want));
        let mut r = Recipe::new("test", "levels/x/level-00.toy", file, want.len() as u64, "toy");
        r.container = "toy".into();
        r.set = Some("test-r1".into());
        r.sources = vec![
            Source {
                id: "S1".into(),
                kind: SourceKind::Stock,
                path: "Package/a.toy".into(),
                hash: Some(self.sha256("Package/a.toy")),
            },
            Source {
                id: "S2".into(),
                kind: SourceKind::Stock,
                path: "Package/b.toy".into(),
                hash: Some(self.sha256("Package/b.toy")),
            },
        ];
        let e = |op: Op, d: &[u8], name: &str| Entry {
            sha1: if op == Op::Deleted { String::new() } else { sha1_hex(d) },
            op,
            name: name.into(),
            meta: "t".into(),
        };
        r.entries = vec![
            e(Op::Copy { src: 0, name: None }, b"two", "A/two"),
            e(Op::Made { group: "vo".into() }, b"made by a producer", "New/made"),
            e(
                Op::Copy {
                    src: 1,
                    name: Some("b/OTHER".into()),
                },
                b"renamed source",
                "New/renamed",
            ),
            e(Op::Deleted, b"", "Gone"),
            e(Op::Copy { src: 0, name: None }, b"one bytes", "a/ONE"),
            e(
                Op::Ext {
                    kind: "upper".into(),
                    arg: "a/one".into(),
                },
                b"ONE BYTES!",
                "New/upper",
            ),
            e(Op::Copy { src: 0, name: None }, b"", "A/empty"),
        ];
        // the copied entry keeps the target's spelling
        r.entries[4].name = "A/one".into();
        r.bodies.push(xenolith_recipe::Body {
            id: "U1".into(),
            kind: "upper".into(),
            lines: vec!["!".into()],
        });
        let r = Recipe::parse(&r.to_text()).unwrap();
        (r, want)
    }

    fn run(&self, r: &Recipe, file_check: FileCheck) -> (xenolith_recipe::Outcome, PathBuf) {
        let root = self.dir.join("out");
        let out = r.out_path(&root).unwrap();
        let stage = self.dir.join("stage");
        let handlers: [&dyn OpHandler; 1] = [&Upper];
        let opts = Options {
            stage: &stage,
            made: Some(&self.made),
            handlers: &handlers,
            verify_sources: true,
            file_check,
            family: "test",
            min_version: 2,
        };
        let mut memo = HashMemo::default();
        let o = assemble(r, &Toy, &self.roots(), &opts, &mut memo, &root).unwrap();
        assert!(!stage.exists(), "the stage is emptied");
        (o, out)
    }
}

#[test]
fn every_op_assembles_byte_for_byte_and_twice_the_same() {
    let f = Fixture::new("ops");
    let (r, want) = f.recipe();
    let (o, out) = f.run(&r, FileCheck::Require);
    assert!(o.ok(), "{:?}", o.failures);
    assert!(o.file_identical);
    assert_eq!(fs::read(&out).unwrap(), want);
    assert_eq!(o.staged.get("copy stock"), Some(&4));
    assert_eq!(o.staged.get("made"), Some(&1));
    assert_eq!(o.staged.get("upper"), Some(&1));
    let (o2, out2) = f.run(&r, FileCheck::Require);
    assert!(o2.ok());
    assert_eq!(fs::read(out2).unwrap(), want);
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn a_store_without_a_made_entry_stops_before_any_source_is_read() {
    let f = Fixture::new("made");
    let (r, _) = f.recipe();
    fs::remove_dir_all(&f.made).unwrap();
    // a source that is not even there: never reached
    fs::remove_file(f.stock.join("Package/b.toy")).unwrap();
    let (o, out) = f.run(&r, FileCheck::Require);
    assert!(!o.written && !out.exists());
    assert_eq!(o.missing_made.get("vo"), Some(&1));
    assert!(o.failures.is_empty());
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn another_revision_of_a_source_is_refused_by_name() {
    let f = Fixture::new("rev");
    let (r, _) = f.recipe();
    fs::write(
        f.stock.join("Package/b.toy"),
        toy_bytes(&[("B/other", b"renamed sourcf")]),
    )
    .unwrap();
    let (o, out) = f.run(&r, FileCheck::Require);
    assert!(!o.written && !out.exists());
    assert_eq!(o.failures.len(), 1);
    let fail = &o.failures[0];
    assert_eq!((fail.op.as_str(), fail.source.as_deref()), ("source", Some("S2")));
    assert!(fail.to_string().contains("another revision"), "{fail}");
    // without the source check, the entry's own SHA-1 still catches it, named by entry and source
    let rev_root = f.dir.join("out2");
    let out2 = r.out_path(&rev_root).unwrap();
    let stage = f.dir.join("stage");
    let handlers: [&dyn OpHandler; 1] = [&Upper];
    let opts = Options {
        stage: &stage,
        made: Some(&f.made),
        handlers: &handlers,
        verify_sources: false,
        file_check: FileCheck::Require,
        family: "test",
        min_version: 2,
    };
    let o = assemble(&r, &Toy, &f.roots(), &opts, &mut HashMemo::default(), &rev_root).unwrap();
    assert!(!o.written && !out2.exists());
    assert_eq!(o.failures[0].entry, "New/renamed");
    assert_eq!(o.failures[0].op, "copy");
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn a_truncated_source_is_an_error_not_a_panic() {
    let f = Fixture::new("trunc");
    let (r, _) = f.recipe();
    let p = f.stock.join("Package/a.toy");
    let raw = fs::read(&p).unwrap();
    fs::write(&p, &raw[..raw.len() - 5]).unwrap();
    let root = f.dir.join("o");
    let out = r.out_path(&root).unwrap();
    let stage = f.dir.join("stage");
    let handlers: [&dyn OpHandler; 1] = [&Upper];
    let opts = Options {
        stage: &stage,
        made: Some(&f.made),
        handlers: &handlers,
        verify_sources: false,
        file_check: FileCheck::Require,
        family: "test",
        min_version: 2,
    };
    let e = assemble(&r, &Toy, &f.roots(), &opts, &mut HashMemo::default(), &root).unwrap_err();
    assert!(e.contains("truncated"), "{e}");
    assert!(!out.exists() && !stage.exists());
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn an_op_without_a_handler_is_refused_before_reading() {
    let f = Fixture::new("handler");
    let (r, _) = f.recipe();
    let root = f.dir.join("o");
    let stage = f.dir.join("stage");
    let mut opts = Options::new("test", 2, FileCheck::Require, &stage);
    opts.made = Some(&f.made);
    let o = assemble(&r, &Toy, &f.roots(), &opts, &mut HashMemo::default(), &root).unwrap();
    assert!(!o.written);
    assert_eq!(o.failures[0].op, "upper");
    assert!(o.failures[0].what.contains("no handler"));
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn a_file_digest_mismatch_installs_nothing_under_require_and_reports_under_report() {
    let f = Fixture::new("file");
    let (mut r, want) = f.recipe();
    r.file = Digest::new(HashAlgo::Sha256, &"0".repeat(64));
    let (o, out) = f.run(&r, FileCheck::Require);
    assert!(!o.written && !out.exists());
    assert_eq!(o.failures[0].op, "file");
    assert!(!PathBuf::from(format!("{}.assembling", out.display())).exists());
    let (o, out) = f.run(&r, FileCheck::Report);
    assert!(o.written && !o.file_identical);
    // written, yet not ok: ok() requires the recipe's digest
    assert!(!o.ok());
    assert_eq!(fs::read(out).unwrap(), want);
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn a_missing_source_and_a_bad_path_are_named() {
    let f = Fixture::new("missing");
    let (mut r, _) = f.recipe();
    r.sources[1].path = "Package/none.toy".into();
    let (o, _) = f.run(&r, FileCheck::Require);
    assert_eq!(o.failures[0].source.as_deref(), Some("S2"));
    assert!(o.failures[0].what.contains("missing"));
    r.sources[1].path = "../escape.toy".into();
    let (o, _) = f.run(&r, FileCheck::Require);
    assert!(o.failures[0].what.contains("leaves its root"), "{}", o.failures[0]);
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn gz_recipes_are_deterministic_and_read_back() {
    let f = Fixture::new("gz");
    let (r, _) = f.recipe();
    let a = xenolith_recipe::to_gz(&r).unwrap();
    let b = xenolith_recipe::to_gz(&r).unwrap();
    assert_eq!(a, b);
    let p = f.dir.join("x.recipe.gz");
    fs::write(&p, &a).unwrap();
    assert_eq!(xenolith_recipe::read_file(&p).unwrap(), r);
    let _ = fs::remove_dir_all(&f.dir);
}

/// The toy container, counting the source files it opens.
struct Counting(std::cell::Cell<usize>);

impl Container for Counting {
    fn id(&self) -> &str {
        "toy"
    }

    fn check(&self, recipe: &Recipe) -> Result<(), String> {
        Toy.check(recipe)
    }

    fn open(&self, path: &Path) -> Result<Box<dyn ContainerFile>, String> {
        self.0.set(self.0.get() + 1);
        Toy.open(path)
    }

    fn write(&self, recipe: &Recipe, staged: &[Option<(PathBuf, u64)>], out: &mut dyn Write) -> Result<(), String> {
        Toy.write(recipe, staged, out)
    }
}

/// `pre` ops: the source entry `<source id>:<name>` (the argument), read through `read_source_entry`, declared in
/// `reads` (or not, when `declare` is false).
struct Pre {
    declare: bool,
}

impl OpHandler for Pre {
    fn kind(&self) -> &str {
        "pre"
    }

    fn reads(&self, _recipe: &Recipe, entry: &Entry) -> Vec<(String, String)> {
        let Op::Ext { arg, .. } = &entry.op else {
            return Vec::new();
        };
        match (self.declare, arg.split_once(':')) {
            (true, Some((s, n))) => vec![(s.to_owned(), n.to_owned())],
            _ => Vec::new(),
        }
    }

    fn produce(&self, cx: &OpCx<'_>, entry: &Entry, out: &mut dyn Write) -> Result<(), String> {
        let Op::Ext { arg, .. } = &entry.op else {
            return Err("not mine".into());
        };
        let (src, name) = arg.split_once(':').ok_or("pre <src>:<name>")?;
        let mut buf = Vec::new();
        cx.read_source_entry(src, name, &mut buf)?;
        out.write_all(&buf).map_err(|e| e.to_string())
    }
}

#[test]
fn entries_handlers_declare_are_staged_in_the_one_pass_over_their_source() {
    let f = Fixture::new("pre");
    let want = toy_bytes(&[("x", b"two"), ("y", b"renamed source"), ("z", b"one bytes")]);
    let file = Digest::new(HashAlgo::Sha256, &xenolith_ledger::sha256::hex(&want));
    let mut r = Recipe::new("test", "levels/x/pre.toy", file, want.len() as u64, "toy");
    r.container = "toy".into();
    r.sources = vec![
        Source {
            id: "S1".into(),
            kind: SourceKind::Stock,
            path: "Package/a.toy".into(),
            hash: Some(f.sha256("Package/a.toy")),
        },
        // read only by the `pre` op: still hashed and checked
        Source {
            id: "S2".into(),
            kind: SourceKind::Stock,
            path: "Package/b.toy".into(),
            hash: Some(f.sha256("Package/b.toy")),
        },
    ];
    let ext = |arg: &str| Op::Ext {
        kind: "pre".into(),
        arg: arg.into(),
    };
    r.entries = vec![
        Entry {
            op: Op::Copy {
                src: 0,
                name: Some("A/two".into()),
            },
            sha1: sha1_hex(b"two"),
            name: "x".into(),
            meta: "t".into(),
        },
        Entry {
            op: ext("S2:B/other"),
            sha1: sha1_hex(b"renamed source"),
            name: "y".into(),
            meta: "t".into(),
        },
        Entry {
            op: ext("S1:a/one"),
            sha1: sha1_hex(b"one bytes"),
            name: "z".into(),
            meta: "t".into(),
        },
    ];
    let r = Recipe::parse(&r.to_text()).unwrap();
    let stage = f.dir.join("stage");
    let root = f.dir.join("out");
    let out = r.out_path(&root).unwrap();
    for (declare, opens) in [(true, 2), (false, 3)] {
        let h = Pre { declare };
        let handlers: [&dyn OpHandler; 1] = [&h];
        let mut opts = Options::new("test", 2, FileCheck::Require, &stage);
        opts.handlers = &handlers;
        let c = Counting(std::cell::Cell::new(0));
        let o = assemble(&r, &c, &f.roots(), &opts, &mut HashMemo::default(), &root).unwrap();
        assert!(o.ok() && o.file_identical, "{:?}", o.failures);
        assert_eq!(fs::read(&out).unwrap(), want);
        // declared: each source opened once; not declared: S1 for the copy, then once per read
        assert_eq!(c.0.get(), opens, "declare={declare}");
    }
    // a source only a handler reads is checked like any other
    fs::write(
        f.stock.join("Package/b.toy"),
        toy_bytes(&[("B/other", b"another revision")]),
    )
    .unwrap();
    let h = Pre { declare: true };
    let handlers: [&dyn OpHandler; 1] = [&h];
    let mut opts = Options::new("test", 2, FileCheck::Require, &stage);
    opts.handlers = &handlers;
    let o = assemble(&r, &Toy, &f.roots(), &opts, &mut HashMemo::default(), &root).unwrap();
    assert!(!o.ok());
    assert_eq!(o.failures[0].source.as_deref(), Some("S2"));
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn a_whole_file_target_is_its_source_byte_for_byte() {
    use xenolith_recipe::WholeFile;
    let f = Fixture::new("whole");
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    fs::write(f.stock.join("Package/path.hpd"), &data).unwrap();
    let sha256 = Digest::new(HashAlgo::Sha256, &xenolith_ledger::sha256::hex(&data));
    let mut r = Recipe::new(
        "test",
        "ai/levels/x/infantry/pathdata.hpd",
        sha256.clone(),
        data.len() as u64,
        "whole",
    );
    r.container = "file".into();
    r.sources = vec![Source {
        id: "S1".into(),
        kind: SourceKind::Stock,
        path: "Package/path.hpd".into(),
        hash: Some(sha256),
    }];
    r.entries = vec![Entry {
        op: Op::Copy { src: 0, name: None },
        sha1: sha1_hex(&data),
        name: "ai/levels/x/infantry/pathdata.hpd".into(),
        meta: data.len().to_string(),
    }];
    let r = Recipe::parse(&r.to_text()).unwrap();
    let stage = f.dir.join("stage");
    let root = f.dir.join("out");
    let out = r.out_path(&root).unwrap();
    let opts = Options::new("test", 2, FileCheck::Require, &stage);
    let o = assemble(&r, &WholeFile, &f.roots(), &opts, &mut HashMemo::default(), &root).unwrap();
    assert!(o.ok() && o.file_identical, "{:?}", o.failures);
    assert_eq!(fs::read(&out).unwrap(), data);
    // the container's own checks: one entry, its length the file's, layout `whole`
    let mut two = r.clone();
    two.entries.push(two.entries[0].clone());
    assert!(WholeFile.check(&two).unwrap_err().contains("one entry"));
    let mut len = r.clone();
    len.entries[0].meta = "12".into();
    assert!(WholeFile.check(&len).unwrap_err().contains("length"));
    let mut lay = r;
    lay.layout = "zipped=1".into();
    assert!(WholeFile.check(&lay).unwrap_err().contains("whole"));
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn the_caller_states_the_family_and_the_oldest_format() {
    let f = Fixture::new("family");
    let (r, _) = f.recipe();
    let stage = f.dir.join("stage");
    let root = f.dir.join("out");
    let handlers: [&dyn OpHandler; 1] = [&Upper];
    for (family, min, want) in [("ons", 2, "`test` recipe"), ("test", 3, "format 3 or newer")] {
        let mut opts = Options::new(family, min, FileCheck::Require, &stage);
        opts.handlers = &handlers;
        opts.made = Some(&f.made);
        let e = assemble(&r, &Toy, &f.roots(), &opts, &mut HashMemo::default(), &root).unwrap_err();
        assert!(e.contains(want), "{e}");
    }
    assert!(!root.exists() && !stage.exists());
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn a_target_that_leaves_the_out_root_is_refused_before_anything_is_read() {
    let f = Fixture::new("escape");
    let (r, _) = f.recipe();
    let stage = f.dir.join("stage");
    let root = f.dir.join("install");
    let handlers: [&dyn OpHandler; 1] = [&Upper];
    let mut opts = Options::new("test", 2, FileCheck::Require, &stage);
    opts.handlers = &handlers;
    opts.made = Some(&f.made);
    // a recipe model built in code skips the parser's rule: assemble checks again
    for target in [
        "../escape.toy",
        "a/../../escape.toy",
        "/abs/x.toy",
        "C:/x.toy",
        "a//b.toy",
        "",
        "a/./b",
    ] {
        let mut bad = r.clone();
        bad.target = target.into();
        let e = assemble(&bad, &Toy, &f.roots(), &opts, &mut HashMemo::default(), &root).unwrap_err();
        assert!(e.contains("target"), "{target}: {e}");
        assert!(bad.out_path(&root).is_err(), "{target}");
    }
    assert!(!f.dir.join("escape.toy").exists() && !root.exists() && !stage.exists());
    let _ = fs::remove_dir_all(&f.dir);
}

/// `refuse` ops: their body check always fails (round ONS-FIX-2, N5).
struct Refuse;

impl OpHandler for Refuse {
    fn kind(&self) -> &str {
        "upper"
    }

    fn check(&self, _recipe: &Recipe, _entry: &Entry) -> Result<(), String> {
        Err("a body that does not parse".into())
    }

    fn produce(&self, _cx: &OpCx<'_>, _entry: &Entry, _out: &mut dyn Write) -> Result<(), String> {
        Err("never reached".into())
    }
}

#[test]
fn a_body_that_does_not_parse_is_refused_before_any_source_is_read() {
    // round ONS-FIX-2 (review finding N5): the handler's check runs in step 1
    let f = Fixture::new("check");
    let (r, _) = f.recipe();
    // the sources are gone: a read would fail as a missing source
    fs::remove_dir_all(&f.stock).unwrap();
    let root = f.dir.join("o");
    let stage = f.dir.join("stage");
    let handlers: [&dyn OpHandler; 1] = [&Refuse];
    let mut opts = Options::new("test", 2, FileCheck::Require, &stage);
    opts.handlers = &handlers;
    opts.made = Some(&f.made);
    let o = assemble(&r, &Toy, &f.roots(), &opts, &mut HashMemo::default(), &root).unwrap();
    assert!(!o.written);
    assert_eq!(o.failures.len(), 1, "{:?}", o.failures);
    assert_eq!(
        (o.failures[0].entry.as_str(), o.failures[0].op.as_str()),
        ("New/upper", "upper")
    );
    assert!(o.failures[0].what.contains("does not parse"));
    let _ = fs::remove_dir_all(&f.dir);
}

/// The toy container with a declared size for every entry: its columns' length (`t` is one byte).
struct Sized;

impl Container for Sized {
    fn id(&self) -> &str {
        "toy"
    }

    fn check(&self, recipe: &Recipe) -> Result<(), String> {
        Toy.check(recipe)
    }

    fn open(&self, path: &Path) -> Result<Box<dyn ContainerFile>, String> {
        Toy.open(path)
    }

    fn write(&self, recipe: &Recipe, staged: &[Option<(PathBuf, u64)>], out: &mut dyn Write) -> Result<(), String> {
        Toy.write(recipe, staged, out)
    }

    fn entry_size(&self, entry: &Entry) -> Option<u64> {
        Some(entry.meta.len() as u64)
    }
}

#[test]
fn an_op_writing_past_its_declared_size_is_stopped() {
    // round ONS-FIX-2 (review finding S3): the assembler stops an op's output at the entry's declared size
    let f = Fixture::new("size");
    let (r, _) = f.recipe();
    let root = f.dir.join("o");
    let stage = f.dir.join("stage");
    let handlers: [&dyn OpHandler; 1] = [&Upper];
    let mut opts = Options::new("test", 2, FileCheck::Require, &stage);
    opts.handlers = &handlers;
    opts.made = Some(&f.made);
    let o = assemble(&r, &Sized, &f.roots(), &opts, &mut HashMemo::default(), &root).unwrap();
    assert!(!o.written);
    assert_eq!(o.failures.len(), 1, "{:?}", o.failures);
    assert_eq!(o.failures[0].entry, "New/upper");
    assert!(o.failures[0].what.contains("declared 1 bytes"), "{}", o.failures[0]);
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn the_callers_stage_folder_is_left_in_place() {
    // round ONS-FIX-2 (review finding N2): only the process's own `p<pid>` folder is removed
    let f = Fixture::new("stage");
    let (r, _) = f.recipe();
    let stage = f.dir.join("stage");
    fs::create_dir_all(&stage).unwrap();
    let root = f.dir.join("out");
    let handlers: [&dyn OpHandler; 1] = [&Upper];
    let mut opts = Options::new("test", 2, FileCheck::Require, &stage);
    opts.handlers = &handlers;
    opts.made = Some(&f.made);
    let o = assemble(&r, &Toy, &f.roots(), &opts, &mut HashMemo::default(), &root).unwrap();
    assert!(o.ok(), "{:?}", o.failures);
    assert!(stage.is_dir(), "the caller's folder stays");
    assert!(!stage.join(format!("p{}", std::process::id())).exists());
    let _ = fs::remove_dir_all(&f.dir);
}

/// Makes `link` a link to the folder `to`: a junction on Windows, a symbolic link elsewhere.
fn link_dir(to: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(to)
            .output()
            .is_ok_and(|o| o.status.success())
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(to, link).is_ok()
    }
}

#[test]
fn a_target_is_not_written_through_a_link_under_the_root() {
    // round ONS-FIX-2 (review finding N3): a junction under the out root that points outside it
    let f = Fixture::new("link");
    let (r, _) = f.recipe();
    let root = f.dir.join("install");
    let outside = f.dir.join("outside");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    // the recipe's target is levels/x/level-00.toy: `levels` is the link
    if !link_dir(&outside, &root.join("levels")) {
        eprintln!("no link could be made here: skipped");
        let _ = fs::remove_dir_all(&f.dir);
        return;
    }
    let stage = f.dir.join("stage");
    let handlers: [&dyn OpHandler; 1] = [&Upper];
    let mut opts = Options::new("test", 2, FileCheck::Require, &stage);
    opts.handlers = &handlers;
    opts.made = Some(&f.made);
    let e = assemble(&r, &Toy, &f.roots(), &opts, &mut HashMemo::default(), &root).unwrap_err();
    assert!(e.contains("link"), "{e}");
    assert!(
        fs::read_dir(&outside).unwrap().next().is_none(),
        "nothing written outside the root"
    );
    // junctions are removed as links, never followed
    #[cfg(windows)]
    let _ = std::process::Command::new("cmd")
        .args(["/c", "rmdir"])
        .arg(root.join("levels"))
        .output();
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn the_temporary_file_is_not_written_through_a_link() {
    // review finding R3-N2: a link (here a junction) at `<out>.assembling` is refused, nothing written through it
    let f = Fixture::new("tmplink");
    let (r, _) = f.recipe();
    let root = f.dir.join("install");
    let outside = f.dir.join("outside");
    let dir = root.join("levels").join("x");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let tmp = dir.join("level-00.toy.assembling");
    if !link_dir(&outside, &tmp) {
        eprintln!("no link could be made here: skipped");
        let _ = fs::remove_dir_all(&f.dir);
        return;
    }
    let stage = f.dir.join("stage");
    let handlers: [&dyn OpHandler; 1] = [&Upper];
    let mut opts = Options::new("test", 2, FileCheck::Require, &stage);
    opts.handlers = &handlers;
    opts.made = Some(&f.made);
    let e = assemble(&r, &Toy, &f.roots(), &opts, &mut HashMemo::default(), &root).unwrap_err();
    assert!(e.contains("link") && e.contains(".assembling"), "{e}");
    assert!(
        fs::read_dir(&outside).unwrap().next().is_none(),
        "nothing written outside the root"
    );
    #[cfg(windows)]
    let _ = std::process::Command::new("cmd")
        .args(["/c", "rmdir"])
        .arg(&tmp)
        .output();
    let _ = fs::remove_dir_all(&f.dir);
}
