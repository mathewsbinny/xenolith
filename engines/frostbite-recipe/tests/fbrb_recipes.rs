//! `FbRB` recipes on a synthetic corpus (no EA data): derive -> text -> assemble byte for byte, in format 1 and 2,
//! zipped and DICE's stored on-demand layout; the refusals.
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
use std::path::{Path, PathBuf};

use frostbite_core::fbrb;
use frostbite_recipe::{Fbrb, SourceIndex, derive_copies, ondemand_layout, parse_layout};
use xenolith_recipe::{
    FileCheck, HashAlgo, HashMemo, Op, Options, Outcome, Recipe, Roots, SourceKind, assemble, made_path, sha1_hex,
};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fbrb-recipe-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn group(name: &str) -> String {
    if name.to_ascii_lowercase().starts_with("sound/") {
        "vo"
    } else {
        "objects"
    }
    .to_owned()
}

struct Corpus {
    dir: PathBuf,
    stock: PathBuf,
    ported: PathBuf,
    made: PathBuf,
    reference: PathBuf,
    want: Vec<u8>,
}

/// 3 "stock" bundles (zipped, stored gap64, an unrelated one), 1 "ported" bundle, and a reference bundle built of
/// copies, a renamed copy, a made entry and a marker, packed as the packer writes it.
fn corpus(name: &str) -> Corpus {
    let dir = temp(name);
    let stock = dir.join("stock");
    let ported = dir.join("ported");
    let made = dir.join("made");
    fs::create_dir_all(stock.join("Package/levels/mp_002")).unwrap();
    fs::create_dir_all(stock.join("Dist/win32/levels/mp_002")).unwrap();
    fs::create_dir_all(ported.join("dist/xenon")).unwrap();
    let big: Vec<u8> = (0..300_000u32)
        .flat_map(|i| (i.wrapping_mul(2_654_435_761)).to_le_bytes())
        .collect();
    fs::write(
        stock.join("Package/levels/mp_002/level-00.fbrb"),
        fbrb::build(
            &[
                ("Levels/MP_002/MP_002.dbx", "<non-resource>", b"partition bytes"),
                ("Levels/MP_002/big.res", "ITexture", &big),
                ("Shared/empty.res", "ITexture", b""),
            ],
            true,
        ),
    )
    .unwrap();
    fs::write(
        stock.join("Dist/win32/levels/mp_002/level-00.fbrb"),
        // as the packer writes a stored bundle (fbrb::build's header member is another deflater's)
        fbrb::Bundle::parse(&fbrb::build(
            &[("Dist/one.dbx", "<non-resource>", b"dist bytes")],
            false,
        ))
        .unwrap()
        .to_bytes()
        .unwrap(),
    )
    .unwrap();
    fs::write(
        stock.join("Package/unrelated.fbrb"),
        fbrb::build(
            &[("Levels/MP_002/MP_002.dbx", "<non-resource>", b"partition bytes")],
            true,
        ),
    )
    .unwrap();
    fs::write(
        ported.join("dist/xenon/levels-00.fbrb"),
        fbrb::build(&[("Xbox/Name.res", "Mesh", b"ported mesh bytes")], true),
    )
    .unwrap();
    let reference = fbrb::build(
        &[
            ("Levels/MP_002/big.res", "ITexture", &big),
            ("Sound/VO/EN/new.res", "Wave", b"made by a producer"),
            ("Objects/mesh.res", "Mesh", b"ported mesh bytes"),
            ("Gone", fbrb::DELETED, b""),
            ("levels/mp_002/mp_002.dbx", "<non-resource>", b"partition bytes"),
            ("Dist/one.dbx", "<non-resource>", b"dist bytes"),
            ("Shared/empty.res", "ITexture", b""),
        ],
        true,
    );
    // the reference as the packer writes it (fbrb::build's gzip member is another deflater's)
    let want = fbrb::Bundle::parse(&reference).unwrap().to_bytes().unwrap();
    let refp = dir.join("reference.fbrb");
    fs::write(&refp, &want).unwrap();
    let p = made_path(&made, &sha1_hex(b"made by a producer"));
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, b"made by a producer").unwrap();
    Corpus {
        dir,
        stock,
        ported,
        made,
        reference: refp,
        want,
    }
}

impl Corpus {
    fn index(&self) -> SourceIndex {
        let mut ix = SourceIndex::default();
        let mut rep = Vec::new();
        ix.add_tree(&self.stock, SourceKind::Stock, &mut rep);
        ix.add_tree(&self.ported, SourceKind::Ported, &mut rep);
        assert!(rep.is_empty(), "{rep:?}");
        ix
    }

    /// Assembles `r` under `root` (format 1: the file reported, as BF1943's installer does; format 2: required).
    fn assemble(&self, r: &Recipe, root: &Path) -> Outcome {
        let roots = Roots::new()
            .with(SourceKind::Stock, &self.stock)
            .with(SourceKind::Ported, &self.ported);
        let stage = self.dir.join("stage");
        let check = if r.version >= 2 {
            FileCheck::Require
        } else {
            FileCheck::Report
        };
        let mut opts = Options::new(&r.family, r.version, check, &stage);
        opts.made = Some(&self.made);
        assemble(r, &Fbrb, &roots, &opts, &mut HashMemo::default(), root).unwrap()
    }
}

#[test]
fn derive_then_assemble_is_byte_identical_in_both_formats() {
    let c = corpus("both");
    let ix = c.index();
    for algo in [HashAlgo::Sha1, HashAlgo::Sha256] {
        let family = if algo == HashAlgo::Sha1 { "bf1943" } else { "ons" };
        let r = derive_copies(&c.reference, family, "levels/x/level-00.fbrb", &ix, algo, &group).unwrap();
        // the big entry's bundle supplies most entries: it is source 0, the stock bundle with the same partition loses
        assert_eq!(r.sources[0].path, "Package/levels/mp_002/level-00.fbrb");
        assert!(r.sources.iter().all(|s| s.path != "Package/unrelated.fbrb"));
        assert_eq!(r.entries[1].op, Op::Made { group: "vo".into() });
        assert!(matches!(&r.entries[2].op, Op::Copy { name: Some(n), .. } if n == "Xbox/Name.res"));
        assert_eq!(r.entries[3].op, Op::Deleted);
        let text = if algo == HashAlgo::Sha1 {
            r.to_v1_text().unwrap()
        } else {
            r.to_text()
        };
        let r = Recipe::parse(&text).unwrap();
        let root = c.dir.join(format!("out-{}", algo.name()));
        let out = r.out_path(&root).unwrap();
        let o = c.assemble(&r, &root);
        assert!(o.ok(), "{:?}", o.failures);
        assert!(o.file_identical);
        assert_eq!(fs::read(&out).unwrap(), c.want);
        assert_eq!(o.staged.get("copy stock"), Some(&4));
        assert_eq!(o.staged.get("copy ported"), Some(&1));
        assert_eq!(o.staged.get("made"), Some(&1));
        // twice: the same bytes (determinism)
        let o = c.assemble(&r, &root);
        assert!(o.ok());
        assert_eq!(fs::read(&out).unwrap(), c.want);
    }
    let _ = fs::remove_dir_all(&c.dir);
}

#[test]
fn a_changed_source_entry_is_named_and_nothing_is_written() {
    let c = corpus("changed");
    let r = derive_copies(
        &c.reference,
        "ons",
        "levels/x/level-00.fbrb",
        &c.index(),
        HashAlgo::Sha256,
        &group,
    )
    .unwrap();
    fs::write(
        c.ported.join("dist/xenon/levels-00.fbrb"),
        fbrb::build(&[("Xbox/Name.res", "Mesh", b"ported mesh bytez")], true),
    )
    .unwrap();
    let root = c.dir.join("out");
    let out = r.out_path(&root).unwrap();
    let o = c.assemble(&r, &root);
    assert!(!o.written && !out.exists());
    assert_eq!(o.failures.len(), 1);
    assert_eq!(o.failures[0].entry, "Objects/mesh.res");
    assert_eq!(o.failures[0].source.as_deref(), Some(r.sources[1].id.as_str()));
    let _ = fs::remove_dir_all(&c.dir);
}

#[test]
fn a_truncated_source_bundle_is_an_error() {
    let c = corpus("trunc");
    let r = derive_copies(
        &c.reference,
        "ons",
        "levels/x/level-00.fbrb",
        &c.index(),
        HashAlgo::Sha256,
        &group,
    )
    .unwrap();
    let p = c.stock.join("Package/levels/mp_002/level-00.fbrb");
    let raw = fs::read(&p).unwrap();
    fs::write(&p, &raw[..raw.len() / 2]).unwrap();
    let roots = Roots::new()
        .with(SourceKind::Stock, &c.stock)
        .with(SourceKind::Ported, &c.ported);
    let stage = c.dir.join("stage");
    let mut opts = Options::new("ons", 2, FileCheck::Require, &stage);
    opts.made = Some(&c.made);
    let root = c.dir.join("out");
    let out = r.out_path(&root).unwrap();
    let res = assemble(&r, &Fbrb, &roots, &opts, &mut HashMemo::default(), &root);
    assert!(res.is_err() || !res.unwrap().written);
    assert!(!out.exists() && !stage.exists());
    let _ = fs::remove_dir_all(&c.dir);
}

#[test]
fn an_ondemand_bundle_keeps_dices_stored_layout_and_a_zipped_one_is_refused() {
    let c = corpus("ondemand");
    let src = fbrb::build(
        &[
            ("a/one.res", "ITexture", &[7u8; 100]),
            ("a/two.res", "ITexture", &[9u8; 80]),
        ],
        true,
    );
    fs::create_dir_all(c.stock.join("Package/async")).unwrap();
    fs::write(c.stock.join("Package/async/od.fbrb"), &src).unwrap();
    let text = format!(
        "# bf1943-recipe 1\ntarget async/ondemand_awards-00.fbrb\nfile 00 0\nlayout zipped=0 layout=align4096 hdr=4096 \
         plen=size2 size2=minus64\nsrc stock Package/async/od.fbrb\ne 0|{}|a/one.res|ITexture|00010000|36|100\n\
         e 0|{}|a/two.res|ITexture|00010000|16|80\n",
        sha1_hex(&[7u8; 100]),
        sha1_hex(&[9u8; 80])
    );
    let r = Recipe::parse(&text).unwrap();
    assert_eq!(parse_layout(&r.layout).unwrap(), ondemand_layout());
    let root = c.dir.join("od");
    let out = r.out_path(&root).unwrap();
    let o = c.assemble(&r, &root);
    assert!(o.written && o.failures.is_empty(), "{:?}", o.failures);
    let mut f = fs::File::open(&out).unwrap();
    let h = fbrb::read_header(&mut f).unwrap();
    assert!(!h.zipped);
    assert_eq!(h.payload_start % 4096, 0);
    assert!(h.entries.iter().all(|e| e.offset % 4096 == 0 && e.size2 + 64 == e.size));
    let zipped = Recipe::parse(&text.replace(
        "layout zipped=0 layout=align4096 hdr=4096 plen=size2 size2=minus64",
        "layout zipped=1",
    ))
    .unwrap();
    let roots = Roots::new().with(SourceKind::Stock, &c.stock);
    let stage = c.dir.join("stage");
    let opts = Options::new("bf1943", 1, FileCheck::Report, &stage);
    let zipped_root = c.dir.join("od2");
    let out2 = zipped.out_path(&zipped_root).unwrap();
    let e = assemble(&zipped, &Fbrb, &roots, &opts, &mut HashMemo::default(), &zipped_root).unwrap_err();
    assert!(e.contains("on-demand"), "{e}");
    assert!(!out2.exists());
    let _ = fs::remove_dir_all(&c.dir);
}

#[test]
fn a_format2_recipe_with_source_hashes_and_a_stored_gap64_target() {
    let c = corpus("v2");
    // a stored target in the Dist bundle's own layout
    let refp = c.stock.join("Dist/win32/levels/mp_002/level-00.fbrb");
    let ix = c.index();
    let mut r = derive_copies(
        &refp,
        "ons",
        "dist/levels/x/level-00.fbrb",
        &ix,
        HashAlgo::Sha256,
        &group,
    )
    .unwrap();
    for s in &mut r.sources {
        s.id = format!("S{}", s.id);
        s.hash = Some(
            xenolith_recipe::hash::file_digest(&c.stock.join(&s.path), HashAlgo::Sha256)
                .unwrap()
                .0,
        );
    }
    r.set = Some("onslaught-r0".into());
    r.needs.push(xenolith_recipe::Need {
        stage: "fbrb.container".into(),
        version: 1,
    });
    let r = Recipe::parse(&r.to_text()).unwrap();
    assert!(
        r.to_text()
            .contains("src S0 stock Dist/win32/levels/mp_002/level-00.fbrb sha256:")
    );
    let root = c.dir.join("dist");
    let out = r.out_path(&root).unwrap();
    let o = c.assemble(&r, &root);
    assert!(o.ok() && o.file_identical, "{:?}", o.failures);
    assert_eq!(fs::read(&out).unwrap(), fs::read(&refp).unwrap());
    assert_eq!(o.sources_hashed, 1);
    let _ = fs::remove_dir_all(&c.dir);
}

/// `RECIPE_V1_DIR` (bfo's `assets/bf1943/recipes`): every format-1 recipe parses and is written back byte for byte,
/// and survives format 2 and back. Skipped without the variable.
#[test]
fn bf1943_v1_recipes_read_and_write_back_when_given() {
    let Some(dir) = std::env::var_os("RECIPE_V1_DIR") else {
        eprintln!("skipped: no inputs (RECIPE_V1_DIR)");
        return;
    };
    let mut n = 0;
    let mut entries = 0;
    for e in fs::read_dir(dir).unwrap().flatten() {
        // one of BF1943's recipes ships gzip-compressed (`levels__ww2_common__level-00.fbrb.recipe.gz`)
        let r = xenolith_recipe::read_file(&e.path()).unwrap();
        let v1 = r.to_v1_text().unwrap();
        if let Ok(text) = fs::read_to_string(e.path()) {
            assert_eq!(v1, text, "{}", e.path().display());
        }
        assert_eq!(Recipe::parse(&v1).unwrap(), r);
        let back = Recipe::parse(&r.to_text()).unwrap();
        assert_eq!((back.entries.len(), &back.sources), (r.entries.len(), &r.sources));
        xenolith_recipe::Container::check(&Fbrb, &r).unwrap();
        n += 1;
        entries += r.entries.len();
    }
    eprintln!("{n} recipes, {entries} entries");
    assert!(n > 0);
}

#[test]
fn a_layout_header_alignment_past_the_limit_is_refused() {
    for bad in ["hdr=2147483647", "hdr=0", "hdr=-4096", "hdr=8192"] {
        let e = parse_layout(&format!("zipped=0 layout=align4096 {bad}")).unwrap_err();
        assert!(e.contains("hdr="), "{bad}: {e}");
    }
    assert_eq!(parse_layout("zipped=0 hdr=4096").unwrap().header_align, 4096);
    assert_eq!(parse_layout("zipped=0 hdr=1").unwrap().header_align, 1);
}

#[test]
fn a_format1_recipe_cannot_lower_the_callers_file_check() {
    let c = corpus("v1check");
    let ix = c.index();
    let r = derive_copies(
        &c.reference,
        "bf1943",
        "levels/x/level-00.fbrb",
        &ix,
        HashAlgo::Sha1,
        &group,
    )
    .unwrap();
    let mut r = Recipe::parse(&r.to_v1_text().unwrap()).unwrap();
    assert_eq!(r.version, 1);
    r.file = xenolith_recipe::Digest::new(HashAlgo::Sha1, &"0".repeat(40));
    let roots = Roots::new()
        .with(SourceKind::Stock, &c.stock)
        .with(SourceKind::Ported, &c.ported);
    let stage = c.dir.join("stage");
    let root = c.dir.join("out");
    // the caller requires the file: a format-1 file is held to it like any other
    let mut opts = Options::new("bf1943", 1, FileCheck::Require, &stage);
    opts.made = Some(&c.made);
    let o = assemble(&r, &Fbrb, &roots, &opts, &mut HashMemo::default(), &root).unwrap();
    assert!(!o.written && !o.ok() && !r.out_path(&root).unwrap().exists());
    assert_eq!(o.failures[0].op, "file");
    // an installer of format-2 recipes refuses it outright, and so does one of another family
    for (family, min) in [("bf1943", 2), ("ons", 1)] {
        let mut opts = Options::new(family, min, FileCheck::Require, &stage);
        opts.made = Some(&c.made);
        assert!(assemble(&r, &Fbrb, &roots, &opts, &mut HashMemo::default(), &root).is_err());
    }
    let _ = fs::remove_dir_all(&c.dir);
}
