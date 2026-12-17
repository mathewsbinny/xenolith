---
title: Bump a stage version
type: how-to
audience: developer
status: current
owner: app
last-reviewed: 2026-12-17
---
# Bump a stage version

Use this page when you change converter code: any file a stage or check in `apps/xenolith/src/stages.rs` claims.
Installers skip conversions whose stage versions they have already seen, so a change that alters output without a
bump leaves old, wrong output in their caches. You end with either the stage's version raised, or a recorded
`no-output-change` line, in the same commit as the change. Background:
[architecture, stage versions](../explanation/architecture.md#stage-versions).

## Before you start
- Know which code your change touches and which commands run it.
- Open `apps/xenolith/src/stages.rs`. The comment above each entry of `STAGES` says what the stage writes and which
  commands run it; its `sources` say which files are its own. Validators are in `CHECKS`, versioned the same way.

## Steps
1. Run `cargo test -p xenolith --test stage_sources --test stage_goldens`. The source tripwire names every stage or
   check whose files your change touched, for example `stage terrain: its sources changed but its version is still 1`.
   The golden ratchet names every stage whose fixture output changed.
2. Decide, for each stage named, whether its output changes. Port a bundle that goes through your code before and
   after your change and compare the files byte for byte. A refactor, a speed-up, a new warning, a new diagnostic
   command or a comment changes nothing. A stage the golden ratchet named does change.
   - Code shared by several stages, such as the FbRB writer (`fbrb.container`) or the DBX parser, is in each of their
     `sources`; decide for each.
3. For each stage whose output changes, raise its version by one in `STAGES`, for example
   `stage("mesh", 3, Frostbite, ...)` to `stage("mesh", 4, Frostbite, ...)`. Raise it once per commit or branch,
   however many output changes the branch makes. A changed validator raises its `CHECKS` version the same way.
4. Record the new state:

   ```text
   XENOLITH_UPDATE_STAGE_LOCK=1 XENOLITH_UPDATE_GOLDENS=1 cargo test -p xenolith --test stage_sources --test stage_goldens
   ```

   - In `tests/data/stage_sources.lock`, a bumped stage gets its new version and hash and loses its old
     `no-output-change` lines.
   - A stage whose files changed under the same version gets a line
     `no-output-change: <id> v<version> <first 12 hex of its new sources hash>`. That line is your statement that the
     change alters no output; the merge train reviews it in the diff.
   - In `tests/data/stage_goldens.json`, new fixture hashes are accepted only for stages whose version went up. If a
     stage's output changed and you did not bump it, the update refuses: go back to step 3.
5. If your change adds a converter that no stage covers, add a stage: a new id (lower-case letters and digits in
   words joined by `.` or `-`, starting with a letter, never one used before), version `1`, the features it needs,
   its `sources`, and a comment saying what it writes and which commands run it. Add a fixture for it in
   `tests/stage_goldens.rs`, or a `NO_FIXTURE` line saying why there is none. If you remove a converter, remove its
   stage; never rename one.
6. A new source file must be claimed: add it to the `sources` of the stages it serves, or to `UNSTAGED` in
   `stages.rs` with the reason (GUI, BF1943 until round ISK-5, ...). The tripwire fails on a file that is neither,
   and on one that is both.
7. Run `cargo test -p xenolith` again: it passes with the lock and goldens recorded.
8. Commit the change, the bump and the two data files together. Name the bumped stages in the commit message, for
   example `stage bump: dbx.upgrade.bfbc1 1 -> 2`, or say `no output change: terrain`.

## Check it worked
- `cargo test -p xenolith` passes without the `XENOLITH_UPDATE_*` variables.
- Build the binary and run `xenolith contract`: `stage_versions` shows the new version. After the commit, a clean
  build reports `"clean": true` with your commit in `build.git_rev`.

## If it goes wrong
- **Two branches bump the same stage.** When the second one merges, take the higher version and add one, so each
  output change gets its own version. Then run step 4 again: the lock and goldens files take one side's hashes, and
  the update records the merged state.
- **Two branches record `no-output-change` for the same stage.** Keep both lines when merging the lock, then run
  step 4: it replaces the stage's hash with the merged files' hash and adds one line for the merge.
- **You bumped a stage that didn't need it.** Leave it. A spare bump costs consumers one re-conversion; lowering a
  version could match a cache entry made by different code, and the tests refuse it.
- **A fixture is not deterministic** (`fixture ... is not deterministic`). Find the cause (a `HashMap` iteration
  order, a timestamp, a thread race) and fix it. Until then set the stage's `early_cutoff` to `false`, so `contract`
  lists it in `stage_no_early_cutoff`.
- **Only comments changed.** Doc comments (`///`, `//!`) and `#[cfg(test)]` modules are not hashed, so they never
  trip the wire. Plain `//` comments are hashed: record them as `no-output-change`.

## See also
- [The contract](../reference/cli.md#the-contract): the JSON keys consumers read.
