//! Project OPFOR's `weapons.py`, step for step: the WW2 rifles' weapon partitions - the M1 Garand and Type 5 with
//! bayonets, scoped and with their rifle grenades, the Type 5 under its own name, the hand grenades and the stock /
//! Vietnam weapons the WW2 kits carry under WW2 names, and the finite-ammo copies of the campaign's Japanese firings
//! (the `weapons` root). The partition edits (`edit`, `named`, `zoom_like`, `check`) are shared with `scopes.py`'s
//! iron-sight weapons ([`super::scopes`]).
//!
//! Every partition is a stock one cloned by DbxEdit under a new name with new guids (`weapons.edit`), then edited:
//! DbxEdit commands, an XML edit re-imported like the partition itself (`zoom_like`: the zoom's nested structs), or
//! 4-byte numbers set in place (`set_whole`).

#![allow(
    clippy::many_single_char_names,
    reason = "the Python reference's names (d donor XML, x the partition's, n / k counts), kept for review against it"
)]

use std::collections::HashMap;

use regex::{Captures, Regex};
use x360_frostbite::dbx;
use x360_frostbite::dbxedit;

use super::anims::{self, Read, edit_with, primary_with, reference_with, xml};
use super::tree;
use super::{Ctx, Out, fail, ww2_guid};
use crate::Bf1943Error;

/// The stock Garand's partition as `copyfield=` names it (the Python's `work/M1Garand.dbx`).
const GARAND_PATH: &str = "M1Garand.dbx";
/// `attachments.BEACH`.
pub const BEACH: &str = "Objects/Weapons/Handheld/Beach";
const VN: &str = "Objects/Weapons/Handheld/Vietnam";
/// `GARAND`: the stock Garand's weapon (`scopes.py`'s zoom donor for the iron-sight rifles).
pub const GARAND_WEAPON: &str = "objects/weapons/handheld/beach/m1garand/m1garand";
const STOCK_GRENADE: &str = "objects/weapons/projectiles/handgrenade/handgrenade_mesh";
const SCOPE_MESH: &str = "objects/weapons/handheld/scope/scope_mesh/362e1873-9ce0-11db-a0ec-c8be9f4fc557";
/// The scoped Garand / Type 5's zoom donor: the ported K98 (`bf1943_weapons`).
const SCOPE_DONOR: &str = "objects/weapons/handheld/beach/k98/k98";
const SCOPED_FOV: &str = "20";
const H: &str = "animations/weapons/handheld";
const SCOPE_RES: &str = "objects/weapons/handheld/us_sni_m24/us_sni_m24_animtree_1p";
const SCOPE_IK: &str = "animations/weapons/handheld/us_sni_m24/1p/handsikpose";
/// The compiled trees' slot durations (seconds, float).
const DURATIONS: (usize, usize) = (0x5100, 0x5810);
const PLAIN_ZOOM: [(&str, &str); 4] = [
    ("RecoilMultiplier", "1"),
    ("RecoilFovMultiplier", "1"),
    ("SwayPitchMultiplier", "0"),
    ("SwayYawMultiplier", "0"),
];
const IRON_CROSSHAIR: [&str; 6] = [
    "CrosshairTypeId",
    "CrosshairOpacityMax",
    "CrosshairOpacityModifier",
    "CrosshairScaleMax",
    "CrosshairScaleMin",
    "HideCrosshairWhenAimOnFriend",
];
const CARRIED_AMMO: [&str; 3] = ["NumberOfMagazines", "AmmoPickupMinAmount", "AmmoPickupMaxAmount"];
const HE: &str = "objects/weapons/handheld/ul_rgl_hk416/ul_rgl_hk416_firing";
const SMOKE: &str = "objects/weapons/handheld/ul_rgl_hk416/ul_smk_hk416_firing";

fn perr(s: impl Into<String>) -> Bf1943Error {
    Bf1943Error::Pipeline(s.into())
}

fn re(p: &str) -> Result<Regex, Bf1943Error> {
    Regex::new(p).map_err(|e| perr(format!("regex {p}: {e}")))
}

/// `at.search(p, x).group(1)`.
fn search1(p: &str, x: &str, what: &str) -> Result<String, Bf1943Error> {
    re(p)?
        .captures(x)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_owned())
        .map_or_else(|| fail(format!("{what}: no match for {p}")), Ok)
}

/// `re.findall(p, x)` of a one-group pattern.
fn findall1(p: &str, x: &str) -> Result<Vec<String>, Bf1943Error> {
    Ok(re(p)?
        .captures_iter(x)
        .filter_map(|c| c.get(1).map(|m| m.as_str().to_owned()))
        .collect())
}

/// `re.subn(p, lambda m: m.group(1) + v + '<', x)` for a `(<field name="f">)[^<]*<` pattern: the text and the count.
fn subn_value(p: &str, x: &str, v: &str) -> Result<(String, usize), Bf1943Error> {
    let r = re(p)?;
    let n = r.find_iter(x).count();
    let y = r
        .replace_all(x, |c: &Captures<'_>| format!("{}{v}<", &c[1]))
        .into_owned();
    Ok((y, n))
}

/// `re.subn(p, literal, x)`.
fn subn_literal(p: &str, x: &str, to: &str) -> Result<(String, usize), Bf1943Error> {
    let r = re(p)?;
    let n = r.find_iter(x).count();
    Ok((r.replace_all(x, regex::NoExpand(to)).into_owned(), n))
}

/// `instances(x)`: `[(guid, type, body)]` of a partition's XML, in order.
#[must_use]
pub fn instances(x: &str) -> Vec<(String, String, String)> {
    static R: std::sync::LazyLock<Option<Regex>> = std::sync::LazyLock::new(|| {
        Regex::new(r#"(?s)<instance guid="([^"]+)" type="([^"]+)"[^>]*>(.*?)</instance>"#).ok()
    });
    R.as_ref().map_or_else(Vec::new, |r| {
        r.captures_iter(x)
            .map(|c| (c[1].to_owned(), c[2].to_owned(), c[3].to_owned()))
            .collect()
    })
}

/// The first instance guid whose type ends with `kind` (`re.findall(r'<instance guid="([^"]+)" type="([^"]+)"')`).
fn instance_of(x: &str, kind: &str, what: &str) -> Result<String, Bf1943Error> {
    let r = re(r#"<instance guid="([^"]+)" type="([^"]+)""#)?;
    r.captures_iter(x)
        .find(|c| c[2].ends_with(kind))
        .map(|c| c[1].to_owned())
        .map_or_else(|| fail(format!("{what}: StopIteration (no {kind})")), Ok)
}

/// `named(ix, src_name, new_name, name)`: the DbxEdit command naming the weapon (its `SoldierWeaponData`'s Name).
///
/// # Errors
/// The partition missing, or no weapon data in it.
pub fn named(read: &Read<'_>, src_name: &str, new_name: &str, name: &str) -> Result<String, Bf1943Error> {
    let x = xml(&read(&format!("{src_name}.dbx"))?, src_name)?;
    let data = instances(&x)
        .into_iter()
        .find(|(_, t, _)| t.ends_with("SoldierWeaponData"))
        .map(|(g, _, _)| g)
        .map_or_else(|| fail(format!("{src_name}: StopIteration (no SoldierWeaponData)")), Ok)?;
    Ok(format!("setfield={}|Name|{name}", ww2_guid(new_name, &data)))
}

/// `check(path, name, want_refs, bone)`: the weapon's name, the references it must hold and its projectile bone.
///
/// # Errors
/// The check failed (the Python's `SystemExit`).
pub fn check(
    data: &[u8],
    what: &str,
    name: &str,
    want_refs: &[String],
    bone: Option<&str>,
    out: &mut Out,
) -> Result<(), Bf1943Error> {
    let x = xml(data, what)?;
    let names = findall1(r#"(?s)SoldierWeaponData.*?<field name="Name">([^<]*)<"#, &x)?;
    let refs: std::collections::HashSet<String> = findall1(r#"ref="([^"]+)""#, &x)?.into_iter().collect();
    let missing: Vec<&String> = want_refs.iter().filter(|r| !refs.contains(*r)).collect();
    let bones = findall1(r#"name="ProjectileBoneName">([^<]*)<"#, &x)?;
    let ok = names == [name] && missing.is_empty() && bone.is_none_or(|b| bones == [b]);
    out.say(format!(
        "  {what}: name {names:?}, refs ok {}{}{}",
        missing.is_empty(),
        bone.map_or(String::new(), |_| format!(", projectile bone {bones:?}")),
        if ok { "" } else { "   <-- CHECK FAILED" }
    ));
    if !ok {
        return fail(format!("{what}: {missing:?}"));
    }
    Ok(())
}

/// DbxEdit's `xml` of a partition as Python's text-mode read gives it back (`\r\n` and lone `\r` as `\n`).
///
/// # Errors
/// A partition DbxEdit's export refuses.
pub fn dbxedit_xml(data: &[u8], what: &str) -> Result<String, Bf1943Error> {
    let x = dbxedit::convert(data).map_err(|e| perr(format!("{what}: {}", e.message)))?;
    Ok(x.replace("\r\n", "\n").replace('\r', "\n"))
}

/// DbxEdit's `import <xml> <out> --like <like>`: the XML as a partition, typed like `like`. Any value typed by guess
/// fails, as DbxEdit's exit code 3 does.
///
/// # Errors
/// The import refused, or a value typed by guess.
pub fn import_like(x: &str, like: &[u8], what: &str) -> Result<Vec<u8>, Bf1943Error> {
    let reference = dbxedit::read(like).map_err(|e| perr(format!("{what}: {}", e.message)))?;
    let (f, rep) = dbxedit::import(|| Ok(x.to_owned()), what, Some(&reference), &[])
        .map_err(|e| perr(format!("{what}: import failed: {}", e.message)))?;
    if !rep.guesses.is_empty() {
        return fail(format!("{what}: {} value(s) typed by guess", rep.guesses.len()));
    }
    dbxedit::serialize(&f).map_err(|e| perr(format!("{what}: {}", e.message)))
}

/// The `PLAIN_ZOOM` substitution: in each `ZoomLevelData` instance, its first `<field name="f">` before the instance
/// ends gets `v` (`(<instance guid="[^"]+" type="GameSharedResources\.ZoomLevelData">(?:(?!</instance>).)*?<field
/// name="f">)[^<]*<`, DOTALL, left to right without overlaps). Returns the text and the count.
fn plain_zoom_sub(x: &str, f: &str, v: &str) -> Result<(String, usize), Bf1943Error> {
    let opener = re(r#"<instance guid="[^"]+" type="GameSharedResources\.ZoomLevelData">"#)?;
    let want = format!("<field name=\"{f}\">");
    let mut out = String::with_capacity(x.len());
    let (mut pos, mut copied, mut n) = (0usize, 0usize, 0usize);
    while let Some(m) = opener.find_at(x, pos) {
        let after = &x[m.end()..];
        let field = after.find(&want);
        let close = after.find("</instance>");
        let Some(fi) = field.filter(|fi| close.is_none_or(|c| *fi <= c)) else {
            pos = m.start() + 1;
            continue;
        };
        let vstart = m.end() + fi + want.len();
        let Some(lt) = x[vstart..].find('<') else {
            pos = m.start() + 1;
            continue;
        };
        out.push_str(&x[copied..vstart]);
        out.push_str(v);
        out.push('<');
        copied = vstart + lt + 1;
        pos = copied;
        n += 1;
    }
    out.push_str(&x[copied..]);
    Ok((out, n))
}

/// `zoom_like(path, ix, donor, fov)`: the weapon partition `data` with the donor weapon's zoom - its zoom mesh, the
/// zoomed render field of view, its crosshair, a scope's sniper camera / class / head aiming, its zoom levels'
/// settings level by level (`fov`: the last level's field of view), a scope's levels without the sniper multipliers
/// (`PLAIN_ZOOM`), no field of view from a specialisation. An XML edit of DbxEdit's XML, imported like the partition.
///
/// # Errors
/// A field not found as often as the Python wants it, or the import refused.
#[allow(clippy::too_many_lines, reason = "weapons.zoom_like, step for step")]
pub fn zoom_like(
    data: &[u8],
    read: &Read<'_>,
    donor: &str,
    fov: Option<&str>,
    what: &str,
) -> Result<Vec<u8>, Bf1943Error> {
    let d = xml(&read(&format!("{donor}.dbx"))?, donor)?;
    let mut x = dbxedit_xml(data, what)?;
    let val = |y: &str, f: &str| search1(&format!(r#"<field name="{f}">([^<]*)<"#), y, what);
    let mesh = search1(r#"ref="([^"]+)" name="MeshZoom1p""#, &d, donor)?;
    let (y, mut n) = subn_literal(
        r#"ref="[^"]+" name="MeshZoom1p""#,
        &x,
        &format!(r#"ref="{mesh}" name="MeshZoom1p""#),
    )?;
    x = y;
    for f in ["ZoomMeshTransitionFactor", "ZoomRenderFov"] {
        let (y, k) = subn_value(&format!(r#"(<field name="{f}">)[^<]*<"#), &x, &val(&d, f)?)?;
        x = y;
        n += k;
    }
    if n != 3 {
        return fail(format!("{what}: {n} of the 3 zoom fields found"));
    }
    for f in IRON_CROSSHAIR {
        let (y, k) = subn_value(&format!(r#"(<field name="{f}">)[^<]*<"#), &x, &val(&d, f)?)?;
        x = y;
        if k != 1 {
            return fail(format!("{what}: crosshair field {f} found {k} times"));
        }
    }
    if mesh != "null" {
        let cam = search1(r#"<field ref="([^"]+)" name="FirstPersonCamera""#, &d, donor)?;
        let (y, k) = subn_literal(
            r#"<field ref="[^"]+" name="FirstPersonCamera""#,
            &x,
            &format!(r#"<field ref="{cam}" name="FirstPersonCamera""#),
        )?;
        x = y;
        let theirs = findall1(r#"<field name="WeaponClass">([^<]*)<"#, &d)?;
        let r = re(r#"(<field name="WeaponClass">)[^<]*<"#)?;
        let k2 = r.find_iter(&x).count();
        if k2 > theirs.len() {
            return fail(format!(
                "{what}: StopIteration ({k2} weapon classes, the donor's {})",
                theirs.len()
            ));
        }
        let mut it = theirs.iter();
        x = r
            .replace_all(&x, |c: &Captures<'_>| {
                format!("{}{}<", &c[1], it.next().map_or("", String::as_str))
            })
            .into_owned();
        let (y, k3) = subn_value(
            r#"(<field name="AlwaysAimHead">)[^<]*<"#,
            &x,
            &val(&d, "AlwaysAimHead")?,
        )?;
        x = y;
        let (y, k4) = subn_value(r#"(<field name="ZoomType">)[^<]*<"#, &x, &val(&d, "ZoomType")?)?;
        x = y;
        if (k, k2, k3, k4) != (1, theirs.len(), 1, 1) {
            return fail(format!(
                "{what}: sniper zoom fields found {k} / {k2} / {k3} / {k4} times"
            ));
        }
    }
    let levels = |y: &str| -> Result<Vec<String>, Bf1943Error> {
        let arr = search1(r#"(?s)<array name="ZoomLevels">(.*?)</array>"#, y, what)?;
        Ok(findall1(r#"<item ref="([0-9a-fA-F-]{36})" />"#, &arr)?
            .into_iter()
            .map(|g| g.to_uppercase())
            .collect())
    };
    let (mine, theirs) = (levels(&x)?, levels(&d)?);
    if mine.len() != theirs.len() {
        return fail(format!("{what}: {} zoom levels, {donor}: {}", mine.len(), theirs.len()));
    }
    let mut di: HashMap<String, String> = HashMap::new();
    for (g, _, b) in instances(&d) {
        di.insert(g, b);
    }
    let field_re = re(r#"<field name="(\w+)">([^<]*)</field>"#)?;
    for (i, (a, b)) in mine.iter().zip(&theirs).enumerate() {
        let r = re(&format!(
            r#"(?s)<instance guid="{}"[^>]*>.*?</instance>"#,
            regex::escape(a)
        ))?;
        let Some(m) = r.find(&x) else {
            return fail(format!("{what}: no zoom level {a}"));
        };
        let (start, end) = (m.start(), m.end());
        let mut body = m.as_str().to_owned();
        let Some(dbody) = di.get(b) else {
            return fail(format!("{what}: KeyError {b}"));
        };
        for c in field_re.captures_iter(dbody) {
            let f = &c[1];
            let v = if f == "FieldOfView" && i == mine.len() - 1 {
                fov.unwrap_or(&c[2])
            } else {
                &c[2]
            };
            body = subn_value(&format!(r#"(<field name="{f}">)[^<]*<"#), &body, v)?.0;
        }
        x = format!("{}{body}{}", &x[..start], &x[end..]);
    }
    if mesh != "null" {
        for (f, v) in PLAIN_ZOOM {
            let (y, k) = plain_zoom_sub(&x, f, v)?;
            x = y;
            if k != mine.len() {
                return fail(format!("{what}: {f} found in {k} of {} zoom levels", mine.len()));
            }
        }
    }
    x = subn_literal(
        r#"<field name="UseFovSpecialisation">true<"#,
        &x,
        r#"<field name="UseFovSpecialisation">false<"#,
    )?
    .0;
    import_like(&x, data, what)
}

/// `set_whole(path, values)`: 4-byte whole-number fields set in place, each found exactly once.
///
/// # Errors
/// A field not one 4-byte number, or not found exactly once.
pub fn set_whole(data: &[u8], values: &[(&str, i32)], what: &str) -> Result<Vec<u8>, Bf1943Error> {
    fn at<'e>(e: &'e mut dbx::Element, path: &[usize]) -> Option<&'e mut dbx::Element> {
        let mut e = e;
        for &i in path {
            e = match &mut e.body {
                dbx::Body::Container(c) => c.get_mut(i)?,
                _ => return None,
            };
        }
        Some(e)
    }
    fn walk(
        f: &mut dbx::DbxFile,
        root: usize,
        path: &mut Vec<usize>,
        values: &[(&str, i32)],
        seen: &mut HashMap<String, usize>,
        what: &str,
    ) -> Result<(), Bf1943Error> {
        let (name, n) = {
            let Some(e) = f.roots.get_mut(root).and_then(|r| at(r, path)) else {
                return Ok(());
            };
            let numbers = matches!(e.body, dbx::Body::Numbers(_));
            let n = e.children().len();
            let e = e.clone();
            (f.attr(&e, "name").filter(|_| numbers).map(str::to_owned), n)
        };
        if let Some(name) = name
            && let Some(&(_, v)) = values.iter().find(|(k, _)| *k == name)
        {
            let Some(e) = f.roots.get_mut(root).and_then(|r| at(r, path)) else {
                return Ok(());
            };
            let dbx::Body::Numbers(raw) = &mut e.body else {
                return Ok(());
            };
            let ok = dbx::edit::numbers_of(raw).is_some_and(|(s, vals)| s == 4 && vals.len() == 1);
            if !ok {
                return fail(format!("{what}: {name} is not one 4-byte number"));
            }
            let head = raw.len() - 4;
            raw.truncate(head);
            raw.extend_from_slice(&v.to_be_bytes());
            *seen.entry(name).or_default() += 1;
        }
        for i in 0..n {
            path.push(i);
            walk(f, root, path, values, seen, what)?;
            path.pop();
        }
        Ok(())
    }
    let mut f = tree::parse(data, what)?;
    let mut seen = HashMap::new();
    for r in 0..f.roots.len() {
        walk(&mut f, r, &mut Vec::new(), values, &mut seen, what)?;
    }
    if values.iter().any(|(k, _)| seen.get(*k) != Some(&1)) {
        return fail(format!("{what}: fields found {seen:?}"));
    }
    tree::write(&f, what)
}

/// `primary(ix, name)` over the game copy.
fn primary(ctx: &Ctx<'_>, name: &str) -> Result<String, Bf1943Error> {
    primary_with(&|n| ctx.stock(n), name)
}

/// `mesh_ref(ix, stock_rel, new_rel)`: a mesh asset's reference, stock or the `attachments.py` copy under `new_rel`.
fn mesh_ref(ctx: &Ctx<'_>, stock_rel: &str, new_rel: Option<&str>) -> Result<String, Bf1943Error> {
    let stock = format!("{BEACH}/{stock_rel}");
    let g = primary(ctx, &stock)?;
    Ok(match new_rel {
        None => format!("{}/{}", stock.to_lowercase(), g.to_lowercase()),
        Some(n) => {
            let new = format!("{BEACH}/{n}");
            format!("{}/{}", new.to_lowercase(), ww2_guid(&new, &g).to_lowercase())
        }
    })
}

/// `finite_firing(ix, key, work)`: a firing copied with its counterpart's carried ammo; (the command pointing a
/// weapon at it, its reference).
fn finite_firing(ctx: &Ctx<'_>, key: &str, out: &mut Out) -> Result<(String, String), Bf1943Error> {
    let (stock, like, new) = match key {
        "type5" => (
            format!("{BEACH}/Jap_Type5/Type5_Firing"),
            format!("{BEACH}/M1Garand/M1Garand_Firing"),
            format!("{BEACH}/Jap_Type5/Type5_Firing_WW2"),
        ),
        "nambu100" => (
            format!("{BEACH}/Nambu100/Nambu100_Firing"),
            format!("{BEACH}/Thompson/Thompson_Firing"),
            format!("{BEACH}/Nambu100/Nambu100_Firing_WW2"),
        ),
        _ => (
            format!("{BEACH}/Jap_Type97_Gren/Jap_Type97_Gren_Firing"),
            format!("{BEACH}/US_Pineapple_Gren/US_Pineapple_Gren_Firing"),
            format!("{BEACH}/Jap_Type97_Gren/Jap_Type97_Gren_Firing_WW2"),
        ),
    };
    let fields = |x: &str| -> Result<HashMap<String, String>, Bf1943Error> {
        let r = re(r#"<field name="(\w+)">([^<]*)</field>"#)?;
        Ok(r.captures_iter(x).map(|c| (c[1].to_owned(), c[2].to_owned())).collect())
    };
    let want = fields(&xml(&ctx.stock(&format!("{like}.dbx"))?, &like)?)?;
    let mut vals = Vec::new();
    for f in CARRIED_AMMO {
        let v: i32 = want
            .get(f)
            .and_then(|s| s.trim().parse().ok())
            .map_or_else(|| fail(format!("{like}: no whole {f}")), Ok)?;
        if !(0..999).contains(&v) {
            return fail(format!("{like}: not finite carried ammo"));
        }
        vals.push((f, v));
    }
    let p = edit_with(&|n| ctx.stock(n), &stock, &new, &[], &[], out)?;
    let p = set_whole(&p, &vals, &new)?;
    out.write(&format!("{new}.dbx"), p.clone());
    let got = fields(&xml(&p, &new)?)?;
    if CARRIED_AMMO.iter().any(|f| got.get(*f) != want.get(*f)) {
        return fail(format!("{new}: carried ammo not as wanted"));
    }
    out.say(format!(
        "  {new}.dbx: {} a magazine, {} magazines (as {})",
        got.get("MagazineCapacity").map_or("", String::as_str),
        got.get("NumberOfMagazines").map_or("", String::as_str),
        like.rsplit('/').next().unwrap_or("")
    ));
    let g = primary(ctx, &stock)?;
    let old = format!("{}/{}", stock.to_lowercase(), g.to_lowercase());
    let r = format!("{}/{}", new.to_lowercase(), ww2_guid(&new, &g).to_lowercase());
    Ok((format!("replace={old}|{r}"), r))
}

/// The scoped trees: (the rifle's 1p tree, the new tree, its zoomed slots -> the M24's scope animations).
fn scope_zoom(tree: &str) -> Option<(String, Vec<(String, String)>)> {
    let p = |a: &str, b: &str| (format!("{H}/{a}"), format!("{H}/{b}"));
    if tree == format!("{BEACH}/M1Garand/M1Garand_AnimTree1p") {
        return Some((
            format!("{BEACH}/M1Garand_Scoped/M1Garand_Scoped_AnimTree1p"),
            vec![
                p("m1garand/1p/1p_zoomfire", "scope/1p/1p_zoomfire"),
                p("m1garand/1p/1p_zoomidle1", "scope/1p/1p_zoomidle1"),
                p("m1garand/1p/1p_zoominout", "us_sni_m24/1p/1p_zoominout"),
                p("us_rif_xm8/1p/1p_zoomidle1delta", "scope/1p/1p_zoomidle1delta"),
                p("us_rif_xm8/1p/1p_zoomwalkdelta", "scope/1p/1p_zoomwalkdelta"),
            ],
        ));
    }
    if tree == format!("{BEACH}/Jap_Type5/Jap_Type5_AnimTree1p") {
        return Some((
            format!("{BEACH}/Jap_Type5_Scoped/Jap_Type5_Scoped_AnimTree1p"),
            vec![
                p("beach/jap_type5/1p/1p_zoomfire", "scope/1p/1p_zoomfire"),
                p("beach/jap_type5/1p/1p_zoomidle1", "scope/1p/1p_zoomidle1"),
                p("beach/jap_type5/1p/1p_zoomidle1delta", "scope/1p/1p_zoomidle1delta"),
                p("beach/jap_type5/1p/1p_zoominout", "us_sni_m24/1p/1p_zoominout"),
                p("us_rif_xm8/1p/1p_zoomwalkdelta", "scope/1p/1p_zoomwalkdelta"),
            ],
        ));
    }
    None
}

/// `scope_tree(ix, tree, work)`: the scoped version of a rifle's 1p tree; the replace command for the weapon.
fn scope_tree(ctx: &Ctx<'_>, tree: &str, out: &mut Out) -> Result<String, Bf1943Error> {
    let Some((new_tree, pairs)) = scope_zoom(tree) else {
        return fail(format!("{tree}: KeyError"));
    };
    let read = |n: &str| ctx.stock(n);
    let mut swaps: Vec<(String, String)> = Vec::new();
    for (k, v) in &pairs {
        let (rk, rv) = (reference_with(&read, k, None)?, reference_with(&read, v, None)?);
        match swaps.iter_mut().find(|(a, _)| *a == rk) {
            Some(s) => s.1 = rv,
            None => swaps.push((rk, rv)),
        }
    }
    for (k, v) in &swaps {
        let kind = |r: &str| -> Result<String, Bf1943Error> {
            let n = r.rsplit_once('/').map_or(r, |x| x.0);
            anims::anim_kind(&xml(&ctx.stock(&format!("{n}.dbx"))?, n)?, n)
        };
        let (a, b) = (kind(k)?, kind(v)?);
        if a != b {
            return fail(format!("{new_tree}: a {b} in place of a {a} ({k})"));
        }
    }
    let cmds: Vec<String> = swaps.iter().map(|(k, v)| format!("replace={k}|{v}")).collect();
    let x = xml(&edit_with(&read, tree, &new_tree, &cmds, &[], out)?, &new_tree)?;
    if swaps.iter().any(|(k, _)| x.contains(k.as_str())) || !swaps.iter().all(|(_, v)| x.contains(v.as_str())) {
        return fail(format!("{new_tree}: zoom animations not swapped"));
    }
    let zoom: Vec<String> = pairs.iter().map(|(_, v)| v.clone()).collect();
    let res = scoped_res(ctx, &tree.to_lowercase(), &x, &zoom)?;
    out.write(&format!("{new_tree}.res"), res);
    Ok(format!(
        "replace={}|{}",
        reference_with(&read, tree, None)?,
        reference_with(&read, tree, Some(&new_tree))?
    ))
}

fn le_u32(b: &[u8], at: usize) -> Result<u32, Bf1943Error> {
    b.get(at..at + 4)
        .and_then(|s| s.try_into().ok())
        .map(u32::from_le_bytes)
        .map_or_else(|| fail(format!("a compiled tree short of {at:#x}")), Ok)
}

/// `scoped_res(ix, tree, tree_xml, zoom_anims)`: the compiled tree built on the M24's, the slots' durations put back
/// to the rifle's except the zoom slots, its hands IK targets baked from the rifle's pose.
fn scoped_res(ctx: &Ctx<'_>, tree: &str, tree_xml: &str, zoom_anims: &[String]) -> Result<Vec<u8>, Bf1943Error> {
    let base = ctx.stock(&format!("{SCOPE_RES}.res"))?;
    let own = ctx.stock(&format!("{tree}.res"))?;
    if base.len() != own.len() {
        return fail(format!(
            "{tree}: compiled tree {} bytes, the M24's {}: not the same layout",
            own.len(),
            base.len()
        ));
    }
    let mut keep = std::collections::HashSet::new();
    for a in zoom_anims {
        for d in anims::durations(&ctx.stock(&format!("{a}.res"))?, a)? {
            #[allow(clippy::cast_possible_truncation, reason = "struct.pack('<f', x)")]
            keep.insert((d as f32).to_bits());
        }
    }
    let mut out = base.clone();
    let shift = le_u32(&base, 4)?.wrapping_sub(le_u32(&own, 4)?);
    for o in (DURATIONS.0..DURATIONS.1).step_by(4) {
        let (b, w) = (le_u32(&base, o)?, le_u32(&own, o)?);
        if b != w
            && b.wrapping_sub(w) != shift
            && !keep.contains(&b)
            && let Some(s) = out.get_mut(o..o + 4)
        {
            s.copy_from_slice(&w.to_le_bytes());
        }
    }
    let ik = search1(r#"(?i)ref="(animations/[^"]*/handsikpose)/[^"]+""#, tree_xml, tree)?;
    let (res, _) = anims::bake_hands_ik(
        ctx,
        &out,
        &ctx.stock(&format!("{SCOPE_IK}.res"))?,
        &ctx.stock(&format!("{ik}.res"))?,
    )?;
    Ok(res)
}

/// `NAMES[key]`.
fn display(key: &str) -> &'static str {
    match key {
        "garand" => "Garand",
        "type5" => "Type5",
        "m7" => "M7 Rifle Grenade",
        "type5_rgl" => "Type5 Rifle Grenade",
        "m1c" => "M1C",
        "type5_scoped" => "Type5_Scoped",
        "garand_bayonet" => "Garand_Bayonet",
        "type5_bayonet" => "Type5_Bayonet",
        "mk2" => "Mk2 Grenade",
        "type97" => "Type97 Grenade",
        "us_m9a1" => "M9A1 Rifle Grenade",
        "us_m22" => "M22 Rifle Grenade",
        "jp_type2" => "Type2 Rifle Grenade",
        _ => "Type94 Rifle Grenade",
    }
}

/// `WW2_COPIES`: key -> (stock partition, the copy, its weapon name).
#[allow(clippy::too_many_lines, reason = "the Python's table, one row per copy")]
fn ww2_copies() -> Vec<(&'static str, String, String, &'static str)> {
    let b = |s: &str| format!("{BEACH}/{s}");
    let v = |s: &str| format!("{VN}/{s}");
    vec![
        (
            "garand",
            b("M1Garand/M1Garand"),
            b("M1Garand/M1Garand_WW2"),
            "WW2 Garand",
        ),
        (
            "thompson",
            b("Thompson/Thompson"),
            b("Thompson/Thompson_WW2"),
            "WW2 Thompson",
        ),
        ("m1911", b("M1911A1/M1911A1"), b("M1911A1/M1911A1_WW2"), "WW2 M1911"),
        (
            "m2",
            v("NAM_Flamethrower_M1/NAM_Flamethower_M1"),
            v("NAM_Flamethrower_M1/NAM_Flamethower_M1_WW2"),
            "WW2 M2",
        ),
        (
            "ppsh",
            v("NAM_smg_PPSH/NAM_smg_PPSH"),
            v("NAM_smg_PPSH/NAM_smg_PPSH_WW2"),
            "WW2 PPSh",
        ),
        (
            "tt33",
            v("NAM_hg_TT33/NAM_hg_TT33"),
            v("NAM_hg_TT33/NAM_hg_TT33_WW2"),
            "WW2 TT-33",
        ),
        (
            "tnt",
            v("NAM_Gadget_TNT/NAM_Gadget_TNT"),
            v("NAM_Gadget_TNT/NAM_Gadget_TNT_WW2"),
            "WW2 TNT",
        ),
        (
            "ammobox",
            v("NAM_Gadget_Ammobox/NAM_Gadget_Ammobox"),
            v("NAM_Gadget_Ammobox/NAM_Gadget_Ammobox_WW2"),
            "WW2 Ammo Box",
        ),
        (
            "at_mine",
            v("NAM_AT_Mine/NAM_AT_Mine"),
            v("NAM_AT_Mine/NAM_AT_Mine_WW2"),
            "WW2 AT Mine",
        ),
        (
            "blowtorch",
            v("NAM_Gadget_Wrench/NAM_Gadget_Wrench"),
            v("NAM_Gadget_Wrench/NAM_Gadget_Wrench_WW2"),
            "WW2 Blowtorch",
        ),
        (
            "syringe",
            v("NAM_Gadget_Defib/NAM_Gadget_Defib"),
            v("NAM_Gadget_Defib/NAM_Gadget_Defib_WW2"),
            "WW2 Syringe",
        ),
        (
            "medkit",
            v("NAM_Gadget_Medkit/NAM_Gadget_Medkit"),
            v("NAM_Gadget_Medkit/NAM_Gadget_Medkit_WW2"),
            "WW2 Medic Kit",
        ),
        (
            "mortar",
            v("NAM_Gadget_Mortar/NAM_Gadget_Mortar"),
            v("NAM_Gadget_Mortar/NAM_Gadget_Mortar_WW2"),
            "WW2 Mortar Strike",
        ),
        (
            "kabar",
            v("NAM_Knife_US/NAM_Knife_US"),
            v("NAM_Knife_US/NAM_Knife_US_WW2"),
            "WW2 Ka-Bar",
        ),
        (
            "nambu100",
            b("Nambu100/Nambu100"),
            b("Nambu100/Nambu100_WW2"),
            "WW2 Nambu100",
        ),
        (
            "nambu14",
            b("Jap_Nambu_Pistol/Nambu_Pistol"),
            b("Jap_Nambu_Pistol/Nambu_Pistol_WW2"),
            "WW2 Nambu14",
        ),
        (
            "shingunto",
            b("Jap_Shingunto_Knife/Jap_Shingunto_Knife"),
            b("Jap_Shingunto_Knife/Jap_Shingunto_Knife_WW2"),
            "WW2 Shin Gunto",
        ),
        ("type4", b("M18/M18_jap"), b("M18/M18_jap_WW2"), "WW2 Type4"),
    ]
}

/// `COPY_EXTRA['shingunto']`: the Shin Gunto draws `shingunto.py`'s repainted mesh copy.
const SHINGUNTO_MESH: &str = "replace=objects/weapons/handheld/beach/jap_shingunto_knife/jap_shingunto_knife_mesh/26aabf1b-69e2-11dd-9dd8-e766cb9fb330|objects/weapons/handheld/beach/jap_shingunto_knife/jap_shingunto_knife_ww2_mesh/9c7699c2-5ef7-56db-99c1-a2dcf5ef988e";

/// The anti-tank and smoke rifle grenades: (key, mesh folder / stem under Beach, the firing under Beach, the
/// stock firing `rg_projectiles.py` copies it from).
const RG_VARIANTS: [(&str, &str, &str, &str); 4] = [
    (
        "us_m9a1",
        "M1Garand_rgl_M9A1/M1Garand_rgl_M9A1",
        "M1Garand_rgl/M1Garand_rgl_Firing_M9A1",
        HE,
    ),
    (
        "us_m22",
        "M1Garand_rgl_M22/M1Garand_rgl_M22",
        "M1Garand_rgl/M1Garand_rgl_Firing_M22",
        SMOKE,
    ),
    (
        "jp_type2",
        "Type5_rgl_Type2/Jap_Type5_rgl_Type2",
        "Type5_rgl/Type5_rgl_Firing_Type2",
        HE,
    ),
    (
        "jp_type94",
        "Type5_rgl_Type94/Jap_Type5_rgl_Type94",
        "Type5_rgl/Type5_rgl_Firing_Type94",
        SMOKE,
    ),
];

/// `weapons.main()`: the `weapons` root. `ported`: `scopes.Ported` (the `bf1943` root over the game copy), the zoom
/// donor of the scoped rifles.
///
/// The rifle grenade firings' references: `rg_projectiles.py` makes each firing with `weapons.edit` from its stock
/// firing (no other change to the primary instance), so its primary instance is `guid(new, primary(stock))`; the
/// Python read it back from the `rifle_grenades` root.
///
/// # Errors
/// Any edit refused or check failed.
#[allow(clippy::too_many_lines, reason = "weapons.main, step for step")]
pub fn build(ctx: &Ctx<'_>, ported: &Read<'_>, out: &mut Out) -> Result<(), Bf1943Error> {
    let read = |n: &str| ctx.stock(n);
    let garand = format!("{BEACH}/M1Garand/M1Garand");
    let type5 = format!("{BEACH}/Jap_Type5/Type5");
    let t5rgl = format!("{BEACH}/Type5_rgl/Type5_rgl");
    let firing_stock = format!("{BEACH}/M1Garand_rgl/M1Garand_rgl_Firing");
    let garand_dbx = ctx.stock(&format!("{garand}.dbx"))?;
    let sources: [(&str, &[u8]); 1] = [(GARAND_PATH, &garand_dbx)];
    let g_data = instance_of(&xml(&garand_dbx, &garand)?, "SoldierWeaponData", &garand)?;
    let stock_gren = format!("{STOCK_GRENADE}/{}", primary(ctx, STOCK_GRENADE)?.to_lowercase());
    let t5_mesh = mesh_ref(ctx, "Jap_Type5/Jap_Type5_Mesh", None)?;
    let g1 = mesh_ref(ctx, "M1Garand/M1Garand_Mesh", None)?;
    let g3 = mesh_ref(ctx, "M1Garand/M1Garand_Mesh3p", None)?;

    // firing data with the matching projectile model
    let mut firings: HashMap<&str, String> = HashMap::new();
    for (key, new, proj_mesh) in [
        (
            "pineapple",
            format!("{BEACH}/M1Garand_rgl/M1Garand_rgl_Firing_Pineapple"),
            "Objects/Weapons/Projectiles/handgrenade_beach/US_Pineapple_Projectile_Mesh",
        ),
        (
            "type97",
            format!("{BEACH}/Type5_rgl/Type5_rgl_Firing_Type97"),
            "Objects/Weapons/Projectiles/handgrenade_beach/Jap_Type97_gren_projectile_Mesh",
        ),
    ] {
        let proj = format!(
            "{}/{}",
            proj_mesh.to_lowercase(),
            primary(ctx, proj_mesh)?.to_lowercase()
        );
        let p = edit_with(
            &read,
            &firing_stock,
            &new,
            &[format!("replace={stock_gren}|{proj}")],
            &[],
            out,
        )?;
        let x = xml(&p, &new)?;
        let ok = x.contains(&proj) && !x.contains(&stock_gren);
        out.say(format!(
            "  {new}.dbx: projectile mesh {} {}",
            proj.rsplit('/').nth(1).unwrap_or(""),
            if ok { "ok" } else { "<-- CHECK FAILED" }
        ));
        if !ok {
            return fail(format!("{new}: the projectile mesh check failed"));
        }
        let pg = primary(ctx, &firing_stock)?;
        firings.insert(
            key,
            format!("{}/{}", new.to_lowercase(), ww2_guid(&new, &pg).to_lowercase()),
        );
    }
    let firing_old = format!(
        "{}/{}",
        firing_stock.to_lowercase(),
        primary(ctx, &firing_stock)?.to_lowercase()
    );
    let (t5_fire, t5_fire_ref) = finite_firing(ctx, "type5", out)?;
    let (nb_fire, nb_fire_ref) = finite_firing(ctx, "nambu100", out)?;
    let (t97_fire, t97_fire_ref) = finite_firing(ctx, "type97", out)?;
    let firing = |k: &str| firings.get(k).cloned().unwrap_or_default();

    // the rifles
    let n = format!("{BEACH}/M1Garand_Bayonet/M1Garand_Bayonet");
    let nb1 = mesh_ref(
        ctx,
        "M1Garand/M1Garand_Mesh",
        Some("M1Garand_Bayonet/M1Garand_Bayonet_Mesh"),
    )?;
    let nb3 = mesh_ref(
        ctx,
        "M1Garand/M1Garand_Mesh3p",
        Some("M1Garand_Bayonet/M1Garand_Bayonet_Mesh3p"),
    )?;
    let cmds = vec![
        format!("replace={g1}|{nb1}"),
        format!("replace={g3}|{nb3}"),
        named(&read, &garand, &n, display("garand_bayonet"))?,
    ];
    let p = edit_with(&read, &garand, &n, &cmds, &[], out)?;
    check(&p, &n, display("garand_bayonet"), &[nb1, nb3], None, out)?;
    let n = format!("{BEACH}/Jap_Type5/Type5_Rifle");
    let p = edit_with(
        &read,
        &type5,
        &n,
        &[format!("replace=Garand|{}", display("type5")), t5_fire.clone()],
        &[],
        out,
    )?;
    check(
        &p,
        &n,
        display("type5"),
        &[t5_mesh.clone(), t5_fire_ref.clone()],
        None,
        out,
    )?;
    let n = format!("{BEACH}/Jap_Type5_Bayonet/Type5_Bayonet");
    let tb = mesh_ref(
        ctx,
        "Jap_Type5/Jap_Type5_Mesh",
        Some("Jap_Type5_Bayonet/Jap_Type5_Bayonet_Mesh"),
    )?;
    let cmds = vec![
        format!("replace=Garand|{}", display("type5_bayonet")),
        format!("replace={t5_mesh}|{tb}"),
        t5_fire.clone(),
    ];
    let p = edit_with(&read, &type5, &n, &cmds, &[], out)?;
    check(&p, &n, display("type5_bayonet"), &[tb, t5_fire_ref.clone()], None, out)?;

    // the hand grenades, named apart from the modern one
    for (key, stock, n) in [
        (
            "mk2",
            format!("{BEACH}/US_Pineapple_Gren/US_Pineapple_Gren"),
            format!("{BEACH}/US_Pineapple_Gren/Mk2_Grenade"),
        ),
        (
            "type97",
            format!("{BEACH}/Jap_Type97_Gren/Jap_Type97_Gren"),
            format!("{BEACH}/Jap_Type97_Gren/Type97_Grenade"),
        ),
    ] {
        let mut cmds = vec![named(&read, &stock, &n, display(key))?];
        let mut want = Vec::new();
        if key == "type97" {
            cmds.push(t97_fire.clone());
            want.push(t97_fire_ref.clone());
        }
        let p = edit_with(&read, &stock, &n, &cmds, &[], out)?;
        check(&p, &n, display(key), &want, None, out)?;
    }
    // the stock / Vietnam weapons under their WW2 names
    for (key, stock, n, name) in ww2_copies() {
        let mut cmds = vec![named(&read, &stock, &n, name)?];
        if key == "shingunto" {
            cmds.push(SHINGUNTO_MESH.to_owned());
        }
        let mut want = Vec::new();
        if key == "nambu100" {
            cmds.push(nb_fire.clone());
            want.push(nb_fire_ref.clone());
        }
        let p = edit_with(&read, &stock, &n, &cmds, &[], out)?;
        check(&p, &n, name, &want, None, out)?;
    }

    // the scoped rifles
    let n = format!("{BEACH}/M1Garand_Scoped/M1Garand_Scoped");
    let s1 = mesh_ref(
        ctx,
        "M1Garand/M1Garand_Mesh",
        Some("M1Garand_Scoped/M1Garand_Scoped_Mesh"),
    )?;
    let s3 = mesh_ref(
        ctx,
        "M1Garand/M1Garand_Mesh3p",
        Some("M1Garand_Scoped/M1Garand_Scoped_Mesh3p"),
    )?;
    let gt = scope_tree(ctx, &format!("{BEACH}/M1Garand/M1Garand_AnimTree1p"), out)?;
    let cmds = vec![
        format!("replace={g1}|{s1}"),
        format!("replace={g3}|{s3}"),
        gt.clone(),
        named(&read, &garand, &n, display("m1c"))?,
    ];
    let p = edit_with(&read, &garand, &n, &cmds, &[], out)?;
    let p = zoom_like(&p, ported, SCOPE_DONOR, Some(SCOPED_FOV), &n)?;
    out.write(&format!("{n}.dbx"), p.clone());
    let gt_ref = gt.rsplit('|').next().unwrap_or("").to_owned();
    check(
        &p,
        &n,
        display("m1c"),
        &[s1, s3, SCOPE_MESH.to_owned(), gt_ref],
        None,
        out,
    )?;
    let n = format!("{BEACH}/Jap_Type5_Scoped/Type5_Scoped");
    let ts = mesh_ref(
        ctx,
        "Jap_Type5/Jap_Type5_Mesh",
        Some("Jap_Type5_Scoped/Jap_Type5_Scoped_Mesh"),
    )?;
    let tt = scope_tree(ctx, &format!("{BEACH}/Jap_Type5/Jap_Type5_AnimTree1p"), out)?;
    let cmds = vec![
        format!("replace={t5_mesh}|{ts}"),
        tt.clone(),
        named(&read, &type5, &n, display("type5_scoped"))?,
        t5_fire,
    ];
    let p = edit_with(&read, &type5, &n, &cmds, &[], out)?;
    let p = zoom_like(&p, ported, SCOPE_DONOR, Some(SCOPED_FOV), &n)?;
    out.write(&format!("{n}.dbx"), p.clone());
    let tt_ref = tt.rsplit('|').next().unwrap_or("").to_owned();
    check(
        &p,
        &n,
        display("type5_scoped"),
        &[ts, SCOPE_MESH.to_owned(), tt_ref, t5_fire_ref],
        None,
        out,
    )?;

    // the rifle grenades (DICE's Type5_rgl: JAP_riflegrenade, projectile bone jntWpn_6)
    let s_data = instance_of(
        &xml(&ctx.stock(&format!("{t5rgl}.dbx"))?, &t5rgl)?,
        "SoldierWeaponData",
        &t5rgl,
    )?;
    let n = format!("{BEACH}/M1Garand_rgl/M1Garand_rgl");
    let r1 = mesh_ref(ctx, "M1Garand/M1Garand_Mesh", Some("M1Garand_rgl/M1Garand_rgl_Mesh"))?;
    let r3 = mesh_ref(
        ctx,
        "M1Garand/M1Garand_Mesh3p",
        Some("M1Garand_rgl/M1Garand_rgl_Mesh3p"),
    )?;
    let data = ww2_guid(&n, &s_data);
    let cmds = vec![
        format!("copyfield={GARAND_PATH}|{g_data}|Meshes3p|{data}"),
        format!("copyfield={GARAND_PATH}|{g_data}|Mesh3pTransforms|{data}"),
        format!("replace={t5_mesh}|{r1}"),
        format!("replace={g3}|{r3}"),
        format!("replace=JAP_riflegrenade|{}", display("m7")),
        "replace=jntWpn_6|jntWpn_7".to_owned(),
        format!("replace={firing_old}|{}", firing("pineapple")),
    ];
    let p = edit_with(&read, &t5rgl, &n, &cmds, &sources, out)?;
    check(
        &p,
        &n,
        display("m7"),
        &[r1, r3, firing("pineapple")],
        Some("jntWpn_7"),
        out,
    )?;
    let n = format!("{BEACH}/Type5_rgl/Type5_rgl_Type97");
    let rt = mesh_ref(ctx, "Jap_Type5/Jap_Type5_Mesh", Some("Type5_rgl/Jap_Type5_rgl_Mesh"))?;
    let cmds = vec![
        format!("replace={t5_mesh}|{rt}"),
        format!("replace=JAP_riflegrenade|{}", display("type5_rgl")),
        "replace=jntWpn_6|jntWpn_7".to_owned(),
        format!("replace={firing_old}|{}", firing("type97")),
    ];
    let p = edit_with(&read, &t5rgl, &n, &cmds, &[], out)?;
    check(
        &p,
        &n,
        display("type5_rgl"),
        &[rt, firing("type97")],
        Some("jntWpn_7"),
        out,
    )?;

    // the anti-tank and smoke rifle grenades
    for (key, mesh_rel, firing_rel, base) in RG_VARIANTS {
        let folder = mesh_rel.split('/').next().unwrap_or("");
        let n = format!("{BEACH}/{folder}/{folder}");
        let new_firing = format!("{BEACH}/{firing_rel}");
        let fg = ww2_guid(&new_firing, &primary(ctx, base)?);
        let fref = format!(
            "{}/{}/{}",
            BEACH.to_lowercase(),
            firing_rel.to_lowercase(),
            fg.to_lowercase()
        );
        let (mut cmds, want) = if key.starts_with("us") {
            let m1 = mesh_ref(ctx, "M1Garand/M1Garand_Mesh", Some(&format!("{mesh_rel}_Mesh")))?;
            let m3 = mesh_ref(ctx, "M1Garand/M1Garand_Mesh3p", Some(&format!("{mesh_rel}_Mesh3p")))?;
            let data = ww2_guid(&n, &s_data);
            (
                vec![
                    format!("copyfield={GARAND_PATH}|{g_data}|Meshes3p|{data}"),
                    format!("copyfield={GARAND_PATH}|{g_data}|Mesh3pTransforms|{data}"),
                    format!("replace={t5_mesh}|{m1}"),
                    format!("replace={g3}|{m3}"),
                ],
                vec![m1, m3, fref.clone()],
            )
        } else {
            let m1 = mesh_ref(ctx, "Jap_Type5/Jap_Type5_Mesh", Some(&format!("{mesh_rel}_Mesh")))?;
            (vec![format!("replace={t5_mesh}|{m1}")], vec![m1, fref.clone()])
        };
        cmds.extend([
            format!("replace=JAP_riflegrenade|{}", display(key)),
            "replace=jntWpn_6|jntWpn_7".to_owned(),
            format!("replace={firing_old}|{fref}"),
        ]);
        let p = edit_with(&read, &t5rgl, &n, &cmds, &sources, out)?;
        check(&p, &n, display(key), &want, Some("jntWpn_7"), out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_zoom_stays_in_its_instance() {
        let x = concat!(
            r#"<instance guid="A" type="GameSharedResources.ZoomLevelData"><field name="X">1</field></instance>"#,
            r#"<instance guid="B" type="GameSharedResources.ZoomLevelData"><field name="Sway">5</field></instance>"#,
            r#"<instance guid="C" type="Other"><field name="Sway">7</field></instance>"#
        );
        let (y, n) = plain_zoom_sub(x, "Sway", "0").unwrap_or_default();
        assert_eq!(n, 1);
        assert!(y.contains(r#"<field name="Sway">0</field></instance><instance guid="C""#));
        assert!(y.contains(r#"<field name="Sway">7</field>"#));
    }

    #[test]
    fn subn_value_counts_and_keeps_dollars() {
        let (y, n) = subn_value(
            r#"(<field name="F">)[^<]*<"#,
            r#"<field name="F">1</field><field name="F">2<"#,
            "$1",
        )
        .unwrap_or_default();
        assert_eq!(n, 2);
        assert_eq!(y, r#"<field name="F">$1</field><field name="F">$1<"#);
    }
}
