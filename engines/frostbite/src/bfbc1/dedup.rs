//! Shared-common `FbRB` bundle deduplication (path-based and GUID-aware).
#![deny(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use crate::dbx;
use crate::fbrb::Bundle;

/// Structural part/health-state signature of a `StaticModelEntityData` DBX partition
/// (`StaticModelEntityData.Components` counts and paired `PartComponentData.HealthStates` counts).
///
/// Returns `None` for non-`StaticModelEntityData` partitions (such as vehicles, which are
/// intentionally deduplicated against PC BFBC2's `sp_common`/`mp_common`).
///
/// DICE reused the same partition/instance GUIDs between BFBC1 (Destruction 1.0) and BFBC2
/// (Destruction 2.0) on props like `WallWooden_t01v01_Br` (1 part -> 6 parts),
/// `WallWooden_t01v02_Br` (1 -> 5), `RoadsideRail_t01v01` (0 -> 1), and `GateCheckpoint` (0 -> 2).
/// Deduplicating those against BC2's `sp_common`/`mp_common` causes `StaticModelGroupMember`
/// (`0x0071C5B6`/`0x0071C5C2`) to read past `FirstPartHealthStateIndices` and Havok
/// (`0x00A9E881`) to index mismatched child shapes.
fn dbx_static_model_part_signature(data: &[u8]) -> Option<(Vec<usize>, Vec<usize>)> {
    let tree = dbx::parse_tree(data).ok()?;
    let mut sm_comps = Vec::new();
    let mut part_hs = Vec::new();
    for root in tree.roots() {
        for inst in root.children() {
            let Some(ty) = inst.attr("type") else {
                continue;
            };
            if ty.contains("StaticModelEntityData") {
                let count = inst.child("Components").map_or(0, |c| c.children().count());
                sm_comps.push(count);
            } else if ty.contains("PartComponentData") {
                let count = inst.child("HealthStates").map_or(0, |c| c.children().count());
                part_hs.push(count);
            }
        }
    }
    if sm_comps.is_empty() {
        return None;
    }
    Some((sm_comps, part_hs))
}
/// Removes entries from a self-contained BFBC1 `level-00.fbrb` archive whose case-insensitive
/// paths already exist in a shared `bfbc1_common` archive, returning `(deduped_archive, removed_count)`.
#[must_use]
pub fn deduplicate_common_entries(level_arc: &Bundle, common_paths: &BTreeSet<String>) -> (Bundle, usize) {
    let mut kept = Vec::with_capacity(level_arc.entries.len());
    let mut removed = 0usize;
    for entry in &level_arc.entries {
        if common_paths.contains(&entry.name.to_ascii_lowercase()) {
            removed += 1;
        } else {
            kept.push(entry.clone());
        }
    }
    (
        Bundle {
            version: level_arc.version,
            layout: level_arc.layout,
            entries: kept,
        },
        removed,
    )
}

fn is_guid_bytes(s: &[u8]) -> bool {
    let Ok(arr): Result<&[u8; 36], _> = s.try_into() else {
        return false;
    };
    arr[8] == b'-'
        && arr[13] == b'-'
        && arr[18] == b'-'
        && arr[23] == b'-'
        && arr
            .iter()
            .enumerate()
            .all(|(i, &b)| matches!(i, 8 | 13 | 18 | 23) || b.is_ascii_hexdigit())
}

fn lower_guid_array(s: &[u8]) -> Option<[u8; 36]> {
    let arr: &[u8; 36] = s.try_into().ok()?;
    let mut out = [0u8; 36];
    for (dst, &src) in out.iter_mut().zip(arr.iter()) {
        *dst = src.to_ascii_lowercase();
    }
    Some(out)
}

/// Extracts all 36-byte ASCII GUIDs (lowercased) present in `data` using SIMD-accelerated
/// hyphen scanning (`memchr`) so subsequent membership queries are `O(log G)` instead of `O(N)`.
fn extract_guids_lower(data: &[u8]) -> BTreeSet<[u8; 36]> {
    let mut guids = BTreeSet::new();
    for dash_pos in memchr::memchr_iter(b'-', data) {
        if let Some(start) = dash_pos.checked_sub(8)
            && let Some(cand) = data.get(start..start + 36)
            && is_guid_bytes(cand)
            && let Some(lower) = lower_guid_array(cand)
        {
            guids.insert(lower);
        }
    }
    guids
}

fn is_stem_protected(lower: &str, protected_stems: &BTreeSet<String>) -> bool {
    if protected_stems.is_empty() {
        return false;
    }
    if let Some(stem) = lower.strip_suffix(".dbx").or_else(|| lower.strip_suffix(".res"))
        && protected_stems.contains(stem)
    {
        return true;
    }
    for (idx, _) in lower.match_indices('_') {
        if let Some(prefix) = lower.get(..idx)
            && protected_stems.contains(prefix)
        {
            return true;
        }
    }
    false
}

/// Options controlling GUID-aware deduplication of a BFBC1 level archive against PC `mp_common`/`sp_common`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DedupOptions {
    /// When `true`, preserves BFBC1 weapon/projectile tuning DBX partitions (`WeaponFiringData`,
    /// `FiringFunctionData`, `BulletEntityData`, `SoldierWeaponData`) whose contents differ from
    /// PC `mp_common`/`sp_common`, keeping BFBC1's authentic fire rate, recoil, and damage feel.
    pub preserve_weapon_tuning: bool,
    /// `BC1-DICE` (`AUD-D1`, `MESH-6`, `TEX-3`, `AUD-D3`): When `true`, only deduplicates `.res`
    /// assets (meshes, textures, etc.) whose converted content bytes match `common_arc` identically;
    /// any BFBC1 `.res` whose content differs from DICE's PC BFBC2 copy (such as `Harbour_Fence_4` /
    /// `Harbour_Fence_5` LOD1 vertex layouts or distinct BFBC1 textures/meshes) is preserved from BFBC1.
    pub content_match_res: bool,
}

fn is_weapon_tuning_dbx(data: &[u8]) -> bool {
    let Ok(tree) = dbx::parse_tree(data) else {
        return false;
    };
    for root in tree.roots() {
        for inst in root.children() {
            if let Some(ty) = inst.attr("type")
                && (ty.contains("WeaponFiringData")
                    || ty.contains("FiringFunctionData")
                    || ty.contains("BulletEntityData")
                    || ty.contains("SoldierWeaponData"))
            {
                return true;
            }
        }
    }
    false
}

/// GUID-aware deduplication of a BFBC1 level archive against PC BFBC2's `mp_common`.
///
/// Removes entries whose path exists in `common_arc`, **except** when any DBX in `level_arc`
/// references `<partition>/<guid>` whose `<guid>` is absent from `common_arc`'s DBX — in which
/// case `<partition>.dbx` and all paired `.res` files sharing that stem (`<partition>.res`,
/// `<partition>_*`) are preserved from `level_arc`.
#[must_use]
pub fn deduplicate_common_entries_guid_aware(level_arc: &Bundle, common_arc: &Bundle) -> (Bundle, usize) {
    deduplicate_common_entries_with_options(level_arc, common_arc, DedupOptions::default())
}

/// GUID-aware deduplication with explicit [`DedupOptions`] (including optional BFBC1 weapon-tuning
/// preservation).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn deduplicate_common_entries_with_options(
    level_arc: &Bundle,
    common_arc: &Bundle,
    opts: DedupOptions,
) -> (Bundle, usize) {
    let mut common_paths = BTreeSet::new();
    let mut common_dbx: BTreeMap<String, &[u8]> = BTreeMap::new();
    let mut common_types: BTreeMap<String, &str> = BTreeMap::new();
    let mut common_res: BTreeMap<String, &[u8]> = BTreeMap::new();
    for entry in &common_arc.entries {
        if entry.data.is_empty() || entry.flags == 0 {
            continue;
        }
        let lower = entry.name.replace('\\', "/").to_ascii_lowercase();
        if let Some(stem) = lower.strip_suffix(".dbx") {
            common_dbx.insert(stem.to_owned(), entry.data.as_slice());
        } else if std::path::Path::new(&lower)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("res"))
        {
            common_res.insert(lower.clone(), entry.data.as_slice());
        }
        common_types.insert(lower.clone(), entry.type_name.as_str());
        common_paths.insert(lower);
    }

    // Lazily indexed GUID sets per referenced common DBX partition (`O(log G)` lookup).
    let mut common_guid_cache: BTreeMap<String, BTreeSet<[u8; 36]>> = BTreeMap::new();
    let mut protected_stems: BTreeSet<String> = BTreeSet::new();
    for entry in &level_arc.entries {
        if !entry.name.to_ascii_lowercase().ends_with(".dbx") || entry.data.len() < 40 {
            continue;
        }
        let d = entry.data.as_slice();
        for slash in memchr::memchr_iter(b'/', d) {
            let Some(guid_slice) = d.get(slash + 1..slash + 37) else {
                continue;
            };
            if !is_guid_bytes(guid_slice) {
                continue;
            }
            let mut start = slash;
            while start > 0
                && d.get(start - 1)
                    .is_some_and(|&c| (0x20..0x7F).contains(&c) && c != b'"')
            {
                start -= 1;
            }
            if let Some(part_bytes) = d.get(start..slash)
                && !part_bytes.is_empty()
            {
                let part = String::from_utf8_lossy(part_bytes)
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                if protected_stems.contains(&part) {
                    continue;
                }
                if let Some(&com_bytes) = common_dbx.get(&part)
                    && let Some(guid_lower) = lower_guid_array(guid_slice)
                {
                    let guid_set = common_guid_cache
                        .entry(part.clone())
                        .or_insert_with(|| extract_guids_lower(com_bytes));
                    if !guid_set.contains(&guid_lower) {
                        protected_stems.insert(part);
                    }
                }
            }
        }
    }

    // Protect any shared `StaticModelEntityData` DBX whose `Components` or `HealthStates`
    // topology differs between BFBC1 and `common_arc` (excluding vehicles, which return `None`),
    // AND any shared `.res` whose Frostbite resource type changed (e.g. `CompositeMeshSet` in
    // BFBC1 vs `RigidMeshSet` in BFBC2 on `wallstandheight_t01v02` and `pilebricks_t01v01_br`).
    for entry in &level_arc.entries {
        let lower = entry.name.replace('\\', "/").to_ascii_lowercase();
        if let Some(stem) = lower.strip_suffix(".dbx") {
            if !protected_stems.contains(stem)
                && let Some(&com_bytes) = common_dbx.get(stem)
            {
                let sig_differs = matches!(
                    (
                        dbx_static_model_part_signature(&entry.data),
                        dbx_static_model_part_signature(com_bytes),
                    ),
                    (Some(lvl_sig), Some(com_sig)) if lvl_sig != com_sig
                );
                let tuning_differs = opts.preserve_weapon_tuning
                    && entry.data.as_slice() != com_bytes
                    && is_weapon_tuning_dbx(&entry.data);
                if sig_differs || tuning_differs {
                    protected_stems.insert(stem.to_owned());
                }
            }
        } else if let Some(stem) = lower.strip_suffix(".res") {
            let type_differs = common_types
                .get(&lower)
                .is_some_and(|&com_ty| !entry.type_name.eq_ignore_ascii_case(com_ty));
            let content_differs = opts.content_match_res
                && common_res
                    .get(&lower)
                    .is_some_and(|&com_bytes| entry.data.as_slice() != com_bytes);
            if type_differs || content_differs {
                protected_stems.insert(stem.to_owned());
                if let Some(base) = stem.strip_suffix("_mesh") {
                    protected_stems.insert(base.to_owned());
                }
            }
        }
    }

    let mut kept = Vec::with_capacity(level_arc.entries.len());
    let mut removed = 0usize;
    for entry in &level_arc.entries {
        let lower = entry.name.replace('\\', "/").to_ascii_lowercase();
        if !is_stem_protected(&lower, &protected_stems) && common_paths.contains(&lower) {
            removed += 1;
        } else {
            kept.push(entry.clone());
        }
    }
    (
        Bundle {
            version: level_arc.version,
            layout: level_arc.layout,
            entries: kept,
        },
        removed,
    )
}

/// Content-proof record for one vehicle/weapon partition evaluated against `mp_common` (`CV5a`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupPartitionProof {
    /// Lowercased partition path inside the bundle.
    pub path: String,
    /// `true` if the partition was removed by [`deduplicate_common_entries_guid_aware`].
    pub removed: bool,
    /// Number of GUIDs in `level_arc` present in `common_arc`'s matching DBX.
    pub matched_guids: usize,
    /// Number of GUIDs in `level_arc` missing from `common_arc`'s matching DBX.
    pub missing_guids: usize,
}

/// Field/GUID-compare every shared vehicle/weapon `.dbx` partition between `level_arc` and
/// `common_arc` (`CV5a` / `BC1-DICE` content proof).
///
/// Guarantees that every removed partition has `missing_guids == 0` relative to `common_arc`.
#[must_use]
pub fn verify_dedup_content(level_arc: &Bundle, common_arc: &Bundle) -> Vec<DedupPartitionProof> {
    let (deduped, _) = deduplicate_common_entries_guid_aware(level_arc, common_arc);
    let kept_paths: BTreeSet<String> = deduped
        .entries
        .iter()
        .map(|e| e.name.replace('\\', "/").to_ascii_lowercase())
        .collect();
    let common_dbx: BTreeMap<String, &[u8]> = common_arc
        .entries
        .iter()
        .filter(|e| !e.data.is_empty() && e.flags != 0)
        .map(|e| (e.name.replace('\\', "/").to_ascii_lowercase(), e.data.as_slice()))
        .collect();

    let mut proofs = Vec::new();
    for entry in &level_arc.entries {
        let lower = entry.name.replace('\\', "/").to_ascii_lowercase();
        if !std::path::Path::new(&lower)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dbx"))
            || !(lower.contains("vehicles/") || lower.contains("weapons/"))
        {
            continue;
        }
        let Some(&com_bytes) = common_dbx.get(&lower) else {
            continue;
        };
        let lvl_guids = extract_guids_lower(&entry.data);
        let com_guids = extract_guids_lower(com_bytes);
        let matched = lvl_guids.iter().filter(|g| com_guids.contains(*g)).count();
        let missing = lvl_guids.len().saturating_sub(matched);
        proofs.push(DedupPartitionProof {
            removed: !kept_paths.contains(&lower),
            path: lower,
            matched_guids: matched,
            missing_guids: missing,
        });
    }
    proofs
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::fbrb::BundleEntry;

    #[test]
    fn cv5a_dedup_content_proof_preserves_missing_guid_partitions_and_removes_identical() {
        let g_shared = "11111111-2222-3333-4444-555555555555";
        let g_unique = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        let level_arc = Bundle::new(vec![
            BundleEntry::new(
                "Objects/Vehicles/Tank.dbx",
                "<non-resource>",
                format!("ref=\"Objects/Vehicles/Tank/{g_shared}\"").into_bytes(),
            ),
            BundleEntry::new(
                "Objects/Weapons/Rifle.dbx",
                "<non-resource>",
                format!("ref=\"Objects/Weapons/Rifle/{g_unique}\"").into_bytes(),
            ),
        ]);
        let common_arc = Bundle::new(vec![
            BundleEntry::new(
                "Objects/Vehicles/Tank.dbx",
                "<non-resource>",
                g_shared.as_bytes().to_vec(),
            ),
            BundleEntry::new(
                "Objects/Weapons/Rifle.dbx",
                "<non-resource>",
                g_shared.as_bytes().to_vec(),
            ),
        ]);
        let proofs = verify_dedup_content(&level_arc, &common_arc);
        assert_eq!(proofs.len(), 2);
        let tank = proofs.iter().find(|p| p.path.ends_with("tank.dbx"));
        assert!(tank.is_some_and(|p| p.removed && p.missing_guids == 0));
        let rifle = proofs.iter().find(|p| p.path.ends_with("rifle.dbx"));
        assert!(rifle.is_some_and(|p| !p.removed && p.missing_guids == 1));
    }

    #[test]
    fn dedup_preserves_static_model_when_part_count_differs() {
        let make_sm_dbx = |comp_count: usize| -> Vec<u8> {
            let mut f = dbx::DbxFile::default();
            let items: Vec<dbx::Element> = (0..comp_count)
                .map(|i| {
                    dbx::Element::text(
                        &mut f,
                        "item",
                        &[("ref", &format!("00000000-0000-0000-0000-{i:012}"))],
                        "",
                    )
                })
                .collect();
            let comps = dbx::Element::container(&mut f, "array", &[("name", "Components")], items);
            let inst = dbx::Element::container(
                &mut f,
                "instance",
                &[
                    ("guid", "10a59ebe-1156-45d7-98b9-a0bb220f8d98"),
                    ("type", "GameSharedResources.StaticModelEntityData"),
                ],
                vec![comps],
            );
            let part = dbx::Element::container(&mut f, "partition", &[], vec![inst]);
            f.roots.push(part);
            dbx::write(&f).expect("write dbx")
        };

        let level_arc = Bundle::new(vec![
            BundleEntry::new(
                "Objects/Street_Objects/WallWooden_t01v01_Br/WallWooden_t01v01_Br.dbx",
                "<non-resource>",
                make_sm_dbx(1),
            ),
            BundleEntry::new(
                "Objects/Street_Objects/WallWooden_t01v01_Br/WallWooden_t01v01_Br_havok.res",
                "HavokAsset",
                vec![1, 2, 3, 4],
            ),
        ]);
        let common_arc = Bundle::new(vec![
            BundleEntry::new(
                "Objects/Street_Objects/WallWooden_t01v01_Br/WallWooden_t01v01_Br.dbx",
                "<non-resource>",
                make_sm_dbx(6),
            ),
            BundleEntry::new(
                "Objects/Street_Objects/WallWooden_t01v01_Br/WallWooden_t01v01_Br_havok.res",
                "HavokAsset",
                vec![5, 6, 7, 8],
            ),
        ]);

        let (deduped, removed) = deduplicate_common_entries_guid_aware(&level_arc, &common_arc);
        assert_eq!(removed, 0, "mismatched Destruction 1.0 vs 2.0 prop must not be deduped");
        assert_eq!(deduped.entries.len(), 2);
    }

    #[test]
    fn dedup_preserves_mesh_when_resource_type_changes() {
        let level_arc = Bundle::new(vec![
            BundleEntry::new(
                "Objects/Street_Objects/wallstandheight_t01v02/wallstandheight_t01v02_Mesh.res",
                "CompositeMeshSet",
                vec![1, 2, 3, 4],
            ),
            BundleEntry::new(
                "Objects/Street_Objects/wallstandheight_t01v02/wallstandheight_t01v02_Mesh_lod0_data.res",
                "MeshData",
                vec![5, 6, 7, 8],
            ),
            BundleEntry::new(
                "Objects/Street_Objects/wallstandheight_t01v02/wallstandheight_t01v02_Mesh.dbx",
                "<non-resource>",
                vec![9, 10, 11, 12],
            ),
        ]);
        let common_arc = Bundle::new(vec![
            BundleEntry::new(
                "Objects/Street_Objects/wallstandheight_t01v02/wallstandheight_t01v02_Mesh.res",
                "RigidMeshSet",
                vec![1, 2, 3, 4],
            ),
            BundleEntry::new(
                "Objects/Street_Objects/wallstandheight_t01v02/wallstandheight_t01v02_Mesh_lod0_data.res",
                "MeshData",
                vec![5, 6, 7, 8],
            ),
            BundleEntry::new(
                "Objects/Street_Objects/wallstandheight_t01v02/wallstandheight_t01v02_Mesh.dbx",
                "<non-resource>",
                vec![9, 10, 11, 12],
            ),
        ]);

        let (deduped, removed) = deduplicate_common_entries_guid_aware(&level_arc, &common_arc);
        assert_eq!(removed, 0, "CompositeMeshSet vs RigidMeshSet prop must not be deduped");
        assert_eq!(deduped.entries.len(), 3);
    }

    #[test]
    fn bc1_dice_content_match_res_preserves_distinct_bfbc1_meshes_and_textures() {
        let level_arc = Bundle::new(vec![
            // Identical texture -> deduplicated
            BundleEntry::new("Textures/shared_rock_d.res", "ITexture", vec![1, 2, 3, 4]),
            // Distinct BFBC1 fence LOD1 (AUD-D3: 32-byte vs 48-byte layout) -> preserved
            BundleEntry::new(
                "Objects/Harbour_Fence_4/Harbour_Fence_4_Mesh.res",
                "RigidMeshSet",
                vec![0x32, 0x00, 0xAA],
            ),
            BundleEntry::new(
                "Objects/Harbour_Fence_4/Harbour_Fence_4_Mesh_lod1_data.res",
                "MeshData",
                vec![0x10, 0x20],
            ),
        ]);
        let common_arc = Bundle::new(vec![
            BundleEntry::new("Textures/shared_rock_d.res", "ITexture", vec![1, 2, 3, 4]),
            BundleEntry::new(
                "Objects/Harbour_Fence_4/Harbour_Fence_4_Mesh.res",
                "RigidMeshSet",
                vec![0x48, 0x00, 0xBB],
            ),
            BundleEntry::new(
                "Objects/Harbour_Fence_4/Harbour_Fence_4_Mesh_lod1_data.res",
                "MeshData",
                vec![0x10, 0x20, 0x30],
            ),
        ]);
        let opts = DedupOptions {
            preserve_weapon_tuning: true,
            content_match_res: true,
        };
        let (deduped, removed) = deduplicate_common_entries_with_options(&level_arc, &common_arc, opts);
        assert_eq!(removed, 1, "only byte-identical shared_rock_d.res should be deduped");
        assert_eq!(deduped.entries.len(), 2);
        assert!(deduped.entries.iter().all(|e| e.name.contains("Harbour_Fence_4")));
    }
}
