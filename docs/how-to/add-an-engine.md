---
title: Add an engine or a middleware crate
type: how-to
audience: developer
status: current
owner: workspace
last-reviewed: 2026-12-11
---
# Add an engine or a middleware crate

Use this page when you start support for a new game engine (for example Unreal Engine 3) or a new middleware (for
example FMOD). You get a new crate in the right layer, registered in the workspace, with tests that pass in CI.

## Before you start
- A built checkout that passes its tests (see [get started](../tutorials/getting-started.md)).
- Read [architecture](../explanation/architecture.md): the layer rule decides where each piece of code goes.
- Your own copies of a few files in the format, to study. They never go into the repository.

## Steps
1. Pick the layer and the folder:
   - an engine's own containers, headers and tables go in `engines/<engine>/` (for example `engines/unreal3/`);
   - a middleware's files, the same in every game that licensed it, go in `middleware/<name>/` (for example
     `middleware/fmod/`);
   - anything about the Xbox 360 itself, such as a compression format, goes in `platform/<name>/`.
2. Create `<folder>/Cargo.toml`. Copy the shape of an existing crate in the same layer, such as
   `middleware/havok/Cargo.toml`:

   ```toml
   [package]
   name = "x360-<name>"
   description = "<one line: what the crate reads and converts>"
   version.workspace = true
   edition.workspace = true
   rust-version.workspace = true
   license.workspace = true
   publish.workspace = true

   [dependencies]
   thiserror.workspace = true

   [lints]
   workspace = true
   ```

   `[lints] workspace = true` turns on the workspace lints: no `unsafe`, documented public items, and the clippy set
   CI enforces.
3. Register the crate in the root `Cargo.toml`: add `"<folder>"` to `[workspace] members`, and a line to
   `[workspace.dependencies]` so other crates can use it:

   ```toml
   x360-<name> = { path = "<folder>" }
   ```

4. Add the dependencies you reuse, from lower layers only, for example `x360-xenos-texture.workspace = true`. A
   middleware crate takes no engine crate; it receives engine facts (class tables, header fields) as parameters. A
   new third-party dependency goes in `[workspace.dependencies]` pinned to an exact version (`"=x.y.z"`).
5. Write `src/lib.rs`. Start it with a `//!` comment that says what the crate does, then
   `#![deny(unsafe_code)]`. Return a typed error (`thiserror`) for every malformed input; never `unwrap`, `expect`,
   `panic!` or index without a bounds check on data read from a file.
6. Add tests on synthetic input: build the bytes in the test, or commit a small hand-made file under `tests/data/`.
   Add a `proptest` test that feeds truncated and random bytes to each reader and expects an error, not a panic.
7. Add the crate to [crates](../reference/crates.md) and, if it changes the picture, to the diagram in
   [architecture](../explanation/architecture.md).

## Check that it worked
Run the same checks as CI, from the repository root:

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

All three pass. If you changed `Cargo.lock`, commit it with the crate.

## If something goes wrong
| Symptom | Cause | Fix |
|---|---|---|
| `missing documentation for ...` | a public item has no doc comment (`missing_docs`) | add a `///` comment |
| `used unwrap() on ...` or `indexing may panic` | clippy's panic lints | return an error, or use `get` |
| `the lock file needs to be updated but --locked was passed` | a new dependency is not in `Cargo.lock` | run `cargo build` once without `--locked`, then commit `Cargo.lock` |
| the `mit-only` CI job fails with `x360-xma is linked` | the new crate depends on `x360-xma` without a feature gate | make the dependency optional behind an `xma` feature, as `x360-frostbite` does |
| the `mit-only` CI job's "Every crate, by name and licence" step says a crate links `x360-xma` | the crate takes `x360-frostbite` with its default features, which include `xma` | take it with `default-features = false` (as `xenolith-port-bfbc1` does), or add the crate's own `xma` feature that turns on `x360-frostbite/xma` |

## See also
- [ADR 0002](../decisions/0002-engine-agnostic-layers.md): why the layers are kept apart.
- [Engine and middleware survey](../explanation/engine-and-middleware-survey.md): candidate engines and middleware.
- [CONTRIBUTING.md](../../CONTRIBUTING.md): branches, commits and the docs check.
