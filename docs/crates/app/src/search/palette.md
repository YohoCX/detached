---
covers:
  - crates/app/src/search/palette.rs
  - crates/app/src/dock/panes.rs
  - crates/core/src/forge/mod.rs
---
# Session switcher

## Purpose

The session switcher opens waiting entries, sessions and tabs from a single search field.

## Public API

- `session.switch` opens or closes the palette.
- `dock::recent_tabs(cx)` lists visited chat and terminal tabs in the current workspace, newest first.
- `api::sessions_for_mr(state, sets, number, op_id)` returns the IDs of worksets that match the MR.

## Flow

1. Tab selection and pane focus record a visit in the dock
   (`crates/app/src/dock/panes.rs:93`).
2. With an empty query, the palette lists the global waiting queue, then visited chat and terminal
   tabs across live sessions in the current workspace. The first six waiting or recent rows have
   numbered shortcuts that apply while the query is empty.
3. With a query like `!123` or `#123`, the palette reads the MR once per member repository and
   matches its source project and branch to the checkout's Git push or upstream branch
   (`crates/core/src/forge/mod.rs:218`). A match can open a live session or resume an archived one.
4. An unmatched query offers to open New Session with the query in its name field.
5. An empty mission is reachable through its chat tab. A visited tab appears once in the
   empty-query list and remains searchable by its title.

## Gotchas

- Recency is scoped to open tabs and resets on relaunch.
- A chat with a pending ask appears as a waiting entry. MR numbers are scoped to each repository's forge project.

## Tests

- `crates/app/tests/sessions.rs` covers waiting precedence, a numbered jump to a waiting chat,
  both MR prefixes and the prefilled session form.
- `crates/app/tests/terminal.rs` covers recent chat and terminal order and a numbered jump.
- `crates/app/tests/shell_overview.rs` covers empty mission recency and reopening by title.
- `crates/core/src/forge/tests.rs` covers matching the source branch and fork.
