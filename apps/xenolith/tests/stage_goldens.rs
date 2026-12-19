//! The stage golden ratchet (round ISK-1b, INSTALL-STEP-KEYS-0 §2.5 layer 1): each stage of `src/stages.rs` runs on
//! small synthetic fixtures (no game data), and the SHA-256 of what it writes is recorded with the stage's version in
//! `tests/data/stage_goldens.json`.
//!
//! - Every fixture runs twice and must give the same bytes: the determinism proof on synthetic input.
//! - A hash that differs while the stage's version did not fails ("stage X output changed: bump its version").
//! - `XENOLITH_UPDATE_GOLDENS=1` records new hashes, and only for stages whose version went up (or new fixtures); an
//!   output change under an unchanged version still fails.
//!
//! A fixture hashes only its own stage's output (an entry's converted bytes, not the bundle around it), so a change in
//! the bundle writer moves `fbrb.container`'s fixtures and not every stage's. A stage with no fixture yet says why in
//! the file (`no_fixture`); the source tripwire (`tests/stage_sources.rs`) still covers it.
#![cfg(feature = "frostbite")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::print_stdout,
    missing_docs
)]

#[allow(dead_code)]
#[path = "../src/stages.rs"]
mod stages;

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use x360_frostbite::bfbc1;
use x360_frostbite::bundle_port::{self, GameProfile, PortOptions, SourcePlatform};
use x360_frostbite::dbx::{self, DbxFile, Element};
use x360_frostbite::fbrb::{Bundle, BundleEntry};
use x360_frostbite::{shader_db, texture};
use x360_xenos_shader::{hlsl, xenos};

/// The stages no fixture covers yet, and why (the tripwire still covers their sources).
const NO_FIXTURE: &[(&str, &str)] = &[
    (
        "onslaught.world",
        "needs a reference level partition and a ported Xbox one; synthetic proof in ons_world's tests \
         (the_world_swap_takes_the_xbox_world_and_keeps_the_rest), retail determinism by the derive's second run",
    ),
    (
        "dbx.cutscene.bfbc1",
        "no cutscene-specific converter on this base yet (BC1-FIX-09 / 10b bring one)",
    ),
    (
        "mesh",
        "needs a console MeshData with its shader-database vertex layout; retail determinism run only",
    ),
    (
        "havok.550",
        "needs BFBC2Game.exe's class layouts and the Havok 5.5 template; retail determinism run only",
    ),
    ("granny", "needs a Granny 2 file; retail determinism run only"),
    (
        "wave",
        "needs XMA streams (x360-xma's own ratchet covers the decoder); retail determinism run only",
    ),
    (
        "streaming.xma",
        "needs XMA streams (x360-xma's own ratchet covers the decoder); 2.7 GB retail run not repeated",
    ),
    (
        "register-level",
        "needs a startup bundle with LevelDescription donors; retail determinism run only",
    ),
    (
        "shaders.bfbc1-level",
        "needs BFBC2 PC donor databases and d3dcompiler_47; retail determinism run only (xenos.hlsl's fixtures cover the translator)",
    ),
    ("apt.bigf", "needs an APT movie; retail determinism run only"),
];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct StageGolden {
    version: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    fixtures: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    no_fixture: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct GoldenFile {
    schema: u32,
    stages: BTreeMap<String, StageGolden>,
}

fn golden_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join("stage_goldens.json")
}

fn sha(b: &[u8]) -> String {
    xenolith_ledger::sha256::hex(b)
}

/// An entry list, hashed by name, type, flags and data (not by the bundle writer's layout).
fn entries_bytes(entries: &[BundleEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    for e in entries {
        for part in [e.name.as_bytes(), e.type_name.as_bytes()] {
            out.extend((part.len() as u64).to_le_bytes());
            out.extend(part);
        }
        out.extend(e.flags.to_le_bytes());
        out.extend((e.data.len() as u64).to_le_bytes());
        out.extend(&e.data);
    }
    out
}

/// Bytes in the pattern (i * 31 + 7) % 251, as the crates' own tests use.
fn pattern(n: usize, seed: usize) -> Vec<u8> {
    (0..n).map(|i| ((i * 31 + 7 + seed) % 251) as u8).collect()
}

// --- DBX partitions, written by the suite's writer -------------------------------------------------------------

fn partition(guid: &str, build: impl FnOnce(&mut DbxFile) -> Vec<Element>) -> Vec<u8> {
    let mut f = DbxFile::default();
    let kids = build(&mut f);
    let part = Element::container(&mut f, "partition", &[("guid", guid)], kids);
    f.roots.push(part);
    dbx::write(&f).unwrap()
}

fn inst(f: &mut DbxFile, guid: &str, ty: &str, kids: Vec<Element>) -> Element {
    Element::container(f, "instance", &[("guid", guid), ("type", ty)], kids)
}

fn field(f: &mut DbxFile, name: &str, value: &str) -> Element {
    Element::text(f, "field", &[("name", name)], value)
}

fn ref_field(f: &mut DbxFile, name: &str, r: &str) -> Element {
    Element::text(f, "field", &[("name", name), ("ref", r)], "")
}

/// BFBC1 schema rules at work: dropped instances, a renamed type, a wrapped array, an enum, a bone id, a ref.
fn bfbc1_partition() -> Vec<u8> {
    partition("11111111-2222-3333-4444-555555555555", |f| {
        let a = inst(f, "00000000-0000-0000-0000-000000000001", "Audio.ValueRef", Vec::new());
        let b = inst(
            f,
            "00000000-0000-0000-0000-000000000002",
            "GameSharedResources.LevelReferencedAssetsData",
            Vec::new(),
        );
        let kids = vec![
            field(f, "Mesh1p", "weapons/xm8/xm8_1p.xenonTexture"),
            field(f, "Action", "EIAFire"),
            Element::numbers(f, "field", &[("name", "BoneId")], 4, &12i32.to_be_bytes()),
            ref_field(f, "SoundParam", "00000000-0000-0000-0000-000000000001"),
        ];
        let c = inst(
            f,
            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
            "GameSharedResources.RegroupOrderEntityData",
            kids,
        );
        vec![a, b, c]
    })
}

/// A Frostbite 1.0 sound template without its wire table, with an event and a parameter.
fn sound_template_partition() -> Vec<u8> {
    partition("22222222-3333-4444-5555-666666666666", |f| {
        let play = vec![field(f, "Name", "Play")];
        let ev = inst(f, "00000000-0000-0000-0000-0000000000e1", "Audio.SoundGraphEvent", play);
        let volume = vec![field(f, "Name", "Volume")];
        let pa = inst(
            f,
            "00000000-0000-0000-0000-0000000000a1",
            "Audio.SoundGraphParameter",
            volume,
        );
        let kids = vec![
            field(f, "Name", "test_template"),
            ref_field(f, "Events", "00000000-0000-0000-0000-0000000000e1"),
            ref_field(f, "Parameters", "00000000-0000-0000-0000-0000000000a1"),
        ];
        let t = inst(f, "00000000-0000-0000-0000-0000000000f1", "Audio.SoundTemplate", kids);
        vec![ev, pa, t]
    })
}

// --- fixtures by stage -------------------------------------------------------------------------------------------

type Fixtures = Vec<(&'static str, Vec<u8>)>;
/// A stage's fixture builder.
type FixtureFn = fn() -> Fixtures;

fn fbrb_container() -> Fixtures {
    let mut b = Bundle::new(vec![
        BundleEntry::new("levels/test/a.dbx", "Dbx", bfbc1_partition()).with_flags(1),
        BundleEntry::new("levels/test/b.res", "ITexture", pattern(5000, 1)).with_flags(1),
        BundleEntry::new("levels/test/c.res", "MeshSet", pattern(77, 2)).with_flags(1),
        BundleEntry::marker("levels/test/gone.res"),
    ]);
    let stored = b.to_bytes_zipped(false).unwrap();
    let zipped = b.to_bytes_zipped(true).unwrap();
    // read back and written again: the writer's own output is a fixed point
    let again = Bundle::parse(&zipped).unwrap().to_bytes_zipped(true).unwrap();
    assert_eq!(zipped, again, "fbrb: write(parse(write(b))) == write(b)");
    b.entries.reverse();
    let reversed = b.to_bytes().unwrap();
    vec![("stored", stored), ("zipped", zipped), ("reversed", reversed)]
}

fn dbx_upgrade() -> Fixtures {
    let mut rules = bfbc1::DbxSchemaRules::bfbc1_to_fb15();
    rules.bone_id_map.insert(12, 42);
    let (out, rep) = bfbc1::upgrade_dbx_bytes(&bfbc1_partition(), &rules).unwrap();
    assert!(rep.changed(), "dbx.upgrade.bfbc1 fixture changes nothing");
    vec![("schema-rules", out)]
}

fn sound_template() -> Fixtures {
    let raw = sound_template_partition();
    let (out, _) = bfbc1::upgrade_dbx_bytes(&raw, &bfbc1::DbxSchemaRules::default()).unwrap();
    assert_ne!(out, raw, "sound.template fixture changes nothing");
    vec![("wires", out)]
}

fn sector_offsets() -> Fixtures {
    vec![
        (
            "sp01-infantry",
            bfbc1::build_sector_offsets_dbx("SP_01_GreenAcres", "Infantry", 0, 0),
        ),
        (
            "mpharbour-vehicle",
            bfbc1::build_sector_offsets_dbx("MP_Harbour_Day1", "Vehicle", -3, 7),
        ),
    ]
}

/// A Kynogon HPD v1 with one sector (one node, two 20-byte edges, a runtime mesh).
fn hpd_upgrade() -> Fixtures {
    let mut v1 = vec![0u8; 0x84];
    v1[0..4].copy_from_slice(&0x3FA6_6666u32.to_le_bytes());
    v1[4..8].copy_from_slice(&1u32.to_le_bytes());
    v1[0x7C..0x80].copy_from_slice(&36u32.to_le_bytes());
    v1[0x80..0x84].copy_from_slice(&20u32.to_le_bytes());
    let mut sec = Vec::new();
    sec.extend_from_slice(&1u32.to_le_bytes());
    sec.extend_from_slice(&2u32.to_le_bytes());
    sec.extend_from_slice(&[0xAA; 36]);
    for (a, b, c) in [(0x8000_0001u32, 0u32, 1u32), (0x8000_0002, 1, 0)] {
        sec.extend_from_slice(&a.to_le_bytes());
        sec.extend_from_slice(&b.to_le_bytes());
        sec.extend_from_slice(&c.to_le_bytes());
        sec.extend_from_slice(&[0u8; 8]);
    }
    sec.extend_from_slice(b"KynogonRuntimeMesh\0\0\x02\x00\x00\x00");
    let mut entry = [0u8; 48];
    entry[0..4].copy_from_slice(&42u32.to_le_bytes());
    entry[0x20..0x24].copy_from_slice(&(sec.len() as u32).to_le_bytes());
    v1.extend_from_slice(&entry);
    v1.extend_from_slice(&[0x00, 0x00, 0x80, 0x3F, 0, 0, 0, 0]);
    v1.extend_from_slice(&sec);
    let (v2, rep) = bfbc1::upgrade_kynogon_hpd(&v1).unwrap();
    assert_eq!((rep.sectors, rep.nodes, rep.edges), (1, 1, 2));
    vec![("v1-one-sector", v2)]
}

/// A BFBC1 256 x 256 compact heightfield, sloped so the quadtree has work to do.
fn terrain() -> Fixtures {
    let n: usize = 256;
    let hdr = bfbc1::FB10_EXT_HEIGHTFIELD_HEADER;
    let quad = (4 * x360_frostbite::terrain::quadtree_nodes(256)) as usize;
    let mut src = vec![0u8; hdr + 2 * n * n + quad];
    src[0x18..0x1C].copy_from_slice(&(n as u32).to_be_bytes());
    src[0x1C..0x20].copy_from_slice(&5u32.to_be_bytes());
    for i in 0..n * n {
        let h = ((i % n) * 3 + (i / n) * 5) as u16;
        src[hdr + 2 * i..hdr + 2 * i + 2].copy_from_slice(&h.to_be_bytes());
    }
    let (pc, _) = bfbc1::upgrade_heightfield(&src).unwrap();
    let pc128 = bfbc1::downsample_sub_heightfield_256_to_128(&pc).unwrap();
    vec![("heightfield-256", pc), ("heightfield-128", pc128)]
}

/// Console textures (header + tiled bytes) in several formats, as `texture`'s own tests build them.
fn texture_x360() -> Fixtures {
    let mut out = Vec::new();
    for (name, fmt, w, h, mips) in [
        ("dxt1-64", 0u32, 64usize, 64usize, 7usize),
        ("dxt5-32x16", 3, 32, 16, 6),
        ("a8r8g8b8-16x8", 5, 16, 8, 5),
        ("fmt10-6x3", 10, 6, 3, 2),
    ] {
        let (_, size) = texture::layout(w, h, mips, fmt, 1).unwrap();
        let mut b = Vec::new();
        for v in [3, 0, fmt, 3, w as u32, h as u32, 0, mips as u32] {
            b.extend(v.to_be_bytes());
        }
        b.extend([0u8; 60]);
        b.extend((0..=size).map(|i| ((i * 31 + 7) % 251) as u8));
        out.push((name, texture::convert(&b).unwrap()));
    }
    out
}

fn dxbc(stage_type: u32, with_debug: bool) -> Vec<u8> {
    let mut shdr = Vec::new();
    shdr.extend_from_slice(&((stage_type << 16) | 0x0040).to_le_bytes());
    shdr.extend_from_slice(&2u32.to_le_bytes());
    let mut chunks = vec![shader_db::DxbcChunk {
        fourcc: *b"SHDR",
        data: shdr,
    }];
    if with_debug {
        chunks.push(shader_db::DxbcChunk {
            fourcc: *b"SPDB",
            data: vec![0xAB; 48],
        });
    }
    shader_db::DxbcContainer {
        version: 1,
        digest: [0; 16],
        chunks,
    }
    .to_bytes()
    .unwrap()
}

/// A length-prefixed shader database with a vertex and a pixel shader carrying debug chunks.
fn shaderdb_strip() -> Fixtures {
    let (vs, ps) = (dxbc(1, true), dxbc(0, true));
    let mut db = b"FSD0".to_vec();
    for s in [&vs, &ps] {
        db.extend_from_slice(&(s.len() as u32).to_le_bytes());
        db.extend_from_slice(s);
    }
    db.extend_from_slice(b"TAIL");
    let opts = shader_db::RepackOptions {
        strip_debug: true,
        replacements: BTreeMap::new(),
    };
    let (out, rep) = shader_db::repack_dxbc_database(&db, &opts).unwrap();
    assert_eq!((rep.total_dxbc, rep.stripped_chunks), (2, 2));
    vec![("dxbc-strip-debug", out)]
}

/// A level and a common bundle sharing entries: some equal, one differing, one level-only.
fn dedup_bfbc1() -> Fixtures {
    let e = |name: &str, ty: &str, data: Vec<u8>| BundleEntry::new(name, ty, data).with_flags(1);
    let level = Bundle::new(vec![
        e("characters/ske01.res", "ITexture", pattern(64, 1)),
        e("levels/mp_test/unique.res", "ITexture", pattern(64, 2)),
        e("objects/props/crate.res", "MeshSet", pattern(40, 3)),
        e("objects/props/barrel.res", "MeshSet", pattern(40, 4)),
        e("objects/props/crate.dbx", "Dbx", bfbc1_partition()),
    ]);
    let common = Bundle::new(vec![
        e("characters/ske01.res", "ITexture", pattern(64, 1)),
        e("objects/props/crate.res", "MeshSet", pattern(40, 3)),
        e("objects/props/barrel.res", "MeshSet", pattern(40, 9)),
        e("objects/props/crate.dbx", "Dbx", bfbc1_partition()),
    ]);
    let mut out = Vec::new();
    for (name, content_match_res) in [("content-match", true), ("path-only", false)] {
        let opts = bfbc1::DedupOptions {
            content_match_res,
            ..Default::default()
        };
        let (deduped, _) = bfbc1::deduplicate_common_entries_with_options(&level, &common, opts);
        out.push((name, entries_bytes(&deduped.entries)));
    }
    out
}

/// Kinds `port-fbrb` converts in place, each in a bundle of its own kind run through the port (several entries, so
/// the parallel path runs); the fixture is the converted entries.
fn ported(kind: &str, entries: Vec<BundleEntry>) -> Vec<u8> {
    let arc = Bundle::new(entries);
    let opts = PortOptions::for_game(GameProfile::Bfbc1, SourcePlatform::Xbox360);
    let (out, rep) = bundle_port::port_archive(&arc, &opts);
    assert_eq!(rep.converted, arc.entries.len(), "{kind}: {:?}", rep.warnings);
    entries_bytes(&out.entries)
}

fn anim_tree_info(nodes: u32) -> Vec<u8> {
    // version 6, base pointer, three section sizes; section 0 holds the node table and the nodes
    let base = 0x1000u32;
    let s0 = 0x10 + 4 * nodes + 0x20 * nodes;
    let (s1, s2) = (8u32, 8u32);
    let mut d = Vec::new();
    for v in [6, base, s0, s1, s2] {
        d.extend(v.to_be_bytes());
    }
    d.extend(0u32.to_be_bytes());
    d.extend(0u32.to_be_bytes());
    d.extend(nodes.to_be_bytes()); // 0x18: node count
    d.extend([0u8; 8]);
    let first = 0x24 + 4 * nodes;
    for i in 0..nodes {
        d.extend((base + first + 0x20 * i - 0x14).to_be_bytes());
    }
    for i in 0..nodes * 0x20 {
        d.push((i * 13 % 251) as u8);
    }
    d.resize((20 + s0 + s1 + s2) as usize, 0x5A);
    d
}

fn anim_tree() -> Fixtures {
    let entries = (1..=3)
        .map(|n| BundleEntry::new(format!("anim/tree{n}.res"), "AnimTreeInfo", anim_tree_info(n)).with_flags(1))
        .collect();
    vec![("v6-trees", ported("AnimTreeInfo", entries))]
}

fn port_inline() -> Fixtures {
    let e = |name: &str, ty: &str, data: Vec<u8>| BundleEntry::new(name, ty, data).with_flags(1);
    let weather = ported(
        "WeatherSystem",
        vec![e("weather/a.res", "WeatherSystem", vec![0, 0, 0, 0x40])],
    );
    let irradiance = ported(
        "IrradianceVolume",
        vec![
            e("light/a.res", "IrradianceVolume", pattern(36, 1)),
            e("light/b.res", "IrradianceVolume", pattern(100, 2)),
        ],
    );
    let occluder = ported(
        "OccluderMesh",
        vec![
            e("occ/a.res", "OccluderMesh", pattern(44, 3)),
            e("occ/b.res", "OccluderMesh", pattern(160, 4)),
        ],
    );
    vec![("weather", weather), ("irradiance", irradiance), ("occluder", occluder)]
}

/// A minimal Xenos pixel shader (`TEXCOORD0` in `r0`, add, export), as x360-xenos-shader's ratchet builds it.
fn xenos_linear() -> Vec<u8> {
    const ADD: [u32; 3] = [1 | (0xf << 16) | (50 << 26), 0, 7 << 29];
    const OUT: [u32; 3] = [
        (1 << 15) | (0xf << 16) | (50 << 26),
        0,
        (2 << 24) | (7 << 29) | (1 << 16) | (1 << 8),
    ];
    // one exec clause of two instructions (op 2), padded to a slot pair
    let enc = [(1 | (2 << 12), 2u32 << 12), (0, 0)];
    let mut code = vec![
        enc[0].0,
        (enc[0].1 & 0xffff) | ((enc[1].0 & 0xffff) << 16),
        (enc[1].0 >> 16) | (enc[1].1 << 16),
    ];
    code.extend(ADD);
    code.extend(OUT);
    let interp = 0xf050;
    let hdr = [0, 4 * code.len() as u32, 0x0f0f, 0, 0, 1 << 5, 0, 1, interp];
    let vsize = 0x24 + 4 * hdr.len() as u32;
    let words = [0x102a_1100, vsize, 4 * code.len() as u32, 0, 0, 0, 0x24, 0, 0];
    let mut b = Vec::new();
    for w in words.iter().chain(&hdr).chain(&code) {
        b.extend_from_slice(&w.to_be_bytes());
    }
    b
}

fn xenos_hlsl() -> Fixtures {
    let sh = xenos::parse(&xenos_linear(), Some(true)).unwrap();
    let dx10 = hlsl::Interface::new(vec![0]);
    let mut sm3 = hlsl::Interface::new(vec![0]);
    sm3.sm3 = true;
    vec![
        ("ps-linear-dx10", hlsl::translate(&sh, &dx10).unwrap().into_bytes()),
        ("ps-linear-sm3", hlsl::translate(&sh, &sm3).unwrap().into_bytes()),
    ]
}

/// Each stage's fixtures.
fn fixture_fns() -> Vec<(&'static str, FixtureFn)> {
    vec![
        ("fbrb.container", fbrb_container as FixtureFn),
        ("dbx.upgrade.bfbc1", dbx_upgrade),
        ("anim.tree", anim_tree),
        ("texture.x360", texture_x360),
        ("terrain", terrain),
        ("sound.template", sound_template),
        ("shaderdb.strip", shaderdb_strip),
        ("dedup.bfbc1", dedup_bfbc1),
        ("xenos.hlsl", xenos_hlsl),
        ("hpd.upgrade", hpd_upgrade),
        ("sector-offsets", sector_offsets),
        ("port.inline", port_inline),
    ]
}

/// Every built-in stage's fixtures, each run twice (byte-equal), as `{stage: {version, fixtures: {name: sha256}}}`.
fn build_current() -> GoldenFile {
    let fns = fixture_fns();
    let mut stages_out = BTreeMap::new();
    for s in stages::STAGES.iter().filter(|s| s.needs.built_in()) {
        let mut g = StageGolden {
            version: s.version,
            ..StageGolden::default()
        };
        if let Some((_, f)) = fns.iter().find(|(id, _)| *id == s.id) {
            let (a, b) = (f(), f());
            assert_eq!(a.len(), b.len());
            for ((name, x), (_, y)) in a.iter().zip(&b) {
                assert!(x == y, "stage `{}` fixture `{name}` is not deterministic", s.id);
                assert!(!x.is_empty(), "stage `{}` fixture `{name}` is empty", s.id);
                assert!(
                    g.fixtures.insert((*name).to_owned(), sha(x)).is_none(),
                    "stage `{}` fixture `{name}` twice",
                    s.id
                );
            }
        } else {
            let why = NO_FIXTURE.iter().find(|(id, _)| *id == s.id).map(|(_, w)| *w);
            let why = why.unwrap_or_else(|| panic!("stage `{}` has no fixture and no NO_FIXTURE reason", s.id));
            g.no_fixture = Some(why.to_owned());
        }
        stages_out.insert(s.id.to_owned(), g);
    }
    for (id, _) in &fns {
        assert!(
            stages::STAGES.iter().any(|s| s.id == *id),
            "fixtures for unknown stage `{id}`"
        );
    }
    for (id, _) in NO_FIXTURE {
        assert!(
            !fns.iter().any(|(f, _)| f == id),
            "stage `{id}` has fixtures and a NO_FIXTURE reason"
        );
    }
    GoldenFile {
        schema: 1,
        stages: stages_out,
    }
}

/// What differs between the recorded and the current goldens, and whether `update` may accept it.
fn compare(stored: &GoldenFile, current: &GoldenFile) -> (Vec<String>, Vec<String>) {
    let (mut refuse, mut accept) = (Vec::new(), Vec::new());
    for (id, cur) in &current.stages {
        let Some(old) = stored.stages.get(id) else {
            accept.push(format!("{id}: new stage (v{})", cur.version));
            continue;
        };
        let bumped = cur.version > old.version;
        if cur.version < old.version {
            refuse.push(format!(
                "{id}: version went down ({} -> {}); never lower a stage version",
                old.version, cur.version
            ));
            continue;
        }
        for (name, hash) in &cur.fixtures {
            match old.fixtures.get(name) {
                Some(h) if h == hash => {}
                Some(_) if bumped => accept.push(format!("{id}/{name}: new output under v{}", cur.version)),
                Some(_) => refuse.push(format!(
                    "stage {id} output changed (fixture `{name}`) but its version is still {}: bump its version in \
                     src/stages.rs (docs/how-to/bump-a-stage-version.md)",
                    cur.version
                )),
                None => accept.push(format!("{id}/{name}: new fixture")),
            }
        }
        for name in old.fixtures.keys().filter(|n| !cur.fixtures.contains_key(*n)) {
            accept.push(format!("{id}/{name}: fixture removed"));
        }
        if bumped {
            accept.push(format!("{id}: v{} -> v{}", old.version, cur.version));
        }
        if old.no_fixture != cur.no_fixture {
            accept.push(format!("{id}: no_fixture reason changed"));
        }
    }
    for id in stored.stages.keys().filter(|id| !current.stages.contains_key(*id)) {
        // a stage this build lacks (no xma) keeps its record; one gone from the table is removed on update
        if stages::STAGES.iter().any(|s| s.id == id) {
            continue;
        }
        accept.push(format!("{id}: stage removed from the table"));
    }
    (refuse, accept)
}

#[test]
fn stage_golden_ratchet() {
    let current = build_current();
    let path = golden_path();
    let stored: GoldenFile = std::fs::read_to_string(&path)
        .ok()
        .map_or_else(GoldenFile::default, |t| {
            serde_json::from_str(&t).expect("stage_goldens.json parses")
        });
    let (refuse, accept) = compare(&stored, &current);
    let update = std::env::var("XENOLITH_UPDATE_GOLDENS").is_ok_and(|v| v == "1");
    assert!(refuse.is_empty(), "stage golden ratchet:\n  {}", refuse.join("\n  "));
    if accept.is_empty() {
        return;
    }
    assert!(
        update,
        "stage golden ratchet: the record is out of date; run with XENOLITH_UPDATE_GOLDENS=1 to accept:\n  {}",
        accept.join("\n  ")
    );
    // keep the records of stages this build cannot run (a build without xma)
    let mut out = current;
    for (id, g) in stored.stages {
        if !out.stages.contains_key(&id) && stages::STAGES.iter().any(|s| s.id == id) {
            out.stages.insert(id, g);
        }
    }
    let text = serde_json::to_string_pretty(&out).unwrap() + "\n";
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    println!("stage_goldens.json updated:\n  {}", accept.join("\n  "));
}

#[test]
fn ratchet_refuses_an_output_change_without_a_bump() {
    let mut stored = GoldenFile::default();
    stored.stages.insert(
        "mesh".into(),
        StageGolden {
            version: 3,
            fixtures: BTreeMap::from([("a".into(), "00".into())]),
            no_fixture: None,
        },
    );
    let mut current = stored.clone();
    current
        .stages
        .get_mut("mesh")
        .unwrap()
        .fixtures
        .insert("a".into(), "11".into());
    let (refuse, _) = compare(&stored, &current);
    assert_eq!(refuse.len(), 1, "{refuse:?}");
    assert!(refuse[0].contains("bump its version"));
    current.stages.get_mut("mesh").unwrap().version = 4;
    let (refuse, accept) = compare(&stored, &current);
    assert!(refuse.is_empty() && accept.len() == 2, "{refuse:?} {accept:?}");
    current.stages.get_mut("mesh").unwrap().version = 2;
    assert_eq!(compare(&stored, &current).0.len(), 1);
}
