---
covers:
  - crates/core/src/sessions/acceptance.rs
  - crates/core/src/sessions/acceptance/draft.rs
  - crates/kernel/src/workset/acceptance.rs
  - crates/app/src/shell/review.rs
---
# core::sessions::acceptance

## Purpose

Review shows each member repository's pinned base, checked-out commit, check result and local
merge readiness. It can merge the reviewed commits locally or push the session branches and
open their merge requests.

## Public API

- `review(core, set)` returns one `Row` for each member, including unavailable members.
- `Row::selection()` captures the reviewed `Commit`, base and local `Merge` preview.
- `apply(core, job, selection, action)` revalidates a selection and returns its `Outcome`.
  `Action` selects a check, fast-forward, rebase and accept, or publish.
- Kernel `preview` loads scoped rows through `Scope::preview_acceptance` and refreshes on status
  updates and while Review is open. `Scope::accept_session` runs a cancellable batch.
  Kernel `run` exposes its state and results by workspace and session.
- `draft::generate` returns a message tied to a `Staged` pair of HEAD and index tree OIDs.
  `Scope::draft_commit_message` starts the job and `Scope::cancel_commit_draft` stops the
  matching job by checkout and operation ID.

## Flow

1. Open Review from the rail or from a mission peek. Select a session to see its members. Each
   row counts commits ahead of the saved base SHA and resolves the target branch by its saved base label.
   A session needs at least one commit ahead of a pinned base before it can show as ready or count
   in the rail's Review badge.
2. Local acceptance requires a passing result for the current commit when the repo has a
   configured `check`. Run it from the row or from the conductor. Both use the same trust rules
   and log store.
3. Accept & merge uses the eligible rows. One repo merges immediately, and several require
   confirmation. Core verifies the approved source, base and target and fast-forwards each
   local target, with hooks off. A target that already contains the source is shown as merged.
   **Rebase & accept** asks for confirmation when the branches diverge. It replays the session
   commits in a temporary worktree, revalidates the reviewed heads and updates the session branch.
   With a configured check, run it on the rewritten commit and use **Accept & merge** to finish.
   Without a check, the same operation fast-forwards the target.
4. Push & MR set confirms the selected branches and destinations. It pushes the approved SHAs
   with explicit refspecs and opens one MR per successful push through `api::create_mr`.
   An existing open MR for the same branch and target is reused.
5. The serving kernel retains results per repository and mirrors them with the running state.
   The Activity operation belongs to that workspace and cancels on the serving kernel.
   If a push succeeds and the MR fails, Review reports both outcomes. A failed push shows a short
   reason and keeps the full diagnostic in Events. The owner can retry the action for the same commits.
6. A row with staged changes offers **Draft commit message with AI**. The serving kernel sends
   the staged patch to its configured chat agent for a single turn in a temporary directory and
   mirrors the draft state. **Copy message** puts a fresh draft on the client's clipboard on
   request. **Cancel draft** stops the operation on the serving kernel.

## Gotchas

- Local acceptance requires a clean session checkout and a clean target checkout when one exists.
  Rebase requires both heads to descend from the saved base.
  A conflict during replay discards the temporary worktree and reports the conflicting paths.
- A saved base without a branch name can still identify a comparison SHA. Merge and publish
  require a named target.
- Publishing uses the branch's forge push source when available. A new local branch uses the
  checkout's MR remote and sets its upstream after the push. Repos with no commits ahead are skipped.
- The host accepts one batch at a time per session. Successful repo operations take effect
  independently of failures elsewhere in the batch.
- Drafts compare the saved HEAD and index tree after the turn and on Review refresh. A mismatch
  shows the draft as stale and hides **Copy message**. Unstaged edits do not change the pair.
- Drafting builds the tree in a temporary object store from a copy of the index. Patches over
  128 KiB are refused. The action leaves the checkout and any typed message alone.

## Tests

Core tests cover two sessions accepting in sequence, conflicts, staged changes during replay,
cancellation, stale selections and checks tied to the rewritten commit. The kernel loopback test
covers concurrent acceptance and a partial merge after a target changes. `crates/app/tests/review.rs` covers
readiness before and after a commit, confirmation, a host fast-forward and rebase, and MRs on the
forge fake, including an unchanged member and a repeat publish.

Draft tests cover the staged patch, independent HEAD and tree changes, the untouched index and
object store, cancellation by checkout and operation ID, and Review through a fake agent on
both the local kernel and a loopback host.
