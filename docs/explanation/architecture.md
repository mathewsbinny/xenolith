---
title: Architecture
type: explanation
audience: developer
status: current
owner: workspace
last-reviewed: 2026-12-17
---
# Architecture

This page explains how xenolith's crates are layered, which rules keep the layers apart, and how the licence split
works. Read it before you add a crate, move code between crates, or add a dependency.

## The problem
Xbox 360 games store their data in console forms: big-endian numbers, tiled textures, Xenos GPU microcode, XMA2
audio, and middleware files (Havok, Granny) built for the console. A PC build of the same engine expects other forms.
Converting one game means solving three kinds of problem at once:
- **the hardware's formats**, the same in every Xbox 360 game: containers, texture tiling, shader microcode, XMA2;
- **the middleware's formats**, shared by every game that licensed the middleware;
- **the engine's formats**, specific to one engine, such as Frostbite's bundles and DBX partitions.

Code for the first two kinds is reusable across hundreds of games, but only if it never learns anything about one
engine. xenolith's layout is built to keep it that way.

## How it works
xenolith is one Cargo workspace of 14 crates in five layers. A crate may depend only on crates in lower layers (and,
inside `engines/`, on another engine crate of the same engine).

```mermaid
flowchart TD
    subgraph apps["apps/"]
        XN["xenolith (GUI + CLI)"]
    end
    subgraph ports["ports/"]
        PBC1["xenolith-port-bfbc1"]
        P43["xenolith-port-bf1943"]
        PONS["xenolith-port-bfbc2-console"]
    end
    subgraph engines["engines/"]
        FBC["frostbite-core"]
        FB["x360-frostbite"]
        FBS["x360-frostbite-shaders"]
    end
    subgraph middleware["middleware/"]
        HK["x360-havok"]
        GR["x360-granny"]
    end
    subgraph platform["platform/"]
        CT["x360-containers"]
        XT["x360-xenos-texture"]
        XS["x360-xenos-shader"]
        XM["x360-xma (LGPL)"]
        LG["xenolith-ledger"]
    end
    XN --> P43 & PONS & FB & FBS
    PBC1 --> FB
    P43 --> FB & FBS & FBC & LG
    PONS --> FBS
    FBS --> FB & XS
    FB --> FBC & CT & XT & XS & XM & HK & GR & LG
```

The diagram leaves out the app's direct edges to the platform and middleware crates. The full list of edges is in
[crates](../reference/crates.md).

| Layer | Folder | Holds | Knows about |
|---|---|---|---|
| platform | `platform/` | the Xbox 360's own formats: STFS packages, XISO disc images, XEX2 headers, Xenos texture tiling, Xenos shader microcode, XMA2 audio; and `xenolith-ledger`, the install ledger | nothing else in the workspace |
| middleware | `middleware/` | third-party SDK files shipped in many games: Havok packfiles and MOPP trees, Granny 2 `.gr2` | nothing else in the workspace; engine facts arrive as parameters (for example Havok class tables) |
| engines | `engines/` | one engine's files and headers: Frostbite 1 / 1.5 bundles, DBX, APT, textures, meshes, terrain, audio framing, shader databases | platform and middleware |
| ports | `ports/` | the pipeline for one game: which levels and bundles to convert, in what order, with what fixes | engines (and the ledger) |
| apps | `apps/` | the `xenolith` binary: a desktop window and headless subcommands | everything, behind Cargo features |

A typical conversion runs downwards through the layers and back up:

```text
disc image or DLC package --x360-containers--> console bundle (.fbrb)
console bundle --frostbite-core--> entries: textures, meshes, sounds, shaders, Havok, Granny, DBX
  texture  --x360-frostbite::texture--> header --x360-xenos-texture--> linear PC texture
  shader   --x360-xenos-shader--> HLSL --x360-frostbite-shaders--> PC shader database (Dx9 / Dx10 / Dx11)
  sound    --x360-xma--> PCM --x360-frostbite::audio--> EA-XAS
  physics  --x360-havok--> PC packfile
  skeleton --x360-granny--> PC .gr2
entries --frostbite-core--> PC bundle
```

The `bundle_port` module of `x360-frostbite` runs this per bundle, and the `ports/` crates run it per game.

## Design choices
- **One workspace, many small crates.** A user of the texture code depends on `x360-xenos-texture` alone and builds
  nothing else. There is no plug-in ABI: new formats arrive as crates, joined at compile time.
- **The layer rule.** A lower crate never imports a higher one. A fact that only an engine knows, such as a header
  layout, stays in the engine crate and is passed down as a plain value (`SurfaceDesc`, a Havok `Classes` table).
  See [ADR 0002](../decisions/0002-engine-agnostic-layers.md).
- **Licence isolation.** The workspace is MIT, except `x360-xma`, a translation of FFmpeg's decoder, which is
  LGPL-2.1-or-later. Only the `xma` Cargo feature of `x360-frostbite` and of the app links it, and that feature is on
  by default. Built with `default-features = false` (the app: `--no-default-features --features frostbite`), a crate
  links no LGPL code. CI's `mit-only` job builds that configuration and fails if `cargo tree` lists `x360-xma`. See
  [ADR 0001](../decisions/0001-mit-with-an-lgpl-xma-crate.md).
- **No `unsafe` by default.** `unsafe_code = "deny"` is a workspace lint. Three modules allow it, each with a written
  reason: the calls into `d3dcompiler_47.dll` (`engines/frostbite-shaders/src/d3dc.rs`), the SHA-NI intrinsics
  (`platform/xenolith-ledger/src/sha256.rs`) and the Win32 process calls (`platform/xenolith-ledger/src/liveness.rs`).
- **No panics on bad input.** Readers check every bound and return a typed error. `unwrap_used`, `expect_used`,
  `panic` and `indexing_slicing` are clippy warnings, and CI runs clippy with `-D warnings`, so new code can't add
  them without an explicit, local `allow`. Property tests (`proptest`) feed truncated and random bytes to the
  readers.
- **Reproducible output.** The same input gives the same bytes on every run. `iter_over_hash_type` is a lint, so
  nothing writes in a hash map's order. Every dependency is pinned to an exact version (`=x.y.z`). The batch APIs
  (`convert_all`, `translate_blobs`, `to_pc_all`, `encode_all`) run in parallel on Rayon and return results in input
  order.
- **No game data in the repository.** Every test in CI runs on synthetic input. Tests that need real files are
  ignored by default (see [run the real-data tests](../how-to/run-the-real-data-tests.md)).

## Stage versions
An installer that ports a game, battlefield-opfor's `opfor-cli install` for one, caches what it has already
converted. If it keys that cache on the whole `xenolith.exe`, every new build re-converts everything, even when the
change touched no converter. If it keys on nothing, a converter fix never reaches a cached level. Stage versions sit
between the two:
- A **stage** is one unit that writes output: a converter kind inside `port-fbrb` (`mesh`, `texture.x360`,
  `dbx.upgrade.bfbc1`, ...) or a whole command (`dedup.bfbc1`, `register-level`, `streaming.xma`, ...). The table is
  `STAGES` in `apps/xenolith/src/stages.rs`, with a comment per stage saying what it writes and which commands run it.
- Each stage has an integer **version**. It goes up by one in the commit that changes the bytes the stage writes, and
  stays the same for a change that writes the same bytes (a refactor, a faster path, a new diagnostic). See
  [bump a stage version](../how-to/bump-a-stage-version.md).
- `xenolith contract` reports the table as `stage_versions`, and a `build` object with the git revision, whether the
  work tree was clean, and the executable's SHA-256 (see [the contract](../reference/cli.md#the-contract)). A
  consumer keys each cached output on the versions of the stages that made it, plus the content of its inputs.
- **Only clean builds get the cheap key.** When `build.clean` is false, or a stage the consumer needs is missing
  from `stage_versions` (an older binary, or a build without the feature), the consumer keys on `build.exe_sha256`
  instead. A round that is still changing converter code therefore always re-converts.
- Only the stages the build can run are listed: none without the `frostbite` feature, and none whose bytes depend on
  the XMA decoder (`wave`, `streaming.xma`) without `xma`.
- A stage id is never reused or renamed. A retired stage leaves the table; a new one starts at version 1.
  `stage_schema` changes only if the meaning of `stage_versions`, `check_versions`, `stage_no_early_cutoff` or
  `build` changes.
- **Validators are versioned apart** (`CHECKS`, reported as `check_versions`). A bumped check re-validates cached
  output, a cheap read-back, and re-converts only what fails; it never invalidates output by itself.
- **Early cutoff needs determinism.** A consumer may skip the steps after a stage when the stage's output hash is the
  one it recorded, but only if the same input always gives the same bytes. A stage not proven deterministic has
  `early_cutoff: false` in `STAGES`, and `contract` lists it in `stage_no_early_cutoff`.

Three guards keep the versions honest, two of them in CI:
- **The golden ratchet** (`apps/xenolith/tests/stage_goldens.rs`) runs each stage twice on small synthetic fixtures,
  requires byte-equal output, and records the SHA-256 with the stage's version in `tests/data/stage_goldens.json`. An
  output change under an unchanged version fails. A stage without a fixture yet says why there (`no_fixture`).
- **The source tripwire** (`apps/xenolith/tests/stage_sources.rs`) catches what the fixtures miss. Each stage and
  check names its source files (`sources`, globs); the test hashes them against `tests/data/stage_sources.lock` and
  fails when they change without a bump or a recorded `no-output-change` line. A converter source file that no stage
  or check claims, and that `UNSTAGED` does not list with a reason, fails too.
- **The game-tier canary** (battlefield-opfor, round ISK-3) re-ports cached levels and compares hashes on real data.

## Limits
- One engine family so far: Frostbite 1 and 1.5 (BFBC1, BFBC2, BF1943). Medal of Honor (2010) multiplayer uses the
  same formats but has no tests of its own here.
- Built and tested on Windows only. The shader builder needs `d3dcompiler_47.dll` (part of Windows 10 and later);
  `compile-xenos-shaders` also needs Microsoft's `fxc.exe`.
- Some Frostbite rules are defined outside this repository: `frostbite-core`'s readers and writers follow the
  bfbc2-tool-suite's specification (`spec/formats/fbrb.md`, `dbx.md`, `apt.md`, `bigf.md`).

## See also
- [Crates](../reference/crates.md): every crate, its features and its dependencies.
- [Add an engine](../how-to/add-an-engine.md): where new code goes.
- [Engine and middleware survey](engine-and-middleware-survey.md): other engines and middleware the layers could take.
- `Cargo.toml`: the workspace lints and the pinned dependencies.
