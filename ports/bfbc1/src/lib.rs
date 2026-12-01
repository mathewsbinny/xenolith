//! Battlefield: Bad Company 1 (`BFBC1`, Frostbite 1.0 -> 1.5) console porting facade.
//!
//! Mirrors `xenolith-port-bf1943` and `xenolith-port-bfbc2-console` so all three Frostbite 1.x
//! console ports share a symmetric crate layout under `ports/`.
#![deny(unsafe_code)]

pub use x360_frostbite::bfbc1::*;
pub use x360_frostbite::bundle_port::{GameProfile, PortOptions, SourcePlatform};
pub use x360_frostbite::havok_port::{HavokExeData, HavokPortContext, load_havok_port_data};

/// Construct default [`PortOptions`] for Battlefield: Bad Company 1 on Xbox 360.
#[must_use]
pub fn default_port_options<'a>() -> PortOptions<'a> {
    PortOptions::for_game(GameProfile::Bfbc1, SourcePlatform::Xbox360)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_options_set_explicit_bfbc1_x360_profile() {
        let opts = default_port_options();
        assert_eq!(opts.game, GameProfile::Bfbc1);
        assert_eq!(opts.platform, SourcePlatform::Xbox360);
        assert_eq!(opts.source_game, "bfbc1");
        assert!(opts.bfbc1_upgrade);
        assert!(!opts.bfbc2_heightfield);
    }
}
