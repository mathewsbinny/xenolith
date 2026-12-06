//! The input action of BF1943's countermeasure-button weapons (round BF43-FIX-09).
//!
//! BF1943's Frostbite has no `FireInputAction`: a weapon firing marked `IsCounterMeasureWeapon` fires on the
//! countermeasure button, every other one on the trigger. DICE's Xbox data (`levels-common-00` and the four levels'
//! `reduced-level-00`): no `FiringFunctionData` carries a `FireInputAction`, and three set `IsCounterMeasureWeapon`:
//! - the Zero's and the Corsair's bombs (`zero_bombs_firing`, `corsair_bombs_firing`; the planes' hint names the
//!   release `EIAFireCountermeasure`, `VH_BOMBRAID_FIRE`);
//! - the Sherman's coaxial MG (`m4-sherman_coax-mg_firing`; the turret's hint is `EIAFireCountermeasure`,
//!   `VH_TANK_COAX`).
//!
//! BFBC2's `FiringFunctionData.FireLogic.FireInputAction` chooses the action, and the seat's input mapping decides
//! which button reaches it. The WW2 rebuild's conversion (the retired Python `dbxport`'s template fill) left the
//! bombs on `EiaUndefined`, so no input released them, and put the coax on `EiaFire`, so it fired with the cannon.
//! DICE's BFBC2 data never pairs `IsCounterMeasureWeapon` with either action. DICE's own countermeasure-button
//! weapons (census of stock `mp_common` and `mp2_common`) are:
//! - aircraft: `Objects/Vehicles/Common/flares_firing` on `EiaFireCountermeasure`, the action
//!   `BFBC2AirInputMapping` gives the countermeasure concept;
//! - land vehicles: `smoke_launcher_Firing` (and `tank_coax_firing`) on `EiaAltFire`. `BFBC2VehicleInputMapping` has
//!   no countermeasure action and gives `EiaAltFire` to `ConceptZoom`, which bfo's BF1943 land layout puts on RB,
//!   BF1943's tank countermeasure button.
//!
//! [`fix_bundle`] gives every converted countermeasure firing (on `EiaUndefined` or `EiaFire`) the action of the seats
//! that mount it: [`COUNTERMEASURE`] when every vehicle in the bundle that mounts it is flown on
//! `BFBC2AirInputMapping`, [`ALT_FIRE`] when none is. A firing that no vehicle of the bundle mounts, or that is
//! mounted on both kinds of seat, is left as it is and reported. Every other firing is left as it is.

use std::collections::{BTreeSet, HashMap};

use x360_frostbite::dbx::edit::{EditDbx, NodeId};
use x360_frostbite::dbx::{CONTAINER, NUMBERS, TEXT};
use x360_frostbite::fbrb::Bundle;

/// The action BFBC2 leaves undefined.
pub const UNDEFINED: &str = "EiaUndefined";
/// The trigger: the action the conversion's template gave the Sherman's coax.
pub const FIRE: &str = "EiaFire";
/// BF1943's countermeasure button on an aircraft seat, as BFBC2 names it (DICE's `flares_firing`).
pub const COUNTERMEASURE: &str = "EiaFireCountermeasure";
/// BF1943's countermeasure button on a land seat: DICE's `smoke_launcher_Firing` / `tank_coax_firing` action.
pub const ALT_FIRE: &str = "EiaAltFire";

/// An aircraft seat's input mapping (`input/inputmappings/bfbc2airinputmapping/<guid>`).
const AIR_MAPPING: &[u8] = b"bfbc2airinputmapping";

/// The kind of seat a weapon is mounted on, by its `PlayerEntryComponentData.InputMapping`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Seat {
    /// `BFBC2AirInputMapping`.
    Air,
    /// Any other vehicle mapping (`BFBC2VehicleInputMapping`, `BFBC2GunnerInputMapping`).
    Land,
}

impl Seat {
    /// The BFBC2 action of BF1943's countermeasure button on this kind of seat.
    #[must_use]
    pub const fn countermeasure_action(self) -> &'static str {
        match self {
            Self::Air => COUNTERMEASURE,
            Self::Land => ALT_FIRE,
        }
    }
}

/// One firing given its action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixed {
    /// The bundle entry.
    pub entry: String,
    /// The `FiringFunctionData` instance's GUID.
    pub guid: String,
    /// The action it had.
    pub from: String,
    /// The action written.
    pub to: &'static str,
}

/// A countermeasure firing with a converted action that was left as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unresolved {
    /// The bundle entry.
    pub entry: String,
    /// The `FiringFunctionData` instance's GUID.
    pub guid: String,
    /// Its action.
    pub action: String,
    /// The seat kinds found (empty: no vehicle of the bundle mounts it).
    pub seats: Vec<Seat>,
}

/// What [`fix_bundle`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// The firings changed.
    pub fixed: Vec<Fixed>,
    /// The countermeasure firings with a converted action that were left as they are.
    pub unresolved: Vec<Unresolved>,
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

/// Whether a firing function is a countermeasure weapon.
fn is_countermeasure(d: &EditDbx, inst: NodeId) -> bool {
    d.child(inst, b"IsCounterMeasureWeapon").is_some_and(|f| is_true(d, f))
}

/// An action the conversion's template filled in for a countermeasure firing (DICE never pairs one with these).
fn is_converted(action: &[u8]) -> bool {
    action == UNDEFINED.as_bytes() || action == FIRE.as_bytes()
}

/// A partition key: an entry name or a reference's partition path, lower-case, without `.dbx`.
fn key(path: &str) -> String {
    let l = path.to_ascii_lowercase();
    match l.strip_suffix(".dbx") {
        Some(s) => s.to_owned(),
        None => l,
    }
}

/// Whether `hay` holds `needle`.
fn holds(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// One change: the instance's GUID, the action it had, the action written.
pub type Change = (String, String, &'static str);

/// A changed partition's bytes and its changes.
pub type FixedDbx = (Vec<u8>, Vec<Change>);

/// A converted DBX partition with every countermeasure firing on a converted action given `seat`'s action: the new
/// bytes and the changes, `None` when nothing needs it (no such firing, or no `seat`).
///
/// # Errors
/// The partition does not parse or write.
pub fn fix_dbx(data: &[u8], seat: Option<Seat>) -> Result<Option<FixedDbx>, String> {
    let Some(seat) = seat else { return Ok(None) };
    if !x360_frostbite::dbx::is_binary(data) {
        return Ok(None);
    }
    let mut d = EditDbx::parse(data).map_err(|e| e.to_string())?;
    let to = seat.countermeasure_action();
    let mut changed = Vec::new();
    for inst in d.of_type(b".FiringFunctionData") {
        let Some(field) = fire_input(&d, inst) else { continue };
        let from = d.text(field).unwrap_or_default().to_vec();
        if !is_countermeasure(&d, inst) || !is_converted(&from) {
            continue;
        }
        d.set_text(field, to.as_bytes()).map_err(|e| e.to_string())?;
        changed.push((
            String::from_utf8_lossy(d.attr(inst, b"guid").unwrap_or_default()).into_owned(),
            String::from_utf8_lossy(&from).into_owned(),
            to,
        ));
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

/// The seat kinds of each weapon-firing partition the bundle's vehicles mount: every partition with
/// `PlayerEntryComponentData` seats gives its seats' kinds to each `WeaponComponentData.WeaponFiring` it references
/// (keyed by the firing partition's lower-case path).
///
/// # Errors
/// A vehicle partition that does not parse, named.
pub fn seats_of(b: &Bundle) -> Result<HashMap<String, BTreeSet<Seat>>, String> {
    let mut out: HashMap<String, BTreeSet<Seat>> = HashMap::new();
    for e in &b.entries {
        if !x360_frostbite::dbx::is_binary(&e.data)
            || !holds(&e.data, b"PlayerEntryComponentData")
            || !holds(&e.data, b"WeaponComponentData")
        {
            continue;
        }
        let d = EditDbx::parse(&e.data).map_err(|err| format!("{}: {err}", e.name))?;
        let kinds: BTreeSet<Seat> = d
            .of_type(b".PlayerEntryComponentData")
            .into_iter()
            .filter_map(|p| d.child(p, b"InputMapping"))
            .filter_map(|m| d.attr(m, b"ref"))
            .map(|r| {
                if holds(&r.to_ascii_lowercase(), AIR_MAPPING) {
                    Seat::Air
                } else {
                    Seat::Land
                }
            })
            .collect();
        if kinds.is_empty() {
            continue;
        }
        for w in d.of_type(b".WeaponComponentData") {
            let Some(r) = d.child(w, b"WeaponFiring").and_then(|f| d.attr(f, b"ref")) else {
                continue;
            };
            let r = String::from_utf8_lossy(r);
            // `<partition path>/<instance guid>`: the partition is the path without its last part
            let Some((part, _)) = r.rsplit_once('/') else { continue };
            out.entry(key(part)).or_default().extend(kinds.iter().copied());
        }
    }
    Ok(out)
}

/// The countermeasure firings of a partition on a converted action: `(guid, action)`.
fn converted_countermeasures(data: &[u8]) -> Result<Vec<(String, String)>, String> {
    if !x360_frostbite::dbx::is_binary(data) {
        return Ok(Vec::new());
    }
    let d = EditDbx::parse(data).map_err(|e| e.to_string())?;
    Ok(d.of_type(b".FiringFunctionData")
        .into_iter()
        .filter(|&i| is_countermeasure(&d, i))
        .filter_map(|i| {
            let a = d.text(fire_input(&d, i)?)?;
            is_converted(a).then(|| {
                (
                    String::from_utf8_lossy(d.attr(i, b"guid").unwrap_or_default()).into_owned(),
                    String::from_utf8_lossy(a).into_owned(),
                )
            })
        })
        .collect())
}

/// [`fix_dbx`] on every weapon-firing partition of a bundle (entries named `*firing*.dbx`), in place, with the one
/// seat kind [`seats_of`] finds for it.
///
/// # Errors
/// A partition that does not parse or write, named.
pub fn fix_bundle(b: &mut Bundle) -> Result<Report, String> {
    let seats = seats_of(b)?;
    let mut rep = Report::default();
    for e in &mut b.entries {
        if !is_firing_partition(&e.name) {
            continue;
        }
        let kinds: Vec<Seat> = seats.get(&key(&e.name)).map_or_default(|s| s.iter().copied().collect());
        let seat = match kinds.as_slice() {
            [one] => Some(*one),
            _ => None,
        };
        if seat.is_none() {
            for (guid, action) in converted_countermeasures(&e.data).map_err(|err| format!("{}: {err}", e.name))? {
                rep.unresolved.push(Unresolved {
                    entry: e.name.clone(),
                    guid,
                    action,
                    seats: kinds.clone(),
                });
            }
            continue;
        }
        if let Some((bytes, changes)) = fix_dbx(&e.data, seat).map_err(|err| format!("{}: {err}", e.name))? {
            e.data = bytes;
            rep.fixed.extend(changes.into_iter().map(|(guid, from, to)| Fixed {
                entry: e.name.clone(),
                guid,
                from,
                to,
            }));
        }
    }
    Ok(rep)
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
            if let Some(f) = fire_input(&d, inst) {
                let action = String::from_utf8_lossy(d.text(f).unwrap_or_default()).into_owned();
                out.push((e.name.clone(), action, is_countermeasure(&d, inst)));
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

    /// A converted vehicle partition: one seat on `mapping`, one weapon for each firing partition path.
    fn vehicle(mapping: &str, firings: &[&str]) -> Vec<u8> {
        let mut f = DbxFile::default();
        let mref = format!("input/inputmappings/{mapping}/a67cdf7a-94e4-435d-b072-85a622ddb7ed");
        let m = Element::text(&mut f, "field", &[("ref", mref.as_str()), ("name", "InputMapping")], "");
        let seat = Element::container(
            &mut f,
            "instance",
            &[
                ("guid", "6EAEEEE2-CB05-47CF-B7CB-B16CF7E233C6"),
                ("type", "GameSharedResources.PlayerEntryComponentData"),
            ],
            vec![m],
        );
        let mut kids = vec![seat];
        for (i, p) in firings.iter().enumerate() {
            let fref = format!("{p}/09b4c050-4704-4202-ad9f-aea4ab8f3fe{i}");
            let guid = format!("75C16E76-6F0B-4477-AFDE-B2B16FC1577{i}");
            let r = Element::text(&mut f, "field", &[("ref", fref.as_str()), ("name", "WeaponFiring")], "");
            kids.push(Element::container(
                &mut f,
                "instance",
                &[
                    ("guid", guid.as_str()),
                    ("type", "GameSharedResources.WeaponComponentData"),
                ],
                vec![r],
            ));
        }
        let part = Element::container(
            &mut f,
            "partition",
            &[("guid", "11111111-B0BC-4052-9DB8-855AE61E2B86")],
            kids,
        );
        f.roots.push(part);
        dbx::write(&f).unwrap()
    }

    fn entry(name: &str, data: Vec<u8>) -> BundleEntry {
        BundleEntry::new(name, "<non-resource>", data)
    }

    fn action_of(data: &[u8]) -> String {
        let d = EditDbx::parse(data).unwrap();
        let inst = d.of_type(b".FiringFunctionData")[0];
        String::from_utf8_lossy(d.text(fire_input(&d, inst).unwrap()).unwrap()).into_owned()
    }

    #[test]
    fn a_countermeasure_weapon_takes_its_seats_countermeasure_action() {
        for (from, seat, to) in [
            ("EiaUndefined", Seat::Air, COUNTERMEASURE),
            ("EiaFire", Seat::Land, ALT_FIRE),
            ("EiaUndefined", Seat::Land, ALT_FIRE),
            ("EiaFire", Seat::Air, COUNTERMEASURE),
        ] {
            let (bytes, changes) = fix_dbx(&firing(from, true), Some(seat)).unwrap().unwrap();
            assert_eq!(action_of(&bytes), to);
            assert_eq!(
                changes,
                [("9E31C200-D49B-4836-A714-4A30895E056F".to_owned(), from.to_owned(), to)]
            );
            // the order action beside it is kept, and a second pass changes nothing
            let d = EditDbx::parse(&bytes).unwrap();
            let inst = d.of_type(b".FiringFunctionData")[0];
            let logic = d.child(inst, b"FireLogic").unwrap();
            assert_eq!(
                d.text(d.child(logic, b"OrderInputAction").unwrap()),
                Some(&b"EiaOrder"[..])
            );
            assert!(fix_dbx(&bytes, Some(seat)).unwrap().is_none());
        }
        // no seat known: nothing changes
        assert!(fix_dbx(&firing("EiaUndefined", true), None).unwrap().is_none());
    }

    #[test]
    fn other_firings_keep_their_action() {
        // DICE's own: a gun on EiaFire, a smoke launcher (countermeasure) on EiaAltFire, flares on
        // EiaFireCountermeasure; and an undefined firing that is no countermeasure
        for (action, counter) in [
            ("EiaFire", false),
            ("EiaAltFire", true),
            ("EiaFireCountermeasure", true),
            ("EiaUndefined", false),
        ] {
            for seat in [Seat::Air, Seat::Land] {
                assert!(
                    fix_dbx(&firing(action, counter), Some(seat)).unwrap().is_none(),
                    "{action} {counter} {seat:?}"
                );
            }
        }
        assert!(fix_dbx(b"not a dbx", Some(Seat::Air)).unwrap().is_none());
    }

    #[test]
    fn the_bundle_pass_uses_the_mounting_vehicles_seats() {
        let zero = "Objects/Vehicles/Beach/jap_zero_fighter/";
        let sherman = "Objects/vehicles/beach/M4-Sherman/";
        let mut b = Bundle::new(vec![
            entry(&format!("{zero}zero_bombs_firing.dbx"), firing("EiaUndefined", true)),
            entry(&format!("{zero}zero_firing.dbx"), firing("EiaFire", false)),
            entry(
                &format!("{sherman}m4-sherman_coax-mg_firing.dbx"),
                firing("EiaFire", true),
            ),
            entry(
                &format!("{sherman}m4-sherman_cannon_firing.dbx"),
                firing("EiaFire", false),
            ),
            // a countermeasure firing no vehicle mounts, and one mounted on both kinds of seat
            entry("Objects/x/orphan_firing.dbx", firing("EiaUndefined", true)),
            entry("Objects/x/shared_firing.dbx", firing("EiaFire", true)),
            entry("Objects/x/not_a_weapon.dbx", firing("EiaUndefined", true)),
            entry(
                &format!("{zero}zero.dbx"),
                vehicle(
                    "bfbc2airinputmapping",
                    &[
                        "objects/vehicles/beach/jap_zero_fighter/zero_bombs_firing",
                        "objects/vehicles/beach/jap_zero_fighter/zero_firing",
                        "objects/x/shared_firing",
                    ],
                ),
            ),
            entry(
                &format!("{sherman}m4-sherman.dbx"),
                vehicle(
                    "bfbc2vehicleinputmapping",
                    &[
                        "objects/vehicles/beach/m4-sherman/m4-sherman_coax-mg_firing",
                        "objects/vehicles/beach/m4-sherman/m4-sherman_cannon_firing",
                        "objects/x/shared_firing",
                    ],
                ),
            ),
        ]);
        let before = b.entries.clone();
        let rep = fix_bundle(&mut b).unwrap();
        let got: Vec<(&str, &str, &str)> = rep
            .fixed
            .iter()
            .map(|f| (f.entry.as_str(), f.from.as_str(), f.to))
            .collect();
        assert_eq!(
            got,
            [
                (
                    "Objects/Vehicles/Beach/jap_zero_fighter/zero_bombs_firing.dbx",
                    "EiaUndefined",
                    COUNTERMEASURE
                ),
                (
                    "Objects/vehicles/beach/M4-Sherman/m4-sherman_coax-mg_firing.dbx",
                    "EiaFire",
                    ALT_FIRE
                ),
            ]
        );
        let unresolved: Vec<(&str, &[Seat])> = rep
            .unresolved
            .iter()
            .map(|u| (u.entry.as_str(), u.seats.as_slice()))
            .collect();
        assert_eq!(
            unresolved,
            [
                ("Objects/x/orphan_firing.dbx", &[][..]),
                ("Objects/x/shared_firing.dbx", &[Seat::Air, Seat::Land][..]),
            ]
        );
        for i in [1, 3, 4, 5, 6, 7, 8] {
            assert_eq!(b.entries[i], before[i], "entry {i}");
        }
        let back = read_back(&b).unwrap();
        assert_eq!(back[0].1, COUNTERMEASURE);
        assert_eq!(back[1].1, "EiaFire");
        assert_eq!(back[2].1, ALT_FIRE);
        let again = fix_bundle(&mut b).unwrap();
        assert_eq!(again.fixed, Vec::new());
        assert_eq!(again.unresolved.len(), 2);
    }
}
