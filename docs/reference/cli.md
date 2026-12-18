---
title: Command line
type: reference
audience: developer
status: current
owner: app
last-reviewed: 2026-12-17
---
# Command line

This page lists every subcommand of the `xenolith` binary (`xenolith.exe` on Windows). The source of truth is
`apps/xenolith/src/cli.rs`: its `USAGE` text and the `usage:` message each subcommand prints when its arguments are
wrong.

## General rules
- `xenolith` with no arguments opens the desktop window. With a subcommand it runs headless.
- Exit codes: `0` success, `1` an error. The error message goes to standard error.
- Arguments in `<angle brackets>` are required, `[square brackets]` optional.
- **Feature column:** `frostbite` and `xma` are the app's Cargo features, both on by default (see
  [crates](crates.md#cargo-features)). A subcommand whose feature is off is unknown to that build.
- **Game-scoped aliases:** `xenolith bfbc1 <sub> ...` and `xenolith bf1943 <sub> ...` forward to the flat
  subcommands, as listed in the last table. Both spellings stay supported.

## General
| Subcommand | Feature | What it does |
|---|---|---|
| `inspect <file>` | none | detects a file by its magic bytes (XEX2, FbRB, binary DBX, APT, `XenonTexture`, Wave, `.sns`, XMA2 RIFF, Xenos shaders and shader databases, DXBC, Havok, Granny 2) and prints its metadata |
| `contract` | none | prints one line of JSON: schema `xenolith-cli-contract/1`, the package version, the features built in, the BFBC1 upgraders, the subcommands other programs may rely on, the stage versions and the build facts (see [the contract](#the-contract)) |

## Bundles and partitions
| Subcommand | Feature | What it does |
|---|---|---|
| `port-fbrb --game <bfbc1\|bf1943\|bfbc2> [--platform <x360\|ps3>] [--streaming-sounds <sns.fbrb>] [--havok-exe <exe>] [--havok-template <tpl>] <in.fbrb> <out.fbrb>` | frostbite | converts a console FbRB bundle to PC: textures, meshes, terrain, water, audio, shaders, Havok, Granny, APT. `--bfbc1` is short for `--game bfbc1` |
| `unpack-fbrb <in.fbrb> <out_dir>` | frostbite | writes every entry of a bundle to a folder |
| `dedup-fbrb [--content-match-res\|--path-only-res] [--level <name>] [--no-variants] <level.fbrb> <common.fbrb> <out.fbrb>` | frostbite | removes from a BFBC1 level bundle the entries its common bundle already has. With `--level`, a partition the level needs in its own form is kept as a variant named `<name>_sp06`, as DICE names them; `--no-variants` turns that off |
| `shadow-check <level.fbrb> <common.fbrb>` | frostbite | lists level partitions that hide common ones, and the references left null |
| `upgrade-dbx <in.dbx> <out.dbx>` | frostbite | upgrades a BFBC1 binary DBX partition to Frostbite 1.5's schema |
| `dbx-to-xml <in.dbx> <out.xml>` | frostbite | exports a binary DBX partition as DbxEdit's XML |
| `xml-to-dbx <in.xml> <out.dbx> [<like.dbx>]` | frostbite | imports DbxEdit's XML as a binary partition; with `<like.dbx>`, typed by that original |
| `register-level <startup.fbrb> <level> [donor] [--desc-from <bundle\|dbx>]` | frostbite | adds a level to the startup bundle: clones the donor's `LevelDescription` (or takes the one `--desc-from` names) and registers it in `LevelListQuery` |
| `make-sector-offsets <level_name> <Infantry\|Vehicle> <x> <z> <out.dbx>` | frostbite | builds a Frostbite 1.5 `PathdataSectorOffsets` partition |
| `upgrade-hpd <in.hpd> <out.hpd>` | frostbite | upgrades BFBC1's Kynogon path data (v1) to the v2 form Frostbite 1.5 reads |
| `unwrap-bink <in.res> <out.bik>` | frostbite | strips the `RES` wrapper from a BFBC1 movie, leaving the `.bik` file |
| `upgrade-bfbc1-sound-templates <in.fbrb> <out.fbrb>` | frostbite | applies the BFBC1 sound-template upgrade to every DBX partition of a bundle |

## Audio
| Subcommand | Feature | What it does |
|---|---|---|
| `repack-sns <in.sns> <out.sns>` | frostbite + xma | converts an SPS v1 `.sns` audio bank to PC EA-XAS |
| `port-streaming-sounds --waves <level.fbrb> <in_sns.fbrb> <out_sns.fbrb>` | frostbite + xma | converts a console `streaming_sounds-00.fbrb` to PC, using the level bundle's `Wave` entries to find the streams |

## Shaders
| Subcommand | Feature | What it does |
|---|---|---|
| `compile-xenos-shaders [--profile dx10\|dx11\|dx9] <in> <out_dir>` | frostbite | translates an Xbox 360 shader database to HLSL and compiles it with `fxc.exe` (found in the Windows SDK, or named by `FXC_PATH`); `dx10` is the default |
| `repack-shaderdb <in> <out>` | frostbite | strips debug chunks from a DXBC shader database and recomputes the checksums |
| `shaderdb-stats <bundle\|db> [dx]` | frostbite | entries, programs, compilers and checks of PC shader databases |
| `shaderdb-entry <bundle> <database name part> <entry name part>` | frostbite | prints the matching entries of a bundle's shader databases |
| `shader-constants <bundle> <0\|9\|10\|11> <entry name part>` | frostbite | prints an entry's shader constants for one Direct3D version |
| `shader-coverage [--stock <list>] [--meshes-of <shared.fbrb>] <bundle...>` | frostbite | how many of each renderer's entries are fully translated |
| `shader-inventory <bundle...>` | frostbite | every routed PC entry that is not fully translated: API, status, entry, mesh |
| `mesh-names <bundle...>` | frostbite | the mesh-set names of bundles (the stock list for `shader-coverage`) |
| `xbox-entries <bundle...>` | frostbite | the entry names of a bundle's Xbox 360 shader databases |

## BFBC1
| Subcommand | Feature | What it does |
|---|---|---|
| `bfbc1-level-shaders [--emitter-vtex bfbc1\|dice] <xbox.fbrb> <pc.fbrb> <bfbc2_dir> <cache_dir> <out.fbrb>` | frostbite | builds a ported BFBC1 level's PC shader databases. `--emitter-vtex dice` keeps BFBC2's particle vertex programs |
| `gunrack-shaders [--emitter-vtex bfbc1\|dice] <xbox_mainmenu> <pc_mainmenu> <bfbc2_dir> <cache_dir> <out.fbrb>` | frostbite | the same for the main menu's weapon display (Gunrack) |

## BF1943
| Subcommand | Feature | What it does |
|---|---|---|
| `port-bf1943 <xbox_levels_dir> <pc_levels_dir> [--out <dir>] [--level <wake_island_s>] [--weapons] [--no-soldier-sounds]` | frostbite | runs the BF1943 level port for one level or all four |
| `bf1943-level-shaders <xbox.fbrb> <pc.fbrb> <out.fbrb> [shared.fbrb ...] [--dice <bundle>] [--textures-from <bundle>] [--weapons] [--stock <list>]` | frostbite | builds a BF1943 level's PC shader databases |
| `port-bf1943-undergrowth <xbox_levels_common.fbrb> <xbox_level.fbrb> <pc_level.fbrb> <out.fbrb>` | frostbite | ports a level's undergrowth meshes |
| `port-bf1943-soldier-sounds <xbox_levels_common.fbrb> <pc_ww2_common.fbrb> <out.fbrb>` | frostbite + xma | ports the soldier sounds into the shared WW2 bundle |
| `bf1943-made --bfbc2 <dir> --xbla <dir> --ported <dir> --store <dir> [options]` | frostbite + xma | makes the WW2 rebuild's entries into a store of finished files; the options are in the `usage:` text in `cli.rs` |
| `bf1943-fire-inputs <level.fbrb> [<out.fbrb>]` | frostbite | reads back the weapons' fire-input actions in a level bundle; with `<out.fbrb>`, writes the fixed bundle |
| `bf1943-loading-screen <bundle.fbrb> [<out.fbrb>] [--check]` | frostbite | puts BF1943's Air Superiority artwork on BFBC2's loading movie in a bundle; `--check` only reads back, and exits 1 when a copy lacks it |
| `export-bf1943-menu <stfs_pkg or extracted folder> <module_dir>` | frostbite | exports BF1943's menu art (PNG), fonts, sounds (WAV) and logo from its Xbox 360 package, or from the folder it was extracted into (one holding `dist\xenon\`); the source is only read |

## Onslaught
| Subcommand | Feature | What it does |
|---|---|---|
| `port-onslaught <xbox_levels_dir> <stock_pc_levels_dir> <pc_onslaught_levels_dir> [--out <dir>] [--level <ons_mp_002>] [--filter <prefix>]` | frostbite | translates the Onslaught levels' shaders onto BFBC2's PC base levels, for one level or all four |
| `onslaught-level-shaders <xbox.fbrb> <pc.fbrb> <out.fbrb> [shared.fbrb ...] [--filter <prefix>] [--stock <list>]` | frostbite | builds one Onslaught level's PC shader databases |
| `port-onslaught-stages --xbox <stfs> --pc <bfbc2> --scratch <dir> --out <module> [--linux <levels>] [--level <ons_mp_00N>]... [--culltree <bfbc2.exe>] [--aptcheck <bfbc2.exe>] [--report <json>] [--to <n>]` | frostbite | the restored 14-stage console Onslaught port, run on the player's Xbox DLC and PC install into a module folder ([onslaught-stages.md](onslaught-stages.md)) |
| `onslaught-module-diff <reference_module> <module> <out.json> [skip...]` | frostbite | two Onslaught modules compared: every file's SHA-256, and the entries of each bundle that differs |
| `onslaught-bfo-enrich <module_levels_dir> <bfbc2_dir>` | frostbite | replays battlefield-opfor's step after the port (the PC loading music into `loader-00`, the PC minimap texture into `ingame-00`) on a module, so it compares with a module bfo installed |

## Menus
| Subcommand | Feature | What it does |
|---|---|---|
| `inspect-apt <in.res>` | frostbite | lists an APT movie's `FSCommand`, `extern.*` and console prompt symbols |
| `export-atlas-sprite <mainmenu.fbrb> <atlas_prefix> <texture_file_id> <out.png>` | frostbite | crops one sprite of a `UI.UITextureAtlasInfo` atlas to an RGBA PNG |

## Game-scoped aliases
| Alias | Same as |
|---|---|
| `bfbc1 level-shaders` | `bfbc1-level-shaders` |
| `bfbc1 gunrack-shaders` | `gunrack-shaders` |
| `bfbc1 upgrade-dbx` | `upgrade-dbx` |
| `bfbc1 upgrade-hpd` | `upgrade-hpd` |
| `bfbc1 unwrap-bink` | `unwrap-bink` |
| `bfbc1 dedup-fbrb` | `dedup-fbrb` |
| `bf1943 level-shaders` | `bf1943-level-shaders` |
| `bf1943 export-menu` | `export-bf1943-menu` |
| `bf1943 fire-inputs` | `bf1943-fire-inputs` |
| `bf1943 loading-screen` | `bf1943-loading-screen` |

## The contract
`xenolith contract` prints one line of JSON. Programs may rely on every key below; new keys may be added, and none
is removed or changes meaning while `schema` stays `xenolith-cli-contract/1`.

| Key | Value |
|---|---|
| `schema` | `"xenolith-cli-contract/1"` |
| `contract_version` | `1` |
| `package_version` | the workspace version, e.g. `"0.3.2"` |
| `features` | `{"frostbite": bool, "xma": bool}`: the Cargo features built in |
| `bfbc1_upgraders` | the BFBC1 upgrade passes, as names |
| `commands` | the subcommands other programs may rely on |
| `stage_schema` | `1`: the meaning of `stage_versions`, `check_versions`, `stage_no_early_cutoff` and `build` |
| `stage_versions` | `{stage id: version}` for every stage this build can run, in the order of `STAGES` in `apps/xenolith/src/stages.rs`; versions start at 1 |
| `check_versions` | `{check id: version}` for every validator this build can run (`CHECKS`); a bumped check re-validates cached output, it does not re-convert it |
| `stage_no_early_cutoff` | the ids of built-in stages whose output is not proven deterministic; a consumer re-runs every step after one of them even when its output hash is unchanged (empty when all are proven) |
| `build.git_rev` | the 40-hex commit the binary was built from, or `null` outside a git checkout |
| `build.clean` | `true` only when the work tree had no changes, tracked or untracked, at build time |
| `build.exe_sha256` | the SHA-256 of the running executable (64 lower-case hex), or `null` if it cannot be read |

A consumer keys cached output on `stage_versions` only when `build.clean` is true and every stage it needs is listed;
otherwise it keys on `build.exe_sha256`. Why, and how stages are versioned:
[architecture, stage versions](../explanation/architecture.md#stage-versions).

## See also
- [Crates](crates.md): the library code behind each subcommand.
- [Get started](../tutorials/getting-started.md): build the binary and run `contract`.
