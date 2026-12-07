//! The entries only the retired WW2 rebuild (Project OPFOR's Python `src/tools/ww2`) made for bfo's BF1943 module,
//! made again in Rust from the player's own files (round BF43-PORT-09, producers P1: the small shared pieces).
//!
//! bfo's recipes (`assets/bf1943/recipes`, round BF43-SETUP-01) list every entry of the WW2-built bundles with its
//! SHA-1; an entry no stock BFBC2 or ported XBLA file supplies is *made* (`m:<group>`) and taken from a
//! content-addressed made store (`<store>/<sha1[..2]>/<sha1>`). The producers here fill that store
//! ([`write_store`]); `opfor-cli bf1943-assemble` checks every made entry's SHA-1 against its recipe, so a producer
//! whose output differs is never used in its place.
//!
//! Inputs ([`MadeSources`]): the stock BFBC2 PC folder (build 795745), the BF1943 XBLA package as xenolith extracts
//! it (`dist/xenon`, raw) and as `port-fbrb` ports it (`dist/xenon`, PC). Nothing else is read.
//!
//! | Producer (Python) | here | group(s) |
//! |---|---|---|
//! | `ww2_gametips.py` | [`gametips`] | `gametips` |
//! | `ww2_loading.py`, `ww2_menu_music.py`, the levels' radios (`wake_level.port_sounds`) | [`waves`] | `loading-music`, `menu-music`, `stings` |
//! | `wake_ui.py` (team names, combat-area detail) | [`teamnames`], [`flat`] | `ui` |
//! | `wake_shaders.flat_textures` (`NoCaustics`) | [`flat`] | `terrain` |
//! | the levels' minimap texture partitions (`wake_level` resources) | [`minimap`] | `ui` |
//! | `wake_vo.py` (waves, line banks; P2) | [`vo`] | `vo` |
//! | `ww2_loading.py` (loading and match-selector pictures; P3) | [`loading`] | `loading-pictures` |
//! | `bf1943_fx.py`, `bf1943_weapons.py`, `bf1943_vehicles.py` (the family drivers; P4) | [`p4`] | `fx`, `sounds`, `weapons`, `vehicles` |

pub mod align;
pub mod flat;
pub mod gametips;
pub mod loading;
pub mod minimap;
pub mod p4;
pub mod p4levels;
pub mod p4soldiers;
pub mod p4weapons;
pub mod teamnames;
pub mod vo;
pub mod waves;

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use x360_frostbite::fbrb;

use crate::Bf1943Error;

/// Where the producers read the player's files.
#[derive(Debug, Clone)]
pub struct MadeSources {
    /// The stock BFBC2 PC folder (holds `Package/`).
    pub bfbc2: PathBuf,
    /// The BF1943 XBLA package's `dist/xenon` as extracted (Xbox 360 data).
    pub xbla: PathBuf,
    /// The same `dist/xenon` after `xenolith port-fbrb` (PC data).
    pub ported: PathBuf,
}

/// Content switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MadeOptions {
    /// BF1943+ only: the entries made from Vietnam's own partitions rather than BF1943's: the pause-menu music
    /// (`NAM_InGame_Menu_01`, Vietnam's `SoundTemplate` re-pointed at BF1943's menu wave; BF1943 has no pause track
    /// of its own). The rebuild's BF1943+ / Pacific set carries it. Off (BF1943 Vanilla, the user's ruling of
    /// 2026-12-06): the pause menu silent as BF1943's, `NAM_SoundStates`' `Menu` state without a bypass sound.
    pub vietnam_donor: bool,
}

impl Default for MadeOptions {
    fn default() -> Self {
        Self { vietnam_donor: true }
    }
}

/// One made entry: the recipe's producer group, the entry name, its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    /// The recipe's producer group (`m:<group>`).
    pub group: &'static str,
    /// The entry name as the bundle lists it.
    pub name: String,
    /// The entry's bytes.
    pub data: Vec<u8>,
}

impl Made {
    pub(crate) fn new(group: &'static str, name: impl Into<String>, data: Vec<u8>) -> Self {
        Self {
            group,
            name: name.into(),
            data,
        }
    }

    /// The SHA-1 of the bytes, lower-case hex (the recipe's spelling).
    #[must_use]
    pub fn sha1(&self) -> String {
        sha1_smol::Sha1::from(&self.data).digest().to_string()
    }
}

/// What a producer could not make, and why (an entry is never replaced by a stand-in).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// The recipe's producer group.
    pub group: &'static str,
    /// The entry name.
    pub name: String,
    /// Why.
    pub reason: String,
}

/// The P1 producers' output.
#[derive(Debug, Clone, Default)]
pub struct MadeReport {
    /// The entries made.
    pub made: Vec<Made>,
    /// The entries a producer refused (with the reason).
    pub refused: Vec<Refused>,
}

/// Runs every P1 producer.
///
/// # Errors
/// A source bundle missing or damaged, a source partition that does not read, or a source changed so that a
/// producer's rule no longer applies (each names what it found).
pub fn produce_p1(src: &MadeSources, opts: MadeOptions, log: &mut dyn FnMut(&str)) -> Result<MadeReport, Bf1943Error> {
    let mut rep = MadeReport::default();
    gametips::produce(src, &mut rep, log)?;
    waves::produce(src, opts, &mut rep, log)?;
    flat::produce(&mut rep, log);
    teamnames::produce(src, opts, &mut rep, log)?;
    minimap::produce(src, &mut rep, log)?;
    Ok(rep)
}

/// Runs every P2 producer (the voice-over, [`vo`]).
///
/// # Errors
/// As [`vo::produce`].
pub fn produce_p2(src: &MadeSources, log: &mut dyn FnMut(&str)) -> Result<MadeReport, Bf1943Error> {
    let mut rep = MadeReport::default();
    vo::produce(src, &mut rep, log)?;
    Ok(rep)
}

/// Runs every P3 producer ported so far (the loading and match-selector pictures, [`loading`]).
///
/// # Errors
/// As [`loading::produce`].
pub fn produce_p3(src: &MadeSources, log: &mut dyn FnMut(&str)) -> Result<MadeReport, Bf1943Error> {
    let mut rep = MadeReport::default();
    loading::produce(src, &mut rep, log)?;
    Ok(rep)
}

/// Writes the made entries into a content-addressed made store (`<store>/<sha1[..2]>/<sha1>`, bfo's
/// `made_path`); returns how many files were written (an entry already there with its bytes is left alone).
///
/// # Errors
/// A file that cannot be written.
pub fn write_store(made: &[Made], store: &Path) -> Result<usize, Bf1943Error> {
    let mut n = 0;
    for m in made {
        let sha = m.sha1();
        let dir = store.join(sha.get(..2).unwrap_or("00"));
        let path = dir.join(&sha);
        if fs::read(&path).is_ok_and(|b| b == m.data) {
            continue;
        }
        fs::create_dir_all(&dir).map_err(|e| pipe(format!("mkdir {}: {e}", dir.display())))?;
        fs::write(&path, &m.data).map_err(|e| pipe(format!("write {}: {e}", path.display())))?;
        n += 1;
    }
    Ok(n)
}

pub(crate) fn pipe(s: impl Into<String>) -> Bf1943Error {
    Bf1943Error::Pipeline(s.into())
}

/// The named entries of a bundle (any case), in the order asked; the payload is streamed, never held whole.
pub(crate) fn read_entries(bundle: &Path, names: &[&str]) -> Result<Vec<Vec<u8>>, Bf1943Error> {
    if !bundle.is_file() {
        return Err(Bf1943Error::MissingBundle(bundle.to_path_buf()));
    }
    fbrb::read_path_uncached(bundle, names).map_err(|e| pipe(format!("{}: {e} (wanted {names:?})", bundle.display())))
}

/// One named entry of a bundle.
pub(crate) fn read_entry(bundle: &Path, name: &str) -> Result<Vec<u8>, Bf1943Error> {
    read_entries(bundle, &[name])?
        .into_iter()
        .next()
        .ok_or_else(|| pipe(format!("{}: no {name}", bundle.display())))
}

/// The entry name as the bundle spells it (`name` in any case), or `None`.
pub(crate) fn entry_name(bundle: &Path, name: &str) -> Result<Option<String>, Bf1943Error> {
    let h = fbrb::entries_path(bundle).map_err(|e| pipe(format!("{}: {e}", bundle.display())))?;
    Ok(h.entries
        .iter()
        .rev()
        .find(|e| !e.is_deleted() && e.name.eq_ignore_ascii_case(name))
        .map(|e| e.name.clone()))
}

/// The stock BFBC2 bundle `rel` (under `Package/`).
pub(crate) fn stock(src: &MadeSources, rel: &str) -> PathBuf {
    src.bfbc2.join("Package").join(rel)
}

/// RFC 4122 name-based GUID (version 5, SHA-1) in the URL namespace, upper case: Python's
/// `str(uuid.uuid5(uuid.NAMESPACE_URL, seed)).upper()`, the spelling Project OPFOR's `opforcore.guid` gives every
/// GUID it derives (DbxEdit's).
#[must_use]
pub fn uuid5_url(seed: &str) -> String {
    // uuid.NAMESPACE_URL, 6ba7b811-9dad-11d1-80b4-00c04fd430c8
    const NS: [u8; 16] = [
        0x6b, 0xa7, 0xb8, 0x11, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8,
    ];
    let mut h = sha1_smol::Sha1::new();
    h.update(&NS);
    h.update(seed.as_bytes());
    let d = h.digest().bytes();
    let mut b = [0u8; 16];
    b.copy_from_slice(d.get(..16).unwrap_or(&[0; 16]));
    b[6] = (b[6] & 0x0F) | 0x50;
    b[8] = (b[8] & 0x3F) | 0x80;
    let mut hex = String::with_capacity(32);
    for x in b {
        let _ = write!(hex, "{x:02X}");
    }
    format!(
        "{}-{}-{}-{}-{}",
        hex.get(..8).unwrap_or(""),
        hex.get(8..12).unwrap_or(""),
        hex.get(12..16).unwrap_or(""),
        hex.get(16..20).unwrap_or(""),
        hex.get(20..).unwrap_or("")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid5_matches_python() {
        // python: str(uuid.uuid5(uuid.NAMESPACE_URL, 'python.org')).upper()
        assert_eq!(uuid5_url("python.org"), "7AF94E2B-4DD9-50F0-9C9A-8A48519BDEF0");
    }

    #[test]
    fn store_is_content_addressed() {
        let d = std::env::temp_dir().join(format!("bf43-made-{}", std::process::id()));
        let m = vec![Made::new("ui", "a.res", b"abc".to_vec())];
        assert_eq!(write_store(&m, &d).ok(), Some(1));
        let p = d.join("a9").join("a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(fs::read(&p).ok().as_deref(), Some(&b"abc"[..]));
        assert_eq!(write_store(&m, &d).ok(), Some(0));
        let _ = fs::remove_dir_all(&d);
    }
}
