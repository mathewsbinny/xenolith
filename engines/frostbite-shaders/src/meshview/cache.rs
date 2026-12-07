//! `meshview.Index`'s game copy and cache (`bfbc2-mesh-viewer\meshview.py`; rounds O3, GR3 and PR1b-2-rest): the
//! stock bundles (`meshview._bundles`, Package before Dist, OPFOR's own levels left out) and the index from its cache
//! `work\tools_out\meshview_index.bin` ([`crate::meshindex::load`]), so the Python tools (through `bc2_native`),
//! `bfbc2.exe meshview` and the map editor's asset preview share one cache. Round PR1b-2-rest retired the Python's
//! pickle (`meshview_index.pkl`) and the Python-runtime emulation this module read and wrote it with.
//!
//! Moved here from `bc2-cli`'s `gameindex` in round GR3 so the editor reads the same index.

use std::sync::LazyLock;

use crate::meshindex;
use regex::Regex;

/// `os.path.join(a, *names)` for plain names (Windows: a separator unless `a` is empty, ends in one or is a drive).
fn join(a: &str, names: &[&str]) -> String {
    let mut out = a.to_owned();
    for n in names {
        let bare = out.is_empty() || out.ends_with(['\\', '/']) || (out.len() == 2 && out.ends_with(':'));
        if !bare {
            out.push('\\');
        }
        out.push_str(n);
    }
    out
}

static SKIP: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^levels/(ons_|opfor_)").ok());
static INSTALLED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?s)^opfor-.+-installed\.json\z").ok());

/// `os.walk(top)` with the folders sorted as `_bundles` sorts them: each folder's (path, sub-folder names, file
/// names), top-down; `visit` returns false to prune the folder's sub-folders.
fn walk(top: &str, visit: &mut dyn FnMut(&str, &[String]) -> bool) {
    let Ok(rd) = std::fs::read_dir(top) else { return };
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = join(top, &[&name]);
        let is_dir = std::fs::metadata(&path).is_ok_and(|m| m.is_dir());
        if is_dir {
            dirs.push(name);
        } else {
            files.push(name);
        }
    }
    dirs.sort();
    if !visit(top, &files) {
        return;
    }
    // os.walk does not descend into symbolic links (followlinks=False) but does into junctions (os.path.islink is
    // false for them), which is how a round's checkout or a test's game copy shares folders; the walk follows every
    // folder link (a directory symbolic link needs administrator rights, and none is made here). Before round OR10
    // it followed none: a junctioned level's bundles were missing from the index
    for d in dirs {
        walk(&join(top, &[&d]), visit);
    }
}
/// battlefield-opfor's layout (`engine\` + `modules\`; the suite's `bc2_gamefs::game::is_bfo_layout`).
#[must_use]
pub fn is_bfo_layout(dir: &std::path::Path) -> bool {
    dir.join("engine").is_dir() && dir.join("modules").is_dir()
}

/// The game data root inside a root (the suite's `bc2_gamefs::game::game_dir`): `engine\` on battlefield-opfor,
/// the root itself for a game install (a folder with `BFBC2Game.exe` and no `game\`), otherwise `game\`.
#[must_use]
pub fn game_dir(root: &std::path::Path) -> std::path::PathBuf {
    if is_bfo_layout(root) {
        root.join("engine")
    } else if !root.join("game").is_dir() && root.join("BFBC2Game.exe").is_file() {
        root.to_path_buf()
    } else {
        root.join("game")
    }
}

/// The folders the index reads, in order: the game copy's `Package` then `Dist\win32` (battlefield-opfor's Option B
/// layout: under `engine\` instead of `game\`, [`game_dir`]), then on battlefield-opfor each era
/// module `modules\<era>\` (its `levels\`, `async\` ... laid out as `Package` is), in name order.
fn tops(root: &str) -> Vec<String> {
    let base = game_dir(std::path::Path::new(root));
    let base = base.to_string_lossy().into_owned();
    let mut out = vec![join(&base, &["Package"]), join(&base, &["Dist\\win32"])];
    if is_bfo_layout(std::path::Path::new(root)) {
        let modules = join(root, &["modules"]);
        let mut mods: Vec<String> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&modules) {
            mods.extend(
                rd.flatten()
                    .filter(|e| e.path().is_dir())
                    .map(|e| e.file_name().to_string_lossy().into_owned()),
            );
        }
        mods.sort();
        out.extend(mods.iter().map(|m| join(&modules, &[m])));
    }
    out
}

/// `meshview._bundles(root)`: (level-relative folder, bundle path) of the stock bundles, Package before Dist (and on
/// battlefield-opfor, the era modules after them).
#[must_use]
pub fn bundles(root: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for top in tops(root) {
        let n = top.chars().count();
        walk(&top, &mut |dp, files| {
            let rel = if dp == top {
                ".".to_owned()
            } else {
                dp.chars()
                    .skip(n + 1)
                    .collect::<String>()
                    .replace('\\', "/")
                    .to_lowercase()
            };
            if SKIP.as_ref().is_some_and(|r| r.is_match(&rel)) {
                return true;
            }
            if rel.starts_with("levels/")
                && files
                    .iter()
                    .any(|f| INSTALLED.as_ref().is_some_and(|r| r.is_match(&f.to_lowercase())))
            {
                return false;
            }
            let mut fs: Vec<&String> = files.iter().collect();
            fs.sort();
            for f in fs {
                if f.to_lowercase().ends_with(".fbrb") {
                    out.push((rel.clone(), join(dp, &[f])));
                }
            }
            true
        });
    }
    out
}

/// The index's cache file: `<root>\work\tools_out\meshview_index.bin` ([`meshindex::CACHE_NAME`]); on
/// battlefield-opfor's Option B layout, which has no `work\`, `<root>\cache\meshview_index.bin` beside its
/// `package.mft`.
#[must_use]
pub fn cache_path(root: &str) -> String {
    if is_bfo_layout(std::path::Path::new(root)) {
        return join(root, &["cache", meshindex::CACHE_NAME]);
    }
    join(root, &["work", "tools_out", meshindex::CACHE_NAME])
}

pub use super::Tables;

/// An index's tables, each bundle by its path.
#[must_use]
pub fn tables(ix: &meshindex::MeshIndex, bundles: &[String]) -> Tables {
    Tables {
        where_: ix
            .where_
            .iter()
            .map(|(k, bi, n)| (k.clone(), bundles.get(*bi).cloned().unwrap_or_default(), n.clone()))
            .collect(),
        parts: ix
            .parts
            .iter()
            .map(|(k, id)| (k.clone(), ix.layouts.get(*id).cloned().unwrap_or_default()))
            .collect(),
        entries: ix.entries.clone(),
    }
}

/// The index of the game copy at `root`: from its cache when current, else built and cached
/// ([`meshindex::load`]: minutes the first time). `say` hears "indexing the game copy" before a build and what was
/// left out.
///
/// # Errors
/// A bundle cannot be stat'ed, or the cache's lock cannot be taken.
pub fn load(root: &str, say: &mut dyn FnMut(&str)) -> Result<Tables, meshindex::LoadError> {
    let bundles: Vec<String> = bundles(root).into_iter().map(|(_, b)| b).collect();
    let got = meshindex::load(&bundles, std::path::Path::new(&cache_path(root)), say)?;
    Ok(tables(&got.index, &bundles))
}
