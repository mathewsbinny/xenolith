# xenolith

xenolith is a Rust toolkit that reads Xbox 360 game files and converts them to the forms a PC build of the same
engine expects: disc images and packages, tiled textures, Xenos shaders, XMA2 audio, Havok and Granny middleware
files, and Frostbite 1 / 1.5 bundles and partitions. It is a set of library crates plus one binary, `xenolith`, with
a desktop window and headless subcommands.

## Features
- **Xbox 360 platform:** STFS packages, XISO disc images and XEX2 headers; Xenos texture untiling; Xenos shader
  decoding, disassembly, HLSL translation and a CPU interpreter; an XMA2 decoder that matches FFmpeg's samples to
  the bit.
- **Middleware:** Havok 4.6 and 5.5 packfiles (conversion, MOPP trees, 4.6 to 5.5 porting); Granny 2 `.gr2`.
- **Frostbite 1 / 1.5:** FbRB bundles and binary DBX partitions read and written in DICE's own layouts; textures,
  meshes, terrain, audio, APT menus and shader databases converted to PC (Dx9, Dx10, Dx11); BFBC1's Frostbite 1.0
  data upgraded to 1.5.
- **Game pipelines:** Battlefield: Bad Company, Battlefield 1943 and BFBC2's Xbox 360 Onslaught levels.
- **Install ledger:** atomic writes and a record of every file an install writes, shared with the tools that use
  xenolith.

## Requirements
- Windows 10 or 11, 64-bit. Other platforms are untested.
- Rust through rustup; `rust-toolchain.toml` pins the version (1.100.0).
- `compile-xenos-shaders` also needs Microsoft's `fxc.exe` (Windows SDK).
- Your own game files. The repository holds no game data, and every test in CI runs on synthetic input.

## Quick start

```powershell
cargo test --workspace --locked
cargo build --release --locked -p xenolith
.\target\release\xenolith.exe contract
```

The tutorial [get started](docs/tutorials/getting-started.md) walks through these steps and shows how to use a crate
from your own program.

## Workspace layout

```text
platform/      the Xbox 360's own formats, and the install ledger
middleware/    Havok and Granny
engines/       Frostbite 1 / 1.5: formats, converters, shader databases
ports/         per-game pipelines: BFBC1, BF1943, BFBC2 Onslaught
apps/xenolith/ the binary: desktop window and subcommands
design/        tokens.json, the colours of the desktop window
```

## Documentation
- [Docs home](docs/README.md): every page by type.
- [Architecture](docs/explanation/architecture.md): the layers and the licence split.
- [Crates](docs/reference/crates.md): every crate, its features and its dependencies.
- [Command line](docs/reference/cli.md): every `xenolith` subcommand.
- [Console Onslaught stages](docs/reference/onslaught-stages.md): the restored 14-stage port, stage by stage.
- [BENCHMARKS.md](BENCHMARKS.md): measurements and proofs.

## Contributing
See [CONTRIBUTING.md](CONTRIBUTING.md).

## Licence
The workspace is licensed under the MIT licence ([LICENSE](LICENSE)), with one exception: `platform/x360-xma`, a
translation of FFmpeg's XMA2 decoder, is licensed LGPL-2.1-or-later
([platform/x360-xma/LICENSE](platform/x360-xma/LICENSE)).

`x360-xma` is linked only through the `xma` Cargo feature of `x360-frostbite` and `xenolith`, which is on by
default. A default `xenolith.exe` therefore combines the MIT code with the LGPL decoder, whose complete source is
this repository. Built with `--no-default-features` (and `--features frostbite` for the app), the crates and the
binary are MIT-only, without XMA2 decoding. CI's `mit-only` job checks that configuration on every push. See
[ADR 0001](docs/decisions/0001-mit-with-an-lgpl-xma-crate.md).
