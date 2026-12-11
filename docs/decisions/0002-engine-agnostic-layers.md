---
title: 0002. Lower layers stay engine-agnostic, and product choices stay out of xenolith
type: decision
audience: developer
status: accepted
owner: workspace
last-reviewed: 2026-12-11
decided: 2026-11-29
---
# 0002. Lower layers stay engine-agnostic, and product choices stay out of xenolith

## Context
xenolith began as the console-to-PC conversion code of the bfbc2-tool-suite. It was moved into its own repository
so that battlefield-opfor (bfo), the suite and future engine work could share one copy. Code that is shared that
widely drifts towards its biggest user: a texture function learns one engine's header, or a mod's install recipe
lands next to the format readers. Either makes the crate useless for the next engine and ties every user to one
product's choices. On 2026-11-29 the user ruled that xenolith stays a reusable toolkit.

## Decision
- The crates are layered: `platform/`, `middleware/`, `engines/`, `ports/`, `apps/`. A crate depends only on lower
  layers.
- `platform/` and `middleware/` crates know no engine. Engine facts reach them as parameters: a `SurfaceDesc`, a
  Havok class table.
- xenolith holds formats, converters and the per-game conversion pipelines. A product's own choices stay in that
  product: which content it installs, its install recipes, its settings and its fixes to how a game plays. For bfo,
  those live in battlefield-opfor.

## Consequences
- A new engine reuses the platform and middleware crates unchanged (see
  [add an engine](../how-to/add-an-engine.md)).
- Code that two engines need moves down a layer, for example EA's audio banks from `x360-frostbite` to a
  `middleware/` crate once a second EA engine needs them.
- Users depend on xenolith by tag and never patch it for one product. A bfo-only need is met in bfo.
- Reviews check the layer rule: a new dependency edge must point down.

## Alternatives considered
- One crate per game, with shared code copied: rejected. Copies drift; the suite and xenolith already had two
  shader translators that disagreed before they were merged.
- Keep the conversion code inside bfo: rejected. The suite and other engines could not use it without depending on
  the product.
