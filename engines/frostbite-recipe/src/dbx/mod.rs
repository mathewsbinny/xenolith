//! The `dbx` op (round ONS-PORT-01c): a DBX partition described as a delta against base partitions the player owns
//! (a stock PC partition, a ported Xbox one, an entry made earlier in the same target; one, two, or none), derived
//! from the reference and applied byte for byte.
//!
//! A delta describes the *whole* output, so applying it reproduces every byte of the reference: the header's two free
//! words, the string table in its stored order (runs of a base's strings, new strings as text or as the seed of a port
//! GUID), and the tree, where each element is a run of a base's elements copied (their string indexes remapped), a
//! base container kept with a new head and its children described again, or a new element written out. The order of
//! the string table is part of the output (ONS-RESTORE-1: three level partitions differed only in their external
//! references' order), and is carried as it is.
//!
//! A second base (`also`) serves partitions the port merged from two (a level partition: the console's, with the PC
//! world's instances): its instances are copied or kept beside the first base's.
//!
//! The body's syntax is in xenolith's `docs/reference/recipe-format.md` ("The `dbx` op"). [`derive`] checks its
//! output by applying it before it hands it back.
//!
//! Partitions whose content came from DICE's Linux server files (stage 2) are carried as values only (the user's
//! ruling of 2026-12-18): a body marked `origin linux` may hold numbers, strings and references, never raw bytes
//! ([`values_only`]); [`derive`] and [`apply`] refuse one that does not.

#![allow(
    clippy::many_single_char_names,
    reason = "b / t are a base and the target throughout, k a base's number, m a string map, n an element"
)]

mod doc;
pub mod guid;
mod token;

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::io::Write;

use frostbite_core::dbx::edit::NodeId;
use frostbite_core::dbx::{CONTAINER, TEXT};
use xenolith_recipe::text::Entry;
use xenolith_recipe::{OpCx, OpHandler};

pub use doc::partition_guids;
use doc::{Doc, ONode, Out, fresh_area, kids};
pub use guid::uuid5;

/// The op kind.
pub const KIND: &str = "dbx";

/// The largest number list a values-only body may hold (a longer one is a blob in all but name).
pub const MAX_VALUES: usize = 256;

/// The most values a Linux-origin body may hold in all (the user's ruling of 2026-12-18 on review finding B2: the cap
/// is per file, not per list): a body over it is not a dbx op; its partition is made another way (the Xbox route,
/// a computed op) or stays a `run` op.
pub const MAX_BODY_VALUES: usize = 256;

/// The most bases a body may name (`base` and `also` lines).
pub const MAX_BASES: usize = 4;

/// The longest new string a values-only body may add (bytes, as stored; a GUID text is 36): a longer one is a blob in
/// all but name.
pub const MAX_STRING_BYTES: usize = 256;

/// The most zero bytes `strings fresh pad <n>` may add after a fresh string table (64 KiB): a larger value is refused
/// rather than allocated.
pub const MAX_PAD: usize = 64 << 10;

/// Where a delta's base comes from (its `base` or `also` line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaseRef {
    /// No base (`base new` only): every element is written out.
    New,
    /// An entry of a recipe source: `(source id, entry name)`.
    Source(String, String),
    /// An entry made earlier in the same target (`=<name>`).
    Staged(String),
}

impl BaseRef {
    /// The line's argument.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::New => "new".into(),
            Self::Source(s, n) => format!("{s}:{n}"),
            Self::Staged(n) => format!("={n}"),
        }
    }

    /// Reads a `base` / `also` line's argument.
    ///
    /// # Errors
    /// Not `new`, `=<name>` or `<source id>:<name>`.
    pub fn parse(s: &str) -> Result<Self, String> {
        if s == "new" {
            return Ok(Self::New);
        }
        if let Some(n) = s.strip_prefix('=') {
            return Ok(Self::Staged(n.to_owned()));
        }
        match s.split_once(':') {
            Some((src, n)) if !src.is_empty() && !n.is_empty() => Ok(Self::Source(src.to_owned(), n.to_owned())),
            _ => Err(format!("a bad base: {s}")),
        }
    }
}

/// What [`derive`] is told.
#[derive(Debug, Clone)]
pub struct DeriveOptions<'a> {
    /// The partition's entry name in the target (`Levels/ONS_MP_002/x.dbx`): the GUID seeds use it.
    pub name: &'a str,
    /// The bases, one per partition given to [`derive`] (none: `base new`).
    pub bases: Vec<BaseRef>,
    /// The partition's content came from DICE's Linux server files: values only.
    pub linux: bool,
}

/// What a delta holds, counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    /// Elements copied from a base (each run's elements and their subtrees).
    pub copied: usize,
    /// Copy lines (runs).
    pub runs: usize,
    /// Base containers kept with their children described again.
    pub kept: usize,
    /// Elements written out (subtrees included).
    pub written: usize,
    /// Strings taken from a base (in runs).
    pub base_strings: usize,
    /// String run lines.
    pub string_runs: usize,
    /// New strings written as text.
    pub new_strings: usize,
    /// New strings written as a GUID seed.
    pub seeded_strings: usize,
    /// The body's lines.
    pub lines: usize,
    /// The body's bytes (LF ends).
    pub bytes: usize,
}

/// A derived delta.
#[derive(Debug, Clone)]
pub struct Delta {
    /// The body's lines (`@<id> dbx` ... `@end` go around them).
    pub lines: Vec<String>,
    /// Its counts.
    pub stats: Stats,
}

/// A base's number in a line: none for the first, `<k>:` for the others (1-based).
fn tag_of(k: usize) -> String {
    if k == 0 { String::new() } else { format!("{}:", k + 1) }
}

/// `[<k>:]<rest>`: the base (0-based) and the rest.
fn split_base(s: &str) -> Result<(usize, &str), String> {
    match s.split_once(':') {
        Some((k, rest)) => {
            let k: usize = k.parse().map_err(|_| format!("a bad base number: {s}"))?;
            if !(2..=MAX_BASES).contains(&k) {
                return Err(format!("a bad base number: {s}"));
            }
            Ok((k - 1, rest))
        }
        None => Ok((0, s)),
    }
}

// ---------------------------------------------------------------- strings

/// Where each string of the output table comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Src {
    Base(usize, usize),
    New,
}

/// A base-to-output string map: a base string in a run goes to its first place in the output; any other to the first
/// output string of the same text (none: an element using it cannot be copied).
fn base_map(k: usize, base: &[Vec<u8>], first: &HashMap<&[u8], u32>, src: &[Src]) -> Vec<Option<u32>> {
    let mut m = vec![None; base.len()];
    for (i, s) in src.iter().enumerate() {
        if let Src::Base(sk, b) = *s
            && sk == k
            && let Some(slot) = m.get_mut(b)
            && slot.is_none()
        {
            *slot = Some(i as u32);
        }
    }
    for (b, slot) in m.iter_mut().enumerate() {
        if slot.is_none() {
            *slot = base.get(b).and_then(|s| first.get(s.as_slice()).copied());
        }
    }
    m
}

fn first_index(strings: &[Vec<u8>]) -> HashMap<&[u8], u32> {
    let mut f = HashMap::with_capacity(strings.len());
    for (i, s) in strings.iter().enumerate() {
        f.entry(s.as_slice()).or_insert(i as u32);
    }
    f
}

fn remap_text(p: &[u8], m: &[Option<u32>]) -> Option<Vec<u8>> {
    let mut pos = 0;
    let idx = frostbite_core::varint::read_i32(p, &mut pos)? as u32;
    let to = (*m.get(idx as usize)?)?;
    if to == idx && token::text_index(p).is_none() {
        // a varint stored longer than it needs, kept while its index does not move
        return Some(p.to_vec());
    }
    Some(token::text_payload(to))
}

/// A base element as the output holds it (strings remapped); `None` when a string has no place in the output.
fn remap_node(d: &Doc, n: NodeId, m: &[Option<u32>]) -> Option<ONode> {
    let t = &d.tree;
    let map = |i: u32| m.get(i as usize).copied().flatten();
    let attrs = t
        .attr_ids(n)
        .iter()
        .map(|&(k, v)| Some((map(k)?, map(v)?)))
        .collect::<Option<Vec<_>>>()?;
    let kind = t.kind(n);
    let payload = if kind == TEXT {
        remap_text(t.payload(n), m)?
    } else {
        t.payload(n).to_vec()
    };
    let children = match t.children(n) {
        Some(c) => Some(c.iter().map(|&x| remap_node(d, x, m)).collect::<Option<Vec<_>>>()?),
        None => None,
    };
    Some(ONode {
        tag: map(t.tag_id(n))?,
        kind,
        attrs,
        cbyte: t.container_byte(n),
        payload,
        children,
    })
}

fn own_node(d: &Doc, n: NodeId) -> ONode {
    let t = &d.tree;
    ONode {
        tag: t.tag_id(n),
        kind: t.kind(n),
        attrs: t.attr_ids(n).to_vec(),
        cbyte: t.container_byte(n),
        payload: t.payload(n).to_vec(),
        children: t.children(n).map(|c| c.iter().map(|&x| own_node(d, x)).collect()),
    }
}

/// The children lists a kept element's children are matched against: its own base's element's children; for the
/// other bases, the first root's children when the kept element is a root (a second base's instances join the
/// partition), else none.
fn child_ctx(bs: &[&Doc], k: usize, n: NodeId, depth: usize) -> Vec<Vec<NodeId>> {
    bs.iter()
        .enumerate()
        .map(|(j, b)| {
            if j == k {
                kids(&b.tree, n).to_vec()
            } else if depth == 0 {
                b.tree
                    .roots()
                    .first()
                    .map_or_else(Vec::new, |&r| kids(&b.tree, r).to_vec())
            } else {
                Vec::new()
            }
        })
        .collect()
}

// ---------------------------------------------------------------- derive

/// Derives the delta that makes `target` from `bases` (partitions' bytes, one per `o.bases`; none for `base new`), and
/// checks it by applying it.
///
/// # Errors
/// A partition that is not binary or cannot be read, a string area laid out neither as the base's nor as a fresh
/// table, a values-only body that holds raw bytes or a long number list, or a delta that does not reproduce `target`
/// (a defect: named).
#[expect(
    clippy::too_many_lines,
    reason = "the body's sections in their order: header, strings, tree, check"
)]
pub fn derive(bases: &[&[u8]], target: &[u8], o: &DeriveOptions<'_>) -> Result<Delta, String> {
    if bases.len() != o.bases.len() || bases.len() > MAX_BASES || o.bases.contains(&BaseRef::New) {
        return Err(format!(
            "{} base partitions for {} base lines (at most {MAX_BASES}; `new` stands alone)",
            bases.len(),
            o.bases.len()
        ));
    }
    let t = Doc::read(target).map_err(|e| format!("target: {e}"))?;
    let docs = bases
        .iter()
        .enumerate()
        .map(|(k, x)| Doc::read(x).map_err(|e| format!("base {}: {e}", k + 1)))
        .collect::<Result<Vec<_>, _>>()?;
    let bs: Vec<&Doc> = docs.iter().collect();
    let b0 = bs.first().copied();
    let mut stats = Stats::default();
    let mut lines = vec![format!(
        "base {}",
        o.bases.first().map_or_else(|| "new".into(), BaseRef::text)
    )];
    for r in o.bases.iter().skip(1) {
        lines.push(format!("also {}", r.text()));
    }
    if o.linux {
        lines.push("origin linux".into());
    }
    let default_w8 = 24 + t.area.len() as u32;
    if t.w8 != default_w8 {
        lines.push(format!("w8 {}", t.w8));
    }
    if t.head != b0.map_or(0, |b| b.head) {
        lines.push(format!("head {}", t.head));
    }
    if t.trailing() != b0.map_or(&[0u8][..], Doc::trailing) {
        lines.push(format!("tail {}", token::hex(t.trailing())));
    }
    // the string table
    let asis = b0.is_some_and(|b| b.area == t.area && b.strings == t.strings);
    let mut alias: HashMap<u32, Vec<u8>> = HashMap::new();
    let first = first_index(&t.strings);
    let m: Vec<Vec<Option<u32>>> = if asis {
        lines.push("strings asis".into());
        let mut m: Vec<Vec<Option<u32>>> = vec![(0..t.strings.len() as u32).map(Some).collect()];
        for (k, b) in bs.iter().enumerate().skip(1) {
            m.push(base_map(k, &b.strings, &first, &[]));
        }
        m
    } else {
        let fresh = fresh_area(&t.strings);
        let pad = if t.area == fresh {
            0
        } else if t.area.starts_with(&fresh) && t.area.get(fresh.len()..).is_some_and(|r| r.iter().all(|&x| x == 0)) {
            t.area.len() - fresh.len()
        } else {
            return Err("target: the string area is laid out neither as the base's nor as a fresh table".into());
        };
        lines.push(if pad == 0 {
            "strings fresh".into()
        } else {
            format!("strings fresh pad {pad}")
        });
        let mut by_text: HashMap<&[u8], (usize, usize)> = HashMap::new();
        for (k, b) in bs.iter().enumerate() {
            for (i, s) in b.strings.iter().enumerate() {
                by_text.entry(s.as_slice()).or_insert((k, i));
            }
        }
        let all: Vec<Vec<u8>> = bs.iter().flat_map(|b| b.strings.iter().cloned()).collect();
        let seeds = guid::Seeds::new(o.name, &all);
        let mut src = Vec::with_capacity(t.strings.len());
        let mut run: Option<(usize, usize, usize)> = None;
        let flush = |run: &mut Option<(usize, usize, usize)>, lines: &mut Vec<String>, st: &mut Stats| {
            if let Some((k, a, z)) = run.take() {
                let p = tag_of(k);
                lines.push(if a == z {
                    format!("s ={p}{a}")
                } else {
                    format!("s ={p}{a}..{z}")
                });
                st.string_runs += 1;
            }
        };
        for (ti, s) in t.strings.iter().enumerate() {
            let next = run.map(|(k, _, z)| (k, z + 1));
            let pick = match next {
                Some((k, n)) if bs.get(k).and_then(|b| b.strings.get(n)) == Some(s) => Some((k, n)),
                _ => by_text.get(s.as_slice()).copied(),
            };
            if let Some((k, bi)) = pick {
                match run {
                    Some((_, _, ref mut z)) if Some((k, bi)) == next => *z = bi,
                    _ => {
                        flush(&mut run, &mut lines, &mut stats);
                        run = Some((k, bi, bi));
                    }
                }
                src.push(Src::Base(k, bi));
                stats.base_strings += 1;
                continue;
            }
            flush(&mut run, &mut lines, &mut stats);
            src.push(Src::New);
            if let Some((seed, prefix)) = seeds.find(s) {
                lines.push(if prefix.is_empty() {
                    format!("s u5 {}", token::quote(seed.as_bytes()))
                } else {
                    format!("s u5 {} {}", token::quote(seed.as_bytes()), token::quote(prefix))
                });
                stats.seeded_strings += 1;
                if prefix.is_empty()
                    && let Some(old) = seed.rsplit(':').next()
                    && guid::is_guid(old.as_bytes())
                    && !seed.starts_with("opfor-linux:")
                {
                    alias.insert(ti as u32, old.as_bytes().to_vec());
                }
            } else {
                lines.push(format!("s {}", token::quote(s)));
                stats.new_strings += 1;
            }
        }
        flush(&mut run, &mut lines, &mut stats);
        bs.iter()
            .enumerate()
            .map(|(k, b)| base_map(k, &b.strings, &first, &src))
            .collect()
    };
    lines.push("tree".into());
    let mut w = Writer {
        bs: bs.clone(),
        t: &t,
        m: &m,
        first,
        alias,
        hb: HashMap::new(),
        ht: HashMap::new(),
        lines,
        stats,
    };
    let ctx: Vec<Vec<NodeId>> = bs.iter().map(|b| b.tree.roots().to_vec()).collect();
    let troots = t.tree.roots().to_vec();
    w.children(0, &ctx, &troots);
    let mut lines = w.lines;
    let mut stats = w.stats;
    if o.linux {
        let v = values_only(&lines);
        if !v.is_empty() {
            return Err(format!(
                "a Linux-origin partition must be carried as values only: {}",
                v.join("; ")
            ));
        }
    }
    // the in-process check: the delta must give the target back
    let got = apply(bases, &lines).map_err(|e| format!("the derived delta does not apply: {e}"))?;
    if got != target {
        let at = got
            .iter()
            .zip(target)
            .position(|(x, y)| x != y)
            .unwrap_or(got.len().min(target.len()));
        return Err(format!(
            "the derived delta gives {} bytes, not the target's {} (first difference at {at})",
            got.len(),
            target.len()
        ));
    }
    lines.shrink_to_fit();
    stats.lines = lines.len();
    stats.bytes = lines.iter().map(|l| l.len() + 1).sum();
    Ok(Delta { lines, stats })
}

/// A child's key: its tag and its first attribute's value.
type Key = (Vec<u8>, Vec<u8>);

/// A head read back: the tag, the attributes, the container byte, the value's tokens.
type Head<'t> = (u32, Vec<(u32, u32)>, u8, Option<Vec<&'t str>>);

/// A base child: (base, index in its list).
type At = (usize, usize);

struct Writer<'a> {
    bs: Vec<&'a Doc>,
    t: &'a Doc,
    m: &'a [Vec<Option<u32>>],
    first: HashMap<&'a [u8], u32>,
    alias: HashMap<u32, Vec<u8>>,
    hb: HashMap<(usize, NodeId), Option<u64>>,
    ht: HashMap<NodeId, u64>,
    lines: Vec<String>,
    stats: Stats,
}

fn mix(h: &mut std::collections::hash_map::DefaultHasher, x: impl Hash) {
    x.hash(h);
}

impl Writer<'_> {
    /// The hash of an element of base `k` as the output would hold it (`None`: it cannot be copied).
    fn hash_b(&mut self, k: usize, n: NodeId) -> Option<u64> {
        if let Some(&h) = self.hb.get(&(k, n)) {
            return h;
        }
        let r = self.hash_b_new(k, n);
        self.hb.insert((k, n), r);
        r
    }

    fn hash_b_new(&mut self, k: usize, n: NodeId) -> Option<u64> {
        let b = *self.bs.get(k)?;
        let m = self.m.get(k)?.as_slice();
        let tr = &b.tree;
        let map = |i: u32| m.get(i as usize).copied().flatten();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        mix(&mut h, map(tr.tag_id(n))?);
        mix(&mut h, tr.kind(n));
        mix(&mut h, tr.container_byte(n));
        for &(a, v) in tr.attr_ids(n) {
            mix(&mut h, (map(a)?, map(v)?));
        }
        if tr.kind(n) == TEXT {
            mix(&mut h, remap_text(tr.payload(n), m)?);
        } else {
            mix(&mut h, tr.payload(n));
        }
        match tr.children(n) {
            Some(c) => {
                mix(&mut h, c.len());
                for &x in c {
                    let hx = self.hash_b(k, x)?;
                    mix(&mut h, hx);
                }
            }
            None => mix(&mut h, usize::MAX),
        }
        Some(h.finish())
    }

    fn hash_t(&mut self, n: NodeId) -> u64 {
        if let Some(&h) = self.ht.get(&n) {
            return h;
        }
        let t = self.t;
        let tr = &t.tree;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        mix(&mut h, tr.tag_id(n));
        mix(&mut h, tr.kind(n));
        mix(&mut h, tr.container_byte(n));
        for &(k, v) in tr.attr_ids(n) {
            mix(&mut h, (k, v));
        }
        mix(&mut h, tr.payload(n));
        match tr.children(n) {
            Some(c) => {
                mix(&mut h, c.len());
                for &x in c {
                    let hx = self.hash_t(x);
                    mix(&mut h, hx);
                }
            }
            None => mix(&mut h, usize::MAX),
        }
        let r = h.finish();
        self.ht.insert(n, r);
        r
    }

    fn same(&mut self, k: usize, bn: NodeId, tn: NodeId) -> bool {
        if self.hash_b(k, bn) != Some(self.hash_t(tn)) {
            return false;
        }
        let (Some(b), Some(m)) = (self.bs.get(k), self.m.get(k)) else {
            return false;
        };
        remap_node(b, bn, m).is_some_and(|x| x == own_node(self.t, tn))
    }

    fn key_b(&self, k: usize, n: NodeId) -> Key {
        let Some(b) = self.bs.get(k) else {
            return (Vec::new(), Vec::new());
        };
        let tr = &b.tree;
        let first = tr
            .attr_ids(n)
            .first()
            .and_then(|&(_, v)| b.strings.get(v as usize))
            .map_or(&[][..], Vec::as_slice);
        (tr.tag(n).to_vec(), first.to_vec())
    }

    fn key_t(&self, n: NodeId) -> (Key, Option<Vec<u8>>) {
        let tr = &self.t.tree;
        let first = tr.attr_ids(n).first().map(|&(_, v)| v);
        let alias = first.and_then(|v| self.alias.get(&v).cloned());
        let fv = first.map_or(&[][..], |v| {
            self.t.strings.get(v as usize).map_or(&[][..], Vec::as_slice)
        });
        ((tr.tag(n).to_vec(), fv.to_vec()), alias)
    }

    fn tok(&self, i: u32) -> String {
        match self.t.strings.get(i as usize) {
            Some(s) if self.first.get(s.as_slice()) == Some(&i) => token::quote(s),
            _ => format!("@{i}"),
        }
    }

    fn head(&self, n: NodeId) -> String {
        let tr = &self.t.tree;
        let mut s = self.tok(tr.tag_id(n));
        for &(k, v) in tr.attr_ids(n) {
            let _ = write!(s, " {}={}", self.tok(k), self.tok(v));
        }
        if tr.kind(n) == CONTAINER && tr.container_byte(n) != 0 {
            let _ = write!(s, " %{:02X}", tr.container_byte(n));
        }
        s
    }

    fn write_new(&mut self, depth: usize, n: NodeId) {
        let t = self.t;
        let tr = &t.tree;
        let mut l = " ".repeat(depth);
        l.push('+');
        l.push_str(&self.head(n));
        self.stats.written += 1;
        let kind = tr.kind(n);
        if kind == CONTAINER {
            self.lines.push(l);
            for &c in &kids(tr, n).to_vec() {
                self.write_new(depth + 1, c);
            }
            return;
        }
        l.push_str(" : ");
        match (kind, token::text_index(tr.payload(n))) {
            (TEXT, Some(i)) if self.t.strings.get(i as usize).is_some() => l.push_str(&self.tok(i)),
            _ => {
                let field = tr
                    .attr_ids(n)
                    .first()
                    .and_then(|&(_, v)| self.t.strings.get(v as usize))
                    .map_or(&[][..], Vec::as_slice);
                l.push_str(&token::value(kind, tr.payload(n), field));
            }
        }
        self.lines.push(l);
    }

    fn count(d: &Doc, n: NodeId) -> usize {
        1 + kids(&d.tree, n).iter().map(|&c| Self::count(d, c)).sum::<usize>()
    }

    /// A base child equal to target element `tn` (copied as it is): the one after the previous match first, then an
    /// unused one of the same base after it, then any unused one, then one already used (copied twice).
    fn exact(
        &mut self,
        ctx: &[Vec<NodeId>],
        by_hash: &HashMap<u64, Vec<At>>,
        used: &[Vec<bool>],
        prev: Option<At>,
        tn: NodeId,
    ) -> Option<At> {
        let ht = self.hash_t(tn);
        let list = by_hash.get(&ht)?;
        let unused = |a: &At| !used.get(a.0).and_then(|u| u.get(a.1)).copied().unwrap_or(true);
        let mut order: Vec<At> = Vec::with_capacity(4);
        if let Some((k, i)) = prev {
            let after = (k, i + 1);
            if list.binary_search(&after).is_ok() {
                order.push(after);
            }
            let from = list.partition_point(|&a| a < after);
            order.extend(
                list.get(from..)
                    .unwrap_or_default()
                    .iter()
                    .copied()
                    .filter(|a| a.0 == k)
                    .find(unused),
            );
        }
        order.extend(list.iter().copied().find(unused));
        order.extend(list.first().copied());
        order.dedup();
        order.into_iter().take(4).find(|&(k, i)| {
            ctx.get(k)
                .and_then(|c| c.get(i))
                .is_some_and(|&bn| self.same(k, bn, tn))
        })
    }

    /// The lines of a container's children, against the base children lists `ctx` (one per base). Each target child
    /// is, in this order: a copy of a base child equal to it (anywhere in the lists); a kept base child of its key
    /// (tag and first attribute value, the first unused one, the first base before the others; a seeded GUID's old
    /// GUID; at the roots or for anything but an instance, the first base's child at its place); or new.
    fn children(&mut self, depth: usize, ctx: &[Vec<NodeId>], tk: &[NodeId]) {
        let mut by_hash: HashMap<u64, Vec<At>> = HashMap::new();
        let mut queues: HashMap<Key, VecDeque<At>> = HashMap::new();
        for (k, list) in ctx.iter().enumerate() {
            for (i, &x) in list.iter().enumerate() {
                if let Some(h) = self.hash_b(k, x) {
                    by_hash.entry(h).or_default().push((k, i));
                }
                queues.entry(self.key_b(k, x)).or_default().push_back((k, i));
            }
        }
        let mut used: Vec<Vec<bool>> = ctx.iter().map(|l| vec![false; l.len()]).collect();
        let mut run: Option<(usize, usize, usize)> = None;
        let mut prev: Option<At> = None;
        let ind = " ".repeat(depth);
        let mark = |used: &mut Vec<Vec<bool>>, (k, i): At| {
            if let Some(slot) = used.get_mut(k).and_then(|u| u.get_mut(i)) {
                *slot = true;
            }
        };
        for (pos, &tn) in tk.iter().enumerate() {
            if let Some((k, i)) = self.exact(ctx, &by_hash, &used, prev, tn) {
                mark(&mut used, (k, i));
                prev = Some((k, i));
                if let (Some(b), Some(&bn)) = (self.bs.get(k), ctx.get(k).and_then(|c| c.get(i))) {
                    self.stats.copied += Self::count(b, bn);
                }
                match run {
                    Some((rk, _, ref mut z)) if rk == k && *z + 1 == i => *z = i,
                    _ => {
                        self.flush(&ind, &mut run);
                        run = Some((k, i, i));
                    }
                }
                continue;
            }
            self.flush(&ind, &mut run);
            let (key, alias) = self.key_t(tn);
            let mut take = |q: &Key, used: &[Vec<bool>]| -> Option<At> {
                let q = queues.get_mut(q)?;
                while let Some(a) = q.pop_front() {
                    if !used.get(a.0).and_then(|u| u.get(a.1)).copied().unwrap_or(true) {
                        return Some(a);
                    }
                }
                None
            };
            let mut cand = take(&key, &used);
            if cand.is_none()
                && let Some(a) = alias
            {
                cand = take(&(key.0.clone(), a), &used);
            }
            if cand.is_none()
                && (depth == 0 || key.0 != b"instance")
                && !used.first().and_then(|u| u.get(pos)).copied().unwrap_or(true)
                && ctx
                    .first()
                    .and_then(|c| c.get(pos))
                    .is_some_and(|&x| self.key_b(0, x).0 == key.0)
            {
                cand = Some((0, pos));
            }
            let bn = cand.and_then(|(k, i)| ctx.get(k).and_then(|c| c.get(i)).copied());
            let both = match (cand, bn) {
                (Some((k, _)), Some(bn)) => {
                    self.bs.get(k).is_some_and(|b| b.tree.kind(bn) == CONTAINER) && self.t.tree.kind(tn) == CONTAINER
                }
                _ => false,
            };
            if let Some(a) = cand {
                mark(&mut used, a);
            }
            match (cand, bn) {
                (Some((k, i)), Some(bn)) if both => {
                    prev = Some((k, i));
                    self.lines.push(format!("{ind}~{}{i} {}", tag_of(k), self.head(tn)));
                    self.stats.kept += 1;
                    let sub = child_ctx(&self.bs, k, bn, depth);
                    let tkids = kids(&self.t.tree, tn).to_vec();
                    self.children(depth + 1, &sub, &tkids);
                }
                _ => self.write_new(depth, tn),
            }
        }
        self.flush(&ind, &mut run);
    }

    fn flush(&mut self, ind: &str, run: &mut Option<(usize, usize, usize)>) {
        if let Some((k, a, z)) = run.take() {
            let p = tag_of(k);
            self.lines.push(if a == z {
                format!("{ind}={p}{a}")
            } else {
                format!("{ind}={p}{a}..{z}")
            });
            self.stats.runs += 1;
        }
    }
}

// ---------------------------------------------------------------- apply

struct Parsed<'l> {
    bases: Vec<BaseRef>,
    linux: bool,
    w8: Option<u32>,
    head: Option<u32>,
    tail: Option<Vec<u8>>,
    asis: bool,
    pad: usize,
    strings: Vec<(usize, &'l str)>,
    tree: Vec<(usize, &'l str)>,
}

/// The bases a body names (its `base` and `also` lines; none for `base new`).
///
/// # Errors
/// A body that does not start with a `base` line, or a bad `also` line.
pub fn body_bases(lines: &[String]) -> Result<Vec<BaseRef>, String> {
    let first = lines.first().ok_or("an empty body")?;
    let base = BaseRef::parse(
        first
            .strip_prefix("base ")
            .ok_or("the body's first line is not `base ...`")?,
    )?;
    let mut out = Vec::new();
    if base != BaseRef::New {
        out.push(base);
    }
    for l in lines.iter().skip(1) {
        let Some(x) = l.strip_prefix("also ") else { break };
        let r = BaseRef::parse(x)?;
        if r == BaseRef::New || out.is_empty() {
            return Err(format!("a bad `also` line: {l}"));
        }
        out.push(r);
    }
    if out.len() > MAX_BASES {
        return Err(format!("more than {MAX_BASES} bases"));
    }
    Ok(out)
}

fn parse_body(lines: &[String]) -> Result<Parsed<'_>, String> {
    let bases = body_bases(lines)?;
    let mut p = Parsed {
        linux: false,
        w8: None,
        head: None,
        tail: None,
        asis: false,
        pad: 0,
        strings: Vec::new(),
        tree: Vec::new(),
        bases,
    };
    let skip = p.bases.len().max(1);
    let mut strings_seen = false;
    let mut in_tree = false;
    // the header lines in their order, each at most once: origin, w8, head, tail, strings
    let mut last_header = 0u8;
    for (no, l) in lines.iter().enumerate().skip(skip) {
        let no = no + 1;
        if in_tree {
            p.tree.push((no, l.as_str()));
            continue;
        }
        let num = |s: &str| {
            s.parse::<u32>()
                .map_err(|_| format!("body line {no}: a bad number: {l}"))
        };
        let rank = match l.split(' ').next().unwrap_or_default() {
            "origin" => 1,
            "w8" => 2,
            "head" => 3,
            "tail" => 4,
            "strings" => 5,
            _ => 0,
        };
        if rank > 0 {
            if rank <= last_header {
                return Err(format!(
                    "body line {no}: a header line out of order or repeated (origin, w8, head, tail, strings): {l}"
                ));
            }
            last_header = rank;
        }
        if l == "origin linux" {
            p.linux = true;
        } else if let Some(x) = l.strip_prefix("w8 ") {
            p.w8 = Some(num(x)?);
        } else if let Some(x) = l.strip_prefix("head ") {
            p.head = Some(num(x)?);
        } else if let Some(x) = l.strip_prefix("tail ") {
            p.tail = Some(token::unhex(x)?);
        } else if l == "strings asis" {
            p.asis = true;
            strings_seen = true;
        } else if l == "strings fresh" {
            strings_seen = true;
        } else if let Some(x) = l.strip_prefix("strings fresh pad ") {
            p.pad = num(x)? as usize;
            if p.pad > MAX_PAD {
                return Err(format!("body line {no}: a pad of {} bytes (at most {MAX_PAD})", p.pad));
            }
            strings_seen = true;
        } else if let Some(x) = l.strip_prefix("s ") {
            if !strings_seen || p.asis {
                return Err(format!("body line {no}: a string outside `strings fresh`"));
            }
            p.strings.push((no, x));
        } else if l == "tree" {
            if !strings_seen {
                return Err(format!("body line {no}: `tree` before `strings`"));
            }
            in_tree = true;
        } else {
            return Err(format!("body line {no}: not a dbx delta line: {l}"));
        }
    }
    if !in_tree {
        return Err("a body without `tree`".into());
    }
    Ok(p)
}

fn range(s: &str) -> Option<(usize, usize)> {
    match s.split_once("..") {
        // a run backwards is refused, not read as empty (review finding R3-N3)
        Some((a, z)) => {
            let (a, z): (usize, usize) = (a.parse().ok()?, z.parse().ok()?);
            (a <= z).then_some((a, z))
        }
        None => s.parse().ok().map(|a| (a, a)),
    }
}

/// What a body takes from the partition it describes rather than from its bases, counted against
/// [`MAX_BODY_VALUES`] (round ONS-FIX-2, the user's ruling on review finding S1: everything taken from the file
/// counts): each header word (`w8`, `head`), each new string (an `s` line that is not a `s =` run: text or a GUID
/// seed), each element head the body writes (`+` new elements and `~` kept containers, whose heads are restated),
/// and each value after ` : ` (a number list: its numbers). Copies of a base's elements or strings (`=` runs) count
/// nothing. Lines that do not read count as one each.
#[must_use]
pub fn body_count(lines: &[String]) -> usize {
    let mut n = 0usize;
    let mut in_tree = false;
    for l in lines {
        if !in_tree {
            if l == "tree" {
                in_tree = true;
            } else if l.starts_with("w8 ") || l.starts_with("head ") || (l.starts_with("s ") && !l.starts_with("s =")) {
                n = n.saturating_add(1);
            }
            continue;
        }
        let body = l.trim_start_matches(' ');
        if body.starts_with('=') {
            continue;
        }
        let Ok(toks) = token::split(body) else {
            n = n.saturating_add(1);
            continue;
        };
        if body.starts_with(['+', '~']) {
            n = n.saturating_add(1);
        }
        if let Some(at) = toks.iter().position(|&t| t == ":") {
            let val = toks.get(at + 1..).unwrap_or_default();
            let first = val.first().copied().unwrap_or_default();
            n = n.saturating_add(if first.starts_with('#') {
                val.len().saturating_sub(1)
            } else {
                val.len()
            });
        }
    }
    n
}

/// [`body_count`] made byte-aware for bodies that are not marked Linux-origin (review finding R3-S3): bytes the count
/// would take as one are charged per four bytes, as many as [`values_only`] refuses outright in a marked body. That is
/// a `tail` that is not the closing zero, a `!!` raw value, and a new string longer than [`MAX_STRING_BYTES`].
#[must_use]
pub fn byte_count(lines: &[String]) -> usize {
    let per4 = |b: usize| b.div_ceil(4);
    let mut n = body_count(lines);
    let mut in_tree = false;
    for l in lines {
        if !in_tree {
            if l == "tree" {
                in_tree = true;
            } else if let Some(x) = l.strip_prefix("tail ")
                && !matches!(x, "" | "00")
            {
                n = n.saturating_add(per4(x.len() / 2));
            } else if let Some(x) = l.strip_prefix("s ")
                && !x.starts_with('=')
                && !x.starts_with("u5 ")
            {
                let len = token::unquote(x).map_or(x.len(), |v| v.len());
                if len > MAX_STRING_BYTES {
                    n = n.saturating_add(per4(len).saturating_sub(1));
                }
            }
            continue;
        }
        let Ok(toks) = token::split(l.trim_start_matches(' ')) else {
            continue;
        };
        let Some(at) = toks.iter().position(|&t| t == ":") else {
            continue;
        };
        for t in toks.get(at + 1..).unwrap_or_default() {
            if let Some(h) = t.strip_prefix("!!") {
                let hex = h.split_once(':').map_or(h, |(_, x)| x);
                n = n.saturating_add(per4(hex.len() / 2).saturating_sub(1));
            }
        }
    }
    n
}

/// Whether a body's bases are proven to be the player's own PC or Xbox data: given `proven`, which says so for one
/// base (the caller knows the recipe's sources). `base new` has no base and proves nothing.
fn bases_proven(lines: &[String], proven: &dyn Fn(&BaseRef) -> bool) -> Result<bool, String> {
    let bases = body_bases(lines)?;
    Ok(!bases.is_empty() && bases.iter().all(proven))
}

/// The cap check of a derived body (round ONS-FIX-2, review finding S2: Linux origin is not left to the marking
/// alone). A body marked `origin linux` must be values only ([`values_only`]); any other body that takes more than
/// [`MAX_BODY_VALUES`] from its partition ([`byte_count`]) must have every base proven to be PC or Xbox data
/// (`proven`), else it is refused. Whatever its bases (round ONS-FIX-4, review finding R4-S3), a body is refused when
/// the bytes only the byte rules see (a tail, `!!` values and long new strings, per four bytes past the one each the
/// count already charges) alone are over [`MAX_BODY_VALUES`]: those are blobs in all but name, and the data count of
/// the derive's provenance check is the backstop for the rest. The derive runs it on every body it keeps and again
/// over the written recipes.
///
/// # Errors
/// The body breaks one of those rules (said how), or its `base` / `also` lines do not read.
pub fn check_cap(lines: &[String], proven: &dyn Fn(&BaseRef) -> bool) -> Result<(), String> {
    if lines.iter().any(|l| l == "origin linux") {
        let v = values_only(lines);
        return if v.is_empty() {
            Ok(())
        } else {
            Err(format!("a Linux-origin body must hold values only: {}", v.join("; ")))
        };
    }
    let n = byte_count(lines);
    let raw = n.saturating_sub(body_count(lines));
    if raw > MAX_BODY_VALUES {
        return Err(format!(
            "the body writes {raw} units of four raw bytes (a tail, `!!` values, long new strings) past its count, \
             more than {MAX_BODY_VALUES}, whatever its bases"
        ));
    }
    if n > MAX_BODY_VALUES && !bases_proven(lines, proven)? {
        return Err(format!(
            "the body takes {n} values from its partition (more than {MAX_BODY_VALUES}) and its bases are not all \
             proven PC or Xbox data"
        ));
    }
    Ok(())
}

/// What a values-only body may not hold, one line each: raw bytes (`!!`, or a `!` value that is not two bytes),
/// bytes after the tree other than the closing zero (or none), number lists longer than [`MAX_VALUES`], new strings
/// longer than [`MAX_STRING_BYTES`] or holding control bytes or bytes that are not UTF-8 (`\xHH`), and more than
/// [`MAX_BODY_VALUES`] values in all as [`body_count`] counts them (the per-file cap: values, new strings, written
/// heads).
#[must_use]
pub fn values_only(lines: &[String]) -> Vec<String> {
    let mut v = Vec::new();
    let mut in_tree = false;
    for (no, l) in lines.iter().enumerate() {
        if !in_tree {
            if l == "tree" {
                in_tree = true;
            } else if let Some(x) = l.strip_prefix("tail ")
                && !matches!(x, "" | "00")
            {
                v.push(format!("line {no}: raw bytes after the tree"));
            } else if let Some(x) = l.strip_prefix("s ")
                && !x.starts_with('=')
                && let Some(why) = new_string_not_value(x)
            {
                v.push(format!("line {no}: {why}"));
            }
            continue;
        }
        let Ok(toks) = token::split(l.trim_start_matches(' ')) else {
            v.push(format!("line {no}: unreadable"));
            continue;
        };
        let Some(at) = toks.iter().position(|&t| t == ":") else {
            continue;
        };
        let val = toks.get(at + 1..).unwrap_or_default();
        let first = val.first().copied().unwrap_or_default();
        if first.starts_with("!!") {
            v.push(format!("line {no}: raw bytes ({} chars)", first.len()));
        } else if let Some(x) = first.strip_prefix('!')
            && x.split_once(':').is_none_or(|(_, h)| h.len() != 4)
        {
            v.push(format!(
                "line {no}: a hex blob ({} chars) where a two-byte value goes",
                first.len()
            ));
        } else if first.starts_with('#') && val.len() > MAX_VALUES + 1 {
            v.push(format!("line {no}: a list of {} numbers", val.len() - 1));
        }
    }
    let values = body_count(lines);
    if values > MAX_BODY_VALUES {
        v.push(format!(
            "the body holds {values} values in all (values, new strings and written heads; at most \
             {MAX_BODY_VALUES} per file)"
        ));
    }
    v
}

/// Why a new string of a values-only body (an `s` line's argument: a quoted string, or `u5 <seed> [<prefix>]`) is not
/// a value: longer than [`MAX_STRING_BYTES`] as stored, or holding control bytes or bytes that are not UTF-8.
fn new_string_not_value(arg: &str) -> Option<String> {
    let parts: Vec<Vec<u8>> = match arg.strip_prefix("u5 ") {
        Some(r) => match token::split(r) {
            Ok(t) => match t.iter().map(|x| token::unquote(x)).collect::<Result<Vec<_>, _>>() {
                Ok(p) => p,
                Err(e) => return Some(e),
            },
            Err(e) => return Some(e),
        },
        None => match token::unquote(arg) {
            Ok(s) => vec![s],
            Err(e) => return Some(e),
        },
    };
    // a `u5` string is its prefix and a 36-character GUID; its seed is not stored
    let stored = if arg.starts_with("u5 ") {
        parts.get(1).map_or(0, Vec::len) + 36
    } else {
        parts.first().map_or(0, Vec::len)
    };
    if stored > MAX_STRING_BYTES {
        return Some(format!("a new string of {stored} bytes (at most {MAX_STRING_BYTES})"));
    }
    if parts
        .iter()
        .any(|s| !std::str::from_utf8(s).is_ok_and(|t| !t.chars().any(char::is_control)))
    {
        return Some("a new string holding control bytes or bytes that are not UTF-8".into());
    }
    None
}

/// How many times over its bases' bytes a body may copy in all with `=` runs (round ONS-FIX-2, review findings S4 and
/// R3-S1): a run may repeat a base element (the derive copies one twice when the target holds it twice), but not
/// without bound. Copies are charged by their bytes, never by count, so one large element named many times is
/// refused before it is copied.
pub const MAX_COPY_FACTOR: usize = 4;

/// The bytes a body may copy beyond [`MAX_COPY_FACTOR`] times its bases (a floor for small bases).
pub const COPY_SLACK: usize = 1 << 20;

/// The most bytes a partition may take when its entry declares no size (review finding R3-S1).
pub const MAX_DBX_BYTES: usize = 256 << 20;

/// The most memory a body's copied elements may take while the partition is built (round ONS-FIX-4, review finding
/// R4-N1): an element in memory costs [`NODE_BYTES`] beside its bytes, so a byte budget alone lets runs of empty
/// elements take about forty times their bytes before the output's size is checked.
pub const MAX_COPY_MEMORY: usize = 256 << 20;

/// What one element costs in memory beside its payload and attributes: the size of the built element.
pub const NODE_BYTES: usize = size_of::<ONode>();

/// An element and its subtree as bytes the output holds: each element's payload, plus two bytes for its head and
/// each attribute (never 0, so an empty element still costs).
fn subtree_bytes(d: &Doc, n: NodeId) -> usize {
    let t = &d.tree;
    let own = t
        .payload(n)
        .len()
        .saturating_add(2usize.saturating_mul(t.attr_ids(n).len().saturating_add(1)));
    kids(t, n)
        .iter()
        .fold(own, |a, &c| a.saturating_add(subtree_bytes(d, c)))
}

/// An element and its subtree as memory the build takes: [`NODE_BYTES`] per element, its payload, and eight bytes per
/// attribute.
fn subtree_memory(d: &Doc, n: NodeId) -> usize {
    let t = &d.tree;
    let own = NODE_BYTES
        .saturating_add(t.payload(n).len())
        .saturating_add(8usize.saturating_mul(t.attr_ids(n).len()));
    kids(t, n)
        .iter()
        .fold(own, |a, &c| a.saturating_add(subtree_memory(d, c)))
}

/// A memory budget for copies: [`MAX_COPY_FACTOR`] times the bases' elements in memory, plus [`COPY_SLACK`], and never
/// more than [`MAX_COPY_MEMORY`].
fn memory_budget(bs: &[&Doc]) -> usize {
    bs.iter()
        .flat_map(|b| b.tree.roots().iter().map(move |&r| subtree_memory(b, r)))
        .fold(0usize, usize::saturating_add)
        .saturating_mul(MAX_COPY_FACTOR)
        .saturating_add(COPY_SLACK)
        .min(MAX_COPY_MEMORY)
}

/// A copy budget in bytes: [`MAX_COPY_FACTOR`] times the bases' `sizes`, plus [`COPY_SLACK`], and never more than
/// `limit` (the entry's declared size, or [`MAX_DBX_BYTES`]).
fn copy_budget(sizes: impl Iterator<Item = usize>, limit: usize) -> usize {
    sizes
        .fold(0usize, usize::saturating_add)
        .saturating_mul(MAX_COPY_FACTOR)
        .saturating_add(COPY_SLACK)
        .min(limit)
}

struct Builder<'a> {
    bs: Vec<&'a Doc>,
    m: Vec<Vec<Option<u32>>>,
    first: HashMap<Vec<u8>, u32>,
    count: u32,
    /// Bytes `=` runs may still copy (subtrees counted, [`subtree_bytes`]).
    budget: std::cell::Cell<usize>,
    /// Memory `=` runs may still take (subtrees counted, [`subtree_memory`]).
    memory: std::cell::Cell<usize>,
}

impl Builder<'_> {
    /// Takes an element's subtree from the copy budget, before it is copied.
    fn spend(&self, d: &Doc, n: NodeId) -> Result<(), String> {
        let left = self.budget.get().checked_sub(subtree_bytes(d, n)).ok_or_else(|| {
            format!(
                "the body copies more than its budget of bytes ({MAX_COPY_FACTOR} times its bases and {COPY_SLACK}, \
                 at most the entry's size)"
            )
        })?;
        let mem = self.memory.get().checked_sub(subtree_memory(d, n)).ok_or_else(|| {
            format!(
                "the body copies more elements than its memory budget ({MAX_COPY_FACTOR} times its bases' elements \
                 and {COPY_SLACK} bytes, at most {MAX_COPY_MEMORY}; {NODE_BYTES} bytes per element)"
            )
        })?;
        self.budget.set(left);
        self.memory.set(mem);
        Ok(())
    }

    fn string(&self, t: &str) -> Result<u32, String> {
        if let Some(i) = t.strip_prefix('@') {
            let i: u32 = i.parse().map_err(|_| format!("a bad string index: {t}"))?;
            return if i < self.count {
                Ok(i)
            } else {
                Err(format!("string {i} is past the table"))
            };
        }
        let s = token::unquote(t)?;
        self.first
            .get(&s)
            .copied()
            .ok_or_else(|| format!("{t} is not in the string table"))
    }

    /// `(tag, attrs, cbyte, value tokens)` of a head.
    fn head<'t>(&self, toks: &[&'t str]) -> Result<Head<'t>, String> {
        let (&tag, rest) = toks.split_first().ok_or("an element without its tag")?;
        let tag = self.string(tag)?;
        let mut attrs = Vec::new();
        let mut cbyte = 0;
        let mut i = 0;
        while let Some(&t) = rest.get(i) {
            i += 1;
            if t == ":" {
                return Ok((tag, attrs, cbyte, Some(rest.get(i..).unwrap_or_default().to_vec())));
            }
            if let Some(h) = t.strip_prefix('%') {
                cbyte = u8::from_str_radix(h, 16).map_err(|_| format!("a bad container byte: {t}"))?;
                continue;
            }
            let cut = if t.starts_with('"') {
                let mut esc = false;
                let mut end = None;
                for (j, c) in t.char_indices().skip(1) {
                    if esc {
                        esc = false;
                    } else if c == '\\' {
                        esc = true;
                    } else if c == '"' {
                        end = Some(j + 1);
                        break;
                    }
                }
                end
            } else {
                t.find('=')
            };
            let (k, v) = match cut {
                Some(c) => (t.get(..c).unwrap_or_default(), t.get(c..).unwrap_or_default()),
                None => return Err(format!("not an attribute: {t}")),
            };
            let v = v.strip_prefix('=').ok_or_else(|| format!("not an attribute: {t}"))?;
            attrs.push((self.string(k)?, self.string(v)?));
        }
        Ok((tag, attrs, cbyte, None))
    }

    fn base_child(&self, ctx: &[Vec<NodeId>], k: usize, i: usize) -> Result<(&Doc, NodeId), String> {
        let b = *self.bs.get(k).ok_or_else(|| format!("base {} is not given", k + 1))?;
        let n = *ctx
            .get(k)
            .and_then(|c| c.get(i))
            .ok_or_else(|| format!("base {} has no element {i} here", k + 1))?;
        Ok((b, n))
    }

    fn build(
        &self,
        lines: &[(usize, &str)],
        at: &mut usize,
        depth: usize,
        ctx: &[Vec<NodeId>],
    ) -> Result<Vec<ONode>, String> {
        // checked before the recursion goes deeper, not after the tree is built: a body of a few thousand lines,
        // each one space deeper, would overflow the stack first
        if depth > frostbite_core::dbxedit::MAX_DEPTH {
            let no = lines.get(*at).map_or(0, |x| x.0);
            return Err(format!(
                "body line {no}: elements nested more than {} deep",
                frostbite_core::dbxedit::MAX_DEPTH
            ));
        }
        let mut out = Vec::new();
        while let Some(&(no, l)) = lines.get(*at) {
            let d = l.len() - l.trim_start_matches(' ').len();
            if d < depth {
                break;
            }
            if d > depth {
                return Err(format!("body line {no}: indented past its parent"));
            }
            *at += 1;
            let body = l.get(d..).unwrap_or_default();
            let err = |e: String| format!("body line {no}: {e}");
            if let Some(r) = body.strip_prefix('=') {
                let (k, r) = split_base(r).map_err(err)?;
                let (a, z) = range(r).ok_or_else(|| err(format!("a bad run: {body}")))?;
                for i in a..=z {
                    let (b, n) = self.base_child(ctx, k, i).map_err(err)?;
                    self.spend(b, n).map_err(err)?;
                    let m = self.m.get(k).map_or(&[][..], Vec::as_slice);
                    out.push(remap_node(b, n, m).ok_or_else(|| {
                        err(format!(
                            "element {i} of base {} uses a string the target's table does not hold",
                            k + 1
                        ))
                    })?);
                }
                continue;
            }
            let toks = token::split(body).map_err(err)?;
            let (&op, _) = toks.split_first().ok_or_else(|| err("an empty line".into()))?;
            if let Some(r) = op.strip_prefix('~') {
                let (k, r) = split_base(r).map_err(err)?;
                let i: usize = r.parse().map_err(|_| err(format!("a bad index: {op}")))?;
                let (b, n) = self.base_child(ctx, k, i).map_err(err)?;
                if b.tree.children(n).is_none() {
                    return Err(err(format!("element {i} of base {} is not a container", k + 1)));
                }
                let (tag, attrs, cbyte, val) = self.head(toks.get(1..).unwrap_or_default()).map_err(err)?;
                if val.is_some() {
                    return Err(err("a kept element is a container, without a value".into()));
                }
                let sub = child_ctx(&self.bs, k, n, depth);
                let children = self.build(lines, at, depth + 1, &sub)?;
                out.push(ONode {
                    tag,
                    kind: CONTAINER,
                    attrs,
                    cbyte,
                    payload: Vec::new(),
                    children: Some(children),
                });
                continue;
            }
            let Some(first) = op.strip_prefix('+') else {
                return Err(err(format!("not an element line: {body}")));
            };
            let mut ht = vec![first];
            ht.extend(toks.get(1..).unwrap_or_default());
            let (tag, attrs, cbyte, val) = self.head(&ht).map_err(err)?;
            match val {
                None => {
                    let children = self.build(lines, at, depth + 1, &[])?;
                    out.push(ONode {
                        tag,
                        kind: CONTAINER,
                        attrs,
                        cbyte,
                        payload: Vec::new(),
                        children: Some(children),
                    });
                }
                Some(v) => {
                    let (kind, payload) = match v.as_slice() {
                        [t] if !t.starts_with(['#', '!']) => (TEXT, token::text_payload(self.string(t).map_err(err)?)),
                        _ => token::parse_value(&v).map_err(err)?,
                    };
                    out.push(ONode {
                        tag,
                        kind,
                        attrs,
                        cbyte: 0,
                        payload,
                        children: None,
                    });
                }
            }
        }
        Ok(out)
    }
}

/// A fresh string table's strings (`strings fresh`): base runs (bounded in bytes by [`copy_budget`], review findings
/// S4 and R3-S1), GUID seeds and new strings, each with where it comes from.
fn fresh_strings(p: &Parsed<'_>, bs: &[&Doc], limit: usize) -> Result<(Vec<Vec<u8>>, Vec<Src>), String> {
    let mut strings = Vec::new();
    let mut src = Vec::new();
    // string runs copy at most MAX_COPY_FACTOR times the bases' string bytes (each string costs its length and one)
    let cost = |x: &Vec<u8>| x.len().saturating_add(1);
    let mut left = copy_budget(bs.iter().map(|b| b.strings.iter().map(cost).sum()), limit);
    for &(no, s) in &p.strings {
        let err = |e: String| format!("body line {no}: {e}");
        if let Some(r) = s.strip_prefix('=') {
            let (k, r) = split_base(r).map_err(err)?;
            let (a, z) = range(r).ok_or_else(|| err(format!("a bad run: {s}")))?;
            let b = bs.get(k).ok_or_else(|| err(format!("base {} is not given", k + 1)))?;
            let n = z
                .checked_sub(a)
                .and_then(|d| d.checked_add(1))
                .ok_or_else(|| err(format!("a bad run: {s}")))?;
            if n > b.strings.len() {
                return Err(err(format!("base {} has no string {z}", k + 1)));
            }
            let bytes = b
                .strings
                .get(a..=z)
                .map_or(0, |x| x.iter().map(cost).fold(0usize, usize::saturating_add));
            left = left.checked_sub(bytes).ok_or_else(|| {
                err(format!(
                    "the body copies more than its budget of bytes ({MAX_COPY_FACTOR} times its bases' strings and \
                     {COPY_SLACK}, at most the entry's size)"
                ))
            })?;
            for i in a..=z {
                strings.push(
                    b.strings
                        .get(i)
                        .ok_or_else(|| err(format!("base {} has no string {i}", k + 1)))?
                        .clone(),
                );
                src.push(Src::Base(k, i));
            }
        } else if let Some(r) = s.strip_prefix("u5 ") {
            let toks = token::split(r).map_err(err)?;
            let seed = token::unquote(toks.first().ok_or_else(|| err("a seed missing".into()))?).map_err(err)?;
            let mut v = match toks.get(1) {
                Some(px) => token::unquote(px).map_err(err)?,
                None => Vec::new(),
            };
            let seed = String::from_utf8(seed).map_err(|_| err("a seed that is not UTF-8".into()))?;
            v.extend_from_slice(uuid5(&seed).as_bytes());
            strings.push(v);
            src.push(Src::New);
        } else {
            strings.push(token::unquote(s).map_err(err)?);
            src.push(Src::New);
        }
    }
    Ok((strings, src))
}

/// Applies a delta body to its bases (one per `base` / `also` line; none for `base new`): the partition's bytes.
/// Copies are bounded by [`MAX_DBX_BYTES`] ([`apply_limited`] takes the entry's declared size).
///
/// # Errors
/// A malformed body (the line named), bases the body does not fit, a values-only body that holds raw bytes or a long
/// number list.
pub fn apply(bases: &[&[u8]], lines: &[String]) -> Result<Vec<u8>, String> {
    apply_limited(bases, lines, None)
}

/// [`apply`] with the copy budget bounded by `limit` bytes (the entry's declared size; `None`: [`MAX_DBX_BYTES`]), and
/// the output refused past it (review finding R3-S1).
///
/// # Errors
/// As [`apply`], and a body that copies or writes more than the limit.
pub fn apply_limited(bases: &[&[u8]], lines: &[String], limit: Option<u64>) -> Result<Vec<u8>, String> {
    let limit = limit.map_or(MAX_DBX_BYTES, |l| {
        usize::try_from(l).unwrap_or(usize::MAX).min(MAX_DBX_BYTES)
    });
    let p = parse_body(lines)?;
    if p.bases.len() != bases.len() {
        return Err(if bases.is_empty() {
            "the body names a base and none was given".into()
        } else {
            format!("the body names {} bases and {} were given", p.bases.len(), bases.len())
        });
    }
    let docs = bases
        .iter()
        .enumerate()
        .map(|(k, x)| Doc::read(x).map_err(|e| format!("base {}: {e}", k + 1)))
        .collect::<Result<Vec<_>, _>>()?;
    let bs: Vec<&Doc> = docs.iter().collect();
    let b0 = bs.first().copied();
    if p.linux {
        let v = values_only(lines);
        if !v.is_empty() {
            return Err(format!("a Linux-origin body must hold values only: {}", v.join("; ")));
        }
    }
    let (strings, area, src) = if p.asis {
        let b = b0.ok_or("`strings asis` without a base")?;
        let src: Vec<Src> = (0..b.strings.len()).map(|i| Src::Base(0, i)).collect();
        (b.strings.clone(), b.area.clone(), src)
    } else {
        let (strings, src) = fresh_strings(&p, &bs, limit)?;
        let mut area = fresh_area(&strings);
        area.resize(area.len() + p.pad, 0);
        (strings, area, src)
    };
    let m: Vec<Vec<Option<u32>>> = {
        let first = first_index(&strings);
        bs.iter()
            .enumerate()
            .map(|(k, b)| base_map(k, &b.strings, &first, &src))
            .collect()
    };
    let mut first = HashMap::with_capacity(strings.len());
    for (i, s) in strings.iter().enumerate() {
        first.entry(s.clone()).or_insert(i as u32);
    }
    let budget = copy_budget(bases.iter().map(|b| b.len()), limit);
    let bld = Builder {
        bs: bs.clone(),
        m,
        first,
        count: strings.len() as u32,
        budget: std::cell::Cell::new(budget),
        memory: std::cell::Cell::new(memory_budget(&bs)),
    };
    let ctx: Vec<Vec<NodeId>> = bs.iter().map(|b| b.tree.roots().to_vec()).collect();
    let mut at = 0;
    let roots = bld.build(&p.tree, &mut at, 0, &ctx)?;
    if let Some(&(no, _)) = p.tree.get(at) {
        return Err(format!("body line {no}: indented past its parent"));
    }
    let out = Out {
        w8: p.w8,
        head: p.head.unwrap_or_else(|| b0.map_or(0, |b| b.head)),
        count: strings.len() as u32,
        area,
        roots,
        trailing: p
            .tail
            .unwrap_or_else(|| b0.map_or_else(|| vec![0], |b| b.trailing().to_vec())),
    };
    let bytes = out.write()?;
    if bytes.len() > limit {
        return Err(format!(
            "the partition is {} bytes, more than the limit of {limit}",
            bytes.len()
        ));
    }
    Ok(bytes)
}

// ---------------------------------------------------------------- the op

/// The `dbx` op of the recipe assembler: `e dbx <body id>|...`, the body's bases read from sources, from entries
/// staged before it, or none.
#[derive(Debug, Default, Clone, Copy)]
pub struct DbxDelta;

impl OpHandler for DbxDelta {
    fn kind(&self) -> &str {
        KIND
    }

    fn reads(&self, recipe: &xenolith_recipe::Recipe, entry: &Entry) -> Vec<(String, String)> {
        let xenolith_recipe::text::Op::Ext { arg, .. } = &entry.op else {
            return Vec::new();
        };
        let Some(body) = recipe.body(arg).filter(|b| b.kind == KIND) else {
            return Vec::new();
        };
        body_bases(&body.lines)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|r| match r {
                BaseRef::Source(src, n) => Some((src, n)),
                BaseRef::New | BaseRef::Staged(_) => None,
            })
            .collect()
    }

    fn check(&self, recipe: &xenolith_recipe::Recipe, entry: &Entry) -> Result<(), String> {
        let xenolith_recipe::text::Op::Ext { arg, .. } = &entry.op else {
            return Err("not an extension op".into());
        };
        let body = recipe.body(arg).ok_or_else(|| format!("no body `{arg}`"))?;
        if body.kind != KIND {
            return Err(format!("body `{arg}` is a `{}` body, not `{KIND}`", body.kind));
        }
        let p = parse_body(&body.lines).map_err(|e| format!("body `{arg}`: {e}"))?;
        if p.linux {
            let v = values_only(&body.lines);
            if !v.is_empty() {
                return Err(format!(
                    "body `{arg}`: a Linux-origin body must hold values only: {}",
                    v.join("; ")
                ));
            }
        }
        Ok(())
    }

    fn produce(&self, cx: &OpCx<'_>, entry: &Entry, out: &mut dyn Write) -> Result<(), String> {
        let xenolith_recipe::text::Op::Ext { arg, .. } = &entry.op else {
            return Err("not an extension op".into());
        };
        let body = cx.body(arg).ok_or_else(|| format!("no body `{arg}`"))?;
        if body.kind != KIND {
            return Err(format!("body `{arg}` is a `{}` body, not `{KIND}`", body.kind));
        }
        let mut bases = Vec::new();
        for r in body_bases(&body.lines)? {
            bases.push(match r {
                BaseRef::New => return Err("`new` stands alone".into()),
                BaseRef::Staged(n) => {
                    let p = cx
                        .staged(&n)
                        .ok_or_else(|| format!("base `{n}` is not made before this entry"))?;
                    std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?
                }
                BaseRef::Source(src, n) => {
                    let mut v = Vec::new();
                    cx.read_source_entry(&src, &n, &mut v)?;
                    v
                }
            });
        }
        let refs: Vec<&[u8]> = bases.iter().map(Vec::as_slice).collect();
        let bytes = apply_limited(&refs, &body.lines, cx.declared_size()).map_err(|e| format!("body `{arg}`: {e}"))?;
        out.write_all(&bytes).map_err(|e| e.to_string())
    }
}
