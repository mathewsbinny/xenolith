---
title: middleware
type: readme
audience: developer
status: current
owner: workspace
last-reviewed: 2026-12-11
---
# middleware

Each folder here is a crate for one third-party middleware's files, the same in every Xbox 360 game that licensed
it. These crates know no engine: engine facts reach them as parameters.

## Layout
| Path | Crate | What |
|---|---|---|
| `havok/` | `x360-havok` | Havok Physics packfiles (4.6 and 5.5): reading, Xbox 360 to PC conversion, MOPP trees, 4.6 to 5.5 porting |
| `granny/` | `x360-granny` | RAD Game Tools Granny 2 (`.gr2`): reading, big-endian to little-endian conversion, curves and CRC |

## Tests
```powershell
cargo test --locked -p x360-havok -p x360-granny
```

## See also
- [Crates](../docs/reference/crates.md): the modules of each crate.
- [Add an engine or a middleware crate](../docs/how-to/add-an-engine.md).
- [Engine and middleware survey](../docs/explanation/engine-and-middleware-survey.md): candidate middleware.
