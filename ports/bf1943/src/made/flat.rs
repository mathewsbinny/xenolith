//! Textures the rebuild wrote from constants: the terrain's flat caustics map (`wake_shaders.flat_textures`) and the
//! minimaps' combat-area detail (`wake_ui.combat_area_detail`).
//!
//! - `Terrains/<level>/Textures/Flat/NoCaustics`: BF1943's terrain has no caustics, DICE's terrain shader adds them
//!   (colour += caustics x colour), so the translated shaders sample a flat black map: format 9 (B8G8R8A8), 4 x 4,
//!   three levels, each texel (0, 0, 0, 255). One per level, the same bytes.
//! - `Textures/UI/Minimap/MinimapCombatAreaDetail`: BFBC2 shades what lies outside the combat area with a black
//!   64 x 64 DXT5 (`mp_common`); the WW2 maps take a white, fully transparent one (the user's choice 2026-11-08), the
//!   same header (DXT5, flag 1, one level). Every 4 x 4 block of a uniform image encodes alike: alpha endpoints 0, 0
//!   with every index 0, colour endpoints white (RGB565 `0xFFFF`) twice with every index 0.

use super::{Made, MadeReport};

/// The levels whose terrain shaders sample [`no_caustics`].
pub const LEVELS: [&str; 4] = ["Coral_sea", "Guadal_Canal", "Iwo_Jima_s", "Wake_island_s"];
/// The combat-area detail's entry.
pub const COMBAT_AREA_DETAIL: &str = "Textures/UI/Minimap/MinimapCombatAreaDetail.res";

/// A PC `ITexture` header: the eight words (version 3, kind, format, flags, width, height, depth, mip count) and
/// the fifteen mip sizes.
fn header(format: u32, flags: u32, side: u32, sizes: &[u32]) -> Vec<u8> {
    let mut h = Vec::with_capacity(92);
    let n = sizes.len() as u32;
    for w in [3, 0, format, flags, side, side, 0, n] {
        h.extend(w.to_le_bytes());
    }
    for k in 0..15 {
        h.extend(sizes.get(k).copied().unwrap_or(0).to_le_bytes());
    }
    h
}

/// The flat black caustics map.
#[must_use]
pub fn no_caustics() -> Vec<u8> {
    let bgra = [0u8, 0, 0, 255];
    let levels = [16usize, 4, 1];
    let sizes: Vec<u32> = levels.iter().map(|n| (n * 4) as u32).collect();
    let mut out = header(9, 0, 4, &sizes);
    for n in levels {
        for _ in 0..n {
            out.extend(bgra);
        }
    }
    out
}

/// The white, fully transparent 64 x 64 DXT5 combat-area detail.
#[must_use]
pub fn combat_area_detail() -> Vec<u8> {
    let blocks = 16 * 16;
    let mut out = header(2, 1, 64, &[blocks * 16]);
    for _ in 0..blocks {
        out.extend([0u8; 8]);
        out.extend([0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0]);
    }
    out
}

/// Makes both.
pub fn produce(rep: &mut MadeReport, log: &mut dyn FnMut(&str)) {
    for lv in LEVELS {
        rep.made.push(Made::new(
            "terrain",
            format!("Terrains/{lv}/Textures/Flat/NoCaustics.res"),
            no_caustics(),
        ));
    }
    rep.made.push(Made::new("ui", COMBAT_AREA_DETAIL, combat_area_detail()));
    log("  flat: NoCaustics x4, MinimapCombatAreaDetail");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_follow_the_headers() {
        assert_eq!(no_caustics().len(), 92 + 84);
        assert_eq!(combat_area_detail().len(), 92 + 4096);
        assert_eq!(no_caustics().get(8..12), Some(&9u32.to_le_bytes()[..]));
    }
}
