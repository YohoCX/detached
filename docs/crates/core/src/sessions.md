---
covers:
  - crates/core/src/sessions.rs
  - crates/core/src/sessions/provision.rs
---
# core::sessions

## Purpose

Stores a workspace's named sessions and the worktrees they own. The app reads these
manifests through the kernel and calls core to adopt, provision, archive, and resume members.

## Public API

- `MAIN` identifies the built-in Main checkouts view.
- `Listing` holds the discovered sessions and any manifest problems.
- `Workset` is the session manifest. `visible()` checks whether the session is live.
  `default_branch()` returns the shared branch name or the first member's branch.
- `Member` describes one repository's checkout and its provisioning record. `base_ref()`
  returns its saved `ComparisonBase` or the legacy fallback.
- `ComparisonBase` holds the label and commit used for comparison, or the error from selecting
  or resolving the base.
- `Stage` is the member's persisted provisioning or removal stage.
- `MemberState` describes the member's availability. `usable()` checks whether the checkout
  is usable, and `label()` returns the display label.
- `Candidate` describes a linked worktree and any reason it cannot be adopted.
- `list(core, workspace)` reads the workspace's manifests and verifies its worktrees.
- `list_for(core, workspace, attached)` uses a supplied repository listing.
- `candidates(core, workspace)` lists linked worktrees and their adoption eligibility.
- `adopt(core, workspace, label, paths)` creates a session from existing linked worktrees.
- `rename(core, workspace, id, label)` updates the session name in its manifest.
- `Request` carries a repository, branch, and optional base for a new member.
- `Job` identifies a member and supplies cancellation and progress callbacks.
- `preview(core, ws, request)` previews provisioning from local refs and the worktree recipe.
- `begin(core, ws, label, branch, requests)` creates a draft with pending members.
- `begin_add(core, ws, id, request)` records a pending member in an open session.
- `add_existing(core, ws, id, worktree)` adopts a linked worktree into an open session.
- `discard_draft(core, ws, id)` removes a draft if it still owns no worktrees.
- `provision(core, job, override_branch)` creates, recreates, or finishes one member's checkout.
- `archive(core, ws, id)` archives a session and keeps its worktrees.
- `cleanup_preview(core, ws, id)` reports what removal would lose in each owned worktree.
- `remove(core, job, force, drop_member)` removes a worktree and optionally its membership.
- `drop_member(core, ws, id, repo)` removes the membership from an open session.
- `resume(core, ws, id, recreate)` reopens a session or marks missing checkouts for recreation.

## Flow

1. Creation and addition resolve each member's comparison base from its override, the repository's
   accepted recipe (including the selected plugin provider), or `refs/remotes/origin/HEAD`
   (`crates/core/src/sessions.rs:111`). The manifest saves the resulting label and commit or error.
2. Provisioning journals worktree creation, copying, and installation in the manifest. Retries,
   branch overrides, and recreation keep the saved comparison base
   (`crates/core/src/sessions/provision.rs:210`).
3. If the repository has no recipe, the session records the selected enabled provider's scope
   and id before adding the worktree. Setup and removal use that install and recheck consent.
   Cleanup shows the declared teardown and keeps the branch. A failed provider teardown keeps
   the worktree for retry (`crates/core/src/sessions/provision.rs:120`).
4. The kernel refreshes the Overview comparison on worktree and repository status loads
   (`crates/kernel/src/workset.rs:9`). Core compares the worktree's current `HEAD` to the saved
   commit (`crates/core/src/api.rs:233`).

## Gotchas

- `base_sha` records the checkout commit for provisioning and recovery. Older manifests use that
  SHA as their comparison base and show its short hash. Provisioning preserves that fallback
  before it updates `base_sha`. An older pending record with no SHA captures its base when
  provisioning first runs.
- The comparison uses the locally available refs when membership is recorded. A ref that fails
  to resolve at that point leaves the comparison unavailable for that membership.
- The manifest records a commit ID. If Git later prunes the commit object, comparison reports
  the Git error.

## Tests

Core tests in `crates/core/src/sessions/tests.rs` cover moved refs, overrides, provisioning retries,
recreation from older manifests, and provider setup and teardown with an encrypted override. The kernel test in `crates/kernel/src/workset.rs` checks a
held comparison through recipe acceptance and worktree updates. The headless UI tests in
`crates/app/tests/session_status.rs` check the Overview counts and error label. The workspace
`make check` gate runs all three.
