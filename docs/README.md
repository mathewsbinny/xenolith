---
title: xenolith documentation
type: readme
audience: developer
status: current
owner: docs
last-reviewed: 2026-12-17
---
# xenolith documentation

This is the home of xenolith's documentation. New to the project? Start with the tutorial.

## Tutorials
| Page | What |
|---|---|
| [Get started](tutorials/getting-started.md) | build the workspace, run the tests and the binary, and use a crate from your own program |

## How-to guides
| Page | What |
|---|---|
| [Add an engine or a middleware crate](how-to/add-an-engine.md) | where new code goes, and how to register and test a new crate |
| [Run the real-data tests](how-to/run-the-real-data-tests.md) | check a shader or bundle change against your own game files |
| [Bump a stage version](how-to/bump-a-stage-version.md) | when a change alters what a converter writes, so installers re-convert |
| [Clear Project OPFOR's install markers](how-to/clear-project-opfor-install-markers.md) | the replacement for Project OPFOR's `migrate.py`, when an install refuses a file with old markers |

## Reference
| Page | What |
|---|---|
| [Crates](reference/crates.md) | every crate: folder, licence, features, dependencies and modules |
| [Command line](reference/cli.md) | every `xenolith` subcommand |
| [Console Onslaught stages](reference/onslaught-stages.md) | the restored 14-stage console Onslaught port: inputs, outputs, DICE ground truth per stage |

## Explanation
| Page | What |
|---|---|
| [Architecture](explanation/architecture.md) | the layers, the rules between them, and the licence split |
| [Engine and middleware survey](explanation/engine-and-middleware-survey.md) | draft: other engines and middleware the layers could take |

## Decisions
| Page | What |
|---|---|
| [Decision records](decisions/README.md) | the index of decision records |

## Records
| File | What |
|---|---|
| [BENCHMARKS.md](../BENCHMARKS.md) | measurements and proofs, appended per change; never rewritten |

## Conventions
- Pages follow the shared documentation standard of xenolith's sister repositories: four page types (tutorial,
  how-to, reference, explanation) plus decision records, each page with front matter. How to write one is in
  [CONTRIBUTING.md](../CONTRIBUTING.md#documentation).
- Links to the sister repositories use `https://github.com/<owner>/<repository>`, where `<owner>` is the GitHub
  account that hosts xenolith.
