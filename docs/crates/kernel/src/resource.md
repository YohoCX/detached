---
covers:
  - crates/kernel/src/resource.rs
---
# kernel::resource

## Purpose
A `Resource<T>` holds a value loaded through core, its last error and load time. An `Interest<T>` holds it; while at least one is alive, the resource's
`Policy` and its `On` inputs decide when it reloads. Views never schedule reloads themselves.

## Public API
- `Policy<T>` (`crates/kernel/src/resource.rs:16`): `fresh_for`, the age past which window
  activation reloads it; `poll`, a period and a `When<T>` condition for timed reloads.
- `When<T>` (`crates/kernel/src/resource.rs:25`): `fn(Option<&T>) -> bool`, sees `None` before a
  load succeeded.
- `On` (`crates/kernel/src/resource.rs:29`) includes `Status(repo)` after a status load,
  `Head(repo)` on a head or branch move and `Refs(repo)` when the watcher sees a ref change.
  `Fetched(repo)` reloads after automatic fetch. `File(path)` follows changes to an absolute file path.
- `find(cx, key)`: the resource under `key` if it was already created, without creating or loading it.
- `find_named(cx, scope, key)` looks up a named resource in a machine and workspace.
- `get(cx, key, make)`: the resource under `key`, made by
  `make` the first time and registered in the `Resources` global. Loads nothing.
- `Resource::new(policy, load)` (`crates/kernel/src/resource.rs:187`): `load` runs on the UI thread
  and returns the blocking job, which runs through `blocking::run`.
- `named(cx, scope, key, policy, on, load)` shares a resource by machine, workspace and key.
  Its loader takes the scope and app and returns the task from a named call.
- `named_for_view(cx, scope, key, policy, on, load)` shares a named resource for the lifetime
  of its view interests or other entity handles.
- `Resource::on(on)` adds a reload input for a local closure-based resource. Chain calls to
  subscribe to several inputs.
- `Resource::value`, `error`, `at` (pub fields), `loading()`, and `refresh(cx)`, which loads
  now whatever the age.
- `Resource::edit(f, cx)`: changes the value at once, ahead of the write it stands for; a load
  running then read before the write, so its value is dropped. The caller refreshes once the write
  is done (the Chats list's archive and delete).
- `Interest::new(resource, cx)` holds the resource,
  refreshes it (now, or after the load that runs) and starts its poll.
- `Interest::view(resource, cx)` does the same and the view
  redraws when the resource changes.
- `Interest::resource`, `read`, `loaded`: `loaded` is `Some`
  only after a load that started after this interest was taken has ended.
- `Interest::refresh(cx)` handles the Refresh button. While a load
  runs, one more follows it.
- `input(cx, Input)` hands activation to all registered resources and scoped invalidations to
  resources in the matching workspace.

## Flow
1. A view or kernel module calls a keyed constructor (e.g. `forge::pipelines`, `skills::get`)
   that wraps `get`, then takes an `Interest` on it. The interest loads it at once.
2. `refresh` starts the job, or while one runs asks for one more after it; when it ends, `value`
   and `error` are set, `at` and the load count move, the follow-up starts if one was asked for,
   the poll starts if its condition holds, and observers are notified.
3. `Workspace::apply_status` defers `invalidate::status_loaded` until resource loaders can read
   the updated workspace. It publishes `On::Status(repo)` and resets `On::Head(repo)` when head,
   branch or upstream moved. The host forwards scoped invalidations to interested subscribers,
   including when the projected status is identical.
4. The shell's window activation observer calls `invalidate::activated`, which sends `Input::Activated`.
5. `Resource::input` reloads for any subscribed `On` input,
   or on activation with `fresh_for` set and the value at least that old or never loaded.
   Either way only while an interest holds it.
6. The poll ticks every period on the background clock and
   reloads while an interest is held, `When` holds for the value, no load runs and the window shows
   (`invalidate::set_visible`, from the shell's visibility observer). It stops at the first tick that
   finds the interest gone or `When` false; the next load restarts it.
7. An interest in a named resource contributes its repo and file paths to the watcher. A host
   subscription forwards that set and signals when new watches are installed. A fresh connection
   reloads held resources in its scope and sends the current watch set again.

## Gotchas
- One type per key. Reusing a key with another `T` panics. Keys carry the repo and parameters.
- Resources from `get` and `named` stay registered. A resource from `named_for_view` releases its
  cached value when its last handle drops.
- A value read without an interest may be stale. `loaded` waits for a load started after the
  interest was taken.
- `refresh` while a load runs lets it land and runs one more load after it, however many refreshes
  came meanwhile. A matching scoped invalidation discards the running result and queues one
  follow-up while held. A head or MR remote change also clears values that depend on it.
  Activation queues a follow-up when the held value is stale and a load is running.
  Poll ticks skip a resource whose load is running.
- A failed load keeps the last value and sets `error`; a later success clears it.
- `held()` counts `Rc` clones: the resource keeps one, each interest one more.
- Without `fresh_for` activation never reloads it; without `poll` nothing times it.
- `at` and the poll use the background executor's clock, so tests drive them with
  `advance_clock`.

## Tests
Unit tests in `crates/kernel/src/resource.rs` use GPUI's test context on a counter resource:
- `activation_skips_a_resource_fresher_than_its_policy_and_refresh_never_skips`: `fresh_for`,
  `Interest::refresh`, and no reload once the interest is dropped.
- `activation_queues_a_reload_when_a_stale_resource_is_loading`.
- `a_poll_ticks_while_an_interest_is_held_and_the_window_shows`: hidden window, dropped interest
  and a new interest restarting the poll.
- `a_failed_refresh_keeps_the_last_value_and_the_error_beside_it`.
- `refreshes_while_a_load_runs_end_in_one_more_load_after_it`.
- `an_interest_taken_while_a_load_runs_is_served_by_the_load_after_it`: `loaded` waits for the
  follow-up load.
- `an_edit_while_a_load_runs_drops_that_load_s_value`.
- `scoped_invalidations_discard_running_reads_and_leave_other_workspaces_alone`.
- `named_view_resources_share_while_held_and_release_their_value`.

The status refresh test in `crates/kernel/src/workspace.rs` checks that a resource can read the
updated Workspace when it reloads.

Real policies' polls are tested in `crates/kernel/src/forge.rs:214` (e.g.
`a_pipeline_polls_every_5_s_only_while_it_runs_held_and_shown`). The `On::Status` path from a saved
file to the changes view is covered by `a_file_saved_in_the_current_repo_shows_in_changes_by_itself`
in `crates/app/tests/files.rs:1345`.
