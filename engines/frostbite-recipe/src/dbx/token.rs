//! The delta's tokens: strings (bare, quoted, or a table index), values (text, numbers, two-byte values, raw bytes).

#![allow(clippy::many_single_char_names, reason = "a tokenizer's t / b / i / e / c")]

use std::fmt::Write as _;

use frostbite_core::dbx::{NUMBERS, TEXT, WHOLE_NUMBER_FIELDS, put_varint};

/// Whether `b` may stand in a bare token.
fn bare_byte(b: u8) -> bool {
    b.is_ascii_graphic() && !matches!(b, b'"' | b'\\' | b'=')
}

/// A string as a token: bare when it is plain printable ASCII (not starting with a sigil), else quoted with `\\`,
/// `\"`, `\n`, `\r`, `\t` and `\xHH` (control bytes and bytes that are not UTF-8) escaped.
pub(crate) fn quote(s: &[u8]) -> String {
    let bare = !s.is_empty()
        && s.iter().all(|&b| bare_byte(b))
        && !matches!(s.first(), Some(b'#' | b'!' | b'@' | b'%'))
        && s != b":";
    if bare {
        return String::from_utf8_lossy(s).into_owned();
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for chunk in s.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 || c as u32 == 0x7F => {
                    let _ = write!(out, "\\x{:02X}", c as u32);
                }
                c => out.push(c),
            }
        }
        for &b in chunk.invalid() {
            let _ = write!(out, "\\x{b:02X}");
        }
    }
    out.push('"');
    out
}

/// A line cut into tokens at single spaces, quoted tokens kept whole (with their quotes; `k="v w"` is one token).
pub(crate) fn split(line: &str) -> Result<Vec<&str>, String> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let mut quoted = false;
        while i < b.len() {
            match b.get(i) {
                Some(b'\\') if quoted => i += 2,
                Some(b'"') => {
                    quoted = !quoted;
                    i += 1;
                }
                Some(b' ') if !quoted => break,
                _ => i += 1,
            }
        }
        if quoted {
            return Err(format!("a quote without its end: {line}"));
        }
        let t = line
            .get(start..i.min(b.len()))
            .ok_or("a token cut inside a character")?;
        if t.is_empty() {
            return Err(format!("two spaces in a row: {line}"));
        }
        out.push(t);
        i += 1;
    }
    Ok(out)
}

/// A string token read back (bare or quoted; not `@n`).
pub(crate) fn unquote(t: &str) -> Result<Vec<u8>, String> {
    let Some(inner) = t.strip_prefix('"') else {
        if t.is_empty() || !t.bytes().all(bare_byte) {
            return Err(format!("not a string: {t}"));
        }
        return Ok(t.as_bytes().to_vec());
    };
    let inner = inner
        .strip_suffix('"')
        .ok_or_else(|| format!("not a quoted string: {t}"))?;
    let mut out = Vec::with_capacity(inner.len());
    let b = inner.as_bytes();
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        if c != b'\\' {
            out.push(c);
            i += 1;
            continue;
        }
        let e = *b.get(i + 1).ok_or_else(|| format!("an escape cut short: {t}"))?;
        i += 2;
        match e {
            b'\\' => out.push(b'\\'),
            b'"' => out.push(b'"'),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'x' => {
                let h = inner.get(i..i + 2).ok_or_else(|| format!("an escape cut short: {t}"))?;
                out.push(u8::from_str_radix(h, 16).map_err(|_| format!("a bad escape: {t}"))?);
                i += 2;
            }
            _ => return Err(format!("an unknown escape: {t}")),
        }
    }
    Ok(out)
}

/// Bytes as upper-case hex.
pub(crate) fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(2 * b.len());
    for x in b {
        let _ = write!(s, "{x:02X}");
    }
    s
}

/// Hex read back.
pub(crate) fn unhex(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) {
        return Err(format!("odd hex: {s}"));
    }
    (0..s.len() / 2)
        .map(|i| {
            s.get(2 * i..2 * i + 2)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(|| format!("bad hex: {s}"))
        })
        .collect()
}

fn varint(b: &[u8], pos: &mut usize) -> Option<u32> {
    let v = frostbite_core::varint::read_i32(b, pos)?;
    Some(v as u32)
}

fn minimal(v: u32) -> Vec<u8> {
    let mut o = Vec::with_capacity(5);
    put_varint(&mut o, u64::from(v));
    o
}

/// A text value's payload: its string index, when the payload is that index's shortest varint.
pub(crate) fn text_index(payload: &[u8]) -> Option<u32> {
    let mut p = 0;
    let v = varint(payload, &mut p)?;
    (p == payload.len() && minimal(v) == payload).then_some(v)
}

/// A text value's payload for index `i`.
pub(crate) fn text_payload(i: u32) -> Vec<u8> {
    minimal(i)
}

/// A value that is not text, as its token(s): `#<size> v ...` for numbers (singles and doubles as Rust's shortest
/// round-trip text, other words as whole numbers), `!<kind>:<hex>` for a two-byte value, `!!<kind>:<hex>` for bytes
/// stored any other way (varints longer than they need, a size the numbers form does not cover). `field` is the
/// element's first attribute value (hashes and ids print as whole numbers).
pub(crate) fn value(kind: u8, payload: &[u8], field: &[u8]) -> String {
    if kind == NUMBERS
        && let Some(s) = numbers(payload, field)
    {
        return s;
    }
    if kind != NUMBERS && kind != TEXT && payload.len() == 2 {
        return format!("!{kind:X}:{}", hex(payload));
    }
    format!("!!{kind:X}:{}", hex(payload))
}

fn numbers(payload: &[u8], field: &[u8]) -> Option<String> {
    let mut p = 0;
    let count = varint(payload, &mut p)?;
    let size = varint(payload, &mut p)?;
    if !matches!(size, 1 | 2 | 4 | 8) || payload.get(..p)? != [minimal(count), minimal(size)].concat() {
        return None;
    }
    let vals = payload.get(p..)?;
    if vals.len() as u64 != u64::from(count) * u64::from(size) {
        return None;
    }
    let whole = WHOLE_NUMBER_FIELDS.iter().any(|f| f.as_bytes() == field);
    let mut s = format!("#{size}");
    for v in vals.chunks(size as usize) {
        s.push(' ');
        match size {
            4 => {
                let bits = u32::from_be_bytes(v.try_into().ok()?);
                let exp = (bits >> 23) & 0xFF;
                if whole || exp == 0 || exp == 0xFF {
                    let _ = write!(s, "{}", bits as i32);
                } else {
                    let _ = write!(s, "{:?}", f32::from_bits(bits));
                }
            }
            8 => {
                let bits = u64::from_be_bytes(v.try_into().ok()?);
                let exp = (bits >> 52) & 0x7FF;
                if exp == 0 || exp == 0x7FF {
                    let _ = write!(s, "{}", bits as i64);
                } else {
                    let _ = write!(s, "{:?}", f64::from_bits(bits));
                }
            }
            _ => {
                let mut x = 0u64;
                for &b in v {
                    x = (x << 8) | u64::from(b);
                }
                let _ = write!(s, "{x}");
            }
        }
    }
    Some(s)
}

fn is_float(t: &str) -> bool {
    t.contains(['.', 'e', 'E']) || t.contains("inf") || t.contains("NaN")
}

/// A value token list (after the `:`), not text, read back as (kind, payload).
pub(crate) fn parse_value(toks: &[&str]) -> Result<(u8, Vec<u8>), String> {
    let first = *toks.first().ok_or("a value without its text")?;
    if let Some(rest) = first.strip_prefix('!') {
        let (raw, rest) = match rest.strip_prefix('!') {
            Some(r) => (true, r),
            None => (false, rest),
        };
        let (k, h) = rest.split_once(':').ok_or_else(|| format!("a bad value: {first}"))?;
        let kind = u8::from_str_radix(k, 16).map_err(|_| format!("a bad kind: {first}"))?;
        // the kind is the element's high nibble
        if kind > 0xF {
            return Err(format!("a kind past 0xF: {first}"));
        }
        if !raw && h.len() != 4 {
            return Err(format!("`!` is a two-byte value (4 hex digits): {first}"));
        }
        if toks.len() != 1 {
            return Err(format!("a bad value: {}", toks.join(" ")));
        }
        return Ok((kind, unhex(h)?));
    }
    let size: u32 = first
        .strip_prefix('#')
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("a bad value: {first}"))?;
    let vals = toks.get(1..).unwrap_or_default();
    let mut out = minimal(vals.len() as u32);
    put_varint(&mut out, u64::from(size));
    for t in vals {
        let bad = || format!("a bad number for size {size}: {t}");
        match size {
            4 => {
                let bits = if is_float(t) {
                    t.parse::<f32>().map_err(|_| bad())?.to_bits()
                } else {
                    t.parse::<i32>().map_err(|_| bad())? as u32
                };
                out.extend_from_slice(&bits.to_be_bytes());
            }
            8 => {
                let bits = if is_float(t) {
                    t.parse::<f64>().map_err(|_| bad())?.to_bits()
                } else {
                    t.parse::<i64>().map_err(|_| bad())? as u64
                };
                out.extend_from_slice(&bits.to_be_bytes());
            }
            1 | 2 => {
                let x: u64 = t.parse().map_err(|_| bad())?;
                if x >> (8 * size) != 0 {
                    return Err(bad());
                }
                for i in (0..size).rev() {
                    out.push((x >> (8 * i)) as u8);
                }
            }
            _ => return Err(bad()),
        }
    }
    Ok((NUMBERS, out))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn strings_round_trip() {
        for s in [
            &b"Levels/MP_002"[..],
            b"",
            b":",
            b"a b",
            b"#x",
            b"@1",
            b"%01",
            b"!",
            b"k=v",
            b"q\"\\\n\r\t\x01\x7f",
            b"\xff\xfe ok",
            "Gr\u{fc}n".as_bytes(),
        ] {
            let q = quote(s);
            assert_eq!(split(&q).unwrap(), vec![q.as_str()], "{q}");
            assert_eq!(unquote(&q).unwrap(), s, "{q}");
        }
        assert_eq!(quote(b"Levels/MP_002"), "Levels/MP_002");
        assert!(split("a  b").is_err() && split("\"a").is_err());
        assert_eq!(
            split("+f name=\"a b\" : \"x y\"").unwrap(),
            ["+f", "name=\"a b\"", ":", "\"x y\""]
        );
    }

    #[test]
    fn values_round_trip() {
        let num = |size: u32, vals: &[u8]| {
            let mut p = minimal(vals.len() as u32 / size);
            put_varint(&mut p, u64::from(size));
            p.extend_from_slice(vals);
            p
        };
        let mut words = Vec::new();
        for w in [
            1.5f32.to_bits(),
            0,
            0x8000_0000,
            0x7FC0_0001,
            0xFF80_0000,
            1,
            0x0008_0000,
            1e-30f32.to_bits(),
            3.4e38f32.to_bits(),
            0x3F80_0000,
        ] {
            words.extend_from_slice(&w.to_be_bytes());
        }
        let mut dw = Vec::new();
        for w in [2.5f64.to_bits(), 1, u64::MAX, f64::NAN.to_bits()] {
            dw.extend_from_slice(&w.to_be_bytes());
        }
        for (kind, payload, field) in [
            (NUMBERS, num(4, &words), &b"X"[..]),
            (NUMBERS, num(4, &words), b"Hash"),
            (NUMBERS, num(8, &dw), b""),
            (NUMBERS, num(1, &[0, 255, 7]), b""),
            (NUMBERS, num(2, &[0, 255, 7, 9]), b""),
            (NUMBERS, num(4, &[]), b""),
            (NUMBERS, vec![0x81, 0x00, 4, 1, 2, 3, 4], b""),
            (NUMBERS, vec![1, 3, 1, 2, 3], b""),
            (6, vec![1, 1], b""),
            (6, vec![0, 0], b""),
            (5, vec![1, 2, 3], b""),
        ] {
            let t = value(kind, &payload, field);
            let toks = split(&t).unwrap();
            assert_eq!(parse_value(&toks).unwrap(), (kind, payload.clone()), "{t}");
        }
        assert_eq!(value(NUMBERS, &num(4, &1.5f32.to_bits().to_be_bytes()), b"X"), "#4 1.5");
        assert_eq!(text_index(&[5]), Some(5));
        assert_eq!(text_index(&[0x85, 0]), None);
    }

    #[test]
    fn malformed_values_are_refused() {
        let blob = format!("!6:{}", "AB".repeat(100_000));
        for (t, want) in [
            (blob.as_str(), "two-byte value"),
            ("!6:AB", "two-byte value"),
            ("!6:", "two-byte value"),
            ("!10:0101", "past 0xF"),
            ("!!1F:01", "past 0xF"),
            ("!!6:ABC", "odd hex"),
        ] {
            let e = parse_value(&[t]).unwrap_err();
            assert!(e.contains(want), "{t}: {e}");
        }
        assert_eq!(parse_value(&["!6:0101"]).unwrap(), (6, vec![1, 1]));
        assert_eq!(parse_value(&["!!6:010203"]).unwrap(), (6, vec![1, 2, 3]));
    }
}
