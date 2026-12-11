---
title: engines
type: readme
audience: developer
status: current
owner: workspace
last-reviewed: 2026-12-11
---
# engines

Each folder here is a crate for one game engine's files, built on the shared `platform/` and `middleware/` crates.
The layer rules are in [architecture](../docs/explanation/architecture.md).

## Layout
| Path | Crate | What |
|---|---|---|
| `frostbite-core/` | `frostbite-core` | the Frostbite 1 / 1.5 file formats: FbRB bundles, binary DBX and DbxEdit's XML, APT / BIGF. MIT, no platform dependency |
| `frostbite/` | `x360-frostbite` | Frostbite 1 / 1.5 Xbox 360 to PC conversion (BFBC1, BFBC2, BF1943). MIT; its `xma` feature, on by default, links the LGPL `x360-xma` |
| `frostbite-shaders/` | `x360-frostbite-shaders` | PC shader databases for converted Xbox 360 content (Dx9, Dx10, Dx11) |

Medal of Honor (2010) multiplayer uses the same formats but has no tests here.

## Tests
```powershell
cargo test --locked -p frostbite-core -p x360-frostbite -p x360-frostbite-shaders
```

## See also
- [Crates](../docs/reference/crates.md): the modules of each crate.
- [Add an engine or a middleware crate](../docs/how-to/add-an-engine.md).
