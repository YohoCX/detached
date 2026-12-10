---
checked: 2026-12-07
covers:
  - crates/core/src/sessions/acceptance.rs
  - crates/core/src/sessions/acceptance/draft.rs
  - crates/kernel/src/workset/acceptance.rs
  - crates/app/src/shell/review.rs
---
# core::sessions::acceptance

## Purpose

Review shows each session member's base, checked-out commit, check result and local merge
readiness, then merges the reviewed commits locally, rebases them onto the target, or pushes the
session branches and opens their MRs. It also drafts a commit message from staged changes.

## Public API

- `review(core, set)` returns a `Row` per member, unavailable ones included; `can_merge`,
  `can_rebase`, `can_check`, `can_publish` gate the actions.
- `Row::selection()` captures the reviewed `Commit`, base, target and `Merge` preview.
- `apply(core, Job, selection, Action)` revalidates the selection under the sessions lock and
  runs `Check`, `Merge`, `Rebase` or `Publish`, returning an `Outcome` (never an error).
- `draft::generate` drafts a `Message` tied to a `Staged` pair (HEAD and index tree).
- Kernel: `preview` is a `Resource` of rows, with no poll: it reloads on `Status`, `Head`,
  `Refs` and `Fetched` of each member's repo and checkout. `loaded_preview` keeps the last
  complete rows through a reload; Review offers a merge only once its own reload ended.
  `run` is the per-session `Run` with results and drafts. `Scope::preview_acceptance`,
  `Scope::accept_session`, `Scope::draft_commit_message` and `Scope::cancel_commit_draft`
  route them to the serving kernel.

## Flow

1. Review (`panel.review`) is a queue of sessions: `review.next`/`review.prev` (J/K),
   `review.skip` (S) sends one to the end, `review.rework` (C) opens its changes for Diff Notes.
2. A row counts commits ahead of the saved base SHA and resolves the target branch from the
   saved base label. The rail's Review badge counts listed sessions with commits ahead whose
   members are Ready, clean and have no running agent.
3. With a configured `check`, merge needs a passing result for the current commit; `Check` runs
   it from the row (the conductor can too, with the same trust rules and log store).
4. Accept & merge (`review.merge`, A; several repos need `review.confirm`) fast-forwards each
   target with hooks off: `merge --ff-only` in the target's checkout, else `update-ref`. A
   target that already contains the commit shows as merged.
5. Rebase & accept replays the session commits onto the target in a temporary worktree,
   revalidates, and moves the session branch. With a check it stops there (`Rebased`), so the
   new commit needs its own check and merge; without one it fast-forwards the target.
6. Push & MR set pushes the reviewed SHA by explicit refspec, then opens an MR through
   `api::create_mr`, reusing an open MR for the branch with the same target.
7. The kernel runs one batch per session as an Activity op of that workspace and keeps
   per-repo results; a failed push shows a short reason, the full one in Events.
8. Draft commit message with AI sends the staged patch for one turn, in a temporary directory,
   to the chat preset's provider (else the first enabled one); Copy message copies the draft.

## Gotchas

- A batch is refused while a session agent is running or has tasks in the session's chats or
  checkouts, and while another batch for the session runs. Repos succeed or fail independently.
- Merge needs a clean session checkout and a clean target checkout when one exists. Both heads
  must descend from the saved base. A rebase conflict discards the temp worktree and names the
  conflicting paths.
- A base without a branch name still gives a comparison SHA; merge and publish need a target.
- Once the session branch moves during a rebase, the fast-forward finishes even if cancelled.
- Publish pushes with `--no-verify` unless Git LFS is in play, which needs a trusted checkout.
  The push remote must have exactly one push URL; a new branch gets its upstream after the push.
  An open MR for the branch with another target is an error.
- Drafts write the tree from a copy of the index into a temporary object store, so the checkout,
  index and object store are untouched. Patches over 128 KiB are refused. After the turn and on
  refresh a changed pair marks the draft stale and hides Copy message; unstaged edits do not.

## Tests

- `crates/core/src/sessions/acceptance.rs`: merge, dirty and diverged targets, rebase of a
  second session, conflicts, cancel during preparation, a rebased commit's own gate.
- `crates/core/src/sessions/acceptance/draft.rs`:
  `captures_the_staged_tree_and_patch_without_writing_the_checkout`.
- `crates/kernel/src/workset/acceptance.rs`: `cancelling_a_draft_cancels_only_its_operation`,
  `host_review_keeps_partial_results_and_refuses_a_concurrent_batch`,
  `the_preview_reloads_on_base_head_and_check_events_and_never_polls`.
- `crates/app/tests/review.rs`: readiness, confirmation, host fast-forward and rebase, publish on
  the forge fake, drafts locally and from a host, queue keys. Run with `make check`.
