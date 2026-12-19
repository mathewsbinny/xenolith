//! The whole-file container (`container file`, round ONS-PORT-01e): a target that is one source file copied byte for
//! byte, such as Onslaught's AI path data (`ai/levels/<level>/<kind>/pathdata.hpd`, the Xbox package's own files).
//!
//! The recipe has exactly one entry, a `copy` (or any op that makes the whole file); its columns after the name are the
//! file's length in decimal. A source file is one entry: any name finds it. The layout line is `whole`.
//!
//! ```text
//! # ons-recipe 2
//! target ai/levels/ons_mp_002/infantry/pathdata.hpd
//! container file
//! file sha256:<64 hex> 4154480
//! layout whole
//! src X1 xbox 454108A800000003:ai/levels/ons_mp_002/infantry/pathdata.hpd sha256:<64 hex>
//! e copy X1|<sha1>|ai/levels/ons_mp_002/infantry/pathdata.hpd|4154480
//! ```

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::assemble::{ByteSink, Container, ContainerFile, DoneSink};
use crate::hash::CHUNK;
use crate::text::{Op, Recipe};

/// The container id in a recipe's `container` line.
pub const ID: &str = "file";
/// The layout line's only value.
pub const LAYOUT: &str = "whole";

/// The whole-file container.
#[derive(Debug, Default, Clone, Copy)]
pub struct WholeFile;

/// A source file read as one entry.
struct Whole {
    path: PathBuf,
}

impl ContainerFile for Whole {
    fn find(&self, _name: &str) -> Option<usize> {
        Some(0)
    }

    fn stream(&mut self, wanted: &[usize], sink: &mut ByteSink<'_>, done: &mut DoneSink<'_>) -> Result<(), String> {
        if !wanted.contains(&0) {
            return Ok(());
        }
        let mut f = File::open(&self.path).map_err(|e| format!("{}: {e}", self.path.display()))?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = f.read(&mut buf).map_err(|e| format!("{}: {e}", self.path.display()))?;
            if n == 0 {
                break;
            }
            sink(0, buf.get(..n).unwrap_or_default())?;
        }
        done(0)
    }
}

impl Container for WholeFile {
    fn id(&self) -> &str {
        ID
    }

    fn check(&self, recipe: &Recipe) -> Result<(), String> {
        if recipe.layout != LAYOUT {
            return Err(format!(
                "layout `{}`: a whole-file target's layout is `{LAYOUT}`",
                recipe.layout
            ));
        }
        let [e] = recipe.entries.as_slice() else {
            return Err(format!(
                "a whole-file target has one entry, not {}",
                recipe.entries.len()
            ));
        };
        if e.op == Op::Deleted {
            return Err("a whole-file target's entry cannot be a deleted marker".into());
        }
        let len: u64 = e
            .meta
            .parse()
            .map_err(|_| format!("{}: columns `{}` (the file's length)", e.name, e.meta))?;
        if len != recipe.file_len {
            return Err(format!(
                "{}: entry length {len}, file length {}",
                e.name, recipe.file_len
            ));
        }
        Ok(())
    }

    fn entry_size(&self, entry: &crate::text::Entry) -> Option<u64> {
        entry.meta.parse().ok()
    }

    fn open(&self, path: &Path) -> Result<Box<dyn ContainerFile>, String> {
        if !path.is_file() {
            return Err(format!("{}: not a file", path.display()));
        }
        Ok(Box::new(Whole {
            path: path.to_path_buf(),
        }))
    }

    fn write(&self, recipe: &Recipe, staged: &[Option<(PathBuf, u64)>], out: &mut dyn Write) -> Result<(), String> {
        let Some(Some((p, len))) = staged.first() else {
            return Err(format!("{}: not staged", recipe.target));
        };
        if *len != recipe.file_len {
            return Err(format!(
                "{}: staged {len} bytes, the recipe's {}",
                recipe.target, recipe.file_len
            ));
        }
        let mut f = File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = f.read(&mut buf).map_err(|e| format!("{}: {e}", p.display()))?;
            if n == 0 {
                break;
            }
            out.write_all(buf.get(..n).unwrap_or_default())
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
