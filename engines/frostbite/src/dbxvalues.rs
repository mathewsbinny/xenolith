//! Number lists of a DBX element read as integers or floats (the callers' view; the format is
//! [`frostbite_core::dbx`]'s: [`frostbite_core::dbx::numbers`] slices the values, DBX-NUM-1 to -3).

use frostbite_core::dbx::{self, Element, NUMBERS};

/// The values of a 4-byte numbers element as big-endian signed integers (`None` for another kind or size).
#[must_use]
pub fn i32s(e: &Element) -> Option<Vec<i32>> {
    four(e).map(|v| v.into_iter().map(i32::from_be_bytes).collect())
}

/// The values of a 4-byte numbers element as big-endian IEEE 754 singles (`None` for another kind or size).
#[must_use]
pub fn f32s(e: &Element) -> Option<Vec<f32>> {
    four(e).map(|v| v.into_iter().map(f32::from_be_bytes).collect())
}

/// The first value of [`i32s`].
#[must_use]
pub fn first_i32(e: &Element) -> Option<i32> {
    i32s(e).and_then(|v| v.first().copied())
}

fn four(e: &Element) -> Option<Vec<[u8; 4]>> {
    if e.kind != NUMBERS {
        return None;
    }
    let (size, vals) = dbx::numbers(e.raw()).ok()?;
    if size != 4 {
        return None;
    }
    vals.into_iter().map(|v| <[u8; 4]>::try_from(v).ok()).collect()
}

/// The raw bytes of a numbers element of 4-byte big-endian integers (the count and size varints, then the values).
#[must_use]
pub fn i32_raw(values: &[i32]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(values.len() * 4 + 4);
    dbx::put_varint(&mut raw, values.len() as u64);
    dbx::put_varint(&mut raw, 4);
    for v in values {
        raw.extend(v.to_be_bytes());
    }
    raw
}

/// The 4-byte big-endian bytes of these integers (what [`Element::numbers`] takes).
#[must_use]
pub fn i32_bytes(values: &[i32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;
    use frostbite_core::dbx::DbxFile;

    #[test]
    fn reads_four_byte_lists_only() {
        let mut f = DbxFile::default();
        let a = Element::numbers(&mut f, "field", &[("name", "A")], 4, &i32_bytes(&[65, -2]));
        let h = Element::numbers(&mut f, "field", &[("name", "H")], 4, &0.5f32.to_be_bytes());
        let s = Element::numbers(&mut f, "field", &[("name", "S")], 2, &7i16.to_be_bytes());
        let t = Element::text(&mut f, "field", &[("name", "T")], "42");
        assert_eq!(i32s(&a), Some(vec![65, -2]));
        assert_eq!(first_i32(&a), Some(65));
        assert_eq!(f32s(&h), Some(vec![0.5]));
        assert_eq!(i32s(&s), None);
        assert_eq!(i32s(&t), None);
        assert_eq!(i32_raw(&[65, -2]), a.raw());
    }
}
