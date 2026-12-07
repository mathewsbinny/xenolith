//! BF1943's animations on BFBC2's soldier and a BFBC2 weapon's animation trees with them in place: the suite's
//! `bfbc2-bf1943-import` `Importer.convert` (with `undeploy_tracks`), Project OPFOR's `animswap.py` (`convert`,
//! `clone_trees`, `bake_hands_ik`) and `weapons.edit` (DbxEdit: a stock partition cloned under a new name with new
//! guids), step for step.
//!
//! BFBC2 ships its animation trees compiled (`AnimTreeInfo` .res) with no animation guid or name in them; a tree's
//! partition lists its animations, so a tree is cloned with each listed animation swapped for a BF1943 one in the same
//! place and the compiled .res copied (the animations bind by place). The hands IK pose's targets are baked into the
//! compiled tree: [`bake_hands_ik`] writes the new pose's.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use x360_frostbite::dbx;
use x360_frostbite::dbxedit::{self, editor};
use x360_frostbite::granny::edit::{self as gedit, Curve, Key, Spec, Track};
use x360_frostbite::granny::format::{Granny, Object, Scalar, Value};
use x360_frostbite::shapes::ddot;

use super::{Ctx, Out, fail, ww2_guid};
use crate::Bf1943Error;

static UNDEPLOY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"/3p/(stand|crouch)undeploy\.res$").ok());
/// A deploy's weapon part this far from the `HandsIkPose` (m) is parked (`undeploy_tracks`).
const PARKED: f64 = 0.5;
/// DICE's own Garand undeploy: the curve formats of the added tracks.
const TRACK_FORMATS: &str = "animations/weapons/handheld/m1garand/3p/standundeploy.res";

fn gerr(what: &str, e: impl std::fmt::Display) -> Bf1943Error {
    Bf1943Error::Pipeline(format!("{what}: {e}"))
}

// ------------------------------------------------------------------------------------------------ granny values

/// An object's member as Python's dict has it (the last value of a repeated name).
fn field<'v, 'a>(g: &Granny<'_>, o: &'v Object<'a>, name: &[u8]) -> Option<&'v Value<'a>> {
    o.fields
        .iter()
        .rev()
        .find(|(t, _)| g.text_bytes(*t) == name)
        .map(|(_, v)| v)
}

fn object<'v, 'a>(v: &'v Value<'a>) -> Option<&'v Object<'a>> {
    match v {
        Value::Object(o) => Some(o),
        _ => None,
    }
}

fn list<'v, 'a>(v: &'v Value<'a>) -> &'v [Value<'a>] {
    match v {
        Value::List(l) => l,
        _ => &[],
    }
}

fn text(g: &Granny<'_>, v: Option<&Value<'_>>) -> Option<String> {
    match v {
        Some(Value::Text(t)) => Some(g.text_bytes(*t).iter().map(|&b| char::from(b)).collect()),
        _ => None,
    }
}

fn number(v: &Value<'_>) -> Option<f64> {
    match v {
        #[allow(clippy::cast_precision_loss, reason = "Python's float(int)")]
        Value::Scalar(Scalar::Int(i)) => Some(*i as f64),
        Value::Scalar(Scalar::Float(f)) => Some(*f),
        _ => None,
    }
}

/// `granny.animations(Granny(pc))[0]['Duration']`: a PC animation file's first animation's duration.
///
/// # Errors
/// A file that does not read, or no animation with a duration.
pub fn duration(pc: &[u8], what: &str) -> Result<f64, Bf1943Error> {
    let g = Granny::parse(pc).map_err(|e| gerr(what, e))?;
    let root = g.root(64).map_err(|e| gerr(what, e))?;
    object(&root)
        .and_then(|o| field(&g, o, b"Animations"))
        .map(list)
        .and_then(<[Value<'_>]>::first)
        .and_then(object)
        .and_then(|a| field(&g, a, b"Duration"))
        .and_then(number)
        .map_or_else(|| fail(format!("{what}: no animation duration")), Ok)
}

/// `[an['Duration'] for an in granny.animations(Granny(pc))]`: every animation's duration.
///
/// # Errors
/// A file that does not read, or an animation without a duration.
pub fn durations(pc: &[u8], what: &str) -> Result<Vec<f64>, Bf1943Error> {
    let g = Granny::parse(pc).map_err(|e| gerr(what, e))?;
    let root = g.root(64).map_err(|e| gerr(what, e))?;
    let anims = object(&root)
        .and_then(|o| field(&g, o, b"Animations"))
        .map_or(&[][..], list);
    anims
        .iter()
        .map(|a| {
            object(a)
                .and_then(|a| field(&g, a, b"Duration"))
                .and_then(number)
                .map_or_else(|| fail(format!("{what}: an animation without a duration")), Ok)
        })
        .collect()
}

/// `granny.shift(g, bone, rest, by, ramp)` on a PC animation: the bone's position track in every animation moved by
/// `by`, or so that its last key is at `rest`; the resource with its CRC recomputed (`g.to_bytes()`).
///
/// # Errors
/// A file that does not read, no such track, or a curve the plan does not take (the Python's reference raises).
#[allow(
    clippy::too_many_lines,
    reason = "granny.shift with shift_position and _apply, step for step"
)]
pub fn shift(
    data: &[u8],
    bone: &str,
    rest: Option<[f64; 3]>,
    by: Option<[f64; 3]>,
    ramp: bool,
    what: &str,
) -> Result<Vec<u8>, Bf1943Error> {
    let g = Granny::parse(data).map_err(|e| gerr(what, e))?;
    let root = g.root(64).map_err(|e| gerr(what, e))?;
    let mut out = data.to_vec();
    let mut found = false;
    let anims = object(&root)
        .and_then(|o| field(&g, o, b"Animations"))
        .map_or(&[][..], list);
    for an in anims.iter().filter_map(object) {
        for tg in field(&g, an, b"TrackGroups")
            .map_or(&[][..], list)
            .iter()
            .filter_map(object)
        {
            for t in field(&g, tg, b"TransformTracks")
                .map_or(&[][..], list)
                .iter()
                .filter_map(object)
            {
                if text(&g, field(&g, t, b"Name")).as_deref() != Some(bone) {
                    continue;
                }
                found = true;
                let cdv = field(&g, t, b"PositionCurve")
                    .and_then(object)
                    .and_then(|c| field(&g, c, b"CurveData"));
                let Some(cd) = cdv.and_then(object) else {
                    return fail(format!("{what}: {bone} has no position curve"));
                };
                let c = curve(&g, cdv)?;
                let keys = gedit::curve_keys(c.as_ref()).map_err(|e| gerr(what, e))?;
                let last = keys.last().map_or([0.0; 3], |k| {
                    [
                        k.1.first().copied().unwrap_or(0.0),
                        k.1.get(1).copied().unwrap_or(0.0),
                        k.1.get(2).copied().unwrap_or(0.0),
                    ]
                });
                let delta = match (rest, by) {
                    (Some(r), _) => [r[0] - last[0], r[1] - last[1], r[2] - last[2]],
                    (None, Some(b)) => b,
                    (None, None) => return fail(format!("{what}: shift without rest or by")),
                };
                if !delta.iter().any(|x| x.abs() > 1e-6) {
                    continue;
                }
                let Some(c) = c else {
                    return fail(format!("{what}: {bone}: no curve"));
                };
                let Some((puts, _)) = gedit::shift_plan(&c, delta, ramp) else {
                    return fail(format!("{what}: {bone}: the shift plan refuses this curve"));
                };
                apply_puts(&g, cd, &puts, &mut out, what)?;
            }
        }
    }
    if !found {
        return fail(format!("{what}: no track {bone}"));
    }
    let crc_from = usize::try_from(g.crc_from).unwrap_or(usize::MAX);
    gedit::with_crc(&out, g.gr2, crc_from, g.total as usize).map_or_else(|| fail(format!("{what}: the CRC")), Ok)
}

/// `_apply(g, curve, puts)`: a plan's puts written into `out` (the resource's bytes), each place found as the
/// reference finds it (`g.field`; `g.array_at` once per array).
fn apply_puts(
    g: &Granny<'_>,
    cd: &Object<'_>,
    puts: &[gedit::Put],
    out: &mut [u8],
    what: &str,
) -> Result<(), Bf1943Error> {
    let mut arrays: HashMap<&str, (u32, u64)> = HashMap::new();
    for p in puts {
        let (sec, base) = cd.at;
        let member = g
            .member_offset(cd.tref, p.name.as_bytes())
            .map_err(|e| gerr(what, e))?
            .map_or_else(|| fail(format!("{what}: no member {}", p.name)), Ok)?;
        let (sec, off) = match p.element {
            None => (sec, base + member),
            Some(el) => {
                let a = if let Some(a) = arrays.get(p.name) {
                    *a
                } else {
                    let Some(r) = g.ptr(sec, base + member + 4) else {
                        return fail(format!("{what}: {} has no elements", p.name));
                    };
                    let a = (r.0, u64::from(r.1));
                    arrays.insert(p.name, a);
                    a
                };
                (a.0, a.1 + el)
            }
        };
        let at = g.section_at.get(sec as usize).copied().unwrap_or(0) + off;
        let mut bytes = Vec::new();
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "struct.pack of the plan's values"
        )]
        for v in &p.values {
            match p.fmt {
                "<3f" | "<f" => bytes.extend_from_slice(&(*v as f32).to_le_bytes()),
                "<H" => bytes.extend_from_slice(&(*v as u16).to_le_bytes()),
                "<B" => bytes.push(*v as u8),
                f => return fail(format!("{what}: put format {f}")),
            }
        }
        let at = usize::try_from(at).unwrap_or(usize::MAX);
        let Some(w) = out.get_mut(at..at.saturating_add(bytes.len())) else {
            return fail(format!("{what}: a put past the end"));
        };
        w.copy_from_slice(&bytes);
    }
    Ok(())
}

/// The first animation's first `bone` track's orientation curve: its keys (`curve_keys`).
///
/// # Errors
/// A resource that does not read, no such track.
pub fn orientation_keys(data: &[u8], bone: &str, what: &str) -> Result<Vec<Key>, Bf1943Error> {
    let g = Granny::parse(data).map_err(|e| gerr(what, e))?;
    let root = g.root(64).map_err(|e| gerr(what, e))?;
    let Some(t) = first_track(&g, &root, bone) else {
        return fail(format!("{what}: no track {bone}"));
    };
    curve_of(&g, t, b"OrientationCurve", what)
}

fn first_track<'v, 'a>(g: &Granny<'_>, root: &'v Value<'a>, bone: &str) -> Option<&'v Object<'a>> {
    let an = object(root)
        .and_then(|o| field(g, o, b"Animations"))
        .map(list)
        .and_then(<[Value<'_>]>::first)
        .and_then(object)?;
    field(g, an, b"TrackGroups")
        .map_or(&[][..], list)
        .iter()
        .filter_map(object)
        .flat_map(|tg| {
            field(g, tg, b"TransformTracks")
                .map_or(&[][..], list)
                .iter()
                .filter_map(object)
        })
        .find(|t| text(g, field(g, t, b"Name")).as_deref() == Some(bone))
}

/// `granny.set_orientations(g, curve, quats)` on the first animation's first `bone` track's orientation curve (a
/// quantized one: one quaternion per key, the knots kept), then `g.to_bytes()` (the CRC recomputed).
///
/// # Errors
/// A resource that does not read, no such track, or a curve the plan does not take (the reference raises).
pub fn set_orientations(data: &[u8], bone: &str, quats: &[[f64; 4]], what: &str) -> Result<Vec<u8>, Bf1943Error> {
    let g = Granny::parse(data).map_err(|e| gerr(what, e))?;
    let root = g.root(64).map_err(|e| gerr(what, e))?;
    let Some(t) = first_track(&g, &root, bone) else {
        return fail(format!("{what}: no track {bone}"));
    };
    let cdv = field(&g, t, b"OrientationCurve")
        .and_then(object)
        .and_then(|c| field(&g, c, b"CurveData"));
    let Some(cd) = cdv.and_then(object) else {
        return fail(format!("{what}: {bone} has no orientation curve"));
    };
    let Some(c) = curve(&g, cdv)? else {
        return fail(format!("{what}: {bone}: no curve"));
    };
    let Some((puts, _)) = gedit::orientation_plan(&c, quats) else {
        return fail(format!(
            "{what}: curve format {}: writing orientations is not supported",
            String::from_utf8_lossy(&c.kind)
        ));
    };
    let mut out = data.to_vec();
    apply_puts(&g, cd, &puts, &mut out, what)?;
    let crc_from = usize::try_from(g.crc_from).unwrap_or(usize::MAX);
    gedit::with_crc(&out, g.gr2, crc_from, g.total as usize).map_or_else(|| fail(format!("{what}: the CRC")), Ok)
}

/// `items(v)` read as floats (ints converted), `None` for a value that is no list.
fn floats_of(v: Option<&Value<'_>>) -> Result<Option<Vec<f64>>, ()> {
    match v {
        None => Ok(None),
        #[allow(clippy::cast_precision_loss, reason = "Python's float(int)")]
        Some(Value::Ints(i)) => Ok(Some(i.iter().map(|&x| x as f64).collect())),
        Some(Value::Floats(f)) => Ok(Some(f.clone())),
        Some(Value::List(l)) => l.iter().map(number).collect::<Option<Vec<_>>>().map(Some).ok_or(()),
        Some(_) => Err(()),
    }
}

/// `items(v)` read as integers; a float among them gives `None` (PyO3 does not take a float as an int).
fn ints_of(v: Option<&Value<'_>>) -> Option<Vec<i64>> {
    match v? {
        Value::Ints(i) => Some(i.clone()),
        Value::List(l) => l
            .iter()
            .map(|x| match x {
                Value::Scalar(Scalar::Int(i)) => Some(*i),
                _ => None,
            })
            .collect(),
        _ => None,
    }
}

/// A `CurveData` variant as the Rust core's `curve_keys` takes it (`bc2-py`'s `curve(cd)`); `None` for no curve.
#[allow(clippy::many_single_char_names, reason = "the Python reference's names")]
fn curve(g: &Granny<'_>, v: Option<&Value<'_>>) -> Result<Option<Curve>, Bf1943Error> {
    let Some(o) = v.and_then(object) else { return Ok(None) };
    let bad = |what: &str| Bf1943Error::Pipeline(format!("a curve the reader cannot take ({what})"));
    let f = |n: &[u8]| floats_of(field(g, o, n)).map_err(|()| bad(&String::from_utf8_lossy(n)));
    let int = |n: &[u8]| -> Result<Option<i64>, Bf1943Error> {
        match field(g, o, n) {
            None => Ok(None),
            Some(Value::Scalar(Scalar::Int(i))) => Ok(Some(*i)),
            Some(_) => Err(bad(&String::from_utf8_lossy(n))),
        }
    };
    Ok(Some(Curve {
        kind: o.type_name.clone().unwrap_or_default(),
        controls: f(b"Controls")?,
        offsets: f(b"ControlOffsets")?,
        scales: f(b"ControlScales")?,
        knots_controls: ints_of(field(g, o, b"KnotsControls")),
        knots: f(b"Knots")?,
        trunc: int(b"OneOverKnotScaleTrunc")?,
        kc: f(b"KnotsControls")?,
        selectors: int(b"ScaleOffsetTableEntries")?,
        knot_scale: match field(g, o, b"OneOverKnotScale") {
            None => None,
            Some(v) => Some(number(v).ok_or_else(|| bad("OneOverKnotScale"))?),
        },
    }))
}

/// One transform track: its name, position keys and orientation keys.
pub struct TrackKeys {
    /// The bone's name.
    pub name: String,
    /// `curve_keys(PositionCurve.CurveData)`.
    pub position: Vec<Key>,
    /// `curve_keys(OrientationCurve.CurveData)`.
    pub orientation: Vec<Key>,
}

fn curve_of(g: &Granny<'_>, t: &Object<'_>, which: &[u8], what: &str) -> Result<Vec<Key>, Bf1943Error> {
    let cd = field(g, t, which)
        .and_then(object)
        .and_then(|c| field(g, c, b"CurveData"));
    let c = curve(g, cd)?;
    gedit::curve_keys(c.as_ref()).map_err(|e| gerr(what, e))
}

/// The transform tracks of an animation's animations (`all`) or of its first track group only, with their keys.
///
/// # Errors
/// A resource that does not read, or a curve that does not.
pub fn tracks(data: &[u8], what: &str, all: bool) -> Result<Vec<TrackKeys>, Bf1943Error> {
    let g = Granny::parse(data).map_err(|e| gerr(what, e))?;
    let root = g.root(64).map_err(|e| gerr(what, e))?;
    let anims = object(&root)
        .and_then(|o| field(&g, o, b"Animations"))
        .map_or(&[][..], list);
    let mut out = Vec::new();
    for (ai, an) in anims.iter().enumerate() {
        if !all && ai > 0 {
            break;
        }
        let Some(an) = object(an) else { continue };
        for (gi, tg) in field(&g, an, b"TrackGroups").map_or(&[][..], list).iter().enumerate() {
            if !all && gi > 0 {
                break;
            }
            let Some(tg) = object(tg) else { continue };
            for t in field(&g, tg, b"TransformTracks").map_or(&[][..], list) {
                let Some(t) = object(t) else { continue };
                let Some(name) = text(&g, field(&g, t, b"Name")) else {
                    return fail(format!("{what}: a track without a name"));
                };
                out.push(TrackKeys {
                    position: curve_of(&g, t, b"PositionCurve", what)?,
                    orientation: curve_of(&g, t, b"OrientationCurve", what)?,
                    name,
                });
            }
        }
    }
    Ok(out)
}

/// The transform track names of every animation and track group (`tracks` in `Importer.convert`).
fn track_names(data: &[u8], what: &str) -> Result<HashSet<String>, Bf1943Error> {
    let g = Granny::parse(data).map_err(|e| gerr(what, e))?;
    let root = g.root(64).map_err(|e| gerr(what, e))?;
    let mut out = HashSet::new();
    let anims = object(&root)
        .and_then(|o| field(&g, o, b"Animations"))
        .map_or(&[][..], list);
    for an in anims.iter().filter_map(object) {
        for tg in field(&g, an, b"TrackGroups")
            .map_or(&[][..], list)
            .iter()
            .filter_map(object)
        {
            for t in field(&g, tg, b"TransformTracks")
                .map_or(&[][..], list)
                .iter()
                .filter_map(object)
            {
                if let Some(n) = text(&g, field(&g, t, b"Name")) {
                    out.insert(n);
                }
            }
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------------ Importer.convert

/// `Importer.convert`'s record: the entry's type and what was done.
#[derive(Debug, Clone)]
pub struct Rec {
    /// `e['type']`.
    pub kind: String,
    /// `rec['done']`.
    pub done: String,
}

/// `Importer.convert(key, extra_tracks)`: the PC bytes of one BF1943 resource (an animation renumbered onto BFBC2's
/// soldier when every track is a soldier bone; a 3p undeploy with DICE's added tracks).
///
/// # Errors
/// A resource that does not read or convert.
pub fn convert(ctx: &Ctx<'_>, key: &str, extra_tracks: bool) -> Result<(Option<Vec<u8>>, Rec), Bf1943Error> {
    let Some(e) = ctx.src.entry(key) else {
        return fail(format!("{key}: not in the BF1943 source"));
    };
    let kind = e.kind.clone().unwrap_or_default();
    let name = e.name.clone();
    let b = ctx.src.data(key)?;
    let mut done;
    let out = match kind.as_str() {
        "GrannyAnimation" | "DeltaAnimation" => {
            let tracks = track_names(&b, &name)?;
            if !tracks.is_empty() && tracks.iter().all(|t| ctx.soldier_names.contains(t)) {
                let mut out =
                    x360_frostbite::granny::convert::to_pc(&b, Some(&ctx.soldier_map)).map_err(|e| gerr(&name, e))?;
                done = "animation to PC; table renumbered onto BFBC2's soldier".to_owned();
                if extra_tracks
                    && kind == "GrannyAnimation"
                    && let Some((o, note)) = undeploy_tracks(ctx, key, &out)?
                {
                    out = o;
                    done.push_str("; ");
                    done.push_str(&note);
                }
                Some(out)
            } else {
                done = "animation to PC; bone indices kept (not a soldier animation)".to_owned();
                Some(
                    x360_frostbite::granny::convert::to_pc(&b, None::<&HashMap<u32, u32>>)
                        .map_err(|e| gerr(&name, e))?,
                )
            }
        }
        "AimAnimation" => {
            let map = |i: u8| ctx.soldier_map.get(&u32::from(i)).and_then(|&v| u8::try_from(v).ok());
            done = "aim animation to PC; bone table renumbered onto BFBC2's soldier".to_owned();
            Some(x360_frostbite::aimanim::to_pc(&b, Some(&map)).map_err(|e| gerr(&name, e))?)
        }
        "GrannyModel" => {
            done = "skeleton to PC".to_owned();
            Some(x360_frostbite::granny::convert::to_pc(&b, None::<&HashMap<u32, u32>>).map_err(|e| gerr(&name, e))?)
        }
        _ => {
            done = format!("not converted: {kind}");
            None
        }
    };
    Ok((out, Rec { kind, done }))
}

/// `Importer.undeploy_tracks(key, out)`: a converted 3p undeploy with the tracks DICE adds (the bones its weapon's
/// same-stance deploy animates and it does not, held at the deploy's last frame; a weapon part the deploy parks
/// [`PARKED`] or more from the weapon's `HandsIkPose` takes that pose), the curve formats DICE's own Garand undeploy's.
/// `None`: not an undeploy, no deploy, or nothing to add.
#[allow(clippy::many_single_char_names, reason = "the Python reference's names")]
fn undeploy_tracks(ctx: &Ctx<'_>, key: &str, out: &[u8]) -> Result<Option<(Vec<u8>, String)>, Bf1943Error> {
    let Some(m) = UNDEPLOY.as_ref().and_then(|r| r.captures(key)) else {
        return Ok(None);
    };
    let (Some(whole), Some(stance)) = (m.get(0), m.get(1)) else {
        return Ok(None);
    };
    let base = key.get(..whole.start()).unwrap_or("");
    let dep = format!("{base}/3p/{}deploy.res", stance.as_str());
    if !ctx.src.has(&dep) {
        return Ok(None);
    }
    let have: HashSet<String> = tracks(out, key, false)?.into_iter().map(|t| t.name).collect();
    let first = |k: &str| -> Result<HashMap<String, TrackKeys>, Bf1943Error> {
        let (Some(d), _) = convert(ctx, k, false)? else {
            return fail(format!("{k}: not converted"));
        };
        Ok(tracks(&d, k, false)?.into_iter().map(|t| (t.name.clone(), t)).collect())
    };
    let dtr = first(&dep)?;
    let ik_key = format!("{base}/3p/handsikpose.res");
    let ik = if ctx.src.has(&ik_key) {
        first(&ik_key)?
    } else {
        HashMap::new()
    };
    let last = |k: &[Key]| k.last().map(|x| x.1.clone());
    let mut names: Vec<&String> = dtr.keys().filter(|n| !have.contains(*n)).collect();
    names.sort();
    let mut add = Vec::new();
    for name in names {
        let Some(t) = dtr.get(name) else { continue };
        let (mut pos, mut ori) = (last(&t.position), last(&t.orientation));
        if name.starts_with("jntWpn")
            && let Some(it) = ik.get(name)
        {
            let (ip, io) = (last(&it.position), last(&it.orientation));
            let zero = vec![0.0; 3];
            let a = pos.as_ref().filter(|v| !v.is_empty()).unwrap_or(&zero);
            let b = ip.as_ref().filter(|v| !v.is_empty()).unwrap_or(&zero);
            let d = py_sum(a.iter().zip(b).map(|(x, y)| (x - y).powf(std::hint::black_box(2.0))))
                .powf(std::hint::black_box(0.5));
            if d >= PARKED {
                pos = ip;
                ori = io;
            }
        }
        #[allow(clippy::cast_possible_truncation, reason = "the binding's f32 of each value")]
        let spec = |v: Option<Vec<f64>>| match v {
            Some(v) if !v.is_empty() => Spec::Constant(v.into_iter().map(|x| x as f32).collect()),
            _ => Spec::Identity,
        };
        add.push(Track {
            name: name
                .chars()
                .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
                .collect(),
            orientation: spec(ori),
            position: spec(pos),
        });
    }
    if add.is_empty() {
        return Ok(None);
    }
    let donor = ctx.stock(TRACK_FORMATS)?;
    let Some(o) = gedit::add_tracks(out, &add, &donor) else {
        return fail(format!("{key}: add_tracks refused (the reference would run)"));
    };
    let note = format!(
        "{} tracks added from {} (the bones its deploy animates, held at its last frame)",
        add.len(),
        dep.rsplit('/').next().unwrap_or("")
    );
    Ok(Some((o, note)))
}

/// `sum(xs)` of floats as CPython 3.12+ adds them (Neumaier's compensation).
fn py_sum(xs: impl Iterator<Item = f64>) -> f64 {
    let mut it = xs;
    let Some(first) = it.next() else { return 0.0 };
    let mut s = 0.0 + first;
    let mut c = 0.0f64;
    for x in it {
        let t = s + x;
        if s.abs() >= x.abs() {
            c += (s - t) + x;
        } else {
            c += (x - t) + s;
        }
        s = t;
    }
    if c != 0.0 && c.is_finite() {
        s += c;
    }
    s
}

// ------------------------------------------------------------------------------------------------ weapons.edit

static PARTITION: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"<partition guid="([^"]+)""#).ok());
static INSTANCE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"<instance guid="([^"]+)""#).ok());
static NAME_FIELD: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"<field name="Name">([^<]+)</field>"#).ok());
static PRIMARY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"primaryInstance="([^"]+)""#).ok());
static ANIM_KIND: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"type="Animation\.(\w+)""#).ok());

/// `dbx.to_xml(data)`.
///
/// # Errors
/// A partition that does not read.
pub fn xml(data: &[u8], what: &str) -> Result<String, Bf1943Error> {
    dbx::to_xml(data).map_err(|e| gerr(what, e))
}

fn cap1(re: &LazyLock<Option<Regex>>, x: &str, what: &str) -> Result<String, Bf1943Error> {
    re.as_ref()
        .and_then(|r| r.captures(x))
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_owned())
        .map_or_else(
            || fail(format!("{what}: no match for {:?}", re.as_ref().map(Regex::as_str))),
            Ok,
        )
}

/// DbxEdit's `edit` over `data` with `commands` (`replace=`, `partguid=` only): the edited bytes. A replace that
/// finds nothing stops the edit (DbxEdit's exit code 1).
///
/// # Errors
/// A partition DbxEdit does not read, a command it refuses, or a replace that finds nothing.
pub fn dbxedit_run(data: &[u8], commands: &[String], what: &str) -> Result<Vec<u8>, Bf1943Error> {
    dbxedit_run_with(data, commands, &[], what)
}

/// DbxEdit's `edit` with `replace=`, `partguid=`, `setfield=` and `copyfield=` (its source by the path the command
/// names, from `sources`); a command that finds nothing stops the edit (exit code 1).
///
/// # Errors
/// A partition DbxEdit does not read, a command it refuses or that finds nothing.
pub fn dbxedit_run_with(
    data: &[u8],
    commands: &[String],
    sources: &[(&str, &[u8])],
    what: &str,
) -> Result<Vec<u8>, Bf1943Error> {
    let mut f = dbxedit::read(data).map_err(|e| gerr(what, format!("{e:?}")))?;
    for c in commands {
        let c = c.trim();
        if let Some(rest) = c.strip_prefix("replace=") {
            let mut p = rest.split('|');
            let (Some(from), Some(to)) = (p.next(), p.next()) else {
                return fail(format!("{what}: {c}: IndexOutOfRangeException"));
            };
            if editor::replace(&mut f, from, to) == 0 {
                return fail(format!("{what}: not found: {from}"));
            }
        } else if let Some(g) = c.strip_prefix("partguid=") {
            editor::set_partition_guid(&mut f, g).map_err(|e| gerr(what, format!("{e:?}")))?;
        } else if let Some(rest) = c.strip_prefix("setfield=") {
            let p: Vec<&str> = rest.splitn(3, '|').collect();
            let [guid, field, value] = p.as_slice() else {
                return fail(format!("{what}: {c}: IndexOutOfRangeException"));
            };
            if !editor::set_field(&mut f, guid, field, value).map_err(|e| gerr(what, format!("{e:?}")))? {
                return fail(format!("{what}: setfield: no settable field {field} in {guid}"));
            }
        } else if let Some(rest) = c.strip_prefix("set=") {
            let mut p = rest.split('|');
            let (Some(name), Some(text)) = (p.next(), p.next()) else {
                return fail(format!("{what}: {c}: IndexOutOfRangeException"));
            };
            let v = match text {
                "true" => 1,
                "false" => 0,
                _ => text.parse::<u8>().map_err(|_| gerr(what, format!("{c}: not a byte")))?,
            };
            if editor::set_byte(&mut f, name, v).map_err(|e| gerr(what, format!("{e:?}")))? == 0 {
                return fail(format!("{what}: no bool/byte field {name}"));
            }
        } else if let Some(rest) = c.strip_prefix("copyfield=") {
            let p: Vec<&str> = rest.split('|').collect();
            let [path, sg, field, guid, ..] = p.as_slice() else {
                return fail(format!("{what}: {c}: IndexOutOfRangeException"));
            };
            let Some((_, src)) = sources.iter().find(|(n, _)| n == path) else {
                return fail(format!("{what}: copyfield: no source {path}"));
            };
            let src = dbxedit::read(src).map_err(|e| gerr(path, format!("{e:?}")))?;
            if !editor::copy_field(&mut f, &src, sg, field, guid).map_err(|e| gerr(what, format!("{e:?}")))? {
                return fail(format!("{what}: copyfield {field}: NOT FOUND"));
            }
        } else {
            return fail(format!("{what}: unknown command {c}"));
        }
    }
    dbxedit::serialize(&f).map_err(|e| gerr(what, format!("{e:?}")))
}

/// A partition reader: the game copy (`ix.read`), or `scopes.Ported` over it.
pub type Read<'r> = dyn Fn(&str) -> Result<Vec<u8>, Bf1943Error> + 'r;

/// `weapons.edit(ix, src_name, new_name, cmds, work, out)`: the stock partition `src_name` as `new_name` (its guids
/// new, its own name replaced), then `cmds`; written into `out` as `<new_name>.dbx` and returned.
///
/// # Errors
/// The stock partition missing, or DbxEdit refusing.
pub fn edit(
    ctx: &Ctx<'_>,
    src_name: &str,
    new_name: &str,
    cmds: &[String],
    out: &mut Out,
) -> Result<Vec<u8>, Bf1943Error> {
    edit_with(&|n| ctx.stock(n), src_name, new_name, cmds, &[], out)
}

/// [`edit`] over any reader (`weapons.edit(P, ...)` with `scopes.Ported`), `copyfield=` sources by path.
///
/// # Errors
/// The partition missing, or DbxEdit refusing.
pub fn edit_with(
    read: &Read<'_>,
    src_name: &str,
    new_name: &str,
    cmds: &[String],
    sources: &[(&str, &[u8])],
    out: &mut Out,
) -> Result<Vec<u8>, Bf1943Error> {
    let data = read(&format!("{src_name}.dbx"))?;
    let x = xml(&data, src_name)?;
    let part = cap1(&PARTITION, &x, src_name)?;
    let own = NAME_FIELD.as_ref().and_then(|r| {
        r.captures_iter(&x)
            .filter_map(|c| c.get(1))
            .map(|m| m.as_str())
            .find(|s| s.to_lowercase() == src_name.to_lowercase())
    });
    let mut head = vec![format!("partguid={}", ww2_guid(new_name, &part))];
    if let Some(own) = own {
        head.push(format!("replace={own}|{new_name}"));
    }
    if let Some(r) = INSTANCE.as_ref() {
        for c in r.captures_iter(&x) {
            let Some(g) = c.get(1).map(|m| m.as_str()) else {
                continue;
            };
            let new = ww2_guid(new_name, g);
            for (a, b) in [(g.to_owned(), new.clone()), (g.to_lowercase(), new.to_lowercase())] {
                if x.contains(&format!("\"{a}\"")) {
                    head.push(format!("replace={a}|{b}"));
                }
            }
        }
    }
    head.extend(cmds.iter().cloned());
    let d = dbxedit_run_with(&data, &head, sources, new_name)?;
    out.write(&format!("{new_name}.dbx"), d.clone());
    Ok(d)
}

/// `primary(P, name)` over any reader.
///
/// # Errors
/// The partition missing.
pub fn primary_with(read: &Read<'_>, name: &str) -> Result<String, Bf1943Error> {
    cap1(&PRIMARY, &xml(&read(&format!("{name}.dbx"))?, name)?, name)
}

/// `animswap.ref(ix, name, new)`: a partition's reference text, stock or its clone under `new`.
///
/// # Errors
/// The stock partition missing.
pub fn reference(ctx: &Ctx<'_>, name: &str, new: Option<&str>) -> Result<String, Bf1943Error> {
    reference_with(&|n| ctx.stock(n), name, new)
}

/// `animswap.ref(P, name, new)` over any reader.
///
/// # Errors
/// The partition missing.
pub fn reference_with(read: &Read<'_>, name: &str, new: Option<&str>) -> Result<String, Bf1943Error> {
    let g = primary_with(read, name)?;
    Ok(match new {
        None => format!("{}/{}", name.to_lowercase(), g.to_lowercase()),
        Some(n) => format!("{}/{}", n.to_lowercase(), ww2_guid(n, &g).to_lowercase()),
    })
}

/// `re.search(r'type="Animation\.(\w+)"', x).group(1)`: an animation partition's kind.
///
/// # Errors
/// No match.
pub fn anim_kind(x: &str, what: &str) -> Result<String, Bf1943Error> {
    cap1(&ANIM_KIND, x, what)
}

// ------------------------------------------------------------------------------------------------ animswap

/// `animswap.convert(ix, imp, out, pairs, edit, work)`: each BF1943 animation's PC resource and its partition
/// (cloned from the stock animation whose place it takes) written into `out`; the swaps `[(stock reference, new
/// reference)]` in the pairs' order.
///
/// # Errors
/// An animation that is not renumbered onto the soldier, or a delta in place of a full animation (or the reverse).
pub fn convert_pairs(
    ctx: &Ctx<'_>,
    out: &mut Out,
    pairs: &[(String, String)],
) -> Result<Vec<(String, String)>, Bf1943Error> {
    let mut done: HashMap<String, String> = HashMap::new();
    let mut swaps: Vec<(String, String)> = Vec::new();
    for (stock, new) in pairs {
        if !done.contains_key(new) {
            let (data, rec) = convert(ctx, &format!("{new}.res").to_lowercase(), true)?;
            let Some(data) = data.filter(|_| rec.done.contains("renumbered")) else {
                return fail(format!("{new}: {}", rec.done));
            };
            out.write(&format!("{new}.res"), data);
            let x = xml(&edit(ctx, stock, new, &[], out)?, new)?;
            let kind = cap1(&ANIM_KIND, &x, new)?;
            if (kind == "DeltaAnimationAsset") != (rec.kind == "DeltaAnimation") {
                return fail(format!("{new}: a {} in place of a {kind}", rec.kind));
            }
            done.insert(new.clone(), reference(ctx, stock, Some(new))?);
            let tail: Vec<&str> = stock.rsplitn(3, '/').collect();
            out.say(format!(
                "  {new}: {}, in place of {}/{}",
                rec.kind,
                tail.get(1).unwrap_or(&""),
                tail.first().unwrap_or(&"")
            ));
        }
        let k = reference(ctx, stock, None)?;
        let v = done.get(new).cloned().unwrap_or_default();
        if let Some(slot) = swaps.iter_mut().find(|(a, _)| *a == k) {
            slot.1 = v;
        } else {
            swaps.push((k, v));
        }
    }
    Ok(swaps)
}

/// `animswap.clone_trees(ix, out, trees, swaps, edit, work)`: each stock tree cloned with the swaps that are its own,
/// its compiled .res copied (its hands IK targets baked from the new pose); `[(stock tree reference, new tree
/// reference)]`.
///
/// # Errors
/// A stock animation left in a tree, or the hands IK records not found once each.
pub fn clone_trees(
    ctx: &Ctx<'_>,
    out: &mut Out,
    trees: &[(String, String)],
    swaps: &[(String, String)],
) -> Result<Vec<(String, String)>, Bf1943Error> {
    let mut refs = Vec::new();
    for (stock, new) in trees {
        let x = xml(&ctx.stock(&format!("{stock}.dbx"))?, stock)?;
        let mine: Vec<&(String, String)> = swaps.iter().filter(|(k, _)| x.contains(k.as_str())).collect();
        let cmds: Vec<String> = mine.iter().map(|(k, v)| format!("replace={k}|{v}")).collect();
        let y = xml(&edit(ctx, stock, new, &cmds, out)?, new)?;
        let left: Vec<&String> = mine
            .iter()
            .filter(|(k, _)| y.contains(k.as_str()))
            .map(|(k, _)| k)
            .collect();
        if !left.is_empty() || !mine.iter().all(|(_, v)| y.contains(v.as_str())) {
            return fail(format!("{new}: stock animations left {left:?}"));
        }
        let mut stock_res = ctx.stock(&format!("{stock}.res"))?;
        let ik: Vec<&&(String, String)> = mine
            .iter()
            .filter(|(k, _)| {
                let parts: Vec<&str> = k.rsplitn(3, '/').collect();
                parts.get(1).is_some_and(|p| p.ends_with("handsikpose"))
            })
            .collect();
        let mut note = String::new();
        if let Some((k, v)) = ik.first().map(|p| (&p.0, &p.1)) {
            let new_ik_name = format!("{}.res", v.rsplit_once('/').map_or(v.as_str(), |x| x.0));
            let Some(new_ik) = out.get(&new_ik_name).cloned() else {
                return fail(format!("{new}: no {new_ik_name} written"));
            };
            let stock_ik = ctx.stock(&format!("{}.res", k.rsplit_once('/').map_or(k.as_str(), |x| x.0)))?;
            let (r, n) = bake_hands_ik(ctx, &stock_res, &stock_ik, &new_ik)?;
            stock_res = r;
            note = format!("; its baked hand IK targets ({n}) the new hands IK pose's");
        }
        out.write(&format!("{new}.res"), stock_res);
        refs.push((reference(ctx, stock, None)?, reference(ctx, stock, Some(new))?));
        out.say(format!(
            "  {new}: {} animations swapped; compiled tree copied{note}",
            mine.len()
        ));
    }
    Ok(refs)
}

// ------------------------------------------------------------------------------------------------ the hands IK bake

/// A 3 x 3 matrix, rows.
pub type M3 = [[f64; 3]; 3];
/// A 3-vector.
pub type V3 = [f64; 3];

/// `weapon_preview._quat(q)`: the rotation matrix of a quaternion (x, y, z, w), made unit length first.
#[allow(clippy::many_single_char_names, reason = "the Python reference's names")]
#[must_use]
pub fn quat_matrix(q: &[f64]) -> M3 {
    let n = py_dot_norm(q);
    let g = |i: usize| q.get(i).copied().unwrap_or(0.0) / n;
    let (x, y, z, w) = (g(0), g(1), g(2), g(3));
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

/// `np.linalg.norm(q)` of a short vector: `sqrt(dot(q, q))`, the dot as `OpenBLAS` `ddot` (an FMA chain from
/// `q0 * q0`).
#[must_use]
pub fn py_dot_norm(q: &[f64]) -> f64 {
    ddot(q, q).sqrt()
}

/// `a @ b` of 3 x 3 matrices as `OpenBLAS` `dgemm` computes it on the oracle machine (`NumPy` 2.5, `OpenBLAS` 0.3.34),
/// either operand transposed or not: `fma(a2, b2, fma(a1, b1, a0 * b0))`.
#[allow(clippy::indexing_slicing, reason = "fixed 3x3 arrays, indices below 3")]
#[must_use]
pub fn mm(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| a[i][2].mul_add(b[2][j], a[i][1].mul_add(b[1][j], a[i][0] * b[0][j])))
    })
}

/// `a @ v` as `OpenBLAS` `dgemv` computes it (`a` row-major, not transposed): `fma(a2, v2, fma(a0, v0, a1 * v1))`.
#[allow(clippy::indexing_slicing, reason = "fixed 3x3 arrays, indices below 3")]
#[must_use]
pub fn mv(a: &M3, v: &V3) -> V3 {
    std::array::from_fn(|i| a[i][2].mul_add(v[2], a[i][0].mul_add(v[0], a[i][1] * v[1])))
}

/// `a.T @ v` as `OpenBLAS` `dgemv` computes it for a transposed matrix: `fma(a2, v2, fma(a1, v1, a0 * v0))` down
/// each column of `a`.
#[allow(clippy::indexing_slicing, reason = "fixed 3x3 arrays, indices below 3")]
#[must_use]
pub fn tmv(a: &M3, v: &V3) -> V3 {
    std::array::from_fn(|j| a[2][j].mul_add(v[2], a[1][j].mul_add(v[1], a[0][j] * v[0])))
}

/// `a.T`.
#[must_use]
pub fn tr(a: &M3) -> M3 {
    [
        [a[0][0], a[1][0], a[2][0]],
        [a[0][1], a[1][1], a[2][1]],
        [a[0][2], a[1][2], a[2][2]],
    ]
}

/// The soldier skeleton (`weapon_preview.Skeleton`): each bone's name, rest position and orientation, parent, and
/// its inverse world transform (4 x 4, rows; the translation in the last row).
pub struct Skeleton {
    names: Vec<String>,
    rest: Vec<(V3, Vec<f64>, i64)>,
    inv: Vec<[[f64; 4]; 4]>,
}

fn flat_floats(v: Option<&Value<'_>>, out: &mut Vec<f64>) {
    match v {
        Some(Value::List(l)) => {
            for x in l {
                flat_floats(Some(x), out);
            }
        }
        Some(Value::Floats(f)) => out.extend_from_slice(f),
        #[allow(clippy::cast_precision_loss, reason = "Python's float(int)")]
        Some(Value::Ints(i)) => out.extend(i.iter().map(|&x| x as f64)),
        Some(x) => out.extend(number(x)),
        None => {}
    }
}

impl Skeleton {
    /// The skeleton of a skeleton resource (`ske01`).
    ///
    /// # Errors
    /// A resource that does not read, or no skeleton in it.
    #[allow(clippy::many_single_char_names, reason = "the Python reference's names")]
    pub fn of(ske: &[u8]) -> Result<Self, Bf1943Error> {
        let g = Granny::parse(ske).map_err(|e| gerr("ske01", e))?;
        let root = g.root(64).map_err(|e| gerr("ske01", e))?;
        let sk = object(&root)
            .and_then(|o| field(&g, o, b"Skeletons"))
            .map(list)
            .and_then(|l| l.first())
            .and_then(object);
        let Some(sk) = sk else {
            return fail("ske01: no skeleton");
        };
        let (mut names, mut rest, mut inv) = (Vec::new(), Vec::new(), Vec::new());
        for b in field(&g, sk, b"Bones").map_or(&[][..], list).iter().filter_map(object) {
            let name = text(&g, field(&g, b, b"Name")).unwrap_or_default();
            let Some(Value::Transform(_, v)) = field(&g, b, b"Transform") else {
                return fail(format!("ske01: bone {name} without a transform"));
            };
            let p = [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])];
            let o = vec![f64::from(v[3]), f64::from(v[4]), f64::from(v[5]), f64::from(v[6])];
            let par = match field(&g, b, b"ParentIndex") {
                Some(Value::Scalar(Scalar::Int(i))) => *i,
                _ => -1,
            };
            let mut iw = Vec::new();
            flat_floats(field(&g, b, b"InverseWorldTransform"), &mut iw);
            if iw.len() != 16 {
                return fail(format!("ske01: bone {name}: {} inverse world values", iw.len()));
            }
            inv.push(std::array::from_fn(|r| {
                std::array::from_fn(|c| iw.get(4 * r + c).copied().unwrap_or(0.0))
            }));
            names.push(name);
            rest.push((p, o, par));
        }
        Ok(Self { names, rest, inv })
    }

    /// Bone `i`'s name (`Bones[i]['Name']`), if there is one.
    #[must_use]
    pub fn name(&self, i: usize) -> Option<&str> {
        self.names.get(i).map(String::as_str)
    }

    /// The number of bones.
    #[must_use]
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// Whether the skeleton has no bones.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Bone `i`'s rest transform (`Transform`: position, orientation x, y, z, w) and parent.
    #[must_use]
    pub fn rest(&self, i: usize) -> Option<(V3, &[f64], i64)> {
        self.rest.get(i).map(|(p, o, par)| (*p, o.as_slice(), *par))
    }

    /// Bone `i`'s parent (`ParentIndex`; -1 for none or no such bone).
    #[must_use]
    pub fn parent(&self, i: usize) -> i64 {
        self.rest.get(i).map_or(-1, |r| r.2)
    }

    /// Bone `i`'s inverse world transform (rows; the translation in the last row), if there is one.
    #[must_use]
    pub fn inverse_world(&self, i: usize) -> Option<[[f64; 4]; 4]> {
        self.inv.get(i).copied()
    }

    /// `index(name)`.
    ///
    /// # Errors
    /// No such bone.
    pub fn index(&self, name: &str) -> Result<usize, Bf1943Error> {
        self.names
            .iter()
            .position(|n| n == name)
            .map_or_else(|| fail(format!("ske01: no bone {name}")), Ok)
    }

    /// `pose(tracks, t)`: each bone's world (R, T).
    #[allow(clippy::many_single_char_names, reason = "the Python reference's names")]
    #[must_use]
    pub fn pose(&self, tracks: &HashMap<String, (Vec<Key>, Vec<Key>)>, t: f64) -> Vec<(M3, V3)> {
        let mut out: Vec<(M3, V3)> = Vec::with_capacity(self.rest.len());
        for (name, (p0, o0, par)) in self.names.iter().zip(&self.rest) {
            let mut p = *p0;
            let mut o = o0.clone();
            if let Some((pk, ok)) = tracks.get(name) {
                if !pk.is_empty() {
                    let s = gedit::sample(pk, t, &p);
                    p = [
                        s.first().copied().unwrap_or(0.0),
                        s.get(1).copied().unwrap_or(0.0),
                        s.get(2).copied().unwrap_or(0.0),
                    ];
                }
                if !ok.is_empty() {
                    o = gedit::sample(ok, t, &o);
                }
            }
            let r = quat_matrix(&o);
            let parent = usize::try_from(*par).ok().and_then(|i| out.get(i)).copied();
            match parent {
                None => out.push((r, p)),
                Some((pr, pt)) => {
                    let q = mv(&pr, &p);
                    out.push((mm(&pr, &r), [q[0] + pt[0], q[1] + pt[1], q[2] + pt[2]]));
                }
            }
        }
        out
    }
}

impl Skeleton {
    /// `skin(world, bone)`: the 3 x 4 rows taking bind (model) space to the posed world for one bone, as (the 3 x 3
    /// part `r @ iw[:3, :3].T`, the column `r @ iw[3, :3] + t`).
    #[must_use]
    pub fn skin(&self, world: &[(M3, V3)], bone: usize) -> (M3, V3) {
        let iw = self.inv.get(bone).copied().unwrap_or_default();
        let (r, t) = world.get(bone).copied().unwrap_or_default();
        let a: M3 = [
            [iw[0][0], iw[1][0], iw[2][0]],
            [iw[0][1], iw[1][1], iw[2][1]],
            [iw[0][2], iw[1][2], iw[2][2]],
        ];
        let a = mm(&r, &a);
        let row = mv(&r, &[iw[3][0], iw[3][1], iw[3][2]]);
        (a, [row[0] + t[0], row[1] + t[1], row[2] + t[2]])
    }
}

/// The hands' transforms relative to the gun bone (`jntWpn_1`) at the pose's first frame: (R, t) per hand.
fn hands(sk: &Skeleton, data: &[u8]) -> Result<[(M3, V3); 2], Bf1943Error> {
    let tr_: HashMap<String, (Vec<Key>, Vec<Key>)> = tracks(data, "hands ik pose", true)?
        .into_iter()
        .map(|t| (t.name, (t.position, t.orientation)))
        .collect();
    let w = sk.pose(&tr_, 0.0);
    let get = |n: &str| -> Result<(M3, V3), Bf1943Error> {
        let i = sk.index(n)?;
        w.get(i).copied().map_or_else(|| fail(format!("ske01: bone {n}")), Ok)
    };
    let (gr, gt) = get("jntWpn_1")?;
    let grt = tr(&gr);
    let one = |h: &str| -> Result<(M3, V3), Bf1943Error> {
        let (r, t) = get(h)?;
        Ok((mm(&grt, &r), tmv(&gr, &[t[0] - gt[0], t[1] - gt[1], t[2] - gt[2]])))
    };
    Ok([one("LeftHand")?, one("RightHand")?])
}

/// `np.allclose(a, b, atol)` (rtol 1e-5).
fn allclose(a: &[f64], b: &[f64], atol: f64) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= atol + 1e-5 * y.abs())
}

fn le_f32(b: &[u8], at: usize) -> Option<f64> {
    b.get(at..at + 4)
        .and_then(|s| s.try_into().ok())
        .map(|a: [u8; 4]| f64::from(f32::from_le_bytes(a)))
}

/// `animswap.bake_hands_ik(ix, res, stock_ik, new_ik)`: a compiled tree with its hand IK targets taken from another
/// hands IK pose. DICE's compiler bakes each hand's transform relative to the gun bone into the .res: a 4 x 4 record
/// (the hand's axes as rows, then its position), then the hand's index (0 left, 1 right), found by the stock pose's
/// values. Returns the new bytes and the records rewritten.
///
/// # Errors
/// A hand's record found other than once.
#[allow(clippy::many_single_char_names, reason = "the Python reference's names")]
pub fn bake_hands_ik(
    ctx: &Ctx<'_>,
    res: &[u8],
    stock_ik: &[u8],
    new_ik: &[u8],
) -> Result<(Vec<u8>, usize), Bf1943Error> {
    let sk = Skeleton::of(&ctx.stock(super::SOLDIER)?)?;
    let old = hands(&sk, stock_ik)?;
    let new = hands(&sk, new_ik)?;
    let nfl = res.len() / 4;
    let fl: Vec<f64> = (0..nfl).filter_map(|i| le_f32(res, i * 4)).collect();
    let mut out = res.to_vec();
    let mut n = 0;
    for (idx, h) in ["LeftHand", "RightHand"].iter().enumerate() {
        let (r0, t0) = old.get(idx).copied().unwrap_or_default();
        let r0t = tr(&r0);
        let mut at = Vec::new();
        for i in 12..nfl.saturating_sub(2) {
            if !allclose(fl.get(i..i + 3).unwrap_or(&[]), &t0, 2e-4) {
                continue;
            }
            let base = i * 4 - 48;
            let rec: Vec<f64> = (0..12).filter_map(|k| le_f32(res, base + 4 * k)).collect();
            let rot: Vec<f64> = (0..3)
                .flat_map(|r| rec.get(r * 4..r * 4 + 3).unwrap_or(&[]).to_vec())
                .collect();
            let want: Vec<f64> = r0t.iter().flatten().copied().collect();
            if !allclose(&rot, &want, 2e-3) {
                continue;
            }
            let word = res
                .get(i * 4 + 16..i * 4 + 20)
                .and_then(|s| s.try_into().ok())
                .map(u32::from_le_bytes);
            if word == u32::try_from(idx).ok() {
                at.push(base);
            }
        }
        if at.len() != 1 {
            return fail(format!("hands IK: {} baked records of the {h} in the tree", at.len()));
        }
        let (r, t) = new.get(idx).copied().unwrap_or_default();
        let rt = tr(&r);
        let a = at.first().copied().unwrap_or(0);
        #[allow(clippy::cast_possible_truncation, reason = "struct.pack('<f', x)")]
        for (row, vals) in rt.iter().enumerate() {
            for (c, v) in vals.iter().enumerate() {
                let o = a + 16 * row + 4 * c;
                if let Some(s) = out.get_mut(o..o + 4) {
                    s.copy_from_slice(&(*v as f32).to_le_bytes());
                }
            }
        }
        #[allow(clippy::cast_possible_truncation, reason = "struct.pack('<f', x)")]
        for (c, v) in t.iter().enumerate() {
            let o = a + 48 + 4 * c;
            if let Some(s) = out.get_mut(o..o + 4) {
                s.copy_from_slice(&(*v as f32).to_le_bytes());
            }
        }
        n += 1;
    }
    Ok((out, n))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: M3 = [[0.1, -0.7, 0.3], [1.3, 0.2, -0.9], [0.05, 0.77, 0.4]];
    const BM: M3 = [[0.9, 0.11, -0.2], [0.33, -1.4, 0.6], [0.7, 0.25, 1.1]];
    const V: V3 = [0.31, -0.62, 0.93];

    #[test]
    fn products_pinned_to_numpy() {
        // NumPy 2.5.4 / OpenBLAS 0.3.34 on the oracle machine: `a @ b`, `a @ v`, `a.T @ v`
        let mm_bits: [u64; 9] = [
            0x3fb1_a9fb_e76c_8b43,
            0x3ff1_0e56_0418_9374,
            0xbfbc_28f5_c28f_5c24,
            0x3fe3_645a_1cac_0833,
            0xbfd7_2b02_0c49_ba5e,
            0xbff2_147a_e147_ae15,
            0x3fe2_87fc_b923_a29d,
            0xbfef_1eb8_51eb_851f,
            0x3fec_8b43_9581_0626,
        ];
        let got: Vec<u64> = mm(&A, &BM).iter().flatten().map(|v| v.to_bits()).collect();
        assert_eq!(got, mm_bits);
        let v_bits: [u64; 3] = [0x3fe7_ced9_1687_2b02, 0xbfe1_db22_d0e5_6042, 0xbfb7_03af_b7e9_0ff5];
        assert_eq!(mv(&A, &V).map(f64::to_bits), v_bits);
        let t_bits: [u64; 3] = [0xbfe7_4fdf_3b64_5a1d, 0x3fd8_01a3_6e2e_b1c5, 0x3ff0_5e35_3f7c_ed92];
        assert_eq!(tmv(&A, &V).map(f64::to_bits), t_bits);
    }

    #[test]
    fn quat_matrix_pinned_to_numpy() {
        // `weapon_preview._quat([0.3, -0.5, 0.7, 0.41])`; `np.linalg.norm` is `ddot`
        let q = [0.3, -0.5, 0.7, 0.41];
        assert_eq!(py_dot_norm(&q).to_bits(), 0x3fef_f836_c223_e2ab);
        let bits: [u64; 9] = [
            0xbfde_e67a_c13c_d028,
            0xbfec_0570_020d_493a,
            0x3f84_84dc_4574_eea0,
            0x3fd1_91c3_01df_52d1,
            0xbfc4_c33c_f78f_c2d8,
            0xbfee_5462_6377_3db0,
            0x3fea_9c4d_aa13_a59c,
            0xbfdd_1c7e_e8f1_191d,
            0x3fd4_65ab_ec67_84ae,
        ];
        let got: Vec<u64> = quat_matrix(&q).iter().flatten().map(|v| v.to_bits()).collect();
        assert_eq!(got, bits);
    }
}
