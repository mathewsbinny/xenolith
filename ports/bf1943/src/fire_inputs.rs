//! The input action of BF1943's countermeasure-button weapons (round BF43-FIX-09).
//!
//! BF1943's Frostbite has no `FireInputAction`: a weapon firing marked `IsCounterMeasureWeapon` fires on the
//! countermeasure action. The Zero's and the Corsair's bombs (`zero_bombs_firing`, `corsair_bombs_firing`) are such
//! weapons: the Xbox data sets `IsCounterMeasureWeapon = true` on their `FiringFunctionData`, and the planes' HUD
//! hint names the bomb release `EIAFireCountermeasure` (`HintAction2`, `VH_BOMBRAID_FIRE`).
//!
//! BFBC2's `FiringFunctionData.FireLogic.FireInputAction` chooses the action. The WW2 rebuild's conversion left it at
//! `EiaUndefined` for the bombs, so no input released them. DICE's own countermeasure firings carry the action
//! explicitly: `Objects/Vehicles/Common/flares_firing` (`IsCounterMeasureWeapon = true`,
//! `FireInputAction = EiaFireCountermeasure`). [`fix_entry`] writes that action on every converted firing that is a
//! countermeasure weapon with no action; every other firing is left as it is.

use x360_frostbite::dbx::edit::{EditDbx, NodeId};
use x360_frostbite::dbx::{CONTAINER, NUMBERS, TEXT};
use x360_frostbite::fbrb::Bundle;

/// The action BFBC2 leaves undefined.
pub const UNDEFINED: &str = "EiaUndefined";
/// BF1943's action for a countermeasure weapon, as BFBC2 names it.
pub const COUNTERMEASURE: &str = "EiaFireCountermeasure";

/// One firing given its action: the entry and the instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixed {
    /// The bundle entry.
    pub entry: String,
    /// The `FiringFunctionData` instance's GUID.
    pub guid: String,
}

/// A two-byte boolean field that is set.
fn is_true(d: &EditDbx, n: NodeId) -> bool {
    !matches!(d.kind(n), CONTAINER | TEXT | NUMBERS) && d.raw(n).get(1) == Some(&1)
}

/// The `FireLogic.FireInputAction` field of a firing function, when it is a text field.
fn fire_input(d: &EditDbx, inst: NodeId) -> Option<NodeId> {
    let logic = d.child(inst, b"FireLogic")?;
    d.child(logic, b"FireInputAction").filter(|&f| d.kind(f) == TEXT)
}

/// A fixed partition and the guids of the instances changed.
pub type FixedDbx = (Vec<u8>, Vec<String>);

/// A converted DBX partition with every countermeasure firing given [`COUNTERMEASURE`]: the new bytes and the
/// instances changed, `None` when nothing needs it (any other partition, or one already right).
///
/// # Errors
/// The partition does not parse or write.
pub fn fix_dbx(data: &[u8]) -> Result<Option<FixedDbx>, String> {
    if !x360_frostbite::dbx::is_binary(data) {
        return Ok(None);
    }
    let mut d = EditDbx::parse(data).map_err(|e| e.to_string())?;
    let mut changed = Vec::new();
    for inst in d.of_type(b".FiringFunctionData") {
        let counter = d.child(inst, b"IsCounterMeasureWeapon").is_some_and(|f| is_true(&d, f));
        let Some(field) = fire_input(&d, inst) else { continue };
        if !counter || d.text(field) != Some(UNDEFINED.as_bytes()) {
            continue;
        }
        d.set_text(field, COUNTERMEASURE.as_bytes())
            .map_err(|e| e.to_string())?;
        changed.push(String::from_utf8_lossy(d.attr(inst, b"guid").unwrap_or_default()).into_owned());
    }
    if changed.is_empty() {
        return Ok(None);
    }
    Ok(Some((d.write().map_err(|e| e.to_string())?, changed)))
}

/// A `*firing*.dbx` entry (any case).
fn is_firing_partition(name: &str) -> bool {
    std::path::Path::new(name)
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("dbx"))
        && name.to_ascii_lowercase().contains("firing")
}

/// [`fix_dbx`] on every weapon-firing partition of a bundle (entries named `*firing*.dbx`), in place.
///
/// # Errors
/// A partition that does not parse or write, named.
pub fn fix_bundle(b: &mut Bundle) -> Result<Vec<Fixed>, String> {
    let mut out = Vec::new();
    for e in &mut b.entries {
        if !is_firing_partition(&e.name) {
            continue;
        }
        if let Some((bytes, guids)) = fix_dbx(&e.data).map_err(|err| format!("{}: {err}", e.name))? {
            e.data = bytes;
            out.extend(guids.into_iter().map(|guid| Fixed {
                entry: e.name.clone(),
                guid,
            }));
        }
    }
    Ok(out)
}

/// The firings of a bundle with their `FireInputAction` and countermeasure flag: `(entry, action, countermeasure)`,
/// for a read-back.
///
/// # Errors
/// A partition that does not parse, named.
pub fn read_back(b: &Bundle) -> Result<Vec<(String, String, bool)>, String> {
    let mut out = Vec::new();
    for e in &b.entries {
        if !is_firing_partition(&e.name) || !x360_frostbite::dbx::is_binary(&e.data) {
            continue;
        }
        let d = EditDbx::parse(&e.data).map_err(|err| format!("{}: {err}", e.name))?;
        for inst in d.of_type(b".FiringFunctionData") {
            let counter = d.child(inst, b"IsCounterMeasureWeapon").is_some_and(|f| is_true(&d, f));
            if let Some(f) = fire_input(&d, inst) {
                let action = String::from_utf8_lossy(d.text(f).unwrap_or_default()).into_owned();
                out.push((e.name.clone(), action, counter));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, reason = "test fixtures")]

    use super::*;
    use x360_frostbite::dbx::{self, DbxFile, Element};
    use x360_frostbite::fbrb::BundleEntry;

    /// A converted firing partition: a `FiringFunctionData` with `FireLogic.FireInputAction` and the flag.
    fn firing(action: &str, counter: bool) -> Vec<u8> {
        let mut f = DbxFile::default();
        let act = Element::text(&mut f, "field", &[("name", "FireInputAction")], action);
        let order = Element::text(&mut f, "field", &[("name", "OrderInputAction")], "EiaOrder");
        let logic = Element::container(&mut f, "complex", &[("name", "FireLogic")], vec![act, order]);
        let flag = Element::scalar(
            &mut f,
            "field",
            6,
            &[("name", "IsCounterMeasureWeapon")],
            [0, u8::from(counter)],
        );
        let inst = Element::container(
            &mut f,
            "instance",
            &[
                ("guid", "9E31C200-D49B-4836-A714-4A30895E056F"),
                ("type", "GameSharedResources.FiringFunctionData"),
            ],
            vec![logic, flag],
        );
        let part = Element::container(
            &mut f,
            "partition",
            &[("guid", "37C12F8A-B0BC-4052-9DB8-855AE61E2B86")],
            vec![inst],
        );
        f.roots.push(part);
        dbx::write(&f).unwrap()
    }

    fn action_of(data: &[u8]) -> String {
        let d = EditDbx::parse(data).unwrap();
        let inst = d.of_type(b".FiringFunctionData")[0];
        String::from_utf8_lossy(d.text(fire_input(&d, inst).unwrap()).unwrap()).into_owned()
    }

    #[test]
    fn a_countermeasure_weapon_without_an_action_fires_on_the_countermeasure_action() {
        let (bytes, guids) = fix_dbx(&firing("EiaUndefined", true)).unwrap().unwrap();
        assert_eq!(action_of(&bytes), COUNTERMEASURE);
        assert_eq!(guids, ["9E31C200-D49B-4836-A714-4A30895E056F"]);
        // the order action beside it is kept, and a second pass changes nothing
        let d = EditDbx::parse(&bytes).unwrap();
        let inst = d.of_type(b".FiringFunctionData")[0];
        let logic = d.child(inst, b"FireLogic").unwrap();
        assert_eq!(
            d.text(d.child(logic, b"OrderInputAction").unwrap()),
            Some(&b"EiaOrder"[..])
        );
        assert!(fix_dbx(&bytes).unwrap().is_none());
    }

    #[test]
    fn other_firings_keep_their_action() {
        // DICE's own: a gun on EiaFire, a smoke launcher (countermeasure) on EiaAltFire, an undefined non-countermeasure
        for (action, counter) in [
            ("EiaFire", false),
            ("EiaAltFire", true),
            ("EiaUndefined", false),
            ("EiaFire", true),
        ] {
            assert!(
                fix_dbx(&firing(action, counter)).unwrap().is_none(),
                "{action} {counter}"
            );
        }
        assert!(fix_dbx(b"not a dbx").unwrap().is_none());
    }

    #[test]
    fn the_bundle_pass_touches_only_firings() {
        let mut b = Bundle::new(vec![
            BundleEntry::new(
                "Objects/Vehicles/Beach/jap_zero_fighter/zero_bombs_firing.dbx",
                "<non-resource>",
                firing("EiaUndefined", true),
            ),
            BundleEntry::new(
                "Objects/Vehicles/Beach/jap_zero_fighter/zero_firing.dbx",
                "<non-resource>",
                firing("EiaFire", false),
            ),
            BundleEntry::new(
                "Objects/x/not_a_weapon.dbx",
                "<non-resource>",
                firing("EiaUndefined", true),
            ),
        ]);
        let before = b.entries.clone();
        let fixed = fix_bundle(&mut b).unwrap();
        assert_eq!(fixed.len(), 1);
        assert_eq!(
            fixed[0].entry,
            "Objects/Vehicles/Beach/jap_zero_fighter/zero_bombs_firing.dbx"
        );
        assert_eq!(b.entries[1], before[1]);
        assert_eq!(b.entries[2], before[2]);
        let back = read_back(&b).unwrap();
        assert_eq!(back[0].1, COUNTERMEASURE);
        assert_eq!(back[1].1, "EiaFire");
        assert_eq!(fix_bundle(&mut b).unwrap(), Vec::new());
    }
}
