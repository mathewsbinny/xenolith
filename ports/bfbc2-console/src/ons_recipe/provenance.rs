//! Where the data a derived `dbx` body writes comes from (round ONS-FIX-2, the strict cap rule; round ONS-FIX-3,
//! review findings R3-S2 and R3-S4; round ONS-FIX-4, review findings R4-S1, R4-S2, R4-S3 and R4-N3): the player's
//! PC / Xbox candidates, the Linux world, or neither.
//!
//! A partition's data are its attribute values, text strings, other values, number lists, the bytes after its tree
//! (other than the closing zero) and the strings of its table that no element uses. A single datum is matched as a
//! multiset against a candidate: each occurrence in the candidate covers at most one occurrence written, so a value
//! the body repeats more often than a candidate holds it is not covered past that. A number list is matched whole
//! (as a multiset of lists) or else element by element, where an element is covered only when a run of [`RUN`]
//! elements around it (the whole list when shorter, at least two) occurs in the same order in a list of the
//! candidate; each run occurrence of a candidate covers at most one written run (R4-S1), and a whole-list match uses
//! up the runs of the candidate's list it takes. A one-element list is covered only by a whole list.
//!
//! The Linux world (the Xbox mode's pool) is matched by presence, not as a multiset (R4-S2): data the Linux world
//! holds are Linux data however often the target writes them.
//!
//! Data are weighed by their bytes as the body's byte rules weigh them (R4-S3): a text, attribute value or unused
//! string longer than `MAX_STRING_BYTES` counts once per four bytes, as does a value stored as raw bytes (a value
//! that is neither a number list nor two bytes: a `!!` value), a number list's element wider than eight bytes, and
//! the bytes after the tree. Everything else counts one.
//!
//! Data the restored port made are the port's, not the Linux world's (round ONS-FIX-4): a GUID, or a reference
//! `<partition>/<GUID>`, that is the port's deterministic GUID of one of its seeds ([`frostbite_recipe::dbx::uuid5`];
//! `opfor-linux:<name>`, `opfor:<name>`, `opfor-soldier:<partition>:<GUID>`, `opfor:gamemodes/onslaught:<GUID>`), where
//! the seed's GUID is one the target or a candidate holds, is covered by the port (counted `port-made`). That is a
//! proof, not a guess: the GUID is recomputed from the seed.
//!
//! The check fails closed: a target that does not read, or a Linux world that does not all read, is reported as such
//! and the caller refuses the body.

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::Hasher;

use frostbite_core::dbx::edit::NodeId;
use frostbite_core::dbx::{CONTAINER, NUMBERS, TEXT};
use frostbite_recipe::dbx::{MAX_STRING_BYTES, uuid5};

/// The run a number list's element must share, in order, with a pool's list to be covered.
pub const RUN: usize = 8;

/// The most Linux-only data a [`Provenance`] renders.
pub const SAMPLE: usize = 12;

fn hv(tag: u8, a: &[u8], b: &[u8]) -> u64 {
    let mut s = std::collections::hash_map::DefaultHasher::new();
    s.write_u8(tag);
    s.write_usize(a.len());
    s.write(a);
    s.write(b);
    s.finish()
}

fn gram(w: &[u64]) -> u64 {
    let mut s = std::collections::hash_map::DefaultHasher::new();
    s.write_usize(w.len());
    for x in w {
        s.write_u64(*x);
    }
    s.finish()
}

/// Bytes counted once per four (at least one).
fn per4(b: usize) -> u32 {
    u32::try_from(b.div_ceil(4)).unwrap_or(u32::MAX).max(1)
}

/// A string's weight: one, or once per four bytes past [`MAX_STRING_BYTES`] (a long text is a blob).
fn text_weight(len: usize) -> u32 {
    if len > MAX_STRING_BYTES { per4(len) } else { 1 }
}

/// `(prefix, GUID)` of a GUID string or a reference `<partition>/<GUID>` (the prefix without its `/`, lower case; the
/// GUID upper case, as the port's seeds make them).
fn guid_of(s: &[u8]) -> Option<(String, String)> {
    let cut = s.len().checked_sub(36)?;
    let (p, g) = s.split_at(cut);
    let shape = g.iter().enumerate().all(|(i, &c)| {
        if matches!(i, 8 | 13 | 18 | 23) {
            c == b'-'
        } else {
            c.is_ascii_hexdigit()
        }
    });
    if !shape {
        return None;
    }
    let p = if p.is_empty() { p } else { p.strip_suffix(b"/")? };
    let text = |b: &[u8]| std::str::from_utf8(b).ok().map(str::to_owned);
    Some((text(p)?.to_ascii_lowercase(), text(g)?.to_ascii_uppercase()))
}

/// The port's seeded GUIDs a partition `name` may hold: the partition seeds of its name, and the per-GUID seeds of each
/// GUID in `olds` for each reference prefix in `prefixes` (the soldier seed takes the partition the GUID is named in).
#[allow(
    clippy::iter_over_hash_type,
    reason = "the GUIDs go into a set: order does not matter"
)]
fn port_guids(name: &str, olds: &HashSet<String>, prefixes: &HashSet<String>) -> HashSet<String> {
    let low = name.to_ascii_lowercase();
    let stem = low.strip_suffix(".dbx").unwrap_or(&low).to_owned();
    let mut out = HashSet::new();
    let mut parts: Vec<String> = prefixes.iter().filter(|p| !p.is_empty()).cloned().collect();
    parts.push(stem.clone());
    for n in parts.iter().chain(std::iter::once(&low)) {
        out.insert(uuid5(&format!("opfor-linux:{n}")));
        out.insert(uuid5(&format!("opfor:{n}")));
    }
    for o in olds {
        out.insert(uuid5(&format!("opfor:gamemodes/onslaught:{o}")));
        for p in &parts {
            out.insert(uuid5(&format!("opfor-soldier:{p}:{o}")));
        }
    }
    out
}

/// The GUIDs (upper case) a partition's strings name.
fn guids_in(data: &[u8]) -> HashSet<String> {
    frostbite_core::dbxedit::read(data)
        .map_or_default(|t| t.strings().iter().filter_map(|s| guid_of(s)).map(|x| x.1).collect())
}

/// One datum of a partition.
#[derive(Debug, Clone)]
enum Datum {
    /// A single datum: its hash and weight.
    One { h: u64, w: u32 },
    /// A number list: its whole payload's hash, each element's, and each element's weight.
    List { whole: u64, vals: Vec<u64>, w: u32 },
}

impl Datum {
    fn len(&self) -> usize {
        match self {
            Self::One { .. } => 1,
            Self::List { vals, .. } => vals.len(),
        }
    }

    fn weight(&self) -> u32 {
        match self {
            Self::One { w, .. } | Self::List { w, .. } => *w,
        }
    }
}

/// Where a datum sits, to render it.
#[derive(Debug, Clone, Copy)]
enum At {
    /// An element's attribute (its index).
    Attr(NodeId, usize),
    /// An element's value.
    Value(NodeId),
    /// The bytes after the tree.
    Tail,
    /// A string of the table (its index).
    String(usize),
}

/// A partition's data in file order, with where each sits; then its tail, then its table's strings: those no element
/// uses (`every_string` false: a target), or all of them (a pool, so a string a candidate holds anywhere covers one).
/// `None` for a partition that does not read as a binary partition with a root.
fn data_items(data: &[u8], every_string: bool) -> Option<Vec<(Datum, At)>> {
    // only a binary partition with a root reads: anything else would be an empty set, and count as nothing
    if !frostbite_core::dbx::is_binary(data) {
        return None;
    }
    let tree = frostbite_core::dbxedit::read(data).ok()?;
    if tree.roots().is_empty() {
        return None;
    }
    let mut out = Vec::new();
    let mut used: HashSet<u32> = HashSet::new();
    for &root in tree.roots() {
        for node in tree.walk(root) {
            used.insert(tree.tag_id(node));
            for &(a, v) in tree.attr_ids(node) {
                used.insert(a);
                used.insert(v);
            }
            if let Some(t) = tree.text_id(node) {
                used.insert(t);
            }
            for (k, (_, v)) in tree.attributes(node).enumerate() {
                out.push((
                    Datum::One {
                        h: hv(0xFF, v, &[]),
                        w: text_weight(v.len()),
                    },
                    At::Attr(node, k),
                ));
            }
            let at = At::Value(node);
            match tree.kind(node) {
                CONTAINER => {}
                TEXT => {
                    let t = tree.text(node).unwrap_or_default();
                    out.push((
                        Datum::One {
                            h: hv(TEXT, t, &[]),
                            w: text_weight(t.len()),
                        },
                        at,
                    ));
                }
                NUMBERS => {
                    let raw = tree.payload(node);
                    match frostbite_core::dbx::edit::numbers_of(raw) {
                        Some((size, vals)) => {
                            let vals = vals.into_iter().map(|v| hv(NUMBERS, &size.to_le_bytes(), v)).collect();
                            // the `#` form prints words of up to eight bytes; anything wider is raw bytes
                            let w = if size <= 8 { 1 } else { per4(size as usize) };
                            out.push((
                                Datum::List {
                                    whole: hv(0xFE, raw, &[]),
                                    vals,
                                    w,
                                },
                                at,
                            ));
                        }
                        None => out.push((
                            Datum::One {
                                h: hv(NUMBERS, raw, &[]),
                                w: per4(raw.len()),
                            },
                            at,
                        )),
                    }
                }
                k => {
                    let p = tree.payload(node);
                    // a two-byte value is one (`!`); any other is raw bytes (`!!`)
                    let w = if p.len() == 2 { 1 } else { per4(p.len()) };
                    out.push((Datum::One { h: hv(k, p, &[]), w }, at));
                }
            }
        }
    }
    let tail = tree.trailing();
    if !matches!(tail, [] | [0]) {
        out.push((
            Datum::One {
                h: hv(0xFC, tail, &[]),
                w: per4(tail.len()),
            },
            At::Tail,
        ));
    }
    for (i, s) in tree.strings().iter().enumerate() {
        let unused = u32::try_from(i).map_or(true, |i| !used.contains(&i));
        if !s.is_empty() && (every_string || unused) {
            out.push((
                Datum::One {
                    h: hv(0xFD, s, &[]),
                    w: text_weight(s.len()),
                },
                At::String(i),
            ));
        }
    }
    Some(out)
}

/// For each item of a partition, `(prefix, GUID)` when it is a single datum that reads as a GUID or a reference
/// `<partition>/<GUID>`: an attribute value, a text or a string of the table.
fn guid_items(data: &[u8], items: &[(Datum, At)]) -> Vec<Option<(String, String)>> {
    let Ok(tree) = frostbite_core::dbxedit::read(data) else {
        return vec![None; items.len()];
    };
    items
        .iter()
        .map(|(_, at)| match *at {
            At::Attr(n, k) => tree.attributes(n).nth(k).and_then(|(_, v)| guid_of(v)),
            At::Value(n) if tree.kind(n) == TEXT => tree.text(n).and_then(guid_of),
            At::String(k) => tree.strings().get(k).and_then(|s| guid_of(s)),
            At::Value(_) | At::Tail => None,
        })
        .collect()
}

/// Renders the data at `want` (item index, element index for a list) of a partition, in file order.
fn render(data: &[u8], items: &[(Datum, At)], want: &[(usize, usize)]) -> Vec<String> {
    let Ok(tree) = frostbite_core::dbxedit::read(data) else {
        return Vec::new();
    };
    let hex = |b: &[u8]| {
        b.iter().fold(String::new(), |mut s, x| {
            use std::fmt::Write as _;
            let _ = write!(s, "{x:02x}");
            s
        })
    };
    let lossy = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    want.iter()
        .filter_map(|&(i, e)| {
            let (_, at) = items.get(i)?;
            Some(match *at {
                At::Tail => {
                    let t = tree.trailing();
                    format!("tail: {} ({} bytes)", hex(t.get(..32).unwrap_or(t)), t.len())
                }
                At::String(k) => format!("unused string \"{}\"", lossy(tree.strings().get(k)?)),
                At::Attr(n, k) => {
                    let (a, v) = tree.attributes(n).nth(k)?;
                    format!("{} {}={}", lossy(tree.tag(n)), lossy(a), lossy(v))
                }
                At::Value(n) => {
                    let tag = lossy(tree.tag(n));
                    let field = lossy(tree.attr(n, b"name").unwrap_or_default());
                    match tree.kind(n) {
                        TEXT => format!("{tag} {field}: \"{}\"", lossy(tree.text(n).unwrap_or_default())),
                        NUMBERS => {
                            let raw = tree.payload(n);
                            let v = frostbite_core::dbx::edit::numbers_of(raw)
                                .and_then(|(_, v)| v.get(e).map(|x| hex(x)))
                                .unwrap_or_else(|| hex(raw));
                            format!("{tag} {field}: #{v} (element {e})")
                        }
                        k => format!("{tag} {field}: kind {k} {}", hex(tree.payload(n))),
                    }
                }
            })
        })
        .collect()
}

/// Data to match against: counts of single data and of whole lists, and the lists' elements for runs.
///
/// Runs are found through one index of list positions sorted by the run of up to [`RUN`] elements that starts there
/// (review finding R4-N3): eight bytes per position beside the elements, for every run length from two to [`RUN`],
/// where a set of hashed runs per length would hold one entry per position for each length asked about.
#[derive(Default)]
pub struct Pool {
    ones: HashMap<u64, u32>,
    lists: HashMap<u64, u32>,
    elems: Vec<Vec<u64>>,
    index: OnceCell<Vec<(u32, u32)>>,
    /// Per partition (lower-case name), the GUIDs its strings name ([`Pool::of_each`]'s only: the Linux world's,
    /// for the port's seeds).
    guids: HashMap<String, HashSet<String>>,
}

impl Pool {
    /// A pool of some partitions' data; `None` when one of them does not read.
    pub fn of<'d>(parts: impl Iterator<Item = &'d [u8]>) -> Option<Self> {
        let mut p = Self::default();
        for d in parts {
            p.add(data_items(d, true)?);
        }
        Some(p)
    }

    /// A pool of every partition that reads, and how many did not (the caller fails closed on those).
    pub fn of_each<'d>(parts: impl Iterator<Item = (&'d str, &'d [u8])>) -> (Self, usize) {
        let mut p = Self::default();
        let mut bad = 0;
        for (name, d) in parts {
            match data_items(d, true) {
                Some(items) => {
                    p.add(items);
                    p.guids.insert(name.to_ascii_lowercase(), guids_in(d));
                }
                None => bad += 1,
            }
        }
        (p, bad)
    }

    fn add(&mut self, items: Vec<(Datum, At)>) {
        for (d, _) in items {
            match d {
                Datum::One { h, .. } => *self.ones.entry(h).or_default() += 1,
                Datum::List { whole, vals, .. } => {
                    *self.lists.entry(whole).or_default() += 1;
                    if vals.len() > 1 {
                        self.elems.push(vals);
                    }
                }
            }
        }
    }

    /// The run of up to [`RUN`] elements at a position.
    fn seq(&self, (l, p): (u32, u32)) -> &[u64] {
        let v = self.elems.get(l as usize).map_or(&[][..], Vec::as_slice);
        let p = p as usize;
        v.get(p..v.len().min(p + RUN)).unwrap_or_default()
    }

    fn index(&self) -> &[(u32, u32)] {
        self.index.get_or_init(|| {
            let mut ix = Vec::new();
            for (l, v) in self.elems.iter().enumerate() {
                let (Ok(l), Some(last)) = (u32::try_from(l), v.len().checked_sub(1)) else {
                    continue;
                };
                // positions with at least two elements from there
                ix.extend((0..last).filter_map(|p| u32::try_from(p).ok()).map(|p| (l, p)));
            }
            ix.sort_unstable_by(|a, b| self.seq(*a).cmp(self.seq(*b)));
            ix
        })
    }

    /// How many times the run `w` (2 to [`RUN`] elements) occurs in order in the pool's lists.
    fn runs(&self, w: &[u64]) -> usize {
        let l = w.len();
        let ix = self.index();
        let pre = |x: &(u32, u32)| {
            let s = self.seq(*x);
            s.get(..l).unwrap_or(s).cmp(w)
        };
        let lo = ix.partition_point(|x| pre(x).is_lt());
        let hi = ix.partition_point(|x| pre(x).is_le());
        hi - lo
    }
}

/// How a stage's pool covers data.
#[derive(Clone, Copy)]
enum Use {
    /// Each occurrence in the pool covers one written occurrence (the candidates).
    Once,
    /// Any occurrence covers every written occurrence (the Linux world).
    Presence,
}

/// What one body has taken from a pool so far (each occurrence covers one datum written).
#[derive(Default)]
struct Taken {
    ones: HashMap<u64, u32>,
    lists: HashMap<u64, u32>,
    runs: HashMap<u64, usize>,
}

impl Taken {
    fn one(&mut self, p: &Pool, h: u64) -> bool {
        let have = p.ones.get(&h).copied().unwrap_or(0);
        let used = self.ones.entry(h).or_default();
        if *used < have {
            *used += 1;
            true
        } else {
            false
        }
    }

    /// A whole list `vals` (payload hash `h`): one of the pool's copies, with its runs, which it uses up.
    #[allow(clippy::iter_over_hash_type, reason = "counts added per run: order does not matter")]
    fn list(&mut self, p: &Pool, h: u64, vals: &[u64]) -> bool {
        let have = p.lists.get(&h).copied().unwrap_or(0);
        if self.lists.get(&h).copied().unwrap_or(0) >= have {
            return false;
        }
        let l = vals.len().min(RUN);
        let mut need: HashMap<u64, (usize, &[u64])> = HashMap::new();
        if l >= 2 {
            for w in vals.windows(l) {
                need.entry(gram(w)).or_insert((0, w)).0 += 1;
            }
        }
        if need
            .iter()
            .any(|(g, (n, w))| self.runs.get(g).copied().unwrap_or(0) + n > p.runs(w))
        {
            return false;
        }
        for (g, (n, _)) in need {
            *self.runs.entry(g).or_default() += n;
        }
        *self.lists.entry(h).or_default() += 1;
        true
    }

    /// A run `w`: one of the pool's occurrences (review finding R4-S1).
    fn run(&mut self, p: &Pool, w: &[u64]) -> bool {
        let g = gram(w);
        let used = self.runs.get(&g).copied().unwrap_or(0);
        if used < p.runs(w) {
            self.runs.insert(g, used + 1);
            true
        } else {
            false
        }
    }
}

/// Where the data of one partition went, per datum (per element of a list).
struct State {
    /// `left[i][e]`: element `e` of item `i` is not covered yet.
    left: Vec<Vec<bool>>,
    /// Each item's weight per element.
    w: Vec<u32>,
}

impl State {
    fn new(items: &[(Datum, At)]) -> Self {
        Self {
            left: items.iter().map(|(d, _)| vec![true; d.len()]).collect(),
            w: items.iter().map(|(d, _)| d.weight()).collect(),
        }
    }

    fn remaining(&self) -> usize {
        self.left
            .iter()
            .zip(&self.w)
            .map(|(v, w)| v.iter().filter(|x| **x).count() * *w as usize)
            .sum()
    }

    /// Covers what `pool` holds of the data still left; returns how much was covered (weighed).
    fn cover(&mut self, items: &[(Datum, At)], pool: &Pool, mode: Use) -> usize {
        let mut taken = Taken::default();
        let mut n = 0;
        for (((d, _), left), w) in items.iter().zip(self.left.iter_mut()).zip(&self.w) {
            let w = *w as usize;
            if !left.iter().any(|x| *x) {
                continue;
            }
            match d {
                Datum::One { h, .. } => {
                    let ok = match mode {
                        Use::Once => taken.one(pool, *h),
                        Use::Presence => pool.ones.contains_key(h),
                    };
                    if ok {
                        left[0] = false;
                        n += w;
                    }
                }
                Datum::List { whole, vals, .. } => {
                    if left.iter().all(|x| *x) {
                        let ok = match mode {
                            Use::Once => taken.list(pool, *whole, vals),
                            Use::Presence => pool.lists.contains_key(whole),
                        };
                        if ok {
                            n += vals.len() * w;
                            left.fill(false);
                            continue;
                        }
                    }
                    let l = vals.len().min(RUN);
                    if l < 2 {
                        continue;
                    }
                    for s in 0..=vals.len() - l {
                        let win = &vals[s..s + l];
                        if !left[s..s + l].iter().any(|x| *x) {
                            continue;
                        }
                        let ok = match mode {
                            Use::Once => taken.run(pool, win),
                            Use::Presence => pool.runs(win) > 0,
                        };
                        if ok {
                            for x in &mut left[s..s + l] {
                                if *x {
                                    *x = false;
                                    n += w;
                                }
                            }
                        }
                    }
                }
            }
        }
        n
    }
}

impl State {
    /// Covers the data left that are the port's seeded GUIDs (`port`, from [`port_guids`]); returns how much (weighed).
    fn cover_port(&mut self, guids: &[Option<(String, String)>], port: &HashSet<String>) -> usize {
        let mut n = 0;
        for ((left, w), g) in self.left.iter_mut().zip(&self.w).zip(guids) {
            if let (Some((_, g)), [x]) = (g, left.as_mut_slice())
                && *x
                && port.contains(g)
            {
                *x = false;
                n += *w as usize;
            }
        }
        n
    }
}

/// Where the data a derived body writes comes from.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Provenance {
    /// Data of the partition its body's bases do not cover (the body writes them).
    pub written: usize,
    /// Of those, the data a proven PC / Xbox candidate covers, by the candidate's kind (`ported-same`, ...).
    pub from: BTreeMap<String, usize>,
    /// Of those, the data no proven candidate covers that the Linux world does: Linux-only.
    pub linux_only: usize,
    /// Of those, the data in neither (the Xbox world route's own).
    pub other: usize,
    /// The first few Linux-only data, rendered (at most [`SAMPLE`]).
    pub sample: Vec<String>,
}

/// The Linux world a body's data are checked against.
pub enum Linux<'p> {
    /// The target itself (the Linux mode): every datum no candidate covers is Linux-only.
    Target,
    /// A pool of the Linux world's partitions (the Xbox mode: every partition of the reference bundle, under any
    /// name), matched by presence.
    Pool(&'p Pool),
}

/// The [`Provenance`] of partition `data` (entry `name`) written by a body on `bases` (indexes into `cands`), with every
/// proven candidate `cands` (kind, bytes), the port's seeded GUIDs, and the Linux world `linux`.
///
/// # Errors
/// The target does not read (the caller refuses the body: fail closed).
pub fn provenance(
    data: &[u8],
    name: &str,
    bases: &[usize],
    cands: &[(&str, &[u8])],
    linux: &Linux<'_>,
) -> Result<Provenance, String> {
    let items = data_items(data, false).ok_or("the partition does not read as a dbx tree")?;
    let mut st = State::new(&items);
    // a candidate that does not read covers nothing (stricter, not looser)
    let pool_of = |k: usize| {
        cands
            .get(k)
            .and_then(|c| Pool::of(std::iter::once(c.1)))
            .unwrap_or_default()
    };
    let base_pool = Pool::of(bases.iter().filter_map(|&k| cands.get(k).map(|c| c.1))).unwrap_or_default();
    st.cover(&items, &base_pool, Use::Once);
    drop(base_pool);
    let mut p = Provenance {
        written: st.remaining(),
        ..Provenance::default()
    };
    for k in (0..cands.len()).filter(|k| !bases.contains(k)) {
        if st.remaining() == 0 {
            break;
        }
        let n = st.cover(&items, &pool_of(k), Use::Once);
        if n > 0 {
            let kind = cands.get(k).map_or("", |c| c.0);
            *p.from
                .entry(kind.split('+').next().unwrap_or(kind).to_owned())
                .or_default() += n;
        }
    }
    // the port's own data: seeded GUIDs, recomputed from the GUIDs the target and the candidates hold
    if st.remaining() > 0 {
        let guids = guid_items(data, &items);
        if guids.iter().any(Option::is_some) {
            let mut olds = guids_in(data);
            for c in cands {
                olds.extend(guids_in(c.1));
            }
            // round ONS-COMPACT-1: the Xbox-world LevelData no longer keeps the Linux world's unused strings, among
            // them the GUIDs its seeds were made from; the Linux world's partition of the same name holds them
            if let Some(g) = match linux {
                Linux::Pool(pool) => pool.guids.get(&name.to_ascii_lowercase()),
                Linux::Target => None,
            } {
                olds.extend(g.iter().cloned());
            }
            let prefixes: HashSet<String> = guids.iter().flatten().map(|x| x.0.clone()).collect();
            let n = st.cover_port(&guids, &port_guids(name, &olds, &prefixes));
            if n > 0 {
                *p.from.entry("port-made".to_owned()).or_default() += n;
            }
        }
    }
    let before = st.left.clone();
    match linux {
        Linux::Target => {
            p.linux_only = st.remaining();
            for v in &mut st.left {
                v.fill(false);
            }
        }
        Linux::Pool(pool) => {
            p.linux_only = st.cover(&items, pool, Use::Presence);
            p.other = st.remaining();
        }
    }
    // the Linux-only data: left before the Linux stage, covered by it
    let mut want = Vec::new();
    'outer: for (i, (b, a)) in before.iter().zip(&st.left).enumerate() {
        for (e, (x, y)) in b.iter().zip(a).enumerate() {
            if *x && !*y {
                want.push((i, e));
                if want.len() >= SAMPLE {
                    break 'outer;
                }
            }
        }
    }
    p.sample = render(data, &items, &want);
    Ok(p)
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use frostbite_core::dbx::edit::{EditDbx, varint_bytes};

    /// A synthetic partition (no EA data): fields `F<k>` of one 4-byte number each, list fields `L` of 2-byte
    /// numbers, then whatever `more` adds under the partition.
    fn build(values: &[u32], lists: &[&[u16]], more: impl FnOnce(&mut EditDbx, NodeId)) -> Vec<u8> {
        let mut d = EditDbx::new();
        d.intern(b"");
        let p = d.new_node(b"partition", CONTAINER, &[(b"guid", b"G")], b"", vec![]);
        d.roots_mut().push(p);
        for (k, v) in values.iter().enumerate() {
            let mut raw = varint_bytes(1);
            raw.extend(varint_bytes(4));
            raw.extend_from_slice(&v.to_be_bytes());
            let name = format!("F{k}");
            let f = d.new_node(b"field", NUMBERS, &[(b"name", name.as_bytes())], b"", raw);
            d.children_mut(p).unwrap().push(f);
        }
        for list in lists.iter().filter(|l| !l.is_empty()) {
            let mut raw = varint_bytes(list.len() as u32);
            raw.extend(varint_bytes(2));
            for v in *list {
                raw.extend_from_slice(&v.to_be_bytes());
            }
            let f = d.new_node(b"field", NUMBERS, &[(b"name", b"L")], b"", raw);
            d.children_mut(p).unwrap().push(f);
        }
        more(&mut d, p);
        d.write().unwrap()
    }

    fn part(values: &[u32], list: &[u16]) -> Vec<u8> {
        build(values, &[list], |_, _| {})
    }

    fn prov(t: &[u8], cands: &[&[u8]]) -> Provenance {
        let c: Vec<(&str, &[u8])> = cands.iter().map(|b| ("stock-same", *b)).collect();
        provenance(t, "", &[0], &c, &Linux::Target).unwrap()
    }

    #[test]
    fn a_value_repeated_past_its_candidate_count_is_written() {
        // the base holds the value 7 once (F0); the target holds it 300 times: 299 are written, with their names
        let b = part(&[7], &[]);
        let t = part(&[7; 300], &[]);
        let p = prov(&t, &[&b]);
        // 299 values and 299 names (F1..F299)
        assert_eq!((p.written, p.linux_only), (598, 598));
        assert_eq!(p.sample.len(), SAMPLE);
    }

    #[test]
    fn small_int_lists_count_by_ordered_runs() {
        let known: Vec<u16> = (0..64).collect();
        let b = part(&[], &known);
        // the same list: covered whole
        assert_eq!(prov(&part(&[], &known), &[&b]).written, 0);
        // a list of known values in another order: every element is written, though each value is in the base
        let mut shuffled = known.clone();
        shuffled.reverse();
        let p = prov(&part(&[], &shuffled), &[&b]);
        assert_eq!(p.linux_only, 64);
        // a list with one value changed: the runs around it are not covered, the rest is
        let mut one = known.clone();
        one[32] = 999;
        let p = prov(&part(&[], &one), &[&b]);
        assert!(p.linux_only >= 1 && p.linux_only <= 2 * RUN, "{p:?}");
        // a one-element list is covered only by a whole list
        assert_eq!(prov(&part(&[], &[5]), &[&b]).linux_only, 1);
    }

    #[test]
    fn the_check_fails_closed() {
        let b = part(&[1, 2, 3], &[]);
        // a target that does not read is an error, not an empty count
        let e = provenance(b"not a dbx", "", &[0], &[("stock-same", b.as_slice())], &Linux::Target).unwrap_err();
        assert!(e.contains("does not read"));
        // a Linux world that does not read is no pool at all
        assert!(Pool::of([b"junk".as_slice()].into_iter()).is_none());
        // the Xbox mode: data the Linux world holds under another partition are Linux-only all the same
        let t = part(&[1, 2, 3, 40, 41], &[]);
        let other = part(&[40, 41], &[]);
        let pool = Pool::of([other.as_slice()].into_iter()).unwrap();
        let p = provenance(&t, "", &[0], &[("stock-same", b.as_slice())], &Linux::Pool(&pool)).unwrap();
        assert_eq!((p.linux_only, p.other), (2, 2));
    }

    #[test]
    fn a_candidate_run_covers_one_written_run() {
        // review finding R4-S1: the base holds the list L once; the target writes it in three fields, then as one
        // list repeating it three times: one occurrence is covered each time, the rest is written
        let l: &[u16] = &[3, 1, 4, 1, 5, 9, 2, 6];
        let b = part(&[], l);
        let p = prov(&build(&[], &[l, l, l], |_, _| {}), &[&b]);
        // two lists of eight, and the two names `L` the base holds once
        assert_eq!(p.linux_only, 2 * 8 + 2, "{p:?}");
        let rep: Vec<u16> = l.iter().chain(l).chain(l).copied().collect();
        let p = prov(&part(&[], &rep), &[&b]);
        assert_eq!(p.linux_only, 16, "{p:?}");
        // a whole-list match uses up the runs of the list it takes: no run of it covers anything after
        let long: Vec<u16> = (0..20).collect();
        let b = part(&[], &long);
        let p = prov(&build(&[], &[&long, &long[2..10]], |_, _| {}), &[&b]);
        assert_eq!(p.linux_only, 8 + 1, "{p:?}");
    }

    #[test]
    fn the_linux_world_counts_by_presence() {
        // review finding R4-S2: the Linux world holds the value V once; the target repeats it 300 times and no
        // candidate holds it: every occurrence is Linux-only, none is the route's own
        let b = part(&[], &[]);
        let world = part(&[77], &[]);
        let pool = Pool::of([world.as_slice()].into_iter()).unwrap();
        let t = part(&[77; 300], &[]);
        let p = provenance(&t, "", &[0], &[("stock-same", b.as_slice())], &Linux::Pool(&pool)).unwrap();
        // the 300 values and the name F0; the names F1..F299 are in neither
        assert_eq!((p.linux_only, p.other), (301, 299), "{p:?}");
        // a list the Linux world holds once, written twice: both copies are Linux-only
        let l: &[u16] = &[9, 8, 7, 6, 5, 4, 3, 2, 1];
        let world = part(&[], l);
        let pool = Pool::of([world.as_slice()].into_iter()).unwrap();
        let t = build(&[], &[l, l], |_, _| {});
        let p = provenance(&t, "", &[0], &[("stock-same", b.as_slice())], &Linux::Pool(&pool)).unwrap();
        assert_eq!(p.linux_only, 2 * 9 + 2, "{p:?}");
    }

    #[test]
    fn data_are_weighed_by_their_bytes() {
        // review finding R4-S3: on a proven base, a long text, raw bytes after the tree and unused strings count
        // per four bytes, not one each
        let b = part(&[1, 2], &[]);
        let long = vec![b'x'; 300];
        let t = build(&[1, 2], &[], |d, p| {
            let f = d.new_node(b"field", TEXT, &[(b"name", b"T")], &long, vec![]);
            d.children_mut(p).unwrap().push(f);
            d.intern(&[b'u'; 400]);
            d.intern(&[b'v'; 400]);
            let mut tail = vec![0u8];
            tail.extend([0xAB; 1000]);
            d.set_trailing(tail);
        });
        let p = prov(&t, &[&b]);
        // the name T (1), the text (75), two unused strings (100 each), the tail (at least 250)
        assert!(
            p.linux_only >= 1 + 75 + 200 + 250 && p.linux_only <= 1 + 75 + 200 + 251,
            "{p:?}"
        );
        assert!(p.sample.iter().any(|s| s.starts_with("tail:")), "{p:?}");
        assert!(p.sample.iter().any(|s| s.starts_with("unused string")), "{p:?}");
        // the same bytes in a candidate cover them
        let p = prov(&t, &[&b, &t]);
        assert_eq!(p.linux_only, 0, "{p:?}");
        // a number list of 16-byte words (raw bytes to the `#` form) counts four per element
        let t = build(&[1, 2], &[], |d, p| {
            let mut raw = varint_bytes(2);
            raw.extend(varint_bytes(16));
            raw.extend([7u8; 32]);
            let f = d.new_node(b"field", NUMBERS, &[(b"name", b"W")], b"", raw);
            d.children_mut(p).unwrap().push(f);
        });
        assert_eq!(prov(&t, &[&b]).linux_only, 2 * 4 + 1);
    }

    #[test]
    fn the_run_index_counts_occurrences() {
        let a = part(&[], &[1, 2, 3, 1, 2, 3, 1, 2]);
        let p = Pool::of([a.as_slice()].into_iter()).unwrap();
        let v = |x: &[u16]| -> Vec<u64> {
            x.iter()
                .map(|n| hv(NUMBERS, &2u32.to_le_bytes(), &n.to_be_bytes()))
                .collect()
        };
        assert_eq!(p.runs(&v(&[1, 2])), 3);
        assert_eq!(p.runs(&v(&[1, 2, 3])), 2);
        assert_eq!(p.runs(&v(&[3, 1, 2, 3, 1, 2])), 1);
        assert_eq!(p.runs(&v(&[2, 1])), 0);
    }

    #[test]
    fn the_ports_seeded_guids_are_the_ports() {
        // round ONS-FIX-4: a reference to a GUID the port seeds from a GUID the candidates hold is port-made, not Linux
        // data; any other GUID is not
        let old = "736CC72D-01DE-11E0-ABA9-CC78FD21FD3A";
        let b = build(&[], &[], |d, p| {
            let f = d.new_node(
                b"field",
                TEXT,
                &[(b"name", b"Old")],
                format!("objects/sp/a/{old}").as_bytes(),
                vec![],
            );
            d.children_mut(p).unwrap().push(f);
        });
        let seeded = uuid5(&format!("opfor-soldier:objects/opfor/a:{old}")).to_ascii_lowercase();
        let mode = uuid5(&format!("opfor:gamemodes/onslaught:{old}"));
        let t = build(&[], &[], |d, p| {
            let f = d.new_node(
                b"field",
                TEXT,
                &[(b"name", b"Old")],
                format!("objects/sp/a/{old}").as_bytes(),
                vec![],
            );
            d.children_mut(p).unwrap().push(f);
            for (k, v) in [
                format!("objects/opfor/a/{seeded}"),
                mode.clone(),
                "objects/opfor/a/00000000-1111-2222-3333-444444444444".to_owned(),
            ]
            .iter()
            .enumerate()
            {
                let r = format!("R{k}");
                let f = d.new_node(
                    b"field",
                    CONTAINER,
                    &[(b"name", r.as_bytes()), (b"ref", v.as_bytes())],
                    b"",
                    vec![],
                );
                d.children_mut(p).unwrap().push(f);
            }
        });
        let p = prov(&t, &[&b]);
        assert_eq!(p.from.get("port-made"), Some(&2), "{p:?}");
        // the three names and the unseeded reference
        assert_eq!(p.linux_only, 4, "{p:?}");
        // a partition's own seeded GUID (`opfor:<name>`) too
        let own = uuid5("opfor:levels/x");
        let t = build(&[], &[], |d, p| {
            let f = d.new_node(b"field", CONTAINER, &[(b"ref", own.as_bytes())], b"", vec![]);
            d.children_mut(p).unwrap().push(f);
        });
        let c: Vec<(&str, &[u8])> = vec![("stock-same", b.as_slice())];
        let p = provenance(&t, "Levels/X.dbx", &[0], &c, &Linux::Target).unwrap();
        assert_eq!((p.from.get("port-made"), p.linux_only), (Some(&1), 0), "{p:?}");
    }

    #[test]
    fn the_linux_world_names_the_seeds_old_guids() {
        // round ONS-COMPACT-1: a target whose table no longer holds the old GUID (compacted) and no candidate holding
        // it: the Linux world's partitions (the Xbox mode's pool) still name it, so the seeds stay port-made there
        let old = "736CC72D-01DE-11E0-ABA9-CC78FD21FD3A";
        let linux = build(&[], &[], |d, root| {
            let f = d.new_node(
                b"field",
                TEXT,
                &[(b"name", b"Old")],
                format!("objects/sp/a/{old}").as_bytes(),
                vec![],
            );
            d.children_mut(root).unwrap().push(f);
        });
        let seeded = uuid5(&format!("opfor-soldier:objects/opfor/a:{old}")).to_ascii_lowercase();
        let mode = uuid5(&format!("opfor:gamemodes/onslaught:{old}"));
        let compact = build(&[], &[], |d, root| {
            for (k, v) in [format!("objects/opfor/a/{seeded}"), mode.clone()].iter().enumerate() {
                let name = format!("R{k}");
                let f = d.new_node(
                    b"field",
                    CONTAINER,
                    &[(b"name", name.as_bytes()), (b"ref", v.as_bytes())],
                    b"",
                    vec![],
                );
                d.children_mut(root).unwrap().push(f);
            }
        });
        let empty = build(&[], &[], |_, _| {});
        let only: Vec<(&str, &[u8])> = vec![("stock-same", empty.as_slice())];
        let got = provenance(&compact, "", &[0], &only, &Linux::Target).unwrap();
        assert_eq!(got.from.get("port-made"), None, "{got:?}");
        let (pool, bad) = Pool::of_each(std::iter::once(("Levels/X.dbx", linux.as_slice())));
        assert_eq!(bad, 0);
        let got = provenance(&compact, "Levels/X.dbx", &[0], &only, &Linux::Pool(&pool)).unwrap();
        assert_eq!(got.from.get("port-made"), Some(&2), "{got:?}");
        // only the partition of the same name counts: another one's GUIDs make no seeds here
        let got = provenance(&compact, "Levels/Y.dbx", &[0], &only, &Linux::Pool(&pool)).unwrap();
        assert_eq!(got.from.get("port-made"), None, "{got:?}");
    }
}
