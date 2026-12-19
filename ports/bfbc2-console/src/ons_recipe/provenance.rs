//! Where the data a derived `dbx` body writes comes from (round ONS-FIX-2, the strict cap rule, and round ONS-FIX-3,
//! review findings R3-S2 and R3-S4): the player's PC / Xbox candidates, the Linux world, or neither.
//!
//! A partition's data are its attribute values, text strings, other values and number lists. A single datum (an
//! attribute value, a text, a scalar) is matched as a multiset: each occurrence in a pool covers at most one
//! occurrence written, so a value the body repeats more often than a candidate holds it is not covered past that. A
//! number list is matched whole (as a multiset of lists) or else element by element, where an element is covered only
//! when a run of [`RUN`] elements around it (the whole list when shorter, at least two) occurs in the same order in a
//! list of the pool. A one-element list is covered only by a whole list. Lists that do not read as lists, and every
//! other datum, count as one each.
//!
//! The check fails closed: a target that does not read, or a Linux world that does not all read, is reported as such
//! and the caller refuses the body.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::Hasher;

use frostbite_core::dbx::edit::NodeId;
use frostbite_core::dbx::{CONTAINER, NUMBERS, TEXT};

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

/// One datum of a partition.
#[derive(Debug, Clone)]
enum Datum {
    One(u64),
    /// A number list: its whole payload's hash and each element's.
    List {
        whole: u64,
        vals: Vec<u64>,
    },
}

impl Datum {
    fn len(&self) -> usize {
        match self {
            Self::One(_) => 1,
            Self::List { vals, .. } => vals.len(),
        }
    }
}

/// Where a datum sits, to render it.
#[derive(Debug, Clone, Copy)]
struct At {
    node: NodeId,
    /// The attribute's index, or `None` for the element's value.
    attr: Option<usize>,
}

/// A partition's data in file order, with where each sits. `None` for a partition that does not read as a binary
/// partition with a root.
fn data_items(data: &[u8]) -> Option<Vec<(Datum, At)>> {
    // only a binary partition with a root reads: anything else would be an empty set, and count as nothing
    if !frostbite_core::dbx::is_binary(data) {
        return None;
    }
    let tree = frostbite_core::dbxedit::read(data).ok()?;
    if tree.roots().is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for &root in tree.roots() {
        for node in tree.walk(root) {
            for (k, (_, v)) in tree.attributes(node).enumerate() {
                out.push((Datum::One(hv(0xFF, v, &[])), At { node, attr: Some(k) }));
            }
            let at = At { node, attr: None };
            match tree.kind(node) {
                CONTAINER => {}
                TEXT => out.push((Datum::One(hv(TEXT, tree.text(node).unwrap_or_default(), &[])), at)),
                NUMBERS => {
                    let raw = tree.payload(node);
                    match frostbite_core::dbx::edit::numbers_of(raw) {
                        Some((size, vals)) => {
                            let vals = vals.into_iter().map(|v| hv(NUMBERS, &size.to_le_bytes(), v)).collect();
                            out.push((
                                Datum::List {
                                    whole: hv(0xFE, raw, &[]),
                                    vals,
                                },
                                at,
                            ));
                        }
                        None => out.push((Datum::One(hv(NUMBERS, raw, &[])), at)),
                    }
                }
                k => out.push((Datum::One(hv(k, tree.payload(node), &[])), at)),
            }
        }
    }
    Some(out)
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
    want.iter()
        .filter_map(|&(i, e)| {
            let (_, at) = items.get(i)?;
            let n = at.node;
            let tag = String::from_utf8_lossy(tree.tag(n));
            let field = String::from_utf8_lossy(tree.attr(n, b"name").unwrap_or_default());
            Some(match at.attr {
                Some(k) => {
                    let (a, v) = tree.attributes(n).nth(k)?;
                    format!("{tag} {}={}", String::from_utf8_lossy(a), String::from_utf8_lossy(v))
                }
                None => match tree.kind(n) {
                    TEXT => format!(
                        "{tag} {field}: \"{}\"",
                        String::from_utf8_lossy(tree.text(n).unwrap_or_default())
                    ),
                    NUMBERS => {
                        let raw = tree.payload(n);
                        let v = frostbite_core::dbx::edit::numbers_of(raw)
                            .and_then(|(_, v)| v.get(e).map(|x| hex(x)))
                            .unwrap_or_else(|| hex(raw));
                        format!("{tag} {field}: #{v} (element {e})")
                    }
                    k => format!("{tag} {field}: kind {k} {}", hex(tree.payload(n))),
                },
            })
        })
        .collect()
}

/// Data to match against: counts of single data and of whole lists, and the lists' elements for runs.
#[derive(Default)]
pub struct Pool {
    ones: HashMap<u64, u32>,
    lists: HashMap<u64, u32>,
    elems: Vec<Vec<u64>>,
    grams: RefCell<HashMap<usize, HashSet<u64>>>,
}

impl Pool {
    /// A pool of some partitions' data; `None` when one of them does not read.
    pub fn of<'d>(parts: impl Iterator<Item = &'d [u8]>) -> Option<Self> {
        let mut p = Self::default();
        for d in parts {
            p.add(data_items(d)?);
        }
        Some(p)
    }

    /// A pool of every partition that reads, and how many did not (the caller fails closed on those).
    pub fn of_each<'d>(parts: impl Iterator<Item = &'d [u8]>) -> (Self, usize) {
        let mut p = Self::default();
        let mut bad = 0;
        for d in parts {
            match data_items(d) {
                Some(items) => p.add(items),
                None => bad += 1,
            }
        }
        (p, bad)
    }

    fn add(&mut self, items: Vec<(Datum, At)>) {
        for (d, _) in items {
            match d {
                Datum::One(h) => *self.ones.entry(h).or_default() += 1,
                Datum::List { whole, vals } => {
                    *self.lists.entry(whole).or_default() += 1;
                    if vals.len() > 1 {
                        self.elems.push(vals);
                    }
                }
            }
        }
    }

    /// Whether the run `w` (2 to [`RUN`] elements) occurs in order in a list of the pool.
    fn has_run(&self, w: &[u64]) -> bool {
        let l = w.len();
        let mut g = self.grams.borrow_mut();
        let set = g.entry(l).or_insert_with(|| {
            let mut s = HashSet::new();
            for v in &self.elems {
                for x in v.windows(l) {
                    s.insert(gram(x));
                }
            }
            s
        });
        set.contains(&gram(w))
    }
}

/// What one body has taken from a pool so far (each occurrence covers one datum written).
#[derive(Default)]
struct Taken {
    ones: HashMap<u64, u32>,
    lists: HashMap<u64, u32>,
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

    fn list(&mut self, p: &Pool, h: u64) -> bool {
        let have = p.lists.get(&h).copied().unwrap_or(0);
        let used = self.lists.entry(h).or_default();
        if *used < have {
            *used += 1;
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
}

impl State {
    fn new(items: &[(Datum, At)]) -> Self {
        Self {
            left: items.iter().map(|(d, _)| vec![true; d.len()]).collect(),
        }
    }

    fn remaining(&self) -> usize {
        self.left.iter().map(|v| v.iter().filter(|x| **x).count()).sum()
    }

    /// Covers what `pool` holds of the data still left; returns how many were covered.
    fn cover(&mut self, items: &[(Datum, At)], pool: &Pool) -> usize {
        let mut taken = Taken::default();
        let mut n = 0;
        for ((d, _), left) in items.iter().zip(self.left.iter_mut()) {
            if !left.iter().any(|x| *x) {
                continue;
            }
            match d {
                Datum::One(h) => {
                    if taken.one(pool, *h) {
                        left[0] = false;
                        n += 1;
                    }
                }
                Datum::List { whole, vals } => {
                    if left.iter().all(|x| *x) && taken.list(pool, *whole) {
                        n += vals.len();
                        left.fill(false);
                        continue;
                    }
                    let l = vals.len().min(RUN);
                    if l < 2 {
                        continue;
                    }
                    for s in 0..=vals.len() - l {
                        let w = &vals[s..s + l];
                        if left[s..s + l].iter().any(|x| *x) && pool.has_run(w) {
                            for x in &mut left[s..s + l] {
                                if *x {
                                    *x = false;
                                    n += 1;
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
    /// name).
    Pool(&'p Pool),
}

/// The [`Provenance`] of partition `data` written by a body on `bases` (indexes into `cands`), with every proven
/// candidate `cands` (kind, bytes) and the Linux world `linux`.
///
/// # Errors
/// The target does not read (the caller refuses the body: fail closed).
pub fn provenance(
    data: &[u8],
    bases: &[usize],
    cands: &[(&str, &[u8])],
    linux: &Linux<'_>,
) -> Result<Provenance, String> {
    let items = data_items(data).ok_or("the partition does not read as a dbx tree")?;
    let mut st = State::new(&items);
    // a candidate that does not read covers nothing (stricter, not looser)
    let pool_of = |k: usize| {
        cands
            .get(k)
            .and_then(|c| Pool::of(std::iter::once(c.1)))
            .unwrap_or_default()
    };
    let base_pool = Pool::of(bases.iter().filter_map(|&k| cands.get(k).map(|c| c.1))).unwrap_or_default();
    st.cover(&items, &base_pool);
    drop(base_pool);
    let mut p = Provenance {
        written: st.remaining(),
        ..Provenance::default()
    };
    for k in (0..cands.len()).filter(|k| !bases.contains(k)) {
        if st.remaining() == 0 {
            break;
        }
        let n = st.cover(&items, &pool_of(k));
        if n > 0 {
            let kind = cands.get(k).map_or("", |c| c.0);
            *p.from
                .entry(kind.split('+').next().unwrap_or(kind).to_owned())
                .or_default() += n;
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
            p.linux_only = st.cover(&items, pool);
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

    /// A synthetic partition (no EA data): fields `F<k>` of one 4-byte number each, and one list field `L` of
    /// 2-byte numbers.
    fn part(values: &[u32], list: &[u16]) -> Vec<u8> {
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
        if !list.is_empty() {
            let mut raw = varint_bytes(list.len() as u32);
            raw.extend(varint_bytes(2));
            for v in list {
                raw.extend_from_slice(&v.to_be_bytes());
            }
            let f = d.new_node(b"field", NUMBERS, &[(b"name", b"L")], b"", raw);
            d.children_mut(p).unwrap().push(f);
        }
        d.write().unwrap()
    }

    fn prov(t: &[u8], cands: &[&[u8]]) -> Provenance {
        let c: Vec<(&str, &[u8])> = cands.iter().map(|b| ("stock-same", *b)).collect();
        provenance(t, &[0], &c, &Linux::Target).unwrap()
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
        let e = provenance(b"not a dbx", &[0], &[("stock-same", b.as_slice())], &Linux::Target).unwrap_err();
        assert!(e.contains("does not read"));
        // a Linux world that does not read is no pool at all
        assert!(Pool::of([b"junk".as_slice()].into_iter()).is_none());
        // the Xbox mode: data the Linux world holds under another partition are Linux-only all the same
        let t = part(&[1, 2, 3, 40, 41], &[]);
        let other = part(&[40, 41], &[]);
        let pool = Pool::of([other.as_slice()].into_iter()).unwrap();
        let p = provenance(&t, &[0], &[("stock-same", b.as_slice())], &Linux::Pool(&pool)).unwrap();
        assert_eq!((p.linux_only, p.other), (2, 2));
    }
}
