//! The `apt` and `conv` recipe ops of the Onslaught recipes (round ONS-PORT-01d): stage 13's movie grafts and stage
//! 8's Mark V conversions, run on the player's own files. Their bodies name source entries and a stage table row;
//! they hold no bytes.
//!
//! `apt` (a `SwfMovie`):
//! ```text
//! base <src>:<movie>          the level's own PC movie
//! console <src>:<movie>       the console HUD movie (the stopwatch's donor; only the timer step reads it)
//! steps <bundle> <movie>      stage 13's table row (`onslaught::hud::patches`): its steps, in order
//! ```
//!
//! `conv` (one converted entry; the op has one handler, [`ConvOp`], which dispatches on the body's `stage`):
//! ```text
//! stage havok.550                        a world model group's physics, round ONS-PORT-01f: see `ons_world::Conv`
//! stage markv.havok | markv.lod <n> | markv.set
//! src <src>:<entry>                      the console resource
//! exe <src>                              markv.havok: BFBC2Game.exe (its Havok class table)
//! mcon / mset / mlod / mdonor ...        markv.lod: as the `shdb` op's `markv` pool
//! lod <entry>                            markv.set: the converted LODs, made before it in the same bundle
//! ```
use std::io::Write;

use xenolith_recipe::text::{Entry, Op, Recipe};
use xenolith_recipe::{OpCx, OpHandler};

use crate::onslaught::{hud, markv};

/// The movie graft op's kind.
pub const APT: &str = "apt";
/// The one-entry conversion op's kind.
pub const CONV: &str = "conv";

type Res<T> = Result<T, String>;

fn body_lines<'r>(recipe: &'r Recipe, entry: &Entry, kind: &str) -> Option<&'r [String]> {
    let Op::Ext { arg, .. } = &entry.op else {
        return None;
    };
    recipe.body(arg).filter(|b| b.kind == kind).map(|b| b.lines.as_slice())
}

fn lines_of<'c>(cx: &'c OpCx<'_>, entry: &Entry, kind: &str) -> Res<&'c [String]> {
    checked_lines(cx.recipe, entry, kind)
}

/// The entry's body lines, refusing a missing body or one of another kind.
fn checked_lines<'r>(recipe: &'r Recipe, entry: &Entry, kind: &str) -> Res<&'r [String]> {
    let Op::Ext { arg, .. } = &entry.op else {
        return Err("not an extension op".into());
    };
    let b = recipe.body(arg).ok_or_else(|| format!("no body `{arg}`"))?;
    if b.kind != kind {
        return Err(format!("body `{arg}` is a `{}` body, not `{kind}`", b.kind));
    }
    Ok(&b.lines)
}

/// The value of each `key value` line, in order.
fn values<'l>(lines: &'l [String], key: &str) -> Vec<&'l str> {
    lines
        .iter()
        .filter_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix(' ')))
        .collect()
}

fn one<'l>(lines: &'l [String], key: &str) -> Res<&'l str> {
    values(lines, key)
        .first()
        .copied()
        .ok_or_else(|| format!("no `{key}` line"))
}

/// A body's lines against a key table (round ONS-FIX-2, review finding N1): each line is `<key> <value>` with a key
/// of the table; a key marked once appears at most once, a key marked required at least once.
fn check_keys(lines: &[String], what: &str, table: &[(&str, bool, bool)]) -> Res<()> {
    let mut seen: Vec<&str> = Vec::new();
    for l in lines {
        let key = l.split_once(' ').map_or(l.as_str(), |(k, _)| k);
        let Some(&(k, once, _)) = table.iter().find(|(k, _, _)| *k == key) else {
            return Err(format!("{what} body line `{l}`: an unknown key"));
        };
        if !l.contains(' ') {
            return Err(format!("{what} body line `{l}`: no value"));
        }
        if once && seen.contains(&k) {
            return Err(format!("{what} body: `{k}` given twice"));
        }
        seen.push(k);
    }
    for (k, _, required) in table {
        if *required && !seen.contains(k) {
            return Err(format!("{what} body: no `{k}` line"));
        }
    }
    Ok(())
}

/// The stages of the `conv` op.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvStage {
    /// `havok.550` (round ONS-PORT-01f, [`crate::ons_world::Conv`]).
    World,
    /// `markv.havok`.
    MarkvHavok,
    /// `markv.lod <n>`.
    MarkvLod(usize),
    /// `markv.set`.
    MarkvSet,
}

/// Reads a `conv` body strictly (round ONS-FIX-2, review finding N1): one `stage` line naming a known stage, and only
/// that stage's keys, each single key once and the required ones present. The dispatcher, the handlers and the
/// assembler's check all go through it, so they cannot disagree.
///
/// # Errors
/// No, two or an unknown `stage`; a key the stage does not take, one given twice, one missing.
pub fn conv_stage(lines: &[String]) -> Res<ConvStage> {
    let stages = values(lines, "stage");
    let [stage] = stages.as_slice() else {
        return Err(format!("conv body: {} `stage` lines (one wanted)", stages.len()));
    };
    let (name, arg) = stage.split_once(' ').unwrap_or((stage, ""));
    let (st, table): (ConvStage, &[(&str, bool, bool)]) = match (name, arg) {
        (crate::ons_world::STAGE, "") => (
            ConvStage::World,
            &[("stage", true, true), ("from", true, true), ("classes", true, true)],
        ),
        ("markv.havok", "") => (
            ConvStage::MarkvHavok,
            &[("stage", true, true), ("src", true, true), ("exe", true, true)],
        ),
        ("markv.lod", n) => (
            ConvStage::MarkvLod(n.parse().map_err(|_| format!("`stage {stage}`: no LOD number"))?),
            &[
                ("stage", true, true),
                ("mcon", true, true),
                ("mset", true, true),
                ("mlod", false, false),
                ("mdonor", false, false),
            ],
        ),
        ("markv.set", "") => (
            ConvStage::MarkvSet,
            &[("stage", true, true), ("src", true, true), ("lod", false, false)],
        ),
        _ => return Err(format!("unknown conversion `{stage}`")),
    };
    check_keys(lines, "conv", table)?;
    Ok(st)
}

/// Reads an `apt` body strictly: `base` and `steps` once each, a row stage 13's table has; `console` once when the
/// row has the timer step (which reads it), never otherwise.
///
/// # Errors
/// An unknown or repeated key, a missing one, a row the table does not have, a `console` line the row does not use
/// or lacks.
pub fn apt_steps(lines: &[String]) -> Res<Vec<hud::Step>> {
    check_keys(
        lines,
        "apt",
        &[("base", true, true), ("steps", true, true), ("console", true, false)],
    )?;
    let row = one(lines, "steps")?;
    let (bundle, movie) = row.split_once(' ').ok_or("steps <bundle> <movie>")?;
    let steps = hud::steps_of(bundle, movie).ok_or_else(|| format!("stage 13 patches no {bundle} {movie}"))?;
    let timer = steps.contains(&hud::Step::Timer);
    match (timer, values(lines, "console").is_empty()) {
        (true, true) => Err("apt body: the timer step needs a `console` line".into()),
        (false, false) => Err("apt body: a `console` line, and no step reads it".into()),
        _ => Ok(steps),
    }
}

fn entry_refs(lines: &[String], keys: &[&str]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for k in keys {
        for v in values(lines, k) {
            // `mdonor <level> <db9> <db10> <db11>`: the databases
            for tok in v.split(' ') {
                if let Some((s, n)) = tok.split_once(':') {
                    let p = (s.to_owned(), n.to_owned());
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
            }
        }
    }
    out
}

fn read(cx: &OpCx<'_>, r: &str) -> Res<Vec<u8>> {
    let (src, n) = r.split_once(':').ok_or_else(|| format!("`{r}`: <source>:<entry>"))?;
    let mut v = Vec::new();
    cx.read_source_entry(src, n, &mut v)?;
    Ok(v)
}

// ---------------------------------------------------------------- apt

/// The movie graft: stage 13's steps of a table row on the base movie.
///
/// # Errors
/// A row the table does not have, a movie the model refuses, a step that does not apply.
pub fn apt_apply(lines: &[String], read: &dyn Fn(&str) -> Res<Vec<u8>>) -> Res<Vec<u8>> {
    let steps = apt_steps(lines)?;
    let base = read(one(lines, "base")?)?;
    let console = match values(lines, "console").first() {
        Some(c) => Some(read(c)?),
        None => None,
    };
    hud::graft_movie(&base, &steps, console.as_deref())
}

/// The `apt` op's handler.
pub struct AptOp;

impl OpHandler for AptOp {
    fn kind(&self) -> &str {
        APT
    }

    fn reads(&self, recipe: &Recipe, entry: &Entry) -> Vec<(String, String)> {
        body_lines(recipe, entry, APT).map_or_else(Vec::new, |l| entry_refs(l, &["base", "console"]))
    }

    fn check(&self, recipe: &Recipe, entry: &Entry) -> Result<(), String> {
        apt_steps(checked_lines(recipe, entry, APT)?).map(|_| ())
    }

    fn produce(&self, cx: &OpCx<'_>, entry: &Entry, out: &mut dyn Write) -> Result<(), String> {
        let lines = lines_of(cx, entry, APT)?;
        let bytes = apt_apply(lines, &|r| read(cx, r))?;
        out.write_all(&bytes).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------- conv

/// The Mark V inputs a `markv.lod` body names.
fn markv_inputs(lines: &[String], read: &dyn Fn(&str) -> Res<Vec<u8>>) -> Res<markv::Inputs> {
    let mut donors = std::collections::BTreeMap::new();
    for v in values(lines, "mdonor") {
        let t: Vec<&str> = v.split(' ').collect();
        let [lv, a, b, c] = t.as_slice() else {
            return Err(format!("`mdonor {v}`: <level> <dx9> <dx10> <dx11>"));
        };
        donors.insert((*lv).to_owned(), [read(a)?, read(b)?, read(c)?]);
    }
    Ok(markv::Inputs {
        console_single: read(one(lines, "mcon")?)?,
        set: read(one(lines, "mset")?)?,
        lods: values(lines, "mlod").into_iter().map(read).collect::<Res<_>>()?,
        donors,
    })
}

/// One Mark V conversion.
///
/// # Errors
/// An unknown stage, a missing input, the conversion's refusal.
pub fn conv_apply(
    lines: &[String],
    read: &dyn Fn(&str) -> Res<Vec<u8>>,
    whole: &dyn Fn(&str) -> Res<Vec<u8>>,
    staged: &dyn Fn(&str) -> Res<Vec<u8>>,
) -> Res<Vec<u8>> {
    match conv_stage(lines)? {
        ConvStage::MarkvHavok => {
            let console = read(one(lines, "src")?)?;
            let exe = whole(one(lines, "exe")?)?;
            markv::convert_havok(&console, &exe).map_err(|e| e.to_string())
        }
        ConvStage::MarkvLod(lod) => markv_inputs(lines, read)?.lod(lod).map_err(|e| e.to_string()),
        ConvStage::MarkvSet => {
            let set = read(one(lines, "src")?)?;
            let lods: Vec<Vec<u8>> = values(lines, "lod").into_iter().map(staged).collect::<Res<_>>()?;
            markv::convert_set(&set, &lods).map_err(|e| e.to_string())
        }
        ConvStage::World => Err(format!(
            "stage {} is converted by the world handler (ons_world::Conv)",
            crate::ons_world::STAGE
        )),
    }
}

/// The `conv` op's one handler: `havok.550` bodies go to [`crate::ons_world::Conv`] (round 01f), the Mark V stages to
/// [`conv_apply`] (round 01d).
#[derive(Default)]
pub struct ConvOp {
    world: crate::ons_world::Conv,
}

impl OpHandler for ConvOp {
    fn kind(&self) -> &str {
        CONV
    }

    fn reads(&self, recipe: &Recipe, entry: &Entry) -> Vec<(String, String)> {
        // a body that does not parse is refused by `check` before anything is read
        match body_lines(recipe, entry, CONV).map(|l| (l, conv_stage(l))) {
            Some((_, Ok(ConvStage::World))) => self.world.reads(recipe, entry),
            Some((l, Ok(_))) => entry_refs(l, &["src", "mcon", "mset", "mlod", "mdonor"]),
            _ => Vec::new(),
        }
    }

    fn check(&self, recipe: &Recipe, entry: &Entry) -> Result<(), String> {
        let lines = checked_lines(recipe, entry, CONV)?;
        // the Havok class table comes from the stock executable only
        let key = match conv_stage(lines)? {
            ConvStage::World => "classes",
            ConvStage::MarkvHavok => "exe",
            ConvStage::MarkvLod(_) | ConvStage::MarkvSet => return Ok(()),
        };
        let id = one(lines, key)?;
        let s = recipe
            .sources
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| format!("`{key} {id}`: no source `{id}`"))?;
        let file = s.path.rsplit('/').next().unwrap_or_default();
        if s.kind != xenolith_recipe::SourceKind::Stock || !file.eq_ignore_ascii_case("BFBC2Game.exe") {
            return Err(format!("`{key} {id}`: {} is not BFBC2Game.exe", s.path));
        }
        Ok(())
    }

    fn produce(&self, cx: &OpCx<'_>, entry: &Entry, out: &mut dyn Write) -> Result<(), String> {
        let lines = lines_of(cx, entry, CONV)?;
        if conv_stage(lines)? == ConvStage::World {
            return self.world.produce(cx, entry, out);
        }
        let whole = |id: &str| -> Res<Vec<u8>> {
            let p = cx.source_path(id)?;
            std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))
        };
        let staged = |n: &str| -> Res<Vec<u8>> {
            let p = cx
                .staged(n)
                .ok_or_else(|| format!("`{n}` is not made before this entry"))?;
            std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
        };
        let bytes = conv_apply(lines, &|r| read(cx, r), &whole, &staged)?;
        out.write_all(&bytes).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn bodies_name_their_source_entries() {
        let lines: Vec<String> = [
            "stage markv.lod 1",
            "mcon X1:Levels/ONS_MP_002/Shaders/Single.res",
            "mdonor mp_002 S1:a.res S1:b.res S1:c.res",
            "lod Objects/x_lod0_data.res",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        assert_eq!(one(&lines, "stage").unwrap(), "markv.lod 1");
        let r = entry_refs(&lines, &["mcon", "mdonor"]);
        assert_eq!(r.len(), 4);
        assert_eq!(r.get(1), Some(&("S1".to_owned(), "a.res".to_owned())));
        assert!(one(&lines, "src").is_err());
        let e = conv_apply(&["stage nope".to_owned()], &|_| Ok(vec![]), &|_| Ok(vec![]), &|_| {
            Ok(vec![])
        });
        assert!(e.unwrap_err().contains("unknown conversion"));
    }

    fn l(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn one_conv_handler_takes_every_stage() {
        assert_eq!(
            conv_stage(&l(&["stage havok.550", "from X1", "classes S3"])).unwrap(),
            ConvStage::World
        );
        assert_eq!(
            conv_stage(&l(&["stage markv.havok", "src X1:a.res", "exe S2"])).unwrap(),
            ConvStage::MarkvHavok
        );
        assert_eq!(
            conv_stage(&l(&[
                "stage markv.lod 1",
                "mcon X1:a",
                "mset X1:b",
                "mlod X1:c",
                "mlod X1:d"
            ]))
            .unwrap(),
            ConvStage::MarkvLod(1)
        );
        assert_eq!(
            conv_stage(&l(&["stage markv.set", "src X1:a", "lod x", "lod y"])).unwrap(),
            ConvStage::MarkvSet
        );
        assert_eq!(ConvOp::default().kind(), CONV);
    }

    #[test]
    fn conv_bodies_are_read_one_way_and_strictly() {
        // round ONS-FIX-2 (N1): a conflicting second `stage`, a repeated key, a key of another stage, an unknown
        // stage, a missing key - all refused by the one parser the dispatcher and the handlers share
        for (body, want) in [
            (
                &["stage havok.550", "stage markv.havok", "from X1", "classes S3"][..],
                "`stage` lines",
            ),
            (&["stage havok.550", "from X1"][..], "no `classes`"),
            (&["stage havok.550", "from X1", "from X2", "classes S3"][..], "twice"),
            (
                &["stage markv.havok", "src X1:a", "exe S2", "classes S3"][..],
                "unknown key",
            ),
            (&["stage markv.set", "src X1:a", "src X1:b"][..], "twice"),
            (&["stage markv.lod x", "mcon X1:a", "mset X1:b"][..], "no LOD number"),
            (&["stage markv.lod 0", "mcon X1:a"][..], "no `mset`"),
            (&["stage nope"][..], "unknown conversion"),
            (&["from X1"][..], "`stage` lines"),
            (&["stage markv.set", "src"][..], "no value"),
        ] {
            let e = conv_stage(&l(body)).unwrap_err();
            assert!(e.contains(want), "{body:?}: {e}");
        }
        // conv_apply refuses the world stage: only the world handler converts it
        let e = conv_apply(
            &l(&["stage havok.550", "from X1", "classes S3"]),
            &|_| Ok(vec![]),
            &|_| Ok(vec![]),
            &|_| Ok(vec![]),
        );
        assert!(e.unwrap_err().contains("world handler"));
    }

    #[test]
    fn apt_bodies_are_read_strictly() {
        let timer = "steps ingame-00 Menu/hudlayer_shared.res";
        assert!(apt_steps(&l(&["base S1:m", timer, "console X1:c"])).is_ok());
        for (body, want) in [
            (&["base S1:m", "steps level-00 Nope/none.res"][..], "patches no"),
            (&["base S1:m", timer][..], "needs a `console`"),
            (&["base S1:m", timer, "console X1:c", "console X1:d"][..], "twice"),
            (&["steps ingame-00 x"][..], "no `base`"),
            (&["base S1:m", timer, "console X1:c", "extra 1"][..], "unknown key"),
        ] {
            let e = apt_steps(&l(body)).unwrap_err();
            assert!(e.contains(want), "{body:?}: {e}");
        }
        // apt_apply refuses before it reads anything
        let e = apt_apply(&l(&["base S1:m", timer]), &|_| Err("read before the check".into())).unwrap_err();
        assert!(e.contains("console"), "{e}");
    }
}
