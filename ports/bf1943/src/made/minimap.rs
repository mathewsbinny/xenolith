//! The levels' minimap texture partitions (`textures/ui/minimap/beach/<map>`): BF1943's `Render.TextureAsset` in
//! BFBC2's schema ([`super::align::asset_pc`] on DICE's `MinimapCompass`, stock `nam_common`): BFBC2's
//! `MemoryReportGroup` added with DICE's value, every other field BF1943's, in DICE's order.
//!
//! The minimap textures themselves (`<map>.res`) are BF1943's with the rebuild's edge repair (`minimap.py` /
//! `minimap_edges.py`: the sea's vignette lifted by a masked box-mean gain and an open-sea tile, re-encoded as DXT1
//! by the suite's `texwrite`); that image pass is not ported yet.

use super::{Made, MadeReport, MadeSources, Refused, align, pipe, read_entry, stock};
use crate::Bf1943Error;

/// DICE's PC texture asset the fields are ordered and filled by (stock).
pub const TEMPLATE: &str = "Textures/UI/Minimap/MinimapCompass.dbx";
/// The stock bundle holding [`TEMPLATE`].
pub const TEMPLATE_BUNDLE: &str = "levels/nam_common/ingame-00.fbrb";
/// The partition type.
pub const TEXTURE_TYPE: &str = "Render.TextureAsset";
/// Level folder and minimap name.
pub const MAPS: [(&str, &str); 4] = [
    ("coral_sea", "coral"),
    ("guadal_canal", "guadalcanal"),
    ("iwo_jima_s", "iwo"),
    ("wake_island_s", "wake"),
];

/// Makes the four partitions; records the textures as not ported.
///
/// # Errors
/// A bundle or partition missing, or a partition the rule does not cover.
pub fn produce(src: &MadeSources, rep: &mut MadeReport, log: &mut dyn FnMut(&str)) -> Result<(), Bf1943Error> {
    let template = read_entry(&stock(src, TEMPLATE_BUNDLE), TEMPLATE)?;
    for (lv, map) in MAPS {
        let bundle = src.xbla.join("levels").join(lv).join("reduced-level-00.fbrb");
        let name = format!("textures/ui/minimap/beach/{map}.dbx");
        let data = read_entry(&bundle, &name)?;
        let pc = align::asset_pc(&data, &template, TEXTURE_TYPE, &[], &mut |_, _, _| Ok(()))
            .map_err(|e| pipe(format!("{lv} {name}: {e}")))?;
        rep.made.push(Made::new("ui", name, pc));
        rep.refused.push(Refused {
            group: "ui",
            name: format!("textures/ui/minimap/beach/{map}.res"),
            reason: "not ported yet: the rebuild's minimap edge repair (minimap.py / minimap_edges.py: NumPy box-mean \
                     gain and sea tile, re-encoded DXT1 by the suite's texwrite) over BF1943's texture"
                .into(),
        });
    }
    log("  minimap: 4 texture partitions");
    Ok(())
}
