---
checked: 2026-12-09
covers:
  - crates/app/src/history
  - crates/kernel/src/calls/history.rs
---
# crates/app/src/history

## Purpose

The Log panel: a repository's commits with their graph, filters and the details of selected
commits. The merge request page reuses the commit details view.

## Public API

- `CommitDetails::new(repo, shas, cx)` loads a selection given newest first.
- `CommitDetails::worktree(repo, sha, cx)` compares a commit with the checkout's working tree.
- `history::open_commit(repo, sha, window, cx)` opens a repo's Log tab with the commit selected.
- `vcs.fileHistory` opens the Log filtered to the current file, even with the Log closed.
- `vcs.lineHistory` opens the file editor’s selected lines in the Log.

## Flow

1. The Log captures its repository and workspace scope and streams a named log query in batches,
   keeping the old rows on a reload of the same repo until the first batch arrives.
2. A selection loads its file changes through one scoped `commit_details` call, ranging from the
   oldest commit's first parent to the newest. Selecting a file opens its diff in the same workspace.
3. Commit Quick Look lists changed files with the same diff renderer; Open in tab selects the
   peeked commit in a Log tab.
4. Open in Browser resolves the commit URL (`commit_url`) on the repo's machine and opens it on the
   client. New Branch… uses the named branch write, with optional checkout in the same request.
5. Compare Selected Revisions uses the two selected commits as exact diff endpoints. The existing
   selection view still includes the change introduced by the earliest selected commit.
6. Line history uses `git log -L` on the commit the editor is showing. A working-tree editor uses
   HEAD and verifies the displayed content matches that commit before querying.

## Gotchas

- Filters are kept per workspace scope. A repo change resets refs and path but keeps the text filter.
- Replacing a log query drops its cancel handle.
- A root commit compares against Git's empty tree (`EMPTY_TREE`).

## Tests

- `crates/app/tests/history.rs`: filters, streaming, graph, selected lines, exact revision
  comparisons, selection and details, diff links,
  Open in tab, branch actions, and a loopback host (details, diff link, browser URL).
- `crates/app/tests/popups.rs` switches files in the commit peek.
- Run: `make ui-test t=history`.
