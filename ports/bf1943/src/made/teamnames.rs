//! The WW2 maps' in-game team names (`wake_ui.py`'s `renamed`): the WW2 common bundles' copies of Vietnam's in-game
//! movies name the teams with the Pacific texts.
//!
//! The engine runs the WW2 maps as mod 1, so they load Vietnam's movies; every team-name constant of them is a loc
//! key:
//! - static keys `MP_LOADING_TEAM_[NAM_]CQ_n` (the deploy screen's team switch, the scoreboard, the objectives page)
//!   and `MP_SHORT_TEAM_[NAM_]CQ_n` / `MP_SHORT_TEAM_NAM_GR_n` (the flag HUD) become `MP_LOADING_TEAM_PW_CQ_n` /
//!   `MP_SHORT_TEAM_PW_CQ_n`;
//! - the in-game root (`nam_hud_root`) builds its key as `"MP_LOADING_TEAM" + <mod extension> + "_CQ_n"` with the
//!   extension `"_NAM"` in mod 1: the prefix becomes `MP_LOADING_TEAM_PW` and `"_NAM"` empty.
//!
//! Each movie is the stock `nam_common` one with only those constants' texts changed: each such constant given a new
//! `.const` string node, the movie written with the graft layout (`.apt` and `.geo` kept in place, `.const` packed:
//! the suite's `bc2_menu::graft` `GRAFT_LAYOUT`) and its BIGF archive rebuilt.
//!
//! `igm_mp` and `hud_root` are not made here: the installed ones are BF1943's own HUD movies, which bfo's era-parity
//! step builds (`mp_common`'s in-game bundle holds the same bytes).

use std::collections::HashMap;

use x360_frostbite::bigf;

use frostbite_core::aptmodel::{self, Content, Layout, Model, Node, Val};

use super::{Made, MadeOptions, MadeReport, MadeSources, Refused, pipe, read_entry, stock};
use crate::Bf1943Error;

/// The graft layout: `.apt` and `.geo` kept, `.const` packed.
pub const GRAFT_LAYOUT: [Layout; 3] = [Layout::Keep, Layout::Pack, Layout::Keep];
const CONST: u8 = 1;

/// The static team keys and their Pacific keys.
#[must_use]
pub fn static_keys() -> HashMap<String, String> {
    let mut k = HashMap::new();
    for t in 1..=2 {
        for m in ["", "NAM_"] {
            k.insert(
                format!("MP_LOADING_TEAM_{m}CQ_{t}"),
                format!("MP_LOADING_TEAM_PW_CQ_{t}"),
            );
            k.insert(format!("MP_SHORT_TEAM_{m}CQ_{t}"), format!("MP_SHORT_TEAM_PW_CQ_{t}"));
        }
        k.insert(format!("MP_SHORT_TEAM_NAM_GR_{t}"), format!("MP_SHORT_TEAM_PW_CQ_{t}"));
    }
    k
}

/// The built key's parts and their Pacific parts.
#[must_use]
pub fn built_keys() -> HashMap<String, String> {
    HashMap::from([
        ("MP_LOADING_TEAM".to_owned(), "MP_LOADING_TEAM_PW".to_owned()),
        ("_NAM".to_owned(), String::new()),
    ])
}

/// `(bundle kind, movie, built keys?)`: the movies made (the rebuild's `MOVIES` less `igm_mp` and `hud_root`).
pub const MOVIES: [(&str, &str, bool); 6] = [
    ("ingame", "eor_scoreboard", false),
    ("ingame", "mp_objectives", false),
    ("ingame", "hudlayer_mp_flagcapture", false),
    ("ingame", "hudlayer_mp_goldrush", false),
    ("ingame", "nam_hud_root", true),
    ("loader", "eor_scoreboard", false),
];

fn words(m: &Model, rid: u32) -> Result<&Vec<Val>, String> {
    match m.node(rid).map(|n| &n.content) {
        Some(Content::Words(v)) => Ok(v),
        _ => Err(format!("node {rid} holds no words")),
    }
}

fn const_entries(m: &Model) -> Result<u32, String> {
    match words(m, m.heads.const_head)?.get(2) {
        Some(Val::Ref(r)) => Ok(*r),
        _ => Err("the constant header names no entries".into()),
    }
}

/// The text of each string constant (`None` for the others), in order.
///
/// # Errors
/// A movie whose constant table does not read.
pub fn const_texts(m: &Model) -> Result<Vec<Option<Vec<u8>>>, String> {
    let v = words(m, const_entries(m)?)?;
    Ok(v.chunks(2)
        .map(|p| match p {
            [Val::Num(1), Val::Ref(r)] => match m.node(*r).map(|n| &n.content) {
                Some(Content::Str(t)) => Some(t.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect())
}

/// Each string constant whose text is a key of `keys` given the key's new text (a new `.const` string node):
/// `{old text: constants changed}` in the order first met.
///
/// # Errors
/// A movie whose constant table does not read.
pub fn rename_constants<S: std::hash::BuildHasher>(
    m: &mut Model,
    keys: &HashMap<String, String, S>,
) -> Result<Vec<(String, usize)>, String> {
    let e = const_entries(m)?;
    let texts = const_texts(m)?;
    let mut done: Vec<(String, usize)> = Vec::new();
    for (k, t) in texts.iter().enumerate() {
        let Some(old) = t.as_ref().map(|b| b.iter().map(|&c| char::from(c)).collect::<String>()) else {
            continue;
        };
        let Some(new) = keys.get(&old) else {
            continue;
        };
        let tag = m.tag("str");
        let s = m.new_node();
        let node = Node {
            file: CONST,
            at: None,
            size0: None,
            tag,
            content: Content::Str(new.bytes().collect()),
        };
        *m.nodes.get_mut(s as usize).ok_or("new node")? = node;
        match m.nodes.get_mut(e as usize).map(|n| &mut n.content) {
            Some(Content::Words(v)) => *v.get_mut(2 * k + 1).ok_or("constant past the table")? = Val::Ref(s),
            _ => return Err("the constant table moved".into()),
        }
        match done.iter_mut().find(|(o, _)| *o == old) {
            Some(d) => d.1 += 1,
            None => done.push((old, 1)),
        }
    }
    Ok(done)
}

/// A renamed movie archive and `{old text: constants changed}`.
pub type Renamed = (Vec<u8>, Vec<(String, usize)>);

/// A movie archive (`.res`) with its team-name constants renamed by `keys`; `(bytes, {old: count})`.
///
/// # Errors
/// Not a movie archive, a movie that does not read or write, no team-name constant, or a read-back that still holds
/// an old key.
pub fn renamed<S: std::hash::BuildHasher>(res: &[u8], keys: &HashMap<String, String, S>) -> Result<Renamed, String> {
    let index = bigf::parse(res).ok_or("not a BIGF archive")?;
    let members: Vec<(String, Vec<u8>)> = index
        .iter()
        .map(|(n, r)| (n.clone(), res.get(r.clone()).unwrap_or_default().to_vec()))
        .collect();
    let files = aptmodel::member_files(&members).ok_or("no .apt / .const members")?;
    let member = |f: i8| {
        files
            .iter()
            .position(|&x| x == f)
            .and_then(|i| members.get(i))
            .map(|m| m.1.as_slice())
    };
    let (apt, cst) = (member(0).ok_or("no .apt")?, member(1).ok_or("no .const")?);
    let big = aptmodel::movie_big(apt, cst).ok_or("not an APT movie")?;
    let mut m = Model::parse(apt, cst, member(2), big).map_err(|e| e.0)?;
    let done = rename_constants(&mut m, keys)?;
    if done.is_empty() {
        return Err("none of the team-name constants".into());
    }
    let w = m.write(big, GRAFT_LAYOUT, 0, true).map_err(|e| e.0)?;
    let out: Vec<(String, Vec<u8>)> = members
        .iter()
        .zip(&files)
        .map(|((n, d), &f)| {
            let data = usize::try_from(f)
                .ok()
                .and_then(|f| w.get(f).cloned().flatten())
                .unwrap_or_else(|| d.clone());
            (n.clone(), data)
        })
        .collect();
    let bytes = aptmodel::write_bigf(&out).map_err(|e| e.0)?;
    // read back: every renamed constant gone, every new text there
    let back_members: Vec<(String, Vec<u8>)> = bigf::parse(&bytes)
        .ok_or("written archive does not read")?
        .iter()
        .map(|(n, r)| (n.clone(), bytes.get(r.clone()).unwrap_or_default().to_vec()))
        .collect();
    let bm = |f: i8| {
        files
            .iter()
            .position(|&x| x == f)
            .and_then(|i| back_members.get(i))
            .map(|m| m.1.as_slice())
    };
    let back = Model::parse(bm(0).unwrap_or_default(), bm(1).unwrap_or_default(), bm(2), big).map_err(|e| e.0)?;
    let texts: Vec<String> = const_texts(&back)?
        .into_iter()
        .flatten()
        .map(|t| t.iter().map(|&c| char::from(c)).collect())
        .collect();
    let left = done
        .iter()
        .any(|(o, _)| texts.contains(o) && !keys.values().any(|v| v == o));
    if left || !done.iter().all(|(o, _)| keys.get(o).is_some_and(|n| texts.contains(n))) {
        return Err("read back otherwise".into());
    }
    Ok((bytes, done))
}

/// Makes the renamed movies.
///
/// # Errors
/// A stock bundle or movie missing, or a movie that does not rename.
pub fn produce(
    src: &MadeSources,
    _opts: MadeOptions,
    rep: &mut MadeReport,
    log: &mut dyn FnMut(&str),
) -> Result<(), Bf1943Error> {
    let (st, bu) = (static_keys(), built_keys());
    for (kind, movie, built) in MOVIES {
        let bundle = stock(src, &format!("levels/nam_common/{kind}-00.fbrb"));
        let name = format!("Menu/{movie}.res");
        let res = read_entry(&bundle, &name)?;
        let (bytes, done) =
            renamed(&res, if built { &bu } else { &st }).map_err(|e| pipe(format!("{kind} {name}: {e}")))?;
        log(&format!("  teamnames {kind} {name}: {done:?}"));
        if !rep.made.iter().any(|m| m.name == name && m.data == bytes) {
            rep.made.push(Made::new("ui", name, bytes));
        }
    }
    for n in ["Menu/igm_mp.res", "Menu/hud_root.res"] {
        rep.refused.push(Refused {
            group: "ui",
            name: n.to_owned(),
            reason: "BF1943's own HUD movie as bfo's era-parity step builds it (mp_common's in-game bundle holds the \
                     same bytes): not a WW2-rebuild product; the recipe can take it from there"
                .into(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_cover_both_modes() {
        let k = static_keys();
        assert_eq!(k.len(), 10);
        assert_eq!(
            k.get("MP_SHORT_TEAM_NAM_GR_2").map(String::as_str),
            Some("MP_SHORT_TEAM_PW_CQ_2")
        );
        assert_eq!(built_keys().get("_NAM").map(String::as_str), Some(""));
    }
}
