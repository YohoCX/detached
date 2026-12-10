---
checked: 2026-12-07
covers:
  - crates/kernel/src/resource.rs
---
# kernel::resource

## Purpose
A `Resource<T>` holds a value loaded through core or a named host call, its last error and load time.
While at least one `Interest<T>` holds it, its `Policy` and `On` inputs decide when it reloads;
views never schedule reloads themselves.

## Public API
- `Policy<T> { fresh_for, poll }`: activation reloads a value older than `fresh_for`; `poll` is a
  period and a `When<T>` (`fn(Option<&T>) -> bool`, `None` before a first success).
- `On`: inputs that mark a resource stale, e.g. `Status(repo)`, `Head(repo)`, `Refs(repo)`,
  `Fetched(repo)`, `File(path)`, `Pipelines(repo)`, `ProcessDefinitions(repo)`, `ChatHistory`.
- `get(cx, key, make)` returns the local resource under `key`, made the first time; loads nothing.
  `find(cx, key)` and `find_named(cx, scope, key)` only look up.
- `named(cx, scope, key, policy, on, load)` shares a resource per machine, workspace and key; its
  loader returns a named call's task. `named_for_view` does the same but drops it with its last handle.
- `Resource::new(policy, load)`: `load` runs on the UI thread and returns the job for `blocking::run`.
  `Resource::on(on)` adds an input (chainable).
- `Resource::value`, `error`, `at`, `loading()`, `refresh(cx)` (loads now, whatever the age).
- `Resource::edit(f, cx)` changes the value ahead of its write; a load already running is dropped.
  The caller refreshes once the write is done.
- `Interest::new(resource, cx)` holds and refreshes it and starts its poll; `Interest::view` also
  redraws the view; `Interest::shared_view` joins without a refresh unless stale or unheld;
  `Interest::quiet_view` joins the same way but never drives the poll.
- `Interest::resource`, `read`, `loaded` (`Some` only after a load started after the interest was
  taken), `refresh(cx)` for a Refresh button.

## Flow
1. A keyed constructor (`forge::pipelines`, `proc::definitions_in`, ...) wraps `get` or `named`;
   the caller takes an `Interest`, which loads at once.
2. `refresh` starts the load, or while one runs asks for exactly one more after it. When it ends,
   `value`/`error`/`at` are set, the follow-up starts, the poll starts if `When` holds, observers wake.
3. `Workspace::apply_status` defers `invalidate::status_loaded`, which publishes `On::Status(repo)`
   and resets `On::Head(repo)` resources when head, branch or upstream moved.
4. The shell's window activation calls `invalidate::activated`; a resource reloads if `fresh_for` is
   set and its value is that old or missing.
5. A matching `On` input reloads it; every reload needs a held interest.
6. The poll ticks on the background clock and reloads while an interest other than a quiet one
   holds it, `When` holds, no load runs and
   the window shows (`invalidate::set_visible`); the first tick that fails a condition stops it.
7. A named resource's interest adds its repo and file paths to the host's watch set; a fresh
   connection reloads held resources of that scope and resends the set. A revoked scope clears them.

## Gotchas
- One type per key: reusing a key with another `T` panics. Keys carry the repo and parameters.
- `get` and `named` resources stay registered; `named_for_view` releases its value with its last handle.
- A value read without an interest may be stale.
- Many refreshes during a load end in one load after it.
- A scoped invalidation discards the running load's result; a matching `Head` or `MrRemote` change
  also clears the value at once.
- A failed load keeps the last value and sets `error`; a later success clears it.
- Without `fresh_for` activation never reloads; without `poll` nothing times it.
- `at` and the poll use the background executor's clock: tests drive them with `advance_clock`.

## Tests
- `crates/kernel/src/resource.rs` on a counter resource: activation and `fresh_for`, the poll, a
  failed refresh, refreshes during a load, `loaded`, `shared_view`, `quiet_view`, edits, scoped invalidations,
  `named_view_resources_share_while_held_and_release_their_value`, resets.
- `crates/kernel/src/forge.rs`: `a_pipeline_polls_every_5_s_only_while_it_runs_held_and_shown`.
- `crates/app/tests/files.rs`: `a_file_saved_in_the_current_repo_shows_in_changes_by_itself` (`On::Status`).
- Run: `cargo test -p detached-kernel resource::`.
