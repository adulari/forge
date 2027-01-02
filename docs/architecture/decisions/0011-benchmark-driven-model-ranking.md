# ADR-0011: Benchmark-driven model ranking

**Date:** 2026-06-18 (amended 2026-10-26: keyless mirror and bundled snapshot; 2027-01-02: index v5 and carried-over models)
**Status:** Accepted

## Context

The mesh ranks models for a task tier with `capability_score`, whose "quality" term comes
from `capability::quality_class` — a family-name heuristic (substring match: `opus`/`gpt-5`/
`sonnet`/`-70b` → quality 3, `mini`/`haiku`/`flash` → 1, etc.). This is coarse and brittle:

- It can't tell two "frontier" models apart (opus vs sonnet vs gpt-5.5 all collapse to quality 3;
  only the lightest-on-tie + version tiebreaks separate them).
- It has no notion of *actual* performance — a model is "good" because its name matches a pattern,
  not because it scores well. A new family name is unknown until the substring list is edited.
- It can't distinguish general reasoning from coding ability.

The mesh should rank on **real, trustworthy, dynamic performance data** so it makes an informed
choice, not a name-pattern guess.

## Decision

Add an optional **benchmark score layer** sourced from the **Artificial Analysis Data API**
(`https://artificialanalysis.ai/api/v2/language/models/free`, `x-api-key`, paged with `?page=N`;
the earlier `/api/v2/data/llms/models` was retired on 2026-11-04 and returns 410). Per model it
exposes `artificial_analysis_intelligence_index` (a composite, versioned index) and, until AA
stopped publishing it, `artificial_analysis_coding_index` (now always null: coding is then
estimated by `coding_curve` in `benchmarks.rs`: `82.57 * (1 - exp(-(x/23.45)^1.408))`, strictly increasing and fitted to the last feed that had real coding indices, leave-one-out error 4.4 points. A feed where some rows still have a real coding index keeps the neighbour-ratio estimate). It covers both
closed frontier and open models and is refreshed continuously.

- **Sources, in precedence order** (`crates/forge-cli/src/benchmarks.rs`):
  1. **Your own key** — `ARTIFICIALANALYSIS_API_KEY` or the `artificialanalysis` keyring entry
     (`forge auth artificialanalysis`). Fetched directly; cached with `source: own_key`.
  2. **The Forge mirror** (no key needed) — `https://forge.adulari.dev/data/benchmarks.json`, then
     `https://github.com/adulari/forge/releases/download/benchmarks-data/benchmarks.json`. A
     scheduled workflow (`.github/workflows/benchmarks-mirror.yml`, every 3 hours) fetches the feed
     with a repository secret, transforms it to Forge's own schema (`forge benchmarks
     --export-mirror`: coding indices Artificial Analysis has not published are estimated and
     flagged `coding_estimated`), adds the models the feed no longer rates (see "A new index
     version" below), validates it (non-empty, 0–100, rated models not down by more than half), and
     publishes it as an asset of the rolling `benchmarks-data` prerelease. The document carries the
     attribution block. Requests send `If-None-Match`; the TTL is 6 hours, and a catalog model with
     no rating triggers a refetch sooner, but never more than once an hour. 10 s timeout.
  3. **The bundled snapshot** — `crates/forge-cli/data/benchmarks-snapshot.json`, same schema,
     compiled in with `include_bytes!` and refreshed by the release checklist
     (`scripts/refresh-benchmarks-snapshot.sh`). Used offline or when the mirror is down; seeded
     into the cache so a failed fetch is not retried on every run.
  4. **The family-name heuristic**, when none of the above yields data.

  One cache file, `~/.local/share/forge/benchmarks.json` (schema 3), records the `source`, the index version, the
  mirror ETag, when the data was read from Artificial Analysis (`data_as_of`) and when we last asked
  (`checked_at`). Adding a key later replaces a mirror or snapshot cache on the next run. Best-effort
  and never blocks a turn on failure; `forge benchmarks --refresh` forces a fetch.
- **A new index version.** Intelligence Index v5 (2026-10-27) changed the scale and kept only
  current models: about 120 of the 704 published. The published document states
  `intelligence_index_version`, and a model the feed no longer rates is **carried over**
  (`crates/forge-cli/src/benchmarks/carry.rs`):
  - Its old score is converted through the models rated on both versions. They moved by very
    different amounts (v4 to v5.1: 46.3 to 27, but 48.1 to 47), so the conversion is their lower
    envelope, not a best fit: a carried model never ranks above a rated one it scored below before.
    The price is that carried models are rated low when a model above them dropped hard.
  - The row is marked `carried`, with `rated_at` and the original score in `prior`. Every publish
    converts from `prior` again, so a temporary dip in one rating does not last.
  - It is dropped 180 days after its last rating and then falls back to the name heuristic.
  - Publishing is refused when fewer than 10 models are rated on both versions, when the feed rates
    fewer than half the models it rated before (fewer than 56 right after a version change), or when
    the previous document cannot be read, since that is the only copy of the carried models.
  - Absolute bars in the mesh are chosen by the version of the data (`docs/features/mesh-routing.md`
    §6), because a bundled snapshot or an old cache can still be on the older scale.
- **Mapping:** Artificial Analysis slugs (e.g. `gpt-5-2`, `claude-4-5-sonnet`) → Forge
  `provider::model` ids via a normalizer (lowercase, drop provider prefix, collapse separators,
  extract family + version) plus a small alias map for the CLI bridges
  (`claude-cli::opus` → the AA Claude-Opus row). Match is by canonical key; unmatched models simply
  fall back.
- **Scoring:** `capability_score` gains an optional `&BenchmarkScores`. When a model has a score,
  the quality term is `index / 20` (so a ~60 index ≈ quality 3.0, on the same scale the old
  heuristic produced, so cost/conserve terms are unchanged). Complex uses the intelligence index;
  **code-heavy** complex/standard use the **coding index**; trivial keeps the speed-favouring blend.
  When a model has no score (or the layer is disabled / no key), it falls back to `quality_class` —
  so behaviour degrades gracefully and existing tests (no benchmark data) are unchanged.
- **Carrier:** `ModelCatalog` holds an optional `BenchmarkScores` (attached at discovery like the
  model list), so `route_score`/`ranked_rows` read it with no new threading through call sites.
- **Config:** `mesh.benchmark_ranking` (default `true`; `false` disables the layer and makes no
  request). `mesh.benchmark_mirror` (default `true`; or `FORGE_BENCHMARK_MIRROR=0`) stops the mirror
  fetch for privacy-minded users: ranking then uses your own key if set, else the bundled snapshot.
  With no data from any source it's a no-op (heuristic).
- **Attribution:** every surface that shows the scores (`forge benchmarks`, the `/mesh` overlay, the
  Models screen, the README, the published document itself) credits "Benchmark data: Artificial
  Analysis (artificialanalysis.ai)".

## Rationale

- Artificial Analysis is the one source that is **dynamic, programmatic (real API, not scraping),
  trustworthy (composite of standard benchmarks), and covers closed + open** in a single feed with
  a free tier — and it already separates a **coding index** from general intelligence, which the
  mesh needs (it routes code-heavy tasks differently).
- Keeping it an *optional layer over* the heuristic means zero regression risk: the mesh works
  exactly as before without a key, and gets sharper rankings with one.

## Alternatives considered

- **LMArena / Chatbot Arena Elo** (HF dataset): trustworthy human-preference signal, but coding is
  split across separate arenas, model-name mapping is messier, and it's a dataset to track rather
  than a clean per-model API. Good *secondary* signal; not the primary.
- **OpenRouter models API:** has pricing/context metadata but **no benchmark/performance scores** —
  doesn't answer "which is more capable".
- **Aider polyglot leaderboard:** excellent coding signal but coding-only and a smaller model set;
  subsumed by the AA coding index.
- **Publish only what the current index rates** (instead of carrying models over): simpler, and every
  score is a real one. But about 580 models fall to the name heuristic, which gives any
  `opus`/`gpt-5`/`sonnet` the equivalent of an index of 60, above almost everything measured on v5.
  Setting `MAX_AGE_SECS` in `carry.rs` to 0 selects it.
- **HF Open LLM Leaderboard:** open models only — misses the closed frontier the mesh routes to.
- **Keep the family heuristic:** rejected — it's the problem being solved.

## Consequences

**Positive:** rankings reflect measured performance; new models are ranked the moment AA lists them
(no code edit); coding tasks rank on coding ability.
**Negative:** the mirror is a service the maintainers run (mitigated by the bundled snapshot and
the heuristic); the published copy is at best ~9 hours behind Artificial Analysis (3 h publish +
6 h client TTL), and longer when the feed's rate limit refuses the fetch; an external dependency (mitigated by caching + heuristic fallback); slug→id mapping needs maintenance for odd names (mitigated by `forge benchmarks`
to inspect coverage).
**Neutral:** the heuristic `quality_class` stays as the fallback, not removed.
</content>
