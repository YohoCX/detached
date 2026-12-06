# Project docs written and read by a mechanism, not by habit

2026-11-12, the owner ("a good way to document properly and to read docs properly"); plans moved
to `docs/plans/` on 2026-12-07.

| Kind | Place | Shape |
| --- | --- | --- |
| Index | `docs/INDEX.md` | `- <path> — <covers> — read when <trigger>.` |
| Module doc | `docs/crates/<source path>.md` | Purpose, Public API, Flow, Gotchas, Tests; at most 150 lines |
| Plan | `docs/plans/<NAME>.md` | a dated status line, steps with Done when |
| Decision | `docs/decisions/YYYY-MM-DD-<topic>.md` | what, why, what was rejected |
| Contract, backlog, tech debt | `docs/KEYMAP.md`, `docs/BACKLOG.md`, `docs/TECHDEBT.md` | tables |

- Module docs and plans list the source paths they cover in `covers:` front matter; a doc is
  possibly stale when those paths have newer commits, and the Docs page says so
  ([2026-12-03-stale-docs-off-needs-you.md](2026-12-03-stale-docs-off-needs-you.md)).
- Agents read docs through the read tool's `docs(query)`, which routes by the index and returns
  one section. A turn that changed covered code says which doc may need an update.
- Agents write docs; the host routes, flags staleness and asks, and never edits one.
- A finished plan is deleted: its lasting decisions go to `docs/decisions/`, what is left to
  `docs/BACKLOG.md`. Git keeps the text.
- Why: decisions got lost in chat transcripts; the ACP decision of 2026-11-09 was found only by
  searching old sessions.

Rejected: docs as free text that agents read in full; the client writing docs by itself; plans
kept at the root after they ship, where they read as current and drift from the code.
