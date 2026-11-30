# Frostbite 1.0–1.5 Ecosystem & Tool Suite Roadmap

This document defined the target architecture across **Xenolith** (`xenolith`), **Battlefield OPFOR** (`battlefield-opfor`), and a proposed **Frostbite Tool Suite** (`frostbite-tool-suite`, evolving from `bfbc2-tool-suite`, `bf1943-tool-suite`, and `project-opfor-moh` research).

## Status (checked 2026-11-30)

Parts of this roadmap are done and parts are superseded. What holds today:

| Item | State (2026-11-30) |
|---|---|
| Phase 1.1: `xma` feature in `x360-frostbite` | **Done** (`v0.1.0`+): `engines/frostbite/Cargo.toml` has `default = ["xma"]`, and `apps/xenolith` forwards it (`xma = ["dep:x360-xma", "x360-frostbite?/xma"]`). Built with `default-features = false`, a crate links no LGPL code. |
| Phase 1.2: `engines/frostbite-core` + `XM3B`/`XM3C` | **Done** (`v0.1.0` / `v0.1.1`): `frostbite-core` holds FbRB, DBX, `EditDbx`, xml-instance, APT/BIGF; `bfbc2-tool-suite`'s `bc2-formats` re-exports all format families (`apt`, `bigf`, `dbx`, `fbrb`, `stfs`, `xiso`, `granny`, `havok`, `pe`, `wave`, `audioframe`, `aimanim`, `meshdata`) from `xenolith` MIT crates (`default-features = false`). |
| Phase 1.3: `platform/xenolith-ledger` (`XM5`) | **Done** (`v0.2.0`, `7046f4c`): `atomic`, `ledger` (`opfor-ledger/1`), `liveness`, `sha256`, and `stages` live in `xenolith-ledger`; `bc2-gamefs`, `bc2-install`, and `battlefield-opfor`'s `opfor-cli` share it. |
| Phase 2: `opfor-cli` on xenolith's MIT crates | **Done.** `battlefield-opfor/crates/opfor-cli/Cargo.toml` depends on `x360-containers`, `xenolith-ledger`, and `x360-frostbite` (`default-features = false`) pinned to `v0.2.0` (`rev 7046f4c4`). It still runs `utility/xenolith.exe` across the process boundary for XMA2 audio and shader compilation. |
| `dinput8.dll` (`opfor-dll`) in `battlefield-opfor` | **Retired** (round `HK1a`, 2026-11-28): `OPFOREngine.exe` replaces the proxy; `crates/opfor-dll` has been deleted. |
| The shader translator (`XM4`, `SC1b-2`) | **Unified & done** (`v0.1.0`+): `x360-xenos-shader` and `x360-xma` are the single source of truth; `bfbc2-tool-suite`'s `bc2-shader` and `bc2-xma` re-export from `xenolith` (33,927 duplicate lines deleted across `XM3B`/`XM4`/`XM3C`/`XM5`). |
| OPFOR mod install pipelines (`XM6`/`XM7`) | **User ruling (2026-11-29):** Keep `xenolith` a clean reusable format/asset/shader/ledger toolkit (no OPFOR-specific mod recipes); Onslaught (`XM6`) and BF1943/WW2 (`XM7`) install pipelines live in `battlefield-opfor`. |
| Section 4: `frostbite-tool-suite` | **Superseded.** The suite stays `bfbc2-tool-suite` (the editor, NavKit, the specification) and depends on `xenolith` by version tag; other Frostbite games (MoH 2010, BF3 / BF4) are a later goal of the suite, not a new repository. The section is kept below as the original proposal. |

The three repositories' current relations, allowed and forbidden dependency edges and versioning rules are kept in
battlefield-opfor's knowledge base (`docs/architecture/`), which is updated as rounds land.

---

## 1. Three-Repository Dependency Stack

Dependencies flow strictly downward with **zero circular references** and strict **MIT / LGPL-2.1 license isolation**:

```mermaid
flowchart TD
    subgraph XN["xenolith (Shared Format & Porting Foundation)"]
        FC["engines/frostbite-core (planned, MIT)<br/>PC/BE+LE FbRB, DBX, Terrain, Water, Mesh, HPD, APT, ShaderDB"]
        FB["engines/x360-frostbite (MIT; optional xma feature)<br/>Xbox 360 -> PC converters & FB 1.0 -> 1.5 upgraders"]
        PL["platform/ & middleware/<br/>x360-containers, xenos-texture, xenos-shader, havok, granny (MIT)"]
        XMA["platform/x360-xma (LGPL-2.1-or-later)<br/>Pure-Rust XMA2 audio decoder"]
        EXE["apps/xenolith -> xenolith.exe<br/>GUI + headless CLI (LGPL process boundary for XMA2)"]
    end

    subgraph OPFOR["battlefield-opfor (Standalone 4-Era Client)"]
        CLI["opfor-cli (MIT)<br/>Staging, porting orchestration, UI/input parity"]
        RT["OPFOR.exe, Setup.exe, OPFOREngine.exe, dinput8.dll (MIT)<br/>Zero xenolith compile-time deps"]
    end

    subgraph FTS["frostbite-tool-suite (Game-Agnostic FB 1.0–1.5 Editor)"]
        ST["Unified Pure-Rust Studio (egui + egui_dock + wgpu)<br/>3D Map Editor, DBX/FbRB/Navmesh Studio"]
        PR["GameProfiles: bfbc1 | bf1943 | bfbc2 | moh2010<br/>Native asset palettes, validators & exporters"]
    end

    FB --> FC
    FB --> PL
    FB -. "optional feature: xma" .-> XMA
    EXE --> FB
    EXE --> XMA

    CLI -->|"MIT lib deps (default-features = false)"| FB
    CLI -->|"MIT lib dep"| PL
    CLI -. "subprocess for XMA2 audio only" .-> EXE

    ST -->|"MIT lib dep (standalone .exe for modders)"| FC
    ST --> PR
    PR -. "optional cross-game porting" .-> FB
    PR -. "exports modules/<mod>/" .-> OPFOR
```

---

## 2. End-User vs. Builder Dependencies

| Audience | What They Need | Notes |
|---|---|---|
| **Battlefield OPFOR End User** | `battlefield-opfor` release (`OPFOR.exe`, `Setup.exe`, `OPFOREngine.exe`, `dinput8.dll`, `utility/opfor-cli.exe`, `utility/xenolith.exe`) + own legal game files | **No `bfbc2-tool-suite`**, no Python, no .NET/C# runtime required. |
| **Battlefield OPFOR Source Builder** | `battlefield-opfor` + `xenolith` (for `utility/xenolith.exe` and MIT library crates) | Single pure-Rust toolchain (`cargo`). |
| **Frostbite Tool Suite End User (Modder)** | Single standalone `frostbite-tool-suite` binary + own legal copy of the target game (BFBC2, OPFOR, BF1943, BFBC1, or MoH 2010 MP) | **No Python, no C#, no separate `xenolith` install** required for native PC map/mod editing. |

---

## 3. Deduplicating `battlefield-opfor` and `xenolith`

### Phase 1: Prepare `xenolith` for MIT-Only Library Consumers (1.1 done; 1.2 changed, see the status table)
1. **Feature-gate `x360-xma` inside `x360-frostbite`**:
   - Move `x360-xma` behind `[features] default = ["xma"]` in `engines/frostbite/Cargo.toml` so downstream MIT crates (`opfor-cli`, `frostbite-tool-suite`) can depend on `x360-frostbite` with `default-features = false` without pulling LGPL-2.1 code.
2. **Extract `engines/frostbite-core` (optional, recommended for `frostbite-tool-suite`)**:
   - Host schema-agnostic, version-aware Frostbite 1.0–1.5 readers/writers (`fbrb`, `dbx`, `apt`, `terrain`, `water`, `meshdata`, `hpd`, `shader_db`) with **zero Xbox 360 hardware dependencies**.
   - Keep `x360-frostbite` focused on Xbox 360 → PC conversion and Frostbite 1.0 → 1.5 migration (`bfbc1/`, `bundle_port`, `menu_export`, `wavport`).

### Phase 2: Wire `opfor-cli` to `xenolith` MIT Crates (done)
1. Add `x360-containers` and `x360-frostbite` (`default-features = false`, pinned git rev + local `[patch]` override) to `battlefield-opfor/crates/opfor-cli/Cargo.toml`.
2. Delete duplicated `FbRB`, `XISO`, and `STFS` parsers from `opfor-cli` (`bfbc1.rs`, `port.rs`). *(EA APT `BIGF` has already been deduplicated inside `battlefield-opfor` via `opfor-apt::bigf`.)*
3. Replace `%TEMP%` `dbx-to-xml` / `xml-to-dbx` subprocess roundtrips in `opfor-cli` with direct in-memory `x360_frostbite::dbx::DbxFile` AST manipulation.
4. Keep `utility/xenolith.exe` strictly as the LGPL-2.1 process boundary for XMA2 audio transcoding (`port-fbrb` with audio, `port-streaming-sounds`, `export-bf1943-menu`).
5. Keep `opfor-host`, `opfor-dll`, `opfor-launcher`, `opfor-setup`, and `opfor-vfs` free of `xenolith` dependencies so runtime builds stay fast and minimal.

---

## 4. Transforming `bfbc2-tool-suite` into `frostbite-tool-suite` (superseded proposal; see the status table)

Instead of maintaining separate `bfbc2-tool-suite` and `bf1943-tool-suite` repositories (with mixed Python/C# tools and duplicated `core/` stacks), consolidate **BFBC1, BF1943, BFBC2/Vietnam/Onslaught, and Medal of Honor 2010 MP** findings into one pure-Rust, game-agnostic **`frostbite-tool-suite`**.

### Core Design: Schema-Agnostic Engine + Per-Game `GameProfile`s

`frostbite-core` remains strictly **schema-agnostic** (faithful binary read/write for every Frostbite 1.0–1.5 format without hardcoding BFBC2 class names). All game-specific knowledge lives in isolated `GameProfile` adapters:

| Profile | Engine Dialect | Native Capabilities |
|---|---|---|
| **`bfbc1`** | Frostbite 1.0 (Xbox 360 / PS3) | `0x29` (compact) and `0x2D` heightfields (`bfbc1::upgrade_heightfield` reads both), Kynogon HPD v1, Havok 4.6.1, Gold Rush & SP mission entities, `ske01` skeleton |
| **`bf1943`** | Frostbite 1.5 early (Xbox 360 / PS3; the PC release was cancelled) | `0x2D` heightfields, Air Raid / bunker / `ScorePartComponentData` classes, Pacific maps, BE/LE NavKit |
| **`bfbc2`** | Frostbite 1.5 (PC / Console) | `0x31` heightfields, Kynogon HPD v2, Havok 5.5.0, Rush/Conquest/Vietnam/Onslaught, stock BFBC2 & OPFOR `modules/` export |
| **`moh2010`** | Frostbite 1.5 MP (PC / Console) | MoH-native DBX schemas (Combat Mission, Sector Control, Objective Raid, Team Assault), MoH asset palette, native `mohmpgame.exe` level & mod export |

### What Each `GameProfile` Supplies
1. **Install & VFS Discovery**: Locates `Dist/`, `Package/`, `Output/`, `modules/`, and `package.mft` for the target game.
2. **Format Defaults**: Endianness (BE/LE), heightfield header length, HPD version, Havok SDK version.
3. **Native Asset Palette (Zero Cross-Game Leakage)**:
   - Indexes blueprints, static/dynamic models, vehicles, kits, effects, and textures directly from the user's own installation of the active target game (e.g., editing a **MoH 2010 MP** level exposes MoH's own `Dist/`/`Package/`/`mp_common` blueprints with genuine MoH partition/instance GUIDs—never BFBC2 assets).
4. **Entity Classification**: Maps game-specific DBX class names into editor layers (spawns, objectives, vehicles, destructibles, AI orders, cover/tactical annotations).
5. **Native Validator & Exporter**:
   - Validates DBX GUID references against the target game's own `mp_common` + level bundles before writing.
   - **Native Mode (`MoH → MoH`, `BFBC2 → BFBC2`, `OPFOR → OPFOR`)**: Reads and writes native `.fbrb`, `.dbx`, terrain, and `.hpd` bundles directly without cross-game schema rewrites—so modders can author and export **MoH-compatible levels using MoH's own assets** for `mohmpgame.exe`, stock BFBC2 mods, or `battlefield-opfor/modules/<mod>/` packages.
   - **Cross-Game Port Mode (`Game A → Game B`)**: Explicitly invokes `xenolith`'s migration pipeline only when the user chooses to port a level or asset to another Frostbite 1.5 title.

### Migration Sequence for `frostbite-tool-suite`
1. **Pure-Rust Studio Shell**: Single `eframe`/`egui` + `egui_dock` + `wgpu` binary sharing `xenolith/design/tokens.json`.
2. **In-Process Format Tools**: Replace C# `DbxEdit`/`FbrbTool` and Python `LevelDiff` with docked `frostbite-core` panels (FbRB browser/packer, DBX tree editor/differ, GUID reference checker).
3. **Unified 3D Map Editor & Navmesh Studio**: `wgpu` viewport rendering terrain, water, Havok collision, placed entities with transform gizmos + BVH picking, and Kynogon HPD overlays/editing.
4. **Clean-Room NavKit Integration**: Keep `bfbc2-auto-navkit` callable during transition, then port the voxel/sector/HPD generator into a pure-Rust `frostbite-navkit` crate to eliminate the final Python dependency.
