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
  `Action` selects a check, local merge or publish.
- Kernel `preview` loads rows on the blocking pool and refreshes on status updates and while Review
  is open. `start` runs a cancellable batch and `run` retains its results per session.
- `draft::generate` returns a message tied to a `Staged` pair of HEAD and index tree OIDs.
  Kernel `start_draft` and `cancel_draft` manage the job for each checkout.

## Flow

1. Open Review from the rail or from a mission peek. Select a session to see its members. Each
   row counts commits ahead of the saved base SHA and resolves the target branch by its saved base label.
2. Local acceptance requires a passing result for the current commit when the repo has a
   configured `check`. Run it from the row or from the conductor. Both use the same trust rules
   and log store.
3. Accept & merge uses the eligible rows. One repo merges immediately, and several require
   confirmation. Core verifies the approved source, base and target and fast-forwards each
   local target, with hooks off. A target that already contains the source is shown as merged.
4. Push & MR set confirms the selected branches and destinations. It pushes the approved SHAs
   with explicit refspecs and opens one MR per successful push through `api::create_mr`.
   An existing open MR for the same branch and target is reused.
5. The operation retains results per repository. If a push succeeds and the MR fails, Review
   reports both outcomes. The owner can retry the action for the same commits.
6. A row with staged changes offers **Draft commit message with AI**. The configured chat agent
   receives the staged patch in a single turn in a temporary directory. The message appears in the
   row and **Copy message** puts it on the clipboard on request. **Cancel draft** stops the request.

## Gotchas

- Merges require a clean source and target. Diverged targets are refused.
- A saved base without a branch name can still identify a comparison SHA. Merge and publish
  require a named target.
- Publishing uses the branch's forge push source when available. A new local branch uses the
  checkout's MR remote and sets its upstream after the push. Repos with no commits ahead are skipped.
- A batch can finish partially. Successful repo operations take effect independently.
- Drafts compare the saved HEAD and index tree after the turn and on Review refresh. A mismatch
  shows the draft as stale and hides **Copy message**. Unstaged edits do not change the pair.
- Drafting builds the tree in a temporary object store from a copy of the index. Patches over
  128 KiB are refused. The action leaves the checkout and any typed message alone.

## Tests

Core tests next to the module cover stale commits, dirty and diverged targets, pinned bases and
checks tied to a clean commit and definition. Kernel tests cover a partial merge after a target
changes. `crates/app/tests/review.rs` covers the confirmation and a real local push with MRs on
the forge fake, including an unchanged member and a repeat publish.

Draft tests cover the staged patch, independent HEAD and tree changes, the untouched index and
object store, cancellation by checkout, and copying a fresh draft through Review on a fake agent.
