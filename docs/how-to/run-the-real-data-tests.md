---
title: Run the real-data tests
type: how-to
audience: developer
status: current
owner: shaders
last-reviewed: 2026-12-11
---
# Run the real-data tests

Use this page when you change the shader translator or the bundle readers and want to check the change against real
game files, which CI never sees. You get a pass or a precise list of what got worse, or better, against the
committed baselines.

## Before you start
- A built checkout (see [get started](../tutorials/getting-started.md)).
- Your own copies of the game files each test reads, listed in the table below. No test downloads or ships game data.
- Release builds: the shader tests take minutes in a debug build.

The real-data tests are ordinary `cargo test` tests marked `#[ignore]`, so `cargo test` and CI skip them.

| Test | Crate | What it reads |
|---|---|---|
| `bf1943_wake_island_s_donor_ratchet` | `x360-frostbite-shaders` (`tests/shader_ratchet.rs`) | BF1943's Xbox 360 `wake_island_s` level, its PC port, and BFBC2's PC `mp_common` and `startup` bundles |
| `onslaught_ons_mp_002_ratchet` | `x360-frostbite-shaders` (`tests/shader_ratchet.rs`) | BFBC2's Xbox 360 Onslaught level `ons_mp_002`, its PC port, and BFBC2's PC `mp_002` and `mp_common` |
| `bundles_and_partitions_round_trip` | `frostbite-core` (`tests/bundle_roundtrip.rs`) | every `.fbrb` bundle under the folders you name, else the retail BFBC2's `menu` and `mp_005` bundles |

The shader tests compare their counts with the baselines in
`engines/frostbite-shaders/tests/data/shader_ratchet.json`. The baselines only move one way: a count that gets worse
fails the test, and a count that gets better also fails until you record it. That way an improvement can't be lost
later without someone noticing.

## Steps
1. Point the BF1943 test at your files. Each variable has a default for the maintainers' machine; set all three:

   ```powershell
   $env:BF1943_XENON_LEVELS = '<bf1943-xbox>\dist\xenon\levels'
   $env:BF1943_PC_LEVELS = '<bfo-install>\modules\bf1943\levels'
   $env:BFO_ENGINE = '<bfo-install>\engine\Dist\win32'
   ```

   `<bf1943-xbox>` is your extracted BF1943 Xbox 360 copy; `<bfo-install>` is a Battlefield OPFOR install with
   BF1943 ported. The Onslaught test has no variables: its paths are fixed in `tests/shader_ratchet.rs`. Edit them
   locally if your files are elsewhere, and don't commit that edit.
2. Run the shader tests:

   ```powershell
   cargo test --release --locked -p x360-frostbite-shaders --test shader_ratchet -- --ignored
   ```

   A pass prints `test result: ok`. A failure names the level, the Direct3D version and each count that changed.
3. To also hold the wall-clock time to its recorded ceiling, set `XENOLITH_CHECK_PERF` and run step 2 again:

   ```powershell
   $env:XENOLITH_CHECK_PERF = '1'
   ```

4. To run the bundle round trip, name the folders to read, separated by `;`, and run its test:

   ```powershell
   $env:FROSTBITE_ROUNDTRIP_DIRS = '<folder-1>;<folder-2>'
   cargo test --release --locked -p frostbite-core --test bundle_roundtrip -- --ignored --nocapture
   ```

   It reads every bundle and every binary DBX partition in it, writes each one back, and compares. It prints one
   `RESULT` line per folder and fails if any bundle or partition does not come back the same.

   Without `FROSTBITE_ROUNDTRIP_DIRS` it reads the retail BFBC2 install's `Dist\win32\menu` and
   `Dist\win32\levels\mp_005` (`BFBC2_RETAIL`, else `<system drive>\Games\Battlefield Bad Company 2`). The BFBC2
   Tool Suite's game tier (`bc2tools test game`) runs it that way from a xenolith checkout beside the suite. With no
   folder to read it prints `game tier: SKIPPED: <why>` and passes; set `XENOLITH_GAME_TIER_STRICT=1` to make that
   a failure.

## Record an improvement
When a test fails with "IMPROVED", your change made more shaders translate, or fewer use donor samplers. Lock in
the new bar:

```powershell
$env:XENOLITH_UPDATE_GOLDENS = '1'
cargo test --release --locked -p x360-frostbite-shaders --test shader_ratchet -- --ignored
Remove-Item Env:XENOLITH_UPDATE_GOLDENS
```

The test rewrites `tests/data/shader_ratchet.json`. Commit that file with your change. With `XENOLITH_CHECK_PERF`
also set, a run at least 25% under the time ceiling lowers the ceiling too.

`XENOLITH_UPDATE_GOLDENS` refuses to record a regression. Only `XENOLITH_ALLOW_REGRESSION=1` lets a worse count
through. Use it only when a regression is intended and agreed, and say why in the commit message.

## Check that it worked
Run step 2 again without the variables from "Record an improvement". It passes, and `git diff` shows only the
baseline change you meant to make.

## If something goes wrong
| Symptom | Cause | Fix |
|---|---|---|
| `missing <path>` | a game file is not where the test looks | set the variables in step 1, or fix the local paths |
| `game tier: SKIPPED: FROSTBITE_ROUNDTRIP_DIRS and BFBC2_RETAIL are unset ...` | no folder named and no retail BFBC2 install in the default folder | set `FROSTBITE_ROUNDTRIP_DIRS`, or `BFBC2_RETAIL` to your BFBC2 install |
| `Shader ratchet REGRESSION` | the change translates fewer shaders, uses more donor samplers, or breaks an entry that worked | fix the change; the message lists every entry that got worse |
| `Shader ratchet IMPROVED` | the change is better than the baseline | follow "Record an improvement" |

## See also
- [Architecture](../explanation/architecture.md): where the shader translator sits.
- [CONTRIBUTING.md](../../CONTRIBUTING.md): the checks CI runs.
