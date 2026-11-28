//! Frostbite 1 / 1.5 file formats: the bfbc2-tool-suite's proven readers and writers (its `bc2-formats` crate),
//! moved here in round XM3 so that xenolith and its users read and write bundles and partitions by the same rules
//! (the suite's normative spec, `spec/formats/fbrb.md`, `dbx.md`, `apt.md`, `bigf.md`).
//!
//! The modules are the suite's, unchanged but for the crate name: their documentation still names the suite's Python
//! references and tests, which is where each rule was proven. New here: [`fbrb::Bundle`] (a bundle held in memory and
//! written back in the layout it had) and [`dbxedit::reimport`] (DbxEdit's XML back to binary, typed by the original).
//!
//! - [`fbrb`]: `.fbrb` bundles: the header's entries, any entry's data, the packer (DICE's padded layouts, the size2
//!   rules, zlib's deflate ported byte for byte: [`zlib`]), the manifest of an unpacked folder.
//! - [`dbx`]: binary `.dbx` partitions: the element tree, the readable XML (identical to `DbxEdit xml`), values, a
//!   writer, and [`dbx::edit::EditDbx`] (edited in place, written back byte for byte).
//! - [`dbxedit`]: DbxEdit's model and commands (edits, import of its XML against the original, export, check).
//! - [`xmlinst`]: the `<instance>` elements of a partition's XML and their fields' references.
//! - [`apt`], [`aptmodel`], [`aptscan`], [`bigf`]: EA APT UI movies and their BIGF archives.
//!
//! ```
//! use frostbite_core::dbx::{self, DbxFile, Element};
//!
//! let mut file = DbxFile::default();
//! let name = Element::text(&mut file, "field", &[("name", "Name")], "MP_005");
//! file.roots.push(name);
//! let bytes = dbx::write(&file)?;
//! assert_eq!(dbx::to_xml(&bytes)?, "<?xml version=\"1.0\"?>\r\n<field name=\"Name\">MP_005</field>\r\n");
//! assert_eq!(dbx::parse(&bytes)?.roots.len(), 1);
//! # Ok::<(), dbx::DbxError>(())
//! ```
#![deny(unsafe_code)]

pub mod apt;
pub mod aptmodel;
pub mod aptscan;
pub mod bigf;
pub mod dbx;
pub mod dbxedit;
pub mod fbrb;
pub mod varint;
pub mod xmlinst;
pub mod zlib;

/// The number of worker threads the batch functions ([`dbx::parse_all`], [`dbx::to_xml_all`]) use: rayon's global
/// pool, `RAYON_NUM_THREADS` or else one per logical core.
#[must_use]
pub fn threads() -> usize {
    rayon::current_num_threads()
}

#[cfg(test)]
mod tests {
    #[test]
    fn at_least_one_thread() {
        assert!(super::threads() >= 1);
    }
}
