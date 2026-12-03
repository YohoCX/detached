---
covers:
  - crates/core/src/sessions.rs
  - crates/core/src/sessions/provision.rs
  - crates/core/src/sessions/tasks.rs
---
# core::sessions

## Purpose

Stores a workspace's named sessions and the worktrees they own. The app reads these
manifests through the kernel and calls core to adopt, provision, archive, and resume members.

## Public API

- `MAIN` identifies the built-in Main checkouts view.
- `Listing` holds the discovered sessions and any manifest problems.
- `Workset` is the session manifest. `visible()` checks whether the session is live.
  `tab_only()` identifies a new mission waiting for its first repository.
  `listed()` checks whether the live session has repos: Review and MR lookup take only those.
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
- `get(core, workspace, id)` reads one session's saved manifest by workspace and session ID.
- `candidates(core, workspace)` lists linked worktrees and their adoption eligibility.
- `adopt(core, workspace, label, paths)` creates a session from existing linked worktrees.
- `rename(core, workspace, id, label)` updates the session name in its manifest.
  `name_mission` does the same for the conductor's `name` act, only while the name is still
  `NEW_MISSION`, so the owner's own name stays.
- `tasks::list`, `tasks::all` and `tasks::edit` read and write a session's checklist in
  `tasks.json` beside its manifest. Only `edit` locks, with `tasks.lock` of its own, so it never
  waits on provisioning; reads see whole files because writes are atomic. `all` skips a session
  whose list does not read. An edit's item without an id adds a task; ids grow and are never
  reused; a blank `by` is none. A bad item or id leaves the file unchanged.
- `new_mission(core, workspace)` saves a live empty session and returns its workspace and
  manifest. With no selected workspace it uses the active or first workspace, or creates Default.
- `Request` carries a repository, branch, and optional base for a new member.
- `Job` identifies a member and supplies cancellation and progress callbacks.
- `preview(core, ws, request)` previews provisioning from local refs and the worktree recipe.
- `begin(core, ws, label, branch, requests)` creates a draft with pending members.
- `begin_add(core, ws, id, request)` records a pending member in an open session.
- `preview_assembly` previews a mission's worktrees. `assemble` revalidates the approved plan
  under the sessions lock, records pending members and provisions them.
- `worker_checkout(core, ws, id, repo)` gets the specified usable worktree of a live session
  if its checked-out branch satisfies the Council trust marks, using canonical paths to match
  the main checkout to its marks (`crates/core/src/council/marks.rs`).
- `add_existing(core, ws, id, worktree)` adopts a linked worktree into an open session.
- `discard_draft(core, ws, id)` removes a draft if it still owns no worktrees.
- `provision(core, job, override_branch)` creates, recreates, or finishes one member's checkout.
- `archive(core, ws, id)` archives a session and keeps its worktrees.
- `cleanup_preview(core, ws, id)` reports what removal would lose in each owned worktree.
- `remove(core, job, force, drop_member)` removes a worktree and optionally its membership.
- `remove_checked` also verifies the inspected member's identity under the sessions lock.
- `drop_member(core, ws, id, repo)` removes the membership from an open session.
- `resume(core, ws, id, recreate)` reopens a session or marks missing checkouts for recreation.

## Flow

A mission starts with an empty manifest (`crates/core/src/sessions/provision.rs:343`).
Its chat uses the named session's scratch path and can assemble the first repository into the
same manifest. Recording the first member ends the tab-only stage.

1. Creation and addition resolve each member's comparison base from its override, the repository's
   accepted recipe (including the selected plugin provider), or `refs/remotes/origin/HEAD`
   (`crates/core/src/sessions.rs:118`). The manifest saves the resulting label and commit or error.
2. Provisioning journals worktree creation, copying, and installation in the manifest. Retries,
   branch overrides, and recreation keep the saved comparison base. Assembly retries keep it
   when the requested base is unchanged. Progress identifies each repository by name and branch.
   The result page shows the same labels and offers checkout paths on hover. A member reports
   Ready after saving its ready state.
3. If the repository has no recipe, the session records the selected plugin provider's scope
   and id before adding the worktree. Assembly previews the provider's install and reuses the
   saved provider on retry. Setup and removal recheck consent. Cleanup shows the declared
   teardown and keeps the branch. A failed provider teardown keeps the worktree for retry.
4. The kernel refreshes the Overview comparison on worktree and repository status loads in the
   captured workspace. `compare_session_base` in `crates/core/src/api.rs` compares the worktree's
   current `HEAD` to the saved commit.

## Gotchas

- Mission creation holds the sessions lock from workspace selection through the manifest save.
  It uses that guard to save Default. Plugin and env profile edits take the sessions lock
  before their own locks, in the same order as worktree provisioning.
- `base_sha` records the checkout commit for provisioning and recovery. Older manifests use that
  SHA as their comparison base and show its short hash. Provisioning preserves that fallback
  before it updates `base_sha`. An older pending record with no SHA captures its base when
  provisioning first runs.
- The comparison uses the locally available refs when membership is recorded. A ref that fails
  to resolve at that point leaves the comparison unavailable for that membership.
- The manifest records a commit ID. If Git later prunes the commit object, comparison reports
  the Git error.
- Cleanup checks the member's path and saved worktree generation against the worktree that was
  inspected. Removal rechecks Git registration and checks the current file status for
  clean-only removal.

## Tests

`crates/core/src/sessions/tasks.rs` tests the checklist's edits and refusals.
Core tests in `crates/core/src/sessions/tests.rs` cover naming a mission once, empty mission creation, concurrent first
missions sharing one Default workspace, moved refs, overrides, assembly and provisioning retries,
replaced worktrees, recreation from older manifests, worker checkout eligibility, and provider
setup and teardown with an encrypted override.
`crates/kernel/src/workspace.rs` checks that an empty mission stays selected across a rescan.
`crates/kernel/src/calls/worksets.rs` checks multi-repository progress labels.
`crates/kernel/src/workset.rs` checks a held comparison through recipe acceptance and worktree
updates. The headless UI tests in `crates/app/tests/session_status.rs` check the Overview counts
and error label. All run through the workspace `make check` gate.
