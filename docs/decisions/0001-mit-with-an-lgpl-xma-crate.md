---
title: 0001. The workspace is MIT, with the XMA2 decoder as one LGPL crate behind a feature
type: decision
audience: developer
status: accepted
owner: workspace
last-reviewed: 2026-12-11
decided: 2026-11-22
---
# 0001. The workspace is MIT, with the XMA2 decoder as one LGPL crate behind a feature

## Context
Xbox 360 games store most of their audio as XMA2. Before the decoder was ported, the conversion tools ran ffmpeg once
per sound, which was slow and needed an outside program. The Rust decoder that replaced it follows FFmpeg's C code
operation for operation, so that its samples match `ffmpeg -cpuflags 0` to the bit. A translation that close is a
derived work of FFmpeg's code and tables, which are licensed LGPL-2.1-or-later.

The rest of the workspace is MIT, and its users (battlefield-opfor and the bfbc2-tool-suite) are MIT too. They read
and write Frostbite files in their own processes and must be able to do that without taking on the LGPL.

## Decision
`x360-xma` is licensed LGPL-2.1-or-later, by the user's choice, with the licence text in
`platform/x360-xma/LICENSE`. Every other crate is MIT.

`x360-xma` is a leaf crate: it depends on nothing else in the workspace. It is an optional dependency of
`x360-frostbite` and of the `xenolith` app, linked only by their `xma` feature. The feature is on by default, so a
default `xenolith.exe` decodes XMA2. Built with `default-features = false`, a crate links no LGPL code.

## Consequences
- An MIT user depends on `x360-frostbite` with `default-features = false` and gets every Frostbite format except
  XMA2 decoding. For audio it runs `xenolith.exe` as a separate program. battlefield-opfor works this way.
- CI's `mit-only` job builds, lints and tests the MIT-only configuration on every push, and fails if `cargo tree`
  lists `x360-xma` in it. It also checks that the default build does link it. Since round LGPL-NOTICES it checks
  every workspace crate, with its default features and without, by name and by declared licence: only a crate with
  its own `xma` feature may link `x360-xma`, and nothing else copyleft is linked.
- A new crate that needs XMA2 must take it through an optional `xma` feature, never as a plain dependency.
- The complete source of the LGPL crate is in this repository, which meets the LGPL's source requirement for the
  default binary.

## Alternatives considered
- Keep running ffmpeg per sound: rejected. It is slow, and it ships or requires an outside program.
- License the whole workspace LGPL: rejected. It would bind every user of the format crates.
- Write a decoder from the format alone, without FFmpeg's code: rejected for now. Matching FFmpeg's output to the
  bit is the proof of correctness, and a clean-room decoder would lose it.
