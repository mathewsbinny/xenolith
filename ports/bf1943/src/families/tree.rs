//! Edits on a parsed `.dbx` tree as the Python drivers make them on `dbx.parse`'s elements: elements found by a path
//! of child indexes from the partition, text and attributes set, elements copied between files (each file has its
//! own string table, so a copy takes its strings along).

use frostbite_core::dbx::{self, Body, DbxFile, Element, StrId};

use super::fail;
use crate::Bf1943Error;

/// An element's place: child indexes from the partition (the first root); empty for the partition.
pub type At = Vec<usize>;

/// `dbx.parse(data)`.
///
/// # Errors
/// A partition that does not read.
pub fn parse(data: &[u8], what: &str) -> Result<DbxFile, Bf1943Error> {
    dbx::parse(data).map_err(|e| Bf1943Error::Pipeline(format!("{what}: {e}")))
}

/// `dbx.write(f)`.
///
/// # Errors
/// A tree the writer refuses.
pub fn write(f: &DbxFile, what: &str) -> Result<Vec<u8>, Bf1943Error> {
    dbx::write(f).map_err(|e| Bf1943Error::Pipeline(format!("{what}: {e}")))
}

/// The element at `at`.
#[must_use]
pub fn get<'a>(f: &'a DbxFile, at: &[usize]) -> Option<&'a Element> {
    let mut e = f.roots.first()?;
    for &i in at {
        e = e.children().get(i)?;
    }
    Some(e)
}

/// The element at `at`, to change.
pub fn get_mut<'a>(f: &'a mut DbxFile, at: &[usize]) -> Option<&'a mut Element> {
    let mut e = f.roots.first_mut()?;
    for &i in at {
        e = match &mut e.body {
            Body::Container(c) => c.get_mut(i)?,
            _ => return None,
        };
    }
    Some(e)
}

/// The places of the partition's instances, in order (`f.instances`).
#[must_use]
pub fn instances(f: &DbxFile) -> Vec<At> {
    f.roots.first().map_or_else(Vec::new, |p| {
        p.children()
            .iter()
            .enumerate()
            .filter(|(_, c)| f.tag(c) == "instance")
            .map(|(i, _)| vec![i])
            .collect()
    })
}

/// `e.child(name)`'s place.
#[must_use]
pub fn child(f: &DbxFile, at: &[usize], name: &str) -> Option<At> {
    let e = get(f, at)?;
    let i = e.children().iter().position(|c| f.attr(c, "name") == Some(name))?;
    let mut p = at.to_vec();
    p.push(i);
    Some(p)
}

/// `e.attr(name)`.
#[must_use]
pub fn attr<'a>(f: &'a DbxFile, at: &[usize], name: &str) -> Option<&'a str> {
    get(f, at).and_then(|e| f.attr(e, name))
}

/// `e.text` (`""` for an element that is not text).
#[must_use]
pub fn text<'a>(f: &'a DbxFile, at: &[usize]) -> &'a str {
    get(f, at).map_or("", |e| f.text(e))
}

/// `e.text = s` (a text element).
///
/// # Errors
/// No element there.
pub fn set_text(f: &mut DbxFile, at: &[usize], s: &str) -> Result<(), Bf1943Error> {
    let id = f.intern(s);
    let Some(e) = get_mut(f, at) else {
        return fail("set text: no element");
    };
    e.body = Body::Text(id);
    Ok(())
}

/// `e.attributes = [(k, value if k == name else v) for k, v in e.attributes]`.
///
/// # Errors
/// No element there.
pub fn set_attr(f: &mut DbxFile, at: &[usize], name: &str, value: &str) -> Result<(), Bf1943Error> {
    let (k, v) = (f.intern(name), f.intern(value));
    let Some(e) = get_mut(f, at) else {
        return fail("set attribute: no element");
    };
    for a in &mut e.attributes {
        if a.0 == k {
            a.1 = v;
        }
    }
    Ok(())
}

/// A string id of `src`'s table as an id of `dst`'s.
fn re(src: &DbxFile, dst: &mut DbxFile, id: StrId) -> StrId {
    dst.intern(src.str(id))
}

/// A body of `src`'s as `dst`'s.
#[must_use]
pub fn body_into(src: &DbxFile, b: &Body, dst: &mut DbxFile) -> Body {
    match b {
        Body::Container(c) => Body::Container(c.iter().map(|e| copy_into(src, e, dst)).collect()),
        Body::Text(t) => Body::Text(re(src, dst, *t)),
        Body::Numbers(r) => Body::Numbers(r.clone()),
        Body::Scalar(r) => Body::Scalar(*r),
    }
}

/// `copy.deepcopy(e)` of an element of `src`, its strings in `dst`'s table.
#[must_use]
pub fn copy_into(src: &DbxFile, e: &Element, dst: &mut DbxFile) -> Element {
    let tag = re(src, dst, e.tag);
    let attributes = e
        .attributes
        .iter()
        .map(|(k, v)| (re(src, dst, *k), re(src, dst, *v)))
        .collect();
    Element {
        tag,
        kind: e.kind,
        attributes,
        body: body_into(src, &e.body, dst),
    }
}

/// An element's attributes as strings.
#[must_use]
pub fn attrs(f: &DbxFile, e: &Element) -> Vec<(String, String)> {
    e.attributes
        .iter()
        .map(|(k, v)| (f.str(*k).to_owned(), f.str(*v).to_owned()))
        .collect()
}

/// Python's `(a.kind, a.raw, a.text) == (b.kind, b.raw, b.text)` of two files' elements.
#[must_use]
pub fn same_value(fa: &DbxFile, a: &Element, fb: &DbxFile, b: &Element) -> bool {
    a.kind == b.kind && a.raw() == b.raw() && fa.text(a) == fb.text(b)
}

/// `dbx.value(e)` of a number or text element as a float.
///
/// # Errors
/// A value that does not read as a number.
pub fn float(f: &DbxFile, at: &[usize]) -> Result<f64, Bf1943Error> {
    let Some(e) = get(f, at) else {
        return fail("value: no element");
    };
    let v = dbx::value(f, e).map_err(|er| Bf1943Error::Pipeline(format!("value: {er}")))?;
    v.parse::<f64>()
        .map_err(|_| Bf1943Error::Pipeline(format!("value {v}: not a number")))
}

/// Python's `f'{x:g}'`.
#[must_use]
pub fn py_g(x: f64) -> String {
    if x == 0.0 {
        return if x.is_sign_negative() { "-0" } else { "0" }.to_owned();
    }
    if !x.is_finite() {
        return if x.is_nan() {
            "nan".to_owned()
        } else if x > 0.0 {
            "inf".to_owned()
        } else {
            "-inf".to_owned()
        };
    }
    let sci = format!("{x:.5e}");
    let (m, e) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = e.parse().unwrap_or(0);
    let strip = |s: &str| -> String {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            s.to_owned()
        }
    };
    if (-4..6).contains(&exp) {
        let decimals = usize::try_from(5 - exp).unwrap_or(0);
        strip(&format!("{x:.decimals$}"))
    } else {
        format!("{}e{}{:02}", strip(m), if exp < 0 { '-' } else { '+' }, exp.abs())
    }
}

#[cfg(test)]
mod tests {
    use super::py_g;

    #[test]
    fn g_as_python() {
        assert_eq!(py_g(0.2), "0.2");
        assert_eq!(py_g(0.0), "0");
        assert_eq!(py_g(1.5), "1.5");
        assert_eq!(py_g(123_456.0), "123456");
        assert_eq!(py_g(1_234_567.0), "1.23457e+06");
        assert_eq!(py_g(0.000_01), "1e-05");
        assert_eq!(py_g(0.59), "0.59");
    }
}
