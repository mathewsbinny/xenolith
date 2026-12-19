//! Install recipes (round ONS-PORT-01a): an output file described entry by entry as checked operations over bytes
//! the player owns, and the streaming assembler that rebuilds it.
//!
//! A recipe ships no bytes of the game: names, sizes, hashes, the container's own columns, and op parameters. Each
//! entry's bytes come from an op (`copy` from a source file, `made` from a content-addressed store, `x` a deleted
//! marker, or an extension op such as `dbx` run by a registered [`OpHandler`]); each is checked against its SHA-1 as
//! it is staged, and the assembled file against its digest. The format is documented in xenolith's
//! `docs/reference/recipe-format.md`.
//!
//! This crate knows no container: the recipe's layout line and each entry's columns after the name are opaque, and a
//! [`Container`] (`FbRB`'s is `frostbite-recipe`) reads sources and writes targets. Format 2 is written; BF1943's
//! format 1 (`# bf1943-recipe 1`, bfo's `assets/bf1943/recipes`) is read, and written back byte for byte.

pub mod assemble;
pub mod hash;
pub mod text;
pub mod whole;
pub mod xbox;

use std::io::{Read, Write};
use std::path::Path;

pub use assemble::{
    ByteSink, Container, ContainerFile, DoneSink, Failure, FileCheck, OpCx, OpHandler, Options, Outcome, Roots,
    Sources, assemble, made_path,
};
pub use hash::{HashMemo, sha1_hex};
pub use text::{Body, Digest, Entry, FORMAT, HashAlgo, Need, Op, Recipe, Source, SourceKind, recipe_file_name};
pub use whole::WholeFile;

/// Reads a recipe file: plain text, or gzip (`.recipe.gz`, found by the gzip magic, not the name).
///
/// # Errors
/// The file cannot be read, is not UTF-8, or is not a recipe.
pub fn read_file(path: &Path) -> Result<Recipe, String> {
    let raw = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = if raw.starts_with(&[0x1f, 0x8b]) {
        let mut s = String::new();
        flate2::read::GzDecoder::new(raw.as_slice())
            .read_to_string(&mut s)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        s
    } else {
        String::from_utf8(raw).map_err(|_| format!("{}: not UTF-8", path.display()))?
    };
    Recipe::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// The recipe's format-2 text gzip-compressed, deterministically (no name, time 0, level 9): the same recipe is
/// always the same bytes.
///
/// # Errors
/// Never in practice (an in-memory write).
pub fn to_gz(recipe: &Recipe) -> Result<Vec<u8>, String> {
    let mut enc = flate2::GzBuilder::new()
        .mtime(0)
        .operating_system(255)
        .write(Vec::new(), flate2::Compression::best());
    enc.write_all(recipe.to_text().as_bytes()).map_err(|e| e.to_string())?;
    enc.finish().map_err(|e| e.to_string())
}
