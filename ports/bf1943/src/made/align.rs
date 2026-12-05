//! One BF1943 asset instance in BFBC2's schema by a DICE template of its type: the narrow case of the suite's
//! partition port (`bc2_convert::dbxport`) the P1 producers meet, a single-instance asset whose fields BFBC2 and
//! BF1943 share or one of them lacks.
//!
//! The fields come in the template's order (DICE's PC instance of the same type); each takes BF1943's element where
//! BF1943 has the field and the template's where it does not; BF1943's fields the template lacks must be named in
//! `dropped` (else the asset is refused: the schemas differ in a way this rule does not cover). `edit` then sees
//! every field. The partition is written fresh ([`dbx::write`]: the string table in first-use order), as the
//! rebuild's port wrote it.

use x360_frostbite::dbx::{self, Body, DbxFile, Element};

/// An element of `from` copied into `to` (its strings interned there).
#[must_use]
pub fn copy_el(from: &DbxFile, e: &Element, to: &mut DbxFile) -> Element {
    let tag = to.intern(from.str(e.tag));
    let attributes = e
        .attributes
        .iter()
        .map(|(k, v)| (to.intern(from.str(*k)), to.intern(from.str(*v))))
        .collect();
    let body = match &e.body {
        Body::Container(c) => Body::Container(c.iter().map(|k| copy_el(from, k, to)).collect()),
        Body::Text(t) => Body::Text(to.intern(from.str(*t))),
        b => b.clone(),
    };
    Element {
        tag,
        kind: e.kind,
        attributes,
        body,
    }
}

/// A field's name (its `name` attribute).
#[must_use]
pub fn field_name<'a>(f: &'a DbxFile, e: &Element) -> &'a str {
    f.attr(e, "name").unwrap_or("")
}

/// The first instance of `type_name`.
#[must_use]
pub fn instance_of<'a>(f: &'a DbxFile, type_name: &str) -> Option<&'a Element> {
    f.instances().find(|i| f.attr(i, "type") == Some(type_name))
}

/// Sets the `ref` attribute of a reference field.
///
/// # Errors
/// A field that is no reference.
pub fn set_ref(out: &mut DbxFile, e: &mut Element, target: &str) -> Result<(), String> {
    let r = out.intern(target);
    let key = out.intern("ref");
    let slot = e
        .attributes
        .iter_mut()
        .find(|(k, _)| *k == key)
        .ok_or("not a reference field")?;
    slot.1 = r;
    Ok(())
}

/// Sets a boolean scalar field.
///
/// # Errors
/// A field that is no scalar.
pub fn set_bool(e: &mut Element, v: bool) -> Result<(), String> {
    match &mut e.body {
        Body::Scalar(raw) => {
            raw[1] = u8::from(v);
            Ok(())
        }
        _ => Err("not a scalar field".into()),
    }
}

/// The source partition (one instance of `type_name`) in the template's schema; `edit(out, name, field)` for each
/// field after it is taken.
///
/// # Errors
/// A partition that does not read, more than one instance, no instance of the type in either file, a BF1943 field
/// the template lacks and `dropped` does not name, an `edit` error, a write error.
pub fn asset_pc(
    source: &[u8],
    template: &[u8],
    type_name: &str,
    dropped: &[&str],
    edit: &mut dyn FnMut(&mut DbxFile, &str, &mut Element) -> Result<(), String>,
) -> Result<Vec<u8>, String> {
    let s = dbx::parse(source).map_err(|e| e.to_string())?;
    let t = dbx::parse(template).map_err(|e| e.to_string())?;
    let (Some(sp), Some(si)) = (s.partition(), instance_of(&s, type_name)) else {
        return Err(format!("no {type_name} instance"));
    };
    if s.instances().count() != 1 {
        return Err("more than one instance".into());
    }
    let ti = instance_of(&t, type_name).ok_or_else(|| format!("the template holds no {type_name}"))?;
    let known: Vec<&str> = ti.children().iter().map(|e| field_name(&t, e)).collect();
    for e in si.children() {
        let n = field_name(&s, e);
        if !known.contains(&n) && !dropped.contains(&n) {
            return Err(format!("BF1943 field {n} has no BFBC2 counterpart"));
        }
    }
    let mut out = DbxFile::default();
    let head = |out: &mut DbxFile, e: &Element| -> (u32, Vec<(u32, u32)>) {
        let tag = out.intern(s.str(e.tag));
        let attrs = e
            .attributes
            .iter()
            .map(|(k, v)| (out.intern(s.str(*k)), out.intern(s.str(*v))))
            .collect();
        (tag, attrs)
    };
    let (p_tag, p_attr) = head(&mut out, sp);
    let (i_tag, i_attr) = head(&mut out, si);
    let mut fields = Vec::new();
    for te in ti.children() {
        let n = field_name(&t, te);
        let mut e = match s.child(si, n) {
            Some(e) => copy_el(&s, e, &mut out),
            None => copy_el(&t, te, &mut out),
        };
        edit(&mut out, n, &mut e).map_err(|x| format!("{n}: {x}"))?;
        fields.push(e);
    }
    let inst = Element {
        tag: i_tag,
        kind: si.kind,
        attributes: i_attr,
        body: Body::Container(fields),
    };
    out.roots.push(Element {
        tag: p_tag,
        kind: sp.kind,
        attributes: p_attr,
        body: Body::Container(vec![inst]),
    });
    dbx::write(&out).map_err(|e| e.to_string())
}
