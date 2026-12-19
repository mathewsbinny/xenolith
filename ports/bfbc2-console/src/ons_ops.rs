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
    let Op::Ext { arg, .. } = &entry.op else {
        return Err("not an extension op".into());
    };
    let b = cx.body(arg).ok_or_else(|| format!("no body `{arg}`"))?;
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
    let base = read(one(lines, "base")?)?;
    let row = one(lines, "steps")?;
    let (bundle, movie) = row.split_once(' ').ok_or("steps <bundle> <movie>")?;
    let steps = hud::steps_of(bundle, movie).ok_or_else(|| format!("stage 13 patches no {bundle} {movie}"))?;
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
    let stage = one(lines, "stage")?;
    let (name, arg) = stage.split_once(' ').unwrap_or((stage, ""));
    match name {
        "markv.havok" => {
            let console = read(one(lines, "src")?)?;
            let exe = whole(one(lines, "exe")?)?;
            markv::convert_havok(&console, &exe).map_err(|e| e.to_string())
        }
        "markv.lod" => {
            let lod: usize = arg.parse().map_err(|_| format!("`stage {stage}`: no LOD number"))?;
            markv_inputs(lines, read)?.lod(lod).map_err(|e| e.to_string())
        }
        "markv.set" => {
            let set = read(one(lines, "src")?)?;
            let lods: Vec<Vec<u8>> = values(lines, "lod").into_iter().map(staged).collect::<Res<_>>()?;
            markv::convert_set(&set, &lods).map_err(|e| e.to_string())
        }
        other => Err(format!("unknown conversion `{other}`")),
    }
}

/// Whether a `conv` body's stage is the world physics conversion (`havok.550`, [`crate::ons_world::Conv`]).
fn is_world(lines: &[String]) -> bool {
    one(lines, "stage").is_ok_and(|s| s == crate::ons_world::STAGE)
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
        match body_lines(recipe, entry, CONV) {
            Some(l) if is_world(l) => self.world.reads(recipe, entry),
            Some(l) => entry_refs(l, &["src", "mcon", "mset", "mlod", "mdonor"]),
            None => Vec::new(),
        }
    }

    fn produce(&self, cx: &OpCx<'_>, entry: &Entry, out: &mut dyn Write) -> Result<(), String> {
        let lines = lines_of(cx, entry, CONV)?;
        if is_world(lines) {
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

    #[test]
    fn one_conv_handler_takes_every_stage() {
        let l = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert!(is_world(&l(&["stage havok.550", "from X1", "classes S3"])));
        assert!(!is_world(&l(&["stage markv.havok", "src X1:a.res", "exe S2"])));
        assert!(!is_world(&l(&["stage markv.lod 1"])));
        assert!(!is_world(&l(&["from X1"])));
        assert_eq!(ConvOp::default().kind(), CONV);
    }
}
