# Trackers, stops, terminals, secret hosts, remote windows, relay and UI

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

## Large terminal pastes stream in chunks with backpressure

Pasting more than 256 KiB into a terminal failed whole with `Terminal input queue is full`.

- `Session::write` (`crates/app/src/terminal/session.rs`) splits writes over 64 KiB into `pending_input` and drains via
  `Input::wait_room` / `PtyInput::wait_room` (`pty/input.rs`, `calls/pty.rs`); `pty::serve` (`pty.rs`) also waits on
  `Control::Input`. Later typing queues behind an active paste; close, disconnect or losing control drops pending
  chunks; bracketed paste marks wrap the whole once.
- Rejected: raising `INPUT_BYTES` (still fails on larger files, grows memory); removing the bound (starves resizes).
- Watched by `input_wait_room_wakes_on_drain_and_close`, `large_paste_chunks_queues_later_input_and_stops_on_close`
  and `a_large_paste_arrives_whole_and_in_order`.

To look at: durable helpers started before this build do not wait inside `pty::serve`, so a paste over 256 KiB can
still be refused until that helper restarts; check pacing on slow remote links too.

## Self-hosted relay handles IPv4-only hosts, pending codes and unauthenticated traffic

A relay failed on IPv4-only kernels, hid its enrollment code forever after a restart before enrollment, and let
unauthenticated `/v1/admissions` traffic exhaust its 256/min global quota.

- `Allowlist::open` (`crates/server/src/allowlist.rs`) returns the saved code whenever `host` is `None`. `listen_with`
  and `spawn_discovery` (`crates/server/src/main.rs`) fall back to `0.0.0.0` on `EAFNOSUPPORT` for TCP 443 and UDP
  7842. `Rate` enforces 16/min per IP (IPv4-mapped IPv6 folded to IPv4, IPv6 grouped by `/64`) before reading the body,
  and charges the 256/min global quota only after verifying the outer signature and host grant via `verify_grant`.
- Rejected: a separate flag to reprint the code (reprinting while unenrolled needs no new CLI); removing the global
  limit (a leaked grant could still flood reservations).
- Watched by `pending_enrollment_code_is_returned_on_reopen_until_enrolled`,
  `ipv6_absence_falls_back_to_ipv4_for_both_listeners` and
  `unauthenticated_admissions_do_not_exhaust_global_quota_and_ipv6_buckets_by_64`.

To look at: `EAFNOSUPPORT` is hardcoded as 97 on Linux and 47 elsewhere to avoid a `libc` dependency; check if non-x86
or non-ARM Linux targets with other errno numbers are ever built.

## Wall-clock daily checks retry after a failure

A release or adapter catalog check that failed while the machine was offline waited a full 24 hours awake on GPUI's
timer, delaying updates for days on a laptop that sleeps.

- `clock::daily` in `crates/kernel/src/clock.rs` drives both `update::start` (`crates/kernel/src/update.rs`) and
  `agents::start` (`crates/kernel/src/agents.rs`) via `clock::until`, waiting a day after success and 10 minutes then
  1 hour after failures.
- Rejected: separate retry loops per module, or keeping GPUI's awake-only timer.
- Watched by `a_failed_check_retries_in_ten_minutes_then_hourly_across_sleep` in `crates/kernel/src/update/tests.rs`
  and `a_failed_catalog_check_retries_in_ten_minutes_across_sleep` in `crates/kernel/src/agents/tests.rs`.

To look at: a manual Check now that succeeds does not cancel an already-sleeping retry timer; it simply checks again
when the backoff expires.

## Seen Council marks prune by round state, not a fixed cap

Home kept at most 200 seen Council marks across all workspaces, so opening 200 later Councils evicted older marks and
resurfaced long-reviewed findings as new.

- `mark_council_seen` (`crates/kernel/src/waiting.rs`) keeps marks without a fixed cap, and `pruned_seen`
  (`crates/kernel/src/waiting/checkouts.rs`) drops marks for a repository only when `rounds.errors` is empty and the
  round is neither open in `owner_findings` nor its task's latest round.
- Rejected: raising the fixed cap (still resurfaces old findings eventually).
- Watched by `seen_council_marks_survive_past_200_and_prune_only_when_gone_or_superseded` in
  `crates/kernel/src/waiting/tests.rs`.

To look at: marks for repositories that are no longer in any workspace stay in `ui.json` until those repositories are
loaded again.

## Relay allowlist offloads blocking admission and keeps disk sync off the state lock

`AccessControl::on_connect` ran `admit()` with synchronous file and directory `fsync` under `std::sync::Mutex` directly
on Tokio worker threads, stalling relayed traffic and the reap loop during slow storage flushes.

- `Allowlist` (`crates/server/src/allowlist.rs`) wraps shared state in `Arc<Inner>`, separates `io: Mutex<()>` (always
  locked before `state`) from `state: Mutex<State>` so disk writes never hold `state`, fast-paths paired endpoints
  without touching `io`, and runs `on_connect` through `tokio::task::spawn_blocking`.
- Rejected: making `state` an async Tokio mutex (sync control handlers and `on_disconnect` stay simpler with `io`
  serializing commits off `state`).
- Watched by `on_connect_offloads_blocking_admission_and_does_not_stall_async_hooks` in
  `crates/server/src/allowlist.rs`.

To look at: temporary admissions still serialize on `io` across `fsync`; paired reconnects and disconnects never wait
on `io`.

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
- `gutter` (`crates/kit/src/code/plugin.rs`) puts line problems in the mark button's tooltip with `Button::tone`
  (`button.rs`), and `render_part` (`files/result.rs`) adds tooltips to `PartKind::Table` cells. Watched by
  `a_mark_on_a_problem_line_shows_its_problem_in_its_tip` and `table_result_cells_show_their_full_text_in_a_tip`.
- `grab` (`crates/kit/src/frame/bar.rs`) clears `held` on `on_mouse_up_out` and only drags on `on_mouse_move` when
  `e.pressed_button == Some(MouseButton::Left)`. Watched by `releasing_outside_the_bar_does_not_drag_on_later_hover`.
- `hidden` (`crates/kit/src/markdown/prepare.rs`) skips tags whose close tag lies in code, spans a blank line, or
  overlaps a code block. Watched by `a_hidden_tag_in_prose_does_not_cut_into_code_or_across_paragraphs`.
- `outdated` and `renewing` (`crates/kernel/src/chat/renew.rs`), `Summary` (`crates/kernel/src/chat/feed.rs`), and
  `Settings › Agents` (`crates/app/src/settings/agents.rs`) exclude chats waiting to restart from `Restart all` and
  tell how many missions restart after their turn. Watched by
  `restart_all_hides_while_a_turn_finishes_and_tells_the_count`.
- Worker permission asks (`ask:` ids) in `crates/kernel/src/inbox/store.rs` show `Worker asked the lead` instead of
  `Worker report received`. Watched by `report_notices_match_the_message_kind`.
- `pass` and `places` (`crates/kernel/src/session/plan.rs`) reserve in-flight claim room in `work::room`
  (`crates/kernel/src/session/work.rs`), replacing `plan::claiming` in `crates/kernel/src/council/live/stages.rs`.
  Watched by `in_flight_plan_claims_reserve_room_against_concurrent_workers`.
- `Link::open` (`crates/remote/src/link.rs`) drops the cached connection and redials once when `open_bi` fails on a
  stale connection, matching `open_tcp_bi`. Watched by `open_redials_once_when_cached_connection_fails_open_bi`.
- `same_domain` (`crates/remote/src/relay.rs`) compares enrollment domains with `eq_ignore_ascii_case`, and
  `enrollment_code` / `parse_args` (`crates/server/src/lib.rs`, `main.rs`) lowercase `--domain`. Watched by
  `enroll_domain_check_ignores_ascii_case` and `enrollment_code_and_parse_args_lowercase_domain`.
- To look at: `FileData::Image` (`crates/kernel/src/calls/files.rs`) and `Reply::ReportChunk`
  (`crates/kernel/src/calls/wire.rs`) still serialize bytes as JSON number arrays; left untouched until the wire
  protocol version is raised for another change so older peers keep reading them.
