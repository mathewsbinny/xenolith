//! Tier 1 synthetic one-way golden ratchet for `x360-xma` (zero EA game assets).
//!
//! Locks `to_s16` rounding/saturation and `decode_riff` refusal hashes against
//! `tests/data/xma_synthetic_golden.json`.
#![allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha1_smol::Sha1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct XmaGolden {
    schema: u32,
    s16_vectors_sha1: String,
    refusals: BTreeMap<String, String>,
}

fn golden_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join("xma_synthetic_golden.json")
}

fn build_current() -> XmaGolden {
    // Deterministic float -> i16 vectors covering half-to-even ties, extremes, subnormals, and NaN.
    let floats: Vec<f32> = vec![
        -2.0,
        -1.0,
        -0.5,
        -1.5 / 32768.0,
        -0.5 / 32768.0,
        -0.0,
        0.0,
        0.5 / 32768.0,
        1.5 / 32768.0,
        2.5 / 32768.0,
        0.5,
        0.999_969_5,
        1.0,
        2.0,
        f32::NAN,
    ];
    let s16 = x360_xma::to_s16(&[floats]);
    let mut bytes = Vec::with_capacity(s16.len() * 2);
    for sample in s16 {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    let s16_vectors_sha1 = Sha1::from(&bytes).digest().to_string();

    let mut refusals = BTreeMap::new();
    for (name, input) in [
        ("empty", &b""[..]),
        ("not_riff", &b"NOTARIFF12345678"[..]),
        ("riff_not_wave", &b"RIFF\x04\x00\x00\x00AVI "[..]),
        ("wave_no_fmt", &b"RIFF\x04\x00\x00\x00WAVE"[..]),
    ] {
        let err = x360_xma::decode_riff(input)
            .expect_err("synthetic invalid RIFF must fail")
            .to_string();
        refusals.insert(name.to_owned(), err);
    }

    XmaGolden {
        schema: 1,
        s16_vectors_sha1,
        refusals,
    }
}

#[test]
fn xma_synthetic_golden_ratchet() {
    let path = golden_path();
    let current = build_current();
    let update = env::var("XENOLITH_UPDATE_GOLDENS").as_deref() == Ok("1");

    if !path.exists() {
        assert!(
            update,
            "missing golden file {}; run with XENOLITH_UPDATE_GOLDENS=1 to create it",
            path.display()
        );
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, serde_json::to_string_pretty(&current).unwrap() + "\n").unwrap();
        return;
    }

    let baseline: XmaGolden = serde_json::from_str(&fs::read_to_string(&path).unwrap()).expect("valid xma golden JSON");

    if update {
        fs::write(&path, serde_json::to_string_pretty(&current).unwrap() + "\n").unwrap();
        return;
    }

    assert_eq!(
        current, baseline,
        "XMA synthetic golden mismatch (if intentional, re-run with XENOLITH_UPDATE_GOLDENS=1)"
    );
}
