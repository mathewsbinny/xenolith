---
title: Crates
type: reference
audience: developer
status: current
owner: workspace
last-reviewed: 2026-12-17
---
# Crates

This page lists the workspace's 16 crates: where each one lives, its licence, its Cargo features, what it depends on
inside the workspace, and its public modules. The values come from each crate's `Cargo.toml` and `src/lib.rs`. For
the types and functions themselves, build the API documentation:

```powershell
cargo doc --workspace --no-deps --open
```

The layers and the rules between them are explained in [architecture](../explanation/architecture.md).

## Summary
| Crate | Folder | Licence | Depends on (in the workspace) |
|---|---|---|---|
| `x360-containers` | `platform/x360-containers` | MIT | none |
| `x360-xenos-texture` | `platform/x360-xenos-texture` | MIT | none |
| `x360-xenos-shader` | `platform/x360-xenos-shader` | MIT | none |
| `x360-xma` | `platform/x360-xma` | LGPL-2.1-or-later | none |
| `xenolith-ledger` | `platform/xenolith-ledger` | MIT | none |
| `xenolith-recipe` | `platform/xenolith-recipe` | MIT | `xenolith-ledger`, `x360-containers` |
| `x360-havok` | `middleware/havok` | MIT | none |
| `x360-granny` | `middleware/granny` | MIT | none |
| `frostbite-core` | `engines/frostbite-core` | MIT | none |
| `frostbite-recipe` | `engines/frostbite-recipe` | MIT | `frostbite-core`, `xenolith-recipe` |
| `x360-frostbite` | `engines/frostbite` | MIT | `frostbite-core`, `x360-containers`, `x360-xenos-texture`, `x360-xenos-shader`, `x360-havok`, `x360-granny`, `xenolith-ledger`; `x360-xma` with the `xma` feature |
| `x360-frostbite-shaders` | `engines/frostbite-shaders` | MIT | `x360-xenos-shader`, `x360-frostbite` |
| `xenolith-port-bfbc1` | `ports/bfbc1` | MIT | `x360-frostbite` |
| `xenolith-port-bf1943` | `ports/bf1943` | MIT | `x360-frostbite`, `frostbite-core`, `x360-frostbite-shaders`, `xenolith-ledger` |
| `xenolith-port-bfbc2-console` | `ports/bfbc2-console` | MIT; links `x360-xma` with its `xma` feature (the recipe porter) | `x360-frostbite-shaders`, `x360-frostbite`, `x360-containers`, `frostbite-core`, `xenolith-ledger`, `xenolith-recipe` |
| `xenolith` (the app) | `apps/xenolith` | MIT; links `x360-xma` with the `xma` feature | `x360-containers`, `x360-xenos-texture`, `x360-xenos-shader`, `x360-havok`, `x360-granny`, `x360-frostbite`, `x360-frostbite-shaders`, `xenolith-port-bf1943`, `xenolith-port-bfbc2-console`, `xenolith-ledger` |

No crate is published to crates.io. Other projects depend on them by git URL and tag:

```toml
x360-frostbite = { git = "https://github.com/<owner>/xenolith.git", tag = "v0.3.1", default-features = false }
```

## Cargo features
| Crate | Feature | Default | What it adds |
|---|---|---|---|
| `x360-frostbite` | `xma` | on | links `x360-xma` and re-exports it as `x360_frostbite::xma`; needed for XMA2 to EA-XAS audio (`wavport`, Wave entries in `bundle_port`) |
| `xenolith` | `frostbite` | on | the Frostbite crates and the BF1943 and Onslaught ports; every subcommand except `inspect` and `contract` needs it |
| `xenolith` | `xma` | on | links `x360-xma` and turns on `x360-frostbite/xma`; four subcommands need it (see [command line](cli.md)) |

With `default-features = false`, `x360-frostbite` links no LGPL code. The MIT-only app is
`cargo build -p xenolith --no-default-features --features frostbite`. The ports (`xenolith-port-bfbc1`,
`xenolith-port-bf1943`) take `x360-frostbite` without its default features, so they link no LGPL code either.

## platform/

### x360-containers
Read-only readers for Xbox 360 containers, through any `Read + Seek` source.

| Module | What |
|---|---|
| `stfs` | STFS packages (`CON `, `LIVE`, `PIRS`): the header, the file table, and file data following the hash-table block chains |
| `xiso` | XISO disc images: finds the XDVDFS partition and walks the directory tree, refusing loops |
| `xex` | `XEX2` executable headers: optional headers (title id, media id, entry point, image base), security info, and the SHA-1 page-digest check of a decoded image. Decompressing the image is not supported |

### x360-xenos-texture
The Xenos GPU's texture layout, engine-agnostic. One module, `xenos`, re-exported at the crate root.

| Item | What |
|---|---|
| `SurfaceDesc`, `XenosFormat` | describe a tiled payload: size, mip count, slices (6 for a cube map) and format (`Dxt1`, `Dxt3`, `Dxt5`, `Dxt5a`, `Bc5`, `Rgb565`, `Argb8`, `L8`, `Rgba16f`) |
| `untile` | a tiled payload to linear PC order, with the 16-bit endian swap and the console-only formats decoded (`Dxt5a` to `L8`, `Rgb565` and `Argb8` to BGRA8) |
| `layout`, `layout_raw`, `tiled`, `packed` | where each level and block sits in console memory |
| `swap16`, `rows4`, `dxt5a_block` | the small helpers `untile` uses |

### x360-xenos-shader
Xbox 360 shaders: the XDK container, the Xenos microcode, and HLSL.

| Module | What |
|---|---|
| `xenos` | parses the XDK container and decodes the microcode into a `Shader` |
| `disasm` | a readable listing of a decoded shader |
| `hlsl` | translates a decoded shader to Direct3D 10 / 11 HLSL against a caller-supplied `Interface` |
| `exec` | a CPU interpreter for pixel and vertex shaders, used to check translations |
| `pyrepr` | prints floats in the shortest form that reads back exactly, as the HLSL text writes them |

`translate_blobs` at the crate root translates many shaders in parallel.

### x360-xma
An XMA2 audio decoder, translated from FFmpeg's `xma2` decoder; licensed LGPL-2.1-or-later (see its
[README](../../platform/x360-xma/README.md)). Public items at the crate root: `parse_riff`, `decode`, `decode_riff`,
`to_s16`, and the types `Riff`, `Decoded` and `Error`.

### xenolith-ledger
The install-safety layer that xenolith, battlefield-opfor and the bfbc2-tool-suite share.

| Module | What |
|---|---|
| `atomic` | atomic file writes |
| `ledger` | the install ledger (`opfor-ledger/1`): which files an install wrote, with hashes, and how to recover |
| `liveness` | whether a process is still running, and the host name, for the ledger's lock |
| `sha256` | SHA-256, with the SHA-NI instructions where the CPU has them |
| `stages` | a stage runner that records each finished step |

A game file with Project OPFOR's markers beside it (`<file>.opfor-...`, from before the ledger) is refused until they
are cleared: [clear Project OPFOR's install markers](../how-to/clear-project-opfor-install-markers.md).

### xenolith-recipe
Install recipes: one output file described entry by entry as checked operations over the player's own bytes, and the
streaming assembler that rebuilds it. It knows no container: FbRB's is `frostbite-recipe`. Format:
[recipe format](recipe-format.md).

| Module | What |
|---|---|
| `text` | the recipe model; format 2 read and written, BF1943's format 1 read and written back byte for byte |
| `assemble` | the assembler and its seams: `Container` / `ContainerFile` (a file format), `Sources` (where source files are; `Roots` by kind), `OpHandler` (extension ops such as `dbx`), `Options`, `Outcome` / `Failure` |
| `hash` | SHA-1 / SHA-256 streaming, a hashing writer, `HashMemo` (source hashes by path, length and modification time) |
| `xbox` | the player's Xbox 360 packages as sources: `PackageSet` (`# xbox-set 1` pins), `identify` (STFS header: title, content type, content id), `XboxStore` (checked, content-addressed inner files), `Porter` + `PortCache`, `XboxSources` (`xbox` / `port` sources) |

## middleware/

### x360-havok
Havok Physics packfiles (4.6 and 5.5).

| Module | What |
|---|---|
| `packfile` | the packfile reader: sections, pointer fixups, reflection, collision triangles |
| `convert` | Xbox 360 to PC conversion of a 5.5.0 packfile, driven by a class table (`Classes`), and a byte-by-byte verifier |
| `mopp` | MOPP bounding-volume bytecode: decoder, validator and ray-cast check |
| `port` | 4.6.1 to 5.5.0 packfile porting |
| `pyfmt` | the rounding and float printing that the converters' reference outputs use |

### x360-granny
RAD Game Tools Granny 2 (`.gr2`).

| Module | What |
|---|---|
| `format` | the reader (PC and Xbox 360), object trees and bone tables |
| `convert` | big-endian to little-endian (`to_pc`, `to_pc_all`), with optional bone renumbering |
| `edit` | curve sampling, track and curve writing, and CRC recomputation |

## engines/

### frostbite-core
The Frostbite 1 / 1.5 file formats, with no Xbox 360 or LGPL dependency. The modules follow the bfbc2-tool-suite's
specification (`spec/formats/fbrb.md`, `dbx.md`, `apt.md`, `bigf.md`).

| Module | What |
|---|---|
| `fbrb` | `.fbrb` bundles: read, extract, pack (in DICE's layouts), and `Bundle`, a whole bundle in memory written back in its own layout |
| `zlib` | the deflate that `fbrb` packs with, byte for byte as DICE's tools |
| `dbx` | binary DBX partitions: parse, write, XML export, and `edit::EditDbx` for in-place edits |
| `dbxedit` | DbxEdit's XML model: export, import, and `reimport` against an original partition |
| `xmlinst` | XML instance helpers for `dbxedit` |
| `apt`, `aptmodel`, `aptscan`, `bigf` | EA APT movies and their BIGF archives |
| `varint` | variable-length integers |

### frostbite-recipe
The FbRB container of `xenolith-recipe`, moved from battlefield-opfor's BF1943 recipes: source bundles streamed entry
by entry through the gzip member, targets packed by `fbrb::stream::pack_rows_stream`, FbrbTool's layout tokens, DICE's
on-demand layout rule, and `derive_copies` (format 1's copy-only derivation). `examples/recipe_proof.rs` holds the
real-data proof (BF1943's format-1 recipes) and the large-file benchmark.

### x360-frostbite
Frostbite 1 / 1.5 Xbox 360 to PC conversion. It re-exports `frostbite-core`'s `fbrb`, `dbx`, `dbxedit` and `bigf`,
and the platform and middleware crates as `containers`, `xenos_texture`, `shader`, `havok`, `granny` (and `xma` with
the `xma` feature).

| Area | Modules |
|---|---|
| bundles | `bundle_port` (converts a whole bundle, entry by entry, in parallel), `dbxvalues` |
| textures | `texture` (Frostbite's 92-byte `XenonTexture` header to `ITexture`), `texcheck`, `texwrite` (PC textures from pictures), `picture` |
| meshes | `mesh`, `meshconv`, `meshdata`, `skinmesh`, `decimate`, `eigh3`, `shapes` |
| terrain and physics | `terrain`, `havok_port`, `hkclasses` (Havok class layouts read from a PC executable), `pe` |
| audio | `audio` (EA-XAS), `audioframe`, `wave`, `wavport` (XMA2 to EA-XAS), `sns` |
| shaders | `shader_db`: DXBC containers, Xenos shader databases, the `fxc.exe` bridge, Dx9 lowering |
| animation | `aimanim` |
| menus | `apt`, `menu_port`, `menu_export` |
| BFBC1 | `bfbc1`: Frostbite 1.0 to 1.5 upgraders for DBX schemas, heightfields, vertex layouts, Havok, Kynogon path data, Bink movies, and common-bundle deduplication |
| BF1943 content in BFBC2 | `dbxport`, `dbxcatalogue`, `effectport`, `emitteratlas`, `soundport`, `physmat` |
| number formatting | `pyfmt`: the rounding and float printing that the converters' reference outputs use |

### x360-frostbite-shaders
PC shader databases for converted Xbox 360 content: the database reader, writer and merger (`shaderdb`), the
translation plan (`plan`, `translate`), the PC back end through `d3dcompiler_47.dll` (`d3dc`, `pcbuild`, `build`),
Dx9 lowering (`dx9`), mesh indexes and views (`meshindex`, `meshport`, `meshview`), coverage reports (`coverage`),
and the level builders (`bundles`).

## ports/

| Crate | Game | Entry points |
|---|---|---|
| `xenolith-port-bfbc1` | Battlefield: Bad Company (BFBC1), Xbox 360 | re-exports `x360_frostbite::bfbc1`; `default_port_options` |
| `xenolith-port-bf1943` | Battlefield 1943, Xbox 360 | `run_bf1943_port`, `find_level`, the `levelbuild`, `made`, `families`, `leveldesc`, `loadscreen` and `fire_inputs` modules |
| `xenolith-port-bfbc2-console` | BFBC2's Xbox 360 Onslaught levels | `translate_onslaught_levels`, `find_level`; `xbox_port::FbrbPorter` (feature `xma`: `port-fbrb` as the recipes' porter) |

## apps/

### xenolith
The `xenolith` binary. With no arguments it opens a desktop window (eframe, egui and egui_dock, coloured from
`design/tokens.json`). With a subcommand it runs headless; see [command line](cli.md). `build.rs` records the git revision and whether the work tree was clean, for
`contract`.

| Module | What |
|---|---|
| `app` | the window: asset browser, inspector and preview, conversion queue, log |
| `cli` | the subcommands |
| `pipeline` | file detection by magic bytes, batch jobs, WAV writing |
| `stages` | the stage table: an output version per converter stage, reported by `contract` |
| `task` | a background worker that turns a panic into an error |
| `theme` | reads `design/tokens.json` into the dark and light palettes |

## See also
- [Architecture](../explanation/architecture.md): the layers and the licence split.
- [Command line](cli.md): the `xenolith` subcommands.
- `Cargo.toml`: the members, the pinned dependencies and the lints.
