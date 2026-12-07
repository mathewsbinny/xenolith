//! BF1943's game modes on the loading screen (round BF43-FIX-06).
//!
//! BFBC2's loading movie (`Menu/loadingscreen_mp`, which BF1943's module serves from its own copies in
//! `levels/ww2_common/loader-00` and `menu/main/mainmenu-00`) maps the extern `gameModeId` through hard-coded switches:
//! `getHeadline` returns a localized name for `conquest`, `goldrush`, `squadrush` and `tdm` and the literal
//! `'Missing GM tag: ' + id` for anything else, and `getMapDesc`, `getTeamName` and `showGameModeComponents` switch on
//! the same ids. Coral Sea's mode is BF1943's Air Superiority (`airsuperiority`), so its loading screen read
//! "Missing GM tag: airsuperiority".
//!
//! [`air_superiority`] gives the movie the mode the way the suite's Onslaught port gives it `onslaught`
//! (`bc2_menu::graft::edit::add_mode_case` / `add_mode_alias`, ported here with the part of `aptgraft`'s movie API
//! they use): `getHeadline` returns `MP_GAMEMODE_AIRSUPERIORITY_NAME` (BF1943's own string, "AIR SUPERIORITY", in the
//! installed localization) for `airsuperiority`, and the other three switches send it the way of `conquest` (Air
//! Superiority is ticket conquest over air-capture flags). Both edits are idempotent.

#![allow(
    clippy::indexing_slicing,
    reason = "each index is checked just before it, as the suite's graft (and aptgraft.py) indexes"
)]

use std::collections::HashMap;

use frostbite_core::aptmodel::{self, Arg, Code, Content, Ins, Layout, Model, Node, Rid, Target, Val};

/// The mode id of BF1943's Air Superiority (Coral Sea's `GameModeData.ModeID`).
pub const MODE: &str = "airsuperiority";
/// Its localized name (BF1943's own key and text).
pub const MODE_KEY: &str = "MP_GAMEMODE_AIRSUPERIORITY_NAME";
/// The movie's entry.
pub const ENTRY: &str = "Menu/loadingscreen_mp.res";
/// `getHeadline`'s fallback.
pub const HEADLINE_FALLBACK: &str = "Missing GM tag: ";
/// The mode Air Superiority follows in the other switches.
pub const LIKE: &str = "conquest";
/// The switches that follow [`LIKE`].
pub const ALIAS_FUNCTIONS: [&str; 3] = ["getMapDesc", "getTeamName", "showGameModeComponents"];

type R<T> = Result<T, String>;

const APT: u8 = 0;
const CONST: u8 = 1;
/// `.apt` / `.geo` keep, `.const` pack (`GRAFT_LAYOUT`).
const GRAFT_LAYOUT: [Layout; 3] = [Layout::Keep, Layout::Pack, Layout::Keep];

fn bad<T>() -> R<T> {
    Err("movie: unexpected node or argument".to_owned())
}

fn is_branch(op: u8) -> bool {
    matches!(op, 0x99 | 0x9D | 0xB8)
}

fn is_pool_byte(op: u8) -> bool {
    matches!(op, 0xA2 | 0xAE | 0xAF | 0xB0 | 0xB1 | 0xB2 | 0xB3)
}

fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| char::from(c)).collect()
}

fn latin1_encode(s: &str) -> R<Vec<u8>> {
    s.chars()
        .map(|c| u8::try_from(u32::from(c)).map_err(|_| format!("{s}: not latin-1")))
        .collect()
}

/// A `.const` table key: a string or `(type, value)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum CKey {
    S(Vec<u8>),
    T(u32, u32),
}

/// A movie: its BIGF members and its model (the part of `aptgraft.Movie` the mode edits use).
#[derive(Debug, Clone)]
pub struct Movie {
    m: Model,
    members: Vec<(String, Vec<u8>)>,
    files: Vec<i8>,
    big: bool,
    cidx: Option<HashMap<CKey, usize>>,
}

impl Movie {
    /// A movie `.res` (BIGF with `.apt` / `.const` / `.geo` members).
    ///
    /// # Errors
    /// Not a movie archive, or a movie the model refuses.
    pub fn parse(res: &[u8]) -> R<Self> {
        let ranges = frostbite_core::bigf::parse(res).ok_or("not a BIGF movie archive")?;
        let members: Vec<(String, Vec<u8>)> = ranges
            .into_iter()
            .map(|(n, r)| (n, res.get(r).unwrap_or_default().to_vec()))
            .collect();
        let pos = |ext: &str| members.iter().position(|(n, _)| n.to_ascii_lowercase().ends_with(ext));
        let apt = pos(".apt").ok_or("no .apt member")?;
        let c = pos(".const").ok_or("no .const member")?;
        let g = pos(".geo");
        let files = (0..members.len())
            .map(|k| {
                if k == apt {
                    0
                } else if k == c {
                    1
                } else if Some(k) == g {
                    2
                } else {
                    -1
                }
            })
            .collect();
        let (a, cb) = (&members[apt].1, &members[c].1);
        let big = aptmodel::movie_big(a, cb).ok_or("not an APT movie")?;
        let m = Model::parse(a, cb, g.map(|k| members[k].1.as_slice()), big).map_err(|e| e.0)?;
        Ok(Self {
            m,
            members,
            files,
            big,
            cidx: None,
        })
    }

    /// The movie written back (`.const` packed, the rest kept), in its own byte order.
    ///
    /// # Errors
    /// A movie the writer refuses.
    pub fn to_res(&self) -> R<Vec<u8>> {
        let w = self.m.write(self.big, GRAFT_LAYOUT, 0, true).map_err(|e| e.0)?;
        let members = self
            .members
            .iter()
            .zip(&self.files)
            .map(|((n, d), &f)| {
                if f < 0 {
                    Ok((n.clone(), d.clone()))
                } else {
                    match w.get(f as usize) {
                        Some(Some(b)) => Ok((n.clone(), b.clone())),
                        _ => bad(),
                    }
                }
            })
            .collect::<R<Vec<_>>>()?;
        aptmodel::write_bigf(&members).map_err(|e| e.0)
    }

    fn node(&self, rid: Rid) -> R<&Node> {
        self.m
            .nodes
            .get(rid as usize)
            .ok_or_else(|| "movie: no such node".to_owned())
    }

    fn vals(&self, rid: Rid) -> R<&Vec<Val>> {
        match &self.node(rid)?.content {
            Content::Words(v) => Ok(v),
            _ => bad(),
        }
    }

    fn vals_mut(&mut self, rid: Rid) -> R<&mut Vec<Val>> {
        match self.m.nodes.get_mut(rid as usize).map(|n| &mut n.content) {
            Some(Content::Words(v)) => Ok(v),
            _ => bad(),
        }
    }

    fn str_text(&self, rid: Rid) -> R<&[u8]> {
        match &self.node(rid)?.content {
            Content::Str(t) => Ok(t),
            _ => bad(),
        }
    }

    fn code(&self, rid: Rid) -> R<&Code> {
        match &self.node(rid)?.content {
            Content::Code(c) => Ok(c),
            _ => bad(),
        }
    }

    fn code_mut(&mut self, rid: Rid) -> R<&mut Code> {
        match self.m.nodes.get_mut(rid as usize).map(|n| &mut n.content) {
            Some(Content::Code(c)) => Ok(c),
            _ => bad(),
        }
    }

    fn add_node(&mut self, file: u8, tag: &str, content: Content) -> Rid {
        let tag = self.m.tag(tag);
        let rid = self.m.new_node();
        if let Some(n) = self.m.nodes.get_mut(rid as usize) {
            *n = Node {
                file,
                at: None,
                size0: None,
                tag,
                content,
            };
        }
        rid
    }

    fn const_entries(&self) -> R<Rid> {
        match self.vals(self.m.heads.const_head)?.get(2) {
            Some(Val::Ref(r)) => Ok(*r),
            _ => bad(),
        }
    }

    fn constant(&self, k: usize) -> R<CKey> {
        let v = self.vals(self.const_entries()?)?;
        match (v.get(2 * k), v.get(2 * k + 1)) {
            (Some(Val::Num(1)), Some(Val::Ref(r))) => Ok(CKey::S(self.str_text(*r)?.to_vec())),
            (Some(Val::Num(t)), Some(Val::Num(x))) => Ok(CKey::T(*t, *x)),
            _ => bad(),
        }
    }

    /// `Movie.const_index(key)` (added at the end when missing).
    fn const_index(&mut self, key: &CKey) -> R<usize> {
        if self.cidx.is_none() {
            let n = self.vals(self.const_entries()?)?.len() / 2;
            let mut idx = HashMap::new();
            for k in 0..n {
                idx.entry(self.constant(k)?).or_insert(k);
            }
            self.cidx = Some(idx);
        }
        if let Some(&k) = self.cidx.as_ref().and_then(|i| i.get(key)) {
            return Ok(k);
        }
        let e = self.const_entries()?;
        let add = match key {
            CKey::S(t) => {
                let s = self.add_node(CONST, "str", Content::Str(t.clone()));
                [Val::Num(1), Val::Ref(s)]
            }
            CKey::T(t, x) => [Val::Num(*t), Val::Num(*x)],
        };
        let v = self.vals_mut(e)?;
        v.extend(add);
        let k = v.len() / 2 - 1;
        let h = self.m.heads.const_head;
        *self.vals_mut(h)?.get_mut(1).ok_or("const header")? = Val::Num(k as u32 + 1);
        if let Some(i) = self.cidx.as_mut() {
            i.insert(key.clone(), k);
        }
        Ok(k)
    }

    fn const_text_of(&self, v: Val) -> R<String> {
        let Val::Num(k) = v else { return bad() };
        Ok(match self.constant(k as usize)? {
            CKey::S(t) => latin1(&t),
            CKey::T(4, x) => format!("reg{x}"),
            CKey::T(t, x) => format!("type{t}:{x}"),
        })
    }

    /// The reachable `.apt` code nodes.
    fn code_nodes(&self) -> R<Vec<Rid>> {
        let mut out = Vec::new();
        for (f, lst) in self.m.reachable() {
            if f != APT {
                continue;
            }
            for r in lst {
                if matches!(self.node(r)?.content, Content::Code(_)) {
                    out.push(r);
                }
            }
        }
        Ok(out)
    }

    fn arg_text(&self, a: Option<&Arg>) -> R<Option<String>> {
        match a {
            Some(Arg::Ref(r)) => Ok(Some(latin1(self.str_text(*r)?))),
            Some(Arg::Int(_)) => Ok(None),
            _ => bad(),
        }
    }

    fn pool_names(&self, pool: Rid) -> R<Vec<String>> {
        self.vals(pool)?.iter().map(|v| self.const_text_of(*v)).collect()
    }

    fn val(&self, rid: Rid, k: usize) -> R<Val> {
        self.vals(rid)?
            .get(k)
            .copied()
            .ok_or_else(|| "movie: no such field".to_owned())
    }

    fn set(&mut self, rid: Rid, k: usize, v: Val) -> R<()> {
        *self.vals_mut(rid)?.get_mut(k).ok_or("movie: no such field")? = v;
        Ok(())
    }

    fn tag_of(&self, rid: Rid) -> R<&str> {
        let t = self.node(rid)?.tag;
        self.m
            .tags
            .get(usize::from(t))
            .map(String::as_str)
            .ok_or_else(|| "movie: no such tag".to_owned())
    }

    fn text(&self, v: Val) -> R<Option<String>> {
        match v {
            Val::Ref(r) => Ok(Some(latin1(self.str_text(r)?))),
            Val::Num(_) => Ok(None),
        }
    }

    /// `Movie.chartable` and its characters: the sprites' nodes, the movie itself first (`None`).
    fn sprite_owners(&self) -> R<Vec<Option<Rid>>> {
        let Val::Ref(table) = self.val(self.m.heads.movie, 6)? else {
            return bad();
        };
        let mut out = vec![None];
        for v in self.vals(table)?.clone() {
            if let Val::Ref(c) = v
                && self.val(c, 0)? == Val::Num(5)
            {
                out.push(Some(c));
            }
        }
        Ok(out)
    }

    fn frames_of(&self, owner: Option<Rid>) -> R<Option<Rid>> {
        match self.val(owner.unwrap_or(self.m.heads.movie), 3)? {
            Val::Ref(r) => Ok(Some(r)),
            Val::Num(_) => Ok(None),
        }
    }

    /// `Movie.frame_items(frame, owner)`.
    fn frame_items(&self, frame: usize, owner: Option<Rid>) -> R<Vec<Rid>> {
        let Some(fr) = self.frames_of(owner)? else {
            return Ok(Vec::new());
        };
        if 2 * frame + 1 >= self.vals(fr)?.len() {
            return Ok(Vec::new());
        }
        match self.val(fr, 2 * frame + 1)? {
            Val::Ref(r) => self
                .vals(r)?
                .iter()
                .map(|v| match v {
                    Val::Ref(x) => Ok(*x),
                    Val::Num(_) => bad(),
                })
                .collect(),
            Val::Num(_) => Ok(Vec::new()),
        }
    }

    /// `Movie.add_item(frame, item, owner)` on a frame that has items (as the label's own frame does).
    fn add_item(&mut self, frame: usize, item: Rid, owner: Option<Rid>) -> R<()> {
        let Some(fr) = self.frames_of(owner)? else {
            return bad();
        };
        let Val::Ref(lst) = self.val(fr, 2 * frame + 1)? else {
            return bad();
        };
        let v = self.vals_mut(lst)?;
        v.push(Val::Ref(item));
        let n = v.len();
        self.set(fr, 2 * frame, Val::Num(n as u32))
    }

    /// `add_label_alias(movie, like, alias)` (the suite's `aptgraft label-alias`): in every sprite (and the movie)
    /// with a frame label `like` and none `alias`, a label `alias` on the same frame. Returns the labels added.
    ///
    /// # Errors
    /// No frame label `like` anywhere, or a movie node of another shape.
    #[allow(clippy::many_single_char_names, reason = "aptgraft's names")]
    pub fn add_label_alias(&mut self, like: &str, alias: &str) -> R<usize> {
        let (mut added, mut found) = (0, 0);
        for owner in self.sprite_owners()? {
            let mut labels: HashMap<Option<String>, (usize, Rid)> = HashMap::new();
            let frames = match self.frames_of(owner)? {
                Some(f) => self.vals(f)?.len() / 2,
                None => 0,
            };
            for f in 0..frames {
                for it in self.frame_items(f, owner)? {
                    if self.tag_of(it)? == "label" {
                        let t = self.text(self.val(it, 1)?)?;
                        labels.entry(t).or_insert((f, it));
                    }
                }
            }
            let Some(&(f, it)) = labels.get(&Some(like.to_owned())) else {
                continue;
            };
            found += 1;
            if labels.contains_key(&Some(alias.to_owned())) {
                continue;
            }
            let s = self.add_node(APT, "str", Content::Str(latin1_encode(alias)?));
            let (a, b) = (self.val(it, 2)?, self.val(it, 3)?);
            let w = self.add_node(APT, "label", Content::Words(vec![Val::Num(2), Val::Ref(s), a, b]));
            self.add_item(f, w, owner)?;
            added += 1;
        }
        if found == 0 {
            return Err(format!("no frame label \"{like}\""));
        }
        Ok(added)
    }

    /// The pool index of `t` as a push (added to the pool and the names when missing).
    fn pc_ins(&mut self, names: &mut Vec<String>, pool: Rid, t: &str) -> R<Ins> {
        if !names.iter().any(|n| n == t) {
            let k = self.const_index(&CKey::S(latin1_encode(t)?))?;
            self.vals_mut(pool)?.push(Val::Num(k as u32));
            names.push(t.to_owned());
        }
        let k = names.iter().position(|n| n == t).unwrap_or(0);
        Ok(ins(if k < 256 { 0xA2 } else { 0xA3 }, vec![Arg::Int(k as i64)]))
    }
}

fn walk_ins(c: &Code, s: u32) -> Vec<u32> {
    let mut out = Vec::new();
    walk_into(c, s, &mut out, 0);
    out
}

fn walk_into(c: &Code, s: u32, out: &mut Vec<u32>, depth: usize) {
    if depth > 4 * aptmodel::MAX_NESTING {
        return;
    }
    for &k in c.streams.get(s as usize).map_or(&[][..], Vec::as_slice) {
        out.push(k);
        if let Some(b) = c.ins.get(k as usize).and_then(|i| i.body) {
            walk_into(c, b, out, depth + 1);
        }
    }
}

fn ins(op: u8, args: Vec<Arg>) -> Ins {
    Ins {
        op,
        args,
        body: None,
        target: Target::Unset,
        at: None,
    }
}

fn push_ins(c: &mut Code, i: Ins) -> u32 {
    c.ins.push(i);
    (c.ins.len() - 1) as u32
}

fn int_arg(i: &Ins, k: usize) -> R<i64> {
    match i.args.get(k) {
        Some(Arg::Int(v)) => Ok(*v),
        _ => bad(),
    }
}

fn ref_arg(i: &Ins, k: usize) -> R<Rid> {
    match i.args.get(k) {
        Some(Arg::Ref(r)) => Ok(*r),
        _ => bad(),
    }
}

fn names_at(names: &[String], i: &Ins) -> R<Option<String>> {
    let k = int_arg(i, 0)?;
    Ok(usize::try_from(k).ok().and_then(|k| names.get(k)).cloned())
}

fn check_pool(block: &[Ins], names: usize) -> R<()> {
    if names > 256 {
        for b in block {
            if is_pool_byte(b.op) && int_arg(b, 0)? >= 256 {
                return Err("constant pool too long for a byte index".into());
            }
        }
    }
    Ok(())
}

/// `add_mode_case`: in each function `func`, a case returning `key` for `mode` placed before the `fallback` return.
/// Returns (functions patched, functions that had the case already); a function without the fallback is refused.
///
/// # Errors
/// No function `func`, or one not shaped as the suite's graft expects.
pub fn add_mode_case(m: &mut Movie, func: &str, mode: &str, key: &str, fallback: &str) -> R<(usize, usize)> {
    let (mut done, mut seen) = (0, 0);
    for n in m.code_nodes()? {
        let mut code = m.code(n)?.clone();
        let top = code.streams.first().cloned().unwrap_or_default();
        let mut pool: Option<Rid> = None;
        let mut changed = false;
        for &t in &top {
            let i = code.ins[t as usize].clone();
            if i.op == 0x88 {
                pool = Some(ref_arg(&i, 1)?);
            }
            if i.op != 0x8E || m.arg_text(i.args.first())?.as_deref() != Some(func) {
                continue;
            }
            let Some(pool) = pool else { continue };
            let mut names = m.pool_names(pool)?;
            let body = i.body.ok_or("function without a body")?;
            if walk_ins(&code, body).iter().any(|&k| code.ins[k as usize].op == 0x88) {
                return Err(format!(
                    "{func}: the function sets its own constant pool (not supported)"
                ));
            }
            let lst = code.streams[body as usize].clone();
            // idempotent: a body that pushes `mode` already has its case
            let mut has_mode = false;
            for &k in &lst {
                let x = &code.ins[k as usize];
                if matches!(x.op, 0xA2 | 0xA3) && names_at(&names, x)?.as_deref() == Some(mode) {
                    has_mode = true;
                }
            }
            if has_mode {
                seen += 1;
                continue;
            }
            let mut idx = None;
            for (j, &k) in lst.iter().enumerate() {
                let x = &code.ins[k as usize];
                if matches!(x.op, 0xA2 | 0xA3) && names_at(&names, x)?.as_deref() == Some(fallback) {
                    idx = Some(j);
                    break;
                }
            }
            let Some(idx) = idx.filter(|&j| j + 5 < lst.len()) else {
                return Err(format!("{func}: no fallback \"{fallback}\""));
            };
            let [var, add, setr, pop, br] = [1, 2, 3, 4, 5].map(|d| code.ins[lst[idx + d] as usize].clone());
            if (var.op, add.op, setr.op, pop.op, br.op) != (0xAE, 0x47, 0x87, 0x17, 0x99) {
                return Err(format!("{func}: the fallback is not the expected shape"));
            }
            let fb = lst[idx];
            let pm = m.pc_ins(&mut names, pool, mode)?;
            let pk = m.pc_ins(&mut names, pool, key)?;
            let mut block = vec![
                ins(0xAE, var.args.clone()),
                pm,
                ins(0x66, Vec::new()),
                ins(0x12, Vec::new()),
                ins(0x9D, Vec::new()),
                pk,
                ins(0x87, setr.args.clone()),
                ins(0x17, Vec::new()),
                ins(0x99, Vec::new()),
            ];
            block[4].target = Target::Ins(fb);
            block[8].target = br.target;
            check_pool(&block, names.len())?;
            let ks: Vec<u32> = block.into_iter().map(|b| push_ins(&mut code, b)).collect();
            for k in walk_ins(&code, body) {
                let x = &mut code.ins[k as usize];
                if is_branch(x.op) && x.target == Target::Ins(fb) && !ks.contains(&k) {
                    x.target = Target::Ins(ks[0]);
                }
            }
            code.streams[body as usize].splice(idx..idx, ks);
            done += 1;
            changed = true;
        }
        if changed {
            *m.code_mut(n)? = code;
        }
    }
    if done == 0 && seen == 0 {
        return Err(format!("no function {func}"));
    }
    Ok((done, seen))
}

/// `add_mode_alias`: every switch on `like` (in `funcs`, or anywhere) also takes `mode`. Returns (switches patched,
/// switches that took it already).
///
/// # Errors
/// No switch on `like`, or code the walker refuses.
pub fn add_mode_alias(m: &mut Movie, mode: &str, like: &str, funcs: Option<&[&str]>) -> R<(usize, usize)> {
    let mut st = Alias {
        mode,
        like,
        funcs,
        done: 0,
        seen: 0,
        lists: Vec::new(),
    };
    for n in m.code_nodes()? {
        let mut code = m.code(n)?.clone();
        st.lists.clear();
        st.walk(m, &mut code, 0, None, None, 0)?;
        if *m.code(n)? != code {
            *m.code_mut(n)? = code;
        }
    }
    if st.done == 0 && st.seen == 0 {
        let within = funcs.map_or(String::new(), |f| format!(" in {}", f.join(", ")));
        return Err(format!("no \"{like}\" switch{within}"));
    }
    Ok((st.done, st.seen))
}

struct Alias<'a> {
    mode: &'a str,
    like: &'a str,
    funcs: Option<&'a [&'a str]>,
    done: usize,
    seen: usize,
    lists: Vec<Vec<String>>,
}

#[allow(clippy::many_single_char_names)] // the suite's aptgraft names (movie, stream, body), kept for a side-by-side read
impl Alias<'_> {
    fn new_list(&mut self, m: &Movie, pool: Rid) -> R<usize> {
        self.lists.push(m.pool_names(pool)?);
        Ok(self.lists.len() - 1)
    }

    fn walk(
        &mut self,
        m: &mut Movie,
        code: &mut Code,
        s: u32,
        mut pool: Option<Rid>,
        mut names: Option<usize>,
        depth: usize,
    ) -> R<()> {
        if depth > 4 * aptmodel::MAX_NESTING {
            return bad();
        }
        let lst = code.streams.get(s as usize).cloned().ok_or("no stream")?;
        for k in lst {
            let i = code.ins[k as usize].clone();
            if i.op == 0x88 {
                let p = ref_arg(&i, 1)?;
                pool = Some(p);
                names = Some(self.new_list(m, p)?);
            }
            let Some(b) = i.body else { continue };
            let (mut bpool, mut bnames) = (pool, names);
            if let Some(&f) = code.streams[b as usize].first()
                && code.ins[f as usize].op == 0x88
            {
                let p = ref_arg(&code.ins[f as usize].clone(), 1)?;
                bpool = Some(p);
                bnames = Some(self.new_list(m, p)?);
            }
            let name = if i.op == 0x8E {
                m.arg_text(i.args.first())?
            } else {
                Some(String::new())
            };
            if let (Some(p), Some(nl)) = (bpool, bnames)
                && self
                    .funcs
                    .is_none_or(|f| name.as_ref().is_some_and(|n| f.contains(&n.as_str())))
            {
                self.patch(m, code, b, nl, p)?;
            }
            self.walk(m, code, b, bpool, bnames, depth + 1)?;
        }
        Ok(())
    }

    fn is_name(&self, nl: usize, i: &Ins, want: &str) -> R<bool> {
        Ok(matches!(i.op, 0xA2 | 0xA3) && names_at(&self.lists[nl], i)?.as_deref() == Some(want))
    }

    fn patch(&mut self, m: &mut Movie, code: &mut Code, b: u32, nl: usize, pool: Rid) -> R<()> {
        let mut j = 0;
        while j + 3 < code.streams[b as usize].len() {
            let body = code.streams[b as usize].clone();
            let [v, c, eq, br] = [0, 1, 2, 3].map(|d| code.ins[body[j + d] as usize].clone());
            let vk = body[j];
            let shape = self.is_name(nl, &c, self.like)?
                && matches!(eq.op, 0x66 | 0x49)
                && br.op == 0x9D
                && (matches!(v.op, 0xAE | 0x87)
                    || (v.op == 0x96 && int_arg(&v, 0)? == 1 && matches!(v.args.get(1), Some(Arg::Ref(_)))));
            if !shape {
                j += 1;
                continue;
            }
            let after = v.op == 0x87;
            let there = if after {
                j + 5 < body.len() && self.is_name(nl, &code.ins[body[j + 5] as usize].clone(), self.mode)?
            } else {
                j >= 4 && self.is_name(nl, &code.ins[body[j - 3] as usize].clone(), self.mode)?
            };
            if there {
                self.seen += 1;
                j += 4;
                continue;
            }
            let first = if after {
                let r = int_arg(&v, 0)?;
                let k = m.const_index(&CKey::T(4, r as u32))?;
                let pl = m.add_node(APT, "pushlist", Content::Words(vec![Val::Num(k as u32)]));
                ins(0x96, vec![Arg::Int(1), Arg::Ref(pl)])
            } else if v.op == 0xAE {
                ins(0xAE, v.args.clone())
            } else {
                let vals = m.vals(ref_arg(&v, 1)?)?.clone();
                let pl = m.add_node(APT, "pushlist", Content::Words(vals));
                ins(0x96, vec![Arg::Int(1), Arg::Ref(pl)])
            };
            let mut names = std::mem::take(&mut self.lists[nl]);
            let pm = m.pc_ins(&mut names, pool, self.mode);
            self.lists[nl] = names;
            let mut target = ins(0x9D, Vec::new());
            target.target = br.target;
            let block = [first, pm?, ins(eq.op, Vec::new()), target];
            check_pool(&block, self.lists[nl].len())?;
            let ks: Vec<u32> = block.into_iter().map(|x| push_ins(code, x)).collect();
            if after {
                code.streams[b as usize].splice(j + 4..j + 4, ks);
            } else {
                for k in walk_ins(code, b) {
                    let x = &mut code.ins[k as usize];
                    if is_branch(x.op) && x.target == Target::Ins(vk) {
                        x.target = Target::Ins(ks[0]);
                    }
                }
                code.streams[b as usize].splice(j..j, ks);
            }
            self.done += 1;
            j += 8;
        }
        Ok(())
    }
}

/// What [`air_superiority`] did to one movie.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModeReport {
    /// `getHeadline` functions given the case.
    pub cases: usize,
    /// Switches given the alias.
    pub aliases: usize,
    /// Cases and switches that had it already.
    pub already: usize,
}

impl ModeReport {
    /// Whether the movie changed.
    #[must_use]
    pub fn changed(&self) -> bool {
        self.cases + self.aliases > 0
    }
}

/// BF1943's Air Superiority on BFBC2's loading movie (`Menu/loadingscreen_mp.res`): the headline case and the
/// `conquest` alias of the other switches. The bytes are `None` when the movie has both already.
///
/// # Errors
/// Not BFBC2's loading movie (no `getHeadline` fallback or no conquest switch), or a movie the model refuses.
pub fn air_superiority(res: &[u8]) -> R<(Option<Vec<u8>>, ModeReport)> {
    let mut m = Movie::parse(res)?;
    let (cases, c_seen) = add_mode_case(&mut m, "getHeadline", MODE, MODE_KEY, HEADLINE_FALLBACK)?;
    let (aliases, a_seen) = add_mode_alias(&mut m, MODE, LIKE, Some(&ALIAS_FUNCTIONS))?;
    let rep = ModeReport {
        cases,
        aliases,
        already: c_seen + a_seen,
    };
    if !rep.changed() {
        return Ok((None, rep));
    }
    Ok((Some(m.to_res()?), rep))
}

/// [`air_superiority`] on every copy of the loading movie in a bundle ([`ENTRY`], any case), in place.
///
/// # Errors
/// A copy that is not the movie [`air_superiority`] expects.
pub fn fix_bundle(b: &mut frostbite_core::fbrb::Bundle) -> R<Vec<(String, ModeReport)>> {
    let mut out = Vec::new();
    for e in &mut b.entries {
        if !e.name.eq_ignore_ascii_case(ENTRY) {
            continue;
        }
        let (bytes, rep) = air_superiority(&e.data).map_err(|err| format!("{}: {err}", e.name))?;
        if let Some(bytes) = bytes {
            e.data = bytes;
        }
        out.push((e.name.clone(), rep));
    }
    Ok(out)
}

/// Whether a loading movie names [`MODE`] in each of its mode functions: `(function, has it)` for `getHeadline` and
/// [`ALIAS_FUNCTIONS`] (the static read-back).
///
/// # Errors
/// A movie the model refuses.
pub fn read_back(res: &[u8]) -> R<Vec<(String, bool)>> {
    let m = Movie::parse(res)?;
    let mut out = Vec::new();
    for func in std::iter::once("getHeadline").chain(ALIAS_FUNCTIONS) {
        let mut found = false;
        for n in m.code_nodes()? {
            let code = m.code(n)?;
            let mut pool = None;
            for k in walk_ins(code, 0) {
                let i = &code.ins[k as usize];
                if i.op == 0x88 {
                    pool = Some(ref_arg(i, 1)?);
                }
                if i.op != 0x8E || m.arg_text(i.args.first())?.as_deref() != Some(func) {
                    continue;
                }
                let (Some(p), Some(body)) = (pool, i.body) else {
                    continue;
                };
                let names = m.pool_names(p)?;
                for k in walk_ins(code, body) {
                    let x = &code.ins[k as usize];
                    if matches!(x.op, 0xA2 | 0xA3) && names_at(&names, x)?.as_deref() == Some(MODE) {
                        found = true;
                    }
                }
            }
        }
        out.push((func.to_owned(), found));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, reason = "test fixtures")]

    use super::*;

    #[test]
    fn helpers_follow_the_reference() {
        assert!(is_branch(0x99) && is_branch(0x9D) && !is_branch(0x12));
        assert!(is_pool_byte(0xA2) && !is_pool_byte(0xA3));
        assert_eq!(latin1(b"ab\xE9"), "ab\u{e9}");
        assert_eq!(latin1_encode("airsuperiority").unwrap(), b"airsuperiority");
        assert!(latin1_encode("\u{4e00}").is_err());
        let mut c = Code::default();
        let a = push_ins(&mut c, ins(0x8E, vec![]));
        let b = push_ins(&mut c, ins(0x12, vec![]));
        c.ins[a as usize].body = Some(1);
        c.streams = vec![vec![a], vec![b]];
        assert_eq!(walk_ins(&c, 0), [a, b]);
    }

    #[test]
    fn a_non_movie_is_refused() {
        assert!(air_superiority(b"not a movie").is_err());
        assert!(Movie::parse(b"BIGF").is_err());
    }
}
