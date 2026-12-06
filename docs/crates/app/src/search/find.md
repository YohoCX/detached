---
checked: 2026-12-07
covers:
  - crates/app/src/search/find.rs
  - crates/kernel/src/calls/history.rs
  - crates/core/src/search/find.rs
---
# crates/app/src/search/find.rs

## Purpose

Find in Files (`find.inFiles`) streams matches from the current repository or every repository of
the active session, on the workspace's own kernel.

## Public API

- `find.inFiles` opens the panel; Enter or a click opens the selected match at its line.
- `Scope::find(cx, repos, rev, query, on_batch)` streams `FindMatch` batches from the serving kernel.
- `core::search::find` runs the search with case, whole-word, regex and comma-separated glob options.

## Flow

1. The panel builds an ask from the query, the workspace scope, its repos and, for one repo, that
   repo's tree ref.
2. Text edits wait 150 ms (`DEBOUNCE`); a change of scope, repos or ref starts a new query at once.
3. The kernel streams matches; the panel groups them by checkout and path and ends with the
   count, the cap notice or the query error.
4. Choosing a match passes its path, revision and line to file navigation in the same workspace.

## Gotchas

- A single repo is searched at its selected tree ref; several repos at their working trees.
- Results stop at 10,000 matches (`CAP`), and lines over 1000 bytes are cut (`MAX_LINE`).
- Closing the panel or replacing the query drops its cancel handle, which stops the old search.
- An open panel keeps focus when a file tab finishes loading.

## Tests

- `crates/app/tests/search.rs`: the `find_in_files_*`, `find_at_a_ref_*` and `find_options_*`
  tests (grouping, replacement, ref search, options, cap), and `loopback_search_opens_the_host_file_and_match_line`.
- Unit tests in `crates/core/src/search/find.rs` and `crates/app/src/search/find.rs` (highlighting).
- Run: `make ui-test t=search`.
