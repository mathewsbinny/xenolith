---
title: Engine and middleware survey
type: explanation
audience: developer
status: draft
owner: workspace
last-reviewed: 2026-12-11
---
# Engine and middleware survey

This page surveys other Xbox 360 engines and middleware that xenolith's layers could support, and which existing
crates each would reuse. It is a survey, not a plan: none of the crates it names exists, and xenolith's work stays on
Frostbite 1 and 1.5. The format facts come from public community documentation and have not been checked against
real files in this repository.

## The problem
Every Xbox 360 game runs on the same hardware: a big-endian PowerPC CPU, the Xenos GPU, hardware XMA2 audio and the
XDK's compression. Much of what makes a console file hard to read on a PC is therefore the same in every game. The
question this page answers is: for each other engine or middleware, how much of the work do the existing crates
already do, and what is missing?

## What the existing crates cover
| Crate | Reusable for |
|---|---|
| `x360-containers` | discs (XISO), downloadable content and arcade titles (STFS), executables (XEX2 headers) |
| `x360-xenos-texture` | any texture stored in the Xenos tiled layout, which is most console textures |
| `x360-xenos-shader` | any shader compiled for Xenos; the HLSL bindings differ per engine |
| `x360-xma` | XMA2 audio inside any container (XACT, FMOD, Wwise and EA banks wrap it) |
| `x360-havok` | Havok 4.6 and 5.5 packfiles; later Havok versions use a different file form (tagfiles) |
| `x360-granny` | Granny 2 `.gr2` files in any game that licensed Granny |

## Missing platform pieces
Three platform crates would help almost every engine below:
- **XMemCompress (LZX) decompression.** Many engines compress packages with the XDK's LZX format: Unreal Engine 3,
  Source, RAGE, XNA, Blam. It is also what `x360-containers::xex` lacks to decompress an executable's image.
- **Standard PC writers:** DDS for textures, WAV for audio, glTF for meshes and skeletons, so that any engine crate
  can export files that common tools open.
- **XEX2 image extraction:** decompressing the PE image inside an `.xex`, to read class tables, shader tables and
  strings from console executables.

## Middleware candidates
| Middleware | Console files | Reuses | Used by (examples) |
|---|---|---|---|
| XACT (Microsoft) | `.xwb`, `.xsb`, `.xgs` | `x360-xma` | XNA and arcade titles |
| FMOD | `.fsb` (FSB3, FSB4), `.fev` | `x360-xma` | many multi-platform games |
| Wwise | `.bnk`, `.pck`, `.wem` | `x360-xma` | many multi-platform games |
| EA audio | `.sps`, `.snr`, `.sns`, Frostbite `Wave` | `x360-xma`; the code exists in `x360-frostbite` and could move to `middleware/` | EA's games of 2007 to 2012 |
| CRI ADX / ADX2 | `.adx`, `.acb`, `.awb`, `.cpk` | `x360-xma` | Japanese publishers' games |
| Havok (later versions) | tagfiles (`TAG0`) | `x360-havok`'s reflection | games of 2010 to 2013 |
| PhysX | cooked meshes, UE3 body setups | none yet | Unreal Engine 3 games |
| Morpheme, FaceFX | animation networks, facial animation | none yet | Unreal Engine 3 and others |
| Scaleform GFx | `.gfx` (SWF with console textures) | `x360-xenos-texture` | many games' menus |
| Bink video | `.bik` | none: the bitstream is the same on PC; only extraction is needed | many games |
| SpeedTree | `.spt`, `.srt` | none yet | open-world games |

## Engine candidates
| Engine | Containers | Reuses | Notes |
|---|---|---|---|
| Frostbite 2 / 3 | superbundles (`.sb`, `.toc`), `cas.cat`, EBX, RES, chunks | textures, shaders, XMA2, later Havok | the next step from `engines/frostbite` |
| Unreal Engine 3 | `.upk` / `.xxx` packages, `.tfc` texture caches; LZO or LZX compressed | textures, shaders, XMA2; PhysX, FaceFX, Scaleform | package layouts vary per game version |
| Source | `.xzp`, `.vpk`, `.bsp` | textures (`.vtf`), XMA2 | model formats are documented big-endian structures |
| MT Framework (Capcom) | `.arc` (zlib) | textures (`.tex`), XMA2 | well-documented community formats |
| Gamebryo / Creation | `.bsa` (zlib) | textures, XMA2, Havok | meshes are `.nif`, with mature open specifications |
| RAGE (Rockstar) | `.rpf`, encrypted, LZX or deflate | textures, XMA2 | needs per-game keys |
| Blam (Bungie) | `.map` cache files | textures, XMA2, Havok MOPP, shaders | |
| IW (Call of Duty) | `.ff` (zlib), `.iwd` (zip) | textures, XMA2 | |
| CryEngine 2 / 3 | `.pak` (zip) | textures, XMA2 (inside FMOD) | |
| Anvil, Dunia (Ubisoft) | `.forge`, `.dat` / `.fat` | textures, Havok, XMA2 (inside Wwise) | |
| Refractor, console branch | big-endian archives and scripts | textures, shaders, XMA2 | Battlefield 2: Modern Combat, never released on PC |
| XNA | `.xnb` (LZX), XACT banks | textures, XMA2 | many arcade titles; small once LZX and XACT exist |

## Design choices
- **Platform first.** A platform crate helps every engine; an engine crate helps one. The LZX and writer crates come
  before any new engine.
- **Middleware as its own crate.** EA's audio code lives in `x360-frostbite` today. Other EA engines would need it
  as a `middleware/` crate, under the layer rule of [ADR 0002](../decisions/0002-engine-agnostic-layers.md).
- **One engine at a time, with tests on synthetic files.** See [add an engine](../how-to/add-an-engine.md).

## Limits
- Nothing on this page is built. Each row is a reading of public documentation, not a tested result.
- Game titles are examples of use, not a promise of support.

## See also
- [Architecture](architecture.md): the layers these crates would join.
- [Crates](../reference/crates.md): what exists today.
