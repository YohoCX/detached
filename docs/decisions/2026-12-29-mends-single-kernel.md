# Trackers, stops, terminals, secret hosts, remote windows and picture contrast

2026-12-29

## A stop names everyone else it stops

Stopping a single worker asked whether to stop "the agents under it" while listing only that worker itself, and then
silently cancelled a running lead turn without warning.

- `companions` in `crates/kernel/src/inbox/stop.rs` is the single rule used by both `stops_with` (the confirmation) and
  `stop()` (the stop itself). It excludes the chosen session, includes every active worker in its group, and includes
  any other grouped session, such as its lead, only when its turn is running.
- The confirmation dialog asks `Stop it and these agents?`. Stopping a lone worker while its lead is idle asks nothing.
- Why: one list keeps what the dialog promises and what `Stop` cancels in step, and avoids an empty prompt on one
  worker.
- Rejected: leaving a running lead alone when stopping a worker, because the lead can keep dispatching or wake on the
  group while the person asked to stop it.
- Watched by `stops_with_names_other_agents_stopped_with_a_session` in `crates/kernel/src/inbox/tests.rs`.

To look at: stopping one worker while its lead is mid-turn cancels the lead's turn too; confirm this is preferred over
letting the lead finish its current turn while holding further wakeups.

## A terminal of another version attaches from kept output

After an update carrying another terminal library version, or between two machines on different versions, a long-lived
terminal whose oldest output was evicted failed to open with a history error even though its shell stayed alive.

- `Attach` and `AttachPty` take an optional `from_kept` flag (`serde(default)`). When an initial attach is refused with
  `HISTORY_UNAVAILABLE`, `follow_host` retries once with `from_kept: true` to attach from the first kept change, forces
  a resize once the viewer leads so full-screen programs redraw, and shows `Older output is not shown` in the banner.
- Why: ordinary attaches keep strict replay offset checks and wire compatibility, while one bounded retry recovers the
  live terminal without looping against an older helper that ignores `from_kept`.
- Rejected: attaching from the first kept change on every out-of-range offset (breaks strict replay errors); probing
  offsets blindly against older helpers (the error does not separate before-first from past-next).
- Held by `Ptys::subscribe` in `crates/kernel/src/pty.rs` and `follow_host` in
  `crates/app/src/terminal/session/host.rs`.
- Watched by `a_terminal_of_another_version_still_opens_when_older_output_is_gone` in
  `crates/app/tests/person/terminals.rs` and `subscribe_validates_before_resizing_and_does_not_evict_replay_offset` in
  `crates/kernel/src/pty/tests.rs`.

To look at: durable terminal helpers started before this change do not know `from_kept`, so recovery starts working
once the helper or remote host has this build. Also check whether the 1-column nudge resize (`cols - 1` then `wanted`)
causes visible flicker on plain shells.

## Allowed secret addresses are told, listed and removable

Allowing an agent to send a secret to a host persisted for every agent in that repository without saying so, could not
be viewed or revoked, and stayed on disk even after the secret was deleted.

- The ask card says `Any agent in this repository may do so from now on`.
- `Settings › Environments` lists each secret's allowed addresses under its profile with a `Remove` button. Hashed
  entries whose address came from a secret are shown as `An address made of a secret`.
- Editing, removing or pruning secrets drops their matching entries from `plugin-secret-hosts.json`.
- Why: showing grants under the secrets they belong to avoids a separate settings page, and dropping them with the
  secret prevents stale grants when a variable name is reused later.
- Rejected: making approvals one-shot (forces repeated prompts for normal tool use); storing host grants inside
  `settings.json` (mixes local runtime approvals with workspace settings).
- Held by `list`, `remove` and `drop_secrets` in `crates/core/src/plugins/host/allow.rs`, `drop_allowed` in
  `crates/core/src/secrets/places.rs`, and `Page::secret_hosts` in `crates/app/src/settings/env.rs`.
- Watched by `removing_a_secret_drops_its_allowed_addresses` in `crates/core/src/plugins/host/tests.rs` and
  `a_secret_s_allowed_addresses_are_told_shown_and_can_be_removed` in `crates/app/tests/person/settings.rs`.

To look at: the card still uses the generic `Allow once` button label while its note states the approval lasts for the
repository; decide whether a separate `Allow` label is clearer. Also check whether the workspace tab of Environments
should filter listed addresses to that workspace's repositories rather than showing all matching repositories.

## A background picture is veiled for the mode's contrast

With a light photo in dark mode or a dark photo in light mode, names in the menu and top bar stood straight over the
picture with nothing between and could be unreadable.

- `picture::load` measures the picture's mean relative luminance once on decode and blends the mode's mist (`DARK` or
  `LIGHT`) over the whole image, including behind the menu and top bar, just strongly enough to hold the quietest words
  of every bundled theme at 4.5:1 or higher (`MAX_DARK = 0.07`, `MIN_LIGHT = 0.58`). Photos that already fit the mode
  are left untouched.
- Why: veiling once at decode costs nothing per frame and keeps menu, bar, chat, panel and code readable under one rule.
- Rejected: adding separate mist layers behind the menu and bar (duplicates layout and still misses bright spots);
  applying a fixed veil to every photo (dulls photos that already have enough contrast).
- Held by `load`, `mean_lightness` and `veil` in `crates/kit/src/basis/ground/picture.rs`.
- Watched by `words_are_readable_on_a_white_and_a_black_picture` in `crates/kit/src/basis/ground/tests.rs`.

To look at: mean luminance keeps uniform and ordinary photos at 4.5:1 without washing them out, but a half-black,
half-white photo can still leave low-contrast patches under the menu; decide whether a high percentile would be better
than the mean.

## Small ones

- Optional `tracker` selector on `jiraSearch`, `jiraIssue` and `JiraAct`/`TrackerAct`
  (`crates/kernel/src/host/exec/rows.rs`, `crates/kernel/src/jira.rs`, `crates/core/src/host/actions.rs`) forwards to
  `tracker::resolve_source` and `tracker::source_for_project` so agents can target a second Jira account or
  disambiguate colliding project prefixes. Watched by `jira_search_targets_a_chosen_jira_account` and
  `tracker_acts_target_the_chosen_tracker_when_projects_collide`.
- `runtime_dir_for` in `crates/kernel/src/pty/broker.rs` validates `XDG_RUNTIME_DIR` as an existing absolute private
  directory within the Unix socket path limit and falls back to a private `/tmp/dt-<uid>` directory on Linux when unset
  or invalid. Watched by `runtime_dir_validates_xdg_and_falls_back_to_private_dir`.
- `workspace/windows.rs::add` loads the slot's saved `CURRENT` into `local` for remote scopes too, and
  `workspace.rs::open_scope` moves `to` into `local` before dropping it when `local` is empty, so returning to this
  computer opens the workspace the window came from. Watched by
  `a_window_on_another_machine_keeps_its_local_workspace_across_restart`.
