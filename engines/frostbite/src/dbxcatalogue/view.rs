//! The catalogue as a port asks it: [`super::build`]'s tables copied into [`crate::dbxport::Catalogue`], the kept
//! elements (class defaults, second instances, array item prototypes) built into one [`Arena`].
//!
//! The suite's `bfbc2 dbxparity` (`catalogue`, `import_node`, `fair_defaults`) and `bc2_native.DbxCatalogue` made this
//! copy for the Python reference; it is moved here unchanged, so a port given this view asks what the reference's
//! catalogue answered.

use std::collections::HashMap;

use frostbite_core::dbx;

use super::{Built, exe_identifiers};
use crate::dbxport::{self, Arena, Catalogue, Id};
use crate::pyfmt::OrderedMap;

/// The catalogue: the tables, the elements' arena, the class defaults and the second instances (`others`).
#[derive(Debug, Default)]
pub struct Cat {
    /// The tables.
    pub tables: Catalogue,
    /// The kept elements.
    pub els: Arena,
    /// type -> (partition, element in `els`).
    pub defaults: HashMap<String, (String, Id)>,
    /// type -> its second instance (partition, element in `els`).
    pub others: HashMap<String, (String, Id)>,
}

impl Cat {
    /// The view a port takes ([`dbxport::Options::catalogue`]) with these defaults.
    #[must_use]
    pub fn port_view<'a>(&'a self, defaults: &'a HashMap<String, (String, Id)>) -> dbxport::CatView<'a> {
        dbxport::CatView {
            cat: &self.tables,
            els: &self.els,
            defaults,
        }
    }
}

/// The executable's identifiers, each once in file order (`exe_identifiers`' set).
#[must_use]
pub fn exe_names(exe: &[u8]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    exe_identifiers(exe)
        .into_iter()
        .filter(|n| seen.insert(n.clone()))
        .collect()
}

/// A DBX tree node copied into `ar` as `Arena::from_tree` copies it.
fn import_node(ar: &mut Arena, n: &dbx::Node<'_, '_>) -> Id {
    let tag = ar.intern(n.tag());
    let attrs = n.attributes().map(|(k, v)| (ar.intern(k), ar.intern(v))).collect();
    let (text, raw) = if n.is_container() {
        (0, Vec::new())
    } else if n.text_id().is_some() {
        (ar.intern(n.text()), Vec::new())
    } else {
        (0, n.raw().to_vec())
    };
    let children = if n.is_container() {
        n.children().map(|c| import_node(ar, &c)).collect()
    } else {
        Vec::new()
    };
    ar.push(dbxport::Node {
        tag,
        kind: n.kind(),
        attrs,
        text,
        raw,
        children,
    })
}

/// The catalogue of a pass ([`super::build`]) and the executable's names ([`exe_names`]).
///
/// # Errors
/// A kept partition that no longer parses.
pub fn from_built(built: &Built, exe_names: Vec<String>) -> Result<Cat, String> {
    let mut t = Catalogue {
        exe_names: exe_names.into_iter().collect(),
        classes: built.classes.iter().cloned().collect(),
        ..Catalogue::default()
    };
    for (k, v) in built.order.iter() {
        t.order.insert(k.clone(), v.clone());
    }
    for (k, v) in built.primary.iter() {
        t.primary.insert(k.clone(), v.clone());
    }
    for ((ty, p), c) in built.shapes.iter() {
        t.shapes
            .entry(ty.clone())
            .or_default()
            .insert(p.clone(), c.keys().cloned().collect());
    }
    for ((ty, p), c) in built.texts.iter() {
        let keys: Vec<String> = c.keys().cloned().collect();
        t.set_texts(ty, p, &keys);
    }
    for ((ty, p), c) in built.numeric.iter() {
        let n = |k: &str| {
            c.get(&k.to_owned())
                .map_or(0, |v| i64::try_from(*v).unwrap_or(i64::MAX))
        };
        t.numeric
            .entry(ty.clone())
            .or_default()
            .insert(p.clone(), (!c.is_empty(), n("whole"), n("float")));
    }
    let mut parts: HashMap<String, u32> = HashMap::new();
    for (g, w) in built.guids.iter() {
        let ids = w
            .iter()
            .map(|p| {
                *parts.entry(p.clone()).or_insert_with(|| {
                    t.partitions.push(p.clone());
                    u32::try_from(t.partitions.len() - 1).unwrap_or(u32::MAX)
                })
            })
            .collect();
        t.guids.insert(g.clone(), ids);
    }
    // the kept elements, partition by partition
    let mut els = Arena::new();
    let mut made: HashMap<(usize, usize), Id> = HashMap::new();
    let mut wanted: Vec<(usize, usize)> = built
        .defaults
        .iter()
        .chain(built.others.iter())
        .map(|(_, (_, r))| *r)
        .chain(built.protos.iter().map(|(_, r)| *r))
        .collect();
    wanted.sort_unstable();
    wanted.dedup();
    let mut i = 0;
    while let Some(&(pi, _)) = wanted.get(i) {
        let data = built.kept.get(&pi).map_or(&[][..], Vec::as_slice);
        let tree = dbx::parse_tree(data).map_err(|e| e.to_string())?;
        while let Some(&(p2, ei)) = wanted.get(i)
            && p2 == pi
        {
            if let Some(n) = tree.node(ei) {
                made.insert((pi, ei), import_node(&mut els, &n));
            }
            i += 1;
        }
    }
    let node = |r: &(usize, usize)| made.get(r).copied();
    for ((ty, p), r) in built.protos.iter() {
        if let Some(id) = node(r) {
            t.protos.entry(ty.clone()).or_default().insert(p.clone(), id);
        }
    }
    let pairs = |m: &OrderedMap<String, (String, (usize, usize))>| -> HashMap<String, (String, Id)> {
        m.iter()
            .filter_map(|(ty, (p, r))| node(r).map(|id| (ty.clone(), (p.clone(), id))))
            .collect()
    };
    let defaults = pairs(&built.defaults);
    let others = pairs(&built.others);
    Ok(Cat {
        tables: t,
        els,
        defaults,
        others,
    })
}

/// `fair_catalogue(cat, exclude)`'s class defaults: a default from the partition itself replaced by the type's
/// second instance (or left out without one).
#[must_use]
pub fn fair_defaults(cat: &Cat, exclude: &str) -> HashMap<String, (String, Id)> {
    let mut out = HashMap::with_capacity(cat.defaults.len());
    #[allow(clippy::iter_over_hash_type, reason = "collected into a map keyed by type")]
    for (t, v) in &cat.defaults {
        if v.0 != exclude {
            out.insert(t.clone(), v.clone());
        } else if let Some(o) = cat.others.get(t) {
            out.insert(t.clone(), o.clone());
        }
    }
    out
}
