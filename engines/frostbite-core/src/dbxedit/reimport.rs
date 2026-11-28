//! DbxEdit's XML edited as text and written back to binary (round XM3, xenolith's callers): `DbxEdit xml`, a text
//! edit, then `DbxEdit import --like <the original>`. The original types every value (DBX-IMP-1): an unchanged value
//! keeps its exact bytes, a changed one takes the original's type, a new element is typed from the original's fields
//! of the same name, and the string table, the header's kept word and each container's flag byte stay as they were.
//! So a text of digits stays a text, `true` stays a text where the original has one, a 2- or 8-byte number keeps its
//! size, and a float is never read back as an integer.
//!
//! ```
//! use frostbite_core::dbx::{self, DbxFile, Element};
//! use frostbite_core::dbxedit;
//!
//! let mut f = DbxFile::default();
//! let a = Element::text(&mut f, "field", &[("name", "Label")], "42");
//! let b = Element::numbers(&mut f, "field", &[("name", "Half")], 4, &0.5f32.to_be_bytes());
//! let inst = Element::container(&mut f, "instance", &[("guid", "AB"), ("type", "X.Thing")], vec![a, b]);
//! let part = Element::container(&mut f, "partition", &[("guid", "CD")], vec![inst]);
//! f.roots.push(part);
//! let original = dbx::write(&f)?;
//! let xml = dbx::to_xml(&original)?.replace(">0.5<", ">0.25<");
//! let (bytes, report) = dbxedit::reimport(&xml, &original).expect("imported");
//! assert_eq!((report.kept, report.changed), (1, 1));
//! let back = dbx::to_xml(&bytes)?;
//! assert!(back.contains(">42</field>") && back.contains(">0.25</field>"));
//! assert_eq!(dbx::parse(&bytes)?.roots[0].children()[0].children()[0].kind, dbx::TEXT);
//! # Ok::<(), dbx::DbxError>(())
//! ```

use super::fault::Result;
use super::file::{read, serialize};
use super::import::{ImportReport, import};

/// `xml` (DbxEdit's XML of `original`, edited) written as a binary `.dbx` typed by `original` ([`import`] with the
/// original as the reference, then [`serialize`]), with what the import kept, changed and guessed.
///
/// # Errors
/// The original cannot be read, the XML cannot be read, or a value does not fit its type.
pub fn reimport(xml: &str, original: &[u8]) -> Result<(Vec<u8>, ImportReport)> {
    let reference = read(original)?;
    let (file, report) = import(|| Ok(xml.to_owned()), "<xml>", Some(&reference), &[])?;
    Ok((serialize(&file)?, report))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;
    use crate::dbx::{self, DbxFile, Element};

    fn original() -> Vec<u8> {
        let mut f = DbxFile::default();
        let kids = vec![
            Element::text(&mut f, "field", &[("name", "Label")], "42"),
            Element::text(&mut f, "field", &[("name", "Flag")], "true"),
            Element::text(&mut f, "field", &[("name", "Path")], "1/2/3"),
            Element::text(&mut f, "field", &[("name", "Spaced")], "  padded  "),
            Element::numbers(&mut f, "field", &[("name", "Wide")], 8, &1.5f64.to_be_bytes()),
            Element::numbers(&mut f, "field", &[("name", "Short")], 2, &7i16.to_be_bytes()),
            Element::scalar(&mut f, "field", 6, &[("name", "Enabled")], [1, 1]),
            Element::scalar(&mut f, "field", 6, &[("name", "Byte")], [1, 5]),
        ];
        let inst = Element::container(&mut f, "instance", &[("guid", "AB"), ("type", "X.Thing")], kids);
        let part = Element::container(&mut f, "partition", &[("guid", "CD")], vec![inst]);
        f.roots.push(part);
        dbx::write(&f).unwrap()
    }

    /// The cases xenolith's own `from_xml` got wrong (XM3's corruption.json, synthetic): an unedited XML gives the
    /// original back byte for byte.
    #[test]
    fn unedited_xml_gives_the_original_bytes() {
        let o = original();
        let (bytes, report) = reimport(&dbx::to_xml(&o).unwrap(), &o).unwrap();
        assert_eq!(bytes, o);
        assert_eq!((report.changed, report.added, report.removed), (0, 0, 0));
    }

    #[test]
    fn edited_values_keep_their_kinds_and_sizes() {
        let o = original();
        let xml = dbx::to_xml(&o)
            .unwrap()
            .replace(">42<", ">43<")
            .replace(">1.5<", ">2.5<")
            .replace(">7<", ">8<");
        let (bytes, _) = reimport(&xml, &o).unwrap();
        let f = dbx::parse(&bytes).unwrap();
        let kinds: Vec<(u8, Vec<u8>)> = f.roots[0].children()[0]
            .children()
            .iter()
            .map(|e| (e.kind, e.raw().to_vec()))
            .collect();
        assert_eq!(kinds[0].0, dbx::TEXT);
        assert_eq!(
            kinds[4],
            (dbx::NUMBERS, [&[1u8, 8][..], &2.5f64.to_be_bytes()].concat())
        );
        assert_eq!(kinds[5], (dbx::NUMBERS, vec![1, 2, 0, 8]));
        assert_eq!(kinds[6], (6, vec![1, 1]));
        assert_eq!(kinds[7], (6, vec![1, 5]));
        assert!(dbx::to_xml(&bytes).unwrap().contains(">43</field>"));
    }
}
