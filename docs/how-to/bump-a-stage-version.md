---
title: Bump a stage version
type: how-to
audience: developer
status: current
owner: app
last-reviewed: 2026-12-17
---
# Bump a stage version

Use this page when your change alters the bytes a converter or command writes. Installers skip conversions whose
stage versions they have already seen, so a change that alters output without a bump leaves old, wrong output in
their caches. You end with the stage's version raised in the same commit as the change. Background:
[architecture, stage versions](../explanation/architecture.md#stage-versions).

## Before you start
- Know which code your change touches and which commands run it.
- Open `apps/xenolith/src/stages.rs`. The comment above each entry of `STAGES` says what the stage writes and which
  commands run it.

## Steps
1. Decide whether the output changes. Port a bundle that goes through your code before and after your change and
   compare the files byte for byte. A refactor, a speed-up, a new warning, a new diagnostic command or a validator
   that only reads changes nothing: stop here and say "no output change" in the commit message.
2. Find every stage whose output changes. Code shared by several stages, such as the FbRB writer
   (`fbrb.container`) or the DBX parser, changes all of the stages that use it; bump each of them.
3. Raise each one's version by one in `STAGES`, for example `stage("mesh", 3, Frostbite)` to
   `stage("mesh", 4, Frostbite)`. Raise it once per commit or branch, however many output changes the branch makes.
4. If your change adds a converter that no stage covers, add a stage: a new id (lower-case letters and digits in
   words joined by `.` or `-`, starting with a letter, never one used before), version `1`, the features it needs,
   and a comment saying what it writes and which commands run it. If you remove a converter, remove its stage;
   never rename one.
5. Run `cargo test -p xenolith`. The tests check that ids are unique and well formed and that `contract` reports the
   table.
6. Commit the change and the bump together. Name the bumped stages in the commit message, for example
   `stage bump: dbx.upgrade.bfbc1 1 -> 2`.

## Check it worked
Build the binary and run `xenolith contract`: `stage_versions` shows the new version. After the commit, a clean
build reports `"clean": true` with your commit in `build.git_rev`.

## If it goes wrong
- **Two branches bump the same stage.** When the second one merges, take the higher version and add one, so each
  output change gets its own version.
- **You bumped a stage that didn't need it.** Leave it. A spare bump costs consumers one re-conversion; lowering a
  version could match a cache entry made by different code.

## See also
- [The contract](../reference/cli.md#the-contract): the JSON keys consumers read.
