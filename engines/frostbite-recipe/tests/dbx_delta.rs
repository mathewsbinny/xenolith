//! The `dbx` op on synthetic partitions (no EA data): random partitions edited at random as the port edits them
//! (values, references, instances added / dropped / moved / renamed by a seeded GUID, strings appended or duplicated,
//! the header word, the bytes after the tree), `apply(derive(a, b), a) == b` byte for byte; determinism; the
//! values-only rule; the op inside an assembled `FbRB` target.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::many_single_char_names,
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    clippy::panic,
    clippy::assert_is_empty,
    missing_docs
)]

use std::fs;

use frostbite_core::dbx::edit::{EditDbx, NodeId, varint_bytes};
use frostbite_core::dbx::{CONTAINER, NUMBERS, TEXT};
use frostbite_recipe::dbx::{self, BaseRef, DbxDelta, DeriveOptions, uuid5};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() % n as u64) as usize }
    }

    fn chance(&mut self, pct: u64) -> bool {
        self.next() % 100 < pct
    }
}

const POOL: [&str; 10] = [
    "Levels/MP_002/x",
    "objects/vehicles/a",
    "true",
    "",
    "with space",
    "quo\"te",
    "Gr\u{fc}n",
    "#hash",
    "@at",
    "k=v",
];
const TYPES: [&str; 4] = [
    "Entity.ReferenceObjectData",
    "Entity.SoldierEntityData",
    "Physics.Asset",
    "Game.Mode",
];

fn guid(r: &mut Rng) -> String {
    uuid5(&format!("test:{}", r.next())).to_lowercase()
}

fn numbers(r: &mut Rng, size: u32) -> Vec<u8> {
    let n = r.below(20);
    let mut raw = varint_bytes(n as u32);
    raw.extend(varint_bytes(size));
    for _ in 0..n {
        let v = r.next();
        let v = match r.below(4) {
            0 => u64::from((v as f32 / 7.0).to_bits()),
            1 => v % 1000,
            2 => 0,
            _ => v,
        };
        raw.extend_from_slice(&v.to_be_bytes()[8 - size as usize..]);
    }
    raw
}

fn field(d: &mut EditDbx, r: &mut Rng, depth: usize) -> NodeId {
    let name = format!("F{}", r.below(8));
    match r.below(if depth > 2 { 3 } else { 5 }) {
        0 => {
            let v = POOL[r.below(POOL.len())];
            d.new_node(b"field", TEXT, &[(b"name", name.as_bytes())], v.as_bytes(), vec![])
        }
        1 => {
            let size = [4, 4, 8, 1, 2][r.below(5)];
            let raw = numbers(r, size);
            d.new_node(b"field", NUMBERS, &[(b"name", name.as_bytes())], b"", raw)
        }
        2 => {
            let raw = vec![1, r.below(3) as u8];
            d.new_node(b"field", 6, &[(b"name", name.as_bytes())], b"", raw)
        }
        3 => {
            let a = d.new_node(b"array", CONTAINER, &[(b"name", name.as_bytes())], b"", vec![]);
            for _ in 0..r.below(5) {
                let g = guid(r);
                let it = d.new_node(
                    b"item",
                    TEXT,
                    &[(b"ref", format!("objects/x/{g}").as_bytes())],
                    b"",
                    vec![],
                );
                d.children_mut(a).unwrap().push(it);
            }
            a
        }
        _ => {
            let c = d.new_node(b"complex", CONTAINER, &[(b"name", name.as_bytes())], b"", vec![]);
            for _ in 0..r.below(4) {
                let f = field(d, r, depth + 1);
                d.children_mut(c).unwrap().push(f);
            }
            c
        }
    }
}

fn instance(d: &mut EditDbx, r: &mut Rng) -> NodeId {
    let g = guid(r).to_uppercase();
    let ty = TYPES[r.below(TYPES.len())];
    let i = d.new_node(
        b"instance",
        CONTAINER,
        &[(b"guid", g.as_bytes()), (b"type", ty.as_bytes())],
        b"",
        vec![],
    );
    for _ in 0..r.below(7) {
        let f = field(d, r, 0);
        d.children_mut(i).unwrap().push(f);
    }
    i
}

fn partition(r: &mut Rng) -> Vec<u8> {
    let mut d = EditDbx::new();
    d.intern(b"");
    let g = guid(r);
    let p = d.new_node(
        b"partition",
        CONTAINER,
        &[(b"guid", g.as_bytes()), (b"primaryInstance", b"x")],
        b"",
        vec![],
    );
    d.roots_mut().push(p);
    for _ in 0..r.below(12) {
        let i = instance(&mut d, r);
        d.children_mut(p).unwrap().push(i);
    }
    d.write().unwrap()
}

fn values(d: &EditDbx) -> Vec<NodeId> {
    let mut v = Vec::new();
    for i in d.instances() {
        for n in d.walk(i) {
            if d.children(n).is_none() {
                v.push(n);
            }
        }
    }
    v
}

const NAME: &str = "Objects/Soldiers/OPFOR_ONS_US/ONS_Assault.dbx";

/// One random edit, as the port's stages make them.
fn edit(d: &mut EditDbx, r: &mut Rng) {
    let p = d.partition().unwrap();
    let inst = d.instances();
    let vals = values(d);
    match r.below(13) {
        0 if !vals.is_empty() => {
            let n = vals[r.below(vals.len())];
            if d.kind(n) == TEXT {
                let v = if r.chance(50) {
                    POOL[r.below(POOL.len())].to_owned()
                } else {
                    format!("new value {}", r.next())
                };
                d.set_text(n, v.as_bytes()).unwrap();
            }
        }
        1 if !vals.is_empty() => {
            let n = vals[r.below(vals.len())];
            if d.kind(n) == NUMBERS {
                let raw = numbers(r, 4);
                d.set_raw(n, raw).unwrap();
            }
        }
        2 if !vals.is_empty() => {
            let n = vals[r.below(vals.len())];
            if d.kind(n) == 6 {
                d.set_bool(n, r.below(2) as u8).unwrap();
            }
        }
        3 if !inst.is_empty() => {
            let k = r.below(inst.len());
            d.children_mut(p).unwrap().retain(|&x| x != inst[k]);
        }
        4 => {
            let i = instance(d, r);
            let at = r.below(d.children(p).unwrap().len() + 1);
            d.children_mut(p).unwrap().insert(at, i);
        }
        5 if inst.len() > 1 => {
            let c = d.children_mut(p).unwrap();
            let (a, b) = (r.below(c.len()), r.below(c.len()));
            c.swap(a, b);
        }
        6 if !inst.is_empty() => {
            let i = inst[r.below(inst.len())];
            let f = field(d, r, 0);
            let at = r.below(d.children(i).unwrap().len() + 1);
            d.children_mut(i).unwrap().insert(at, f);
        }
        7 if !inst.is_empty() => {
            let i = inst[r.below(inst.len())];
            d.set_attr(i, b"type", TYPES[r.below(TYPES.len())].as_bytes()).unwrap();
        }
        8 => d.header = r.next() as u32,
        9 => {
            // a duplicate string: an entry of the table replaced by the text of another (elements keep their index)
            let n = d.strings().len();
            if n > 2 {
                let a = 1 + r.below(n - 1);
                let b = 1 + r.below(n - 1);
                let s = d.strings()[b].clone();
                d.set_string(a, s);
            }
        }
        10 => {
            let mut t = vec![0];
            t.extend((0..r.below(3)).map(|_| r.next() as u8));
            d.set_trailing(t);
        }
        11 if !inst.is_empty() => {
            // stage 6: a blueprint instance cloned under a seeded GUID, and a reference to it
            let i = inst[r.below(inst.len())];
            // (an earlier edit may have replaced the attribute's name string)
            let Some(old) = d.attr(i, b"guid").map(|g| String::from_utf8_lossy(g).into_owned()) else {
                return;
            };
            let stem = NAME.to_ascii_lowercase();
            let stem = stem.strip_suffix(".dbx").unwrap();
            let new = uuid5(&format!("opfor-soldier:{stem}:{old}"));
            let c = d.clone_node(i);
            d.set_attr(c, b"guid", new.as_bytes()).unwrap();
            d.children_mut(p).unwrap().push(c);
            let refv = format!("{stem}/{new}");
            let it = d.new_node(b"field", TEXT, &[(b"name", b"Ref")], refv.as_bytes(), vec![]);
            d.children_mut(c).unwrap().push(it);
        }
        12 => {
            // the partition GUID renamed by a stage (opfor:<name>)
            let g = uuid5(&format!("opfor:{}", NAME.to_ascii_lowercase()));
            d.set_attr(p, b"guid", g.as_bytes()).unwrap();
        }
        _ => {}
    }
}

fn opts(base: &BaseRef) -> DeriveOptions<'static> {
    DeriveOptions {
        name: NAME,
        bases: if *base == BaseRef::New {
            vec![]
        } else {
            vec![base.clone()]
        },
        linux: false,
    }
}

#[test]
fn derive_then_apply_reproduces_random_edits_byte_for_byte() {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let base_ref = BaseRef::Source("X1".into(), NAME.into());
    let mut kinds = [0usize; 4];
    for case in 0..600 {
        let a = partition(&mut r);
        let mut d = EditDbx::parse(&a).unwrap();
        for _ in 0..r.below(9) {
            edit(&mut d, &mut r);
        }
        let b = d.write().unwrap();
        let delta = dbx::derive(&[a.as_slice()], &b, &opts(&base_ref)).unwrap_or_else(|e| panic!("case {case}: {e}"));
        assert_eq!(dbx::apply(&[a.as_slice()], &delta.lines).unwrap(), b, "case {case}");
        // a body read back from its text (the recipe keeps lines verbatim)
        let text = delta.lines.join("\n");
        let back: Vec<String> = text.split('\n').map(str::to_owned).collect();
        assert_eq!(dbx::apply(&[a.as_slice()], &back).unwrap(), b);
        // the same delta twice (determinism)
        assert_eq!(
            dbx::derive(&[a.as_slice()], &b, &opts(&base_ref)).unwrap().lines,
            delta.lines
        );
        // and from nothing
        let new = dbx::derive(&[], &b, &opts(&BaseRef::New)).unwrap_or_else(|e| panic!("case {case} new: {e}"));
        assert_eq!(dbx::apply(&[], &new.lines).unwrap(), b);
        assert_eq!(new.stats.copied, 0);
        if a == b {
            assert!(delta.lines.contains(&"strings asis".to_owned()));
            kinds[0] += 1;
        }
        if delta.stats.seeded_strings > 0 {
            kinds[1] += 1;
        }
        if delta.stats.kept > 0 {
            kinds[2] += 1;
        }
        if delta.lines.iter().any(|l| l.contains(" @") || l.contains("=@")) {
            kinds[3] += 1;
        }
    }
    // every path was taken: unchanged files, seeded GUIDs, kept containers, duplicate strings named by index
    assert!(kinds.iter().all(|&k| k > 5), "{kinds:?}");
}

#[test]
fn an_unchanged_partition_is_one_copy() {
    let mut r = Rng(7);
    let a = partition(&mut r);
    let d = dbx::derive(&[a.as_slice()], &a, &opts(&BaseRef::Staged("x.dbx".into()))).unwrap();
    assert_eq!(d.lines, ["base =x.dbx", "strings asis", "tree", "=0"]);
    assert_eq!(BaseRef::parse("=x.dbx").unwrap(), BaseRef::Staged("x.dbx".into()));
}

#[test]
fn a_small_edit_reads_as_one() {
    let mut d = EditDbx::new();
    d.intern(b"");
    let p = d.new_node(b"partition", CONTAINER, &[(b"guid", b"P")], b"", vec![]);
    d.roots_mut().push(p);
    for k in 0..4 {
        let g = format!("G{k}");
        let i = d.new_node(
            b"instance",
            CONTAINER,
            &[(b"guid", g.as_bytes()), (b"type", b"T")],
            b"",
            vec![],
        );
        let f = d.new_node(
            b"field",
            TEXT,
            &[(b"name", b"Name")],
            format!("n{k}").as_bytes(),
            vec![],
        );
        d.children_mut(i).unwrap().push(f);
        d.children_mut(p).unwrap().push(i);
    }
    let a = d.write().unwrap();
    let mut e = EditDbx::parse(&a).unwrap();
    let i = e.instances()[2];
    let f = e.children(i).unwrap()[0];
    e.set_text(f, b"Levels/ONS_MP_002").unwrap();
    let b = e.write().unwrap();
    let delta = dbx::derive(
        &[a.as_slice()],
        &b,
        &opts(&BaseRef::Source("P1".into(), "a.dbx".into())),
    )
    .unwrap();
    assert_eq!(
        delta.lines,
        [
            "base P1:a.dbx",
            "strings fresh",
            "s =0..17",
            "s Levels/ONS_MP_002",
            "tree",
            "~0 partition guid=P",
            " =0..1",
            " ~2 instance guid=G2 type=T",
            "  +field name=Name : Levels/ONS_MP_002",
            " =3",
        ]
    );
}

/// A level partition as the port merges it: the console's partition, some of the PC world's instances added, a field
/// changed; a second base carries the PC instances as copies.
#[test]
fn a_second_base_carries_merged_instances() {
    let mut r = Rng(99);
    for case in 0..200 {
        let a = partition(&mut r);
        let pc = partition(&mut r);
        let mut d = EditDbx::parse(&a).unwrap();
        let src = EditDbx::parse(&pc).unwrap();
        let p = d.partition().unwrap();
        let pc_inst = src.instances();
        let mut copied = 0;
        for &i in &pc_inst {
            if r.chance(70) {
                let n = d.copy_from(&src, i);
                let at = r.below(d.children(p).unwrap().len() + 1);
                d.children_mut(p).unwrap().insert(at, n);
                copied += 1;
            }
        }
        for _ in 0..r.below(4) {
            edit(&mut d, &mut r);
        }
        let b = d.write().unwrap();
        let o = DeriveOptions {
            name: NAME,
            bases: vec![
                BaseRef::Source("P1".into(), "x.dbx".into()),
                BaseRef::Source("S1".into(), "y.dbx".into()),
            ],
            linux: false,
        };
        let two = dbx::derive(&[a.as_slice(), pc.as_slice()], &b, &o).unwrap_or_else(|e| panic!("case {case}: {e}"));
        assert_eq!(dbx::apply(&[a.as_slice(), pc.as_slice()], &two.lines).unwrap(), b);
        assert_eq!(two.lines[1], "also S1:y.dbx");
        let one = dbx::derive(
            &[a.as_slice()],
            &b,
            &opts(&BaseRef::Source("P1".into(), "x.dbx".into())),
        )
        .unwrap();
        if copied > 2 {
            assert!(
                two.stats.bytes <= one.stats.bytes,
                "case {case}: {} > {}",
                two.stats.bytes,
                one.stats.bytes
            );
            assert!(
                two.lines.iter().any(|l| l.trim_start().starts_with("=2:")),
                "case {case}"
            );
        }
        // a body that names two bases needs both
        assert!(
            dbx::apply(&[a.as_slice()], &two.lines)
                .unwrap_err()
                .contains("names 2 bases")
        );
    }
}

#[test]
fn linux_bodies_hold_values_only() {
    let mut d = EditDbx::new();
    d.intern(b"");
    let p = d.new_node(b"partition", CONTAINER, &[(b"guid", b"P")], b"", vec![]);
    d.roots_mut().push(p);
    let i = d.new_node(b"instance", CONTAINER, &[(b"guid", b"G"), (b"type", b"T")], b"", vec![]);
    d.children_mut(p).unwrap().push(i);
    let f = d.new_node(b"field", NUMBERS, &[(b"name", b"V")], b"", numbers(&mut Rng(3), 4));
    d.children_mut(i).unwrap().push(f);
    let ok = d.write().unwrap();
    let o = DeriveOptions {
        name: "Levels/MP_002/materials_linux.dbx",
        bases: vec![],
        linux: true,
    };
    let delta = dbx::derive(&[], &ok, &o).unwrap();
    assert_eq!(delta.lines[1], "origin linux");
    assert!(dbx::values_only(&delta.lines).is_empty());
    assert_eq!(dbx::apply(&[], &delta.lines).unwrap(), ok);
    // a numbers element stored with a longer varint than it needs is raw bytes: refused
    let mut raw = vec![0x81, 0x00, 4];
    raw.extend_from_slice(&1.0f32.to_bits().to_be_bytes());
    d.set_raw(f, raw).unwrap();
    let blob = d.write().unwrap();
    let e = dbx::derive(&[], &blob, &o).unwrap_err();
    assert!(e.contains("values only"), "{e}");
    // ... while the same partition not of Linux origin is carried as it is
    let plain = DeriveOptions {
        linux: false,
        ..o.clone()
    };
    let delta = dbx::derive(&[], &blob, &plain).unwrap();
    assert!(delta.lines.iter().any(|l| l.contains(" : !!7:")));
    // and the assembler refuses a hand-edited Linux body with raw bytes
    let mut lines = delta.lines.clone();
    lines.insert(1, "origin linux".into());
    assert!(dbx::apply(&[], &lines).unwrap_err().contains("values only"));
    // a long number list is a blob in all but name
    let big: Vec<[u8; 4]> = (0..300u32).map(|x| (x as f32 + 0.5).to_bits().to_be_bytes()).collect();
    let mut d2 = EditDbx::parse(&ok).unwrap();
    let f2 = d2
        .walk(d2.partition().unwrap())
        .into_iter()
        .find(|&n| d2.kind(n) == NUMBERS)
        .unwrap();
    d2.set_numbers(f2, &big).unwrap();
    assert!(
        dbx::derive(&[], &d2.write().unwrap(), &o)
            .unwrap_err()
            .contains("300 numbers")
    );
}

#[test]
fn malformed_bodies_are_refused_with_their_line() {
    let mut r = Rng(11);
    let a = partition(&mut r);
    let good = dbx::derive(&[], &a, &opts(&BaseRef::New)).unwrap().lines;
    let mut bad = good.clone();
    bad.push(format!("{}+field name=X : 1", " ".repeat(40)));
    assert!(dbx::apply(&[], &bad).unwrap_err().contains("indented past its parent"));
    let mut bad = good.clone();
    bad.push("=0".into());
    assert!(dbx::apply(&[], &bad).unwrap_err().contains("base 1 is not given"));
    assert!(
        dbx::apply(&[], &["base new".into(), "tree".into()])
            .unwrap_err()
            .contains("`tree` before `strings`")
    );
    assert!(dbx::apply(&[], &["strings fresh".into()]).is_err());
    let mut bad = good.clone();
    bad.insert(3, "s =5".into());
    assert!(dbx::apply(&[], &bad).unwrap_err().contains("base 1 is not given"));
    let lines = vec![
        "base X1:a.dbx".to_owned(),
        "strings asis".into(),
        "tree".into(),
        "=0".into(),
    ];
    assert!(dbx::apply(&[], &lines).unwrap_err().contains("none was given"));
    assert!(
        dbx::apply(
            &[a.as_slice()],
            &[
                "base X1:a.dbx".into(),
                "strings asis".into(),
                "tree".into(),
                "=3".into()
            ]
        )
        .is_err()
    );
    assert!(
        dbx::derive(&[], b"<xml/>", &opts(&BaseRef::New))
            .unwrap_err()
            .contains("not a binary")
    );
}

/// The op in an assembled target: a stock bundle holds the base, the target's partition is a delta of it, and a
/// second partition is a delta of the first one staged before it.
#[test]
fn the_dbx_op_assembles_inside_an_fbrb_target() {
    use frostbite_core::fbrb;
    use xenolith_recipe::text::{Body, Op, Source, SourceKind};
    use xenolith_recipe::{FileCheck, HashMemo, Options, Recipe, Roots, assemble, sha1_hex};

    let dir = std::env::temp_dir().join(format!("fbrb-recipe-dbx-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("stock")).unwrap();
    let mut r = Rng(42);
    let a = partition(&mut r);
    let mut d = EditDbx::parse(&a).unwrap();
    for _ in 0..6 {
        edit(&mut d, &mut r);
    }
    let b = d.write().unwrap();
    let mut d2 = EditDbx::parse(&b).unwrap();
    edit(&mut d2, &mut r);
    edit(&mut d2, &mut r);
    let c = d2.write().unwrap();
    fs::write(
        dir.join("stock/level-00.fbrb"),
        fbrb::build(&[("Levels/MP_002/A.dbx", "<non-resource>", a.as_slice())], true),
    )
    .unwrap();
    let reference = fbrb::build(
        &[
            ("Levels/ONS_MP_002/A.dbx", "<non-resource>", b.as_slice()),
            ("Levels/ONS_MP_002/C.dbx", "<non-resource>", c.as_slice()),
        ],
        true,
    );
    let want = fbrb::Bundle::parse(&reference).unwrap().to_bytes().unwrap();
    let refp = dir.join("reference.fbrb");
    fs::write(&refp, &want).unwrap();
    let d1 = dbx::derive(
        &[a.as_slice()],
        &b,
        &DeriveOptions {
            name: "Levels/ONS_MP_002/A.dbx",
            bases: vec![BaseRef::Source("S1".into(), "Levels/MP_002/A.dbx".into())],
            linux: false,
        },
    )
    .unwrap();
    let d2 = dbx::derive(
        &[b.as_slice()],
        &c,
        &DeriveOptions {
            name: "Levels/ONS_MP_002/C.dbx",
            bases: vec![BaseRef::Staged("Levels/ONS_MP_002/A.dbx".into())],
            linux: false,
        },
    )
    .unwrap();
    // no source holds the partitions: both come out `made`, then become `dbx` ops
    let ix = frostbite_recipe::SourceIndex::default();
    let mut rec = frostbite_recipe::derive_copies(
        &refp,
        "ons",
        "levels/ons_mp_002/level-00.fbrb",
        &ix,
        xenolith_recipe::HashAlgo::Sha256,
        &|_: &str| "x".to_owned(),
    )
    .unwrap();
    rec.sources.push(Source {
        id: "S1".into(),
        kind: SourceKind::Stock,
        path: "level-00.fbrb".into(),
        hash: None,
    });
    for (e, (id, data)) in rec.entries.iter_mut().zip([("D1", &b), ("D2", &c)]) {
        assert_eq!(e.sha1, sha1_hex(data));
        e.op = Op::Ext {
            kind: "dbx".into(),
            arg: id.into(),
        };
    }
    for (id, delta) in [("D1", &d1), ("D2", &d2)] {
        rec.bodies.push(Body {
            id: id.into(),
            kind: "dbx".into(),
            lines: delta.lines.clone(),
        });
    }
    let rec = Recipe::parse(&rec.to_text()).unwrap();
    let roots = Roots::new().with(SourceKind::Stock, &dir.join("stock"));
    let stage = dir.join("stage");
    let handler = DbxDelta;
    let handlers: [&dyn xenolith_recipe::OpHandler; 1] = [&handler];
    let mut o = Options::new("ons", 2, FileCheck::Require, &stage);
    o.handlers = &handlers;
    let root = dir.join("out");
    let out = rec.out_path(&root).unwrap();
    let got = assemble(
        &rec,
        &frostbite_recipe::Fbrb,
        &roots,
        &o,
        &mut HashMemo::default(),
        &root,
    )
    .unwrap();
    assert!(got.ok() && got.file_identical, "{:?}", got.failures);
    assert_eq!(fs::read(&out).unwrap(), want);
    let _ = fs::remove_dir_all(&dir);
}

/// A Linux-origin body derived from a small partition of numbers (the hardening tests edit it by hand).
fn linux_body() -> Vec<String> {
    let mut d = EditDbx::new();
    d.intern(b"");
    let p = d.new_node(b"partition", CONTAINER, &[(b"guid", b"P")], b"", vec![]);
    d.roots_mut().push(p);
    let f = d.new_node(b"field", NUMBERS, &[(b"name", b"V")], b"", numbers(&mut Rng(5), 4));
    d.children_mut(p).unwrap().push(f);
    let o = DeriveOptions {
        name: "Levels/MP_002/materials_linux.dbx",
        bases: vec![],
        linux: true,
    };
    let lines = dbx::derive(&[], &d.write().unwrap(), &o).unwrap().lines;
    assert!(dbx::values_only(&lines).is_empty());
    lines
}

#[test]
fn values_only_bodies_hold_at_most_max_body_values_in_all() {
    // the user's ruling on B2: the cap is per body (file), not per list - many short lists over it are refused
    let good = linux_body();
    let at = good.iter().position(|l| l.contains(" : #")).unwrap();
    let head = good[at].split(" : ").next().unwrap().to_owned();
    let mut bad = good.clone();
    for _ in 0..=dbx::MAX_BODY_VALUES / 8 {
        bad.insert(at + 1, format!("{head} : #4 1 2 3 4 5 6 7 8"));
    }
    let v = dbx::values_only(&bad);
    assert!(v.iter().any(|x| x.contains("per file")), "{v:?}");
    assert!(!v.iter().any(|x| x.contains("a list of")), "{v:?}");
    assert!(dbx::values_only(&good).is_empty());
}

#[test]
fn values_only_bodies_refuse_hex_blobs_and_long_or_binary_strings() {
    let good = linux_body();
    // S1: a `!` value is two bytes; a longer hex blob behind a single `!` is raw bytes
    let mut bad = good.clone();
    let at = bad.iter().position(|l| l.contains(" : #")).unwrap();
    let head = bad[at].split(" : ").next().unwrap().to_owned();
    bad[at] = format!("{head} : !6:{}", "AB".repeat(100_000));
    let v = dbx::values_only(&bad);
    assert!(v.iter().any(|x| x.contains("hex blob")), "{v:?}");
    assert!(dbx::apply(&[], &bad).unwrap_err().contains("values only"));
    // S2: a new string longer than MAX_STRING_BYTES, or holding control bytes, is not a value
    let strings_at = good.iter().position(|l| l.starts_with("strings ")).unwrap();
    for s in [
        format!("s {}", "x".repeat(dbx::MAX_STRING_BYTES + 1)),
        format!("s \"{}\"", "a b".repeat(200)),
        "s \"\\x01\\x02\"".to_owned(),
        "s \"\\xFF\"".to_owned(),
        format!("s u5 seed \"{}\"", "p".repeat(dbx::MAX_STRING_BYTES)),
    ] {
        let mut bad = good.clone();
        bad.insert(strings_at + 1, s.clone());
        let v = dbx::values_only(&bad);
        assert_eq!(v.len(), 1, "{s}: {v:?}");
        assert!(dbx::apply(&[], &bad).unwrap_err().contains("values only"), "{s}");
    }
    // a string at the bound is still a value
    let mut ok = good.clone();
    ok.insert(strings_at + 1, format!("s {}", "x".repeat(dbx::MAX_STRING_BYTES)));
    assert!(dbx::values_only(&ok).is_empty());
    // the same long string outside a Linux body is not checked by values_only (bodies of other origin hold strings)
    let plain: Vec<String> = bad_without_origin(&good, strings_at);
    assert!(dbx::apply(&[], &plain).is_ok());
}

fn bad_without_origin(good: &[String], strings_at: usize) -> Vec<String> {
    let mut v: Vec<String> = good.iter().filter(|l| *l != "origin linux").cloned().collect();
    // the long string is not used by the tree: the table grows and the partition still writes
    v.insert(strings_at, format!("s {}", "x".repeat(dbx::MAX_STRING_BYTES + 1)));
    v
}

#[test]
fn a_string_pad_past_the_limit_is_refused_not_allocated() {
    let mut body = linux_body();
    let at = body.iter().position(|l| l == "strings fresh").unwrap();
    body[at] = "strings fresh pad 4294967295".into();
    let e = dbx::apply(&[], &body).unwrap_err();
    assert!(e.contains("a pad of") && e.contains(&dbx::MAX_PAD.to_string()), "{e}");
    body[at] = format!("strings fresh pad {}", dbx::MAX_PAD + 1);
    assert!(dbx::apply(&[], &body).unwrap_err().contains("a pad of"));
}

#[test]
fn a_body_nested_past_the_depth_limit_is_refused_without_overflowing_the_stack() {
    // thousands of containers, each one space deeper: refused at MAX_DEPTH, before the recursion goes on
    let mut lines: Vec<String> = vec!["base new".into(), "strings fresh".into(), "s a".into(), "tree".into()];
    for i in 0..3_000 {
        lines.push(format!("{}+a", " ".repeat(i)));
    }
    let e = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || dbx::apply(&[], &lines).unwrap_err())
        .unwrap()
        .join()
        .unwrap();
    assert!(e.contains("nested more than"), "{e}");
}

#[test]
fn header_lines_out_of_order_or_repeated_are_refused() {
    let good = linux_body();
    let strings_at = good.iter().position(|l| l.starts_with("strings ")).unwrap();
    let mut twice = good.clone();
    twice.insert(1, "origin linux".into());
    let mut late = good.clone();
    late.insert(strings_at + 1, "w8 24".into());
    let mut swapped = good.clone();
    swapped.insert(1, "head 0".into());
    swapped.insert(1, "tail 00".into());
    for (bad, what) in [(twice, "twice"), (late, "late"), (swapped, "swapped")] {
        let e = dbx::apply(&[], &bad).unwrap_err();
        assert!(e.contains("out of order or repeated"), "{what}: {e}");
    }
}

#[test]
fn a_base_declaring_more_strings_than_it_can_hold_is_refused() {
    let mut a = partition(&mut Rng(9));
    // the string count (offset 20) far past what the file can hold
    a[20..24].copy_from_slice(&0x4000_0000u32.to_be_bytes());
    let lines: Vec<String> = vec!["base S1:a.dbx".into(), "strings asis".into(), "tree".into()];
    let e = dbx::apply(&[a.as_slice()], &lines).unwrap_err();
    assert!(e.contains("strings declared"), "{e}");
}

/// `good` with `n` unused new strings added at the end of its string table (the tree's indexes do not move).
fn with_strings(good: &[String], n: usize) -> Vec<String> {
    let at = good.iter().position(|l| l == "tree").unwrap();
    let mut v = good.to_vec();
    for k in 0..n {
        v.insert(at, format!("s pad{k}"));
    }
    v
}

#[test]
fn the_body_cap_counts_new_strings_and_written_heads() {
    // round ONS-FIX-2 (review finding S1, the user's ruling): everything taken from the Linux file counts - values,
    // new strings, written element heads - at most MAX_BODY_VALUES; 256 accepted, 257 refused
    let good = linux_body();
    let c0 = dbx::body_count(&good);
    assert!(c0 > 0 && c0 < dbx::MAX_BODY_VALUES);
    let ok = with_strings(&good, dbx::MAX_BODY_VALUES - c0);
    assert_eq!(dbx::body_count(&ok), dbx::MAX_BODY_VALUES);
    assert!(dbx::values_only(&ok).is_empty(), "{:?}", dbx::values_only(&ok));
    assert!(dbx::apply(&[], &ok).is_ok());
    let over = with_strings(&good, dbx::MAX_BODY_VALUES - c0 + 1);
    assert_eq!(dbx::body_count(&over), dbx::MAX_BODY_VALUES + 1);
    let v = dbx::values_only(&over);
    assert!(v.iter().any(|x| x.contains("per file")), "{v:?}");
    assert!(dbx::apply(&[], &over).unwrap_err().contains("values only"));
    // 257 new strings and no value at all
    let strings_only: Vec<String> = ["base new", "origin linux", "strings fresh"]
        .iter()
        .map(|s| (*s).to_owned())
        .chain((0..=dbx::MAX_BODY_VALUES).map(|k| format!("s n{k}")))
        .chain(std::iter::once("tree".to_owned()))
        .collect();
    assert_eq!(dbx::body_count(&strings_only), dbx::MAX_BODY_VALUES + 1);
    assert!(!dbx::values_only(&strings_only).is_empty());
    // written heads count, kept heads count, copies do not
    let heads = |n: usize, line: &str| -> Vec<String> {
        let mut v: Vec<String> = ["base S1:a.dbx", "strings asis", "tree"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        v.extend((0..n).map(|_| line.to_owned()));
        v
    };
    assert_eq!(dbx::body_count(&heads(10, " +instance guid=G type=T")), 10);
    assert_eq!(dbx::body_count(&heads(10, " ~3 instance guid=G type=T")), 10);
    assert_eq!(dbx::body_count(&heads(10, " +field name=V : #4 1 2 3")), 40);
    assert_eq!(dbx::body_count(&heads(10, " =0..99")), 0);
    let mut hdr = heads(0, "");
    hdr.insert(1, "w8 24".into());
    hdr.insert(2, "head 7".into());
    hdr.insert(3, "s =0..5".into());
    assert_eq!(dbx::body_count(&hdr), 2);
}

#[test]
fn bodies_over_the_cap_need_proven_bases() {
    // round ONS-FIX-2 (review finding S2): the derive's cap check, whatever the body's marking
    let mut v: Vec<String> = ["base S1:a.dbx", "strings fresh", "s a", "tree"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    v.extend((0..200).map(|_| " +a : 1".to_owned()));
    let proven = |b: &BaseRef| matches!(b, BaseRef::Source(s, _) if s == "S1");
    assert!(dbx::check_cap(&v, &proven).is_ok());
    assert!(dbx::check_cap(&v, &|_| false).unwrap_err().contains("not all proven"));
    let mut new = v.clone();
    new[0] = "base new".into();
    assert!(dbx::check_cap(&new, &|_| true).unwrap_err().contains("not all proven"));
    let mut two = v.clone();
    two.insert(1, "also X1:b.dbx".into());
    assert!(dbx::check_cap(&two, &proven).is_err());
    let mut linux = v.clone();
    linux.insert(1, "origin linux".into());
    assert!(dbx::check_cap(&linux, &|_| true).unwrap_err().contains("values only"));
    // under the cap: no proof needed
    let small: Vec<String> = new.iter().take(10).cloned().collect();
    assert!(dbx::check_cap(&small, &|_| false).is_ok());
}

/// A base of one 4 MB number list and one 1 MB string (string 1 of the table): large elements a body names many times.
fn big_base() -> Vec<u8> {
    let mut d = EditDbx::new();
    d.intern(b"");
    d.intern("y".repeat(1 << 20).as_bytes());
    let p = d.new_node(b"partition", CONTAINER, &[(b"guid", b"G")], b"", vec![]);
    d.roots_mut().push(p);
    let count = 1u32 << 20;
    let mut raw = varint_bytes(count);
    raw.extend(varint_bytes(4));
    raw.resize(raw.len() + 4 * count as usize, 7);
    let f = d.new_node(b"field", NUMBERS, &[(b"name", b"F")], b"", raw);
    d.children_mut(p).unwrap().push(f);
    d.write().unwrap()
}

#[test]
fn copy_runs_are_bounded() {
    // round ONS-FIX-2 (review findings S4, R3-S1): a body repeating `=a..z` (elements) or `s =a..z` (strings) is
    // charged the bytes it copies, before copying, so a large element named many times is refused before memory fills
    let a = big_base();
    let ok = dbx::derive(
        &[a.as_slice()],
        &a,
        &opts(&BaseRef::Source("S1".into(), "a.dbx".into())),
    )
    .unwrap();
    assert_eq!(dbx::apply(&[a.as_slice()], &ok.lines).unwrap(), a);
    // 65,540 copies of the 4 MB partition (about 260 GB) are refused after a few, by bytes, not by count
    let mut bad = ok.lines.clone();
    bad.extend((0..65_540).map(|_| "=0".to_owned()));
    let t = std::time::Instant::now();
    let e = dbx::apply(&[a.as_slice()], &bad).unwrap_err();
    // the byte budget or the memory budget (round ONS-FIX-4, R4-N1), whichever runs out first
    assert!(e.contains("budget of bytes") || e.contains("memory budget"), "{e}");
    assert!(t.elapsed().as_secs() < 30);
    // the entry's declared size bounds the copies too: one copy fits, a second is refused
    let mut two = ok.lines.clone();
    two.push("=0".into());
    let size = Some(a.len() as u64);
    assert!(dbx::apply_limited(&[a.as_slice()], &ok.lines, size).is_ok());
    let e = dbx::apply_limited(&[a.as_slice()], &two, size).unwrap_err();
    assert!(e.contains("budget of bytes"), "{e}");
    // string runs: 65,540 copies of the 1 MB string are refused by their bytes
    let fresh: Vec<String> = ["base S1:a.dbx", "strings fresh"]
        .iter()
        .map(|s| (*s).to_owned())
        .chain((0..65_540).map(|_| "s =1".to_owned()))
        .chain(std::iter::once("tree".to_owned()))
        .collect();
    let e = dbx::apply(&[a.as_slice()], &fresh).unwrap_err();
    assert!(e.contains("budget of bytes"), "{e}");
    // runs backwards are refused, not read as empty: strings and elements (review finding R3-N3)
    let back: Vec<String> = ["base S1:a.dbx", "strings fresh", "s =3..1", "tree"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    assert!(dbx::apply(&[a.as_slice()], &back).unwrap_err().contains("a bad run"));
    let mut tree_back = ok.lines.clone();
    tree_back.push("=5..3".into());
    assert!(
        dbx::apply(&[a.as_slice()], &tree_back)
            .unwrap_err()
            .contains("a bad run")
    );
}

#[test]
fn unmarked_bodies_are_charged_their_bytes() {
    // review finding R3-S3: a tail, a `!!` value or a long string in a body that is not marked Linux-origin is
    // charged per four bytes, so `base new` with 4 KiB of tail is over the cap and refused
    let a = partition(&mut Rng(9));
    let good = dbx::derive(&[], &a, &opts(&BaseRef::New)).unwrap().lines;
    let base = dbx::byte_count(&good);
    assert_eq!(base, dbx::body_count(&good));
    assert!(dbx::check_cap(&good, &|_| false).is_ok() || base > dbx::MAX_BODY_VALUES);
    let at = good.iter().position(|l| l.starts_with("strings")).unwrap();
    let mut tail = good.clone();
    tail.insert(at, format!("tail {}", "ab".repeat(4096)));
    assert_eq!(dbx::byte_count(&tail), base + 1024);
    // past the cap whatever the bases since round ONS-FIX-4 (R4-S3): 1,023 units of raw bytes alone
    assert!(
        dbx::check_cap(&tail, &|_| false)
            .unwrap_err()
            .contains("whatever its bases")
    );
    // 1,000 bytes of tail: under the raw-byte cap, but the count is over it and the bases are not proven
    let mut some = good.clone();
    some.insert(at, format!("tail {}", "ab".repeat(1000)));
    if dbx::byte_count(&some) > dbx::MAX_BODY_VALUES {
        assert!(
            dbx::check_cap(&some, &|_| false)
                .unwrap_err()
                .contains("not all proven")
        );
    }
    // a long new string: 2,000 bytes are 500 instead of 1
    let mut long = good.clone();
    let tree = long.iter().position(|l| l == "tree").unwrap();
    long.insert(tree, format!("s {}", "x".repeat(2000)));
    assert_eq!(dbx::byte_count(&long), base + 500);
    assert_eq!(dbx::body_count(&long), base + 1);
    // a `!!` value of 64 bytes is 16
    let raw = vec![
        "base new".to_owned(),
        "strings fresh".to_owned(),
        "s a".to_owned(),
        "tree".to_owned(),
        format!("+a : !!6:{}", "00".repeat(64)),
    ];
    assert_eq!(dbx::byte_count(&raw), dbx::body_count(&raw) + 15);
}

#[test]
fn raw_bytes_are_capped_on_proven_bases_too() {
    // review finding R4-S3: the bytes only the byte rules see (a tail, `!!` values, long strings) are capped whatever
    // the body's bases; the count of everything else on proven bases is left to the provenance check
    let a = partition(&mut Rng(9));
    let good = dbx::derive(
        &[a.as_slice()],
        &a,
        &opts(&BaseRef::Source("S1".into(), "a.dbx".into())),
    )
    .unwrap()
    .lines;
    assert!(dbx::check_cap(&good, &|_| true).is_ok());
    let at = good.iter().position(|l| l.starts_with("strings")).unwrap();
    // 4 KiB of tail: 1,023 units past the count, refused on proven bases
    let mut tail = good.clone();
    tail.insert(at, format!("tail {}", "ab".repeat(4096)));
    let e = dbx::check_cap(&tail, &|_| true).unwrap_err();
    assert!(e.contains("whatever its bases"), "{e}");
    // 400 bytes of tail: under the cap, kept
    let mut small = good.clone();
    small.insert(at, format!("tail {}", "ab".repeat(400)));
    assert!(dbx::check_cap(&small, &|_| true).is_ok());
    // a long new string on proven bases: refused the same way
    let mut long = good.clone();
    let tree = long.iter().position(|l| l == "tree").unwrap();
    long.insert(tree, format!("s {}", "x".repeat(4000)));
    if long.iter().any(|l| l == "strings fresh") {
        assert!(
            dbx::check_cap(&long, &|_| true)
                .unwrap_err()
                .contains("whatever its bases")
        );
    }
}

#[test]
fn copies_are_charged_their_memory() {
    // review finding R4-N1: each copied element is charged the memory it is built in (NODE_BYTES beside its bytes),
    // so runs of small elements are refused long before their bytes reach the byte budget
    let mut d = EditDbx::new();
    d.intern(b"");
    let p = d.new_node(b"partition", CONTAINER, &[(b"guid", b"G")], b"", vec![]);
    d.roots_mut().push(p);
    for _ in 0..1000 {
        let e = d.new_node(b"e", CONTAINER, &[], b"", vec![]);
        d.children_mut(p).unwrap().push(e);
    }
    let a = d.write().unwrap();
    let ok = dbx::derive(
        &[a.as_slice()],
        &a,
        &opts(&BaseRef::Source("S1".into(), "a.dbx".into())),
    )
    .unwrap();
    assert_eq!(dbx::apply(&[a.as_slice()], &ok.lines).unwrap(), a);
    // a few copies of the partition fit
    let mut few = ok.lines.clone();
    few.extend((0..2).map(|_| "=0".to_owned()));
    assert!(dbx::apply(&[a.as_slice()], &few).is_ok());
    // 40 copies (about 80 KB of output, under the byte budget of 4 times the base plus 1 MiB) take more memory than
    // 4 times the base's elements plus 1 MiB
    let mut many = ok.lines.clone();
    many.extend((0..40).map(|_| "=0".to_owned()));
    let e = dbx::apply(&[a.as_slice()], &many).unwrap_err();
    assert!(e.contains("memory budget"), "{e}");
    const { assert!(dbx::NODE_BYTES >= 64) };
}
