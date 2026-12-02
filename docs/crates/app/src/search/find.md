---
checked: 2026-12-02
---
# crates/app/src/search/find.rs

## Purpose

Find in Files streams matches in the selected repository or across the active session.

## Public API

- `find.inFiles` opens the search panel. Enter or a click opens the selected match at its line.

## Flow

1. The panel captures the workspace, repositories and optional tree revision. Text edits are
   debounced. A change of scope or search target replaces the query immediately.
2. The selected kernel streams matches. The client groups them by checkout and path, then
   shows the final count or the query error.
3. On selection, the panel passes the match's path, revision and line to file navigation
   within the same workspace.

## Gotchas

- A single repository follows its selected tree revision. Across repositories, the search
  uses their working trees.
- Closing the panel or replacing the query drops its cancellation handle.
- An open Find in Files panel keeps focus when a file tab finishes loading.

## Tests

`crates/app/tests/search.rs` covers replacing an active search, match navigation and the line
and revision passed to file navigation over loopback.
