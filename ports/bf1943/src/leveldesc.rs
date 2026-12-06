//! A ported level's own title on its registered description (round BF43-FIX-06).
//!
//! `register-level` clones a BFBC2 donor description (`MP_012CQ`, Port Valdez) for each BF1943 level, so the
//! loading screen read `Description.Name = MP_012_NAME` ("PORT VALDEZ"). BF1943's own descriptions
//! (`levels/<lv>_description.dbx` in each level's Xbox `ui/multiplayer-00.fbrb`) name the level `CORALSEA2`,
//! `GUADALCANAL2`, `IWOJIMA2` and `WAKEISLAND2` (keys the installed localization holds) with an empty
//! `Description`. [`own_names`] reads them there and [`set_names`] writes them over the donor's.

use std::path::Path;

use x360_frostbite::dbx::TEXT;
use x360_frostbite::dbx::edit::{EditDbx, NodeId};

type R<T> = Result<T, String>;

/// A level description's own text keys: `Description.Name` and `Description.Description`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Names {
    /// The title's localization key.
    pub name: String,
    /// The description's key (empty in BF1943's).
    pub description: String,
}

/// The `Description` complexes of a partition's `LevelDescriptionAsset` instances.
fn descriptions(d: &EditDbx) -> Vec<NodeId> {
    d.of_type(b".LevelDescriptionAsset")
        .into_iter()
        .filter_map(|inst| d.child(inst, b"Description"))
        .filter(|&c| d.is_container(c))
        .collect()
}

fn text_of(d: &EditDbx, parent: NodeId, field: &[u8]) -> Option<String> {
    let f = d.child(parent, field)?;
    (d.kind(f) == TEXT).then(|| String::from_utf8_lossy(d.text(f).unwrap_or_default()).into_owned())
}

/// The level's own description partition: the file itself (a `.dbx`), or `levels/<level>_description.dbx` of a
/// bundle (any other path), matched without case.
///
/// # Errors
/// The file does not read, the bundle does not parse, or it holds no such entry.
pub fn read_source(path: &Path, level: &str) -> R<Vec<u8>> {
    let raw = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dbx")) {
        return Ok(raw);
    }
    let b = x360_frostbite::fbrb::Bundle::parse(&raw).map_err(|e| format!("{}: {e}", path.display()))?;
    let want = format!("levels/{}_description.dbx", level.to_ascii_lowercase());
    b.entries
        .into_iter()
        .find(|e| e.name.replace('\\', "/").eq_ignore_ascii_case(&want))
        .map(|e| e.data)
        .ok_or_else(|| format!("{}: no {want}", path.display()))
}

/// The `Description.Name` / `Description` of a level description partition (the first `LevelDescriptionAsset`).
///
/// # Errors
/// Not a DBX partition, or no `LevelDescriptionAsset` with a text `Name`.
pub fn own_names(dbx: &[u8]) -> R<Names> {
    let d = EditDbx::parse(dbx).map_err(|e| e.to_string())?;
    let desc = descriptions(&d)
        .into_iter()
        .next()
        .ok_or("no LevelDescriptionAsset.Description")?;
    let name = text_of(&d, desc, b"Name")
        .filter(|n| !n.is_empty())
        .ok_or("no Description.Name")?;
    Ok(Names {
        name,
        description: text_of(&d, desc, b"Description").unwrap_or_default(),
    })
}

/// Writes `names` into every `LevelDescriptionAsset.Description` of a partition; whether anything changed.
///
/// # Errors
/// No description to write, or a field that is not text.
pub fn set_names(d: &mut EditDbx, names: &Names) -> R<bool> {
    let descs = descriptions(d);
    if descs.is_empty() {
        return Err("no LevelDescriptionAsset.Description".into());
    }
    let mut changed = false;
    for desc in descs {
        for (field, value) in [(&b"Name"[..], &names.name), (&b"Description"[..], &names.description)] {
            let f = d
                .child(desc, field)
                .ok_or_else(|| format!("no Description.{}", String::from_utf8_lossy(field)))?;
            if d.text(f) != Some(value.as_bytes()) {
                d.set_text(f, value.as_bytes()).map_err(|e| e.to_string())?;
                changed = true;
            }
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::indexing_slicing,
        clippy::many_single_char_names,
        reason = "test fixtures"
    )]

    use super::*;
    use x360_frostbite::dbx::{self, DbxFile, Element};

    fn desc(name: &str, description: &str) -> Vec<u8> {
        let mut f = DbxFile::default();
        let n = Element::text(&mut f, "field", &[("name", "Name")], name);
        let d = Element::text(&mut f, "field", &[("name", "Description")], description);
        let c = Element::container(&mut f, "complex", &[("name", "Description")], vec![n, d]);
        let top = Element::text(&mut f, "field", &[("name", "Name")], "Levels/Wake_island_s_description");
        let inst = Element::container(
            &mut f,
            "instance",
            &[
                ("guid", "2F57AA5F-71D6-3617-1B48-9E715224FC16"),
                ("type", "GameSharedResources.LevelDescriptionAsset"),
            ],
            vec![top, c],
        );
        let p = Element::container(
            &mut f,
            "partition",
            &[("guid", "2F57AA5F-71D6-3617-1B48-9E715224FC16")],
            vec![inst],
        );
        f.roots.push(p);
        dbx::write(&f).unwrap()
    }

    #[test]
    fn the_donor_title_gives_way_to_the_levels_own() {
        let own = own_names(&desc("WAKEISLAND2", "")).unwrap();
        assert_eq!(
            own,
            Names {
                name: "WAKEISLAND2".into(),
                description: String::new()
            }
        );
        let mut d = EditDbx::parse(&desc("MP_012_NAME", "MP_012_DESC")).unwrap();
        assert!(set_names(&mut d, &own).unwrap());
        let back = own_names(&d.write().unwrap()).unwrap();
        assert_eq!(back, own);
        // the asset's own Name (its path) is not the description's
        let d2 = EditDbx::parse(&d.write().unwrap()).unwrap();
        let inst = d2.of_type(b".LevelDescriptionAsset")[0];
        assert_eq!(
            d2.text(d2.child(inst, b"Name").unwrap()),
            Some(&b"Levels/Wake_island_s_description"[..])
        );
        let mut d3 = EditDbx::parse(&d.write().unwrap()).unwrap();
        assert!(!set_names(&mut d3, &own).unwrap(), "idempotent");
        assert!(own_names(b"not a dbx").is_err());
    }
}
