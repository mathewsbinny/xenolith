//! A module against a reference module (round ONS-RESTORE-1): every file's SHA-256, and for each bundle that
//! differs, its entries - added, removed, changed (by their bytes), moved (same bytes, another place in the order) -
//! so each difference can be traced to the stage that makes that entry.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// One file of either module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    /// Relative path, `/`-separated, lower case.
    pub rel: String,
    /// The reference's SHA-256 (`None`: only in the module).
    pub reference: Option<String>,
    /// The module's SHA-256 (`None`: only in the reference).
    pub module: Option<String>,
    /// For a bundle in both that differs: the entry comparison.
    pub entries: Option<EntryDiff>,
}

impl FileDiff {
    /// The two files are the same bytes.
    #[must_use]
    pub fn same(&self) -> bool {
        self.reference.is_some() && self.reference == self.module
    }
}

/// A bundle's entries against the reference's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntryDiff {
    /// Entries in both with the same bytes and type.
    pub same: usize,
    /// Only in the module (lower-case names).
    pub added: Vec<String>,
    /// Only in the reference.
    pub removed: Vec<String>,
    /// In both, other bytes or type.
    pub changed: Vec<String>,
    /// Same live entries and bytes, but another order or another header (manifest) - the file differs anyway.
    pub order_or_header_only: bool,
}

fn files(root: &Path) -> BTreeMap<String, std::path::PathBuf> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(p);
            } else if let Ok(r) = p.strip_prefix(root) {
                out.insert(r.to_string_lossy().replace('\\', "/").to_lowercase(), p);
            }
        }
    }
    out
}

fn sha(p: &Path) -> Option<String> {
    xenolith_ledger::sha256::file(&p.to_string_lossy()).ok()
}

type Live = (Vec<String>, HashMap<String, (String, Vec<u8>)>);

fn live(p: &Path) -> Option<Live> {
    let (h, data) = frostbite_core::fbrb::extract_path_uncached(p).ok()?;
    let mut order = Vec::new();
    let mut map = HashMap::new();
    for (e, d) in h.entries.iter().zip(data) {
        if e.is_deleted() {
            continue;
        }
        let k = e.name.replace('\\', "/").to_lowercase();
        order.push(k.clone());
        map.insert(k, (e.type_name.clone(), d));
    }
    Some((order, map))
}

/// The entry comparison of two bundles (`None` when one does not read).
#[must_use]
pub fn entries(reference: &Path, module: &Path) -> Option<EntryDiff> {
    let (_, r) = live(reference)?;
    let (_, m) = live(module)?;
    let mut d = EntryDiff::default();
    let names: BTreeSet<&String> = r.keys().chain(m.keys()).collect();
    for n in names {
        match (r.get(n), m.get(n)) {
            (Some(a), Some(b)) if a == b => d.same += 1,
            (Some(_), Some(_)) => d.changed.push(n.clone()),
            (Some(_), None) => d.removed.push(n.clone()),
            (None, Some(_)) => d.added.push(n.clone()),
            (None, None) => {}
        }
    }
    d.order_or_header_only = d.added.is_empty() && d.removed.is_empty() && d.changed.is_empty();
    Some(d)
}

/// Every file of both modules (`skip`: relative path prefixes left out, e.g. `levels/ons_mp_005gr`).
#[must_use]
pub fn modules(reference: &Path, module: &Path, skip: &[&str]) -> Vec<FileDiff> {
    let (rf, mf) = (files(reference), files(module));
    let rels: BTreeSet<&String> = rf.keys().chain(mf.keys()).collect();
    let mut out = Vec::new();
    for rel in rels {
        if skip.iter().any(|s| rel.contains(s)) {
            continue;
        }
        let (a, b) = (rf.get(rel), mf.get(rel));
        let mut f = FileDiff {
            rel: rel.clone(),
            reference: a.and_then(|p| sha(p)),
            module: b.and_then(|p| sha(p)),
            entries: None,
        };
        if !f.same()
            && rel.ends_with(".fbrb")
            && let (Some(a), Some(b)) = (a, b)
        {
            f.entries = entries(a, b);
        }
        out.push(f);
    }
    out
}

fn q(t: &str) -> String {
    serde_json::to_string(t).unwrap_or_else(|_| "\"\"".to_owned())
}

/// The comparison as JSON: `{"files": n, "identical": n, "entries_same": n, "entries_total": n, "diffs": [...]}`.
#[must_use]
pub fn report_json(d: &[FileDiff]) -> String {
    let identical = d.iter().filter(|f| f.same()).count();
    let mut same = 0usize;
    let mut total = 0usize;
    let mut rows = Vec::new();
    for f in d {
        let list = |v: &[String]| format!("[{}]", v.iter().map(|x| q(x)).collect::<Vec<_>>().join(", "));
        let ent = f.entries.as_ref().map_or_else(
            || "null".to_owned(),
            |e| {
                same += e.same;
                total += e.same + e.changed.len() + e.removed.len() + e.added.len();
                format!(
                    "{{\"same\": {}, \"order_or_header_only\": {}, \"changed\": {}, \"added\": {}, \"removed\": {}}}",
                    e.same,
                    e.order_or_header_only,
                    list(&e.changed),
                    list(&e.added),
                    list(&e.removed)
                )
            },
        );
        rows.push(format!(
            "  {{\"file\": {}, \"identical\": {}, \"reference\": {}, \"module\": {}, \"entries\": {ent}}}",
            q(&f.rel),
            f.same(),
            f.reference.as_deref().map_or_else(|| "null".to_owned(), q),
            f.module.as_deref().map_or_else(|| "null".to_owned(), q),
        ));
    }
    format!(
        "{{\"files\": {}, \"identical\": {identical}, \"entries_same_in_differing_bundles\": {same}, \
         \"entries_in_differing_bundles\": {total}, \"diffs\": [\n{}\n]}}",
        d.len(),
        rows.join(",\n")
    )
}

/// battlefield-opfor's `enrich_onslaught_loader_ingame` (its `port.rs`, a step after the port, not one of the 14
/// stages), replayed on a module's `levels` folder so a comparison with a module bfo installed can leave it out: each
/// level's `loader-00` gets the PC map's `Loading_Music_MP_0N_Wave` `.res` / `.dbx` (from its Dist, Package and
/// Package `<map>cq` loader bundles, in that order) and its `ingame-00` the PC map's `UI/minimapTexture.res`
/// `ITexture` (Dist, then Package), when missing; a bundle that changes is written as bfo writes it (the entries
/// appended, the payload zipped). The levels changed.
///
/// # Errors
/// A bundle that does not read or write.
pub fn bfo_enrich(levels: &Path, pc: &Path) -> std::io::Result<usize> {
    use frostbite_core::fbrb::{Bundle, Layout};
    let read = |p: &Path| -> std::io::Result<Bundle> {
        Bundle::parse(&std::fs::read(p)?).map_err(|e| std::io::Error::other(format!("{}: {e}", p.display())))
    };
    let mut changed_levels = 0;
    for (lv, map, music) in [
        ("ons_mp_002", "mp_002", "loading_music_mp_02_wave"),
        ("ons_mp_004", "mp_004", "loading_music_mp_04_wave"),
        ("ons_mp_005", "mp_005", "loading_music_mp_05_wave"),
        ("ons_mp_008", "mp_008", "loading_music_mp_08_wave"),
    ] {
        let dir = levels.join(lv);
        if !dir.is_dir() {
            continue;
        }
        let dist = pc.join("Dist").join("win32").join("levels").join(map);
        let pkg = pc.join("Package").join("levels");
        let mut any = false;
        for (name, sources, wanted) in [
            (
                "loader-00.fbrb",
                vec![dist.clone(), pkg.join(map), pkg.join(format!("{map}cq"))],
                0u8,
            ),
            ("ingame-00.fbrb", vec![dist.clone(), pkg.join(map)], 1u8),
        ] {
            let bundle_path = dir.join(name);
            if !bundle_path.is_file() {
                continue;
            }
            let mut b = read(&bundle_path)?;
            let mut seen: std::collections::HashSet<String> =
                b.entries.iter().map(|e| e.name.to_ascii_lowercase()).collect();
            let mut changed = false;
            for s in sources {
                let src = s.join(name);
                let Ok(sb) = (if src.is_file() { read(&src) } else { continue }) else {
                    continue;
                };
                for e in sb.entries {
                    let nl = e.name.to_ascii_lowercase();
                    let take = if wanted == 0 {
                        nl.contains(music) && (nl.ends_with(".res") || nl.ends_with(".dbx"))
                    } else {
                        e.type_name == "ITexture" && nl.ends_with("/ui/minimaptexture.res")
                    };
                    if take && seen.insert(nl) {
                        b.entries.push(e);
                        changed = true;
                    }
                }
            }
            if changed {
                let out = Bundle {
                    version: b.version,
                    layout: Layout {
                        zipped: true,
                        ..Layout::default()
                    },
                    entries: b.entries,
                };
                let bytes = out
                    .to_bytes()
                    .map_err(|e| std::io::Error::other(format!("{}: {e}", bundle_path.display())))?;
                std::fs::write(&bundle_path, bytes)?;
                any = true;
            }
        }
        changed_levels += usize::from(any);
    }
    Ok(changed_levels)
}
