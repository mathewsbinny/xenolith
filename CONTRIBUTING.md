# Contributing to xenolith

This page is for developers who change xenolith. It says how to build and test, which checks a change must pass
before it merges, how branches and merges work, how to write documentation, and how releases are made.

Commands are for PowerShell, run from the repository root.

## Build and test

`rust-toolchain.toml` pins the toolchain (Rust 1.100.0, with rustfmt and clippy). rustup installs it on the first
`cargo` command.

```powershell
cargo build --locked --workspace
cargo test --locked --workspace
```

The step-by-step version, with the expected output, is the tutorial
[get started](docs/tutorials/getting-started.md). Tests that read real game files are ignored by default; see
[run the real-data tests](docs/how-to/run-the-real-data-tests.md).

## Checks before a merge

`.github/workflows/ci.yml` runs these on every push and pull request, on Windows. Run the same commands locally
before you ask for a merge.

| Check | Command |
|---|---|
| Formatting | `cargo fmt --all --check` |
| Clippy, default features | `cargo clippy --workspace --all-targets --locked -- -D warnings` |
| Tests | `cargo test --workspace --locked` |
| The default binary (with XMA2) builds | `cargo build --locked -p xenolith` |
| MIT-only: no `x360-xma` in the graph | `cargo tree --locked -p xenolith --no-default-features --features frostbite -e normal --prefix none` must not list `x360-xma` |
| Every crate, by name and licence | for each workspace crate, `cargo tree --locked -p <crate> -e normal --prefix none -f '{p}\|{l}'` with and without `--no-default-features`: no `x360-xma` and no copyleft licence, except `x360-xma` (LGPL-2.1-or-later) in the default graph of a crate with its own `xma` feature; every crate but `x360-xma` is MIT (`ci.yml`, round LGPL-NOTICES) |
| MIT-only build, clippy and tests | `cargo build --locked -p xenolith --no-default-features --features frostbite`, then the same with `clippy ... -- -D warnings` and `test` for `-p xenolith -p x360-frostbite` |
| Documentation | `docs-check --hygiene docs README.md CONTRIBUTING.md BENCHMARKS.md engines/README.md middleware/README.md platform/x360-xma/README.md` |

The workflow file is the source of truth: if this table and `ci.yml` disagree, `ci.yml` wins, and this table needs a
fix.

`docs-check` is battlefield-opfor's documentation checker. Install it once, at the commit CI pins (the `rev` in
`ci.yml`):

```powershell
cargo install --locked --git https://github.com/<owner>/battlefield-opfor --rev <commit> docs-check
```

## Branches and merging

- Work on a branch, never on `main`. Give it a short lower-case name, usually the task code.
- Keep commits small and focused. A move or rename is its own commit with no content change, so git's rename
  detection can carry other branches' edits into the moved file.
- Merge `main` into your branch before you ask for a merge, and run the checks again.
- Commit messages: a short summary line, a blank line, then what changed and why. The repository owner is the sole
  author of every commit: add no co-author or tool attribution lines.
- Never commit game data, a file of 1 MB or more, or a `.cargo/config.toml`.
- Open work is tracked as tasks in the bfbc2-tool-suite's task registry, not in this repository.

## Documentation

Pages live under `docs/`, one folder per type:

| Folder | Type | The reader wants to |
|---|---|---|
| `docs/tutorials/` | tutorial | learn by doing, from nothing to a working result |
| `docs/how-to/` | how-to | get one job done |
| `docs/reference/` | reference | look up a fact |
| `docs/explanation/` | explanation | understand how and why something works |
| `docs/decisions/` | decision | read one decision: context, decision, consequences |

- Every page under `docs/`, and every folder README in a code folder, starts with YAML front matter: `title`, `type`,
  `audience`, `status`, `owner` (a code area, never a person) and `last-reviewed`. The page's one H1 equals `title`.
- File names are lower-case kebab-case, without dates. Decision records are numbered: `NNNN-title.md`.
- A page states what is true now. Leave out who found something and when; that belongs in the commit message, or in
  a decision record's Context section.
- Put paths and commands in code spans or code blocks. Write docs with an editor, never through shell heredocs or
  `echo`: they turn `\t` and `\f` in Windows paths into control characters, which `docs-check` rejects.
- `BENCHMARKS.md` is a record: append a section per change, never rewrite an old one.
- Add a new page to [docs/README.md](docs/README.md).

## Releases and versions

- Releases are git tags `vMAJOR.MINOR.PATCH` on `main`. Other repositories depend on xenolith's crates by tag.
- A docs-only change needs no tag.
- The crates share one version, `[workspace.package] version` in `Cargo.toml`, and it follows the tags: it names
  the release being prepared. After a release `vX.Y.Z`, the first change that is not docs-only sets it to the next
  version (while xenolith is 0.x: the patch number for fixes and additions, the minor number for a breaking change),
  and the tag of that release goes on a `main` commit that carries that version. `xenolith contract` reports it as
  `package_version`.
