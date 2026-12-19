# Measurements and proofs

Each round's measurements and proofs, appended in order. A section names what was run, on what, and what came out;
the numbers are the round's own runs on the development PC (Windows 11, Rust 1.100.0, release builds).

<a id="xm3"></a>
## XM3 (2026-11-28): the suite's formats moved into `frostbite-core`

**What moved.** The bfbc2-tool-suite's `rust/bc2-formats` modules `fbrb`, `zlib`, `dbx`, `dbxedit`, `xmlinst`,
`apt`, `aptmodel`, `aptscan`, `bigf` and `varint` (suite commit 13f467a2) became `engines/frostbite-core`, unchanged
but for the crate name: a line-by-line diff against the suite's files shows only the rename, the two corpus tests'
data location (`FROSTBITE_CORPUS_ROOT` instead of the suite's sibling folder), `EditDbx::truncate_nodes` made public,
and the new `fbrb::Bundle` and `dbxedit::reimport`. `x360-frostbite`'s own `fbrb.rs` and `dbx.rs` were deleted and its
BIGF reader / writer replaced; every caller in xenolith and in battlefield-opfor's `opfor-cli` was repointed.

**The corruption first (read-only).** Every bundle xenolith had written on the PC (battlefield-opfor's
`modules/bfbc1`, 113; its `cache`, 2; the SC1 round's shader outputs, 14) was read back through the suite's reader and
compared with the bundle it was made from (the BFBC1 Xbox 360 bundles; DICE's PC bundles). The defects reproduced, by
real data or by synthetic files round-tripped through the old `xenolith.exe`:

| Defect | Reproduced |
|---|---|
| a payload gunzipped when it starts `1F 8B`, whatever the zipped byte says (FBRB-HDR-10) | a valid stored bundle whose first entry starts `1F 8B 08 00` could not be read |
| size2 dropped, written as size (FBRB-ENT-5) | `size2 = size - 64` entries came back with `size2 = size` |
| DICE's stored layouts dropped (FBRB-LAY-2..4) | an `align4096 hdr=4096 plen=size2 size2=minus64` bundle (8,356 bytes) came back zipped and contiguous (141 bytes); the BFBC1 `build_overlay-00.fbrb` is zipped, its source and DICE's PC one stored |
| gzip members not in DICE's form (FBRB-HDR-4) | 129 of 129 bundles |
| `to_xml`: 4-byte numbers as `i32` bit patterns, 2- and 8-byte ones as their size byte (DBX-XML-3) | `0.5` printed `1056964608`; `1.5` (8 bytes) printed `8` |
| `from_xml`: kinds guessed from the text (DBX-IMP-1); scalars written `[0, b]` (DBX-ELEM-5: always `01`) | `"42"`, `"true"`, `"1/2/3"` changed kind; 2- and 8-byte numbers became one 4-byte value; a padded text was trimmed; 24 bool scalars `00 00` in the 8 BFBC1 MP level descriptions of battlefield-opfor's `cache/startup-00.fbrb` |
| the string table rebuilt (DBX-WR-2) | 25 of 657 paired BFBC1 partitions |
| `SectorOffsets.dbx`'s `XOffset` / `ZOffset` written as texts (DICE's are 4-byte integers) | the builder's output |

The full list, with each file, entry and field: the round's `corruption.json` (outside the repository).

**The proof.**

| Check | Result |
|---|---|
| `frostbite-core`'s tests (the suite's, moved) | 113 unit + 28 doc + writers 4 + robustness 6 + fbrb_robustness 4 + dbxedit_robustness 5: all pass |
| `tests/corpus.rs` on the game copy's 124,663 unpacked partitions (43,545 distinct) | 43,544 parsed; DbxEdit's recorded XML for all 31,404 fingerprinted files identical (0 differ), 40.5 s |
| `tests/bundle_roundtrip.rs`: `Bundle::parse` then `to_bytes`, and every partition through `EditDbx` and through `to_xml` + `reimport` | battlefield-opfor `modules/bfbc1`: 113 bundles, 168,275 entries, 33,589 partitions; `cache`: 2 / 310 / 270; SC1's outputs: 18 / 74,474 / 36,204; DICE's `Dist/win32/async`: 445 / 8,453 / 409; `menu`: 17 / 2,199 / 1,910; `levels/mp_005`: 4 / 6,719 / 2,089. Every header field (name, type, flags, offset, size, size2, zipped byte, payload length) and every entry's data identical; DICE's 2 stored async bundles and the cache's stored overlay byte for byte; every one of the 74,471 partitions byte for byte both ways. 661 s |
| the synthetic cases through the new `xenolith.exe` | the stored bundle starting `1F 8B` reads and writes; the padded bundle keeps size2 (300 / 100); `xml-to-dbx <xml> <out> <like>` gives the original partition byte for byte (14 kept, 0 changed, 0 guessed); without `<like>` DbxEdit's guesses are reported line by line |
| CI's jobs locally | fmt; clippy `-D warnings` (workspace, default features); tests; the MIT-only build, clippy and tests (`--no-default-features --features frostbite`: `cargo tree` lists no `x360-xma`) |

**Not byte for byte, by design.** A zipped bundle's gzip members are the suite packer's (FbrbTool's), not DICE's
encoder's, so a zipped bundle comes back with the same header fields and payload but other compressed bytes
(FBRB-HDR-4, FBRB-MAN-1). A partition written fresh from a tree (`dbx::write`) has a new string table (DBX-WR-1); the
editors that keep a file's bytes are `EditDbx` and DbxEdit's import.

## UG-LAYOUT (2026-11-28): BFBC1 vertex layouts in DICE's PC form (round AUD-FIX1, branch `aud-fix1`)

**DICE's rule, from its data.** Over the 326 Dx9 / Dx10 / Dx11 level databases of the retail PC game, all 190 distinct
mesh-part layouts give stream 0 a stride of the element span rounded up to a multiple of 16 (16 at least) while that
is at most 64, else the span itself (8 -> 16, 20 -> 32, 44 -> 48, 52 -> 64, 68 -> 68); engine layouts (terrain, water,
Enlighten) are unpadded. No retail layout holds vertex format 0x20 (0 of 1,659 elements); every
`StreamInstancingFloat` layout's instance stream is three float4s at 0 / 16 / 32, stride 48 (98 of 98), every
`StreamInstancingHalf` one three half4s at 0 / 8 / 16, stride 24 (7 of 7). BFBC1's Xbox data: 92 layouts over 71
databases; the 8 instanced ones carry a stream-2 format-0x20 element; 46 of its mesh layouts' spans are not DICE strides.

**The fix.** `bfbc1::build_pc_layout_body` (the mesh converter's PC layout) takes `pc_stride`, leaves out
`XBOX_ONLY_FORMAT` (0x20) with its stream and rebuilds the stream table; `pc_stream0_body` / `pc_float_instancing_body`
give the `Standard` / `StreamInstancingFloat` twins; the shader build's `pc_layout` (frostbite-shaders build.rs) now
calls them instead of keeping its own copy, and an instanced part's float twin gets the float layout (it had the half
one).

**Proof, meshes.** The 14 MESH-3 meshes of AUD-CV1 (same part table as DICE's PC twin, other stride) re-ported from
their Xbox bundles: 12 of 14 have DICE's strides exactly (ryss_grass_01, ForestGrass_01 / 02 20 -> 32, ArtilleryShell
[44, 44, 12] -> [48, 48, 16], ZU-23, VADS, cruise missile, cockpit frame, Harbour_05, the screens, the board); in all
14 every vertex's bytes equal the old converter's up to the old stride, the padding is zero and the index buffers are
identical. The other 2 (Harbour_Fence_4 / _5 lod1, 32 vs DICE's 48) are DICE meshes with more vertex elements: a
content question for BC1-DICE, not a stride.

**Proof, shaders (sp_01_greenacres, `bfbc1-level-shaders`).** The undergrowth parts now draw with DICE's own
undergrowth layouts, found by signature in the donor databases: `StreamInstancingHalf` 46e8947f and
`StreamInstancingFloat` 0740e6ff, the GUIDs of DICE's ForestGrass_01 parts in mp_001 (before: an invented 1e326d5d, 20
bytes, a stream-2 element, the half layout on the float technique too). Layouts the build had to invent: 40 -> 18
(Dx9), 39 -> 17 (Dx10 / 11). Coverage is unchanged (objects 978 / 987 of 1,004; 36 undergrowth entries "no program
could be made", 15 billboards "no mesh parts"): those are SC1b-1's causes D (plan.rs's element map keyed by vertex
offset, the instance stream never mapped) and C (meshless billboards), not the layout.

**Consequence.** BFBC1 meshes and their shader databases must be re-ported together (port-bfbc1, then
bfbc1-level-shaders): new databases over meshes of the old strides would read the vertices wrong.

<a id="bfo-data5"></a>
## BFO-DATA5 (2026-12-04): the shader ratchet and the corpus tests off Project OPFOR's folders (branch `bfo-data5`)

Release builds, this PC, under the build-slot script; no variable set (the new defaults).

| Test | Reads | Result | Time |
|---|---|---|---|
| `shader_ratchet` `bf1943_wake_island_s_donor_ratchet` | battlefield-opfor `modules\bf1943\levels\wake_island_s\level-00.fbrb.ww2base` + `ww2_common`; DICE twins from bfo's `mp_common` (`--dice`) | pass, re-baselined | 109-141 s (114 s alone) |
| `shader_ratchet` `onslaught_ons_mp_002_ratchet` | unchanged | pass | in the same 113 s run |
| `frostbite-core` `corpus` | `<data root>\work\prepared-levels\bfbc2` (47,049 .dbx, 32,224 distinct) | 31,066 checked against DbxEdit, 0 differ | 10.1 s (20 s test) |
| `frostbite-core` `fbrb_corpus` | battlefield-opfor `engine` + `modules` | 1,435 bundles, 1,102,334 entries, 42.69 GB, 0 refused | 25.1 s |

**The ratchet's baseline.** Its twin list (`_rounds\sc1b-2\analysis\stock_meshes.txt`) was gone, and a missing list
was read as no twins: on current main, and on `ac24fac` before RX-BF43-A, with Project OPFOR's Wake as before, the
test failed with `matched` planned 2 -> 34 (Dx10/11), 48 -> 80 (Dx9) and two newly failing entries (`House_06_8x8`
`bricks_t01`, `ConcreteBlock_S_01_Mesh_Material`), meshes the list had kept on DICE's shaders. The test now finds the
twins as battlefield-opfor's port does (`--dice` mp_common, RX-BF43-4: 729 twins). Same code, same configuration, the
two inputs:

| Dx | OPFOR's Wake (Nov 16) | bfo's `.ww2base` (Nov 26) | old baseline |
|---|---|---|---|
| 9 | programs 29,783, matched 49/51 | programs 29,752, matched 49/51 | 29,783, 46/48 |
| 10 | 29,875, 3/5 | 29,844, 3/5 | 29,875, 0/2 |
| 11 | 18,979, 3/5 | 18,968, 3/5 | 18,979, 0/2 |

Every count and failed entry is the same on both inputs; only the program totals differ (-31, -31, -11), and those
follow the inputs' own databases (`shaderdb-stats`: bfo's `.ww2base` holds 29,780 / 18,936 / 29,774 programs for
Dx10 / Dx11 / Dx9 against OPFOR's 29,867 / 18,975 / 29,619: another WW2 build, AUD-D4). `matched` +3 on each Dx is
the translator (RX-BF43-A's relaid layouts), locked in. bfo's `level-00.fbrb` itself is not read: it is xenolith's
own output (the port keeps the WW2 pipeline's level as `.ww2base`). `max_ms` stays 180,000: the same build took
109-141 s.

**The corpus.** The fingerprints are keyed by content: the retail install's prepared `navkit\common`, `mp_005` and 12
more Dist levels (`bfbc2 prepare_level <lv> --opfor <game install>`, 113 s, +4.7 GB, 6.3 GB in all) hold 31,066 of
the 31,404 (the test asks for 31,000; Project OPFOR's work held 31,082, the other 16 in Dist levels not prepared here).

## HK-CODE (2026-12-16): the BF1943 work reports in the Python's JSON form (branch `hk-code`)

BF43-P4L left 14 work reports of the vehicles' and objects' roots equal to the Python rebuild's as parsed JSON but
not byte for byte: `serde_json` pretty output (indent 2, LF, sorted keys) against `json.dump(..., indent=1)` in text
mode on Windows (indent 1, CRLF, insertion order). `xenolith-port-bf1943` (and the app, so every build of it has one
key order) turns on `serde_json`'s `preserve_order`; `families::py_dump_value` writes a value as `json.dump` does
(`ensure_ascii`, Python's float `repr`); `objects.json` inserts `failed` before `part_materials`, the Python's order.
The install ledger now writes its lock, journal and records through `ledger::sorted_keys`, so its bytes do not depend
on the feature (Cargo unifies it across a build).

`xenolith bf1943-made --producers p4 --families vehicles,objects,anims` (`--work` a copy of the rebuild's
`bf1943_fx`, `--ww2` a scratch folder; the stock BFBC2 install, battlefield-opfor's extracted BF1943 and ported
`dist/xenon`), each root compared by SHA-1 with the Python rebuild's (`_data/work/opfor-bfbc2/ww2`, read only):

| Root | BF43-P4L | HK-CODE |
|---|---|---|
| `bf1943_vehicles` | 137 / 149 identical (12 reports differ) | 149 / 149 |
| `bf1943_objects` | 625 / 627 (`objects.json`, `twins.json`) | 627 / 627 |
| `anims` | 12 / 12 | 12 / 12 |

774 entries made, 0 refused, as before. The other roots' JSON is written by the ordered writers (`PyJson`,
`levelbuild::atlas::J`), which `preserve_order` does not touch. `cargo test --workspace`: 593 passed, 0 failed,
4 of them new. The crates without `xenolith-port-bf1943` in the build (`xenolith-ledger`, `x360-xenos-shader`,
`x360-xma`, `x360-frostbite`, `x360-frostbite-shaders`, the feature off): 328 passed.

## Recipe assembler (ONS-PORT-01a, 2026-12-18): `xenolith-recipe` + `frostbite-recipe` (branch `ons-port-01a`)

`engines/frostbite-recipe/examples/recipe_proof.rs`, release build, BelowNormal, peak working set sampled every
200 ms from outside the process.

BF1943 (battlefield-opfor's `assets/bf1943/recipes`, format 1, 24 recipes, 38,736 entries):
- every recipe parses and is written back byte for byte (`RECIPE_V1_DIR` test; one ships gzip-compressed);
- the shipped recipes assemble 4 / 24 targets here: this machine's made store holds only part of the made entries
  (the producers have not filled it), and 13 / 24 installed targets are no longer the shipped recipes' references
  (later bfo steps re-made them);
- full-scale proof instead: copy-only recipes re-derived (`derive_copies`) from the installed targets, using the
  sources the shipped recipes name (26 s, 79 MB peak). The made store was filled from the installed bundles (4,625
  entries, 0 differing). The result: **23 / 23 targets byte-identical to the installed files, 38,735 entries, 281 s
  in all, 27 MB peak**. The largest target, `ww2_common/level-00.fbrb`, took 44 s to stage 493 MB.
- the 24th, `async/ondemand_awards-00.fbrb`, is refused: the installed copy is a zipped repack, and the container
  requires DICE's on-demand layout (BF43-UI-02's rule).

Large synthetic file (`recipe_proof bench <dir> 1024`): one stored source bundle of 1.08 GB (64 entries, half
xorshift, half pattern) copied into a zipped target:

| Run | Time | Output | Stage (scratch disk) | Peak working set |
|---|---|---|---|---|
| 1 (`Report`, the source SHA-256 hashed) | 22.8 s | 548 MB | 1,032 MB | 12.9 MB |
| 2 (`Require`, the first digest, the source hash from the memo) | 22.7 s | identical | 1,032 MB | 12.9 MB |

RAM does not grow with the file: the assembler holds one 1 MiB read chunk and the inflater's and deflater's
windows. Staged entries go to disk, so the scratch disk a target needs equals its uncompressed payload.

## The `dbx` delta op (ONS-PORT-01c, 2026-12-18, branch `ons-port-01c`)

`engines/frostbite-recipe/examples/dbx_proof.rs`, release build, BelowNormal. It indexes the stock BFBC2 bundles
(Package and Dist), the 15 Xbox bundles ported by `port-fbrb` and the raw Xbox partitions (73 s warm), then derives
and applies a `dbx` body for every partition of the restored Onslaught module that none of them holds (the "made"
partitions), choosing the smallest body among the candidate bases (198 s).

- **3,814 made partitions; 3,806 derive and apply byte for byte.** The 8 others are refused by the values-only rule:
  Linux-origin Havok asset partitions whose `Transforms` / `Enums` number lists hold 359-54,448 values, past
  `MAX_VALUES` (256). All 8 reproduce byte for byte without the rule.
- Bases chosen: stock partition under the Onslaught name (`levels/ons_mp_00N` read as `levels/mp_00N`) 3,700; the
  partition whose GUID the made one derives from (uuid5 seeds) 69; ported partition of the same name 25; `_linux`
  sibling 4; two bases 6; ported renamed 2. No partition needed an empty base.

Body sizes (the 4 levels, 3,806 bodies):

| Kind | Partitions | Raw | gzip |
|---|---|---|---|
| Static cull trees | 16 | 24.9 MB | 1.30 MB |
| Level partitions | 4 | 4.66 MB | 0.67 MB |
| Havok assets | 20 | 1.43 MB | 0.44 MB |
| fx | 2,987 | 1.10 MB | 0.22 MB |
| Soldiers + game mode | 73 | 0.53 MB | 0.10 MB |
| Other | 702 | 0.28 MB | 0.05 MB |
| Materials | 4 | 0.19 MB | 0.05 MB |

Whole recipes for the 4 levels (copy entries + `dbx` bodies): 35.6 MB raw, **3.14 MB gzip** (ONS_MP_002 0.78,
004 0.64, 005 0.77, 008 0.95 MB). The made partitions' own bytes are not counted here; they are what the bodies
replace. Earlier passes of the round, for scale: positional alignment 7.20 MB gzip, hash-anchored alignment 3.99 MB,
two bases 3.44 MB, GUID-ancestry bases 3.14 MB.

## Xbox sources and the port cache (ONS-PORT-01b, 2026-12-18, branch `ons-port-01b`)
Package set `ports/bfbc2-console/data/onslaught-xbox-1.set`: one package, `454108A800000003` ("Battlefield Bad
Company 2 Update #3", content id `0c5869b3...e51f`, 1,765,335,040 bytes). It pins 37 inner files (258 MB): the 4
levels' `level/ingame/loader/terrain` bundles and `vo/*`, `aerialheightmap.res` (004, 005), `mp2_common`'s 4 bundles
and `vo/*`, and the 8 `ai/levels/ons_mp_00N/{infantry,vehicle}/pathdata.hpd`. Update #2 (`...02`) holds older
revisions of every level bundle (all 16 differ) and the same path data; Update #1 and "VIP Access" hold no
Onslaught file.

Proof tool `ports/bfbc2-console/examples/ons_xbox_port.rs` (release, BelowNormal, under a build slot, run twice in two
processes):

| Step | Result |
|---|---|
| Extract 37 files from the STFS file into the store, each checked by SHA-256 | 2.8 s (OS cache warm) |
| Port 27 bundles twice into two empty caches, then a cache hit | 27/27 byte-identical in both cold runs, both processes (4 runs); hit < 2 ms |
| Port times, cold | `mp2_common/level-00` 80 MB -> 22-26 s; `ons_mp_00N/level-00` 16-24 MB -> 2.5-3.3 s; all others < 4.3 s |
| Equal to bfo's shipped `utility/xenolith.exe port-fbrb` (Dec 6) | 4/4 `level-00` |
| Assemble each `level-00` (5) from `copy` ops of a `port` source over an `xbox` source | 5/5 byte-identical (6,582-7,343 entries, 3.4-15.4 s); a wrong pin refused before any read 5/5 |
| Peak working set (whole run) | 548 / 553 MB (the porter holds one bundle in and out; `mp2_common` is the largest) |

## `onslaught-r1` with the `shdb`, `apt` and `conv` ops (ONS-PORT-01d, 2026-12-18, branch `ons-port-01d`)
The same derive (release, BelowNormal, under a build slot, on ONS-RECIPE-HARDEN), with round 01d's ops in place of
the `run` ops they replace:

| Step | Result |
|---|---|
| Check | **40/40 byte-identical** to the reference (every recipe read back and assembled from the player-side sources); two derives wrote the same 40 recipes |
| Ops | `copy` 10,729, `dbx` 3,793, `shdb` 20, `apt` 16, `conv` 4, `run` 39 (was 79) |
| `run` left | Linux-origin world 35 (01f); shader databases 4 (`ONS_MP_004` Dx9 / 10 / 11, `ONS_MP_008` Dx9: records no stage makes today, see `docs/reference/onslaught-stages.md`) |
| `shdb` bodies | 387-6,289 lines each; `fix` lines: `MP_00N` 323-628, `ONS_MP_00N` 3,772-5,665 |
| Recipes | 35.9 MB raw, **3.49 MB gzip** (002 0.91, 004 0.68, 005 0.95, 008 0.95 MB; largest file 0.58 MB); no raw-byte value, no base64-like run, no number list over 256 values, longest line 229 characters |
| Time | 1,170-2,216 s whole run (machine shared): per `shdb` 12-66 s (pools, plan, and the body run again from its lines), per `apt` 0.1-0.2 s, per `conv` 0.1-2.7 s; the check runs every op once more |
| Peak working set | 1,436-1,444 MB (an `ONS_MP_00N` Dx10 database's pools, donors and target in memory) |

## `ons-recipe derive` and recipe set `onslaught-r1` (ONS-PORT-01e, 2026-12-18, branch `ons-port-01e`)
`xenolith ons-recipe derive` (release, BelowNormal, under a build slot) over the archived reference module
(`onslaught-module-ref-2026-12-18`), the stock PC install (795745) and Update #3:

| Step | Result |
|---|---|
| Targets | 40 (4 levels x 8 bundles + 8 path data; `ons_mp_005gr` left out), 14,601 entries |
| Ops | `copy` 10,729 (stock, raw Xbox, ported), `dbx` 3,793, `run` 79 |
| `run` ops by producer | shader databases 24 (01d `shdb`), HUD / loading movies 16 (01d `apt`), Mark V 4 (01d `conv`), Linux-origin world 35 (14 Havok resources + 21 world Havok asset partitions whose Linux number lists the values-only rule refuses; 01f) |
| Check: every recipe read back from its `.gz` and assembled from the player-side sources | **40/40 byte-identical** to the reference |
| Stability | two derives (before the last rule change) wrote the same 40 recipes and `SET.toml` byte for byte |
| Ports | 27/27 equal to round 01b's (the recipes' `port` hashes) |
| Recipes | 34.2 MB raw, **3.11 MB gzip** (002 0.78, 004 0.67, 005 0.80, 008 0.86 MB; largest file 0.47 MB); no raw-byte value, no number list over 256 values, longest line 229 characters |
| Time | 377-581 s whole run (machine shared): stock index 71-246 s (1,019 bundles, 424,780 entries), derive 142-172 s, check ~157 s; ports from a warm cache |
| Peak working set | 307-570 MB; largest stage 248 MB (a `levels/ons_mp_00N/level-00`) |

The reference's enriched loader and in-game bundles were zipped by battlefield-opfor's own writer of 2026-11 (gzip
level 9, header extra flags 2 / OS 255), not FbrbTool's: their recipes carry the layout token `gzip=zlib9`, which the
packer now writes (`frostbite_core::zlib::gzip_zlib9`, proven by these 8 targets assembling byte for byte). Without
it the 8 targets' entries all matched and the files did not.

## The MP_005 material grid as a `dbx` op (ONS-MAT-1, 2026-12-19, branch `ons-mat-1`)
`Levels/MP_005/materials_linux.dbx` (1,156,086 bytes, the level's `MaterialGridData`) was the last Linux-origin `run`
op over the per-body cap. `ons-recipe derive` now derives it against the stock PC grid of its level with the PC
level's later grid (`levels/mp_005gr/materials_win32`) beside it:

| Step | Result |
|---|---|
| Against the stock `Levels/MP_005/Materials_Win32` alone | 1,306 values (refused: cap 256) |
| With `levels/mp_005gr/materials_win32` as `also` | **97 values**, 2,033 body lines; no raw byte |
| `--world xbox` (set `onslaught-r2`) | 40/40 targets byte-identical; `run` 44 -> 43 (Linux-origin world `run` 1 -> 0); bodies over the cap 0 |
| `--world linux` (set `onslaught-r1`) | 40/40 targets byte-identical; `run` 96 -> 95; bodies over the cap 0 |
| Other recipes | 39 of 40 recipe files equal to round 01f's, line for line, in both modes; in the 40th (`levels/ons_mp_005/level-00`) only this entry, its body and the source / body numbering change |
| Recipes, gzip | `xbox` 1,474,580 B (+12.5 KB); `linux` 1,772,253 B (+13.0 KB) |

## The `shdb`, `apt` and `conv` ops with the Xbox world (ONS-INT-1, 2026-12-19, branch `ons-int-1`)
Rounds ONS-PORT-01d (`shdb`, `apt`, the Mark V `conv` stages) and ONS-PORT-01f / ONS-MAT-1 (`conv havok.550`, the
world switch, the MP_005 material grid) on one branch, with one `conv` handler for every stage:

| Step | Result |
|---|---|
| `--world xbox` (set `onslaught-r2`) | **40/40 targets byte-identical**; `run` 43 -> **4**; `conv` 32 (`havok.550` 29, Mark V LODs and set 3), `shdb` 20, `apt` 16, `dbx` 3,770 |
| `--world linux` (set `onslaught-r1`) | **40/40 targets byte-identical**; `run` 95 -> **55** (Linux-origin world 51, shader databases 4); `conv` 4 (Mark V), `shdb` 20, `apt` 16, `dbx` 3,777 |
| Still `run` in both modes | the 4 shader databases ONS_MP_004 Dx9 / Dx10 / Dx11 and ONS_MP_008 Dx9 |
| Linux-origin bodies over the per-body cap | 0 in both modes; no number list over 256 values |
| Stability | a second derive in each mode wrote the same 40 recipe files (`.gz` bytes) and `SET.toml` |
| Recipes, gzip | `xbox` 1,855,037 B; `linux` 2,153,225 B |
| Time | `xbox` 1,227 s, `linux` 1,933 s (machine shared) |
| Peak working set | 1,434-1,462 MB (a shader database's pools, donors and target together) |
