//! A WW2 level's merged emitter atlases: Project OPFOR's `emitter_atlas.py` (Wake's, `work\ww2\emitter_atlas`) and
//! `ww2_level_install.atlas` (another level's, `work\ww2\emitter_atlas_<lv>`), step for step.
//!
//! 1. The emitters the installed level reaches: the install's own closure on our builds as the install prepares
//!    them (`REMAP` applied to our partitions, in a scratch folder; the level as `edit_level` makes it).
//! 2. Each emitter's authoring atlas: a stock emitter's is its level's (the level its bundle entry is named under);
//!    one of ours is a BF1943 level's when its texture fields equal that level's copy's (the level's own first),
//!    else the BFBC2 level whose copy has its fields - an emitter matching none stops the run.
//! 3. The merged atlases (`ROOT_DONOR`'s format, size and levels where they fit) and the emitters re-pointed
//!    ([`x360_frostbite::emitteratlas::build`]).
//! 4. The proof ([`x360_frostbite::emitteratlas::prove`], `same_but_uv`).
//!
//! The outputs are the Python's files, byte for byte: `partitions/<name>`, `Levels/<NAME>/emittertexture*.res`,
//! `proof.json` (`json.dumps(indent=0)`), `manifest.json` (`indent=1, sort_keys=True`) and `report.txt`.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use x360_frostbite::emitteratlas::{self as ea, Atlas};
use x360_frostbite::shader::pyrepr::float_repr;

use super::bindings::{Binding, ROOT_DONOR};
use super::closure::{self, Inputs, Src};
use super::index::{self, OurFile};
use super::levelfiles;
use super::{OMap, Result, bundle_read, pjoin, pytext, read, write};
use crate::families;

/// The atlas files, in the order the Python wrote them.
pub const ATLASES: [&str; 2] = ["emittertexturealpha.res", "emittertexturenormals.res"];

fn sha1(b: &[u8]) -> String {
    sha1_smol::Sha1::from(b).digest().to_string()
}

fn ea_err(e: Atlas) -> String {
    match e {
        Atlas::Error(m) => format!("EmitterAtlasError: {m}"),
        Atlas::Refused => "EmitterAtlasError: a step the Rust port leaves to the Python reference (refused)".into(),
    }
}

fn parse(data: &[u8]) -> Result<frostbite_core::dbx::DbxFile> {
    frostbite_core::dbx::parse(data).map_err(|e| format!("ValueError: {e}"))
}

/// `is_emitter(data)`: a partition with a drawn `TextureInfo`.
///
/// # Errors
/// A damaged partition.
pub fn is_emitter(data: &[u8]) -> Result<bool> {
    if memchr_find(data, b"TextureOriginU").is_none() {
        return Ok(false);
    }
    let f = parse(data)?;
    let infos = ea::infos(&f).map_err(ea_err)?;
    Ok(infos.iter().any(|i| (0..2).any(|ch| ea::drawn(i, ch))))
}

fn memchr_find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

/// `fields(data)`: sorted (instance lower, name, the UV and normal fields' values).
fn fields(data: &[u8]) -> Result<Vec<(String, String, Vec<f64>)>> {
    let f = parse(data)?;
    let mut out: Vec<(String, String, Vec<f64>)> = ea::infos(&f)
        .map_err(ea_err)?
        .into_iter()
        .map(|i| {
            let v = ea::UV
                .iter()
                .chain(ea::NM.iter())
                .map(|k| {
                    let x = i.values.iter().find(|(n, _)| n == k).map_or(0.0, |p| p.1);
                    if x == 0.0 { 0.0 } else { x }
                })
                .collect();
            (i.instance.to_lowercase(), i.name.clone(), v)
        })
        .collect();
    out.sort_by(|a, b| {
        a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)).then_with(|| {
            a.2.iter()
                .zip(&b.2)
                .map(|(x, y)| x.total_cmp(y))
                .find(|o| o.is_ne())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });
    Ok(out)
}

/// Where an emitter came from: a stock bundle's entry, or one of our files (the build's path, before patching).
#[derive(Debug, Clone)]
enum Where {
    Stock(String, String),
    Ours(String),
}

/// One emitter the level takes: (name, bytes as the install takes them, where from).
type Taken = (String, Vec<u8>, Where);

/// `taken(report)`: {lower name: emitter} in the Python's dict order (ours in the closure's order, then the stock
/// ones bundle by bundle).
#[allow(clippy::too_many_lines, reason = "emitter_atlas.taken, step for step")]
fn taken(
    b: &Binding,
    scratch: &str,
    report: &mut Vec<String>,
) -> Result<(OMap<Taken>, std::sync::Arc<index::StockIndex>)> {
    let ix = index::stock_index(&b.game, &b.lv, &Binding::ww2_levels());
    let hide = index::masked_names(&b.game_path(super::bindings::MASKED_BY));
    let masked = b.masked();
    let mut loaded: HashSet<String> = HashSet::new();
    for bundle in b.loaded().into_iter().chain(index::ondemand_bundles(&b.game)) {
        if std::path::Path::new(&bundle).is_file() {
            for (n, _) in index::live_entries(&bundle, &masked, &hide)? {
                loaded.insert(n.to_lowercase());
            }
        }
    }
    let (mut ours, _) = index::our_files(&b.ours_spec());
    let orig: HashMap<String, String> = ours.iter().map(|(k, (_, p))| (k.to_owned(), p.clone())).collect();
    let spec = Binding::remap_spec();
    let to_list = levelfiles::remap_targets(&spec, &ix, &ours)?;
    let to: HashMap<String, Option<String>> = to_list.iter().cloned().collect();
    let refs: HashMap<String, Option<String>> = spec.refs.iter().cloned().collect();
    let keys: Vec<Vec<u8>> = to_list
        .iter()
        .map(|(k, _)| k.as_bytes().to_vec())
        .chain(
            spec.refs
                .iter()
                .map(|(k, _)| k.rsplit_once('/').map_or(k.as_str(), |x| x.0).as_bytes().to_vec()),
        )
        .collect();
    super::rmtree(scratch)?;
    let dbx_keys: Vec<(String, OurFile)> = ours
        .iter()
        .filter(|(k, _)| k.ends_with(".dbx"))
        .map(|(k, v)| (k.to_owned(), v.clone()))
        .collect();
    for (low, (rel, path)) in dbx_keys {
        let data = read(&path)?;
        let lower = data.to_ascii_lowercase();
        if keys.iter().any(|k| memchr_find(&lower, k).is_some()) {
            let (new, n) = levelfiles::patch_refs(&data, &to, &refs)?;
            if n > 0 {
                let p = pjoin(scratch, &rel);
                write(&p, &new)?;
                ours.insert(&low, (rel, p));
            }
        }
    }
    let level_key = format!("{}.dbx", b.level);
    let level_path = ours
        .get(&level_key)
        .map(|(_, p)| p.clone())
        .ok_or_else(|| format!("KeyError: '{level_key}'"))?;
    let level = levelfiles::edit_level(&read(&level_path)?, &ours, &b.level_spec(), &mut Vec::new())?;
    let empty = HashSet::new();
    let cl = closure::closure(
        &b.closure_spec(),
        &Inputs {
            level_data: &level,
            ours: &ours,
            index: &ix,
            loaded: &loaded,
            preloaded: &empty,
            starts: &[],
        },
        &mut Vec::new(),
    )?;
    let mut out: OMap<Taken> = OMap::new();
    let mut by: Vec<(String, Vec<(String, String, String)>)> = Vec::new();
    for (low, t) in cl.take.iter() {
        if !low.ends_with(".dbx") {
            continue;
        }
        match &t.src {
            Src::Stock(bundle, entry) => {
                if let Some(slot) = by.iter_mut().find(|(x, _)| x == bundle) {
                    slot.1.push((low.to_owned(), t.name.clone(), entry.clone()));
                } else {
                    by.push((bundle.clone(), vec![(low.to_owned(), t.name.clone(), entry.clone())]));
                }
            }
            Src::Path(p) => {
                let data = read(p)?;
                if is_emitter(&data)? {
                    let w = orig.get(low).cloned().unwrap_or_else(|| p.clone());
                    out.insert(low, (t.name.clone(), data, Where::Ours(w)));
                }
            }
            Src::Bytes(_) => return Err(format!("{low}: bytes in the closure's take")),
        }
    }
    for (bundle, items) in by {
        let names: Vec<String> = items.iter().map(|(_, _, n)| n.clone()).collect();
        let mut data = bundle_read(&bundle, &names)?;
        for (low, name, entry) in items {
            let d = data.remove(&entry).ok_or_else(|| format!("KeyError: '{entry}'"))?;
            if is_emitter(&d)? {
                out.insert(&low, (name, d, Where::Stock(bundle.clone(), entry)));
            }
        }
    }
    let stock = out.iter().filter(|(_, v)| matches!(v.2, Where::Stock(..))).count();
    report.push(format!(
        "closure: {} files; {} emitter partitions with drawn texture fields ({stock} stock, {} ours)",
        cl.take.len(),
        out.len(),
        out.len() - stock
    ));
    Ok((out, ix))
}

/// `authoring(...)`: {lower name: source key} of each emitter.
fn authoring(
    emitters: &OMap<Taken>,
    ix: &index::StockIndex,
    src: &families::Src,
    bf_lv: &str,
) -> Result<HashMap<String, String>> {
    use x360_frostbite::effectport;
    let mut stock_dbx: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
    for b in &ix.bundles {
        for (low, name, _) in &b.names {
            if low.starts_with("levels/") && low.ends_with(".dbx") && low.matches('/').count() >= 2 {
                let bare = low.splitn(3, '/').nth(2).unwrap_or_default();
                stock_dbx
                    .entry(bare)
                    .or_default()
                    .push((b.path.as_str(), name.as_str()));
            }
        }
    }
    let mut lvs = vec![bf_lv.to_owned()];
    lvs.extend(
        effectport::levels_of(src)
            .iter()
            .map(|x| x.split('/').nth(1).unwrap_or_default().to_owned()),
    );
    let mut out = HashMap::new();
    let mut unknown = Vec::new();
    for (low, (name, data, w)) in emitters.iter() {
        if let Where::Stock(_, entry) = w {
            out.insert(
                low.to_owned(),
                entry.split('/').nth(1).unwrap_or_default().to_lowercase(),
            );
            continue;
        }
        let mine = fields(data)?;
        let bare = if low.starts_with("levels/") {
            low.splitn(3, '/').nth(2).unwrap_or_default()
        } else {
            low
        };
        let mut hit = None;
        for lv in &lvs {
            let k = format!("levels/{lv}/{bare}");
            if src.has(&k) {
                let d = src.data(&k).map_err(|e| e.to_string())?;
                if fields(&d)? == mine {
                    hit = Some(format!("bf1943:{lv}"));
                    break;
                }
            }
        }
        if hit.is_none() {
            for (b, entry) in stock_dbx.get(bare).map(Vec::as_slice).unwrap_or_default() {
                let d = super::bundle_one(b, entry)?;
                if fields(&d)? == mine {
                    hit = Some(entry.split('/').nth(1).unwrap_or_default().to_lowercase());
                    break;
                }
            }
        }
        match hit {
            Some(k) => {
                out.insert(low.to_owned(), k);
            }
            None => unknown.push(name.clone()),
        }
    }
    if !unknown.is_empty() {
        return Err(format!(
            "{} of our emitters match neither BF1943 Wake's copy nor a BFBC2 level's: {}",
            unknown.len(),
            unknown.iter().take(10).cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(out)
}

/// `sources(keys, index, src)`: (key, atlas pair) in sorted key order.
fn sources(keys: &HashSet<String>, ix: &index::StockIndex, src: &families::Src) -> Result<Vec<(String, ea::Source)>> {
    let mut wh: HashMap<&str, (&str, &str)> = HashMap::new();
    for b in &ix.bundles {
        for (low, name, _) in &b.names {
            if ATLASES.iter().any(|a| low.ends_with(a)) {
                wh.entry(low.as_str()).or_insert((b.path.as_str(), name.as_str()));
            }
        }
    }
    let mut sorted: Vec<&String> = keys.iter().collect();
    sorted.sort();
    let mut out = Vec::new();
    for key in sorted {
        if let Some(lv) = key.strip_prefix("bf1943:") {
            let mut got = Vec::new();
            for a in ATLASES {
                let d = src.data(&format!("levels/{lv}/{a}")).map_err(|e| e.to_string())?;
                got.push(x360_frostbite::texture::convert(&d).map_err(|e| format!("ConvertError: {e}"))?);
            }
            let n = got.pop();
            out.push((key.clone(), (got.pop().unwrap_or_default(), n)));
            continue;
        }
        let mut got = Vec::new();
        for a in ATLASES {
            let k = format!("levels/{key}/{a}");
            let (b, n) = wh
                .get(k.as_str())
                .ok_or_else(|| format!("{k}: in no stock bundle (the atlas its emitters were authored against)"))?;
            got.push(super::bundle_one(b, n)?);
        }
        let n = got.pop();
        out.push((key.clone(), (got.pop().unwrap_or_default(), n)));
    }
    Ok(out)
}

/// `authoring_line(atlases)`.
fn authoring_line<'a>(keys: impl Iterator<Item = &'a String>) -> String {
    let mut count: Vec<(String, usize)> = Vec::new();
    for k in keys {
        if let Some(c) = count.iter_mut().find(|(x, _)| x == k) {
            c.1 += 1;
        } else {
            count.push((k.clone(), 1));
        }
    }
    count.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let parts: Vec<String> = count.iter().map(|(k, v)| format!("{k} {v}")).collect();
    format!("emitters by authoring atlas: {}", parts.join(", "))
}

/// A value as Python's `json.dumps` writes it.
#[derive(Debug, Clone)]
pub(super) enum J {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<J>),
    Obj(Vec<(String, J)>),
}

fn json_str(o: &mut String, s: &str) {
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '\u{8}' => o.push_str("\\b"),
            '\u{c}' => o.push_str("\\f"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut b = [0u16; 2];
                for u in c.encode_utf16(&mut b) {
                    let _ = write!(o, "\\u{u:04x}");
                }
            }
            c => o.push(c),
        }
    }
    o.push('"');
}

impl J {
    pub(super) fn s(v: impl Into<String>) -> Self {
        Self::Str(v.into())
    }

    /// `json.dumps(v, indent=ind, sort_keys=sort)`.
    pub(super) fn dump(&self, ind: usize, sort: bool) -> String {
        let mut o = String::new();
        self.put(&mut o, ind, sort, 0);
        o
    }

    fn put(&self, o: &mut String, ind: usize, sort: bool, depth: usize) {
        let pad = |o: &mut String, d: usize| {
            o.push('\n');
            o.extend(std::iter::repeat_n(' ', ind * d));
        };
        match self {
            Self::Null => o.push_str("null"),
            Self::Bool(b) => o.push_str(if *b { "true" } else { "false" }),
            Self::Int(i) => o.push_str(&i.to_string()),
            Self::Float(x) => o.push_str(&float_repr(*x)),
            Self::Str(s) => json_str(o, s),
            Self::List(v) if v.is_empty() => o.push_str("[]"),
            Self::Obj(v) if v.is_empty() => o.push_str("{}"),
            Self::List(v) => {
                o.push('[');
                for (i, x) in v.iter().enumerate() {
                    if i > 0 {
                        o.push(',');
                    }
                    pad(o, depth + 1);
                    x.put(o, ind, sort, depth + 1);
                }
                pad(o, depth);
                o.push(']');
            }
            Self::Obj(v) => {
                let mut items: Vec<&(String, J)> = v.iter().collect();
                if sort {
                    items.sort_by(|a, b| a.0.cmp(&b.0));
                }
                o.push('{');
                for (i, (k, x)) in items.into_iter().enumerate() {
                    if i > 0 {
                        o.push(',');
                    }
                    pad(o, depth + 1);
                    json_str(o, k);
                    o.push_str(": ");
                    x.put(o, ind, sort, depth + 1);
                }
                pad(o, depth);
                o.push('}');
            }
        }
    }
}

fn row(r: &ea::Row) -> J {
    J::Obj(vec![
        ("level".into(), J::Int(r.level as i64)),
        ("texels".into(), J::Int(r.texels as i64)),
        ("equal".into(), J::Bool(r.equal)),
        ("equal_share".into(), J::Float(r.equal_share)),
        ("correlation".into(), J::Float(r.correlation)),
    ])
}

/// `os.path.relpath(bundle, OPFOR)` as the Python's manifest recorded it: the game copy was `<OPFOR>\game`.
fn checkout_rel(game: &str, bundle: &str) -> String {
    format!("game\\{}", pytext::relpath(bundle, game))
}

/// What a run makes: the files (relative path, bytes) and whether the proof held.
#[derive(Debug, Default)]
pub struct AtlasRun {
    /// The output files, relative to the output folder (`/`-separated), in the order written.
    pub files: Vec<(String, Vec<u8>)>,
    /// The report lines.
    pub report: Vec<String>,
    /// The failure line when images were not reproduced or partitions changed elsewhere (the Python's exit 1).
    pub failed: Option<String>,
}

/// `emitter_atlas.main()` for a level: `game` the player's game folder, `w` the WW2 build folder (`work\ww2`) the
/// level's closure is walked over, `src` BF1943's data, `scratch` a folder for the patched copies (emptied).
///
/// # Errors
/// An input that cannot be read, an emitter of ours matching no atlas, the atlas build's errors.
#[allow(clippy::too_many_lines, reason = "emitter_atlas.main, step for step")]
pub fn emitter_atlas(game: &str, w: &str, lv: &str, src: &families::Src, scratch: &str) -> Result<AtlasRun> {
    let b = Binding::of(game, w, lv).ok_or_else(|| format!("{lv}: not a WW2 level"))?;
    let mut report = Vec::new();
    let (emitters, ix) = taken(&b, scratch, &mut report)?;
    super::rmtree(scratch)?;
    let keys = authoring(&emitters, &ix, src, lv)?;
    let used: HashSet<String> = keys.values().cloned().collect();
    let srcs = sources(&used, &ix, src)?;
    report.push(authoring_line(emitters.keys().filter_map(|k| keys.get(k))));
    let donor = b.game_path(ROOT_DONOR.1);
    let h = frostbite_core::fbrb::entries_path(&donor).map_err(|e| format!("{donor}: {e}"))?;
    let want: Vec<String> = ATLASES.iter().map(|a| format!("levels/{}/{a}", ROOT_DONOR.0)).collect();
    let names: Vec<String> = h
        .entries
        .iter()
        .map(|e| e.name.clone())
        .filter(|n| want.contains(&n.to_lowercase()))
        .collect();
    let got = bundle_read(&donor, &names)?;
    let mut like: HashMap<String, Vec<u8>> = HashMap::new();
    let mut got: Vec<(String, Vec<u8>)> = got.into_iter().collect();
    got.sort();
    for (k, v) in got {
        like.insert(k.to_lowercase().rsplit('/').next().unwrap_or_default().to_owned(), v);
    }
    let pos: HashMap<&str, usize> = srcs.iter().enumerate().map(|(i, (k, _))| (k.as_str(), i)).collect();
    let mut em: Vec<ea::Emitter> = Vec::new();
    for (low, (_, data, _)) in emitters.iter() {
        let k = keys.get(low).ok_or_else(|| format!("KeyError: '{low}'"))?;
        let i = *pos.get(k.as_str()).ok_or_else(|| format!("KeyError: '{k}'"))?;
        em.push((low.to_owned(), data.clone(), i));
    }
    let like_a = like.get(ATLASES[0]).ok_or("KeyError: the donor's alpha atlas")?;
    let like_n = like.get(ATLASES[1]).ok_or("KeyError: the donor's normals atlas")?;
    let r = ea::build(&em, &srcs, like_a, like_n).map_err(ea_err)?;
    report.extend(r.report.iter().cloned());
    report.push(format!(
        "texture fields left as they are (no image: origin 0 with step 0 or 1): {}",
        r.left.len()
    ));
    let proof = ea::prove(&r, &em, &srcs).map_err(ea_err)?;
    let mut bad = Vec::new();
    let mut rows = Vec::new();
    for (u, p) in r.uses.iter().zip(&proof) {
        let channel = ea::CHANNELS.get(u.channel).copied().unwrap_or_default();
        if !p.ok {
            bad.push(u.emitter.clone());
        }
        rows.push((
            channel,
            p.ok,
            p.exact,
            p.near.iter().map(|x| x.correlation).collect::<Vec<_>>(),
        ));
    }
    let mut changed = Vec::new();
    for (low, d) in &r.partitions {
        let old = em
            .iter()
            .find(|e| &e.0 == low)
            .map(|e| e.1.as_slice())
            .unwrap_or_default();
        if !ea::same_but_uv(old, d).map_err(ea_err)?.is_empty() {
            changed.push(low.clone());
        }
    }
    changed.sort();
    for ch in ea::CHANNELS {
        let q: Vec<&(&str, bool, bool, Vec<f64>)> = rows.iter().filter(|x| x.0 == ch).collect();
        let pass = q.iter().filter(|x| x.1).count();
        let exact = q.iter().filter(|x| x.2).count();
        let least = q
            .iter()
            .map(|x| x.3.iter().copied().fold(f64::INFINITY, f64::min))
            .fold(f64::INFINITY, f64::min);
        let least = if least.is_finite() { least } else { 1.0 };
        report.push(format!(
            "proof {ch}: {} images, {pass} pass (levels 0-1), {exact} of them equal texel for texel, the rest \
             correlating at least {least:.4}",
            q.len()
        ));
    }
    report.push(format!(
        "partitions: {}, element trees unchanged but for the texture fields: {}",
        r.partitions.len(),
        r.partitions.len() - changed.len()
    ));
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut man: Vec<(String, J)> = Vec::new();
    for (low, d) in &r.partitions {
        let (name, data, wh) = emitters.get(low).ok_or_else(|| format!("KeyError: '{low}'"))?;
        let rel = format!("partitions/{name}");
        files.push((rel.clone(), d.clone()));
        let from = match wh {
            Where::Stock(bundle, entry) => J::List(vec![J::s(checkout_rel(game, bundle)), J::s(entry.clone())]),
            Where::Ours(p) => J::s(pytext::relpath(p, w)),
        };
        man.push((
            low.clone(),
            J::Obj(vec![
                ("name".into(), J::s(name.clone())),
                ("source".into(), J::s(keys.get(low).cloned().unwrap_or_default())),
                ("sha1_in".into(), J::s(sha1(data))),
                ("file".into(), J::s(rel)),
                ("from".into(), from),
            ]),
        ));
    }
    let mut atl = Vec::new();
    for (a, data) in ATLASES.iter().zip([&r.alpha, &r.normals]) {
        let rel = format!("Levels/{}/{a}", b.name);
        let v = |i: usize| {
            data.get(i * 4..i * 4 + 4)
                .and_then(|x| <[u8; 4]>::try_from(x).ok())
                .map_or(0, u32::from_le_bytes)
        };
        atl.push((
            rel.to_lowercase(),
            J::Obj(vec![
                ("name".into(), J::s(rel.clone())),
                ("file".into(), J::s(rel.clone())),
                ("format".into(), J::Int(i64::from(v(2)))),
                (
                    "size".into(),
                    J::List(vec![J::Int(i64::from(v(4))), J::Int(i64::from(v(5)))]),
                ),
                ("levels".into(), J::Int(i64::from(v(7)))),
                ("sha1".into(), J::s(sha1(data))),
            ]),
        ));
        report.push(format!(
            "{rel}: format {}, {} x {}, {} levels, {} bytes",
            v(2),
            v(4),
            v(5),
            v(7),
            thousands(data.len())
        ));
        files.push((rel, data.clone()));
    }
    let proof_json = J::List(
        r.uses
            .iter()
            .zip(&proof)
            .map(|(u, p)| {
                J::Obj(vec![
                    ("emitter".into(), J::s(u.emitter.clone())),
                    ("instance".into(), J::s(u.instance.clone())),
                    (
                        "channel".into(),
                        J::s(ea::CHANNELS.get(u.channel).copied().unwrap_or_default()),
                    ),
                    (
                        "source".into(),
                        J::s(srcs.get(u.source).map(|s| s.0.clone()).unwrap_or_default()),
                    ),
                    ("rect".into(), J::List(p.rect.iter().map(|x| J::Float(*x)).collect())),
                    ("move".into(), J::List(vec![J::Int(p.mv.0), J::Int(p.mv.1)])),
                    ("size_kept".into(), J::Bool(p.size_kept)),
                    ("near".into(), J::List(p.near.iter().map(row).collect())),
                    ("deep".into(), J::List(p.deep.iter().map(row).collect())),
                    ("ok".into(), J::Bool(p.ok)),
                    ("exact".into(), J::Bool(p.exact)),
                    (
                        "sha1".into(),
                        p.crop0
                            .as_ref()
                            .map_or(J::Null, |c| J::s(sha1(c).get(..12).unwrap_or_default())),
                    ),
                ])
            })
            .collect(),
    );
    files.push(("proof.json".into(), proof_json.dump(0, false).into_bytes()));
    let manifest = J::Obj(vec![
        ("emitters".into(), J::Obj(man)),
        ("atlases".into(), J::Obj(atl)),
        (
            "report".into(),
            J::List(report.iter().map(|l| J::s(l.clone())).collect()),
        ),
    ]);
    files.push(("manifest.json".into(), manifest.dump(1, true).into_bytes()));
    files.push(("report.txt".into(), format!("{}\n", report.join("\n")).into_bytes()));
    let failed = (!bad.is_empty() || !changed.is_empty()).then(|| {
        format!(
            "FAILED: {} images not reproduced, {} partitions changed elsewhere ({:?} {:?})",
            bad.len(),
            changed.len(),
            bad.iter().take(5).collect::<Vec<_>>(),
            changed.iter().take(5).collect::<Vec<_>>()
        )
    });
    Ok(AtlasRun { files, report, failed })
}

/// `f'{n:,}'`.
fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
