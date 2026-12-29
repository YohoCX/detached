---
checked: 2026-12-07
covers:
  - crates/kernel/src/workset.rs
  - crates/kernel/src/workset/tasks.rs
---
# kernel::workset

## Purpose
The kernel's side of a session (a workset in core): the resources the session room reads, the
check that refuses to touch a member while something runs in it, and the session's task list.
Acceptance and assembly have their own docs
([acceptance](../../core/src/sessions/acceptance.md), [host](host.md)); overlap is in
[overlap](../../core/src/sessions/overlap.md); core's model is in [sessions](../../core/src/sessions.md).

## Public API
- `overlaps(cx, session)`: overlap warnings, polled every 5 s (see the overlap doc).
- `compare_base(cx, member)`: the member's work against its target, reloaded when the status of the
  member or its main repo is not what it was, its target moved (on another machine: any ref) or a
  fetch brought something.
  `has_commits_ahead(cx, member)` reads it, loading nothing.
- `Change`: `Provision(base)` or `Remove { force, drop_member, expected }`, sent by
  `calls::worksets` for one or more members.
- `blocker(scope, set, repos, except, cx)`: why a session (or the listed members) cannot be changed now,
  as a sentence; `None` when idle. `Except` leaves out what the caller stops itself: a finish, by a person
  or an agent, stops agents, tasks and processes, never a Council or a command in a terminal.
  `register_shell_blocker` lets the app add its terminals; another machine tells of its shells.
- `blocker_in(scope, path, cx)`: the same of any worktree, a mission's or not.
- `running_work(cx)`: one line per local worker, running Council and task, for the app's
  close, quit and update-restart prompts.
- `tasks::get(cx, scope)`: every session's tasks in the scope's workspace, by session id;
  `progress(cx, session)` is `(done, total)` once loaded.
- `tasks::edit(cx, scope, session, edit)`: the owner's edit through the scope's named call.

## Flow
1. All resources here are `resource::named` per scope, so a remote client loads them from the
   host through the same calls.
2. A session write ends in `publish` (crate): the saved set goes to `Workspace` (unless a draft),
   then a full `invalidate::rescan`.
3. `blocker` checks in order: a chat busy or with a background task (owning the session or
   working in a member's path), a running Council on a member, a task at work in the session or on
   a member, a running defined process, a command in a shell (the app's hook, else hosted PTYs; for a
   whole session also in the shells of its strip that stand elsewhere), and an
   `Activity` op on a member's path or repo.
4. Task writes on this machine go through `tasks::apply`, which runs the core edit and publishes
   `On::Tasks` to the scope's resources and clients; a remote edit publishes after the host answers.

## Gotchas
- `blocker` with `repos = None` means the whole session: a chat owning the session blocks even
  when it works elsewhere. With `repos`, only work in those members counts.
  The [Finish work decision](../../../decisions/2026-12-09-finish-work.md) describes
  how Detached handles active work before archiving and records the outcome.
- An `Activity` op blocks by repo too, so a fetch of the main repo blocks removing its worktree.
- `has_commits_ahead` is false until `compare_base` has loaded; it never starts a load.

## Tests
- `crates/kernel/src/workset.rs`: `a_held_overlap_check_polls_the_other_sessions_worktree`,
  `a_held_session_base_counts_new_work_against_the_saved_commit`.
- `blocker` and `running_work`: `remote_assembly_rechecks_the_preview_and_publishes_in_its_own_workspace`
  (`calls/worksets.rs`), `a_mission_is_deleted_once_nothing_runs_in_it`
  (`crates/app/tests/person/past.rs`).
- Tasks: `a_mission_keeps_its_tasks_and_names_itself_once` (`session/tests.rs`).
