# Where each kind of doc lives

2026-11-12, the owner ([docs by a mechanism](2026-11-12-docs-mechanism.md)); plans moved to `docs/plans/`
on 2026-12-07.

| Kind | Place | Shape |
| --- | --- | --- |
| Index | `docs/INDEX.md` | `- <path> — <covers> — read when <trigger>.` |
| Module doc | `docs/crates/<source path>.md` | Purpose, Public API, Flow, Gotchas, Tests; at most 150 lines |
| Plan | `docs/plans/<NAME>.md` | a dated status line, steps with Done when |
| Decision | `docs/decisions/YYYY-MM-DD-<topic>.md` | what, why, what was rejected |
| Contract, backlog, tech debt | `docs/KEYMAP.md`, `docs/BACKLOG.md`, `docs/TECHDEBT.md` | tables |

- Module docs and plans list the source paths they describe in `covers:` front matter; a doc is
  possibly stale when those paths have newer commits.
- A finished plan is deleted: its lasting decisions go to `docs/decisions/`, what is left to
  `docs/BACKLOG.md`. Git keeps the text.
- Agents write docs; the host routes, flags staleness and asks, and never edits one.

Rejected: plans kept at the root after they ship, where they read as current and drift from the
code.
