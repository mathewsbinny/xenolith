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

/// The binary DBX kind of a boolean field (a two-byte scalar: `[1, value]`).
const DBX_BOOL: u8 = 6;

/// The render settings class BFBC1 and BFBC2 share (RX-BC1-9).
///
/// BFBC1 keeps one per level partition (no reference names it) and one per minimap scene
/// (`SceneSettings.RenderSettings`); 96 fields each. BFBC2 PC (`BFBC2Game.exe` build 795745):
/// - the partition loader (`0x0049E4E0`) creates every instance through its class info's create slot (`+0x54`,
///   `0x00500770`), which runs the class's creator (`0x00534FB0`) and so the constructor (`0x013DCD30`): a field the
///   partition does not hold keeps the constructor's default, never zero;
/// - the only data member of this type is `SceneSettings.RenderSettings` (`@80`), read by the minimap scene renderer
///   (`0x00FA8390`, scene `+0x7C` -> settings `+0x50`; without one it constructs a default); the main view's settings
///   are the code-made `WorldRender` settings object (`0x00566050`), set from the graphics options (`0x007DE030`), so
///   a level partition's unreferenced instance is read by nothing.
pub const WRS_TYPE: &str = "WorldRender.WorldRenderSettings";

/// BFBC1 `WorldRenderSettings` fields BFBC2 PC's class has no member for (none of its 98 members,
/// `spec/typeinfo.json`): the PC loader could not read them, so the upgrader drops them. Each is a decision recorded
/// for the user (RX-BC1-9, `wrs.json`): `XenonFloatDepthBufferEnable` (the Xenos floating-point depth buffer, `true`
/// in every BFBC1 instance), `PointLightViewDistance` (100 in every one), and the debug draws
/// `DrawDebugHalfResEnvironment` / `DrawDebugStaticEnvmaps` (`false`).
pub const WRS_BFBC1_ONLY_FIELDS: &[&str] = &[
    "XenonFloatDepthBufferEnable",
    "PointLightViewDistance",
    "DrawDebugHalfResEnvironment",
    "DrawDebugStaticEnvmaps",
];

/// A default value of a [`WRS_PC_DEFAULTS`] field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrsDefault {
    /// A `Boolean` member.
    Bool(bool),
    /// A `Uint32` member.
    U32(u32),
}

/// BFBC2 PC `WorldRenderSettings` members BFBC1's class lacks, written explicitly with the values the PC
/// constructor (`0x013DCD30`) gives them (the same the loader would leave in them).
pub const WRS_PC_DEFAULTS: &[(&str, WrsDefault)] = &[
    ("MultisampleQuality", WrsDefault::U32(0)),
    ("BilateralHalfResCompositeEnable", WrsDefault::Bool(true)),
    ("LinearZ", WrsDefault::Bool(false)),
    ("DrawDebugZBufferEnable", WrsDefault::Bool(false)),
    ("DrawDebugHalfRes", WrsDefault::Bool(false)),
    ("DrawPointLightInfo", WrsDefault::Bool(false)),
];

/// [`WRS_PC_DEFAULTS`] as default fields of [`WRS_TYPE`] instances, in the binary kinds DICE's partitions use
/// (a boolean a `[1, value]` scalar of kind 6, a `Uint32` a numbers element of one 4-byte value).
fn wrs_default_fields() -> impl Iterator<Item = DefaultField> {
    WRS_PC_DEFAULTS.iter().map(|&(name, value)| {
        let (kind, raw) = match value {
            WrsDefault::Bool(b) => (DBX_BOOL, vec![1, u8::from(b)]),
            WrsDefault::U32(v) => (NUMBERS, dbxvalues::i32_raw(&[v.cast_signed()])),
        };
        DefaultField {
            instance_type: WRS_TYPE.into(),
            name: name.into(),
            kind,
            text: String::new(),
            raw,
        }
    })
}

impl DbxSchemaRules {
    /// Returns the empirical BFBC1 (Frostbite 1.0) -> BFBC2 (Frostbite 1.5) schema migration ruleset.
    #[must_use]
    pub fn bfbc1_to_fb15() -> Self {
        let mut dropped_instance_types = BTreeSet::new();
        // Absent from BFBC2Game.exe TypeInfo (verified across 12,382 BFBC1 DBX partitions):
        dropped_instance_types.insert("Audio.ValueRef".into());
        dropped_instance_types.insert("GameSharedResources.LevelReferencedAssetsData".into());
        // Empty disabled editor camera in sp_03_crossroads.dbx; class removed in Frostbite 1.5:
        dropped_instance_types.insert("GameSharedResources.CameraEntityData".into());
        // `WorldRender.WorldRenderSettings` is kept and translated (RX-BC1-9): see [`WRS_BFBC1_ONLY_FIELDS`] and
        // [`WRS_PC_DEFAULTS`].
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
        for ty in ["GameSharedResources.LevelDescriptionAsset", "LevelDescriptionAsset"] {
            field_renames.insert((ty.into(), "GoldNuggets".into()), "Consumables".into());
        }
        // BFBC1 vehicle schema fixes: `UpsideDownAngel` typo -> `UpsideDownAngle`,
        // `PlayerEntryComponentData.InputActionMaps` -> `InputConceptDefinition`.
        field_renames.insert(
            ("GameSharedResources.VehicleEntityData".into(), "UpsideDownAngel".into()),
            "UpsideDownAngle".into(),
        );
        // The field is `PlayerEntryComponentData`'s, so its subclasses carry it too (BC1-PORT-04: BFBC1's firing
        // passenger seats are `SoldierEntryComponentData`, its laser-guided bomb / cruise missile / artillery shell
        // seats `RemoteEntryComponentData`; DICE's BFBC2 instances of both name `InputConceptDefinition`).
        for ty in ENTRY_COMPONENT_TYPES {
            field_renames.insert(
                ((*ty).into(), "InputActionMaps".into()),
                "InputConceptDefinition".into(),
            );
        }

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
        dropped_fields.insert(("Audio.SoundTemplate".into(), "References".into()));
        dropped_fields.insert(("Audio.SoundNodePort".into(), "Reference".into()));
        for name in WRS_BFBC1_ONLY_FIELDS {
            dropped_fields.insert((WRS_TYPE.into(), (*name).into()));
        }

        let mut default_fields = vec![DefaultField {
            instance_type: "GameSharedResources.AreaOrderEntityData".into(),
            name: "AreaType".into(),
            kind: dbx::TEXT,
            text: "AreaMoveTo".into(),
            raw: Vec::new(),
        }];
        default_fields.extend(wrs_default_fields());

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
    upgrade_sound_template_wires(file, &mut report);
    upgrade_result_anim_trees(file, &mut report);
    upgrade_soldier_animtree_params(file, &mut report);
    upgrade_player_entry_input_mapping(file, &mut report);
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

/// Migrates Frostbite 1.0 `Audio.SoundTemplate` graphs (`Audio.ValueRef` references) to Frostbite 1.5's indexed
/// wire table (`WireCount`, `WireIndex`, and `AudioConnections`).
///
/// Without `WireCount`, Frostbite 1.5's `SoundGraphInstance` (`0x00FDCB10`) allocates `0 * 8` bytes from the
/// 4-byte small-block pool, and `SoundGraphInstance::triggerEvent` (`0x00FD7130`) writes `0x01, 0x01` at
/// offsets `+5/+6`, corrupting the adjacent 4-byte pool slot (e.g. `0x010101E4` / `0x1B010104`).
#[allow(clippy::too_many_lines)]
fn upgrade_sound_template_wires(f: &mut EditDbx, report: &mut DbxUpgradeReport) {
    let mut templates = Vec::new();
    let mut events_and_params = Vec::new();
    let mut ports: BTreeMap<String, (NodeId, bool)> = BTreeMap::new(); // guid_lower -> (node, is_audio)
    let mut connections: Vec<(String, String)> = Vec::new();

    for root in f.roots().to_vec() {
        for inst in kids(f, root) {
            if f.tag(inst) != b"instance" {
                continue;
            }
            let Some(ty) = attr(f, inst, "type") else {
                continue;
            };
            match ty.as_str() {
                "Audio.SoundTemplate" | "SoundTemplate" => {
                    if child(f, inst, "WireCount").is_none_or(|c| f.kind(c) != NUMBERS) {
                        templates.push(inst);
                    }
                }
                "Audio.SoundGraphEvent" | "SoundGraphEvent" | "Audio.SoundGraphParameter" | "SoundGraphParameter" => {
                    if let Some(g) = attr(f, inst, "guid") {
                        events_and_params.push((g.to_ascii_lowercase(), inst));
                    }
                }
                "Audio.SoundNodePort" | "SoundNodePort" => {
                    if let Some(g) = attr(f, inst, "guid") {
                        let is_audio =
                            child(f, inst, "PortType").is_some_and(|p| f.text(p) == Some(b"SgptAudio".as_slice()));
                        ports.insert(g.to_ascii_lowercase(), (inst, is_audio));
                    }
                }
                "Audio.SoundNodeConnection" | "SoundNodeConnection" => {
                    let src = child(f, inst, "SourcePort")
                        .and_then(|c| attr(f, c, "ref"))
                        .map(|r| r.to_ascii_lowercase());
                    let dst = child(f, inst, "TargetPort")
                        .and_then(|c| attr(f, c, "ref"))
                        .map(|r| r.to_ascii_lowercase());
                    if let (Some(src), Some(dst)) = (src, dst)
                        && src != "null"
                        && dst != "null"
                    {
                        connections.push((src, dst));
                    }
                }
                _ => {}
            }
        }
    }

    if templates.is_empty() {
        return;
    }

    let i32_raw = |val: i32| -> Vec<u8> {
        let mut raw = Vec::with_capacity(6);
        raw.push(1);
        raw.push(4);
        raw.extend_from_slice(&val.to_be_bytes());
        raw
    };

    let inject_i32_field = |f: &mut EditDbx, parent: NodeId, name: &str, val: i32, report: &mut DbxUpgradeReport| {
        let raw = i32_raw(val);
        let node = f.new_node(b"field", NUMBERS, &[(b"name", name.as_bytes())], b"", raw);
        if let Some(existing) = child(f, parent, name) {
            if let Ok(list) = f.children_mut(parent)
                && let Some(slot) = list.iter_mut().find(|id| **id == existing)
            {
                *slot = node;
                report.fields_injected += 1;
            }
        } else {
            if let Ok(list) = f.children_mut(parent) {
                list.push(node);
            }
            report.fields_injected += 1;
        }
    };

    // 1. Assign sequential WireIndex to all SoundGraphEvent and SoundGraphParameter instances.
    let mut next_wire: i32 = 0;
    let mut assigned_ep: BTreeSet<String> = BTreeSet::new();
    let ep_by_guid: BTreeMap<String, NodeId> = events_and_params.iter().cloned().collect();

    // Prefer PublicEvents / PublicParameters ordering from the template(s), then any remaining.
    for &tmpl in &templates {
        for arr_name in ["PublicEvents", "PublicParameters"] {
            if let Some(arr) = child(f, tmpl, arr_name) {
                for item in kids(f, arr) {
                    if let Some(r) = attr(f, item, "ref") {
                        let gl = r.to_ascii_lowercase();
                        if let Some(&ep_node) = ep_by_guid.get(&gl)
                            && assigned_ep.insert(gl)
                        {
                            inject_i32_field(f, ep_node, "WireIndex", next_wire, report);
                            next_wire += 1;
                        }
                    }
                }
            }
        }
    }
    for (gl, ep_node) in &events_and_params {
        if assigned_ep.insert(gl.clone()) {
            inject_i32_field(f, *ep_node, "WireIndex", next_wire, report);
            next_wire += 1;
        }
    }

    // 2. Group connected non-audio SoundNodePorts into connected components via union-find.
    let mut parent_uf: BTreeMap<String, String> = BTreeMap::new();
    let uf_find = |parent: &mut BTreeMap<String, String>, x: &str| -> String {
        let mut cur = x.to_owned();
        while let Some(p) = parent.get(&cur) {
            if p == &cur {
                break;
            }
            cur = p.clone();
        }
        parent.insert(x.to_owned(), cur.clone());
        cur
    };

    let mut audio_edges: Vec<(String, String)> = Vec::new();
    let mut non_audio_connected: BTreeSet<String> = BTreeSet::new();
    for (src, dst) in &connections {
        let src_audio = ports.get(src).is_some_and(|&(_, a)| a);
        let dst_audio = ports.get(dst).is_some_and(|&(_, a)| a);
        if src_audio || dst_audio {
            audio_edges.push((src.clone(), dst.clone()));
        } else if ports.contains_key(src) && ports.contains_key(dst) {
            parent_uf.entry(src.clone()).or_insert_with(|| src.clone());
            parent_uf.entry(dst.clone()).or_insert_with(|| dst.clone());
            let rs = uf_find(&mut parent_uf, src);
            let rd = uf_find(&mut parent_uf, dst);
            if rs != rd {
                parent_uf.insert(rd, rs);
            }
            non_audio_connected.insert(src.clone());
            non_audio_connected.insert(dst.clone());
        }
    }

    let mut comp_wire: BTreeMap<String, i32> = BTreeMap::new();
    for (guid, &(port_node, is_audio)) in &ports {
        if is_audio {
            continue;
        }
        let wire_idx = if non_audio_connected.contains(guid) {
            let root = uf_find(&mut parent_uf, guid);
            *comp_wire.entry(root).or_insert_with(|| {
                let id = next_wire;
                next_wire += 1;
                id
            })
        } else {
            -1
        };
        inject_i32_field(f, port_node, "WireIndex", wire_idx, report);
    }

    let wire_count = next_wire;

    // 3. Assign unique IDs to connected SgptAudio ports and build AudioConnections.
    // Frostbite 1.5 starts audio wire IDs at `WireCount + 1` (verified across 17/17 shipped BFBC2 SoundTemplates).
    let mut next_audio_id: i32 = wire_count + 1;
    let mut audio_port_ids: BTreeMap<String, i32> = BTreeMap::new();
    let mut audio_conn_pairs: Vec<(i32, i32)> = Vec::new();
    for (src, dst) in &audio_edges {
        let src_id = *audio_port_ids.entry(src.clone()).or_insert_with(|| {
            let id = next_audio_id;
            next_audio_id += 1;
            id
        });
        let dst_id = *audio_port_ids.entry(dst.clone()).or_insert_with(|| {
            let id = next_audio_id;
            next_audio_id += 1;
            id
        });
        audio_conn_pairs.push((src_id, dst_id));
    }
    for (guid, &(port_node, is_audio)) in &ports {
        if !is_audio {
            continue;
        }
        let id = audio_port_ids.get(guid).copied().unwrap_or(-1);
        inject_i32_field(f, port_node, "WireIndex", id, report);
    }

    // 4. Inject WireCount and AudioConnections on each Audio.SoundTemplate.
    for &tmpl in &templates {
        inject_i32_field(f, tmpl, "WireCount", wire_count, report);
        let mut conn_nodes = Vec::with_capacity(audio_conn_pairs.len());
        for &(src_id, dst_id) in &audio_conn_pairs {
            let s_field = f.new_node(b"field", NUMBERS, &[(b"name", b"SourceId")], b"", i32_raw(src_id));
            let t_field = f.new_node(b"field", NUMBERS, &[(b"name", b"TargetId")], b"", i32_raw(dst_id));
            let cx = f.new_node(b"complex", CONTAINER, &[], b"", Vec::new());
            if let Ok(list) = f.children_mut(cx) {
                list.push(s_field);
                list.push(t_field);
            }
            conn_nodes.push(cx);
        }
        let arr = f.new_node(b"array", CONTAINER, &[(b"name", b"AudioConnections")], b"", Vec::new());
        if let Ok(list) = f.children_mut(arr) {
            *list = conn_nodes;
        }
        if let Some(existing) = child(f, tmpl, "AudioConnections") {
            if let Ok(list) = f.children_mut(tmpl)
                && let Some(slot) = list.iter_mut().find(|id| **id == existing)
            {
                *slot = arr;
                report.fields_injected += 1;
            }
        } else {
            if let Ok(list) = f.children_mut(tmpl) {
                list.push(arr);
            }
            report.fields_injected += 1;
        }
    }
}

/// Migrates Frostbite 1.0 `Animation.ResultAnimTreeData` instances to Frostbite 1.5 by injecting
/// the three fields BFBC2 added to `ResultAnimTreeData`:
/// - `NodeCount` (`i32`): number of nodes in the anim tree (`max(Nodes.len(), max(NodeIndex) + 1)`).
///   Without this, BFBC2 deserializes `NodeCount = 0`, allocating a 0-entry runtime node table and
///   causing out-of-bounds reads (`0x00F393F0` -> `0x00F49602`), NULL nodes (`0x00F5D7BD`), and
///   loop recursion (`0x00F5A440`).
/// - `RagdollInfluenceMapIndex` (`i32`): `-2` (matching shipped BFBC2 `ResultAnimTreeData`).
/// - `BlendOutTime` (`f32`): copied from `BlendInTime` when present, otherwise `0.3f`.
fn upgrade_result_anim_trees(f: &mut EditDbx, report: &mut DbxUpgradeReport) {
    let mut trees = Vec::new();
    let mut max_node_idx: i32 = -1;

    for root in f.roots().to_vec() {
        for inst in kids(f, root) {
            if f.tag(inst) != b"instance" {
                continue;
            }
            let Some(ty) = attr(f, inst, "type") else {
                continue;
            };
            if matches!(ty.as_str(), "Animation.ResultAnimTreeData" | "ResultAnimTreeData") {
                trees.push(inst);
            }
            if let Some(ni) = child(f, inst, "NodeIndex")
                && let Some(vals) = edit_i32s(f, ni)
                && let Some(&v) = vals.first()
            {
                max_node_idx = max_node_idx.max(v);
            }
        }
    }

    if trees.is_empty() {
        return;
    }

    let i32_raw = |val: i32| -> Vec<u8> {
        let mut raw = Vec::with_capacity(6);
        raw.push(1);
        raw.push(4);
        raw.extend_from_slice(&val.to_be_bytes());
        raw
    };

    let inject_if_missing =
        |f: &mut EditDbx, parent: NodeId, name: &str, raw: Vec<u8>, report: &mut DbxUpgradeReport| {
            if child(f, parent, name).is_some() {
                return;
            }
            let node = f.new_node(b"field", NUMBERS, &[(b"name", name.as_bytes())], b"", raw);
            if let Ok(list) = f.children_mut(parent) {
                list.push(node);
            }
            report.fields_injected += 1;
        };

    for tree in trees {
        let nodes_len = child(f, tree, "Nodes").map_or(0, |arr| kids(f, arr).len());
        let from_idx = usize::try_from(max_node_idx + 1).unwrap_or(0);
        let node_count = i32::try_from(nodes_len.max(from_idx)).unwrap_or(i32::MAX);
        if node_count > 0 {
            inject_if_missing(f, tree, "NodeCount", i32_raw(node_count), report);
        }
        inject_if_missing(f, tree, "RagdollInfluenceMapIndex", i32_raw(-2), report);

        let blend_out_raw = child(f, tree, "BlendInTime")
            .filter(|&c| f.kind(c) == NUMBERS && !f.raw(c).is_empty())
            .map_or_else(|| i32_raw(0.3_f32.to_bits().cast_signed()), |c| f.raw(c).to_vec());
        inject_if_missing(f, tree, "BlendOutTime", blend_out_raw, report);
    }
}

/// A soldier animation tree whose BFBC1 parameter set lacks parameters BFBC2's soldier code needs, and what to inject.
struct SoldierTreeParams {
    /// The tree asset's `Name`, lower case, without the folder (`characters/animtree/`).
    name: &'static str,
    /// The tree's primary instance GUID (the `AnimTreeData`), the same in DICE's and BFBC1's partition.
    primary: &'static str,
    /// The injected instances' GUID prefix (first group), one per tree so no two partitions share a GUID.
    guid_prefix: &'static str,
    /// `(name, type group, type)`, in DICE's `DataIndex` order within each type group.
    params: &'static [(&'static str, usize, &'static str)],
}

const BOOL_PARAM: &str = "Animation.BoolParameter";
const INT_PARAM: &str = "Animation.IntParameter";
const FLOAT_PARAM: &str = "Animation.FloatParameter";

/// The soldier trees [`upgrade_soldier_animtree_params`] completes. Type group: 0 = bool, 1 = int, 2 = float.
const SOLDIER_TREES: &[SoldierTreeParams] = &[
    // The 29 parameters of BFBC2's SoldierAnimTree3P (mp_common) that BFBC1's 58-parameter tree lacks.
    SoldierTreeParams {
        name: "soldieranimtree3p",
        primary: "047266c0-0a97-4df9-b967-56c0824b150d",
        guid_prefix: "bfbc1000",
        params: &[
            ("AICoverInOutAnimTrigger", 0, BOOL_PARAM),
            ("AIGoingForCover", 0, BOOL_PARAM),
            ("AIStateInCrouchCover", 0, BOOL_PARAM),
            ("AIStateInStandCover", 0, BOOL_PARAM),
            ("AIStateLeftCorner", 0, BOOL_PARAM),
            ("AIStateRightCorner", 0, BOOL_PARAM),
            ("AIStateUnderFire", 0, BOOL_PARAM),
            ("DeathAnimation", 0, BOOL_PARAM),
            ("MoveStopped", 0, BOOL_PARAM),
            ("Parachute", 0, BOOL_PARAM),
            ("ReadinessTransitionsDisabled", 0, BOOL_PARAM),
            ("Revived", 0, BOOL_PARAM),
            ("AICoverInOutIndex", 1, INT_PARAM),
            ("DeathType", 1, INT_PARAM),
            ("ImpactDirection", 1, INT_PARAM),
            ("MoveStartPose", 1, INT_PARAM),
            ("WeaponBaseSet", 1, INT_PARAM),
            ("DeathAnimationTime", 2, FLOAT_PARAM),
            ("LeaningEnableWeight", 2, FLOAT_PARAM),
            ("MoveWeight", 2, FLOAT_PARAM),
            ("RunDownFactor", 2, FLOAT_PARAM),
            ("RunStraightFactor", 2, FLOAT_PARAM),
            ("RunUpFactor", 2, FLOAT_PARAM),
            ("SurfaceAngle", 2, FLOAT_PARAM),
            ("TimeSinceStartMoving", 2, FLOAT_PARAM),
            ("Weight_CoverInOut", 2, FLOAT_PARAM),
            ("Weight_CutsceneFacial", 2, FLOAT_PARAM),
            ("Weight_UnstoppableCoverAnim", 2, FLOAT_PARAM),
            ("Weight_VoiceOverAnimation", 2, FLOAT_PARAM),
        ],
    },
    // BC1-FIX-05: the 4 parameters of BFBC2's SoldierAnimTree1p (mp_common / sp_common) that BFBC1's tree lacks.
    // DICE's DataIndex: Parachute 22, AimBody 23, Revived 24 (bool), DeathType 3 (int); BFBC1's tree ends at bool 21 and
    // int 2, so appending in this order gives DICE's indices.
    SoldierTreeParams {
        name: "soldieranimtree1p",
        primary: "0e7870c8-7914-4ea8-b320-bd9d71672ae7",
        guid_prefix: "bfbc1001",
        params: &[
            ("Parachute", 0, BOOL_PARAM),
            ("AimBody", 0, BOOL_PARAM),
            ("Revived", 0, BOOL_PARAM),
            ("DeathType", 1, INT_PARAM),
        ],
    },
];

/// The soldier tree an `AnimTreeData` is, by its primary GUID or its `Name`. A name may carry a level variant suffix
/// (`<name>_sp06`, BC1-FIX-06B's DICE-style rename of a level's copy of a common partition), which still matches.
fn soldier_tree_of(name: Option<&str>, guid: Option<&str>) -> Option<&'static SoldierTreeParams> {
    if let Some(g) = guid
        && let Some(t) = SOLDIER_TREES.iter().find(|t| t.primary.eq_ignore_ascii_case(g))
    {
        return Some(t);
    }
    let lower = name?.to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);
    let stem = match base.rsplit_once('_') {
        Some((head, tag)) if !tag.is_empty() && tag.bytes().all(|b| b.is_ascii_alphanumeric()) => head,
        _ => base,
    };
    SOLDIER_TREES.iter().find(|t| base == t.name || stem == t.name)
}

/// The type group of a parameter instance type: 0 = bool, 1 = int, 2 = float, 3 = vec3.
fn param_type_group(ty: &str) -> Option<usize> {
    match ty.strip_prefix("Animation.").unwrap_or(ty) {
        "BoolParameter" => Some(0),
        "IntParameter" => Some(1),
        "FloatParameter" => Some(2),
        "Vec3Parameter" => Some(3),
        _ => None,
    }
}

/// Completes BFBC1's soldier animation trees with the parameters BFBC2's soldier code looks up by name.
///
/// `BFBC2Game.exe` resolves the soldier's animation parameter handles by name on every weapon base-set switch
/// (`0x0079B920`, from `0x0079C120`) and its per-frame soldier animation update (`0x007A8B50`) null-checks only the
/// names DICE's own 1P tree lacks, so every other name must exist in both the 1P and the 3P tree. BFBC1's trees (same
/// GUIDs as DICE's, so they replace them while a BFBC1 level is loaded) lack some:
/// - 3P: 29 parameters (`0x0079BCE0`, `0x00808D15`);
/// - 1P (BC1-FIX-05): `AimBody`, `Parachute`, `Revived` and `DeathType`; a null `Revived` crashed at `0x007A957B`
///   (`+0x178`), a null `DeathType` would crash at `0x007A961E` (`+0x190`).
///
/// Each missing parameter becomes an instance with DICE's initial value (`false` / `0`), appended after its type
/// group's highest `DataIndex` (DICE's indices for the 1P tree), and is listed in the `ParameterGroupData`'s
/// `Parameters` and its type group's `Parameters` as a text-kind reference item, as DICE writes them. A tree that has
/// them all is left alone, so the upgrade is idempotent.
fn upgrade_soldier_animtree_params(f: &mut EditDbx, report: &mut DbxUpgradeReport) {
    let mut tree: Option<(&'static SoldierTreeParams, NodeId)> = None;
    let mut pg_node = None;
    let mut existing_names: BTreeSet<String> = BTreeSet::new();
    let mut max_idx: [i32; 4] = [-1; 4];
    let mut type_of_guid: BTreeMap<String, usize> = BTreeMap::new();

    for root in f.roots().to_vec() {
        for inst in kids(f, root) {
            if f.tag(inst) != b"instance" {
                continue;
            }
            let Some(ty) = attr(f, inst, "type") else {
                continue;
            };
            match ty.as_str() {
                "Animation.AnimTreeData" | "AnimTreeData" | "Animation.ResultAnimTreeData" | "ResultAnimTreeData" => {
                    let name = child(f, inst, "Name").and_then(|c| f.text(c)).map(s);
                    let guid = attr(f, inst, "guid");
                    if let Some(t) = soldier_tree_of(name.as_deref(), guid.as_deref()) {
                        tree = Some((t, root));
                    }
                }
                "Animation.ParameterGroupData" | "ParameterGroupData" => {
                    pg_node = Some(inst);
                }
                other => {
                    let Some(grp) = param_type_group(other) else {
                        continue;
                    };
                    if let Some(g) = attr(f, inst, "guid") {
                        type_of_guid.insert(g.to_ascii_lowercase(), grp);
                    }
                    if let Some(nm) = child(f, inst, "Name").and_then(|c| f.text(c)) {
                        existing_names.insert(s(nm));
                    }
                    if let Some(di) = child(f, inst, "DataIndex")
                        .and_then(|c| edit_i32s(f, c))
                        .and_then(|v| v.first().copied())
                        && let Some(slot) = max_idx.get_mut(grp)
                    {
                        *slot = (*slot).max(di);
                    }
                }
            }
        }
    }

    let (Some((table, root)), Some(pg)) = (tree, pg_node) else {
        return;
    };
    if table.params.iter().all(|(name, ..)| existing_names.contains(*name)) {
        return;
    }
    let Some(params_arr) = child(f, pg, "Parameters") else {
        return;
    };
    let Some(groups_arr) = child(f, pg, "ParametersTypeGroups") else {
        return;
    };
    // Each type group's own `Parameters` array, by the type its items reference; a group with no typed item keeps its
    // position (DICE's order: bool, int, float, vec3, matrix).
    let mut group_param_arrs: [Option<NodeId>; 4] = [None; 4];
    for (pos, g) in kids(f, groups_arr).into_iter().enumerate() {
        let Some(arr) = child(f, g, "Parameters") else {
            continue;
        };
        let typed = kids(f, arr)
            .into_iter()
            .find_map(|it| attr(f, it, "ref").and_then(|r| type_of_guid.get(&r.to_ascii_lowercase()).copied()));
        let grp = typed.unwrap_or(pos);
        if let Some(slot) = group_param_arrs.get_mut(grp)
            && slot.is_none()
        {
            *slot = Some(arr);
        }
    }

    for (seq, &(name, grp, ty)) in table.params.iter().enumerate() {
        if existing_names.contains(name) {
            continue;
        }
        let Some(slot) = max_idx.get_mut(grp) else {
            continue;
        };
        *slot += 1;
        let data_idx = *slot;
        let guid = format!("{}-0000-4000-8000-00000000{:04x}", table.guid_prefix, seq + 1);
        let inst = new_param_instance(f, &guid, ty, name, grp == 0, data_idx);
        if let Ok(list) = f.children_mut(root) {
            list.push(inst);
        }
        push_ref_item(f, params_arr, &guid);
        if let Some(grp_arr) = group_param_arrs.get(grp).copied().flatten() {
            push_ref_item(f, grp_arr, &guid);
        }
        report.fields_injected += 1;
    }
}

/// A new animation parameter instance: its `Name`, `DataIndex` and DICE's `InitialValue` (`false` / `0`).
fn new_param_instance(f: &mut EditDbx, guid: &str, ty: &str, name: &str, is_bool: bool, data_idx: i32) -> NodeId {
    let i32_raw = |val: i32| -> Vec<u8> {
        let mut raw = vec![1, 4];
        raw.extend_from_slice(&val.to_be_bytes());
        raw
    };
    let f_name = f.new_node(b"field", dbx::TEXT, &[(b"name", b"Name")], name.as_bytes(), Vec::new());
    let f_idx = f.new_node(b"field", NUMBERS, &[(b"name", b"DataIndex")], b"", i32_raw(data_idx));
    let f_init = if is_bool {
        // BoolParameter InitialValue = false (kind 6, 2-byte scalar [0x01, 0x00])
        f.new_node(b"field", DBX_BOOL, &[(b"name", b"InitialValue")], b"", vec![1, 0])
    } else {
        f.new_node(b"field", NUMBERS, &[(b"name", b"InitialValue")], b"", i32_raw(0))
    };
    let inst = f.new_node(
        b"instance",
        CONTAINER,
        &[(b"guid", guid.as_bytes()), (b"type", ty.as_bytes())],
        b"",
        Vec::new(),
    );
    if let Ok(list) = f.children_mut(inst) {
        list.push(f_name);
        list.push(f_idx);
        list.push(f_init);
    }
    inst
}

/// Appends a reference item to `arr` as DICE writes one: a text element with a `ref` attribute (`<item ref="..."/>`).
fn push_ref_item(f: &mut EditDbx, arr: NodeId, guid: &str) {
    let item = f.new_node(b"item", dbx::TEXT, &[(b"ref", guid.as_bytes())], b"", Vec::new());
    if let Ok(list) = f.children_mut(arr) {
        list.push(item);
    }
}

/// The entry component classes that carry `PlayerEntryComponentData`'s input fields (BFBC1 and BFBC2 alike).
pub const ENTRY_COMPONENT_TYPES: &[&str] = &[
    "GameSharedResources.PlayerEntryComponentData",
    "GameSharedResources.SoldierEntryComponentData",
    "GameSharedResources.RemoteEntryComponentData",
];

/// BFBC2 PC's concept partitions (`InputConceptDefinition` targets), as DICE's seats name them.
pub const SOLDIER_CONCEPTS: &str = "input/bfbc2soldierinputconcepts/5780a065-4637-4fe3-9466-f8e589382cb9";
/// BFBC2 PC's vehicle concept partition.
pub const VEHICLE_CONCEPTS: &str = "input/bfbc2vehicleinputconcepts/9c6433f0-a3ac-4c41-b29c-90f890ae5e05";
/// BFBC2 PC's air concept partition.
pub const AIR_CONCEPTS: &str = "input/bfbc2airinputconcepts/b1785db2-a92e-4586-a3ba-990960197678";
/// BFBC2 PC's soldier mapping (`InputMapping` target).
pub const SOLDIER_MAP: &str = "input/inputmappings/bfbc2soldierinputmapping/ea5c6c02-95a6-44d3-9c9c-3338661d2075";
/// BFBC2 PC's land vehicle driver mapping.
pub const VEHICLE_MAP: &str = "input/inputmappings/bfbc2vehicleinputmapping/b37cb2d9-4357-48b6-a31f-9eeff349ea62";
/// BFBC2 PC's helicopter pilot mapping.
pub const AIR_MAP: &str = "input/inputmappings/bfbc2airinputmapping/a67cdf7a-94e4-435d-b072-85a622ddb7ed";
/// BFBC2 PC's gunner / stationary weapon mapping.
pub const GUNNER_MAP: &str = "input/inputmappings/bfbc2gunnerinputmapping/330b0df6-c990-44a2-8a91-61ee6aff294c";
/// BFBC2 PC's UAV mapping: DICE's only remote-controlled seat (`Objects/Vehicles/Air/UAV/UAV`'s
/// `RemoteEntryComponentData`, `BFBC2AirInputConcepts` + this). It is in `mp_common` only; DICE's SP level that has a
/// UAV (`sp_005`) carries its own copy of the partition, because `sp_common` lacks it.
pub const UAV_MAP: &str = "input/inputmappings/bfbc2uavinputmapping/6b83c4bc-ab3f-4219-ad58-986b84dbcdd4";

/// The BFBC2 PC concept partition and mapping for a seat whose input reference names one of BFBC1's console input
/// partitions (`objects/vehicles/common/input/<name>input/<guid>`, `objects/weapons/common/input/...`,
/// `objects/soldiers/common/defaultsoldierinput/<guid>`), as DICE's BFBC2 seats of the same kind name them
/// (BC1-PORT-04, INPUT-INV G3):
/// - soldiers (`defaultsoldierinput`) and firing passengers (`soldiervehicleinput`): Soldier + Soldier (DICE's
///   `SoldierEntryComponentData` seats in the Humvee, Cobra, Vodnik, quad bike);
/// - helicopters (`helivehicleinput`, and any jet / plane): Air + Air;
/// - gunners and artillery (`gunnervehicleinput`, `artilleryvehicleinput`, turrets, stationary weapons): Vehicle +
///   Gunner (DICE's gunner seats and stationary KORD / XM312 / TOW2);
/// - steered projectiles (`laserguidedbombinput`, `cruisemissileinput`, `artilleryshellinput`): Air + UAV, the
///   pair of DICE's only remote-controlled seat, the UAV;
/// - every other console partition (cars, tanks, boats): Vehicle + Vehicle.
///
/// Those console partitions are console data (Xbox action names, no `ConceptIdentifier`), and the game applies a user
/// input map only to the partition it was saved for (0x59F5E0, from the seat set-up 0x5AEA90 / 0x7E5CE0), so a seat
/// left on one has no keyboard, mouse or pad binding. `None` for a reference that is not a BFBC1 console partition.
#[must_use]
pub fn bfbc1_seat_input(concept_ref: &str) -> Option<(&'static str, &'static str)> {
    let l = concept_ref.to_ascii_lowercase();
    if !l.starts_with("objects/") || !(l.contains("/input/") || l.contains("/defaultsoldierinput")) {
        return None;
    }
    // the partition's own name: the path segment before the instance GUID, when there is one
    let mut parts = l.rsplit('/');
    let last = parts.next().unwrap_or_default();
    let name = if last.len() == 36 && last.bytes().filter(|b| *b == b'-').count() == 4 {
        parts.next().unwrap_or_default()
    } else {
        last
    };
    let has = |keys: &[&str]| keys.iter().any(|k| name.contains(k));
    Some(if has(&["soldier"]) {
        (SOLDIER_CONCEPTS, SOLDIER_MAP)
    } else if has(&["bomb", "missile", "shell"]) {
        (AIR_CONCEPTS, UAV_MAP)
    } else if has(&["heli", "jet", "plane"]) {
        (AIR_CONCEPTS, AIR_MAP)
    } else if has(&["gunner", "artillery", "turret", "stationary"]) {
        (VEHICLE_CONCEPTS, GUNNER_MAP)
    } else {
        (VEHICLE_CONCEPTS, VEHICLE_MAP)
    })
}

/// Points every BFBC1 seat at BFBC2 PC's input data (BC1-PORT-04) and injects Frostbite 1.5's required
/// `InputMapping` (`GameSharedResources.InputActionMappingsData`) reference where it is missing.
///
/// In Frostbite 1.0 (BFBC1), `PlayerEntryComponentData` (and its subclasses `SoldierEntryComponentData` and
/// `RemoteEntryComponentData`) only had `InputActionMaps` (renamed to `InputConceptDefinition`), naming a console input
/// partition. A seat on a BFBC1 console partition is repointed at BFBC2's PC concept partition and given its mapping
/// ([`bfbc1_seat_input`]), the mapping written right after the concept as DICE's seats have it. Frostbite 1.5 added
/// `InputMapping` at offset `+0xC0`; leaving it NULL crashes `0x0062EDEF` (`0x007E5FE4 -> 0x0062ED80`). Any other seat
/// lacking a mapping gets one by its concept's name as before. The soldier, vehicle, air and gunner mappings exist with
/// identical GUIDs in both `sp_common` and `mp_common`; the UAV mapping only in `mp_common` ([`UAV_MAP`]).
///
/// Idempotent: a seat already on a BFBC2 partition with a mapping is left as it is.
fn upgrade_player_entry_input_mapping(f: &mut EditDbx, report: &mut DbxUpgradeReport) {
    for root in f.roots().to_vec() {
        for inst in kids(f, root) {
            if f.tag(inst) != b"instance" {
                continue;
            }
            let Some(ty) = attr(f, inst, "type") else {
                continue;
            };
            let short = ty.strip_prefix("GameSharedResources.").unwrap_or(&ty);
            if !ENTRY_COMPONENT_TYPES
                .iter()
                .any(|t| t.strip_prefix("GameSharedResources.") == Some(short))
            {
                continue;
            }
            let concept = child(f, inst, "InputConceptDefinition");
            let concept_ref = concept
                .and_then(|c| attr(f, c, "ref"))
                .unwrap_or_default()
                .to_ascii_lowercase();
            let console = bfbc1_seat_input(&concept_ref);
            if let (Some(c), Some((pc_concept, _))) = (concept, console) {
                set_attr(f, c, "ref", pc_concept);
                report.refs_updated += 1;
            }
            let existing = child(f, inst, "InputMapping");
            let mapping_ref = if let Some((_, m)) = console {
                m
            } else {
                if let Some(ex) = existing
                    && f.kind(ex) == dbx::TEXT
                {
                    continue;
                }
                if concept_ref.contains("soldier") {
                    SOLDIER_MAP
                } else if concept_ref.contains("heli") || concept_ref.contains("air") {
                    AIR_MAP
                } else if concept_ref.contains("gunner")
                    || concept_ref.contains("turret")
                    || concept_ref.contains("stationary")
                {
                    GUNNER_MAP
                } else {
                    VEHICLE_MAP
                }
            };
            if let Some(ex) = existing
                && f.kind(ex) == dbx::TEXT
            {
                // a console seat that already had a mapping: the seat's own kind decides it
                if attr(f, ex, "ref").is_some_and(|r| r.eq_ignore_ascii_case(mapping_ref)) {
                    continue;
                }
                set_attr(f, ex, "ref", mapping_ref);
                report.refs_updated += 1;
                continue;
            }
            let node = f.new_node(
                b"field",
                dbx::TEXT,
                &[(b"ref", mapping_ref.as_bytes()), (b"name", b"InputMapping")],
                b"",
                Vec::new(),
            );
            if let Ok(list) = f.children_mut(inst) {
                if let Some(ex) = existing
                    && let Some(slot) = list.iter_mut().find(|id| **id == ex)
                {
                    *slot = node;
                } else if let Some(at) = concept.and_then(|c| list.iter().position(|id| *id == c)) {
                    list.insert(at + 1, node);
                } else {
                    list.push(node);
                }
            }
            report.fields_injected += 1;
        }
    }
}
