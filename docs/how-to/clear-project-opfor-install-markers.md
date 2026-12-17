---
title: Clear Project OPFOR's install markers
type: how-to
audience: developer
status: current
owner: ledger
last-reviewed: 2026-12-16
---
# Clear Project OPFOR's install markers

Use this page when an install refuses a game file because it "has install markers from before the install ledger".
Project OPFOR, the retired Python project that came before battlefield-opfor, left those markers beside the game
files it changed. Its `migrate.py` moved them into the install ledger; it is not maintained any more and nothing in
xenolith replaces it, so you clear the markers yourself. You end with the game files as they were before Project
OPFOR, and the install that refused can run.

## Before you start
- Close the game and every tool that installs into it.
- The refusal names the game file and its markers, for example
  `levels/mp_005/pathdata.hpd has install markers from before the install ledger (pathdata.hpd.opfor-orig)`.

The markers are files next to the game file, named `<file>.opfor-...`:

| Marker | Meaning |
|---|---|
| `<file>.opfor-orig`, `<file>.opfor-<stage>-orig` | the game file as it was before Project OPFOR changed it |
| `<file>.opfor-new`, `<file>.opfor-<stage>-new` | there was no such game file before Project OPFOR wrote it |
| `<file>.opfor-<stage>-applied`, `-prev`, `-prevlast`, `<file>.opfor-last` | Project OPFOR's own records; no game data |

`<file>.opfor-stings` and `<file>.opfor-tips` are not install markers; leave them.

## Steps
1. If you still have a Project OPFOR checkout, run its migration from that checkout and stop here; it moves the
   markers into the ledger and keeps Project OPFOR's install:

   ```powershell
   python src\tools\opforcore\migrate.py --apply
   ```

2. Otherwise, for each game file the refusal names:
   - with one `-orig` marker: copy that marker over the game file;
   - with a `-new` marker and no `-orig` marker: delete the game file;
   - with markers of more than one stage: repair the game with its launcher (Steam or the EA app) instead, which
     puts back every original file.
3. Delete the game file's other `<file>.opfor-...` markers from the table.
4. Run the install that refused again.

## Check that it worked
The install runs past the file without the refusal, and no `<file>.opfor-...` marker from the table is left beside
it.

## If something goes wrong
| Symptom | Cause | Fix |
|---|---|---|
| the same refusal names another file | Project OPFOR changed several files | repeat step 2 for each file |
| the game no longer starts | an original was not put back | repair the game with its launcher |
