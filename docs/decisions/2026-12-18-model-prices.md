# Built-in model prices

2026-12-18, decided with the owner.

- **Built-in price table shipped with each release:** `detached_core::usage::BUILTIN_PRICES` carries a `const` table of official USD per 1M token rates (input, output, cache read, cache write, and long-context tiers where applicable) dated `2026-12-18`. Users do not know internal provider model IDs, so cost estimates work out of the box when a provider does not report a dollar cost.
- **Model matching:** Lookup matches exact IDs, CLI aliases (`opus`, `sonnet`, `haiku`, `fable`, `mythos`), `[1m]` context tags, dated IDs (`-YYYYMMDD`, `-YYYY-MM-DD`), and effort suffixes (`-high`, `-low`, `-medium`, `-xhigh`). `<synthetic>` and unknown IDs (such as `codex-auto-review`) stay unpriced and are listed as unpriced.
- **Precedence and tiers:** Provider-reported cost always wins when present on a turn. Otherwise, a user override wins over the built-in price, and estimated totals remain labeled as estimates in the Usage report. Long-context tiers apply per request on total prompt tokens (`input + cache read + cache write`); turn-level records sum across requests and use the base tier.
- **Settings › Usage & pricing:** Lists models seen in usage with their built-in or overridden rates ("as of 2026-12-18"), per-row inline `Override` and `Reset to built-in`, and picks override targets from seen models via a select rather than a free-text model-id field.

Rejected: leaving model prices empty by default (forces users to guess internal model IDs); fetching a remote price list at runtime for now.
