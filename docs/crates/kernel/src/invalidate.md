---
checked: 2026-12-07
covers:
  - crates/kernel/src/invalidate.rs
  - crates/kernel/src/invalidate/watching.rs
---
# kernel::invalidate

## Purpose
The one place that decides what is stale. Writes, job ends, fetches, the folder rescan, window
activation and the watcher's batches come in; status loads on `Workspace`, `On` inputs to
resources and `On` events to connected remote clients go out. The watcher itself and the
coalescing of `status_in` are in [core/src/watch.md](../../core/src/watch.md); this doc keeps
to the rest.

## Public API
- `status(cx, repo)` / `status_in(cx, scope, repo)`: reload a checkout's status; the task
  resolves once a load begun after the call has finished.
- `rescan(cx)`: relist folders, sessions and waiting checkouts of every workspace, then load
  every status in the local and subscribed scopes, 8 at a time. `rescanning(cx)` says if one runs.
- `listed(cx, ws, RepoList)`: a settings write's new repo list, shown at once for the current
  workspace, then a rescan. `RepoList::new` resolves symlinked aliases (blocking).
- `activated`, `deactivated`, `set_visible` (polls tick only while the window shows).
- `watch(cx)` starts the watcher once; `watching(cx)` is true when the applied set matches now.
- Crate-internal inputs: `fetched`, `status_family`, `fetched_family`, `refs`, `saved_file`,
  `mr_remote`, `mr_remotes`, `forge`, `plugin`, `limits_changed`, `process_definitions_changed`,
  `checks_changed`, `status_loaded`, `publish(scope, inputs)`, `publish_local(inputs)`.
- Crate-internal watch registry: `hold(scope, paths)` (a `Resource` with a scope and watchable
  `On` inputs), `watch_client(scope, emit)` and `set_watches` (a remote client's subscription).

## Flow
1. `init` subscribes to `Activity`'s `OpEnded`: every finished op invalidates its repo's status.
2. A status load ends in `status_loaded`: `On::Status` to resources, plus `On::Head` reset when
   the head or branch moved, both published to the scope's clients. A status that differs from the
   last also gives `On::Changed`, which stays on this machine.
3. `publish` sends inputs to local resources (`Input::Scoped`) and to each client feed of that
   scope whose watch set holds the path; `On::Refs`, `On::Tasks`, `On::Jira`, `On::JiraIssue`,
   `On::Plugins` and `On::PluginLog` go to every feed of the scope. `publish_local` broadcasts
   machine-global changes to all local scopes and all connected client feeds.
4. `process_definitions_changed` and `forge` map a worktree or session member to its main repo and
   publish to every local interest on any checkout of that repo; `checks_changed` publishes
   `On::ProcessDefinitions` across all local repo interests, and `mr_remotes` resets `On::MrRemote`
   across local and subscribed scopes plus watched repos.
5. `pass` lists in one blocking job: ids, settings, the current workspace's
   repos and sessions, other workspaces' repos and sessions as backing, waiting checkouts.
6. The listing applies only if `Rescan::listed` did not move meanwhile (`listed`, `relist` on a
   switch bump it); then the watcher follows and the `old_statuses` load in their own task so a
   later switch or listing does not wait on them.
7. `Watched::new` builds the wanted set from the local listing, waiting checkouts, local session
   members (with worktree watches), client feeds' scopes and held paths.
8. `follow` applies one set at a time; after it, newly watched worktrees load status and newly
   watched files that are still wanted publish `On::File`, then it follows again in case the wish
   moved.
9. When the applied set matches, `watches_ready` sends each feed's new paths their initial input
   (`On::RepoWatched` or `On::File`), so a client starts from a fresh value.

## Gotchas
- `activated` after `SHORT` (5 min) loads the statuses loaded before or during the absence. After a
  shorter one it loads the mission on screen and what no watch sees; the watcher told the rest.
  `rescan` always reloads all; both fold into a running pass.
- A rescan reads every workspace, not just the current one: waiting checkouts and backing
  scopes for other workspaces come from the same pass.
- Remote scopes get statuses through `remote`; `bump_status`/`accept_status` order loads per
  `(scope, path key)` across local and mirrored sources (`workspace.rs`, `remote.rs`).
- A path key is the canonical checkout path: two aliases of one checkout share one watch and one
  status load (`waiting_and_council_share_rounds_for_a_checkout_alias`).
- `refs` for a remote scope only reloads branch names; `On::Refs` is local-only.
- `watch` failing raises the "File watching is incomplete" notice and leaves no watcher.

## Tests
- `crates/kernel/src/invalidate/tests.rs`: `waiting_and_council_share_rounds_for_a_checkout_alias`,
  `host_edits_reload_two_clients_and_closing_one_preserves_the_other_watch`,
  `a_refused_watch_raises_one_warning`,
  `activation_loads_the_statuses_loaded_before_the_window_went_away_and_a_rescan_all`,
  `a_long_absence_reloads_watched_statuses_once_and_a_short_one_leaves_them_to_the_watcher`,
  `rescans_called_before_a_pass_starts_fold_into_it`,
  `older_status_loads_are_rejected_and_other_repos_stay_independent`.
- `crates/kernel/tests/rescan.rs`: `a_repo_added_while_the_list_loads_is_not_missed`.
- `cargo test -p detached-kernel invalidate::`.
