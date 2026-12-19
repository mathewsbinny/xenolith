---
title: The restored console Onslaught port (14 stages)
type: reference
audience: developer
status: current
owner: ports
last-reviewed: 2026-12-18
---

# The restored console Onslaught port (14 stages)

Round ONS-RESTORE-1 (2026-12-18) restored the 14-stage console Onslaught port into
`ports/bfbc2-console/src/onslaught/`. It is a **backup and reference** build: v1 is to ship the recipe generator
(ONS-PORT-01, designed in ONS-RECIPE-0), which reads this page for what each stage takes and makes.

- Source: the suite's `bc2_install::onslaught` at suite commit `269b67f0^` (deleted by TEST-PRUNE2), run by Project
  OPFOR's retired `console_port.py`; ported here with what it ran on vendored in `onslaught/support/`.
- Left out: Napisal's fixes (`napisal.rs`, `squads.rs`, `sectoroff.rs`), the Napisal backup gate, and `ons_mp_005gr`
  (Napisal's stand-in level: never built).
- Run: `xenolith port-onslaught-stages` ([cli.md](cli.md)); diff two modules: `xenolith onslaught-module-diff`.

## Inputs

| input | what | whose |
|---|---|---|
| `--xbox` | the Xbox 360 Update #3 content package (STFS file `454108A800000003`) | the player's DLC |
| `--pc` | the PC BFBC2 install (DICE's last patch) | the player's |
| `--linux` | **optional**: DICE's BFBC2 Linux dedicated-server `levels` folder (`mp_00N\level-00.fbrb`) | not the player's: see stage 2 |
| `--culltree`, `--aptcheck` | the suite's `bfbc2.exe` (its `culltree add` and `aptcheck`): tools, not data | ours |

The scratch root holds a mirror of the PC install (`game\`: the folders the stages write are real, every other folder
a junction into the install) and the stages' work folders (`work\`). A write guard refuses any write whose real place
is outside the scratch root and the output, so nothing reaches the install through a junction.

## Stages

"Kind": **T** a transform of the player's Xbox and PC data alone; **L** needs DICE's Linux server data; **X** runs an
outside tool (the suite's `bfbc2.exe`).

| # | stage | reads | writes (game copy) | DICE ground truth / why | kind |
|---|---|---|---|---|---|
| 1 | onslaught | Xbox package: `levels/<ons>/*`, `levels/mp2_common/level-00`, `ai/levels/<ons>/*`; PC: the map's Dist + Package bundles, mp_common, sp_common, mp2_common, the campaign levels sp_005 / sp_005_b / sp_004_b / sp_02 / sp_01, startup, mainmenu | `Dist\win32\levels\<ons>\{level,ingame,loader,terrain}-00` (the PC map's bundles without `*deleted*` markers, level files renamed), `Package\levels\<ons>\{level,ingame,loader,terrain}-00` (the console level on the PC map's world + shared data overlay), `Output\win32\ai\levels\<ons>\*\pathdata.hpd` (console, as is), `package.mft`, `bundleManifest`, `startup-00` (description) | the console level's logic is DICE's; the world is the PC map's (console world resources do not load on PC) | T |
| 2 | linux | `<linux>\<pc map>\level-00.fbrb`; stage 1's level | `Package\levels\<ons>\level-00` (the gameplay merged onto the Linux level's world; `LevelData`'s `DestructibleLocalPathfindingParts` slots remapped onto the merged world's, CV6) | the PC client map's static physics lacks the AI parts the AI set-up looks up (0x8F4720); the Linux server level has them | **L, optional** |
| 3 | mode | the console level (stage 1's `con_level`); PC `mp_common`'s `GameModes/Conquest` | `level-00`: `GameModes/Onslaught.dbx`, spawn manager, flags `OnlyTakeableByTeam 0`, door pre-destructions out | console Onslaught's mode is Conquest's set-up with ModeID `onslaught` | T |
| 4 | loadset | PC `mp2_common` level-00; `package.mft` | `package.mft` (no mp2_common targets), `level-00` (the files taken only from PC mp2_common) | the console DLC's mp2_common is another bundle than PC's | T |
| 5 | vehicles | `level-00` | `level-00` (spawns of vehicles with console-only physics dropped) | 0x5A5A61 crash on the console Mark V | T |
| 6 | soldiers | `level-00`; stage 1's `con_mp2` (console shared data); PC soldier partitions | `level-00` (OPFOR_ONS_* blueprints: PC body, console kit) | console `PlayerEntryComponentData` input does not fit PC | T |
| 7 | shaders | `level-00`; PC level shader databases (donors) | `level-00`'s Dx9/10/11 `Single.res` merged | a mesh with no database entry draws invisibly | T |
| 8 | markv | `ons_mp_002` only: the level before stage 5; Xbox Mark V resources; `BFBC2Game.exe` (Havok classes); PC donor shaders and textures | `level-00` (the converted Mark V and its spawn) | no PC Mark V exists | T |
| 9 | input | `level-00`; PC counterparts' seats | `level-00` (PC input concepts / mappings on console seats) | 0x4EB538 crash on console input data | T |
| 10 | deps | `level-00`; every stock PC level bundle | `level-00` (missing partitions + resources copied in) | unresolved references are read unchecked at run time | T |
| 11 | cull | `level-00`; stage 2's unpacked Linux level (as `--ref`, when there); `work\levels\<level>\{dist,pkg}`: the `.dbx` of every stock PC level's Dist and Package `level-00` (as `--ref-dir`; made once per scratch root: a blueprint with no slotted instance in the level takes its shape from them, e.g. ons_mp_002's `invwall_sp03` from SP_003_B) | `level-00` (static cull-tree leaves for objects the world lacks) | console slots against the PC / Linux tree drew see-through objects | X (+L when stage 2 ran) |
| 12 | loading | the Xbox loader bundle (stage 1's `xbox\levels\<ons>\loader-00`); `startup-00` | `level-00`, `loader-00`, `startup-00` (console Bink loading movie, description game mode) | DICE's console loading movie | T |
| 13 | hud | `ingame-00`, `loader-00`; the console HUD movie (`Menu/hudlayer_shared.res` of the Xbox package's `levels/mp2_common/ingame-00`, unpacked once into `work\xbox_dlc\hud\con_ingame`) | `ingame-00`, `loader-00` (stopwatch, objectives text, loading-screen texts) | the console HUD's Onslaught timer | T |
| 14 | icons | `ons_mp_002` only: `ingame-00`, `loader-00`; PC `MarkV_Static_Mesh` (mp_005) | `ingame-00`, `loader-00` (an `MRKV` WeaponIcon frame) | DICE drew no PC Mark V picture | X |

The module is then exported from the scratch game: `levels\<ons>\*` (Package), `dist\levels\<ons>\*` (Dist),
`ai\levels\<ons>\*\pathdata.hpd` (Output).

## Running it

```
xenolith port-onslaught-stages --xbox <454108A800000003> --pc <BFBC2 install> --scratch <dir> --out <module>
    [--linux <Linux server levels>] [--level ons_mp_00N]... --culltree <bfbc2.exe> --aptcheck <bfbc2.exe>
    [--report run.json] [--to N]
```

- The scratch root may be at most 51 characters long: stage 1 unpacks `sp_common` with FbrbTool's rules, which refuse a
  path of 260 characters or more, and its longest entry ends 208 characters below the scratch root.
- The scratch root keeps a payload cache (`cache\`): each zipped bundle the stages read entry by entry is
  decompressed there once (stage 10 reads thousands of partitions from the stock level bundles; without the cache it
  ran for over an hour on one level, with it about three minutes). Allow about 4 GB for it per level set.
- One level takes about 12 minutes on a busy machine; the scratch root grows to several GB (about 95,000 work files
  per level). Delete it afterwards: unlink the junctions in `game\` first (`cmd /c rmdir`), never delete through them.
- The output is a module folder: `levels\<ons>\*`, `dist\levels\<ons>\*`, `ai\levels\<ons>\*`.
- battlefield-opfor ran two more steps on the module after the port, which the reference module carries: the shader
  translation (`xenolith port-onslaught <xbox levels> <PC Dist\win32\levels> <module levels> --level <ons>`) and the
  loader / ingame enrich (`xenolith onslaught-bfo-enrich <module levels> <BFBC2 install>`, a replay of bfo's
  `enrich_onslaught_loader_ingame`). They are not stages of this port.
- Outside tools still used: the suite's `bfbc2.exe` for `culltree add` (stage 11) and `aptcheck` (stages 13-14). The
  cull-tree tool (about 3,300 lines) is not ported into xenolith.

## Byte match against the reference module

The reference is battlefield-opfor's `modules/onslaught` as of 2026-12-18 (40 files without bfo's `manifest.toml`;
`ons_mp_005gr` left out). Run on the player's Xbox package, the PC install and the Linux server levels:

| compared | files identical | reference entries byte-identical | reference entry bytes |
|---|---|---|---|
| the port alone | 28 / 40 (70.0 %) | 14,546 / 14,593 (99.68 %) | 60.56 % |
| the port + bfo's shader pass and enrich (once each) | 28 / 40 (70.0 %) | 14,556 / 14,593 (99.75 %) | 61.29 % |

Identical: all 16 `dist` bundles, all 8 AI navmeshes, all 4 terrain bundles. Every differing entry, by root cause:

| entries | root cause | kind |
|---|---|---|
| 24 shader databases (`Levels/MP_00N` and `Levels/ONS_MP_00N` `Dx9/10/11_Single.res`) | bfo's shader pass (`xenolith port-onslaught`) was **not idempotent** (fixed in ONS-RESTORE-MERGE, see [The shader pass](#the-shader-pass)): each run added to the databases again (`ONS_MP_002` Dx9: port 19.98 MB, one pass 22.49, two 24.91, three 27.33; reference 25.10). The reference's `MP_002` Dx9 (19.34 MB) lies midway between one pass (19.06) and three (19.62), i.e. two passes: it got the pass twice (round ONS-PORT-01d: the pass of 2026-12-02, rebuilt at `5cea8b6` and run twice on the restored port, gives the three `MP_002` databases byte for byte) | post-step lineage + a translator defect |
| 3 `Levels/ONS_MP_00N.dbx` (002, 004, 005) | the XML is identical; only the order of the external-reference strings differs: the loading movie's reference (stage 12) sits before the stage-6 soldier references in the reference, after them here. The reference's soldier stage ran after its loading stage | build-order lineage |
| `Levels/ONS_MP_008.dbx`, `ONS_MP_008/StaticCullTree_Exclusive.dbx` | the reference's 008 gameplay is the hand-built console level of 2026-10-15 (without 7 `SquadEntityData`, 3 motion sensors, 2 change-orders, 2 waypoints, 5 `ExplosiveObjectData`; 10 spawns differ), which also changes its cull tree | reference lineage |
| 6 WeaponIcon entries in `ons_mp_002` ingame and loader | stage 14's Mark V picture; the reference has none | reference defect (match first, fix after) |
| `ons_mp_005` level: 2 more entries (`TOW2_Havok.res`, `TOW2_AnimTree.res`) | stage 4's `<partition>_*.res` closure rule postdates the reference's 005 build (2026-10-29) | reference lineage |
| `ons_mp_008` loader: no `Loading_Music_MP_08_Wave` | the reference's 008 music came from Dist `mp_common`'s loader, outside bfo's enrich source list | reference lineage |
| bundle containers of the enriched loaders / ingames | same entries, other gzip / header bytes: bfo's 2026-11-26 bundle writer | writer lineage |

The level partitions' `DestructibleLocalPathfindingParts` values match the reference only with CV6 (stage 2's remap
of the console slots onto the merged world's: 5 / 2 / 12 / 15 values on 002 / 004 / 005 / 008).

Two runs on the same inputs (before and after the CV6 change) gave the same bytes for every file CV6 does not touch. The end-to-end test
(`tests/onslaught_e2e.rs`, ignored by default) checks every output file's SHA-256 against
`tests/data/onslaught_module_sha256.json`. The output depends on the PC install's state: stage 10 pulls partitions
from the stock DLC levels (`mp_005gr`, `nam_common`, `sp_005_b`, `mp_012gr`).

## The shader pass

battlefield-opfor's Onslaught step runs a post-step on the module after the port: the shader translation
(`xenolith port-onslaught`, `translate_onslaught_levels`). It translates the console entries of each level's six
databases (`Levels/MP_00N` and `Levels/ONS_MP_00N`, Dx9 / 10 / 11) in place.

- **Defect (before ONS-RESTORE-MERGE):** a run over its own output grew the databases again. The translation replaces
  an entry's programs whole and drops the old program records. Its new vertex and pixel shaders, with their own
  parameter blocks and binding tables, are always appended, so the previous run's shaders stayed in the file with no
  program pointing at them. Measured on `ONS_MP_002` Dx9: port 19.98 MB, one run 22.49, two 24.91, three 27.33.
  battlefield-opfor runs the pass in place every time its `onslaught-port` install step runs (`--repair`, or a changed
  step key such as another `--onslaught-dir`), so a user's install grew on each repair.
- **Fix:** before it commits, the translation pools the shaders of the programs it replaces, by content: GUID, code,
  input description, and the bytes (not the indices) of the shader's parameter block, binding table and register
  table. A shader it makes again byte for byte takes the replaced one's index, once each, lowest index first. It
  appends nothing new for it. The run then writes the same records into the same places.
- **Proof** (`ons_mp_002`, the restored port's level-00): the first run gives the same bytes as before the fix
  (level-00 SHA-256 `87df2db1035aaadb...`, 38,400,795 B). A second and a third run give the same bytes again. A run
  of the fixed pass over the old pass's one-run output also gives those bytes. The old pass's second run gave
  39,615,553 B. Tests: `translate.rs` `replaced_shaders_are_reused_by_content_once_each` (the pool, synthetic), and
  `tests/onslaught_shader_pass.rs` (run twice, compare SHA-256; ignored by default, needs the player's data).
- **What the fix does not do:** it does not repair a database that is already grown. The orphaned shaders of earlier
  runs stay; a fresh port gets rid of them.
- **The reference keeps its two passes.** The reference module (2026-12-18) got the pass twice, before the fix. Its
  24 databases are in that double-run state, and that is the state r1 matches (defects included, by the user's
  ruling).
- **Root cause of the difference (round ONS-PORT-01d).** The translator did not change: the pass of 2026-12-02
  (rebuilt at `5cea8b6`) run twice on the restored port's `ons_mp_002` level-00 gives the reference's three
  `Levels/MP_002` databases byte for byte, and today's pass run once gives the same live records (programs, keys,
  groups, entries, parts). The only difference is the first run's orphans: shaders with their parameter blocks and binding tables (92
  of each in the database compared) that no program names. The converter defect behind them is the one
  ONS-RESTORE-MERGE fixed; there is nothing left to fix in the translator. The `ONS_MP_00N` databases differ in one
  more way, a lineage one: the reference's stage 7 took 3 `SpeedSign_40` / `RoadSign` entries ours no longer needs,
  and ours takes 10 entries (and 114 mesh parts) the CV1 closure added later.
- **How the recipes make them (round ONS-PORT-01d):** the `shdb` op (`recipe-format.md`) runs the stages on the
  player's files (the PC map's database, stage 7's merge from the level's donors, stage 8's Mark V clones on Isla
  Inocentes, today's pass) and writes the reference's database record by record from their output, by content. The
  first run's orphans are those records written again, named by the `@k` selector of their runs. The defect is not
  reintroduced in any converter: it is data in the recipe. A later set (r2) that drops the orphans needs only the
  composition, not a converter change. The stage 7 lineage difference is handled the same way: the merge is asked for
  the entries the reference has (`need`), not today's need list.
- **What stays `run` (4 of 24, round ONS-PORT-01d).** Two kinds of record no stage makes today:
  - `ONS_MP_004` Dx9 / 10 / 11: 12 / 12 / 6 parameter blocks and 15 / 17 / 9 shaders that no program names, bound to
    `Textures/_ATLAS/RoadSigns_RGB_Atlas`. Most likely a first run's translation of road-sign entries the reference's
    level no longer holds (old stage 7 lineage, like Isla Inocentes' `SpeedSign_40` entries). The target's own entries
    do not make them, and today's pass run on its own output adds nothing (it is idempotent).
  - `ONS_MP_008` Dx9: 16 shaders of the 8 programs of one entry
    (`.../us_gmg_xm307/shaders/us_gmg_xm307_mesh_brushed_metal`). Today's pass makes that entry's Dx9 programs with
    other shaders than the reference's; Dx10 and Dx11 match. Most likely a Dx9 translator change after 2026-12-02;
    not yet proven (the old translator was not run on Nelson Bay's pre-pass).
  Both need a ruling before r2 (keep the reference's records, or let today's stages define the database).

## Stage 2's Linux data

Stage 2 is the only stage that needs data the player does not own: DICE's BFBC2 **Linux dedicated server**
`levels\mp_00N\level-00.fbrb` (one per PC map). It is optional here (`--linux`); without it the level keeps the PC
client map's world from stage 1 and stage 11 builds its cull places without the Linux tree as reference.

What it takes from the Linux level:

- the level's world instances (`LevelData`, terrain, forest, the rigid / static / middle-growth model groups and their
  members, static env maps) and their partitions, renamed from `Levels/MP_00N` to `Levels/ONS_MP_00N`;
- the world's physics resources: in the reference module **14 HavokPhysicsData** survive from it (3 / 3 / 4 / 4 on
  `ons_mp_002` / `004` / `005` / `008`, e.g. `StaticModelGroupEntity_HavokAsset`, `ForestEntity_HavokAsset`), and
  about **53 DBX partitions** (among them `Levels/MP_00N/materials_linux`);
- the cull slots (`ReferenceObjectData.Enumeration`) of its objects, which stage 11 then uses.

Measured (a run with `--linux` against one without, 2026-12-18): only the four `level-00` bundles differ, and in
them 39 of the reference's entries depend on the Linux level: 14 Havok assets (`StaticModelGroupEntity`,
`ForestEntity`, `MiddleGrowthModelGroupEntity` on all four levels, `RigidModelGroupEntity` on two; each a `.res`
and its `.dbx`, 28 entries), the four `Levels/MP_00N/materials_linux` partitions, and seven cull trees
(`StaticCullTree_Client` x4, `StaticCullTree_Exclusive` x3); plus the level partition's world instances and
CV6 values. Without it the reference match falls from 99.68 % to 99.41 % of entries (14,507 / 14,593).

Why: the AI set-up looks up the static model groups' physics parts (0x8F4720). The PC client map has the same
resource names but other bytes (65 / 97 / 85 differing entries on mp_002 / 004 / 005) and lacks the AI parts; the
Linux server level has them.

Could the Xbox level stand in? Very likely, for the physics: the console Onslaught levels are peer-hosted, so their
world carries the server's physics. Same-named Havok resources exist in the Xbox levels for 17 of 30 (mp_002) and
15 of 24 (mp_004) Linux names; on 005 / 008 they are `ONS_`-prefixed. They are big-endian Havok 5.5 and would go
through the same console-to-PC Havok conversion stage 8 uses for the Mark V (`x360_frostbite::havok_port`), with the
world's DBX values derived from the ported Xbox partitions. Estimate 10 h, high risk (another 6-10 h if the converter
lacks a class the world groups use), proven by a semantic Havok compare against the Linux bytes and a live AI check
(0x8F4720 finds its parts, enemies path). Keeping the Linux files as an optional, separate input costs about 5 h in the
recipe design (ONS-RECIPE-0, rounds 01f).
