//! Frostbite 1.5 PC shader databases for ported Xbox 360 content (round SC1).
//!
//! - [`shaderdb`]: the database reader, writer, queries and merger, from bfbc2-tool-suite's `bc2-formats`
//!   (`rust/bc2-formats/src/shaderdb*`, suite 447b7f9f), unchanged but for the module paths.
//! - [`plan`]: the translation plan (which source program makes which PC program), from the suite's
//!   `bc2-convert/src/shadertranslate.rs` (the same commit).
//! - [`d3dc`], [`pcbuild`]: `d3dcompiler_47` and the PC records around compiled code (`pcbuild.py`).
//! - [`dx9`], [`translate`]: the driver for Dx9 / Dx10 / Dx11, and [`build`]: the level and scene databases.
//!
//! The format: bfbc2-tool-suite `spec/formats/shaderdb.md`; the translation: `spec/transforms/shaders.md`.

// Records are read at the fixed offsets the format gives, after their lengths are checked (SHDB-PB-1, SHDB-PROG-1,
// TEX-HDR-1), as in the vendored bc2-formats / bc2-convert code; HLSL text is built line by line; the driver keeps
// the shapes of the Python it ports (long functions, short names); the two hash-map loops are order-independent.
#![allow(
    clippy::indexing_slicing,
    clippy::type_complexity,
    clippy::too_many_lines,
    clippy::similar_names,
    clippy::many_single_char_names,
    clippy::items_after_statements,
    clippy::iter_over_hash_type,
    clippy::format_collect,
    clippy::format_push_string,
    clippy::match_same_arms,
    clippy::implicit_hasher,
    clippy::trivially_copy_pass_by_ref,
    reason = "see the comment above"
)]

pub mod build;
pub mod bundles;
pub mod coverage;
pub mod d3dc;
pub mod dx9;
pub mod meshindex;
pub mod meshport;
pub mod meshview;
pub mod pcbuild;
pub mod plan;
pub mod shaderdb;
pub mod translate;

use shaderdb::{ShaderDb, query};

/// `ShaderDb.check()` (SHDB-CHK-1): what is wrong with a database, empty when nothing is.
#[must_use]
pub fn check(db: &ShaderDb<'_>) -> Vec<String> {
    let input = query::CheckInput {
        big_endian: db.big_endian,
        numbers_big_endian: db.big_endian,
        params: db.params.len(),
        vs: db.vs.len(),
        ps: db.ps.len(),
        programs: db.programs.clone(),
        keys: db.keys.clone(),
        layouts: db.layouts.clone(),
        entries: db.entries.iter().map(|n| (&*n.name, n.guid)).collect(),
        fragments: db.fragments.iter().map(|n| n.guid).collect(),
        parts: db.parts.iter().map(|n| n.guid).collect(),
        groups: db
            .groups
            .iter()
            .map(|(g, idx)| (*g, idx.iter().map(|&i| u32::from(i)).collect()))
            .collect(),
    };
    query::check(&input).unwrap_or_else(|| vec!["a record the checks cannot read".into()])
}

/// The compiler string of a shader's code (`Microsoft (R) HLSL Shader Compiler <v>` / `D3DX9 Shader Compiler`):
/// DICE's PC shaders say 9.27.952.3022, `d3dcompiler_47`'s 10.1. `None` when the code names none.
#[must_use]
pub fn compiler_of(code: &[u8]) -> Option<String> {
    for pre in [
        b"Microsoft (R) HLSL Shader Compiler ".as_slice(),
        b"Microsoft (R) D3DX9 Shader Compiler ".as_slice(),
    ] {
        if let Some(p) = code.windows(pre.len()).position(|w| w == pre) {
            let rest = &code[p + pre.len()..];
            let n = rest
                .iter()
                .position(|c| !(c.is_ascii_digit() || *c == b'.'))
                .unwrap_or(rest.len());
            return Some(String::from_utf8_lossy(&rest[..n]).into_owned());
        }
    }
    None
}

/// DICE's own PC shader compiler string.
pub const DICE_COMPILER: &str = "9.27.952.3022";
