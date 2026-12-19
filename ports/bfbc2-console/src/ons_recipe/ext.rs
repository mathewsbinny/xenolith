//! The derive's half of round ONS-PORT-01d's ops: for a made entry of the Onslaught stages (a shader database, a
//! movie, a Mark V resource) the `shdb`, `apt` or `conv` body that makes it again from the player's sources, kept
//! only when running it gives the reference's bytes (SHA-1). The bodies name source entries `B<bundle>:<entry>` (a
//! whole file `B<bundle>`) until the recipe's source ids are given ([`rewrite_refs`]).
#![allow(
    clippy::many_single_char_names,
    reason = "bundle, name, hash: the short names of the lookups"
)]
use std::collections::{BTreeSet, HashMap, HashSet};

use frostbite_recipe::FbrbFile;
use x360_frostbite_shaders::bundles::TexIndex;
use x360_frostbite_shaders::shaderdb::{self, open::dx_in_name};
use xenolith_recipe::ContainerFile;

use super::{Index, Kind, read_entries};
use crate::ons_ops;
use crate::ons_shdb::{self, Body, PoolSpec, Recording, TexLog};
use crate::onslaught::{hud, markv, shaders};

type Res<T> = Result<T, String>;

/// An op of the 01d kinds before its source ids are given.
pub(super) struct Ext {
    /// `shdb`, `apt` or `conv`.
    pub kind: &'static str,
    /// The body's lines.
    pub lines: Vec<String>,
}

/// The bundles a body's lines name (`B<bundle>` tokens).
pub(super) fn placeholders(lines: &[String]) -> Vec<usize> {
    let mut out = Vec::new();
    for l in lines {
        for tok in l.split(' ') {
            if let Some(bi) = placeholder(tok).map(|x| x.0)
                && !out.contains(&bi)
            {
                out.push(bi);
            }
        }
    }
    out
}

/// `B<n>` or `B<n>:<rest>`: (n, rest).
fn placeholder(tok: &str) -> Option<(usize, Option<&str>)> {
    let rest = tok.strip_prefix('B')?;
    let (n, tail) = match rest.split_once(':') {
        Some((n, t)) => (n, Some(t)),
        None => (rest, None),
    };
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((n.parse().ok()?, tail))
}

/// A body line with each `B<bundle>` token given its recipe source id.
///
/// # Errors
/// A bundle with no source id.
pub(super) fn rewrite_refs(line: &str, ids: &HashMap<usize, String>) -> Res<String> {
    let mut out = Vec::new();
    for tok in line.split(' ') {
        out.push(match placeholder(tok) {
            Some((bi, tail)) => {
                let id = ids.get(&bi).ok_or_else(|| format!("bundle {bi} has no source id"))?;
                tail.map_or_else(|| id.clone(), |t| format!("{id}:{t}"))
            }
            None => tok.to_owned(),
        });
    }
    Ok(out.join(" "))
}

fn sha1(b: &[u8]) -> String {
    sha1_smol::Sha1::from(b).digest().to_string()
}

/// Lower case, `/`, no `.res`: the name a texture is found by (`bundles::strip_res`).
fn tex_key(name: &str) -> Vec<u8> {
    let l = name.to_ascii_lowercase().replace('\\', "/");
    l.strip_suffix(".res")
        .map_or_else(|| l.clone(), str::to_owned)
        .into_bytes()
}

/// A target bundle's entry: name, type, the copy source (bundle, name as stored) when a `copy` makes it.
pub(super) type TargetEntry = (String, String, Option<(usize, String)>);

/// What the attempts of one target bundle share.
pub(super) struct Target<'t> {
    /// The level (`ons_mp_002` ...).
    pub lv: &'t str,
    /// The bundle's stem (`level-00`, `ingame-00`, `loader-00`).
    pub bundle: String,
    /// Its entries.
    pub entries: Vec<TargetEntry>,
    /// The made entries' bytes by lower name (the run store's), as far as an attempt needs them.
    pub made: HashMap<String, Vec<u8>>,
    /// BFBC2Game.exe as a bundle slot (a whole stock file).
    pub exe: Option<usize>,
    tex: Option<TexCx>,
}

/// The texture index of a level's shader pass, with where each name's header came from.
struct TexCx {
    ix: TexIndex,
    /// (console, key) -> (bundle, entry as stored, the name it was added under)
    from: HashMap<(bool, Vec<u8>), (usize, String, String)>,
}

impl<'t> Target<'t> {
    pub fn new(lv: &'t str, rel: &str, entries: Vec<TargetEntry>, exe: Option<usize>) -> Self {
        let file = rel.rsplit('/').next().unwrap_or(rel);
        let bundle = file.strip_suffix(".fbrb").unwrap_or(file).to_ascii_lowercase();
        Self {
            lv,
            bundle,
            entries,
            made: HashMap::new(),
            exe,
            tex: None,
        }
    }
}

// ---------------------------------------------------------------- lookups

/// The bundles' entries of a lower name, of one kind: (bundle, name as stored, SHA-1); the bundles whose path
/// contains `prefer` first, each content once.
fn find(ix: &Index, lname: &str, kind: Kind, prefer: &str) -> Vec<(usize, String, String)> {
    let Some(v) = ix.by_lname.get(lname) else {
        return Vec::new();
    };
    let mut hits: Vec<(bool, usize, String, String)> = v
        .iter()
        .filter(|(bi, _, _)| ix.bundles.get(*bi).is_some_and(|b| b.kind == kind))
        .map(|(bi, n, h)| {
            let pref = ix
                .bundles
                .get(*bi)
                .is_some_and(|b| b.rel.to_ascii_lowercase().contains(prefer));
            (!pref, *bi, n.clone(), h.clone())
        })
        .collect();
    hits.sort_by_key(|h| (h.0, h.1));
    let mut seen = HashSet::new();
    hits.into_iter()
        .filter(|h| seen.insert(h.3.clone()))
        .map(|(_, bi, n, h)| (bi, n, h))
        .collect()
}

/// A level's `level-00.fbrb` among the bundles of a kind: stock `Package` over `Dist` (the game copy's rule; `Dist`
/// alone with `dist_only`); an Xbox level by its folder.
fn level_bundle(ix: &Index, kind: Kind, level: &str, dist_only: bool) -> Option<usize> {
    let lv = level.to_ascii_lowercase();
    let pkg = format!("package/levels/{lv}/level-00.fbrb");
    let dist = format!("dist/win32/levels/{lv}/level-00.fbrb");
    let tail = format!("levels/{lv}/level-00.fbrb");
    let at = |want: &dyn Fn(&str) -> bool| {
        ix.bundles
            .iter()
            .position(|b| b.kind == kind && want(&b.rel.to_ascii_lowercase()))
    };
    match kind {
        Kind::Stock if dist_only => at(&|r| r == dist),
        Kind::Stock => at(&|r| r == pkg).or_else(|| at(&|r| r == dist)),
        _ => at(&|r| r.ends_with(&tail)),
    }
}

/// A bundle's live entries: (name, type).
fn entries_of(ix: &Index, bi: usize) -> Res<Vec<(String, String)>> {
    let b = ix.bundles.get(bi).ok_or("bundle index")?;
    let f = FbrbFile::open(&b.file)?;
    Ok(f.header()
        .entries
        .iter()
        .filter(|e| !e.is_deleted())
        .map(|e| (e.name.clone(), e.type_name.clone()))
        .collect())
}

/// A level bundle's Dx`dx` database as stage 7 / 8 pick it (`pick_database`: the only one, else the level's own).
fn pick_db(ix: &Index, bi: usize, dx: u32, folder: &str) -> Res<String> {
    let dbs: Vec<(String, String)> = entries_of(ix, bi)?
        .into_iter()
        .filter(|(_, t)| t.ends_with("ShaderDatabase"))
        .collect();
    let rel = ix.bundles.get(bi).map_or("", |b| b.rel.as_str());
    shaderdb::open::pick_database(rel, &dbs, dx, None, folder)
        .ok_or_else(|| format!("{rel}: a database name past latin-1"))?
}

/// Reads `B<bundle>:<entry>`.
fn read_ref(ix: &Index, r: &str) -> Res<Vec<u8>> {
    let (bi, name) = match placeholder(r) {
        Some((bi, Some(n))) => (bi, n.to_owned()),
        _ => return Err(format!("`{r}`: not a bundle entry")),
    };
    let want: BTreeSet<(usize, String)> = std::iter::once((bi, name.clone())).collect();
    read_entries(ix, &want)?
        .remove(&(bi, name))
        .ok_or_else(|| format!("`{r}`: no such entry"))
}

/// Streams entries of a bundle (textures), each handed over as its first 256 bytes (the header), in the names' order.
fn each_entry(ix: &Index, bi: usize, names: &[String], f: &mut dyn FnMut(&str, &[u8])) -> Res<()> {
    let b = ix.bundles.get(bi).ok_or("bundle index")?;
    let mut file = FbrbFile::open(&b.file)?;
    let mut idx: HashMap<usize, &String> = HashMap::new();
    for n in names {
        if let Some(i) = ContainerFile::find(&file, n) {
            idx.insert(i, n);
        }
    }
    let wanted: Vec<usize> = idx.keys().copied().collect::<BTreeSet<_>>().into_iter().collect();
    let buf = std::cell::RefCell::new(HashMap::<usize, Vec<u8>>::new());
    let mut done: HashMap<usize, Vec<u8>> = HashMap::new();
    ContainerFile::stream(
        &mut file,
        &wanted,
        &mut |i, d| {
            buf.borrow_mut().entry(i).or_default().extend_from_slice(d);
            Ok(())
        },
        &mut |i| {
            let d = buf.borrow_mut().remove(&i).unwrap_or_default();
            // a texture's header is all the index reads: keep its first 256 bytes
            done.insert(i, d.get(..256.min(d.len())).unwrap_or_default().to_vec());
            Ok(())
        },
    )
    .map_err(|e| format!("{}: {e}", b.file.display()))?;
    for n in names {
        if let Some(i) = ContainerFile::find(&file, n)
            && let Some(d) = done.remove(&i)
        {
            f(n, &d);
        }
    }
    Ok(())
}

fn ref_of(bi: usize, name: &str) -> Res<String> {
    if name.contains(' ') {
        return Err(format!("`{name}`: a name with a space"));
    }
    Ok(format!("B{bi}:{name}"))
}

// ---------------------------------------------------------------- apt

/// The `apt` body of a movie stage 13 patches: the first stock movie of its name (and, for the timer, Xbox HUD
/// movie) that gives the target.
pub(super) fn apt(ix: &Index, t: &Target<'_>, name: &str, want: &str) -> Res<Ext> {
    let steps = hud::steps_of(&t.bundle, name).ok_or_else(|| format!("stage 13 patches no {} {name}", t.bundle))?;
    let pc = t.lv.trim_start_matches("ons_");
    let lname = name.to_ascii_lowercase();
    let mut bases = find(ix, &lname, Kind::Stock, &format!("/levels/{pc}/"));
    bases.extend(find(ix, &lname, Kind::Port, &format!("/levels/{}/", t.lv)));
    let consoles: Vec<Option<(usize, String, String)>> = if steps.contains(&hud::Step::Timer) {
        find(ix, "menu/hudlayer_shared.res", Kind::Xbox, "mp2_common")
            .into_iter()
            .map(Some)
            .collect()
    } else {
        vec![None]
    };
    let mut errs = Vec::new();
    for (bi, n, _) in bases.iter().take(8) {
        let base = read_ref(ix, &ref_of(*bi, n)?)?;
        for c in consoles.iter().take(8) {
            let con = match c {
                Some((cb, cn, _)) => Some(read_ref(ix, &ref_of(*cb, cn)?)?),
                None => None,
            };
            match hud::graft_movie(&base, &steps, con.as_deref()) {
                Ok(out) if sha1(&out) == want => {
                    let mut lines = vec![format!("base {}", ref_of(*bi, n)?)];
                    if let Some((cb, cn, _)) = c {
                        lines.push(format!("console {}", ref_of(*cb, cn)?));
                    }
                    lines.push(format!("steps {} {name}", t.bundle));
                    // the handler's own path, once
                    let read = |r: &str| read_ref(ix, r);
                    let again = ons_ops::apt_apply(&lines, &read)?;
                    if sha1(&again) != want {
                        return Err("apt: the body does not give the movie back".into());
                    }
                    return Ok(Ext {
                        kind: ons_ops::APT,
                        lines,
                    });
                }
                Ok(_) => errs.push(format!("base {n} (bundle {bi}): other bytes")),
                Err(e) => errs.push(format!("base {n} (bundle {bi}): {e}")),
            }
        }
    }
    Err(format!(
        "no base movie gives it ({} bases, {} console movies): {}",
        bases.len(),
        consoles.len(),
        errs.join("; ")
    ))
}

// ---------------------------------------------------------------- Mark V

/// Stage 8's inputs as body lines (`mcon`, `mset`, `mlod`, `mdonor`).
fn markv_lines(ix: &Index, lv: &str) -> Res<Vec<(String, String)>> {
    let xb = level_bundle(ix, Kind::Xbox, lv, false).ok_or_else(|| format!("no Xbox {lv} level-00"))?;
    let single = entries_of(ix, xb)?
        .into_iter()
        .map(|e| e.0)
        .find(|n| {
            let l = n.to_ascii_lowercase();
            l.starts_with("levels/") && l.ends_with("/shaders/single.res")
        })
        .ok_or("no console Single.res")?;
    let prefer = format!("/levels/{lv}/");
    let first = |n: &str| {
        find(ix, &n.to_ascii_lowercase(), Kind::Xbox, &prefer)
            .into_iter()
            .next()
    };
    let (sb, sn, _) = first(&markv::mesh_entry(None)).ok_or("no console MarkV_Mesh.res")?;
    let mut lines = vec![
        ("mcon".to_owned(), ref_of(xb, &single)?),
        ("mset".to_owned(), ref_of(sb, &sn)?),
    ];
    let mut k = 0;
    while let Some((b, n, _)) = first(&markv::mesh_entry(Some(k))) {
        lines.push(("mlod".to_owned(), ref_of(b, &n)?));
        k += 1;
    }
    for d in markv::donor_levels() {
        let bi = level_bundle(ix, Kind::Stock, d, false).ok_or_else(|| format!("no stock {d} level-00"))?;
        let mut v = vec![d.to_owned()];
        for dx in [9, 10, 11] {
            v.push(ref_of(bi, &pick_db(ix, bi, dx, d)?)?);
        }
        lines.push(("mdonor".to_owned(), v.join(" ")));
    }
    Ok(lines)
}

/// The `conv` body of a Mark V resource.
pub(super) fn conv(ix: &Index, t: &Target<'_>, name: &str, want: &str) -> Res<Ext> {
    let lname = name.to_ascii_lowercase();
    let prefer = format!("/levels/{}/", t.lv);
    let read = |r: &str| read_ref(ix, r);
    let mut lines = Vec::new();
    if lname.ends_with("_havok.res") {
        let (b, n, _) = find(ix, &lname, Kind::Xbox, &prefer)
            .into_iter()
            .next()
            .ok_or("no console Havok resource of the name")?;
        let exe = t.exe.ok_or("no BFBC2Game.exe")?;
        lines.push("stage markv.havok".into());
        lines.push(format!("src {}", ref_of(b, &n)?));
        lines.push(format!("exe B{exe}"));
    } else if lname == markv::mesh_entry(None).to_ascii_lowercase() {
        let (b, n, _) = find(ix, &lname, Kind::Xbox, &prefer)
            .into_iter()
            .next()
            .ok_or("no console mesh set")?;
        lines.push("stage markv.set".into());
        lines.push(format!("src {}", ref_of(b, &n)?));
        let mut k = 0;
        loop {
            let l = markv::mesh_entry(Some(k));
            let Some((n, _, _)) = t.entries.iter().find(|e| e.0.eq_ignore_ascii_case(&l)) else {
                break;
            };
            lines.push(format!("lod {n}"));
            k += 1;
        }
    } else if let Some(k) = (0..8).find(|&k| markv::mesh_entry(Some(k)).eq_ignore_ascii_case(name)) {
        lines.push(format!("stage markv.lod {k}"));
        lines.extend(markv_lines(ix, t.lv)?.into_iter().map(|(k, v)| format!("{k} {v}")));
    } else {
        return Err("not a Mark V resource stage 8 converts".into());
    }
    let whole = |r: &str| -> Res<Vec<u8>> {
        let bi = placeholder(r)
            .map(|x| x.0)
            .ok_or_else(|| format!("`{r}`: not a file"))?;
        let b = ix.bundles.get(bi).ok_or("bundle index")?;
        std::fs::read(&b.file).map_err(|e| format!("{}: {e}", b.file.display()))
    };
    let staged = |n: &str| -> Res<Vec<u8>> {
        t.made
            .get(&n.to_ascii_lowercase())
            .cloned()
            .ok_or_else(|| format!("`{n}`: not made in this bundle"))
    };
    let out = ons_ops::conv_apply(&lines, &read, &whole, &staged)?;
    if sha1(&out) != want {
        return Err(format!(
            "{}: other bytes ({} B)",
            lines.first().map_or("", String::as_str),
            out.len()
        ));
    }
    Ok(Ext {
        kind: ons_ops::CONV,
        lines,
    })
}

// ---------------------------------------------------------------- shdb

impl Target<'_> {
    /// The level's texture index as the shader pass builds it: the level bundle's own textures (here: their copy
    /// sources), the stock `mp_common` level's, the Xbox level's; first wins.
    fn textures(&mut self, ix: &Index) -> Res<&TexCx> {
        if self.tex.is_none() {
            let mut cx = TexCx {
                ix: TexIndex::default(),
                from: HashMap::new(),
            };
            let is_tex = |ty: &str| ty == "ITexture" || ty == "XenonTexture";
            // 1. the level's own, from their copy sources: read per source bundle, added in the level's order
            let mut by_src: Vec<(usize, Vec<String>)> = Vec::new();
            for (_, ty, c) in &self.entries {
                let Some((bi, stored)) = c else { continue };
                if !is_tex(ty) {
                    continue;
                }
                if let Some(x) = by_src.iter_mut().find(|x| x.0 == *bi) {
                    x.1.push(stored.clone());
                } else {
                    by_src.push((*bi, vec![stored.clone()]));
                }
            }
            let mut own: HashMap<(usize, String), Vec<u8>> = HashMap::new();
            for (bi, names) in &by_src {
                each_entry(ix, *bi, names, &mut |n, d| {
                    own.insert((*bi, n.to_owned()), d.to_vec());
                })?;
            }
            for (n, ty, c) in &self.entries {
                let Some((bi, stored)) = c else { continue };
                if !is_tex(ty) {
                    continue;
                }
                if let Some(d) = own.get(&(*bi, stored.clone()))
                    && cx.ix.add_entry(ty, n, d)
                {
                    cx.from
                        .insert((ty == "XenonTexture", tex_key(n)), (*bi, stored.clone(), n.clone()));
                }
            }
            drop(own);
            // 2. the stock mp_common level, 3. the Xbox level
            let more = [
                level_bundle(ix, Kind::Stock, "mp_common", true),
                level_bundle(ix, Kind::Xbox, self.lv, false),
            ];
            for bi in more.into_iter().flatten() {
                let list: Vec<(String, String)> = entries_of(ix, bi)?.into_iter().filter(|e| is_tex(&e.1)).collect();
                let names: Vec<String> = list.iter().map(|e| e.0.clone()).collect();
                let types: HashMap<&str, &str> = list.iter().map(|e| (e.0.as_str(), e.1.as_str())).collect();
                each_entry(ix, bi, &names, &mut |n, d| {
                    let ty = types.get(n).copied().unwrap_or_default();
                    if cx.ix.add_entry(ty, n, d) {
                        cx.from
                            .insert((ty == "XenonTexture", tex_key(n)), (bi, n.to_owned(), n.to_owned()));
                    }
                })?;
            }
            self.tex = Some(cx);
        }
        self.tex.as_ref().ok_or_else(|| "texture index".to_owned())
    }
}

/// The `shdb` body of a level's shader database: the PC map's database (`b`); for the Onslaught level's own, stage
/// 7's merge from the level's donors (`m`) and on Isla Inocentes stage 8's Mark V clones (`k`); the Onslaught pass on
/// the last (`x`); the records composed from them.
#[allow(clippy::too_many_lines, reason = "the pools in order, then the plan")]
pub(super) fn shdb(ix: &Index, t: &mut Target<'_>, name: &str, target: &[u8], log: &mut dyn FnMut(&str)) -> Res<Ext> {
    let lv = t.lv.to_owned();
    let pc = lv.trim_start_matches("ons_").to_owned();
    let dx = dx_in_name(name).ok_or("no Dx in the name")?;
    let low = name.to_ascii_lowercase();
    let ons = low.starts_with(&format!("levels/{lv}/"));
    let base_b = level_bundle(ix, Kind::Stock, &pc, false).ok_or_else(|| format!("no stock {pc} level-00"))?;
    let base_n = pick_db(ix, base_b, dx, &pc)?;
    let mut pools = vec![PoolSpec {
        name: "b".into(),
        how: "db".into(),
        arg: ref_of(base_b, &base_n)?,
        ..PoolSpec::default()
    }];
    if ons {
        // stage 7: the entries the target has and the base does not, from the level's donors
        let base = read_ref(ix, &ref_of(base_b, &base_n)?)?;
        let bdb = shaderdb::parse(&base, dx, false).map_err(|e| format!("base: {e}"))?;
        let tdb = shaderdb::parse(target, dx, false).map_err(|e| format!("target: {e}"))?;
        let have: HashSet<Vec<u8>> = bdb.entries.iter().map(|e| e.name.to_ascii_lowercase()).collect();
        let mut need: Vec<String> = Vec::new();
        for e in &tdb.entries {
            let l = e.name.to_ascii_lowercase();
            if !have.contains(&l) {
                let s = String::from_utf8(l).map_err(|_| "an entry name past ASCII")?;
                if s.contains(' ') {
                    return Err(format!("`{s}`: a name with a space"));
                }
                if !need.contains(&s) {
                    need.push(s);
                }
            }
        }
        let mut donors = Vec::new();
        for d in shaders::donors(&lv).map_err(|e| e.to_string())? {
            let d = d.strip_prefix("level:").unwrap_or(&d).to_owned();
            let bi = level_bundle(ix, Kind::Stock, &d, false).ok_or_else(|| format!("no stock {d} level-00"))?;
            donors.push(ref_of(bi, &pick_db(ix, bi, dx, &d)?)?);
        }
        pools.push(PoolSpec {
            name: "m".into(),
            how: "merge".into(),
            arg: "b".into(),
            need,
            donors,
            ..PoolSpec::default()
        });
        if lv == markv::LV {
            let mut p = PoolSpec {
                name: "k".into(),
                how: "markv".into(),
                arg: "m".into(),
                ..PoolSpec::default()
            };
            for (k, v) in markv_lines(ix, &lv)? {
                match k.as_str() {
                    "mcon" => p.mcon = v,
                    "mset" => p.mset = v,
                    "mlod" => p.mlods.push(v),
                    _ => {
                        let x: Vec<&str> = v.split(' ').collect();
                        if let [d, a, b, c] = x.as_slice() {
                            p.mdonors
                                .push(((*d).to_owned(), [(*a).to_owned(), (*b).to_owned(), (*c).to_owned()]));
                        }
                    }
                }
            }
            pools.push(p);
        }
    }
    // the Onslaught pass on the last pool
    let xb = level_bundle(ix, Kind::Xbox, &lv, false).ok_or_else(|| format!("no Xbox {lv} level-00"))?;
    let xentries = entries_of(ix, xb)?;
    let xname = xentries
        .iter()
        .map(|e| &e.0)
        .find(|n| n.to_ascii_lowercase().ends_with("/shaders/single.res"))
        .ok_or("no Xbox shaders/single.res")?;
    let tw = level_bundle(ix, Kind::Stock, &pc, true).ok_or_else(|| format!("no stock Dist {pc} level-00"))?;
    let mut twins = Vec::new();
    for (n, ty) in entries_of(ix, tw)? {
        if ty.starts_with("Dx") && ty.ends_with("ShaderDatabase") {
            twins.push(ref_of(tw, &n)?);
        }
    }
    let last = pools.last().map_or_else(String::new, |p| p.name.clone());
    pools.push(PoolSpec {
        name: "x".into(),
        how: "xlat".into(),
        arg: last,
        xbox: ref_of(xb, xname)?,
        twins,
        ..PoolSpec::default()
    });
    let mut body = Body {
        dx,
        pools,
        plan: ons_shdb::Plan::default(),
    };
    let tl = std::time::Instant::now();
    let tex = t.textures(ix)?;
    let read = |r: &str| read_ref(ix, r);
    let tlog = TexLog::default();
    let rec = Recording {
        inner: &tex.ix,
        log: &tlog,
    };
    let made = ons_shdb::make_pools(&body, &read, Some(&rec))?;
    let seen = tlog.seen.lock().map_err(|_| "texture log")?.clone();
    let x = body.pools.len() - 1;
    for (con, key) in seen {
        let (bi, stored, as_name) = tex
            .from
            .get(&(con, key.clone()))
            .ok_or_else(|| format!("texture `{}`: no source", String::from_utf8_lossy(&key)))?;
        let a = if stored == as_name {
            String::new()
        } else {
            as_name.clone()
        };
        body.pools[x]
            .tex
            .push(((if con { "con" } else { "pc" }).to_owned(), ref_of(*bi, stored)?, a));
    }
    let tp = tl.elapsed().as_secs_f64();
    let plan = ons_shdb::plan_for(&body, &made, target)?;
    drop(made);
    let runs: usize = plan.runs.iter().map(Vec::len).sum();
    body.plan = plan;
    let lines = body.lines();
    log(&format!(
        "  shdb {name}: {} pools ({tp:.1} s), {} textures, {runs} runs, {} fixes, {} lines",
        body.pools.len(),
        body.pools[x].tex.len(),
        body.plan.fixes.len(),
        lines.len(),
    ));
    // the handler's own path, once: the pools made again from the body's lines alone
    let again = ons_shdb::produce(&Body::parse(&lines)?, &read, Some(target.len() as u64))?;
    if sha1(&again) != sha1(target) {
        return Err("shdb: the body's own run does not give the database back".into());
    }
    Ok(Ext {
        kind: ons_shdb::KIND,
        lines,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn bundle_tokens_get_the_recipe_source_ids() {
        let ids: HashMap<usize, String> = [(4, "S2".to_owned()), (17, "X1".to_owned())].into_iter().collect();
        let lines = vec![
            "pool b db B4:Levels/MP_002/Shaders/Dx9_Single.res".to_owned(),
            "exe B4".to_owned(),
            "mdonor k mp_002 B17:a.res B4:b.res B17:c.res".to_owned(),
            "params b.0+12 x.3+4@1".to_owned(),
        ];
        assert_eq!(placeholders(&lines), vec![4, 17]);
        let out: Vec<String> = lines.iter().map(|l| rewrite_refs(l, &ids).unwrap()).collect();
        assert_eq!(out[0], "pool b db S2:Levels/MP_002/Shaders/Dx9_Single.res");
        assert_eq!(out[1], "exe S2");
        assert_eq!(out[2], "mdonor k mp_002 X1:a.res S2:b.res X1:c.res");
        assert_eq!(out[3], lines[3]);
        assert!(rewrite_refs("src B9:x.res", &ids).is_err());
        assert_eq!(placeholder("Bx:1"), None);
        assert_eq!(tex_key("Textures\\A.res"), b"textures/a".to_vec());
    }
}
