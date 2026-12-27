---
checked: 2026-12-07
covers:
  - crates/app/src/search/palette.rs
  - crates/app/src/dock/mod.rs
  - crates/app/src/dock/panes.rs
  - crates/core/src/forge/mod.rs
---
# Search palettes

## Purpose

One palette view serves Go to file, Search everywhere, Find action, the VCS popup, Recent files
and the session switcher, each a `Mode` of the `Search` global.

## Public API

- Actions `file.goto`, `search.everywhere`, `action.find`, `vcs.popup`, `file.recent` and
  `session.switch` each open (or toggle) their mode.
- `dock::recent_tabs(cx)` lists visited chat and terminal tabs of the current workspace's live
  sessions, newest first.
- `Scope::sessions_for_mr(cx, number)` returns the ids of visible or archived worksets on that MR.

## Flow

1. Go to file ranks paths on the selected workspace's kernel; Search everywhere adds missions,
   repositories, pages and pages of Settings by name, branch names from that kernel, then actions. A chosen file opens in the current workspace.
2. Selecting a tab or focusing a pane records a visit (`dock::visit`, called from `panes.rs`).
3. With an empty query the session switcher lists the global waiting queue, then recent chat and
   terminal tabs, each with its session's name. The first six rows jump on `secondary-1`..`6`.
4. `!123` or `#123` makes the kernel read the MR once per member repo and match its source
   project and branch to the checkout's push or upstream branch (`core::forge::sessions_for_mr`).
   A match opens a live session or resumes an archived one.
5. An unmatched query offers New Session “<query>”, opening the form with that name.
6. Missions without repos are listed too; a visited tab appears once in the empty list and stays
   searchable by title.

## Gotchas

- Recency counts only open, unarchived tabs and resets on relaunch.
- Switching scopes drops pending reads and the previous workspace's file and branch results.
- A chat with a pending ask is a waiting entry. MR numbers are per repo's forge project.

## Tests

- `crates/app/tests/person/search.rs`: files, everything in one place, missions, commands, git.
- `crates/app/tests/person/missions.rs`: `every_mission_keeps_its_own_tabs` (the switcher finds a
  mission by its request and offers a new one).
- `crates/core/src/forge/tests.rs`: source branch and fork matching.
- Run: `cargo test --workspace --test person -- search::`.
