# crates/app/src/history

## Purpose

The Log shows repository history and the changes associated with selected commits. The same
commit details view is used on the merge request page.

## Public API

- `CommitDetails::new(repo, shas, cx)` loads a selection ordered newest first.
- `CommitDetails::worktree(repo, sha, cx)` compares a commit with the checkout's working tree.
- `vcs.fileHistory` opens Log filtered by the file in the current workspace.

## Flow

1. The Log captures its repository and workspace scope and starts a named log query. It keeps
   the previous rows during a reload of the same repository until the first batch arrives.
2. Selection loads the oldest commit and the file changes through one scoped call. The range
   spans its first parent through the newest selected commit. Selecting a file opens a diff in
   the same workspace. Commit Quick Look lists the changed files and shows the selected file with
   the same diff renderer. **Open in tab** selects the peeked commit in a repository Log tab.
3. Open in Browser resolves the commit URL on the repository's machine and opens it on the
   client. New Branch uses the named branch write, with optional checkout in the same request.

## Gotchas

- Log filters are keyed by workspace scope. Replacing a query drops its cancellation handle.
- A root commit uses Git's empty tree as its first parent for the comparison.

## Tests

`crates/app/tests/history.rs` covers local filters, selection, details, diff links, opening a
peeked commit in Log and branch actions. Its loopback test checks host details, a diff link, a
browser URL and host-only checkout. `crates/app/tests/popups.rs` switches files in the commit peek.
