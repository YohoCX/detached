---
checked: 2026-12-07
covers:
  - crates/core/src/sessions.rs
  - crates/core/src/sessions/provision.rs
  - crates/core/src/sessions/delete.rs
  - crates/core/src/sessions/tasks.rs
---
# core::sessions

## Purpose

Stores a workspace's named sessions (missions) and the worktrees they own, one manifest per
session at `<data_dir>/workspaces/<ws>/sessions/<id>/manifest.json`, with `tasks.json` and the
chats' scratch folders (`chats/<chat>`) beside it. The kernel reads the manifests; core adopts,
provisions, archives, resumes and removes members.

## Public API

- `MAIN` is the repositories in their own folders, `MAIN_NAME` its name; `NEW_MISSION` the default name of a new mission.
- `Workset` is the manifest. `visible()`: not archived, not a draft. `tab_only()`: a new mission
  awaiting its first repository. `listed()`: visible with repos, what Review and MR lookup take.
- `Member` is one repository's checkout and its provisioning journal (`Stage`); `base_ref()`
  returns its saved `ComparisonBase`, or the short `base_sha` for manifests without one.
- `MemberState` is the computed availability; `usable()` is Ready, CopyFailed or InstallFailed.
- `list`/`list_for` read every manifest and verify members against Git; `get` reads one as saved.
- `candidates` lists linked worktrees with a refusal reason; `adopt` makes a session of them,
  `add_existing` adds one to an open session.
- `rename` sets the name; `name_mission` (the conductor's `name` act) names or renames the
  mission until the owner names it, so the owner's name stays.
- `new_mission(core, workspace)` saves a live empty session; with no workspace it takes the
  active or first one, or creates Default.
- `begin`/`begin_add` record pending members from a `Request`; `preview` previews one worktree.
- `plan_beginning` says the branch a `Beginning` would make and what it goes from in each repository,
  or why it cannot; `begin_worktrees` makes them.
- `preview_assembly`/`assemble`: a mission's worktrees from an `AssembleAct`; `assemble` replans
  under the lock, refuses a plan that differs from the approved `Assembly`, then provisions.
- `provision(core, Job, override_branch)` creates, recreates or finishes one member's checkout.
- `archive` keeps the worktrees; `resume(.., recreate)` reopens, or marks missing ones Removed. A worktree
  that was out of reach while its mission was archived comes back with it, by its generation.
- `cleanup_preview` reports what removal would lose; `remove`/`remove_checked` remove a worktree
  (and optionally the member); `drop_member` forgets a member; `discard_draft` an unowned draft.
- `delete_preview` plans a session's deletion (`Plan`: per member `Tree` Gone, Clean or Kept, whether its
  branch is merged or only pushed, what git ignores there; the files its agent wrote beside the
  worktrees, and the worktrees of its tasks). `delete_checkouts` removes the clean worktrees, then the
  branches that hold nothing of their own, then the worktrees of its tasks, and returns the plan left;
  the kernel, which archives a live one first, then deletes the session's own chats and `delete_record` removes the session folder. A kept worktree
  keeps the record and chats. `work-history.json` keeps the note of the finish.
- `chat_repos` lists a live session's usable members as repos; `worker_checkout` picks one only
  if its branch is trusted by Council's marks (`council::marks::checkout`).
- `chat_root`, `chat_owner`, `prepare_chat`, `remove_chat_dir`: a session chat's scratch folder.
- `member_paths` lists every claimed worktree path with its workspace and session.
- `tasks::list`, `tasks::all`, `tasks::edit`: the session's checklist in `tasks.json`.
- `overlaps` has its own doc. `tasks::stop_old_plans` ends, once at start, the plans that 0.11.2 and older ran
  apart from the list: the first step that is not done says so there.

## Flow

1. A mission starts as an empty manifest with `awaiting_repos`; its chat runs in the session's
   scratch folder and can assemble the first repository into the same manifest, which ends
   the tab-only stage.
2. Recording a member resolves its comparison base once: the override (an `origin/...` ref is
   read from `refs/remotes`), else the accepted recipe's base (including a plugin provider's),
   else `refs/remotes/origin/HEAD`. The label and commit, or the error, are saved.
3. Without a recipe, the member records the selected plugin provider; assembly previews its
   install, retries reuse it, and setup and removal recheck consent. A failed provider teardown
   keeps the worktree for retry.
4. `provision` journals each stage in the manifest (Pending, Adding, Copy, Install, Ready) and
   up to 20 step lines; a retry resumes from the saved stage. The draft flag drops at Copy.
5. Progress names each repo as `Working on <name> · <branch>` and reports `Ready` once saved.
6. `list` assigns each claimed path to the oldest manifest across all workspaces; a later one
   gets `Conflict`. It checks the worktree's Git registration and generation, so a replacement
   checkout at the same path does not count as the member.
7. The kernel compares a member's worktree to its saved commit with
   `api::compare_session_base` on worktree and status loads.

## Gotchas

- One file lock, `<config_dir>/.sessions.lock`, guards manifests and every settings write
  (`AppState::update`, the env store, workspace saves). It is not reentrant: under it, use the
  guard's methods (`new_mission` saves Default through the guard).
- `tasks::edit` takes its own `tasks.lock`, so it never waits on provisioning; reads take none as
  writes are atomic. Ids grow and are never reused; a bad item leaves the file unchanged.
- `base_sha` is the checkout commit for provisioning and recovery, not the comparison base.
- The base resolves from local refs when the member is recorded; a ref that fails then leaves
  comparison unavailable for that membership, and a pruned commit reports the Git error.
- Drafts stay hidden until a member is usable; `list` with migration binds older members'
  registration only when it gets the lock without waiting.
- Removal checks path and worktree generation against what was inspected, Git registration, and
  current status for clean-only removal.
- `resume` with missing checkouts and `recreate` saves them as Removed but leaves the session
  archived; the kernel (`calls/worksets.rs`) provisions them, then calls `resume` again.

## Tests

- `crates/core/src/sessions/tests.rs`: missions and naming, concurrent first missions sharing one
  Default, ownership and conflicts, moved refs and overrides, assembly and retries, cancel,
  recreation of legacy members, replaced worktrees, worker trust, provider setup and teardown.
- `crates/core/src/sessions/tasks.rs`: `tasks_are_added_ticked_and_removed_with_ids_never_reused`,
  `a_bad_edit_changes_nothing`.
- Kernel: `an_empty_mission_is_selectable_and_survives_a_rescan` (`workspace.rs`),
  `multi_repo_provisioning_progress_uses_names_and_branches` (`calls/worksets.rs`),
  `a_held_session_base_counts_new_work_against_the_saved_commit` (`workset.rs`).
- UI: `crates/app/tests/person/missions.rs`. Run with `make check`.
