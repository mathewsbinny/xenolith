//! The port's deterministic GUIDs (`dbxbin.new_guid`, ONS-RESTORE-1's `support/guid.rs`): `UUIDv5` over
//! `NAMESPACE_URL` of a seed, upper case. A delta writes a new string that is such a GUID as its seed (`s u5 <seed>`),
//! so a review sees where it came from and the assembler recomputes it.
//!
//! The seeds the restored port uses (ONS-RESTORE-1, xenolith `ons-restore-1` 09d6804):
//!
//! | seed | where |
//! |---|---|
//! | `opfor-linux:<new partition name, lower case>` | stage 2's Linux partitions (`linux.rs`, `partguid=`) |
//! | `opfor:<new partition name, lower case>` | the level-prefix copies (`mod.rs`, `partguid=`) |
//! | `opfor-soldier:<new partition, lower case>:<old GUID>` | stage 6's OPFOR soldier blueprints (`soldiers.rs`) |
//! | `opfor:gamemodes/onslaught:<instance GUID>` | stage 3's game mode (`mode.rs`) |
//! | `opfor-ww2:<tag>:<image>` | stage 14's atlas entries (`icons.rs`; not in the reference) |

use std::collections::HashMap;

/// Python's `uuid.NAMESPACE_URL`.
const NAMESPACE_URL: [u8; 16] = [
    0x6b, 0xa7, 0xb8, 0x11, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8,
];

/// `str(uuid.uuid5(uuid.NAMESPACE_URL, seed)).upper()`.
#[must_use]
pub fn uuid5(seed: &str) -> String {
    let mut h = sha1_smol::Sha1::new();
    h.update(&NAMESPACE_URL);
    h.update(seed.as_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(h.digest().bytes().get(..16).unwrap_or(&[0; 16]));
    b[6] = (b[6] & 0x0F) | 0x50;
    b[8] = (b[8] & 0x3F) | 0x80;
    let x = super::token::hex(&b);
    format!(
        "{}-{}-{}-{}-{}",
        x.get(0..8).unwrap_or_default(),
        x.get(8..12).unwrap_or_default(),
        x.get(12..16).unwrap_or_default(),
        x.get(16..20).unwrap_or_default(),
        x.get(20..32).unwrap_or_default()
    )
}

/// Whether `s` has a GUID's shape (8-4-4-4-12 hex digits, any case).
#[must_use]
pub fn is_guid(s: &[u8]) -> bool {
    s.len() == 36
        && s.iter().enumerate().all(|(i, &c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

/// The seeds a partition's new GUIDs are tried against: the partition rules for its name (with and without `.dbx`),
/// and the per-GUID rules for every GUID string of its base.
pub(crate) struct Seeds {
    by_guid: HashMap<String, String>,
}

impl Seeds {
    pub fn new(name: &str, base_strings: &[Vec<u8>]) -> Self {
        let low = name.to_ascii_lowercase();
        let stem = low.strip_suffix(".dbx").unwrap_or(&low).to_owned();
        let mut seeds = Vec::new();
        for n in [&low, &stem] {
            seeds.push(format!("opfor-linux:{n}"));
            seeds.push(format!("opfor:{n}"));
        }
        let mut seen = std::collections::HashSet::new();
        for s in base_strings {
            let g = guid_part(s);
            if let Some(g) = g
                && seen.insert(g.to_vec())
            {
                let g = String::from_utf8_lossy(g);
                seeds.push(format!("opfor-soldier:{stem}:{g}"));
                seeds.push(format!("opfor:gamemodes/onslaught:{g}"));
            }
        }
        let by_guid = seeds.into_iter().map(|s| (uuid5(&s), s)).collect();
        Self { by_guid }
    }

    /// The seed of a new string that is a seeded GUID, or `prefix/` + one: `(seed, prefix)`.
    pub fn find<'b>(&self, s: &'b [u8]) -> Option<(&str, &'b [u8])> {
        let (prefix, g) = split_guid(s)?;
        self.by_guid
            .get(std::str::from_utf8(g).ok()?)
            .map(|seed| (seed.as_str(), prefix))
    }
}

/// `(prefix, guid)` of a GUID string or a reference `<partition>/<guid>`.
fn split_guid(s: &[u8]) -> Option<(&[u8], &[u8])> {
    if is_guid(s) {
        return Some((&[], s));
    }
    let cut = s.len().checked_sub(36)?;
    let (p, g) = s.split_at(cut);
    (p.ends_with(b"/") && is_guid(g)).then_some((p, g))
}

fn guid_part(s: &[u8]) -> Option<&[u8]> {
    split_guid(s).map(|(_, g)| g)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_uuid5() {
        // str(uuid.uuid5(uuid.NAMESPACE_URL, 'python.org')).upper()
        assert_eq!(uuid5("python.org"), "7AF94E2B-4DD9-50F0-9C9A-8A48519BDEF0".to_owned());
        assert!(is_guid(uuid5("x").as_bytes()) && !is_guid(b"7AF94E2B-4DD9-50F0-9C9A-8A1EE0A5F1E"));
    }

    #[test]
    fn seeds_are_found() {
        let old = b"11111111-2222-3333-4444-555555555555".to_vec();
        let s = Seeds::new(
            "Objects/Soldiers/OPFOR_ONS_US/ONS_Assault.dbx",
            std::slice::from_ref(&old),
        );
        let g = uuid5("opfor-soldier:objects/soldiers/opfor_ons_us/ons_assault:11111111-2222-3333-4444-555555555555");
        assert_eq!(
            s.find(g.as_bytes()).map(|(a, b)| (a.to_owned(), b.to_vec())),
            Some((
                "opfor-soldier:objects/soldiers/opfor_ons_us/ons_assault:11111111-2222-3333-4444-555555555555"
                    .to_owned(),
                vec![]
            ))
        );
        let r = format!("objects/soldiers/opfor_ons_us/ons_assault/{g}");
        assert_eq!(s.find(r.as_bytes()).map(|x| x.1.len()), Some(42));
        let p = uuid5("opfor-linux:objects/soldiers/opfor_ons_us/ons_assault.dbx");
        assert!(s.find(p.as_bytes()).is_some());
        assert!(s.find(b"plain").is_none());
    }
}
