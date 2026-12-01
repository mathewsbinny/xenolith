//! Frostbite 1.0 (BFBC1) -> Frostbite 1.5 DBX schema upgrader and `PathdataSectorOffsets` builder.
#![deny(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use crate::dbx::edit::{EditDbx, NodeId, numbers_of};
use crate::dbx::{self, CONTAINER, DbxFile, Element, NUMBERS};
use crate::dbxvalues;

use super::Bfbc1Error;
// ---------------------------------------------------------------------------
// 1. DBX Schema Upgrader
// ---------------------------------------------------------------------------

/// Default field to inject into matching DBX instances during a Frostbite 1.0 -> 1.5 upgrade.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultField {
    /// Instance `type` attribute to match (e.g. `"StaticModelEntityData"`).
    pub instance_type: String,
    /// The field's `name`: inserted when no direct child has it.
    pub name: String,
    /// The field's kind ([`dbx::TEXT`], [`dbx::NUMBERS`] or a two-byte scalar's).
    pub kind: u8,
    /// A text field's value.
    pub text: String,
    /// Any other field's raw value bytes (a numbers element's varints and values, a scalar's two bytes).
    pub raw: Vec<u8>,
}

/// Configurable Frostbite 1.0 -> 1.5 DBX schema migration rules.
#[derive(Debug, Clone, Default)]
pub struct DbxSchemaRules {
    /// Set of `<instance type="...">` class names to remove entirely (e.g. `Audio.ValueRef`,
    /// `GameSharedResources.LevelReferencedAssetsData`).
    pub dropped_instance_types: BTreeSet<String>,
    /// Map of `old_type -> new_type` applied to `instance` and `complex` `type` attributes.
    pub type_renames: BTreeMap<String, String>,
    /// Map of `(instance_type, old_field_name) -> new_field_name`. Use `"*"` for global renames.
    pub field_renames: BTreeMap<(String, String), String>,
    /// Map of single-value field name -> Frostbite 1.5 `<array name="...">` wrapper name
    /// (e.g. `"Mesh1p" -> "Meshes1p"`, `"Mesh3p" -> "Meshes3p"`).
    pub wrap_as_array: BTreeMap<String, String>,
    /// Set of `(instance_type, field_name)` pairs to drop. Use `"*"` for global drops.
    pub dropped_fields: BTreeSet<(String, String)>,
    /// Default fields to inject when absent on matching instances.
    pub default_fields: Vec<DefaultField>,
    /// Optional BFBC1 -> BFBC2 `ske01` bone-index map applied to `BoneId` integer fields.
    pub bone_id_map: BTreeMap<i32, i32>,
    /// Rewrite BFBC1 `EIA*` input-action enum text values to BFBC2 `Eia*` casing.
    pub rename_eia_enums: bool,
    /// Rewrite console texture/resource suffixes (e.g. `.xenonTexture` -> `.itexture`).
    pub normalize_console_refs: bool,
}

impl DbxSchemaRules {
    /// Returns the empirical BFBC1 (Frostbite 1.0) -> BFBC2 (Frostbite 1.5) schema migration ruleset.
    #[must_use]
    pub fn bfbc1_to_fb15() -> Self {
        let mut dropped_instance_types = BTreeSet::new();
        // Absent from BFBC2Game.exe TypeInfo (verified across 12,382 BFBC1 DBX partitions):
        dropped_instance_types.insert("Audio.ValueRef".into());
        dropped_instance_types.insert("GameSharedResources.LevelReferencedAssetsData".into());
        // Value-type struct in Frostbite 1.5 (serialized as <instance> DataContainer in BFBC1 -> crashes 0x0049EA77):
        dropped_instance_types.insert("GameSharedResources.RichPresenceContextPair".into());

        let mut type_renames = BTreeMap::new();
        type_renames.insert(
            "GameSharedResources.RegroupOrderEntityData".into(),
            "GameSharedResources.AreaOrderEntityData".into(),
        );
        type_renames.insert(
            "GameSharedResources.FollowOrderEntityData".into(),
            "GameSharedResources.AreaOrderEntityData".into(),
        );
        type_renames.insert("XenonTextureAsset".into(), "TextureAsset".into());
        type_renames.insert("XenonTexture".into(), "ITexture".into());
        // Audited against all pristine Xbox BFBC1 bundles and PC BFBC2 build 795745 TypeInfo:
        // shipped BFBC1 has 0 StaticEnlightenEntityData instances (uses SH lightmaps / StaticEnvmapEntityData),
        // and PC build 795745 has no EnlightenEntityData class (only Render.EnlightenSystem with 0 fields).
        // Kept for backward compatibility with synthetic tests; no-op on shipped BFBC1 assets.
        type_renames.insert("StaticEnlightenEntityData".into(), "EnlightenEntityData".into());

        let mut field_renames = BTreeMap::new();
        field_renames.insert(
            ("TerrainData".into(), "HeightfieldResource".into()),
            "TerrainStreamingTreeResource".into(),
        );
        field_renames.insert(("*".into(), "XenonResource".into()), "Resource".into());
        // BFBC1 RegroupOrderEntityData uses plural `Areas`; BFBC2 AreaOrderEntityData expects `Area`.
        for ty in [
            "GameSharedResources.AreaOrderEntityData",
            "GameSharedResources.RegroupOrderEntityData",
            "GameSharedResources.FollowOrderEntityData",
        ] {
            field_renames.insert((ty.into(), "Areas".into()), "Area".into());
        }
        // B9: BFBC1's 30 gold-bar stat IDs (`gn_*`) live in `LevelDescription.GoldNuggets`;
        // PC Frostbite 1.5 reads `LevelDescription.Consumables` (`String[]`) for goldbars / mapCompletion.
        for ty in [
            "GameSharedResources.LevelDescriptionAsset",
            "LevelDescriptionAsset",
        ] {
            field_renames.insert((ty.into(), "GoldNuggets".into()), "Consumables".into());
        }
        // BFBC1 vehicle schema fixes: `UpsideDownAngel` typo -> `UpsideDownAngle`,
        // `PlayerEntryComponentData.InputActionMaps` -> `InputConceptDefinition`.
        field_renames.insert(
            ("GameSharedResources.VehicleEntityData".into(), "UpsideDownAngel".into()),
            "UpsideDownAngle".into(),
        );
        field_renames.insert(
            ("GameSharedResources.PlayerEntryComponentData".into(), "InputActionMaps".into()),
            "InputConceptDefinition".into(),
        );

        let mut wrap_as_array = BTreeMap::new();
        wrap_as_array.insert("Mesh1p".into(), "Meshes1p".into());
        wrap_as_array.insert("Mesh3p".into(), "Meshes3p".into());

        let mut dropped_fields = BTreeSet::new();
        dropped_fields.insert(("*".into(), "XenonOnly".into()));
        dropped_fields.insert(("*".into(), "Ps3Only".into()));
        dropped_fields.insert((
            "GameSharedResources.AreaOrderEntityData".into(),
            "FightWhileRegrouping".into(),
        ));
        dropped_fields.insert((
            "GameSharedResources.AreaOrderEntityData".into(),
            "CrouchOnArrival".into(),
        ));
        dropped_fields.insert((
            "GameSharedResources.RegroupOrderEntityData".into(),
            "FightWhileRegrouping".into(),
        ));
        dropped_fields.insert((
            "GameSharedResources.RegroupOrderEntityData".into(),
            "CrouchOnArrival".into(),
        ));

        let default_fields = vec![DefaultField {
            instance_type: "GameSharedResources.AreaOrderEntityData".into(),
            name: "AreaType".into(),
            kind: dbx::TEXT,
            text: "AreaMoveTo".into(),
            raw: Vec::new(),
        }];

        Self {
            dropped_instance_types,
            type_renames,
            field_renames,
            wrap_as_array,
            dropped_fields,
            default_fields,
            bone_id_map: BTreeMap::new(),
            rename_eia_enums: true,
            normalize_console_refs: true,
        }
    }
}

/// Summary report produced by [`upgrade_dbx`] and [`upgrade_dbx_bytes`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DbxUpgradeReport {
    /// Total `<instance>` nodes inspected.
    pub instances_visited: usize,
    /// Number of deprecated `<instance>` nodes removed.
    pub instances_dropped: usize,
    /// Number of `type` attributes renamed.
    pub types_renamed: usize,
    /// Number of field `name` attributes renamed.
    pub fields_renamed: usize,
    /// Number of single fields wrapped into Frostbite 1.5 `<array>` nodes.
    pub arrays_wrapped: usize,
    /// Number of deprecated fields dropped.
    pub fields_dropped: usize,
    /// Number of missing Frostbite 1.5 default fields injected.
    pub fields_injected: usize,
    /// Number of `EIA*` -> `Eia*` enum values normalized.
    pub enums_renamed: usize,
    /// Number of `BoneId` integer values remapped.
    pub bones_remapped: usize,
    /// Number of dangling `ref` attributes cleared after dropping deprecated instances.
    pub dangling_refs_cleared: usize,
    /// Number of `Audio.ValueRef` scalar defaults preserved when lowering references.
    pub audio_value_refs_lowered: usize,
    /// Number of console resource references normalized.
    pub refs_updated: usize,
}

impl DbxUpgradeReport {
    /// Returns `true` if any schema mutation occurred.
    #[must_use]
    pub const fn changed(&self) -> bool {
        self.instances_dropped > 0
            || self.types_renamed > 0
            || self.fields_renamed > 0
            || self.arrays_wrapped > 0
            || self.fields_dropped > 0
            || self.fields_injected > 0
            || self.enums_renamed > 0
            || self.bones_remapped > 0
            || self.dangling_refs_cleared > 0
            || self.audio_value_refs_lowered > 0
            || self.refs_updated > 0
    }
}

/// Upgrades a Frostbite 1.0 partition, read as an [`EditDbx`], in place according to `rules`. Every element the rules
/// do not touch keeps its bytes (its string indexes, the container flag bytes, the string table while no string is
/// added): an [`EditDbx`] writes an unchanged file back byte for byte (DBX-WR-2).
pub fn upgrade_dbx(file: &mut EditDbx, rules: &DbxSchemaRules) -> DbxUpgradeReport {
    let mut report = DbxUpgradeReport::default();
    let mut dropped_guids = BTreeSet::new();
    let mut lowered_audio_values = BTreeMap::new();
    for root in file.roots().to_vec() {
        upgrade_element(
            file,
            root,
            None,
            rules,
            &mut dropped_guids,
            &mut lowered_audio_values,
            &mut report,
        );
    }
    if !dropped_guids.is_empty() {
        for root in file.roots().to_vec() {
            clear_dangling_refs(file, root, &dropped_guids, &lowered_audio_values, &mut report);
        }
    }
    report
}

/// Parses a Frostbite 1.0 `{binary}` `.dbx` buffer, applies `rules`, and serializes the upgraded `{binary}` `.dbx`
/// partition (the input's own bytes when nothing changed).
///
/// # Errors
/// Returns [`Bfbc1Error::DbxEdit`] if the partition cannot be read or written.
pub fn upgrade_dbx_bytes(data: &[u8], rules: &DbxSchemaRules) -> Result<(Vec<u8>, DbxUpgradeReport), Bfbc1Error> {
    let mut file = EditDbx::parse(data).map_err(|e| Bfbc1Error::DbxEdit(e.0))?;
    let report = upgrade_dbx(&mut file, rules);
    let out = if report.changed() {
        file.write().map_err(|e| Bfbc1Error::DbxEdit(e.0))?
    } else {
        data.to_vec()
    };
    Ok((out, report))
}

fn s(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn attr(f: &EditDbx, n: NodeId, name: &str) -> Option<String> {
    f.attr(n, name.as_bytes()).map(s)
}

fn kids(f: &EditDbx, n: NodeId) -> Vec<NodeId> {
    f.children(n).map_or_else(Vec::new, <[NodeId]>::to_vec)
}

fn set_attr(f: &mut EditDbx, n: NodeId, name: &str, value: &str) {
    // the element exists: every id handled here came from the file's own tree
    let _ = f.set_attr(n, name.as_bytes(), value.as_bytes());
}

fn set_text(f: &mut EditDbx, n: NodeId, value: &str) {
    let _ = f.set_text(n, value.as_bytes());
}

/// The direct child whose `name` attribute is `name`.
fn child(f: &EditDbx, n: NodeId, name: &str) -> Option<NodeId> {
    f.child(n, name.as_bytes())
}

#[allow(clippy::too_many_lines)]
fn upgrade_element(
    f: &mut EditDbx,
    n: NodeId,
    parent_type: Option<&str>,
    rules: &DbxSchemaRules,
    dropped_guids: &mut BTreeSet<String>,
    lowered_audio_values: &mut BTreeMap<String, String>,
    report: &mut DbxUpgradeReport,
) {
    let tag = s(f.tag(n));
    let is_instance = tag == "instance";
    if is_instance {
        report.instances_visited += 1;
    }

    // 1. Rename instance/complex `type` attributes.
    if (is_instance || tag == "complex")
        && let Some(ty) = attr(f, n, "type")
        && let Some(new_ty) = rules.type_renames.get(ty.as_str())
    {
        set_attr(f, n, "type", new_ty);
        report.types_renamed += 1;
    }

    let current_type = attr(f, n, "type").or_else(|| parent_type.map(ToOwned::to_owned));

    // 2. Rename field `name` attributes.
    if let Some(name) = attr(f, n, "name") {
        let renamed = current_type
            .as_deref()
            .and_then(|ty| rules.field_renames.get(&(ty.to_owned(), name.clone())))
            .or_else(|| rules.field_renames.get(&("*".to_owned(), name.clone())));
        if let Some(new_name) = renamed {
            set_attr(f, n, "name", new_name);
            report.fields_renamed += 1;
        }
    }

    // 3. Normalize console resource references and EIA* -> Eia* enum names.
    if rules.normalize_console_refs {
        if let Some(mut text) = f.text(n).map(s)
            && normalize_ref_string(&mut text)
        {
            set_text(f, n, &text);
            report.refs_updated += 1;
        }
        for key in ["ref", "partition"] {
            if let Some(mut v) = attr(f, n, key)
                && normalize_ref_string(&mut v)
            {
                set_attr(f, n, key, &v);
                report.refs_updated += 1;
            }
        }
    }
    if rules.rename_eia_enums
        && let Some(text) = f.text(n).map(s)
        && let Some(rest) = text.strip_prefix("EIA")
        && !rest.is_empty()
    {
        set_text(f, n, &format!("Eia{rest}"));
        report.enums_renamed += 1;
    }

    // 4. Remap `BoneId` integer fields if a ske01 bone-index table is supplied.
    if !rules.bone_id_map.is_empty()
        && attr(f, n, "name").as_deref() == Some("BoneId")
        && let Some(vals) = edit_i32s(f, n)
    {
        let remapped: Vec<i32> = vals
            .iter()
            .map(|id| rules.bone_id_map.get(id).copied().unwrap_or(*id))
            .collect();
        if remapped != vals {
            let _ = f.set_raw(n, dbxvalues::i32_raw(&remapped));
            report.bones_remapped += 1;
        }
    }

    // 4b. Map BFBC1 RegroupOrderEntityData booleans to OrderEntityData enums before step 5 drops them:
    //   CrouchOnArrival (true -> SOCrouching, false -> SONoChange) -> Stance
    //   FightWhileRegrouping (true -> RLCombat, false -> RLReady) -> ReadinessOnStart
    if is_instance && current_type.as_deref() == Some("GameSharedResources.AreaOrderEntityData") {
        let read_bool = |f: &EditDbx, node: NodeId| -> Option<bool> {
            if let Some(txt) = f.text(node) {
                let st = s(txt);
                if st.eq_ignore_ascii_case("true") {
                    return Some(true);
                }
                if st.eq_ignore_ascii_case("false") {
                    return Some(false);
                }
            }
            // Binary DBX bool scalar raw is `[count(=1), val(0|1)]` (or `[val]`).
            f.raw(node).last().map(|&b| b != 0)
        };
        let crouch = child(f, n, "CrouchOnArrival").and_then(|c| read_bool(f, c));
        let fight = child(f, n, "FightWhileRegrouping").and_then(|c| read_bool(f, c));
        if let Some(is_crouch) = crouch
            && child(f, n, "Stance").is_none()
        {
            let stance = if is_crouch { "SOCrouching" } else { "SONoChange" };
            let node = f.new_node(
                b"field",
                dbx::TEXT,
                &[(b"name", b"Stance")],
                stance.as_bytes(),
                Vec::new(),
            );
            if let Ok(list) = f.children_mut(n) {
                list.push(node);
            }
            report.fields_injected += 1;
        }
        if let Some(is_fight) = fight
            && child(f, n, "ReadinessOnStart").is_none()
        {
            let readiness = if is_fight { "RLCombat" } else { "RLReady" };
            let node = f.new_node(
                b"field",
                dbx::TEXT,
                &[(b"name", b"ReadinessOnStart")],
                readiness.as_bytes(),
                Vec::new(),
            );
            if let Ok(list) = f.children_mut(n) {
                list.push(node);
            }
            report.fields_injected += 1;
        }
    }

    // 5. Drop deprecated direct child `<instance>` nodes and deprecated child fields.
    let children = kids(f, n);
    if !children.is_empty() {
        let ty_for_drop = current_type.as_deref();
        let mut keep = Vec::with_capacity(children.len());
        for &c in &children {
            let c_tag = s(f.tag(c));
            if c_tag == "instance"
                && let Some(ty) = attr(f, c, "type")
                && rules.dropped_instance_types.contains(&ty)
            {
                if let Some(guid) = attr(f, c, "guid") {
                    if ty == "Audio.ValueRef"
                        && let Some(val_str) = extract_audio_value_ref(f, c)
                    {
                        lowered_audio_values.insert(guid.clone(), val_str);
                    }
                    dropped_guids.insert(guid);
                }
                report.instances_dropped += 1;
                continue;
            }
            if let Some(name) = attr(f, c, "name") {
                let drop_typed =
                    ty_for_drop.is_some_and(|ty| rules.dropped_fields.contains(&(ty.to_owned(), name.clone())));
                let drop_global = rules.dropped_fields.contains(&("*".to_owned(), name));
                if drop_typed || drop_global {
                    report.fields_dropped += 1;
                    continue;
                }
            }
            keep.push(c);
        }
        if keep.len() != children.len()
            && let Ok(list) = f.children_mut(n)
        {
            *list = keep;
        }
    }

    // 6. Wrap single fields (e.g. `Mesh1p` -> `<array name="Meshes1p"><item .../></array>`).
    if !rules.wrap_as_array.is_empty() {
        let children = kids(f, n);
        let mut wrapped = children.clone();
        for (slot, &c) in wrapped.iter_mut().zip(&children) {
            if f.tag(c) == b"field"
                && let Some(old_name) = attr(f, c, "name")
                && let Some(array_name) = rules.wrap_as_array.get(&old_name)
            {
                let item = retag_as_item(f, c);
                let array = f.new_node(
                    b"array",
                    CONTAINER,
                    &[(b"name", array_name.as_bytes())],
                    b"",
                    Vec::new(),
                );
                if let Ok(list) = f.children_mut(array) {
                    list.push(item);
                }
                *slot = array;
                report.arrays_wrapped += 1;
            }
        }
        if wrapped != children
            && let Ok(list) = f.children_mut(n)
        {
            *list = wrapped;
        }
    }

    // 7. Recurse into children.
    for c in kids(f, n) {
        upgrade_element(
            f,
            c,
            current_type.as_deref(),
            rules,
            dropped_guids,
            lowered_audio_values,
            report,
        );
    }

    // 8. Inject missing default fields on matching instances.
    if is_instance && let Some(inst_ty) = attr(f, n, "type") {
        for def in &rules.default_fields {
            if def.instance_type == inst_ty && child(f, n, &def.name).is_none() {
                let field = f.new_node(
                    b"field",
                    def.kind,
                    &[(b"name", def.name.as_bytes())],
                    def.text.as_bytes(),
                    def.raw.clone(),
                );
                if let Ok(list) = f.children_mut(n) {
                    list.push(field);
                }
                report.fields_injected += 1;
            }
        }
    }
}

/// A copy of field `c` as an array `<item>`: the same kind, value and attributes but its `name`.
fn retag_as_item(f: &mut EditDbx, c: NodeId) -> NodeId {
    let attrs: Vec<(Vec<u8>, Vec<u8>)> = f
        .attributes(c)
        .filter(|(k, _)| *k != b"name")
        .map(|(k, v)| (k.to_vec(), v.to_vec()))
        .collect();
    let attr_refs: Vec<(&[u8], &[u8])> = attrs.iter().map(|(k, v)| (k.as_slice(), v.as_slice())).collect();
    let kind = f.kind(c);
    let text = f.text(c).map_or_else(Vec::new, <[u8]>::to_vec);
    let raw = f.raw(c).to_vec();
    let children = f.children(c).map(<[NodeId]>::to_vec);
    let item = f.new_node(b"item", kind, &attr_refs, &text, raw);
    if let Some(ch) = children
        && let Ok(list) = f.children_mut(item)
    {
        *list = ch;
    }
    item
}

/// The values of a 4-byte numbers element of an [`EditDbx`] as big-endian integers.
fn edit_i32s(f: &EditDbx, n: NodeId) -> Option<Vec<i32>> {
    if f.kind(n) != NUMBERS {
        return None;
    }
    let (size, vals) = numbers_of(f.raw(n))?;
    if size != 4 {
        return None;
    }
    vals.into_iter()
        .map(|v| <[u8; 4]>::try_from(v).ok().map(i32::from_be_bytes))
        .collect()
}

fn extract_audio_value_ref(f: &EditDbx, inst: NodeId) -> Option<String> {
    let node = child(f, inst, "Value").or_else(|| child(f, inst, "DefaultValue"))?;
    if let Some(text) = f.text(node).filter(|t| !t.is_empty()) {
        return Some(s(text));
    }
    let (size, vals) = (f.kind(node) == NUMBERS).then(|| numbers_of(f.raw(node))).flatten()?;
    let first = <[u8; 4]>::try_from(*vals.first()?).ok().filter(|_| size == 4)?;
    // a 4-byte value read as a float first, as the reference upgrader did
    Some(format!("{}", f32::from_be_bytes(first)))
}

fn clear_dangling_refs(
    f: &mut EditDbx,
    n: NodeId,
    dropped_guids: &BTreeSet<String>,
    lowered_audio_values: &BTreeMap<String, String>,
    report: &mut DbxUpgradeReport,
) {
    if let Some(r) = attr(f, n, "ref")
        && dropped_guids.contains(&r)
    {
        let lowered_val = lowered_audio_values.get(&r).cloned();
        set_attr(f, n, "ref", "null");
        report.dangling_refs_cleared += 1;
        if let Some(val) = lowered_val {
            if f.text(n).is_some_and(<[u8]>::is_empty) {
                set_text(f, n, &val);
            } else if attr(f, n, "loweredValue").is_none() {
                set_attr(f, n, "loweredValue", &val);
            }
            report.audio_value_refs_lowered += 1;
        }
    }
    for c in kids(f, n) {
        clear_dangling_refs(f, c, dropped_guids, lowered_audio_values, report);
    }
    // Prune pure `<item ref="null"/>` entries inside `<array>` containers so Frostbite 1.5
    // never receives raw NULL pointers inside `Objects` / `Components` / `Blueprints` vectors.
    if f.tag(n) == b"array" {
        let children = kids(f, n);
        let keep: Vec<NodeId> = children
            .iter()
            .copied()
            .filter(|&c| {
                !(f.tag(c) == b"item"
                    && f.children(c).is_none_or(<[NodeId]>::is_empty)
                    && f.text(c).is_none_or(<[u8]>::is_empty)
                    && f.attr(c, b"ref") == Some(b"null".as_slice()))
            })
            .collect();
        if keep.len() != children.len()
            && let Ok(list) = f.children_mut(n)
        {
            *list = keep;
        }
    }
}

/// Builds a binary Frostbite 1.5 `GameSharedResources.PathdataSectorOffsets` DBX partition
/// (`Levels/<level>/Precomputed/<layer>/SectorOffsets.dbx`) so `BFBC2Game.exe` (`0x00F20A33`)
/// discovers and opens the upgraded Kynogon HPD v2 `PathData.hpd` file for BFBC1 SP levels.
///
/// `XOffset` and `ZOffset` are 4-byte integers, as in DICE's own `SectorOffsets.dbx` files (round XM3: they were
/// written as texts before).
#[must_use]
pub fn build_sector_offsets_dbx(level_name: &str, layer: &str, x_offset: i32, z_offset: i32) -> Vec<u8> {
    // Deterministic FNV-1a-derived UUIDs from (level_name, layer)
    let make_guid = |salt: u64| -> String {
        let mut h1: u64 = 0xCBF2_9CE4_8422_2325 ^ salt;
        let mut h2: u64 = 0x8422_2325_CBF2_9CE4 ^ salt.rotate_left(17);
        for b in level_name.bytes().chain(b"/".iter().copied()).chain(layer.bytes()) {
            h1 ^= u64::from(b.to_ascii_lowercase());
            h1 = h1.wrapping_mul(0x0100_0000_01B3);
            h2 ^= u64::from(b.to_ascii_uppercase());
            h2 = h2.wrapping_mul(0x0100_0000_01B3);
        }
        format!(
            "{:08X}-{:04X}-{:04X}-{:04X}-{:012X}",
            (h1 >> 32) as u32,
            ((h1 >> 16) & 0xFFFF) as u16,
            (h1 & 0xFFFF) as u16,
            ((h2 >> 48) & 0xFFFF) as u16,
            h2 & 0xFFFF_FFFF_FFFF
        )
    };
    let part_guid = make_guid(0x5041_5254_0001);
    let inst_guid = make_guid(0x494E_5354_0002);
    let asset_name = format!("Levels/{level_name}/precomputed/{layer}/SectorOffsets");

    let mut file = DbxFile::default();
    let fields = vec![
        Element::text(&mut file, "field", &[("name", "Name")], &asset_name),
        Element::text(
            &mut file,
            "field",
            &[("name", "MemoryReportGroup")],
            "MemoryReportGroup_default",
        ),
        Element::numbers(&mut file, "field", &[("name", "XOffset")], 4, &x_offset.to_be_bytes()),
        Element::numbers(&mut file, "field", &[("name", "ZOffset")], 4, &z_offset.to_be_bytes()),
    ];
    let inst = Element::container(
        &mut file,
        "instance",
        &[
            ("guid", &inst_guid),
            ("type", "GameSharedResources.PathdataSectorOffsets"),
            ("id", "SectorOffsets"),
        ],
        fields,
    );
    let part = Element::container(
        &mut file,
        "partition",
        &[
            ("guid", &part_guid),
            ("primaryInstance", &inst_guid),
            ("exportMode", "All"),
        ],
        vec![inst],
    );
    file.roots.push(part);
    // a tree of four fields: nothing in it can fail to write
    dbx::write(&file).unwrap_or_default()
}

fn normalize_ref_string(s: &mut String) -> bool {
    if s.contains(".xenonTexture") {
        *s = s.replace(".xenonTexture", ".itexture");
        return true;
    }
    if s.contains(".XenonTexture") {
        *s = s.replace(".XenonTexture", ".ITexture");
        return true;
    }
    false
}
