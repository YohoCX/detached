---
covers:
  - crates/app/src/search/palette.rs
  - crates/app/src/dock/panes.rs
  - crates/core/src/forge/mod.rs
---
# Search palettes

## Purpose

Quick Open and Search Everywhere find files in the active session. The session switcher opens
waiting entries, sessions and tabs.

## Public API

- `session.switch` opens or closes the palette.
- `file.goto` opens Quick Open. `search.everywhere` also searches branch names and actions.
- `dock::recent_tabs(cx)` lists visited chat and terminal tabs in the current workspace, newest first.
- `Scope::sessions_for_mr(cx, number)` returns the IDs of worksets that match the MR.

## Flow

1. Quick Open ranks paths on the selected workspace's kernel. Search Everywhere also loads
   branch names from that kernel. The selected file opens within the current workspace.
2. Tab selection and pane focus record a visit in the dock
   (`crates/app/src/dock/panes.rs:93`).
3. With an empty session query, the palette lists the global waiting queue, then visited chat and terminal
   tabs across live sessions in the current workspace, each with its session's name. The first six
   waiting or recent rows have numbered shortcuts that apply while the query is empty.
4. With a query like `!123` or `#123`, the selected kernel reads the MR once per member repository and
   matches its source project and branch to the checkout's Git push or upstream branch
   (`crates/core/src/forge/mod.rs:219`). A match can open a live session or resume an archived one.
5. An unmatched session query offers to open New Session with the query in its name field.
6. Sessions include missions without repos, which are also reachable through their chat tab. A
   visited tab appears once in the empty-query list and remains searchable by its title.

## Gotchas

- Recency is scoped to open tabs and resets on relaunch.
- Switching scopes drops pending reads and file and branch results from the previous workspace.
- A chat with a pending ask appears as a waiting entry. MR numbers are scoped to each repository's forge project.

## Tests

- `crates/app/tests/sessions.rs` covers waiting precedence, a numbered jump to a waiting chat,
  both MR prefixes and the prefilled session form.
- `crates/app/tests/terminal.rs` covers recent chat and terminal order and a numbered jump.
- `crates/app/tests/shell_overview.rs` covers empty mission recency and reopening by title.
- `crates/core/src/forge/tests.rs` covers matching the source branch and fork.
- `crates/app/tests/search.rs` covers Quick Open and selecting a result from a loopback host.
