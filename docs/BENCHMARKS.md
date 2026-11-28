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
