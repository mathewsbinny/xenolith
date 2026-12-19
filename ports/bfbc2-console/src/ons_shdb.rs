//! The `shdb` recipe op (round ONS-PORT-01d): a PC shader database (`Levels/<LV>/Shaders/Dx9|Dx10|Dx11_Single.res`)
//! composed record by record from databases the op makes first out of the player's own files, its *pools*.
//!
//! A pool is one of:
//! - `db`: a database entry of a source bundle as it is (DICE's PC databases);
//! - `merge`: stage 7's merge (the port's [`Merger`]): a base pool with the entries the op names (`need`) taken from
//!   the donor databases, in their order;
//! - `markv`: stage 8's Mark V clones ([`markv::Inputs::clone_db`]) on a base pool;
//! - `xlat`: the Onslaught shader pass ([`bundles::onslaught_db`]) on a base pool: the console entries translated
//!   from the player's Xbox 360 database (no stock `twins`), the textures the translation reads named one by one.
//!
//! The database is then written section by section (parameter blocks, binding tables, register tables, vertex and
//! pixel shaders, programs with their keys, vertex layouts, entry / fragment / mesh-part names, entry groups) as
//! *runs* of pool records. A record that names another record (a shader its parameter block, binding and register
//! table; a program its shaders and parameter blocks; a group its programs) names it by content: the written record
//! with the same bytes (shaders and programs: with the same bytes of what they name), the last one of them unless the
//! run says which (`@k`: the k-th before the last; a content with fewer, its first). A record no selector names right
//! gets a `fix` line. The text holds names, counts and indices only: no record's bytes.
//!
//! Why a composition and not the stage functions alone: the reference module's databases are the pass run twice by
//! battlefield-opfor's install (before ONS-RESTORE-MERGE made it idempotent): each run appended every translated
//! shader, its parameter block and binding table again, the first run's left unreferenced. Today's pass writes each
//! once. The runs repeat those records where the reference has them, from the pass's own output (see
//! `docs/reference/onslaught-stages.md`, "The shader pass").
#![allow(
    clippy::many_single_char_names,
    reason = "record, pool, section, key: the short names of the composition's loops"
)]
#![allow(
    clippy::indexing_slicing,
    reason = "indices are checked against their sections before use (`get`), or come from the same database"
)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write;
use std::sync::Mutex;

use x360_frostbite_shaders::bundles::{self, TexIndex};
use x360_frostbite_shaders::shaderdb::{self, Named, Shader, ShaderDb};
use x360_frostbite_shaders::translate::{TexHeader, Textures};
use xenolith_recipe::text::{Entry, Op, Recipe};
use xenolith_recipe::{OpCx, OpHandler};

use crate::onslaught::markv;
use crate::onslaught::support::shaderdb_merge::{Kind, Merger};

/// The op kind.
pub const KIND: &str = "shdb";

/// The sections, in file order (programs carry their keys).
pub const SECTIONS: [&str; 11] = [
    "params",
    "bindings",
    "regs",
    "vs",
    "ps",
    "programs",
    "layouts",
    "entries",
    "fragments",
    "parts",
    "groups",
];
const PARAMS: usize = 0;
const BINDINGS: usize = 1;
const REGS: usize = 2;
const VS: usize = 3;
const PS: usize = 4;
const PROGRAMS: usize = 5;
const GROUPS: usize = 10;
/// Runs on one text line at most (the lines stay short).
const RUNS_PER_LINE: usize = 10;

/// The most pools a body may make (round ONS-FIX-2, review finding S3; the Onslaught bodies make 4). Each pool that
/// is not `db` runs a whole stage and keeps its database in memory.
pub const MAX_POOLS: usize = 8;
/// The most records a body's runs may write in one section (the largest Onslaught section holds 26,386; a group
/// names its programs with 16-bit indices).
pub const MAX_SECTION_RECORDS: usize = 1 << 17;
/// The most records a body's runs may write in all (the largest Onslaught body writes 53,653).
pub const MAX_RECORDS: usize = 1 << 19;
/// The largest database a body may write when the entry declares no size (an entry's declared size bounds it
/// otherwise).
pub const MAX_DB_BYTES: usize = 256 << 20;
/// The pool kinds.
pub const POOL_KINDS: [&str; 4] = ["db", "merge", "markv", "xlat"];

type Key = [u8; 20];
type Res<T> = Result<T, String>;

fn digest(parts: &[&[u8]]) -> Key {
    let mut h = sha1_smol::Sha1::new();
    for p in parts {
        h.update(&(p.len() as u64).to_le_bytes());
        h.update(p);
    }
    h.digest().bytes()
}

fn refs(p: &[u8]) -> Res<[usize; 4]> {
    shaderdb::query::program_refs(p, false)
        .map(|r| r.map(|x| x as usize))
        .ok_or_else(|| "a program record cut short".to_owned())
}

/// Every record's content key, per section ([`SECTIONS`]).
fn keys_of(db: &ShaderDb<'_>) -> Res<[Vec<Key>; 11]> {
    let leaf = |v: &[&[u8]]| v.iter().map(|x| digest(&[x])).collect::<Vec<_>>();
    let params = leaf(&db.params);
    let bindings = leaf(&db.bindings);
    let regs = leaf(&db.regs);
    let shader = |s: &Shader<'_>| -> Res<Key> {
        let (Some(p), Some(b), Some(r)) = (
            db.params.get(s.param as usize),
            db.bindings.get(s.binding as usize),
            db.regs.get(s.regs as usize),
        ) else {
            return Err("a shader names a table past its section".into());
        };
        Ok(digest(&[s.guid, s.code, s.tail, p, b, r]))
    };
    let vs = db.vs.iter().map(shader).collect::<Res<Vec<_>>>()?;
    let ps = db.ps.iter().map(shader).collect::<Res<Vec<_>>>()?;
    let mut programs = Vec::with_capacity(db.programs.len());
    for (p, k) in db.programs.iter().zip(&db.keys) {
        let [v, f, a, b] = refs(p)?;
        let (Some(v), Some(f), Some(a), Some(b)) = (vs.get(v), ps.get(f), params.get(a), params.get(b)) else {
            return Err("a program names a record past its section".into());
        };
        programs.push(digest(&[p.get(..0x20).unwrap_or_default(), v, f, a, b, k]));
    }
    let named = |v: &[Named<'_>]| v.iter().map(|n| digest(&[&n.name, n.guid])).collect::<Vec<_>>();
    let mut groups = Vec::with_capacity(db.groups.len());
    for (g, list) in &db.groups {
        let mut parts: Vec<&[u8]> = vec![g];
        for &i in list {
            parts.push(
                programs
                    .get(usize::from(i))
                    .ok_or("a group names a program past its section")?,
            );
        }
        groups.push(digest(&parts));
    }
    Ok([
        params,
        bindings,
        regs,
        vs,
        ps,
        programs,
        leaf(&db.layouts),
        named(&db.entries),
        named(&db.fragments),
        named(&db.parts),
        groups,
    ])
}

fn section_len(db: &ShaderDb<'_>, sec: usize) -> usize {
    match sec {
        PARAMS => db.params.len(),
        BINDINGS => db.bindings.len(),
        REGS => db.regs.len(),
        VS => db.vs.len(),
        PS => db.ps.len(),
        PROGRAMS => db.programs.len(),
        6 => db.layouts.len(),
        7 => db.entries.len(),
        8 => db.fragments.len(),
        9 => db.parts.len(),
        _ => db.groups.len(),
    }
}

/// A run of pool records: `pool`'s records `start..start + len` of the section; `occ` which of the written records
/// with the content a reference names (`None` the last).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The pool.
    pub pool: usize,
    /// The first record.
    pub start: usize,
    /// How many.
    pub len: usize,
    /// The occurrence a reference takes.
    pub occ: Option<usize>,
}

/// One field set by hand: (section, record, field, value). Shader fields 0 parameter block, 1 binding table, 2
/// register table; program fields 0 vertex shader, 1 pixel shader, 2 and 3 its parameter blocks; a group's field is
/// its k-th program.
pub type Fix = (usize, usize, usize, u32);

/// The composition of one database.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// The file's version.
    pub version: u32,
    /// The byte after it.
    pub flag: u8,
    /// Per section, its runs.
    pub runs: [Vec<Run>; 11],
    /// Fields set by hand.
    pub fixes: Vec<Fix>,
}

struct Occ {
    lists: [HashMap<Key, Vec<usize>>; 11],
}

impl Occ {
    fn new() -> Self {
        Self {
            lists: Default::default(),
        }
    }

    fn push(&mut self, sec: usize, k: Key, at: usize) {
        self.lists[sec].entry(k).or_default().push(at);
    }

    fn pick(&self, sec: usize, k: &Key, occ: Option<usize>) -> Res<u32> {
        let l = self.lists[sec]
            .get(k)
            .ok_or_else(|| format!("{}: a record named that is not written before it", SECTIONS[sec]))?;
        let i = match occ {
            None => l.last(),
            // `@n` counts back from the last; a content with fewer occurrences takes its first
            Some(n) => l.get(n.checked_add(1).map_or(0, |m| l.len().saturating_sub(m))),
        };
        i.and_then(|&i| u32::try_from(i).ok())
            .ok_or_else(|| "an empty occurrence list".to_owned())
    }
}

/// The records a plan's runs write, per section and in all, checked against [`MAX_SECTION_RECORDS`] and
/// [`MAX_RECORDS`] (round ONS-FIX-2, review finding S3: a run may repeat a whole pool section, so the counts are
/// bounded before anything is pushed).
///
/// # Errors
/// A count past a limit (or past `usize`).
pub fn plan_records(plan: &Plan) -> Res<usize> {
    let mut all = 0usize;
    for (sec, runs) in plan.runs.iter().enumerate() {
        let mut n = 0usize;
        for r in runs {
            n = n
                .checked_add(r.len)
                .filter(|&n| n <= MAX_SECTION_RECORDS)
                .ok_or_else(|| format!("{}: more than {MAX_SECTION_RECORDS} records", SECTIONS[sec]))?;
        }
        all = all
            .checked_add(n)
            .filter(|&a| a <= MAX_RECORDS)
            .ok_or_else(|| format!("more than {MAX_RECORDS} records in all"))?;
    }
    if plan.fixes.len() > MAX_RECORDS {
        return Err(format!("more than {MAX_RECORDS} fixes"));
    }
    Ok(all)
}

/// The database a plan writes from its pools, at most `limit` bytes long (the entry's declared size).
///
/// # Errors
/// A run past its pool's section (or past `usize`), more records than [`plan_records`] allows, a reference to a
/// record not written before it, a fix past its section, a database longer than `limit`.
#[allow(clippy::too_many_lines, reason = "the sections, in order")]
pub fn compose(pools: &[ShaderDb<'_>], keys: &[[Vec<Key>; 11]], plan: &Plan, limit: usize) -> Res<Vec<u8>> {
    plan_records(plan)?;
    let mut occ = Occ::new();
    let each = |sec: usize, f: &mut dyn FnMut(usize, usize, Option<usize>) -> Res<()>| -> Res<()> {
        for r in &plan.runs[sec] {
            let p = pools.get(r.pool).ok_or("a run names no pool")?;
            let end = r
                .start
                .checked_add(r.len)
                .filter(|&e| e <= section_len(p, sec))
                .ok_or_else(|| format!("{}: a run past its pool's section", SECTIONS[sec]))?;
            for i in r.start..end {
                f(r.pool, i, r.occ)?;
            }
        }
        Ok(())
    };
    let mut leaf: [Vec<&[u8]>; 3] = Default::default();
    for sec in [PARAMS, BINDINGS, REGS] {
        let mut out = Vec::new();
        each(sec, &mut |p, i, _| {
            let d = &pools[p];
            out.push(match sec {
                PARAMS => d.params[i],
                BINDINGS => d.bindings[i],
                _ => d.regs[i],
            });
            occ.push(sec, keys[p][sec][i], out.len() - 1);
            Ok(())
        })?;
        leaf[sec] = out;
    }
    let mut shaders: [Vec<Shader<'_>>; 2] = Default::default();
    for (n, sec) in [VS, PS].into_iter().enumerate() {
        let mut out = Vec::new();
        each(sec, &mut |p, i, o| {
            let d = &pools[p];
            let s = if sec == VS { &d.vs[i] } else { &d.ps[i] };
            let k = &keys[p];
            out.push(Shader {
                guid: s.guid,
                code: s.code,
                tail: s.tail,
                param: occ.pick(PARAMS, &k[PARAMS][s.param as usize], o)?,
                binding: occ.pick(BINDINGS, &k[BINDINGS][s.binding as usize], o)?,
                regs: occ.pick(REGS, &k[REGS][s.regs as usize], o)?,
            });
            occ.push(sec, k[sec][i], out.len() - 1);
            Ok(())
        })?;
        shaders[n] = out;
    }
    let mut programs: Vec<Vec<u8>> = Vec::new();
    let mut pkeys: Vec<&[u8]> = Vec::new();
    each(PROGRAMS, &mut |p, i, o| {
        let d = &pools[p];
        let k = &keys[p];
        let [v, f, a, b] = refs(d.programs[i])?;
        let mut rec = d.programs[i].get(..0x20).ok_or("a program record cut short")?.to_vec();
        for x in [
            occ.pick(VS, &k[VS][v], o)?,
            occ.pick(PS, &k[PS][f], o)?,
            occ.pick(PARAMS, &k[PARAMS][a], o)?,
            occ.pick(PARAMS, &k[PARAMS][b], o)?,
        ] {
            rec.extend(x.to_le_bytes());
        }
        programs.push(rec);
        pkeys.push(d.keys[i]);
        occ.push(PROGRAMS, k[PROGRAMS][i], programs.len() - 1);
        Ok(())
    })?;
    let mut layouts = Vec::new();
    each(6, &mut |p, i, _| {
        layouts.push(pools[p].layouts[i]);
        Ok(())
    })?;
    let mut names: [Vec<Named<'_>>; 3] = Default::default();
    for (n, sec) in [7, 8, 9].into_iter().enumerate() {
        let mut out = Vec::new();
        each(sec, &mut |p, i, _| {
            let d = &pools[p];
            out.push(match sec {
                7 => d.entries[i].clone(),
                8 => d.fragments[i].clone(),
                _ => d.parts[i].clone(),
            });
            Ok(())
        })?;
        names[n] = out;
    }
    let mut groups: Vec<(&[u8], Vec<u16>)> = Vec::new();
    each(GROUPS, &mut |p, i, o| {
        let d = &pools[p];
        let (g, list) = &d.groups[i];
        let mut out = Vec::with_capacity(list.len());
        for &x in list {
            let at = occ.pick(PROGRAMS, &keys[p][PROGRAMS][usize::from(x)], o)?;
            out.push(u16::try_from(at).map_err(|_| "a group index past u16")?);
        }
        groups.push((*g, out));
        Ok(())
    })?;
    for &(sec, i, field, v) in &plan.fixes {
        let bad = || {
            format!(
                "fix {} {i} {field}: past its section",
                SECTIONS.get(sec).unwrap_or(&"?")
            )
        };
        match sec {
            VS | PS => {
                let s = shaders[sec - VS].get_mut(i).ok_or_else(bad)?;
                match field {
                    0 => s.param = v,
                    1 => s.binding = v,
                    2 => s.regs = v,
                    _ => return Err(bad()),
                }
            }
            PROGRAMS => {
                let r = programs.get_mut(i).ok_or_else(bad)?;
                let at = field.checked_mul(4).and_then(|x| x.checked_add(0x20)).ok_or_else(bad)?;
                r.get_mut(at..at.checked_add(4).ok_or_else(bad)?)
                    .ok_or_else(bad)?
                    .copy_from_slice(&v.to_le_bytes());
            }
            GROUPS => {
                let g = groups.get_mut(i).ok_or_else(bad)?;
                *g.1.get_mut(field).ok_or_else(bad)? = u16::try_from(v).map_err(|_| bad())?;
            }
            _ => return Err(bad()),
        }
    }
    let [params, bindings, regs] = leaf;
    let [vs, ps] = shaders;
    let [entries, fragments, parts] = names;
    // the records' own bytes, which the file holds at the least: past `limit`, nothing is written
    let least = params
        .iter()
        .chain(&bindings)
        .chain(&regs)
        .chain(&layouts)
        .map(|x| x.len())
        .chain(vs.iter().chain(&ps).map(|s| s.code.len()))
        .chain(entries.iter().chain(&fragments).chain(&parts).map(|n| n.name.len()))
        .fold(0usize, usize::saturating_add);
    if least > limit {
        return Err(format!(
            "the database would be more than {limit} bytes (the entry's size)"
        ));
    }
    let db = ShaderDb {
        big_endian: false,
        version: plan.version,
        flag: plan.flag,
        params,
        bindings,
        regs,
        vs,
        ps,
        programs: programs.iter().map(Vec::as_slice).collect(),
        keys: pkeys,
        layouts,
        entries,
        fragments,
        parts,
        groups,
    };
    let out = shaderdb::write(&db);
    if out.len() > limit {
        return Err(format!(
            "the database is {} bytes, more than {limit} (the entry's size)",
            out.len()
        ));
    }
    Ok(out)
}

/// The one selector that gives each of a record's reference fields (section, content, index) its record, if there is
/// one: `k` counts back from the content's last occurrence, a content with fewer occurrences taking its first. The
/// translation's second run appended its records after the first run's, so a record of the first run sits as far
/// before the last as the records it names.
#[allow(
    clippy::option_option,
    reason = "no selector fits / the last / the k-th before the last"
)]
fn wanted(occ: &Occ, fields: &[(usize, Key, usize)]) -> Option<Option<usize>> {
    let mut back = Vec::with_capacity(fields.len());
    for (sec, k, v) in fields {
        let l = occ.lists[*sec].get(k)?;
        let pos = l.iter().position(|x| x == v)?;
        back.push((l.len() - 1 - pos, pos == 0));
    }
    let k = back.iter().map(|b| b.0).max().unwrap_or(0);
    back.iter()
        .all(|&(d, first)| d == k || first)
        .then_some((k > 0).then_some(k))
}

/// The plan that writes `target` from the pools: each section's records matched by content, as long runs as the
/// pools give, then the occurrences the references take.
///
/// # Errors
/// A record no pool has (its section and index).
#[allow(clippy::too_many_lines, reason = "the sections, in order")]
pub fn decompose(target: &ShaderDb<'_>, keys: &[[Vec<Key>; 11]]) -> Res<Plan> {
    let tk = keys_of(target)?;
    let mut plan = Plan {
        version: target.version,
        flag: target.flag,
        ..Plan::default()
    };
    // 1. runs by content
    let mut raw: [Vec<(usize, usize, usize)>; 11] = Default::default();
    for sec in 0..11 {
        let mut ix: HashMap<&Key, Vec<(usize, usize)>> = HashMap::new();
        for (p, k) in keys.iter().enumerate() {
            for (i, key) in k[sec].iter().enumerate() {
                let v = ix.entry(key).or_default();
                if v.len() < 8 {
                    v.push((p, i));
                }
            }
        }
        let t = &tk[sec];
        let mut runs: Vec<(usize, usize, usize)> = Vec::new();
        let mut at = 0;
        while at < t.len() {
            if let Some(last) = runs.last_mut() {
                let (p, s, l) = *last;
                if keys[p][sec].get(s + l) == Some(&t[at]) {
                    last.2 += 1;
                    at += 1;
                    continue;
                }
            }
            let cands = ix
                .get(&t[at])
                .ok_or_else(|| format!("{} {at}: no pool has the record", SECTIONS[sec]))?;
            let reach = |&(p, i): &(usize, usize)| {
                let mut n = 0;
                while n < 4096 && at + n < t.len() && keys[p][sec].get(i + n) == Some(&t[at + n]) {
                    n += 1;
                }
                n
            };
            let best = cands
                .iter()
                .copied()
                .max_by_key(|c| (reach(c), std::cmp::Reverse(c.0), std::cmp::Reverse(c.1)))
                .ok_or("no candidate")?;
            runs.push((best.0, best.1, 1));
            at += 1;
        }
        raw[sec] = runs;
    }
    // 2. occurrences: the target's own lists (the composition writes the same records in the same places)
    let mut occ = Occ::new();
    for (sec, keys) in tk.iter().enumerate() {
        for (i, k) in keys.iter().enumerate() {
            occ.push(sec, *k, i);
        }
    }
    for sec in 0..11 {
        let mut out: Vec<Run> = Vec::new();
        let mut at = 0usize;
        for &(p, s, l) in &raw[sec] {
            for n in 0..l {
                let t = at + n;
                let fields: Vec<(usize, Key, usize)> = match sec {
                    VS | PS => {
                        let sh = if sec == VS { &target.vs[t] } else { &target.ps[t] };
                        vec![
                            (PARAMS, tk[PARAMS][sh.param as usize], sh.param as usize),
                            (BINDINGS, tk[BINDINGS][sh.binding as usize], sh.binding as usize),
                            (REGS, tk[REGS][sh.regs as usize], sh.regs as usize),
                        ]
                    }
                    PROGRAMS => {
                        let [v, f, a, b] = refs(target.programs[t])?;
                        vec![
                            (VS, tk[VS][v], v),
                            (PS, tk[PS][f], f),
                            (PARAMS, tk[PARAMS][a], a),
                            (PARAMS, tk[PARAMS][b], b),
                        ]
                    }
                    GROUPS => target.groups[t]
                        .1
                        .iter()
                        .map(|&x| (PROGRAMS, tk[PROGRAMS][usize::from(x)], usize::from(x)))
                        .collect(),
                    _ => Vec::new(),
                };
                let sel = if fields.is_empty() {
                    Some(None)
                } else {
                    wanted(&occ, &fields)
                };
                let o = if let Some(o) = sel {
                    o
                } else {
                    // each field that the last occurrence does not give is set by hand
                    for (k, (fsec, key, v)) in fields.iter().enumerate() {
                        if occ.pick(*fsec, key, None)? as usize != *v {
                            plan.fixes
                                .push((sec, t, k, u32::try_from(*v).map_err(|_| "index past u32")?));
                        }
                    }
                    None
                };
                match out.last_mut() {
                    Some(r) if r.pool == p && r.start + r.len == s + n && r.occ == o => r.len += 1,
                    _ => out.push(Run {
                        pool: p,
                        start: s + n,
                        len: 1,
                        occ: o,
                    }),
                }
            }
            at += l;
        }
        plan.runs[sec] = out;
    }
    Ok(plan)
}

// ---------------------------------------------------------------- the body

/// A pool's recipe: how the op makes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PoolSpec {
    /// Its name in the runs.
    pub name: String,
    /// `db`, `merge`, `markv` or `xlat`.
    pub how: String,
    /// `db`: the source entry (`<src>:<entry>`); otherwise the base pool's name.
    pub arg: String,
    /// `merge`: the entries needed.
    pub need: Vec<String>,
    /// `merge`: the donor databases, in order (`<src>:<entry>`).
    pub donors: Vec<String>,
    /// `markv`: the console database, the mesh set, the LODs (`<src>:<entry>`) and each donor level's three
    /// databases.
    pub mcon: String,
    /// `markv`: the console mesh set.
    pub mset: String,
    /// `markv`: the console LOD meshes in order.
    pub mlods: Vec<String>,
    /// `markv`: (donor level, its Dx9, Dx10, Dx11 databases).
    pub mdonors: Vec<(String, [String; 3])>,
    /// `xlat`: the Xbox 360 database.
    pub xbox: String,
    /// `xlat`: the databases whose entry names are stock twins (not translated).
    pub twins: Vec<String>,
    /// `xlat`: the textures the translation reads: (`pc` or `con`, `<src>:<entry>`, the name it is found by when
    /// not the entry's own).
    pub tex: Vec<(String, String, String)>,
}

/// An op body: the Dx, the pools and the plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Body {
    /// 9, 10 or 11.
    pub dx: u32,
    /// The pools, in the order they are made.
    pub pools: Vec<PoolSpec>,
    /// The composition.
    pub plan: Plan,
}

impl Body {
    /// The body's lines.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![
            format!("dx {}", self.dx),
            format!("head {} {}", self.plan.version, self.plan.flag),
        ];
        for p in &self.pools {
            out.push(format!("pool {} {} {}", p.name, p.how, p.arg));
            out.extend(p.need.iter().map(|n| format!("need {} {n}", p.name)));
            out.extend(p.donors.iter().map(|n| format!("donor {} {n}", p.name)));
            if !p.mcon.is_empty() {
                out.push(format!("mcon {} {}", p.name, p.mcon));
                out.push(format!("mset {} {}", p.name, p.mset));
            }
            out.extend(p.mlods.iter().map(|n| format!("mlod {} {n}", p.name)));
            for (lv, d) in &p.mdonors {
                out.push(format!("mdonor {} {lv} {} {} {}", p.name, d[0], d[1], d[2]));
            }
            if !p.xbox.is_empty() {
                out.push(format!("xbox {} {}", p.name, p.xbox));
            }
            out.extend(p.twins.iter().map(|n| format!("twins {} {n}", p.name)));
            for (k, n, a) in &p.tex {
                let mut l = format!("tex {} {k} {n}", p.name);
                if !a.is_empty() {
                    let _ = write!(l, " {a}");
                }
                out.push(l);
            }
        }
        for (sec, runs) in self.plan.runs.iter().enumerate() {
            for chunk in runs.chunks(RUNS_PER_LINE) {
                let mut l = SECTIONS[sec].to_owned();
                for r in chunk {
                    let pool = self.pools.get(r.pool).map_or("?", |p| p.name.as_str());
                    let _ = write!(l, " {pool}.{}+{}", r.start, r.len);
                    if let Some(o) = r.occ {
                        let _ = write!(l, "@{o}");
                    }
                }
                out.push(l);
            }
        }
        for (sec, i, f, v) in &self.plan.fixes {
            out.push(format!("fix {} {i} {f} {v}", SECTIONS[*sec]));
        }
        out
    }

    /// Reads a body's lines.
    ///
    /// # Errors
    /// A line this reader does not know, a malformed one.
    #[allow(clippy::too_many_lines, reason = "one arm per line kind")]
    pub fn parse(lines: &[String]) -> Res<Self> {
        let mut b = Self::default();
        let num = |s: &str| s.parse::<usize>().map_err(|_| format!("`{s}`: not a number"));
        for l in lines {
            let (kw, rest) = l.split_once(' ').unwrap_or((l.as_str(), ""));
            let pool_of = |b: &mut Self, rest: &str| -> Res<(usize, String)> {
                let (name, arg) = rest.split_once(' ').unwrap_or((rest, ""));
                let i = b
                    .pools
                    .iter()
                    .position(|p| p.name == name)
                    .ok_or_else(|| format!("`{l}`: no pool `{name}`"))?;
                Ok((i, arg.to_owned()))
            };
            match kw {
                "dx" => b.dx = u32::try_from(num(rest)?).map_err(|_| "dx")?,
                "head" => {
                    let (v, f) = rest.split_once(' ').ok_or("head")?;
                    b.plan.version = u32::try_from(num(v)?).map_err(|_| "head")?;
                    b.plan.flag = u8::try_from(num(f)?).map_err(|_| "head")?;
                }
                "pool" => {
                    let mut it = rest.splitn(3, ' ');
                    let (Some(name), Some(how), Some(arg)) = (it.next(), it.next(), it.next()) else {
                        return Err(format!("`{l}`: pool <name> <how> <arg>"));
                    };
                    b.pools.push(PoolSpec {
                        name: name.to_owned(),
                        how: how.to_owned(),
                        arg: arg.to_owned(),
                        ..PoolSpec::default()
                    });
                }
                "need" | "donor" | "mcon" | "mset" | "mlod" | "xbox" | "twins" => {
                    let (i, arg) = pool_of(&mut b, rest)?;
                    let p = &mut b.pools[i];
                    match kw {
                        "need" => p.need.push(arg),
                        "donor" => p.donors.push(arg),
                        "mcon" => p.mcon = arg,
                        "mset" => p.mset = arg,
                        "mlod" => p.mlods.push(arg),
                        "xbox" => p.xbox = arg,
                        _ => p.twins.push(arg),
                    }
                }
                "mdonor" => {
                    let (i, arg) = pool_of(&mut b, rest)?;
                    let v: Vec<&str> = arg.split(' ').collect();
                    let [lv, a, c, d] = v.as_slice() else {
                        return Err(format!("`{l}`: mdonor <pool> <level> <dx9> <dx10> <dx11>"));
                    };
                    b.pools[i]
                        .mdonors
                        .push(((*lv).to_owned(), [(*a).to_owned(), (*c).to_owned(), (*d).to_owned()]));
                }
                "tex" => {
                    let (i, arg) = pool_of(&mut b, rest)?;
                    let v: Vec<&str> = arg.split(' ').collect();
                    let (k, n, a) = match v.as_slice() {
                        [k, n] => (*k, *n, ""),
                        [k, n, a] => (*k, *n, *a),
                        _ => return Err(format!("`{l}`: tex <pool> pc|con <src>:<entry> [<name>]")),
                    };
                    b.pools[i].tex.push((k.to_owned(), n.to_owned(), a.to_owned()));
                }
                "fix" => {
                    let v: Vec<&str> = rest.split(' ').collect();
                    let [sec, i, f, val] = v.as_slice() else {
                        return Err(format!("`{l}`: fix <section> <record> <field> <value>"));
                    };
                    let s = SECTIONS
                        .iter()
                        .position(|x| x == sec)
                        .ok_or_else(|| format!("`{l}`: no section `{sec}`"))?;
                    b.plan
                        .fixes
                        .push((s, num(i)?, num(f)?, u32::try_from(num(val)?).map_err(|_| "fix value")?));
                }
                _ => {
                    let sec = SECTIONS
                        .iter()
                        .position(|x| *x == kw)
                        .ok_or_else(|| format!("`{l}`: unknown line"))?;
                    for tok in rest.split(' ').filter(|t| !t.is_empty()) {
                        let (pool, r) = tok.split_once('.').ok_or_else(|| format!("run `{tok}`"))?;
                        let (r, occ) = match r.split_once('@') {
                            Some((r, o)) => (r, Some(num(o)?)),
                            None => (r, None),
                        };
                        let (s, n) = r.split_once('+').ok_or_else(|| format!("run `{tok}`"))?;
                        let p = b
                            .pools
                            .iter()
                            .position(|x| x.name == pool)
                            .ok_or_else(|| format!("run `{tok}`: no pool `{pool}`"))?;
                        b.plan.runs[sec].push(Run {
                            pool: p,
                            start: num(s)?,
                            len: num(n)?,
                            occ,
                        });
                    }
                }
            }
        }
        b.validate()?;
        Ok(b)
    }

    /// The body's limits (round ONS-FIX-2, review finding S3), checked before any pool is made: at most
    /// [`MAX_POOLS`] pools of a known kind with distinct names; a pool that is not `db` names a pool made before it,
    /// and each pool is the base of at most one other; runs within `usize` and within [`plan_records`]' limits; a
    /// selector no deeper than a section can be.
    ///
    /// # Errors
    /// The first limit broken.
    pub fn validate(&self) -> Res<()> {
        if self.pools.len() > MAX_POOLS {
            return Err(format!("{} pools (at most {MAX_POOLS})", self.pools.len()));
        }
        let mut based: HashSet<&str> = HashSet::new();
        for (i, p) in self.pools.iter().enumerate() {
            if !POOL_KINDS.contains(&p.how.as_str()) {
                return Err(format!("pool `{}`: unknown kind `{}`", p.name, p.how));
            }
            let earlier = self.pools.get(..i).unwrap_or_default();
            if earlier.iter().any(|q| q.name == p.name) {
                return Err(format!("pool `{}` is made twice", p.name));
            }
            if p.how != "db" {
                if !earlier.iter().any(|q| q.name == p.arg) {
                    return Err(format!("pool `{}`: its base `{}` is not made before it", p.name, p.arg));
                }
                if !based.insert(p.arg.as_str()) {
                    return Err(format!("pool `{}` is the base of more than one pool", p.arg));
                }
            }
        }
        for (sec, runs) in self.plan.runs.iter().enumerate() {
            for r in runs {
                if r.start.checked_add(r.len).is_none() {
                    return Err(format!("{}: a run past `usize`", SECTIONS[sec]));
                }
                if r.occ.is_some_and(|o| o >= MAX_SECTION_RECORDS) {
                    return Err(format!("{}: a selector past any section", SECTIONS[sec]));
                }
            }
        }
        plan_records(&self.plan).map(|_| ())
    }

    /// Every source entry (`(source id, entry)`) the body reads.
    #[must_use]
    pub fn reads(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let mut add = |s: &str| {
            if let Some((src, n)) = s.split_once(':') {
                let k = (src.to_owned(), n.to_owned());
                if !out.contains(&k) {
                    out.push(k);
                }
            }
        };
        for p in &self.pools {
            if p.how == "db" {
                add(&p.arg);
            }
            p.donors.iter().for_each(|d| add(d));
            for s in [&p.mcon, &p.mset, &p.xbox] {
                if !s.is_empty() {
                    add(s);
                }
            }
            for d in p.mlods.iter().chain(&p.twins) {
                add(d);
            }
            for (_, d) in &p.mdonors {
                for x in d {
                    add(x);
                }
            }
            for (_, d, _) in &p.tex {
                add(d);
            }
        }
        out
    }
}

// ---------------------------------------------------------------- making the pools

fn parse_pc(data: &[u8], dx: u32) -> Res<ShaderDb<'_>> {
    shaderdb::parse(data, dx, false).map_err(|e| format!("Dx{dx} database: {e}"))
}

/// The names of the textures a translation looked up and found, in the order of first use: (`pc` / `con`, name).
#[derive(Default)]
pub struct TexLog {
    /// The names.
    pub seen: Mutex<Vec<(bool, Vec<u8>)>>,
}

/// A texture index that writes down what it is asked for and finds.
pub struct Recording<'t> {
    /// The index.
    pub inner: &'t TexIndex,
    /// The log.
    pub log: &'t TexLog,
}

impl Textures for Recording<'_> {
    fn pc(&self, name: &[u8]) -> Option<TexHeader> {
        let h = self.inner.pc(name);
        if h.is_some()
            && let Ok(mut v) = self.log.seen.lock()
            && !v.iter().any(|(c, n)| !*c && n == name)
        {
            v.push((false, name.to_vec()));
        }
        h
    }
    fn console(&self, name: &[u8]) -> Option<TexHeader> {
        let h = self.inner.console(name);
        if h.is_some()
            && let Ok(mut v) = self.log.seen.lock()
            && !v.iter().any(|(c, n)| *c && n == name)
        {
            v.push((true, name.to_vec()));
        }
        h
    }
}

/// Reads a source entry (`<src>:<entry>`).
pub type Reader<'r> = dyn Fn(&str) -> Res<Vec<u8>> + 'r;

/// Makes the pools' bytes, in order. `tex`: the texture index an `xlat` pool uses in place of its `tex` lines (the
/// derive's, recording); `None` builds it from them.
///
/// # Errors
/// A source that does not read, a stage that refuses.
pub fn make_pools(body: &Body, read: &Reader<'_>, tex: Option<&dyn Textures>) -> Res<Vec<Vec<u8>>> {
    let dx = body.dx;
    let mut out: Vec<Vec<u8>> = Vec::new();
    let base_of = |out: &Vec<Vec<u8>>, name: &str| -> Res<usize> {
        body.pools
            .iter()
            .position(|p| p.name == name)
            .filter(|&i| i < out.len())
            .ok_or_else(|| format!("pool `{name}` is not made before it is used"))
    };
    for p in &body.pools {
        let bytes = match p.how.as_str() {
            "db" => read(&p.arg)?,
            "merge" => {
                let bi = base_of(&out, &p.arg)?;
                let base = parse_pc(&out[bi], dx)?;
                let kind = Kind {
                    dx,
                    big: false,
                    key_size: base.key_size(),
                    version: base.version,
                };
                let donors: Vec<Vec<u8>> = p.donors.iter().map(|d| read(d)).collect::<Res<_>>()?;
                let store = crate::onslaught::support::shaderdb_merge::ArenaStore::new();
                let mut m = Merger::new(base, kind.clone(), p.need.clone(), false).map_err(|e| e.to_string())?;
                for (d, label) in donors.iter().zip(&p.donors) {
                    let db = parse_pc(d, dx)?;
                    let k = Kind {
                        dx,
                        big: false,
                        key_size: db.key_size(),
                        version: db.version,
                    };
                    m.add_donor_kept(&&store, &db, &k, label).map_err(|e| e.to_string())?;
                }
                m.finish().map_err(|e| e.to_string())?
            }
            "markv" => {
                let bi = base_of(&out, &p.arg)?;
                let mut donors = BTreeMap::new();
                for (lv, d) in &p.mdonors {
                    donors.insert(lv.clone(), [read(&d[0])?, read(&d[1])?, read(&d[2])?]);
                }
                let inp = markv::Inputs {
                    console_single: read(&p.mcon)?,
                    set: read(&p.mset)?,
                    lods: p.mlods.iter().map(|l| read(l)).collect::<Res<_>>()?,
                    donors,
                };
                inp.clone_db(&out[bi], dx).map_err(|e| e.to_string())?
            }
            "xlat" => {
                let bi = base_of(&out, &p.arg)?;
                let xb = read(&p.xbox)?;
                let w = shaderdb::parse(&xb, 0, true).map_err(|e| format!("xbox shaderdb: {e}"))?;
                let mut twins: HashSet<Vec<u8>> = HashSet::new();
                for t in &p.twins {
                    let d = read(t)?;
                    // the stock level's databases: each of the kind its name says
                    let tdx = shaderdb::open::dx_in_name(t).ok_or_else(|| format!("`{t}`: no Dx in the name"))?;
                    for e in &parse_pc(&d, tdx)?.entries {
                        twins.insert(e.name.to_ascii_lowercase());
                    }
                }
                let own;
                let t: &dyn Textures = if let Some(t) = tex {
                    t
                } else {
                    let mut ix = TexIndex::default();
                    for (k, n, a) in &p.tex {
                        let ty = if k == "con" { "XenonTexture" } else { "ITexture" };
                        let name = if a.is_empty() {
                            n.split_once(':').map_or(n.as_str(), |x| x.1)
                        } else {
                            a
                        };
                        let _ = ix.add_entry(ty, name, &read(n)?);
                    }
                    own = ix;
                    &own
                };
                match bundles::onslaught_db(&w, &out[bi], dx, &[], &twins, t)? {
                    Some((d, _, _)) => d,
                    None => out[bi].clone(),
                }
            }
            other => return Err(format!("pool `{}`: unknown kind `{other}`", p.name)),
        };
        out.push(bytes);
    }
    Ok(out)
}

/// The database a body writes, at most `limit` bytes (the entry's declared size; [`MAX_DB_BYTES`] without one).
///
/// # Errors
/// As [`Body::validate`], [`make_pools`] and [`compose`].
pub fn produce(body: &Body, read: &Reader<'_>, limit: Option<u64>) -> Res<Vec<u8>> {
    body.validate()?;
    let limit = limit.map_or(MAX_DB_BYTES, |l| usize::try_from(l).unwrap_or(usize::MAX));
    let made = make_pools(body, read, None)?;
    let pools: Vec<ShaderDb<'_>> = made.iter().map(|d| parse_pc(d, body.dx)).collect::<Res<_>>()?;
    let keys: Vec<[Vec<Key>; 11]> = pools.iter().map(keys_of).collect::<Res<_>>()?;
    compose(&pools, &keys, &body.plan, limit)
}

/// The derive's half: the plan for `target` over the pools made from `body` (its plan empty), checked by
/// composing it again.
///
/// # Errors
/// A record no pool has, or a composition that does not give the target's bytes back.
pub fn plan_for(body: &Body, made: &[Vec<u8>], target: &[u8]) -> Res<Plan> {
    let pools: Vec<ShaderDb<'_>> = made.iter().map(|d| parse_pc(d, body.dx)).collect::<Res<_>>()?;
    let keys: Vec<[Vec<Key>; 11]> = pools.iter().map(keys_of).collect::<Res<_>>()?;
    let t = parse_pc(target, body.dx)?;
    let plan = decompose(&t, &keys)?;
    let again = compose(&pools, &keys, &plan, target.len())?;
    if again != target {
        return Err("the composition does not give the database back".into());
    }
    Ok(plan)
}

/// A summary of a plan: runs and fixes per section.
#[must_use]
pub fn plan_stats(plan: &Plan) -> BTreeMap<String, (usize, usize)> {
    let mut m = BTreeMap::new();
    for (sec, r) in plan.runs.iter().enumerate() {
        m.insert(SECTIONS[sec].to_owned(), (r.len(), 0));
    }
    for f in &plan.fixes {
        if let Some(x) = m.get_mut(SECTIONS[f.0]) {
            x.1 += 1;
        }
    }
    m
}

// ---------------------------------------------------------------- the handler

/// The `shdb` op's handler.
pub struct ShdbOp;

fn body_of<'r>(recipe: &'r Recipe, entry: &Entry) -> Option<&'r xenolith_recipe::text::Body> {
    let Op::Ext { arg, .. } = &entry.op else {
        return None;
    };
    recipe.body(arg).filter(|b| b.kind == KIND)
}

impl OpHandler for ShdbOp {
    fn kind(&self) -> &str {
        KIND
    }

    fn reads(&self, recipe: &Recipe, entry: &Entry) -> Vec<(String, String)> {
        // a body that does not parse is refused by `check` before anything is read
        body_of(recipe, entry)
            .and_then(|b| Body::parse(&b.lines).ok())
            .map_or_else(Vec::new, |b| b.reads())
    }

    fn check(&self, recipe: &Recipe, entry: &Entry) -> Result<(), String> {
        let Op::Ext { arg, .. } = &entry.op else {
            return Err("not an extension op".into());
        };
        let raw = recipe.body(arg).ok_or_else(|| format!("no body `{arg}`"))?;
        if raw.kind != KIND {
            return Err(format!("body `{arg}` is a `{}` body, not `{KIND}`", raw.kind));
        }
        Body::parse(&raw.lines)
            .map(|_| ())
            .map_err(|e| format!("body `{arg}`: {e}"))
    }

    fn produce(&self, cx: &OpCx<'_>, entry: &Entry, out: &mut dyn Write) -> Result<(), String> {
        let Op::Ext { arg, .. } = &entry.op else {
            return Err("not an extension op".into());
        };
        let raw = cx.body(arg).ok_or_else(|| format!("no body `{arg}`"))?;
        if raw.kind != KIND {
            return Err(format!("body `{arg}` is a `{}` body, not `{KIND}`", raw.kind));
        }
        let body = Body::parse(&raw.lines).map_err(|e| format!("body `{arg}`: {e}"))?;
        let read = |s: &str| -> Res<Vec<u8>> {
            let (src, n) = s.split_once(':').ok_or_else(|| format!("`{s}`: <source>:<entry>"))?;
            let mut v = Vec::new();
            cx.read_source_entry(src, n, &mut v)?;
            Ok(v)
        };
        let bytes = produce(&body, &read, cx.declared_size()).map_err(|e| format!("body `{arg}`: {e}"))?;
        out.write_all(&bytes).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_body_reads_back_and_names_its_sources() {
        let lines: Vec<String> = [
            "dx 10",
            "head 7 1",
            "pool b db S1:Levels/MP_002/Shaders/Dx10_Single.res",
            "pool m merge b",
            "need m objects/a/a_mesh",
            "donor m S2:Levels/MP_001/Shaders/Dx10_Single.res",
            "pool x xlat m",
            "xbox x X1:Levels/ONS_MP_002/Shaders/Single.res",
            "twins x S3:Levels/MP_002/Shaders/Dx9_Single.res",
            "tex x pc P1:Textures/A Textures/B",
            "tex x con X1:Textures/C",
            "params b.0+3 x.3+2@1",
            "programs m.0+5",
            "fix programs 4 1 9",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let b = Body::parse(&lines).unwrap();
        assert_eq!(b.dx, 10);
        assert_eq!(b.plan.version, 7);
        assert_eq!(b.plan.runs[PARAMS].len(), 2);
        assert_eq!(b.plan.runs[PARAMS][1].occ, Some(1));
        assert_eq!(b.plan.fixes, vec![(PROGRAMS, 4, 1, 9)]);
        assert_eq!(b.lines(), lines);
        let reads = b.reads();
        assert!(reads.contains(&("P1".to_owned(), "Textures/A".to_owned())));
        assert!(reads.contains(&("S2".to_owned(), "Levels/MP_001/Shaders/Dx10_Single.res".to_owned())));
        assert!(Body::parse(&["params q.0+1".to_owned()]).is_err());
        assert!(Body::parse(&["bogus 1".to_owned()]).is_err());
    }

    fn plan_of(lines: &[&str]) -> Plan {
        let mut v = vec!["dx 9".to_owned(), "head 120 0".into(), "pool b db S1:a.res".into()];
        v.extend(lines.iter().map(|s| (*s).to_owned()));
        Body::parse(&v).unwrap().plan
    }

    #[test]
    fn compose_refuses_runs_and_fixes_past_their_sections_and_output_past_its_size() {
        // review findings S3 / S5: a pool of two 100-byte parameter blocks
        let block = [7u8; 100];
        let db = ShaderDb {
            params: vec![&block, &block[..99]],
            ..ShaderDb::default()
        };
        let keys = vec![keys_of(&db).unwrap()];
        let pools = [db];
        let ok = plan_of(&["params b.0+2"]);
        assert!(compose(&pools, &keys, &ok, 1 << 20).is_ok());
        // a run past its section, and one whose end is past usize (built by hand: the parser refuses it)
        let e = compose(&pools, &keys, &plan_of(&["params b.1+2"]), 1 << 20).unwrap_err();
        assert!(e.contains("past its pool's section"), "{e}");
        let mut wrap = ok.clone();
        wrap.runs[PARAMS] = vec![Run {
            pool: 0,
            start: 1,
            len: usize::MAX,
            occ: None,
        }];
        let e = compose(&pools, &keys, &wrap, 1 << 20).unwrap_err();
        assert!(e.contains("records") || e.contains("past its pool's section"), "{e}");
        // a fix past its section, a fix field past any program record
        let mut fix = ok.clone();
        fix.fixes = vec![(VS, 0, 0, 1)];
        assert!(
            compose(&pools, &keys, &fix, 1 << 20)
                .unwrap_err()
                .contains("past its section")
        );
        fix.fixes = vec![(PROGRAMS, 0, usize::MAX, 1)];
        assert!(
            compose(&pools, &keys, &fix, 1 << 20)
                .unwrap_err()
                .contains("past its section")
        );
        // the output stops at the entry's size: refused before the database is written
        let e = compose(&pools, &keys, &ok, 150).unwrap_err();
        assert!(e.contains("more than 150"), "{e}");
        // a whole section repeated past the record limit is refused before anything is pushed
        let mut many = ok;
        many.runs[PARAMS] = (0..=MAX_SECTION_RECORDS / 2)
            .map(|_| Run {
                pool: 0,
                start: 0,
                len: 2,
                occ: None,
            })
            .collect();
        assert!(
            compose(&pools, &keys, &many, usize::MAX)
                .unwrap_err()
                .contains("records")
        );
    }

    #[test]
    fn a_selector_past_usize_takes_the_first_not_a_panic() {
        // review finding S5: `n + 1` on a recipe number
        let p = [1u8; 20];
        let mut occ = Occ::new();
        for at in [0, 5] {
            occ.push(PARAMS, p, at);
        }
        assert_eq!(occ.pick(PARAMS, &p, Some(usize::MAX)).unwrap(), 0);
        assert_eq!(occ.pick(PARAMS, &p, Some(usize::MAX - 1)).unwrap(), 0);
    }

    #[test]
    fn body_limits_are_checked_when_it_is_read() {
        let base = ["dx 9", "head 120 0", "pool b db S1:a.res"];
        let with = |extra: &[&str]| {
            let mut v: Vec<String> = base.iter().map(|s| (*s).to_owned()).collect();
            v.extend(extra.iter().map(|s| (*s).to_owned()));
            Body::parse(&v)
        };
        for (extra, want) in [
            (&["pool x nope b"][..], "unknown kind"),
            (&["pool x xlat m"][..], "not made before it"),
            (&["pool m merge b", "pool n markv b"][..], "base of more than one"),
            (&["pool b db S1:c.res"][..], "made twice"),
            (&["params b.1+18446744073709551615"][..], "past `usize`"),
            (&["params b.0+1@131072"][..], "selector"),
            (&["programs b.0+131073"][..], "more than"),
        ] {
            let e = with(extra).unwrap_err();
            assert!(e.contains(want), "{extra:?}: {e}");
        }
        let pools: Vec<String> = (0..=MAX_POOLS).map(|k| format!("pool p{k} db S1:a.res")).collect();
        let refs: Vec<&str> = pools.iter().map(String::as_str).collect();
        assert!(with(&refs).unwrap_err().contains("pools (at most"));
        // at the limits: accepted
        assert!(with(&["params b.0+131072@131071"]).is_ok());
    }

    #[test]
    fn selectors_count_back_from_the_last_occurrence() {
        let (p, b) = ([1u8; 20], [2u8; 20]);
        let mut occ = Occ::new();
        // a parameter block written three times (stock, first run, second run), a binding table twice (the runs)
        for at in [0, 5, 9] {
            occ.push(PARAMS, p, at);
        }
        for at in [3, 7] {
            occ.push(BINDINGS, b, at);
        }
        // the second run's shader: the last of each
        assert_eq!(wanted(&occ, &[(PARAMS, p, 9), (BINDINGS, b, 7)]), Some(None));
        // the first run's: one before the last of each
        assert_eq!(wanted(&occ, &[(PARAMS, p, 5), (BINDINGS, b, 3)]), Some(Some(1)));
        assert_eq!(occ.pick(PARAMS, &p, Some(1)).unwrap(), 5);
        assert_eq!(occ.pick(BINDINGS, &b, Some(1)).unwrap(), 3);
        // the stock block with the first run's table: counted back 2 and 1, and 3 is not the table's first
        assert_eq!(wanted(&occ, &[(PARAMS, p, 0), (BINDINGS, b, 7)]), None);
        // a content with fewer occurrences takes its first
        assert_eq!(wanted(&occ, &[(PARAMS, p, 0), (BINDINGS, b, 3)]), Some(Some(2)));
        assert_eq!(occ.pick(BINDINGS, &b, Some(2)).unwrap(), 3);
    }
}
