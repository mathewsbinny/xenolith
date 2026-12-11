---
title: Get started with xenolith
type: tutorial
audience: developer
status: current
owner: docs
last-reviewed: 2026-12-11
---
# Get started with xenolith

In this tutorial you build xenolith, run its tests, ask the `xenolith` binary what it supports, and then use one of
its crates from a small program of your own. It takes about 20 minutes, most of it the first build. At the end you
have a working checkout, a `xenolith.exe`, and a program that untiles an Xbox 360 texture.

No game files are needed: every test and every step here uses synthetic data.

## What you need
- Windows 10 or 11, 64-bit. xenolith is built and tested on Windows only; other platforms are untested.
- [rustup](https://rustup.rs/) and git. You don't install a Rust version yourself: `rust-toolchain.toml` pins
  Rust 1.100.0, and rustup fetches it on the first `cargo` command.
- About 6 GB of free disk space for the build folder.
- Basic Rust: you know what a crate and `Cargo.toml` are.

The commands are for PowerShell. `<owner>` is the GitHub account that hosts xenolith.

## 1. Clone the repository

```powershell
git clone https://github.com/<owner>/xenolith.git
cd xenolith
```

The workspace has five folders of crates: `platform/`, `middleware/`, `engines/`, `ports/` and `apps/`.
[Architecture](../explanation/architecture.md) explains why.

## 2. Build and run the tests

```powershell
cargo test --workspace --locked
```

`--locked` makes cargo use the versions in `Cargo.lock` exactly, as CI does. The first run downloads the toolchain
and the dependencies and builds every crate, which takes several minutes. Each test binary ends with a summary line.
You should see only passing results, in this shape:

```text
test result: ok. <N> passed; 0 failed; <M> ignored; 0 measured; 0 filtered out; finished in <T>s
```

A few tests are marked ignored. They read real game files on a development machine and never run in CI (see
[run the real-data tests](../how-to/run-the-real-data-tests.md)).

## 3. Build the xenolith binary

```powershell
cargo build --release --locked -p xenolith
```

This builds `target\release\xenolith.exe`. Started with no arguments it opens the desktop window. Started with a
subcommand it runs headless and exits with code 0 on success or 1 on an error.

## 4. Ask the binary what it supports

```powershell
.\target\release\xenolith.exe contract
```

`contract` prints one line of JSON: the binary's version, the Cargo features it was built with, and the subcommands
that other programs may rely on. Shortened, it reads:

```text
{"bfbc1_upgraders":["dbx-schema",...],"commands":["contract","port-fbrb",...],"contract_version":1,
"features":{"frostbite":true,"xma":true},"package_version":"0.1.0","schema":"xenolith-cli-contract/1"}
```

`"xma":true` means the XMA2 audio decoder, which is licensed LGPL-2.1-or-later, is linked in. Every subcommand is
listed in the [command-line reference](../reference/cli.md).

## 5. Use a crate from your own program
Each crate can be used on its own. Here you use `x360-xenos-texture`, which turns the Xbox 360's tiled texture
layout into the linear layout a PC expects.

1. Next to your xenolith checkout, create a new program:

   ```powershell
   cd ..
   cargo new untile-demo
   cd untile-demo
   ```

2. Add the crate to `Cargo.toml`, under `[dependencies]`. Use a released tag, so your build does not change when
   xenolith's `main` does:

   ```toml
   [dependencies]
   x360-xenos-texture = { git = "https://github.com/<owner>/xenolith.git", tag = "v0.3.1" }
   ```

   To use your local checkout instead, write `{ path = "../xenolith/platform/x360-xenos-texture" }`.

3. Replace `src/main.rs` with:

   ```rust
   use x360_xenos_texture::{SurfaceDesc, XenosFormat, layout, untile};

   fn main() -> Result<(), x360_xenos_texture::TextureError> {
       // A 256 x 256 DXT1 texture with its full mip chain (9 levels), one slice.
       let desc = SurfaceDesc { width: 256, height: 256, mips: 9, slices: 1, format: XenosFormat::Dxt1 };

       // The console stores the levels tiled and padded; `layout` says how many bytes that takes.
       let (_, tiled_size) = layout(desc.width, desc.height, desc.mips, desc.format, desc.slices);
       let tiled = vec![0u8; tiled_size]; // stand-in for the bytes you read from a console file

       let surface = untile(&tiled, &desc)?;
       println!("tiled input: {tiled_size} bytes");
       println!("linear output: {} bytes in {} levels", surface.data.len(), surface.level_sizes.len());
       println!("level 0: {} bytes", surface.level_sizes[0]);
       Ok(())
   }
   ```

4. Run it:

   ```powershell
   cargo run
   ```

   You should see:

   ```text
   tiled input: 65536 bytes
   linear output: 43704 bytes in 9 levels
   level 0: 32768 bytes
   ```

The console copy is larger than the PC copy: the Xbox 360 stores each level in whole tiles and aligns the levels
in memory, and the PC copy has neither.

## What you built
You built the whole workspace and ran its tests, built `xenolith.exe` and read its contract, and used one crate as a
library. The same pattern works for every crate: depend on the one you need, by tag.

## Next steps
- [Crates](../reference/crates.md): what each crate does and how they depend on each other.
- [Command line](../reference/cli.md): every `xenolith.exe` subcommand.
- [Architecture](../explanation/architecture.md): the layers, the rules that keep them apart, and the licence split.
- [CONTRIBUTING.md](../../CONTRIBUTING.md): the checks a change must pass.
