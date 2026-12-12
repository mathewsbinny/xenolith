//! Battlefield: Bad Company (BFBC1 / Frostbite 1.0) -> Frostbite 1.5 (BF1943 / BFBC2 PC)
//! asset and schema upgraders.
//!
//! Provides pure-Rust upgraders for the four Frostbite 1.0 -> 1.5 format boundaries:
//! 1. **DBX schema upgrader** ([`upgrade_dbx`], [`upgrade_dbx_bytes`], [`DbxSchemaRules`]):
//!    drops deprecated instance classes (`Audio.ValueRef`, `LevelReferencedAssetsData`),
//!    renames legacy instance/complex types (`RegroupOrderEntityData` -> `FollowOrderEntityData`),
//!    wraps `Mesh1p`/`Mesh3p` into `Meshes1p`/`Meshes3p` arrays, normalizes `EIA*` -> `Eia*`
//!    input-action enums, remaps `ske01` `BoneId` indices, drops/renames fields, and
//!    normalizes `.xenonTexture` resource references.
//! 2. **Terrain heightfield upgrader** ([`upgrade_heightfield`], [`downsample_sub_heightfield_256_to_128`]):
//!    supports Frostbite 1.0's `0x29` and `0x2D` headers as well as `256x256` and `512x512` tiles,
//!    expanding them into Frostbite 1.5's 49-byte (`0x31`) little-endian PC heightfield layout.
//! 3. **Mesh vertex layout & header upgrader** ([`compute_pc_vertex_layout`], [`build_pc_layout_body`],
//!    [`upgrade_mesh_header`]): maps console packed vertex formats (`DEC3N` `0x2B`, `UBYTE4N` `0x0D`)
//!    to PC `float16x4` (`0x08`) layouts and upgrades `MeshData` headers to little-endian PC format.
//! 4. **Havok packfile version upgrader** ([`inspect_havok_header`], [`port_havok_461_to_550_pc`],
//!    [`upgrade_havok_packfile`]): inspects `hkPackfile` endianness and SDK banner, routes
//!    `Havok-4.6.1-r1` packfiles through [`x360_havok::port`] -> [`x360_havok::convert`] ->
//!    [`x360_havok::port::finish`], and patches SDK banners.
#![deny(unsafe_code)]

mod dbx;
mod dedup;
mod havok;
mod hpd;
mod terrain;
mod variant;

use thiserror::Error;

use crate::dbx::DbxError;

pub use self::dbx::{
    AIR_CONCEPTS, AIR_MAP, DbxSchemaRules, DbxUpgradeReport, DefaultField, ENTRY_COMPONENT_TYPES, GUNNER_MAP,
    SOLDIER_CONCEPTS, SOLDIER_MAP, UAV_MAP, VEHICLE_CONCEPTS, VEHICLE_MAP, WRS_BFBC1_ONLY_FIELDS, WRS_PC_DEFAULTS,
    WRS_TYPE, WrsDefault, bfbc1_seat_input, build_sector_offsets_dbx, upgrade_dbx, upgrade_dbx_bytes,
};
pub use self::dedup::{
    DedupOptions, DedupPartitionProof, deduplicate_common_entries, deduplicate_common_entries_guid_aware,
    deduplicate_common_entries_with_options, verify_dedup_content,
};
pub use self::havok::{
    HavokExeData, HavokHeaderInfo, HavokPortContext, HavokSanityFinding, HavokUpgradeReport,
    audit_havok_packfile_sanity, inspect_havok_header, load_havok_port_data, port_havok_461_to_550_pc,
    upgrade_havok_packfile,
};
pub use self::hpd::{
    HpdUpgradeReport, KynogonMeshFormat, KynogonSectorMeshLayout, inspect_hpd_mesh_layouts, upgrade_kynogon_hpd,
};
pub use self::terrain::{
    PcVertexLayout, TerrainUpgradeReport, XBOX_ONLY_FORMAT, build_pc_layout_body, compute_pc_vertex_layout,
    downsample_sub_heightfield_256_to_128, pc_float_instancing_body, pc_standard_float_body, pc_stream0_body,
    pc_stride, upgrade_heightfield, upgrade_mesh_header,
};
pub use self::variant::{
    BrokenRef, ShadowCheck, VariantReport, rename_shadowing_partitions, shadow_check, variant_tag,
};

/// Frostbite 1.0 compact heightfield header length (41 bytes).
pub const FB10_HEIGHTFIELD_HEADER: usize = 0x29;
/// Frostbite 1.0 / BF1943 heightfield header length (45 bytes).
pub const FB10_EXT_HEIGHTFIELD_HEADER: usize = 0x2D;
/// Frostbite 1.5 PC heightfield header length (49 bytes).
pub const FB15_HEIGHTFIELD_HEADER: usize = 0x31;
/// Target Havok SDK banner used by Frostbite 1.5 (BFBC2 PC / BF1943).
pub const FB15_HAVOK_SDK: &str = "Havok-5.5.0-r1";

/// Errors returned by BFBC1 (Frostbite 1.0 -> 1.5) upgraders.
#[derive(Debug, Error)]
pub enum Bfbc1Error {
    /// Underlying DBX parse/serialize error.
    #[error(transparent)]
    Dbx(#[from] DbxError),
    /// A partition the in-place editor ([`crate::dbx::edit::EditDbx`]) cannot read or write.
    #[error("DBX edit failed: {0}")]
    DbxEdit(String),
    /// Terrain heightfield conversion failed.
    #[error("BFBC1 heightfield upgrade failed: {0}")]
    Terrain(String),
    /// Mesh header or vertex layout upgrade failed.
    #[error("BFBC1 mesh upgrade failed: {0}")]
    Mesh(String),
    /// Havok packfile inspection or conversion failed.
    #[error("BFBC1 Havok upgrade failed: {0}")]
    Havok(String),
    /// Bink movie unwrapping failed (no `BIKi`/`KB2i` stream found).
    #[error("BFBC1 Bink movie unwrap failed: {0}")]
    Bink(String),
    /// Kynogon HPD navmesh upgrade failed.
    #[error("BFBC1 Kynogon HPD upgrade failed: {0}")]
    Hpd(String),
}

// ---------------------------------------------------------------------------
// 5. BFBC1 Pre-Rendered Bink Movies (RES\x02 unwrap) & Common Bundle Dedup
// ---------------------------------------------------------------------------

/// Strips Frostbite's 64-byte `RES\x02` wrapper prefix (if present) from a BFBC1 Xbox 360
/// `Output/xenon/movies/*.res` file and returns the underlying PC-playable Bink (`BIKi`/`KB2i`)
/// video stream slice.
///
/// # Errors
/// Returns [`Bfbc1Error::Bink`] if no `BIKi` or `KB2i` magic is found.
pub fn unwrap_bink_movie(data: &[u8]) -> Result<&[u8], Bfbc1Error> {
    let trimmed = if data.starts_with(b"RES\x02") && data.len() > 64 {
        data.get(64..).unwrap_or(data)
    } else {
        data
    };
    if trimmed.starts_with(b"BIKi") || trimmed.starts_with(b"KB2i") {
        return Ok(trimmed);
    }
    if let Some(pos) = memchr::memmem::find(data, b"BIKi").or_else(|| memchr::memmem::find(data, b"KB2i"))
        && let Some(slice) = data.get(pos..)
    {
        return Ok(slice);
    }
    Err(Bfbc1Error::Bink("no BIKi/KB2i Bink video stream found".into()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use crate::dbx::{self, DbxFile, Element};
    use crate::fbrb::Bundle;
    use crate::terrain;

    use super::terrain::{read_u16_le, read_u32_le};
    use super::*;

    /// A partition of these instances, written by the suite's writer.
    fn partition(build: impl FnOnce(&mut DbxFile) -> Vec<Element>) -> Vec<u8> {
        let mut f = DbxFile::default();
        let kids = build(&mut f);
        let part = Element::container(
            &mut f,
            "partition",
            &[("guid", "11111111-2222-3333-4444-555555555555")],
            kids,
        );
        f.roots.push(part);
        dbx::write(&f).unwrap()
    }

    fn inst(f: &mut DbxFile, guid: &str, ty: &str, kids: Vec<Element>) -> Element {
        Element::container(f, "instance", &[("guid", guid), ("type", ty)], kids)
    }

    fn text(f: &mut DbxFile, name: &str, value: &str) -> Element {
        Element::text(f, "field", &[("name", name)], value)
    }

    fn ref_field(f: &mut DbxFile, name: &str, r: &str) -> Element {
        Element::text(f, "field", &[("name", name), ("ref", r)], "")
    }

    #[test]
    fn upgrades_bfbc1_dbx_empirical_schema_rules() {
        let raw_dbx = partition(|f| {
            // Deprecated BFBC1-only instances that must be dropped:
            let a = inst(f, "00000000-0000-0000-0000-000000000001", "Audio.ValueRef", Vec::new());
            let b = inst(
                f,
                "00000000-0000-0000-0000-000000000002",
                "GameSharedResources.LevelReferencedAssetsData",
                Vec::new(),
            );
            // Renamed SP class + wrapped Mesh1p + EIA enum + BoneId + console ref:
            let kids = vec![
                text(f, "Mesh1p", "weapons/xm8/xm8_1p.xenonTexture"),
                text(f, "Action", "EIAFire"),
                Element::numbers(f, "field", &[("name", "BoneId")], 4, &12i32.to_be_bytes()),
                ref_field(f, "SoundParam", "00000000-0000-0000-0000-000000000001"),
            ];
            let c = inst(
                f,
                "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
                "GameSharedResources.RegroupOrderEntityData",
                kids,
            );
            vec![a, b, c]
        });

        let mut rules = DbxSchemaRules::bfbc1_to_fb15();
        rules.bone_id_map.insert(12, 42);

        let (upgraded_bytes, report) = upgrade_dbx_bytes(&raw_dbx, &rules).unwrap();
        assert_eq!(report.instances_dropped, 2);
        assert_eq!(report.fields_dropped, 0);
        assert_eq!(report.dangling_refs_cleared, 1);
        assert_eq!(report.types_renamed, 1);
        assert_eq!(report.arrays_wrapped, 1);
        assert_eq!(report.enums_renamed, 1);
        assert_eq!(report.bones_remapped, 1);
        assert_eq!(report.refs_updated, 1);

        let parsed = dbx::parse(&upgraded_bytes).unwrap();
        let insts: Vec<&Element> = parsed.instances().collect();
        assert_eq!(insts.len(), 1);
        assert_eq!(
            parsed.attr(insts[0], "type"),
            Some("GameSharedResources.AreaOrderEntityData")
        );
        let meshes1p = parsed.child(insts[0], "Meshes1p").unwrap();
        assert_eq!(parsed.tag(meshes1p), "array");
        assert_eq!(parsed.tag(&meshes1p.children()[0]), "item");
        assert_eq!(parsed.text(&meshes1p.children()[0]), "weapons/xm8/xm8_1p.itexture");
        assert_eq!(parsed.text(parsed.child(insts[0], "Action").unwrap()), "EiaFire");
        assert_eq!(
            crate::dbxvalues::i32s(parsed.child(insts[0], "BoneId").unwrap()),
            Some(vec![42])
        );
        assert_eq!(
            parsed.attr(parsed.child(insts[0], "SoundParam").unwrap(), "ref"),
            Some("null")
        );
    }

    #[test]
    fn unchanged_partition_comes_back_byte_for_byte() {
        let raw = partition(|f| {
            let kids = vec![text(f, "Name", "Levels/X")];
            vec![inst(f, "aaaaaaaa-0000-0000-0000-000000000009", "LevelData", kids)]
        });
        let (out, report) = upgrade_dbx_bytes(&raw, &DbxSchemaRules::bfbc1_to_fb15()).unwrap();
        assert!(!report.changed());
        assert_eq!(out, raw);
    }

    fn boolean(f: &mut DbxFile, name: &str, v: bool) -> Element {
        Element::scalar(f, "field", 6, &[("name", name)], [1, u8::from(v)])
    }

    fn uint(f: &mut DbxFile, name: &str, v: u32) -> Element {
        Element::numbers(f, "field", &[("name", name)], 4, &v.to_be_bytes())
    }

    fn float(f: &mut DbxFile, name: &str, v: f32) -> Element {
        Element::numbers(f, "field", &[("name", name)], 4, &v.to_be_bytes())
    }

    /// A BFBC1 minimap scene's settings and its `WorldRenderSettings` (a few of its 96 fields, with an Xbox value
    /// that differs from the PC default each), plus a level partition's unreferenced one.
    fn bfbc1_render_settings() -> Vec<u8> {
        partition(|f| {
            let wrs_kids = vec![
                Element::numbers(
                    f,
                    "complex",
                    &[("name", "ClearColor")],
                    4,
                    &[0.3f32, 0.3, 0.3, 0.0]
                        .iter()
                        .flat_map(|v| v.to_be_bytes())
                        .collect::<Vec<_>>(),
                ),
                float(f, "MinScreenArea", 0.04),
                uint(f, "ShadowmapSliceCount", 1),
                uint(f, "MultisampleCount", 0),
                uint(f, "GenericEntityMaxDynamicEntityCount", 2000),
                boolean(f, "Enable", true),
                boolean(f, "XenonFloatDepthBufferEnable", true),
                float(f, "PointLightViewDistance", 100.0),
                boolean(f, "DrawDebugHalfResEnvironment", false),
                boolean(f, "DrawDebugStaticEnvmaps", false),
                boolean(f, "ZBufferShadowTestEnable", true),
            ];
            let wrs = inst(f, "DBA8E502-1E34-11DD-9C21-B5724B66485C", WRS_TYPE, wrs_kids);
            let settings_kids = vec![ref_field(f, "RenderSettings", "DBA8E502-1E34-11DD-9C21-B5724B66485C")];
            let settings = inst(
                f,
                "DBA8E503-1E34-11DD-9C21-B5724B66485C",
                "Scene.SceneSettings",
                settings_kids,
            );
            let level_kids = vec![boolean(f, "FogEnable", false), uint(f, "MultisampleQuality", 4)];
            let level = inst(f, "24B805AF-6578-4477-B3A2-E9CE0EAFFB66", WRS_TYPE, level_kids);
            vec![settings, wrs, level]
        })
    }

    #[test]
    fn world_render_settings_are_translated_not_dropped() {
        let (out, report) = upgrade_dbx_bytes(&bfbc1_render_settings(), &DbxSchemaRules::bfbc1_to_fb15()).unwrap();
        assert_eq!(report.instances_dropped, 0);
        assert_eq!(report.dangling_refs_cleared, 0);
        assert_eq!(report.fields_dropped, WRS_BFBC1_ONLY_FIELDS.len());
        // all six PC-only members on the scene's settings, five on the level's (it already holds MultisampleQuality)
        assert_eq!(report.fields_injected, 2 * WRS_PC_DEFAULTS.len() - 1);

        let parsed = dbx::parse(&out).unwrap();
        let insts: Vec<&Element> = parsed.instances().collect();
        assert_eq!(insts.len(), 3);
        let settings = insts[0];
        assert_eq!(
            parsed.attr(parsed.child(settings, "RenderSettings").unwrap(), "ref"),
            Some("DBA8E502-1E34-11DD-9C21-B5724B66485C")
        );
        let wrs = insts[1];
        assert_eq!(parsed.attr(wrs, "type"), Some(WRS_TYPE));
        // BFBC1's own values are kept
        let f32s = |name: &str| crate::dbxvalues::f32s(parsed.child(wrs, name).unwrap()).unwrap();
        let i32s = |name: &str| crate::dbxvalues::i32s(parsed.child(wrs, name).unwrap()).unwrap();
        assert_eq!(f32s("ClearColor"), vec![0.3, 0.3, 0.3, 0.0]);
        assert_eq!(f32s("MinScreenArea"), vec![0.04]);
        assert_eq!(i32s("ShadowmapSliceCount"), vec![1]);
        assert_eq!(i32s("MultisampleCount"), vec![0]);
        assert_eq!(i32s("GenericEntityMaxDynamicEntityCount"), vec![2000]);
        assert_eq!(parsed.child(wrs, "Enable").unwrap().raw(), &[1, 1]);
        assert_eq!(parsed.child(wrs, "ZBufferShadowTestEnable").unwrap().raw(), &[1, 1]);
        // the Xbox-only fields are gone
        for name in WRS_BFBC1_ONLY_FIELDS {
            assert!(parsed.child(wrs, name).is_none(), "{name} kept");
        }
        // the PC-only members carry the PC constructor's defaults, in the PC kinds
        for &(name, value) in WRS_PC_DEFAULTS {
            let e = parsed.child(wrs, name).unwrap();
            match value {
                WrsDefault::Bool(b) => {
                    assert_eq!(e.kind, 6, "{name}");
                    assert_eq!(e.raw(), &[1, u8::from(b)], "{name}");
                }
                WrsDefault::U32(v) => {
                    assert_eq!(crate::dbxvalues::i32s(e), Some(vec![v.cast_signed()]), "{name}");
                }
            }
        }
        assert_eq!(
            parsed.child(wrs, "BilateralHalfResCompositeEnable").unwrap().raw(),
            &[1, 1]
        );
        // a value the partition already holds is never replaced by a default
        let level = insts[2];
        assert_eq!(
            crate::dbxvalues::i32s(parsed.child(level, "MultisampleQuality").unwrap()),
            Some(vec![4])
        );
        assert_eq!(parsed.child(level, "FogEnable").unwrap().raw(), &[1, 0]);
    }

    #[test]
    fn world_render_settings_tables_are_disjoint_and_pc_shaped() {
        let pc_only: BTreeSet<&str> = WRS_PC_DEFAULTS.iter().map(|(n, _)| *n).collect();
        let xbox_only: BTreeSet<&str> = WRS_BFBC1_ONLY_FIELDS.iter().copied().collect();
        assert_eq!(pc_only.len(), WRS_PC_DEFAULTS.len());
        assert!(pc_only.is_disjoint(&xbox_only));
        let rules = DbxSchemaRules::bfbc1_to_fb15();
        assert!(!rules.dropped_instance_types.contains(WRS_TYPE));
    }

    #[test]
    fn sector_offsets_are_dices_integers() {
        let raw = build_sector_offsets_dbx("sp_01", "Infantry", -9, -4);
        let f = dbx::parse(&raw).unwrap();
        let i = f.instances().next().unwrap();
        assert_eq!(f.attr(i, "type"), Some("GameSharedResources.PathdataSectorOffsets"));
        assert_eq!(
            f.text(f.child(i, "Name").unwrap()),
            "Levels/sp_01/precomputed/Infantry/SectorOffsets"
        );
        assert_eq!(crate::dbxvalues::i32s(f.child(i, "XOffset").unwrap()), Some(vec![-9]));
        assert_eq!(crate::dbxvalues::i32s(f.child(i, "ZOffset").unwrap()), Some(vec![-4]));
    }

    #[test]
    fn upgrades_bfbc1_256x256_sub_heightfield_and_downsamples_to_128() {
        let n: u32 = 256;
        let grid_bytes = 2 * 256 * 256;
        let quad_bytes = (4 * terrain::quadtree_nodes(256)) as usize;
        assert_eq!(FB10_EXT_HEIGHTFIELD_HEADER + grid_bytes + quad_bytes, 132_481);

        let mut src = vec![0u8; 132_481];
        src[0x18..0x1C].copy_from_slice(&n.to_be_bytes());
        src[0x1C..0x20].copy_from_slice(&5u32.to_be_bytes()); // bit_length(256) - 4 = 5
        src[FB10_EXT_HEIGHTFIELD_HEADER..FB10_EXT_HEIGHTFIELD_HEADER + 2].copy_from_slice(&400u16.to_be_bytes());

        let (pc_256, report) = upgrade_heightfield(&src).unwrap();
        assert_eq!(report.dimension, 256);
        assert_eq!(report.source_header_len, FB10_EXT_HEIGHTFIELD_HEADER);
        assert_eq!(pc_256.len(), FB15_HEIGHTFIELD_HEADER + grid_bytes + quad_bytes);

        let pc_128 = downsample_sub_heightfield_256_to_128(&pc_256).unwrap();
        assert_eq!(read_u32_le(&pc_128, 0x18), Some(128));
        assert_eq!(read_u16_le(&pc_128, FB15_HEIGHTFIELD_HEADER), Some(100)); // (400+0+0+0+2)/4 = 100
    }

    #[test]
    fn computes_pc_vertex_layout_and_builds_layout_body() {
        let layout = compute_pc_vertex_layout(&[(0x03, 0), (0x2B, 12), (0x0D, 16)]).unwrap();
        assert_eq!(layout.expanded_elements, 2);
        assert_eq!(layout.pc_stride, 32); // 28 bytes of elements, DICE's stride 32

        let mut console_body = vec![0u8; 70];
        console_body[0..4].copy_from_slice(&[0x03, 1, 0, 0]);
        console_body[4..8].copy_from_slice(&[0x2B, 2, 12, 0]);
        console_body[64] = 2; // count
        console_body[69] = 16; // console stride
        let pc_body = build_pc_layout_body(&console_body).unwrap();
        assert_eq!(pc_body[4], 0x08);
        assert_eq!(pc_body[6], 12);
        assert_eq!(pc_body[69], 32); // 20 bytes of elements -> 32
        assert_eq!(&pc_body[65..69], &[0, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn strides_follow_dices_rule() {
        for (span, want) in [
            (8, 16),
            (12, 16),
            (16, 16),
            (20, 32),
            (32, 32),
            (36, 48),
            (44, 48),
            (52, 64),
            (64, 64),
        ] {
            assert_eq!(pc_stride(span), want, "span {span}");
        }
        for span in [68, 72, 76, 80] {
            assert_eq!(pc_stride(span), span);
        }
    }

    /// A layout body from (format, usage, offset, stream) elements and the four stream / stride slots.
    fn body(els: &[[u8; 4]], streams: [u8; 4], strides: [u8; 4]) -> Vec<u8> {
        let mut b = vec![0u8; 73];
        for (i, e) in els.iter().enumerate() {
            b[4 * i..4 * i + 4].copy_from_slice(e);
        }
        b[64] = u8::try_from(els.len()).unwrap();
        b[65..69].copy_from_slice(&streams);
        b[69..73].copy_from_slice(&strides);
        b
    }

    /// BFBC1's Xbox undergrowth layout (half4 position, DEC3N normal, half2 texcoord; the half4 x 3 instance stream;
    /// stream 2's format-0x20 element) becomes BFBC2's own PC undergrowth layouts element for element: the
    /// `StreamInstancingHalf` one (stride 32, instance stride 24) and its `StreamInstancingFloat` twin (float4 x 3,
    /// stride 48), as DICE's `ForestGrass_01` parts in `mp_001`'s databases have them.
    #[test]
    fn undergrowth_becomes_dices_layout() {
        let xbox = body(
            &[
                [0x08, 1, 0, 0],
                [0x2B, 4, 8, 0],
                [0x06, 0, 12, 0],
                [0x20, 0, 0, 2],
                [0x08, 8, 0, 1],
                [0x08, 9, 8, 1],
                [0x08, 10, 16, 1],
            ],
            [0, 1, 2, 0xFF],
            [16, 24, 4, 0],
        );
        let half = build_pc_layout_body(&xbox).unwrap();
        let dice_half = body(
            &[
                [0x08, 1, 0, 0],
                [0x08, 4, 8, 0],
                [0x06, 0, 16, 0],
                [0x08, 8, 0, 1],
                [0x08, 9, 8, 1],
                [0x08, 10, 16, 1],
            ],
            [0, 1, 0xFF, 0xFF],
            [32, 24, 0, 0],
        );
        assert_eq!(half, dice_half);
        let float = pc_float_instancing_body(&half).unwrap();
        let dice_float = body(
            &[
                [0x08, 1, 0, 0],
                [0x08, 4, 8, 0],
                [0x06, 0, 16, 0],
                [0x04, 8, 0, 1],
                [0x04, 9, 16, 1],
                [0x04, 10, 32, 1],
            ],
            [0, 1, 0xFF, 0xFF],
            [32, 48, 0, 0],
        );
        assert_eq!(float, dice_float);
        let standard = pc_stream0_body(&half).unwrap();
        let stream0 = body(
            &[[0x08, 1, 0, 0], [0x08, 4, 8, 0], [0x06, 0, 16, 0]],
            [0, 0xFF, 0xFF, 0xFF],
            [32, 0, 0, 0],
        );
        assert_eq!(standard, stream0);
        assert!(pc_float_instancing_body(&standard).is_none());
    }

    /// BC1-RENDER-1: a non-instanced PC layout takes DICE's `StreamInstancingFloat` twin, element for element as
    /// DICE's own `MP_005` databases hold it (`Sandcastle_Mesh_lod0/sandcastle_SwedishFlag`: layout `18b3f4a2...` /
    /// `8e490ebf...`; its `_ZOnly` part: `f75043cf...` / `5adb793f...`); an instanced body has no such twin.
    #[test]
    fn standard_parts_take_dices_float_twin() {
        let standard = body(
            &[
                [0x07, 1, 0, 0],
                [0x05, 7, 6, 0],
                [0x08, 4, 8, 0],
                [0x08, 5, 16, 0],
                [0x06, 0, 24, 0],
                [0x06, 0, 28, 0],
            ],
            [0, 0xFF, 0xFF, 0xFF],
            [32, 0, 0, 0],
        );
        let dice_float = body(
            &[
                [0x07, 1, 0, 0],
                [0x05, 7, 6, 0],
                [0x08, 4, 8, 0],
                [0x08, 5, 16, 0],
                [0x06, 0, 24, 0],
                [0x06, 0, 28, 0],
                [0x04, 8, 0, 1],
                [0x04, 9, 16, 1],
                [0x04, 10, 32, 1],
            ],
            [0, 1, 0xFF, 0xFF],
            [32, 48, 0, 0],
        );
        assert_eq!(pc_standard_float_body(&standard).unwrap(), dice_float);
        let z = body(&[[0x08, 1, 0, 0]], [0, 0xFF, 0xFF, 0xFF], [16, 0, 0, 0]);
        let dice_z = body(
            &[[0x08, 1, 0, 0], [0x04, 8, 0, 1], [0x04, 9, 16, 1], [0x04, 10, 32, 1]],
            [0, 1, 0xFF, 0xFF],
            [16, 48, 0, 0],
        );
        assert_eq!(pc_standard_float_body(&z).unwrap(), dice_z);
        assert!(pc_standard_float_body(&dice_float).is_none());
    }

    #[test]
    fn inspects_and_patches_havok_sdk_banner() {
        let mut hk = vec![0u8; 0x40];
        hk[0..8].copy_from_slice(&x360_havok::convert::MAGIC);
        hk[0x0C..0x10].copy_from_slice(&4u32.to_le_bytes());
        hk[0x10] = 4;
        hk[0x11] = 1;
        hk[0x14..0x18].copy_from_slice(&3u32.to_le_bytes());
        hk[0x28..0x28 + 14].copy_from_slice(b"Havok-4.6.1-r1");

        let info = inspect_havok_header(&hk).unwrap();
        assert_eq!(info.sdk_version, "Havok-4.6.1-r1");
        assert_eq!(info.file_version, 4);

        let (upgraded, report) = upgrade_havok_packfile(&hk, FB15_HAVOK_SDK, None).unwrap();
        assert!(report.sdk_patched);
        assert_eq!(inspect_havok_header(&upgraded).unwrap().sdk_version, FB15_HAVOK_SDK);
    }

    #[test]
    fn lowers_audio_value_ref_defaults_into_referencing_field() {
        let raw = partition(|f| {
            let v = vec![text(f, "DefaultValue", "0.75")];
            let a = inst(f, "99999999-0000-0000-0000-000000000001", "Audio.ValueRef", v);
            let g = vec![ref_field(f, "Gain", "99999999-0000-0000-0000-000000000001")];
            let b = inst(f, "99999999-0000-0000-0000-000000000002", "SoundGraphData", g);
            vec![a, b]
        });
        let rules = DbxSchemaRules::bfbc1_to_fb15();
        let (out, rep) = upgrade_dbx_bytes(&raw, &rules).unwrap();
        assert_eq!(rep.audio_value_refs_lowered, 1);
        let parsed = dbx::parse(&out).unwrap();
        let sg = parsed.instances().next().unwrap();
        let gain = parsed.child(sg, "Gain").unwrap();
        assert_eq!(parsed.attr(gain, "ref"), Some("null"));
        assert_eq!(parsed.text(gain), "0.75");
    }

    #[test]
    fn unwraps_res_prefixed_bink_movie() {
        let mut res = vec![0u8; 64];
        res[0..4].copy_from_slice(b"RES\x02");
        res.extend_from_slice(b"BIKi\x10\x20\x30\x40");
        let bik = unwrap_bink_movie(&res).unwrap();
        assert_eq!(bik, b"BIKi\x10\x20\x30\x40");
        assert!(unwrap_bink_movie(b"not a movie").is_err());
    }

    #[test]
    fn deduplicates_shared_common_entries() {
        use crate::fbrb::BundleEntry;
        let mk = |path: &str| BundleEntry::new(path, "ITexture", vec![1, 2, 3, 4]).with_flags(1);
        let arc = Bundle::new(vec![mk("Characters/ske01.res"), mk("Levels/sp_01/unique.res")]);
        let common: BTreeSet<String> = ["characters/ske01.res".into()].into_iter().collect();
        let (deduped, removed) = deduplicate_common_entries(&arc, &common);
        assert_eq!(removed, 1);
        assert_eq!(deduped.entries.len(), 1);
        assert_eq!(deduped.entries[0].name, "Levels/sp_01/unique.res");
    }

    #[test]
    fn prunes_null_items_inside_arrays() {
        let raw = partition(|f| {
            let a = inst(
                f,
                "aaaaaaaa-0000-0000-0000-000000000001",
                "GameSharedResources.LevelReferencedAssetsData",
                Vec::new(),
            );
            let items = vec![
                Element::container(
                    f,
                    "item",
                    &[("ref", "aaaaaaaa-0000-0000-0000-000000000001")],
                    Vec::new(),
                ),
                Element::container(
                    f,
                    "item",
                    &[("ref", "aaaaaaaa-0000-0000-0000-000000000002")],
                    Vec::new(),
                ),
            ];
            let objects = Element::container(f, "array", &[("name", "Objects")], items);
            let b = inst(f, "aaaaaaaa-0000-0000-0000-000000000002", "SubWorldData", vec![objects]);
            vec![a, b]
        });
        let rules = DbxSchemaRules::bfbc1_to_fb15();
        let (out, rep) = upgrade_dbx_bytes(&raw, &rules).unwrap();
        assert_eq!(rep.instances_dropped, 1);
        assert_eq!(rep.dangling_refs_cleared, 1);
        let parsed = dbx::parse(&out).unwrap();
        let sw = parsed.instances().next().unwrap();
        let objs = parsed.child(sw, "Objects").unwrap();
        assert_eq!(objs.children().len(), 1);
        assert_eq!(
            parsed.attr(&objs.children()[0], "ref"),
            Some("aaaaaaaa-0000-0000-0000-000000000002")
        );
    }

    #[test]
    fn upgrades_kynogon_hpd_v1_to_v2() {
        // Build minimal synthetic HPD v1 with 1 sector (1 node, 2 20-byte edges, trailing mesh)
        let mut v1 = vec![0u8; 0x84];
        v1[0..4].copy_from_slice(&0x3FA6_6666u32.to_le_bytes()); // 1.3f
        v1[4..8].copy_from_slice(&1u32.to_le_bytes()); // 1 sector
        v1[0x7C..0x80].copy_from_slice(&36u32.to_le_bytes()); // node_size
        v1[0x80..0x84].copy_from_slice(&20u32.to_le_bytes()); // edge_size

        let mut sec = Vec::new();
        sec.extend_from_slice(&1u32.to_le_bytes()); // 1 node
        sec.extend_from_slice(&2u32.to_le_bytes()); // 2 edges
        sec.extend_from_slice(&[0xAA; 36]); // 1 node (36 B)
        // Edge 0 (20 B)
        sec.extend_from_slice(&0x8000_0001u32.to_le_bytes());
        sec.extend_from_slice(&0u32.to_le_bytes());
        sec.extend_from_slice(&1u32.to_le_bytes());
        sec.extend_from_slice(&[0u8; 8]);
        // Edge 1 (20 B)
        sec.extend_from_slice(&0x8000_0002u32.to_le_bytes());
        sec.extend_from_slice(&1u32.to_le_bytes());
        sec.extend_from_slice(&0u32.to_le_bytes());
        sec.extend_from_slice(&[0u8; 8]);
        // Trailing mesh marker (already RuntimeMesh -> copied verbatim; InPlace Mesh conversion
        // is covered by `bfbc1::hpd::tests::cv8a_and_cv8b_upgrade_inplace_mesh_to_runtime_mesh`)
        sec.extend_from_slice(b"KynogonRuntimeMesh\0\0\x02\x00\x00\x00");

        let mut entry = [0u8; 48];
        entry[0..4].copy_from_slice(&42u32.to_le_bytes()); // sector id
        entry[0x20..0x24].copy_from_slice(&(sec.len() as u32).to_le_bytes());
        entry[0x24..0x28].copy_from_slice(&0u32.to_le_bytes());
        v1.extend_from_slice(&entry);
        v1.extend_from_slice(&[0x00, 0x00, 0x80, 0x3F, 0, 0, 0, 0]); // 8B gap
        v1.extend_from_slice(&sec);

        let (v2, rep) = upgrade_kynogon_hpd(&v1).unwrap();
        assert_eq!(rep.sectors, 1);
        assert_eq!(rep.nodes, 1);
        assert_eq!(rep.edges, 2);
        assert!(v2.starts_with(b"Kynogon HPD\0"));
        assert_eq!(u32::from_le_bytes(v2[0x0C..0x10].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(v2[0x14..0x18].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(v2[0x8C..0x90].try_into().unwrap()), 36);
        assert_eq!(u32::from_le_bytes(v2[0x90..0x94].try_into().unwrap()), 12);
        // Sector payload shrunk by 2 * (20 - 12) = 16 bytes
        let new_sz = u32::from_le_bytes(v2[0x9C + 0x20..0x9C + 0x24].try_into().unwrap()) as usize;
        assert_eq!(new_sz, sec.len() - 16);
        let mesh_pos = 0x9C + 48 + 8 + 36 + 2 * 12;
        assert_eq!(&v2[mesh_pos..mesh_pos + 20], b"KynogonRuntimeMesh\0\0");
    }

    #[test]
    fn builds_pathdata_sector_offsets_dbx() {
        let raw = build_sector_offsets_dbx("SP_01_GreenAcres", "Infantry", 0, 0);
        let parsed = dbx::parse(&raw).unwrap();
        let inst = parsed.instances().next().unwrap();
        assert_eq!(
            parsed.attr(inst, "type"),
            Some("GameSharedResources.PathdataSectorOffsets")
        );
        assert_eq!(
            parsed.child(inst, "Name").map(|e| parsed.text(e)),
            Some("Levels/SP_01_GreenAcres/precomputed/Infantry/SectorOffsets")
        );
        // DICE's XOffset / ZOffset are 4-byte integers (round XM3: texts before)
        assert_eq!(
            parsed.child(inst, "XOffset").and_then(crate::dbxvalues::i32s),
            Some(vec![0])
        );
        assert_eq!(
            parsed.child(inst, "ZOffset").and_then(crate::dbxvalues::i32s),
            Some(vec![0])
        );
    }

    #[test]
    fn maps_level_description_gold_nuggets_to_consumables() {
        let raw = partition(|f| {
            let gn_items = vec![
                Element::text(f, "item", &[], "gn_1FF8A270-1A2B-497B-9FAD-95255535EAAF"),
                Element::text(f, "item", &[], "gn_8BDF8523-4BF6-4522-82D9-304B94934859"),
                Element::text(f, "item", &[], "gn_6A83D292-2BC8-4B10-A08B-B51792DF326C"),
            ];
            let gn_arr = Element::container(f, "array", &[("name", "GoldNuggets")], gn_items);
            let desc = Element::container(f, "complex", &[("name", "Description")], vec![gn_arr]);
            vec![inst(
                f,
                "bbbbbbbb-0000-0000-0000-000000000001",
                "GameSharedResources.LevelDescriptionAsset",
                vec![desc],
            )]
        });
        let rules = DbxSchemaRules::bfbc1_to_fb15();
        let (out, rep) = upgrade_dbx_bytes(&raw, &rules).unwrap();
        assert_eq!(rep.fields_renamed, 1);
        let parsed = dbx::parse(&out).unwrap();
        let ld = parsed.instances().next().unwrap();
        let desc = parsed.child(ld, "Description").unwrap();
        assert!(parsed.child(desc, "GoldNuggets").is_none());
        let cons = parsed.child(desc, "Consumables").unwrap();
        let ids: Vec<&str> = cons.children().iter().map(|c| parsed.text(c)).collect();
        assert_eq!(
            ids,
            vec![
                "gn_1FF8A270-1A2B-497B-9FAD-95255535EAAF",
                "gn_8BDF8523-4BF6-4522-82D9-304B94934859",
                "gn_6A83D292-2BC8-4B10-A08B-B51792DF326C",
            ]
        );
    }

    #[test]
    fn upgrades_sound_template_wires_as_binary_numbers() {
        let raw = partition(|f| {
            let ev_guid = "11111111-0000-0000-0000-000000000001";
            let p_src = "22222222-0000-0000-0000-000000000001";
            let p_dst = "22222222-0000-0000-0000-000000000002";
            let p_aud_s = "33333333-0000-0000-0000-000000000001";
            let p_aud_d = "33333333-0000-0000-0000-000000000002";
            let p_unc = "44444444-0000-0000-0000-000000000001";

            let ev_item = Element::container(f, "item", &[("ref", ev_guid)], Vec::new());
            let pub_ev = Element::container(f, "array", &[("name", "PublicEvents")], vec![ev_item]);
            let tmpl = inst(
                f,
                "00000000-0000-0000-0000-000000000001",
                "Audio.SoundTemplate",
                vec![pub_ev],
            );
            let ev_name = text(f, "Name", "Start");
            let ev = inst(f, ev_guid, "Audio.SoundGraphEvent", vec![ev_name]);
            let port = |f: &mut DbxFile, g: &str, pt: &str| {
                let pf = text(f, "PortType", pt);
                inst(f, g, "Audio.SoundNodePort", vec![pf])
            };
            let ps = port(f, p_src, "SgptEvent");
            let pd = port(f, p_dst, "SgptEvent");
            let pas = port(f, p_aud_s, "SgptAudio");
            let pad = port(f, p_aud_d, "SgptAudio");
            let pu = port(f, p_unc, "SgptParam");
            let c1s = ref_field(f, "SourcePort", p_src);
            let c1d = ref_field(f, "TargetPort", p_dst);
            let conn1 = inst(
                f,
                "55555555-0000-0000-0000-000000000001",
                "Audio.SoundNodeConnection",
                vec![c1s, c1d],
            );
            let c2s = ref_field(f, "SourcePort", p_aud_s);
            let c2d = ref_field(f, "TargetPort", p_aud_d);
            let conn2 = inst(
                f,
                "55555555-0000-0000-0000-000000000002",
                "Audio.SoundNodeConnection",
                vec![c2s, c2d],
            );
            vec![tmpl, ev, ps, pd, pas, pad, pu, conn1, conn2]
        });
        let rules = DbxSchemaRules::bfbc1_to_fb15();
        let (out, _rep) = upgrade_dbx_bytes(&raw, &rules).unwrap();
        let parsed = dbx::parse(&out).unwrap();
        let tmpl = parsed.instances().next().unwrap();
        // WireCount = 2 (0 = Start event, 1 = p_src/p_dst event wire), encoded as binary i32 NUMBERS:
        assert_eq!(
            parsed.child(tmpl, "WireCount").and_then(crate::dbxvalues::i32s),
            Some(vec![2])
        );
        // AudioConnections has 1 entry (SourceId=3, TargetId=4: audio wire IDs start at WireCount + 1 in Frostbite 1.5):
        let ac = parsed.child(tmpl, "AudioConnections").unwrap();
        assert_eq!(ac.children().len(), 1);
        assert_eq!(
            parsed
                .child(&ac.children()[0], "SourceId")
                .and_then(crate::dbxvalues::i32s),
            Some(vec![3])
        );
        assert_eq!(
            parsed
                .child(&ac.children()[0], "TargetId")
                .and_then(crate::dbxvalues::i32s),
            Some(vec![4])
        );
    }

    #[test]
    fn upgrades_result_anim_tree_node_count_and_defaults() {
        let raw = partition(|f| {
            let ni0 = Element::numbers(f, "field", &[("name", "NodeIndex")], 4, &0_i32.to_be_bytes());
            let n0 = inst(
                f,
                "00000000-0000-0000-0000-000000000010",
                "Animation.BaseNodeData",
                vec![ni0],
            );
            let ni1 = Element::numbers(f, "field", &[("name", "NodeIndex")], 4, &3_i32.to_be_bytes());
            let n1 = inst(
                f,
                "00000000-0000-0000-0000-000000000011",
                "Animation.BaseNodeData",
                vec![ni1],
            );
            let i0 = Element::container(f, "item", &[("ref", "00000000-0000-0000-0000-000000000010")], vec![]);
            let i1 = Element::container(f, "item", &[("ref", "00000000-0000-0000-0000-000000000011")], vec![]);
            let nodes = Element::container(f, "array", &[("name", "Nodes")], vec![i0, i1]);
            let bi = Element::numbers(f, "field", &[("name", "BlendInTime")], 4, &0.25_f32.to_be_bytes());
            let rat = inst(
                f,
                "00000000-0000-0000-0000-000000000001",
                "Animation.ResultAnimTreeData",
                vec![nodes, bi],
            );
            vec![rat, n0, n1]
        });
        let rules = DbxSchemaRules::bfbc1_to_fb15();
        let (out, rep) = upgrade_dbx_bytes(&raw, &rules).unwrap();
        assert!(rep.fields_injected >= 3);
        let parsed = dbx::parse(&out).unwrap();
        let rat = parsed.instances().next().unwrap();
        assert_eq!(
            parsed.child(rat, "NodeCount").and_then(crate::dbxvalues::i32s),
            Some(vec![4])
        );
        assert_eq!(
            parsed
                .child(rat, "RagdollInfluenceMapIndex")
                .and_then(crate::dbxvalues::i32s),
            Some(vec![-2])
        );
        assert_eq!(
            parsed.child(rat, "BlendOutTime").and_then(crate::dbxvalues::i32s),
            Some(vec![0.25_f32.to_bits().cast_signed()])
        );
    }

    // BC1-FIX-05: the soldier trees' parameter names (names only, from DICE's and BFBC1's trees; no EA bytes).
    const DICE_1P: [&str; 4] = [
        "AimBody AlwaysAimHead Climb Cover Dead ExternalLowerBody ExternalUpperBody Falling Impact Jump Move Parachute PlayingCutscene PoseTransitionsDisabled Revived Rotate RotateLeft Sprint SprintRecover SprintStopped Swim Talk TalkGenericLipsync TalkGestures TalkRadio",
        "DeathType ImpactDirection Pose Readiness",
        "AbsoluteTime ClimbingCycle DeltaTime ImpactStrength LadderHeightLeft LadderTransitionProgress MovementAngle MovementCycle MovementSpeed PreStopAverageSpeed RotationAngle RotationSpeed RotationTime RunTime",
        "AimTargetPositionHead",
    ];
    const BFBC1_1P: [&str; 4] = [
        "Swim AlwaysAimHead Climb Cover Dead ExternalLowerBody ExternalUpperBody Falling Impact Jump Move PlayingCutscene PoseTransitionsDisabled Rotate RotateLeft Sprint SprintRecover SprintStopped Talk TalkGenericLipsync TalkGestures TalkRadio",
        "ImpactDirection Pose Readiness",
        DICE_1P[2],
        DICE_1P[3],
    ];
    const DICE_3P: [&str; 4] = [
        "AICoverInOutAnimTrigger AIGoingForCover AIStateInCrouchCover AIStateInStandCover AIStateLeftCorner AIStateRightCorner AIStateUnderFire AimBody AltDeploy AlwaysAimHead Climb Dead DeathAnimation Deploy Falling Impact Jump MeleeAttack Move MoveStopped MovementFront OneHanded OneHandedAiming Parachute PlayingCutscene PoseTransitionsDisabled ReadinessTransitionsDisabled Reload Revived Rotate Sprint SprintRecover SprintStopped Swim Talk TalkGenericLipsync TalkGestures TalkRadio",
        "AICoverInOutIndex DeathType ImpactDirection MoveStartPose Pose PoseAfterTransition Readiness ReadinessAfterTransition WeaponBaseSet",
        "AbsoluteTime ClimbingCycle DeathAnimationTime DeltaTime ImpactStrength LadderHeightLeft LadderTransitionProgress LeaningEnableWeight MoveWeight MovementAngle MovementCycle MovementSpeed PreStopAverageSpeed RotationAngle RotationSpeed RotationTime RunDownFactor RunStraightFactor RunTime RunUpFactor SurfaceAngle TimeSinceStartMoving Weight_CoverInOut Weight_CutsceneFacial Weight_ExternalAnimation Weight_RandomIdle Weight_Reload Weight_UnstoppableCoverAnim Weight_VoiceOverAnimation Weight_WeaponIdle",
        "AimTargetPositionHead",
    ];
    const BFBC1_3P: [&str; 4] = [
        "AimBody AltDeploy AlwaysAimHead Climb Cover Dead Deploy Falling Impact Jump MeleeAttack Move MovementFront OneHanded OneHandedAiming PlayingCutscene PoseTransitionsDisabled Reload Rotate RotateLeft Sprint SprintRecover SprintStopped Swim Talk TalkGenericLipsync TalkGestures TalkRadio",
        "Pose PoseAfterTransition Readiness ReadinessAfterTransition",
        "AbsoluteTime ClimbingCycle DeltaTime ExternalAnimation ImpactStrength LadderHeightLeft LadderTransitionProgress MovementAngle MovementCycle MovementSpeed PreStopAverageSpeed RotationAngle RotationSpeed RotationTime RunTime Time_RotateLeft Time_RotateRight Weight_ExternalAnimation Weight_Idle Weight_RandomIdle Weight_Reload Weight_RotateLeft Weight_WeaponIdle Weigth_RotateRight",
        "AimTargetPositionHead",
    ];
    /// The names the soldier animation update (0x7A8B50) uses without a null check: every soldier tree needs them.
    const UNCHECKED: [&str; 4] = [
        "Move Sprint SprintRecover SprintStopped Rotate Swim Falling Talk TalkGenericLipsync TalkGestures TalkRadio Jump PoseTransitionsDisabled Climb Impact Dead PlayingCutscene Revived",
        "Pose Readiness DeathType",
        "MovementSpeed MovementAngle MovementCycle PreStopAverageSpeed RotationSpeed RotationAngle RotationTime ClimbingCycle LadderHeightLeft ImpactStrength LadderTransitionProgress",
        "AimTargetPositionHead",
    ];
    const PARAM_TYPES: [&str; 4] = [
        "Animation.BoolParameter",
        "Animation.IntParameter",
        "Animation.FloatParameter",
        "Animation.Vec3Parameter",
    ];

    /// A BFBC1-shaped soldier tree partition: its `AnimTreeData`, a `ParameterGroupData` listing every parameter and
    /// its five type groups (bool, int, float, vec3, an empty matrix group), and the parameters, indexed in list order.
    fn soldier_tree(tree_guid: &str, tree_name: &str, names: [&str; 4]) -> Vec<u8> {
        partition(|f| {
            let mut params = Vec::new();
            let mut all_items = Vec::new();
            let mut groups = Vec::new();
            let mut n = 0u32;
            for (grp, list) in names.iter().enumerate() {
                let mut grp_items = Vec::new();
                for (i, name) in list.split_whitespace().enumerate() {
                    n += 1;
                    let g = format!("cccccccc-0000-4000-8000-{n:012x}");
                    let nm = text(f, "Name", name);
                    let di = Element::numbers(f, "field", &[("name", "DataIndex")], 4, &(i as i32).to_be_bytes());
                    params.push(inst(f, &g, PARAM_TYPES[grp], vec![nm, di]));
                    all_items.push(Element::text(f, "item", &[("ref", &g)], ""));
                    grp_items.push(Element::text(f, "item", &[("ref", &g)], ""));
                }
                let arr = Element::container(f, "array", &[("name", "Parameters")], grp_items);
                groups.push(Element::container(f, "complex", &[], vec![arr]));
            }
            let empty = Element::container(f, "array", &[("name", "Parameters")], Vec::new());
            groups.push(Element::container(f, "complex", &[], vec![empty]));
            let all = Element::container(f, "array", &[("name", "Parameters")], all_items);
            let tg = Element::container(f, "array", &[("name", "ParametersTypeGroups")], groups);
            let pg = inst(
                f,
                "0a778c1e-33f8-4b92-a13a-f20b49e45130",
                "Animation.ParameterGroupData",
                vec![all, tg],
            );
            let nm = text(f, "Name", tree_name);
            let pgr = ref_field(f, "ParameterGroupData", "0a778c1e-33f8-4b92-a13a-f20b49e45130");
            let tree = inst(f, tree_guid, "Animation.AnimTreeData", vec![nm, pgr]);
            let mut out = vec![tree, pg];
            out.extend(params);
            out
        })
    }

    /// Per type group: name -> (`DataIndex`, instance GUID); and every reference item of the group lists, with its kind.
    #[allow(clippy::type_complexity)]
    fn tree_params(raw: &[u8]) -> ([BTreeMap<String, (i32, String)>; 4], Vec<(usize, String, u8)>) {
        let parsed = dbx::parse(raw).unwrap();
        let mut by_type: [BTreeMap<String, (i32, String)>; 4] = Default::default();
        let mut items = Vec::new();
        for i in parsed.instances() {
            let ty = parsed.attr(i, "type").unwrap_or_default();
            if let Some(grp) = PARAM_TYPES.iter().position(|t| *t == ty) {
                let name = parsed.text(parsed.child(i, "Name").unwrap()).to_owned();
                let di = crate::dbxvalues::i32s(parsed.child(i, "DataIndex").unwrap()).unwrap()[0];
                by_type[grp].insert(name, (di, parsed.attr(i, "guid").unwrap().to_owned()));
            }
            if ty == "Animation.ParameterGroupData" {
                for it in parsed.child(i, "Parameters").unwrap().children() {
                    items.push((usize::MAX, parsed.attr(it, "ref").unwrap().to_owned(), it.kind));
                }
                for (grp, c) in parsed
                    .child(i, "ParametersTypeGroups")
                    .unwrap()
                    .children()
                    .iter()
                    .enumerate()
                {
                    for it in parsed.child(c, "Parameters").unwrap().children() {
                        items.push((grp, parsed.attr(it, "ref").unwrap().to_owned(), it.kind));
                    }
                }
            }
        }
        (by_type, items)
    }

    const TREE_1P: &str = "0E7870C8-7914-4EA8-B320-BD9D71672AE7";
    const TREE_3P: &str = "047266C0-0A97-4DF9-B967-56C0824B150D";

    #[test]
    fn bc1_fix_05_1p_tree_gets_dices_missing_parameters_once() {
        let rules = DbxSchemaRules::bfbc1_to_fb15();
        let raw = soldier_tree(TREE_1P, "Characters/AnimTree/SoldierAnimTree1p", BFBC1_1P);
        let (out, rep) = upgrade_dbx_bytes(&raw, &rules).unwrap();
        assert_eq!(rep.fields_injected, 4);
        let (by_type, items) = tree_params(&out);
        // DICE's DataIndex values for the four parameters, and the 1P tree's own GUID prefix
        for (grp, name, idx) in [
            (0, "Parachute", 22),
            (0, "AimBody", 23),
            (0, "Revived", 24),
            (1, "DeathType", 3),
        ] {
            let (di, guid) = &by_type[grp][name];
            assert_eq!(*di, idx, "{name}");
            assert!(guid.starts_with("bfbc1001-"), "{name}: {guid}");
            // listed once in Parameters and once in its own type group
            let lists: Vec<usize> = items.iter().filter(|(_, r, _)| r == guid).map(|(g, ..)| *g).collect();
            assert_eq!(lists, vec![usize::MAX, grp], "{name}");
        }
        // every reference item, injected or not, is a text element as DICE writes them
        assert!(items.iter().all(|(_, _, k)| *k == dbx::TEXT));
        // DataIndex unique per type group
        for m in &by_type {
            let idx: BTreeSet<i32> = m.values().map(|(d, _)| *d).collect();
            assert_eq!(idx.len(), m.len());
        }
        // a second run adds nothing and returns the same bytes
        let (again, rep2) = upgrade_dbx_bytes(&out, &rules).unwrap();
        assert_eq!(rep2.fields_injected, 0);
        assert_eq!(again, out);
    }

    #[test]
    fn bc1_fix_05_soldier_trees_cover_dices_names_and_the_unchecked_names() {
        let rules = DbxSchemaRules::bfbc1_to_fb15();
        for (guid, name, bfbc1, dice) in [
            (TREE_1P, "Characters/AnimTree/SoldierAnimTree1p", BFBC1_1P, DICE_1P),
            (TREE_3P, "Characters/AnimTree/SoldierAnimTree3p", BFBC1_3P, DICE_3P),
        ] {
            let (out, _) = upgrade_dbx_bytes(&soldier_tree(guid, name, bfbc1), &rules).unwrap();
            let (by_type, items) = tree_params(&out);
            for grp in 0..4 {
                for want in dice[grp].split_whitespace().chain(UNCHECKED[grp].split_whitespace()) {
                    assert!(
                        by_type[grp].contains_key(want),
                        "{name}: {} lacks {want}",
                        PARAM_TYPES[grp]
                    );
                }
            }
            assert!(items.iter().all(|(_, _, k)| *k == dbx::TEXT), "{name}");
        }
    }

    #[test]
    fn bc1_fix_05_tree_matched_by_guid_or_name_with_a_level_variant_suffix() {
        let rules = DbxSchemaRules::bfbc1_to_fb15();
        let other = "12345678-0000-4000-8000-000000000001";
        // BC1-FIX-06B's level variant: a new GUID, the name with a level suffix
        let renamed = soldier_tree(other, "Characters/AnimTree/SoldierAnimTree1p_sp06", BFBC1_1P);
        assert_eq!(upgrade_dbx_bytes(&renamed, &rules).unwrap().1.fields_injected, 4);
        // DICE's primary GUID under another name
        let by_guid = soldier_tree(TREE_1P, "Characters/AnimTree/Renamed", BFBC1_1P);
        assert_eq!(upgrade_dbx_bytes(&by_guid, &rules).unwrap().1.fields_injected, 4);
        // another tree that only starts with the soldier tree's name is left alone
        let rif = soldier_tree(other, "Characters/AnimTree/SoldierAnimTree1pRif", BFBC1_1P);
        let (out, rep) = upgrade_dbx_bytes(&rif, &rules).unwrap();
        assert_eq!(rep.fields_injected, 0);
        assert_eq!(out, rif);
    }

    /// BC1-PORT-04: every BFBC1 seat class (`PlayerEntryComponentData` and its subclasses) leaves the converter on
    /// BFBC2 PC's concept partition with the mapping DICE's seats of that kind use, written right after the concept;
    /// the console partitions' own `InputActionMaps` arrays are not seats and stay; a second run changes nothing.
    #[test]
    #[allow(clippy::too_many_lines, reason = "one row per BFBC1 seat kind")]
    fn bc1_port_04_seats_take_bfbc2_pc_input_partitions() {
        let rules = DbxSchemaRules::bfbc1_to_fb15();
        let g = "00000000-0000-4000-8000-0000000000";
        let seats = [
            (
                "PlayerEntryComponentData",
                "objects/vehicles/common/input/carvehicleinput/b17e0f3b-bd37-4248-ae7c-b45a7de55e88",
                VEHICLE_CONCEPTS,
                VEHICLE_MAP,
            ),
            (
                "PlayerEntryComponentData",
                "objects/vehicles/common/input/tankvehicleinput/f45ac45f-915c-4582-9b29-f51a9e165b81",
                VEHICLE_CONCEPTS,
                VEHICLE_MAP,
            ),
            (
                "PlayerEntryComponentData",
                "objects/vehicles/common/input/boatvehicleinput/0b9c4e1a-1111-2222-3333-444455556666",
                VEHICLE_CONCEPTS,
                VEHICLE_MAP,
            ),
            (
                "PlayerEntryComponentData",
                "objects/vehicles/common/input/gunnervehicleinput/5d708172-1690-4db6-b828-c977ab866b11",
                VEHICLE_CONCEPTS,
                GUNNER_MAP,
            ),
            (
                "PlayerEntryComponentData",
                "objects/vehicles/common/input/artilleryvehicleinput/0b9c4e1a-1111-2222-3333-444455556667",
                VEHICLE_CONCEPTS,
                GUNNER_MAP,
            ),
            (
                "PlayerEntryComponentData",
                "objects/vehicles/common/input/helivehicleinput/0b9c4e1a-1111-2222-3333-444455556668",
                AIR_CONCEPTS,
                AIR_MAP,
            ),
            (
                "PlayerEntryComponentData",
                "objects/soldiers/common/defaultsoldierinput/f58bd403-daa2-4e62-9518-1899aaf67eb6",
                SOLDIER_CONCEPTS,
                SOLDIER_MAP,
            ),
            (
                "SoldierEntryComponentData",
                "objects/vehicles/common/input/soldiervehicleinput/41c7e49a-a882-4705-a35e-66a818c43749",
                SOLDIER_CONCEPTS,
                SOLDIER_MAP,
            ),
            (
                "RemoteEntryComponentData",
                "objects/weapons/common/input/laserguidedbombinput/d4eba4c2-1aca-4187-bc7d-f3cba9cc4ebf",
                AIR_CONCEPTS,
                UAV_MAP,
            ),
            (
                "RemoteEntryComponentData",
                "objects/weapons/common/input/cruisemissileinput/0b9c4e1a-1111-2222-3333-444455556669",
                AIR_CONCEPTS,
                UAV_MAP,
            ),
            (
                "RemoteEntryComponentData",
                "objects/weapons/common/input/artilleryshellinput/0b9c4e1a-1111-2222-3333-44445555666a",
                AIR_CONCEPTS,
                UAV_MAP,
            ),
        ];
        let raw = partition(|f| {
            let mut out: Vec<Element> = seats
                .iter()
                .enumerate()
                .map(|(i, (ty, r, ..))| {
                    let concept = ref_field(f, "InputActionMaps", r);
                    let after = text(f, "EntryClass", "ecPrimary");
                    inst(
                        f,
                        &format!("{g}{i:02x}"),
                        &format!("GameSharedResources.{ty}"),
                        vec![concept, after],
                    )
                })
                .collect();
            // a console partition's own action-map list (not a seat)
            let item = Element::text(f, "item", &[("ref", "abcdef00-0000-4000-8000-000000000001")], "");
            let arr = Element::container(f, "array", &[("name", "InputActionMaps")], vec![item]);
            out.push(inst(
                f,
                "abcdef00-0000-4000-8000-000000000000",
                "GameSharedResources.InputActionsData",
                vec![arr],
            ));
            out
        });
        let (out, rep) = upgrade_dbx_bytes(&raw, &rules).unwrap();
        assert_eq!(rep.fields_injected, seats.len());
        assert_eq!(rep.refs_updated, seats.len());
        let xml = dbx::to_xml(&out).unwrap();
        // per seat: its fields in order, as (name, ref) pairs
        let mut per_seat: Vec<Vec<(String, String)>> = Vec::new();
        for line in xml.lines().map(str::trim) {
            if line.starts_with("<instance ") {
                per_seat.push(Vec::new());
            } else if let Some(cur) = per_seat.last_mut()
                && line.starts_with("<field ")
            {
                let get = |k: &str| {
                    line.split(&format!("{k}=\""))
                        .nth(1)
                        .and_then(|r| r.split('"').next())
                        .unwrap_or_default()
                        .to_owned()
                };
                cur.push((get("name"), get("ref")));
            }
        }
        for (i, (ty, r, concept, mapping)) in seats.iter().enumerate() {
            let fields = &per_seat[i];
            assert_eq!(
                fields[0],
                ("InputConceptDefinition".to_owned(), (*concept).to_owned()),
                "{ty} {r}"
            );
            assert_eq!(
                fields[1],
                ("InputMapping".to_owned(), (*mapping).to_owned()),
                "{ty} {r}"
            );
            assert_eq!(fields[2].0, "EntryClass");
            assert_eq!(bfbc1_seat_input(r), Some((*concept, *mapping)));
        }
        assert!(
            xml.contains("<array name=\"InputActionMaps\">"),
            "the console partition's list is kept"
        );
        // BFBC2 references are not console partitions
        for r in [SOLDIER_CONCEPTS, VEHICLE_CONCEPTS, AIR_CONCEPTS, "null", ""] {
            assert_eq!(bfbc1_seat_input(r), None, "{r}");
        }
        let (again, rep2) = upgrade_dbx_bytes(&out, &rules).unwrap();
        assert!(!rep2.changed(), "{rep2:?}");
        assert_eq!(again, out);
        for ty in ENTRY_COMPONENT_TYPES {
            assert!(
                rules
                    .field_renames
                    .contains_key(&((*ty).to_owned(), "InputActionMaps".to_owned())),
                "{ty}"
            );
        }
    }
}
