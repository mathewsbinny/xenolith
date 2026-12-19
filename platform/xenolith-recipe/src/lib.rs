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
pub use text::{
    Body, Digest, Entry, FORMAT, HashAlgo, Need, Op, Recipe, Source, SourceKind, check_rel_path, check_source_path,
    recipe_file_name,
};
pub use whole::WholeFile;

/// The longest recipe text [`read_file`] and [`read_bytes`] accept, inflated (64 MiB; the largest Onslaught recipe
/// is about 5.6 MB): a longer file, or a `.recipe.gz` that inflates past it, is refused before it fills memory.
pub const MAX_RECIPE_BYTES: u64 = 64 << 20;

/// Reads a recipe file: plain text, or gzip (`.recipe.gz`, found by the gzip magic, not the name).
///
/// # Errors
/// The file cannot be read, is longer than [`MAX_RECIPE_BYTES`] (inflated), is not UTF-8, or is not a recipe.
pub fn read_file(path: &Path) -> Result<Recipe, String> {
    let at = |e: String| format!("{}: {e}", path.display());
    let len = std::fs::metadata(path).map_err(|e| at(e.to_string()))?.len();
    if len > MAX_RECIPE_BYTES {
        return Err(at(format!(
            "{len} bytes, more than a recipe may hold ({MAX_RECIPE_BYTES})"
        )));
    }
    let raw = std::fs::read(path).map_err(|e| at(e.to_string()))?;
    read_bytes(&raw).map_err(at)
}

/// Reads a recipe from its file's bytes: plain text, or gzip (found by the gzip magic). The text is bounded by
/// [`MAX_RECIPE_BYTES`] as it inflates.
///
/// # Errors
/// Text longer than [`MAX_RECIPE_BYTES`], a bad gzip stream, text that is not UTF-8, or not a recipe.
pub fn read_bytes(raw: &[u8]) -> Result<Recipe, String> {
    let too_long = || format!("a recipe longer than {MAX_RECIPE_BYTES} bytes");
    let text = if raw.starts_with(&[0x1f, 0x8b]) {
        let mut buf = Vec::new();
        flate2::read::GzDecoder::new(raw)
            .take(MAX_RECIPE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| e.to_string())?;
        if buf.len() as u64 > MAX_RECIPE_BYTES {
            return Err(format!("{} (inflated)", too_long()));
        }
        String::from_utf8(buf).map_err(|_| "not UTF-8".to_owned())?
    } else {
        if raw.len() as u64 > MAX_RECIPE_BYTES {
            return Err(too_long());
        }
        String::from_utf8(raw.to_vec()).map_err(|_| "not UTF-8".to_owned())?
    };
    Recipe::parse(&text)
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_recipe_that_inflates_past_the_limit_is_refused() {
        // 1 KiB of gzip that inflates to more than MAX_RECIPE_BYTES (a decompression bomb)
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        let zeros = vec![b'#'; 1 << 20];
        for _ in 0..=(MAX_RECIPE_BYTES >> 20) {
            enc.write_all(&zeros).unwrap();
        }
        let gz = enc.finish().unwrap();
        assert!(gz.len() < MAX_RECIPE_BYTES as usize / 100);
        let e = read_bytes(&gz).unwrap_err();
        assert!(e.contains("longer than"), "{e}");
        // plain text past the limit as well
        let plain = vec![b'#'; MAX_RECIPE_BYTES as usize + 1];
        assert!(read_bytes(&plain).unwrap_err().contains("longer than"));
    }

    #[test]
    fn a_small_recipe_reads_from_gzip() {
        let r = Recipe::new(
            "ons",
            "levels/a/b.fbrb",
            Digest::new(HashAlgo::Sha256, &"a".repeat(64)),
            1,
            "zipped=1",
        );
        assert_eq!(read_bytes(&to_gz(&r).unwrap()).unwrap(), r);
    }
}
