//! The source tripwire (round ISK-1b, INSTALL-STEP-KEYS-0 §2.5 layer 2): it catches the output changes the golden
//! fixtures do not exercise.
//!
//! Every stage and check in `src/stages.rs` names the source files that implement it. This test hashes each owner's
//! files and compares the hashes with `tests/data/stage_sources.lock`:
//! - an owner whose files changed fails, until either its version goes up or the change is recorded as one that
//!   alters no output;
//! - a converter source file (`src/**/*.rs` of a crate under [`stages::SOURCE_ROOTS`]) that no owner claims and
//!   [`stages::UNSTAGED`] does not list fails, so new code cannot dodge the map; so does a file both claimed and
//!   listed, and a glob that matches nothing.
//!
//! `XENOLITH_UPDATE_STAGE_LOCK=1` rewrites the lock. For an owner whose files changed under the same version it adds
//! `no-output-change: <id> v<version> <sources-sha256, 12 hex>`, so "this change alters no output" is an explicit line in
//! the diff for the merge train to see; a bumped owner gets its new line and loses its old `no-output-change` lines.
//!
//! What is hashed: each claimed file's path and text, with CRLF read as LF (a Windows checkout hashes as CI's), and
//! without its `#[cfg(test)]` modules and its `///` / `//!` doc-comment lines, which never reach an output. A file that
//! is a `#[cfg(test)]` module's `#[path]` file is test code and is skipped.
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
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

const LOCK_HEADER: &str = "\
# stage_sources.lock: the source tripwire's record (apps/xenolith/tests/stage_sources.rs, round ISK-1b).
# `<stage|check> <id> <version> <sha256 of its sources>`, then `no-output-change: <id> v<version> <sha256, 12 hex>`
# for each change to an owner's sources that kept its version. Written by XENOLITH_UPDATE_STAGE_LOCK=1; never by hand.
";

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn lock_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join("stage_sources.lock")
}

/// `*` matches within a path segment, `**` any number of whole segments.
fn glob(pat: &str, path: &str) -> bool {
    fn seg(p: &[u8], s: &[u8]) -> bool {
        match p.split_first() {
            None => s.is_empty(),
            Some((b'*', rest)) => (0..=s.len()).any(|i| seg(rest, &s[i..])),
            Some((c, rest)) => s.first() == Some(c) && seg(rest, &s[1..]),
        }
    }
    fn parts(p: &[&str], s: &[&str]) -> bool {
        match p.split_first() {
            None => s.is_empty(),
            Some((&"**", rest)) => (0..=s.len()).any(|i| parts(rest, &s[i..])),
            Some((first, rest)) => {
                s.first().is_some_and(|x| seg(first.as_bytes(), x.as_bytes())) && parts(rest, &s[1..])
            }
        }
    }
    let p: Vec<&str> = pat.split('/').collect();
    let s: Vec<&str> = path.split('/').collect();
    parts(&p, &s)
}

/// Whether `path` is in a set of globs (any positive one matches and no `!` one does).
fn in_set<'a>(pats: impl Iterator<Item = &'a str> + Clone, file: &str) -> bool {
    pats.clone().any(|p| !p.starts_with('!') && glob(p, file))
        && !pats.filter_map(|p| p.strip_prefix('!')).any(|p| glob(p, file))
}

/// Every `src/**/*.rs` of the crates under the source roots, workspace-relative with `/`, sorted.
fn converter_sources() -> Vec<String> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let r = format!("{rel}/{name}");
            let ft = e.file_type().unwrap();
            if ft.is_dir() {
                walk(&e.path(), &r, out);
            } else if ft.is_file() && Path::new(&name).extension().is_some_and(|x| x == "rs") {
                out.push(r);
            }
        }
    }
    let ws = workspace();
    let mut out = Vec::new();
    for root in stages::SOURCE_ROOTS {
        let Ok(rd) = fs::read_dir(ws.join(root)) else { continue };
        for krate in rd.flatten() {
            let src = krate.path().join("src");
            if src.is_dir() {
                let name = krate.file_name().to_string_lossy().into_owned();
                walk(&src, &format!("{root}/{name}/src"), &mut out);
            }
        }
    }
    out.sort();
    out
}

/// The `#[path]` files of `text`'s `#[cfg(test)]` modules, as written (relative to the file's folder).
fn test_module_paths(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if *l != "#[cfg(test)]" {
            continue;
        }
        for a in lines[i + 1..].iter().take_while(|a| a.starts_with("#[")) {
            if let Some(p) = a.strip_prefix("#[path = \"").and_then(|r| r.strip_suffix("\"]")) {
                out.push(p.to_owned());
            }
        }
    }
    out
}

/// A source file's text as the tripwire hashes it: LF line ends, no `#[cfg(test)]` module (attributes, `mod x {`
/// through its closing `}` at column 0, or `mod x;`), no `///` or `//!` line.
fn normalized(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < lines.len() {
        if lines[i] == "#[cfg(test)]" {
            let mut j = i + 1;
            while j < lines.len() && lines[j].starts_with("#[") {
                j += 1;
            }
            if let Some(l) = lines.get(j)
                && l.starts_with("mod ")
            {
                if l.ends_with(';') {
                    i = j + 1;
                    continue;
                }
                if l.ends_with('{') {
                    let mut k = j + 1;
                    while k < lines.len() && lines[k] != "}" {
                        k += 1;
                    }
                    i = k + 1;
                    continue;
                }
            }
        }
        let t = lines[i].trim_start();
        if !(t.starts_with("///") || t.starts_with("//!")) {
            out.push_str(lines[i]);
            out.push('\n');
        }
        i += 1;
    }
    out
}

/// Each owner's `(kind, version, sources sha256)`, by id.
type Hashes = BTreeMap<&'static str, (&'static str, u32, String)>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Owner {
    kind: &'static str,
    id: &'static str,
    version: u32,
    pats: Vec<&'static str>,
}

fn owners() -> Vec<Owner> {
    let flat = |g: &'static [&'static [&'static str]]| g.iter().flat_map(|x| x.iter().copied()).collect();
    stages::STAGES
        .iter()
        .map(|s| Owner {
            kind: "stage",
            id: s.id,
            version: s.version,
            pats: flat(s.sources),
        })
        .chain(stages::CHECKS.iter().map(|c| Owner {
            kind: "check",
            id: c.id,
            version: c.version,
            pats: flat(c.sources),
        }))
        .collect()
}

/// The map's problems (unclaimed, claimed and listed, dead globs) and each owner's `(version, sha256)`.
fn current() -> (Vec<String>, Hashes) {
    let files = converter_sources();
    assert!(files.len() > 100, "found only {} source files", files.len());
    let ws = workspace();
    let owners = owners();
    let unstaged = || stages::UNSTAGED.iter().map(|(p, _)| *p);
    let mut problems = Vec::new();
    let mut texts = BTreeMap::new();
    for f in &files {
        let raw = fs::read(ws.join(f)).unwrap();
        texts.insert(f.as_str(), String::from_utf8_lossy(&raw).into_owned());
    }
    // a `#[cfg(test)]` module's own file is test code: skipped like the inline test modules
    let mut test_only = std::collections::BTreeSet::new();
    for (f, text) in &texts {
        let dir = f.rsplit_once('/').map_or("", |(d, _)| d);
        for p in test_module_paths(text) {
            test_only.insert(format!("{dir}/{p}"));
        }
    }
    let files: Vec<&String> = files.iter().filter(|f| !test_only.contains(f.as_str())).collect();
    let mut file_hash = BTreeMap::new();
    for f in files.iter().copied() {
        let claimed = owners.iter().any(|o| in_set(o.pats.iter().copied(), f));
        let listed = in_set(unstaged(), f);
        match (claimed, listed) {
            (false, false) => problems.push(format!(
                "{f}: no stage or check claims it; add it to a stage's sources in src/stages.rs, or to UNSTAGED \
                 with the reason"
            )),
            (true, true) => problems.push(format!("{f}: claimed by a stage or check and listed in UNSTAGED")),
            _ => {}
        }
        let text = normalized(&texts[f.as_str()]);
        file_hash.insert(f.as_str(), xenolith_ledger::sha256::hex(text.as_bytes()));
    }
    for o in &owners {
        for p in o.pats.iter().map(|p| p.trim_start_matches('!')) {
            if !files.iter().any(|f| glob(p, f)) {
                problems.push(format!("{} {}: `{p}` matches no source file", o.kind, o.id));
            }
        }
    }
    for (p, _) in stages::UNSTAGED {
        let p = p.trim_start_matches('!');
        if !files.iter().any(|f| glob(p, f)) {
            problems.push(format!("UNSTAGED `{p}` matches no source file"));
        }
    }
    let mut out = BTreeMap::new();
    for o in &owners {
        let mut acc = String::new();
        for (f, h) in &file_hash {
            if in_set(o.pats.iter().copied(), f) {
                let _ = writeln!(acc, "{f} {h}");
            }
        }
        out.insert(o.id, (o.kind, o.version, xenolith_ledger::sha256::hex(acc.as_bytes())));
    }
    (problems, out)
}

#[derive(Debug, Default)]
struct Lock {
    owners: BTreeMap<String, (String, u32, String)>,
    /// `id -> [line]`, in file order.
    no_output_change: BTreeMap<String, Vec<String>>,
}

fn parse_lock(text: &str) -> Lock {
    let mut lock = Lock::default();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        if let Some(rest) = line.strip_prefix("no-output-change: ") {
            let id = rest.split_whitespace().next().unwrap_or_default().to_owned();
            lock.no_output_change.entry(id).or_default().push(line.to_owned());
            continue;
        }
        let w: Vec<&str> = line.split_whitespace().collect();
        assert!(
            w.len() == 4 && (w[0] == "stage" || w[0] == "check"),
            "stage_sources.lock: bad line `{line}`"
        );
        let v = w[2]
            .parse()
            .unwrap_or_else(|_| panic!("stage_sources.lock: bad version in `{line}`"));
        lock.owners
            .insert(w[1].to_owned(), (w[0].to_owned(), v, w[3].to_owned()));
    }
    lock
}

/// The lock that records `cur`, given the old one: changed sources under the same version add a `no-output-change`
/// line; a bump drops the owner's old ones. Refuses a version that went down.
fn updated_lock(old: &Lock, cur: &Hashes) -> (String, Vec<String>) {
    let mut text = LOCK_HEADER.to_owned();
    let mut notes = Vec::new();
    for (id, (kind, version, hash)) in cur {
        let _ = writeln!(text, "{kind} {id} {version} {hash}");
        let mut noc: Vec<String> = Vec::new();
        match old.owners.get(*id) {
            None => notes.push(format!("{kind} {id}: new (v{version})")),
            Some((_, v, h)) if v == version => {
                noc.clone_from(old.no_output_change.get(*id).unwrap_or(&Vec::new()));
                if h != hash {
                    noc.push(format!("no-output-change: {id} v{version} {}", &hash[..12]));
                    notes.push(format!(
                        "{kind} {id}: sources changed under v{version}: recorded no-output-change"
                    ));
                }
            }
            Some((_, v, _)) if v < version => notes.push(format!("{kind} {id}: v{v} -> v{version}")),
            Some((_, v, _)) => panic!("{kind} {id}: version went down (v{v} -> v{version}); never lower a version"),
        }
        for l in noc {
            let _ = writeln!(text, "{l}");
        }
    }
    for id in old.owners.keys().filter(|id| !cur.contains_key(id.as_str())) {
        notes.push(format!("{id}: removed"));
    }
    (text, notes)
}

/// Why the lock does not match (empty when it does).
fn mismatches(lock: &Lock, cur: &Hashes) -> Vec<String> {
    let mut out = Vec::new();
    for (id, (kind, version, hash)) in cur {
        match lock.owners.get(*id) {
            None => out.push(format!("{kind} {id}: not in the lock (new owner)")),
            Some((k, _, _)) if k != kind => out.push(format!("{id}: a {k} in the lock, a {kind} now")),
            Some((_, v, h)) if v == version && h != hash => out.push(format!(
                "{kind} {id}: its sources changed but its version is still {version}. If the change alters what it \
                 writes, bump its version in src/stages.rs; if not, record that with XENOLITH_UPDATE_STAGE_LOCK=1 \
                 (adds a no-output-change line)"
            )),
            Some((_, v, _)) if v != version => out.push(format!(
                "{kind} {id}: v{v} in the lock, v{version} now: run with XENOLITH_UPDATE_STAGE_LOCK=1 to record it"
            )),
            Some(_) => {}
        }
    }
    for id in lock.owners.keys().filter(|id| !cur.contains_key(id.as_str())) {
        out.push(format!("{id}: in the lock but no longer in the table"));
    }
    out
}

#[test]
fn stage_sources_tripwire() {
    let (problems, cur) = current();
    assert!(problems.is_empty(), "stage source map:\n  {}", problems.join("\n  "));
    let path = lock_path();
    let old_text = fs::read_to_string(&path).unwrap_or_default();
    let lock = parse_lock(&old_text);
    let bad = mismatches(&lock, &cur);
    if bad.is_empty() {
        return;
    }
    if std::env::var("XENOLITH_UPDATE_STAGE_LOCK").is_ok_and(|v| v == "1") {
        let (text, notes) = updated_lock(&lock, &cur);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        println!("stage_sources.lock updated:\n  {}", notes.join("\n  "));
        return;
    }
    panic!("stage source tripwire:\n  {}", bad.join("\n  "));
}

#[test]
fn globs_match_as_documented() {
    assert!(glob(
        "engines/frostbite-core/src/fbrb/**",
        "engines/frostbite-core/src/fbrb/read.rs"
    ));
    assert!(glob(
        "engines/frostbite-core/src/fbrb/**",
        "engines/frostbite-core/src/fbrb/a/b.rs"
    ));
    assert!(!glob(
        "engines/frostbite-core/src/fbrb/**",
        "engines/frostbite-core/src/fbrbx.rs"
    ));
    assert!(glob("**/*_x.rs", "engines/frostbite/src/audio_x.rs"));
    assert!(!glob("**/*_x.rs", "engines/frostbite/src/audio.rs"));
    assert!(glob("a/*.rs", "a/x.rs") && !glob("a/*.rs", "a/b/x.rs"));
    let pats = ["ports/bf1943/src/**", "!ports/bf1943/src/leveldesc.rs"];
    assert!(in_set(pats.iter().copied(), "ports/bf1943/src/lib.rs"));
    assert!(!in_set(pats.iter().copied(), "ports/bf1943/src/leveldesc.rs"));
}

#[test]
fn normalization_drops_only_what_reaches_no_output() {
    let a = "//! module doc\r\nfn f() -> u8 {\r\n    /// doc\r\n    1 // kept\r\n}\r\n\r\n#[cfg(test)]\r\nmod tests {\r\n    #[test]\r\n    fn t() {}\r\n}\r\n";
    let b = "//! other doc\nfn f() -> u8 {\n    1 // kept\n}\n\n#[cfg(test)]\n#[path = \"x_tests.rs\"]\nmod tests;\n";
    assert_eq!(normalized(a), normalized(b));
    assert_ne!(normalized(a), normalized(&a.replace("1 //", "2 //")));
    assert_ne!(normalized(a), normalized(&a.replace("// kept", "// changed")));
    assert_eq!(test_module_paths(b), ["x_tests.rs"]);
    assert_eq!(test_module_paths("#[path = \"y.rs\"]\nmod y;\n"), Vec::<String>::new());
}

#[test]
fn update_records_no_output_change_and_bumps() {
    let mut old = Lock::default();
    old.owners.insert("mesh".into(), ("stage".into(), 1, "a".repeat(64)));
    old.owners.insert("terrain".into(), ("stage".into(), 1, "b".repeat(64)));
    old.no_output_change.insert(
        "terrain".into(),
        vec!["no-output-change: terrain v1 bbbbbbbbbbbb".into()],
    );
    let mut cur = BTreeMap::new();
    cur.insert("mesh", ("stage", 1, "c".repeat(64)));
    cur.insert("terrain", ("stage", 2, "d".repeat(64)));
    assert_eq!(mismatches(&old, &cur).len(), 2);
    let (text, _) = updated_lock(&old, &cur);
    assert!(text.contains("no-output-change: mesh v1 cccccccccccc"));
    assert!(
        !text.contains("no-output-change: terrain"),
        "a bump drops the old records"
    );
    let again = parse_lock(&text);
    assert_eq!(mismatches(&again, &cur), Vec::<String>::new());
    cur.insert("mesh", ("stage", 0, "c".repeat(64)));
    assert!(std::panic::catch_unwind(|| updated_lock(&again, &cur)).is_err());
}
