//! Round ONS-FIX-2 (review finding N4): malformed `shdb`, `apt`, `conv` and `dbx` bodies run through `assemble` with
//! a `FileCheck::Require` recipe are refused by name, in the assembler's step 1, before any source is read (none of
//! the recipe's sources exists). No EA data.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, missing_docs)]

use frostbite_recipe::dbx::DbxDelta;
use frostbite_recipe::{Fbrb, layout_text};
use xenolith_port_bfbc2_console::ons_ops::{AptOp, ConvOp};
use xenolith_port_bfbc2_console::ons_shdb::ShdbOp;
use xenolith_recipe::text::{Body, Digest, Entry, HashAlgo, Op, Recipe, Source, SourceKind};
use xenolith_recipe::{FileCheck, HashMemo, OpHandler, Options, Roots, assemble};

fn lines(s: &[&str]) -> Vec<String> {
    s.iter().map(|x| (*x).to_owned()).collect()
}

type Case = (&'static str, &'static str, Vec<String>, &'static str);

/// The malformed bodies: kind, body id, lines, and the words its refusal must hold.
fn cases() -> Vec<Case> {
    let timer = "steps ingame-00 Menu/hudlayer_shared.res";
    let shdb = |extra: &[&str]| {
        let mut v = lines(&["dx 9", "head 1 0", "pool b db S1:a.res"]);
        v.extend(lines(extra));
        v
    };
    let mut too_many = lines(&["dx 9", "head 1 0", "pool p0 db S1:a.res"]);
    for k in 1..=xenolith_port_bfbc2_console::ons_shdb::MAX_POOLS {
        too_many.push(format!("pool p{k} db S1:a.res"));
    }
    vec![
        ("shdb", "H1", shdb(&["pool x nope b"]), "unknown kind"),
        ("shdb", "H2", shdb(&["pool x xlat m"]), "not made before it"),
        (
            "shdb",
            "H3",
            shdb(&["pool m merge b", "pool x xlat b"]),
            "base of more than one",
        ),
        ("shdb", "H4", too_many, "pools (at most"),
        ("shdb", "H5", shdb(&["params b.1+18446744073709551615"]), "past `usize`"),
        ("shdb", "H6", shdb(&["params b.0+1@18446744073709551615"]), "selector"),
        ("shdb", "H7", shdb(&["programs b.0+200000"]), "more than"),
        ("shdb", "H8", shdb(&["pool b db S1:b.res"]), "made twice"),
        (
            "apt",
            "A1",
            lines(&["base S1:m", "steps level-00 Nope/none.res"]),
            "patches no",
        ),
        ("apt", "A2", lines(&["base S1:m", timer]), "needs a `console`"),
        ("conv", "C1", lines(&["stage havok.550", "from S1"]), "no `classes`"),
        (
            "conv",
            "C2",
            lines(&["stage havok.550", "from S1", "classes S3"]),
            "not BFBC2Game.exe",
        ),
        (
            "conv",
            "C3",
            lines(&["stage havok.550", "stage markv.havok", "from S1", "classes S2"]),
            "`stage` lines",
        ),
        (
            "conv",
            "C4",
            lines(&["stage markv.nope", "src S1:a"]),
            "unknown conversion",
        ),
        (
            "conv",
            "C5",
            lines(&["stage markv.havok", "src S1:a", "exe S9"]),
            "no source `S9`",
        ),
        ("dbx", "D1", lines(&["base new", "tree"]), "`tree` before `strings`"),
    ]
}

#[test]
fn malformed_bodies_are_refused_before_any_source_is_read() {
    let file = Digest::new(HashAlgo::Sha256, &"0".repeat(64));
    let layout = layout_text(&frostbite_core::fbrb::Layout::default());
    let mut r = Recipe::new("ons", "levels/ons_mp_002/level-00.fbrb", file.clone(), 1, &layout);
    let src = |id: &str, path: &str| Source {
        id: id.into(),
        kind: SourceKind::Stock,
        path: path.into(),
        hash: Some(file.clone()),
    };
    r.sources = vec![
        src("S1", "Package/levels/mp_002/level-00.fbrb"),
        src("S2", "BFBC2Game.exe"),
        src("S3", "Package/notanexe.fbrb"),
    ];
    let cases = cases();
    for (k, (kind, id, body, _)) in cases.iter().enumerate() {
        r.bodies.push(Body {
            id: (*id).into(),
            kind: (*kind).into(),
            lines: body.clone(),
        });
        r.entries.push(Entry {
            op: Op::Ext {
                kind: (*kind).into(),
                arg: (*id).into(),
            },
            sha1: "0".repeat(40),
            name: format!("Levels/ONS_MP_002/e{k}.res"),
            meta: "Res|00000000|10|10".into(),
        });
    }
    let r = Recipe::parse(&r.to_text()).unwrap();
    let dir = std::env::temp_dir().join(format!("ons-ops-refused-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // the stock root does not exist: a read would fail as a missing source, not as the body
    let roots = Roots::new().with(SourceKind::Stock, &dir.join("no-stock"));
    let (shdb_h, apt_h, conv_h, dbx_h) = (ShdbOp, AptOp, ConvOp::default(), DbxDelta);
    let handlers: [&dyn OpHandler; 4] = [&shdb_h, &apt_h, &conv_h, &dbx_h];
    let stage = dir.join("stage");
    let mut opts = Options::new("ons", 2, FileCheck::Require, &stage);
    opts.handlers = &handlers;
    let out = dir.join("out");
    let o = assemble(&r, &Fbrb, &roots, &opts, &mut HashMemo::default(), &out).unwrap();
    assert!(!o.written && !out.exists());
    assert_eq!(o.failures.len(), cases.len(), "{:#?}", o.failures);
    for ((kind, id, _, want), f) in cases.iter().zip(&o.failures) {
        assert_eq!(f.op, *kind, "{id}");
        assert!(f.what.contains(want), "{id}: {}", f.what);
        assert!(!f.what.contains("missing"), "{id}: read before the check: {}", f.what);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
