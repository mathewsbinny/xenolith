//! A bundle held in memory (round XM3): every entry's data read with [`extract`], edited as a list, and written back
//! with [`pack`] in the layout the bundle had. It is FbrbTool's unpack and pack (`fbrb.manifest`, FBRB-MAN-1) without
//! the folder: the same layout tokens are found (`LayoutTokens` of the suite's `bc2-tools`, FBRB-LAY-2 to -4) and the
//! same size2 rule is kept (`ManifestLine::size2_for`, FBRB-ENT-5), so an unchanged bundle packs to DICE's header and
//! payload (only the gzip members' own bytes may differ, FBRB-HDR-4) and an edited one keeps every other entry's
//! fields.
//!
//! ```
//! use frostbite_core::fbrb::{self, Bundle, BundleEntry};
//!
//! let raw = fbrb::build(&[("Levels/X/x.dbx", "<non-resource>", b"{binary}"), ("Gone", fbrb::DELETED, b"")], true);
//! let mut b = Bundle::parse(&raw)?;
//! assert!(b.entries[1].is_deleted());
//! b.entries.push(BundleEntry::new("Levels/X/y.dbx", "<non-resource>", b"{binary}y".to_vec()));
//! let again = Bundle::parse(&b.to_bytes().expect("packed"))?;
//! assert_eq!(again.entry("levels/x/y.dbx").map(|e| e.data.as_slice()), Some(&b"{binary}y"[..]));
//! # Ok::<(), fbrb::FbrbError>(())
//! ```

use std::io::Cursor;

use super::error::Result;
use super::header::{DELETED, Entry};
use super::pack::{Layout, PackItem, PackResult, Padding, pack};
use super::read::extract;

/// The flags word of nearly every live entry DICE writes (FBRB-ENT-4).
pub const LIVE_FLAGS: u32 = 0x0001_0000;

/// One entry of a [`Bundle`]: its header fields and its data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleEntry {
    /// The archive name (`Levels/MP_005/MP_005.dbx`).
    pub name: String,
    /// The resource type (`<non-resource>`, `ITexture`, [`DELETED`] ...).
    pub type_name: String,
    /// The flags word.
    pub flags: u32,
    /// The entry's data (empty for a *deleted* marker).
    pub data: Vec<u8>,
    /// `(size, size2)` as the bundle's header had them; `None` for an entry made here.
    read: Option<(u32, u32)>,
}

impl BundleEntry {
    /// A new live entry with DICE's usual flags ([`LIVE_FLAGS`]).
    #[must_use]
    pub fn new(name: impl Into<String>, type_name: impl Into<String>, data: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            type_name: type_name.into(),
            flags: LIVE_FLAGS,
            data,
            read: None,
        }
    }

    /// A new *deleted* marker (FBRB-DEL-1: type [`DELETED`], flags 0, no data).
    #[must_use]
    pub fn marker(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            type_name: DELETED.to_owned(),
            flags: 0,
            data: Vec::new(),
            read: None,
        }
    }

    /// This entry with another flags word.
    #[must_use]
    pub fn with_flags(mut self, flags: u32) -> Self {
        self.flags = flags;
        self
    }

    /// Whether this is a *deleted* marker: type [`DELETED`] and no data ([`Entry::is_deleted`]).
    #[must_use]
    pub fn is_deleted(&self) -> bool {
        self.type_name == DELETED && self.data.is_empty()
    }

    /// The size2 the header had when the bundle was read (`None` for an entry made here).
    #[must_use]
    pub fn read_size2(&self) -> Option<u32> {
        self.read.map(|(_, s2)| s2)
    }

    /// The size2 this entry is packed with in `layout` (FBRB-ENT-5, FbrbTool's rule): the size2 it was read with while
    /// its data keeps the size it was read with; for an entry edited or made here, its size - 64 in a `size2=minus64`
    /// bundle (DICE's RES-wrapped on-demand entries), else its size.
    #[must_use]
    pub fn size2(&self, layout: &Layout) -> u32 {
        let size = u32::try_from(self.data.len()).unwrap_or(u32::MAX);
        match self.read {
            Some((s, s2)) if s == size => s2,
            _ if layout.size2_minus64 && !self.is_deleted() && size >= 64 => size - 64,
            _ => size,
        }
    }

    fn of(e: &Entry, data: Vec<u8>) -> Self {
        Self {
            name: e.name.clone(),
            type_name: e.type_name.clone(),
            flags: e.flags,
            data,
            read: Some((e.size, e.size2)),
        }
    }
}

/// A whole bundle in memory: its entries in archive order and its layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    /// The header's first word as read (2 in every bundle of the game; the packer writes 2).
    pub version: u32,
    /// How the bundle is written: zipped or stored, DICE's padding, the header region's alignment, the
    /// payload-length and size2 rules.
    pub layout: Layout,
    /// The entries in archive order, *deleted* markers included.
    pub entries: Vec<BundleEntry>,
}

impl Default for Bundle {
    /// An empty zipped bundle ([`Layout::default`]: a level bundle's form).
    fn default() -> Self {
        Self {
            version: 2,
            layout: Layout::default(),
            entries: Vec::new(),
        }
    }
}

impl Bundle {
    /// A zipped bundle of these entries ([`Layout::default`]).
    #[must_use]
    pub fn new(entries: Vec<BundleEntry>) -> Self {
        Self {
            entries,
            ..Self::default()
        }
    }

    /// Reads a whole bundle: its header, every entry's data ([`extract`]) and its layout (DICE's padding of a
    /// stored payload found as FbrbTool's unpack finds it: [`detect_layout`]).
    ///
    /// # Errors
    /// The errors of [`extract`] for a damaged bundle.
    pub fn parse(raw: &[u8]) -> Result<Self> {
        let (header, data) = extract(&mut Cursor::new(raw))?;
        let layout = if header.zipped {
            Layout::default()
        } else {
            let start = usize::try_from(header.payload_start).unwrap_or(usize::MAX);
            detect_layout(
                &header.entries,
                raw.get(start..).unwrap_or_default(),
                header.payload_start,
                header.payload_len,
            )
        };
        let entries = header
            .entries
            .iter()
            .zip(data)
            .map(|(e, d)| BundleEntry::of(e, d))
            .collect();
        Ok(Self {
            version: header.version,
            layout,
            entries,
        })
    }

    /// The bundle's bytes ([`pack`]: each entry's flags and [`BundleEntry::size2`], in this layout).
    ///
    /// # Errors
    /// [`super::PackError::TooLarge`] when the payload, the string table or a field passes 4 GB.
    pub fn to_bytes(&self) -> PackResult<Vec<u8>> {
        let size2: Vec<u32> = self.entries.iter().map(|e| e.size2(&self.layout)).collect();
        let items: Vec<PackItem<'_>> = self
            .entries
            .iter()
            .zip(&size2)
            .map(|(e, &s2)| PackItem {
                name: &e.name,
                type_name: &e.type_name,
                flags: e.flags,
                size2: s2,
                data: &e.data,
            })
            .collect();
        pack(&items, &self.layout)
    }

    /// [`Bundle::to_bytes`] with the payload zipped or stored as asked: zipped is [`Layout::default`] (a zipped
    /// payload is never padded, FBRB-LAY-3); stored keeps the bundle's padding when it was stored already.
    ///
    /// # Errors
    /// As [`Bundle::to_bytes`].
    pub fn to_bytes_zipped(&self, zipped: bool) -> PackResult<Vec<u8>> {
        if zipped == self.layout.zipped {
            return self.to_bytes();
        }
        let layout = if zipped {
            Layout::default()
        } else {
            Layout {
                zipped: false,
                ..self.layout
            }
        };
        Self {
            version: self.version,
            layout,
            entries: self.entries.clone(),
        }
        .to_bytes()
    }

    /// The live entry of this name, compared without regard to ASCII case; for a name listed twice the later entry
    /// (as [`super::Header::names`] and the game's lookup take it).
    #[must_use]
    pub fn entry(&self, name: &str) -> Option<&BundleEntry> {
        self.entries
            .iter()
            .rev()
            .find(|e| !e.is_deleted() && e.name.eq_ignore_ascii_case(name))
    }

    /// [`Bundle::entry`], to edit.
    pub fn entry_mut(&mut self, name: &str) -> Option<&mut BundleEntry> {
        self.entries
            .iter_mut()
            .rev()
            .find(|e| !e.is_deleted() && e.name.eq_ignore_ascii_case(name))
    }
}

/// The layout of a stored payload, as FbrbTool's unpack writes it in the manifest's first line (`LayoutTokens`):
/// `align4096` when every live entry after the first starts on the next 4096-byte boundary, `gap64` when 64 bytes
/// after the previous one, the gaps all `0xBF` (FBRB-LAY-2); then the header region's alignment (FBRB-LAY-3) and
/// `plen=size2` / `size2=minus64` (FBRB-LAY-4). Fewer than two live entries, or no padding: a plain stored layout.
///
/// `payload` is the file from the payload's start, `header_region` that start (8 + the stored header's length),
/// `payload_field` the header's payload-length word.
#[must_use]
pub fn detect_layout(entries: &[Entry], payload: &[u8], header_region: u64, payload_field: Option<u32>) -> Layout {
    let plain = Layout {
        zipped: false,
        ..Layout::default()
    };
    let live: Vec<&Entry> = entries.iter().filter(|e| !e.is_deleted()).collect();
    if live.len() < 2 {
        return plain;
    }
    let plen = payload.len() as u64;
    let (mut align, mut gap) = (true, true);
    for (prev, cur) in live.iter().zip(live.iter().skip(1)) {
        let end = prev.end();
        let at = u64::from(cur.offset);
        let filled = at >= end
            && at <= plen
            && usize::try_from(end)
                .ok()
                .zip(usize::try_from(at).ok())
                .and_then(|(s, t)| payload.get(s..t))
                .is_some_and(|g| g.iter().all(|&c| c == 0xBF));
        align &= filled && at % 4096 == 0 && at - end < 4096;
        gap &= filled && at - end == 64;
    }
    if !align && !gap {
        return plain;
    }
    let Some(last) = live.last() else {
        return plain;
    };
    let header_align = if header_region.is_multiple_of(4096) {
        4096
    } else if header_region.is_multiple_of(4) {
        4
    } else {
        1
    };
    let field = payload_field.map(u64::from);
    Layout {
        zipped: false,
        padding: Some(if align { Padding::Align4096 } else { Padding::Gap64 }),
        header_align,
        plen_size2: field.is_some_and(|f| f != plen) && payload_field == Some(last.offset.wrapping_add(last.size2)),
        size2_minus64: live.iter().all(|e| e.size >= 64 && e.size2 == e.size - 64),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;
    use crate::fbrb::build;

    fn padded(padding: Padding) -> (Vec<u8>, Vec<Vec<u8>>) {
        let data = [vec![1u8; 100], vec![], vec![2u8; 5000], vec![3u8; 70]];
        let ty = ["T", DELETED, "T", "T"];
        let items: Vec<PackItem<'_>> = data
            .iter()
            .zip(ty)
            .enumerate()
            .map(|(i, (d, t))| PackItem {
                name: ["a", "gone", "b", "c"][i],
                type_name: t,
                flags: if t == DELETED { 0 } else { LIVE_FLAGS },
                size2: d.len().saturating_sub(64) as u32,
                data: d,
            })
            .collect();
        let layout = Layout {
            zipped: false,
            padding: Some(padding),
            header_align: 4096,
            plen_size2: true,
            size2_minus64: true,
        };
        (pack(&items, &layout).unwrap(), data.to_vec())
    }

    #[test]
    fn dices_padded_layouts_pack_back_byte_for_byte() {
        for padding in [Padding::Align4096, Padding::Gap64] {
            let (raw, data) = padded(padding);
            let b = Bundle::parse(&raw).unwrap();
            assert_eq!(b.layout.padding, Some(padding));
            assert_eq!(b.layout.header_align, 4096);
            assert!(b.layout.plen_size2 && b.layout.size2_minus64 && !b.layout.zipped);
            assert_eq!(b.entries.iter().map(|e| e.data.clone()).collect::<Vec<_>>(), data);
            assert_eq!(b.to_bytes().unwrap(), raw);
        }
    }

    #[test]
    fn size2_kept_while_unchanged_then_by_the_rule() {
        let (raw, _) = padded(Padding::Gap64);
        let mut b = Bundle::parse(&raw).unwrap();
        assert_eq!(b.entries[0].read_size2(), Some(36));
        b.entries[0].data = vec![9; 200];
        b.entries.push(BundleEntry::new("d", "T", vec![4; 80]));
        let again = Bundle::parse(&b.to_bytes().unwrap()).unwrap();
        // edited and new entries of a size2=minus64 bundle: size - 64; the others keep theirs
        let s2: Vec<Option<u32>> = again.entries.iter().map(BundleEntry::read_size2).collect();
        assert_eq!(s2, [Some(136), Some(0), Some(4936), Some(6), Some(16)]);
        // a zipped bundle: a RES-wrapped entry read with size - 64 keeps it; an edited one gets its size
        let mut z = Bundle::new(vec![BundleEntry::new("x", "ITexture", vec![0; 100])]);
        z.entries[0].read = Some((100, 36));
        let zb = Bundle::parse(&z.to_bytes().unwrap()).unwrap();
        assert_eq!(zb.entries[0].read_size2(), Some(36));
        let mut edited = zb;
        edited.entries[0].data.push(1);
        assert_eq!(edited.entries[0].size2(&edited.layout), 101);
    }

    #[test]
    fn stored_payload_starting_with_the_gzip_magic_stays_stored() {
        let raw = build(
            &[("g", "<non-resource>", b"\x1f\x8b\x08\x00ab"), ("h", "T", b"xyz")],
            false,
        );
        let b = Bundle::parse(&raw).unwrap();
        assert!(!b.layout.zipped);
        assert_eq!(b.entries[0].data, b"\x1f\x8b\x08\x00ab");
        assert_eq!(Bundle::parse(&b.to_bytes().unwrap()).unwrap(), b);
    }

    #[test]
    fn markers_and_lookup() {
        let raw = build(
            &[("A/x", "T", b"1"), ("A/Gone", DELETED, b""), ("a/X", "T", b"2")],
            true,
        );
        let mut b = Bundle::parse(&raw).unwrap();
        assert!(b.entries[1].is_deleted());
        assert_eq!(b.entry("a/x").map(|e| e.data.as_slice()), Some(&b"2"[..]));
        assert!(b.entry("a/gone").is_none());
        b.entry_mut("A/X").unwrap().data = b"3".to_vec();
        b.entries.push(BundleEntry::marker("B/Gone"));
        let again = Bundle::parse(&b.to_bytes().unwrap()).unwrap();
        let m = again.entries.last().unwrap();
        assert!(m.is_deleted() && m.flags == 0 && m.read_size2() == Some(0));
        assert_eq!(again.entry("a/x").map(|e| e.data.as_slice()), Some(&b"3"[..]));
    }
}
