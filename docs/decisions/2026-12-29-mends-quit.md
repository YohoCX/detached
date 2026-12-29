2026-12-29

# Quit guards, workspace closing, waits, terminals, and restarts

## One list of work that ends with the app
Quit, last-window close, update restart, and local service restart disagreed on what ends with the app (shells, Git
ops, installs cut off; processes named per window; idle chats warned; windowless Quit skipped asking).
Decided: `dock::closing::running` lists local work ending with the app: non-quiet chats (`chat::tabs::is_live`),
workers, councils, local processes once, local ops, busy non-broker PTYs (`Ptys::ends_with_app`), and installs
(`Update::installing`). `Updates` reads `running` live; windowless Quit opens a window (`ShellHost::show`); local
`HostUpdates` uses `dock::confirm_host_restart`.
Rejected: a live-work hook in `terminal`, keeping `terminal::live`, or a new multi-exit abstraction.
Rule: `dock::closing::running`, `chat::tabs::is_live`, `Ptys::ends_with_app`, `Update::installing`.
Tests: `quitting_names_running_processes_once_and_asks_about_ops_and_terminals`,
`an_update_names_a_running_terminal_command_and_not_an_idle_prompt`, `a_restart_names_only_chats_that_are_working`,
`the_restart_warning_updates_as_live_work_ends`, `quitting_without_a_window_opens_one_when_work_is_running`,
`quitting_while_installing_asks_and_an_undone_update_is_told_at_start`,
`a_local_service_update_names_running_work_and_asks_about_unsaved_files`.
To look at: `Activity.ops` names every local op; three `owner/tests.rs` tests now attach a running session.

## Updates stream with fast cancel, stage first, and relaunch last
Cancelling a stalled download blocked up to 30 s; slow lines hit a 10 min global timeout; edits/agents started during
install were lost; Windows NSIS ran before quit hooks; interrupted swaps left stray files and rolled back silently.
Decided: `update::download` reads via `update::stream_sized` (50 ms cancel); `update::call` drops `timeout_global` and
keeps 30 s connect/header/per-read timeouts (`update::get` keeps 30 s global). `Install::apply` stages (Windows: unique
`Detached-setup-*.exe` in `cache_dir`); `Install::start_again` runs before `cx.quit()` (Windows: PowerShell waits on
PID). `confirm_restart` re-checks work/unsaved tabs after `apply` and flushes `save_drafts` + `blocking::save`;
`clean_stale`/`recover_and_clean` sweep stray files; `mark_undone` notifies undone swaps.
Rejected: Range resume, automatic trial starts, or env-var rollback signals. Rule: `update::call_with`, `stream_sized`,
`Install::apply`, `Install::start_again`, `confirm_restart`.
Tests: `cancelling_a_stalled_download_returns_without_waiting_for_the_server`,
`streaming_calls_bound_headers_and_reads_without_a_global_limit`,
`work_and_edits_begun_during_an_update_are_asked_about`, `orphan_staging_dirs_are_removed_without_a_journal`,
`windows_updates_stage_uniquely_in_cache_and_stale_files_are_cleaned`.
To look at: Range resume was left out; if PowerShell fails on Windows, `relaunch_windows` starts NSIS directly;
cancelling the second prompt keeps `Update.state` at `Installing`. Slow Codex post-turn rate-limit reads in
`codex/session.rs` were left alone: `a_turn_ends_without_waiting_out_the_limits_read` asserts `Lacks(Piece::Limits)`.

## Deleting a workspace or disconnecting a machine checks all windows
Deleting a workspace open elsewhere dropped unsaved edits, killed agents, and used `remove_window()`; removing a
remote machine dropped unsaved remote edits.
Decided: `dock::closing::confirm_leave` checks unsaved tabs across all windows first, holding discard until live work
(`running_where`) is confirmed. `repos::places::sheets::delete` and `remote::api::remove_host` use it; `Homeless` calls
`dock::close_window`. Rejected: keeping the docked-terminal-only refusal in `repos::places::sheets`.
Rule: `dock::closing::confirm_leave`, `dock::closing::running_where`, `chat::tabs::live_in`.
Tests: `deleting_a_workspace_or_machine_asks_about_unsaved_files_and_live_work`,
`places_of_other_machines_are_found_and_opened_by_keys`, `a_window_leaves_a_workspace_that_its_machine_no_longer_has`.
To look at: global plugin disable and remote past-chat bulk clear still skip other-window cleanup.

## Server reads share one bounded lane
With the VPN off, silent tracker calls filled the 16 common worker threads and froze git, files, and diffs.
Decided: `Call::asks` marks server calls (forge by `read.asks()`, tracker reads except `Sources`). `dispatch` uses the
4-thread server lane via `Call::asks`, `host` uses `Need::Server`, and tracker actions share it.
Rejected: a separate tracker lane or an exhaustive per-call lane enum. Rule: `Call::asks` (`calls/dispatch.rs`),
`Need::Server` (`host/exec/snap.rs`).
Tests: `a_silent_tracker_leaves_common_reads_free`, `tracker_fields_wait_for_the_server_lane`.
To look at: plugin external-doc reads in `host/exec/rows.rs` were left outside this scope.

## Timeouts scale with payload size on slow links
Over a slow link, image prompts timed out in 5 s / 12 s with no way back into the box, and big snapshots dropped every
12 s while buffered pages drained.
Decided: `transfer_timeout(base, bytes)` (64 KiB/s) extends client call sends, paired host opening frames (capped at
`MAX_FRAME`), and host snapshot acks; strangers keep 5 s. Client `greet` gives the first snapshot page `SILENCE`.
"Put back in the box" checks receipts and restores drafts/images; `Frame.invalidations` skips unknown variants.
Rejected: chunking opening frames, changing the wire protocol, or dropping transcripts from the first snapshot.
Rule: `transfer_timeout`, `read_invalidations`, `ChatView::check_receipt`.
Tests: `a_slow_link_carries_a_big_snapshot_and_a_large_prompt`, `a_slow_first_snapshot_page_gets_silence_not_dial`,
`unknown_invalidations_from_a_newer_host_do_not_drop_the_link`,
`a_message_with_a_picture_can_be_put_back_in_the_box_after_the_line_breaks`.
To look at: older hosts keep a 5 s opening-frame limit; receipt-checked "Put back in the box" recovers drafts.

## Terminals survive background close and keep failed commands
Closing the last window while staying running dropped `LetGo`, making a duplicate follower on reopen; windowless exited
shells leaked in `Terminals.docked`; failed command tabs closed immediately, hiding the error.
Decided: `dock::terminals::let_go` keeps `LetGo` on the last window; `terminal::docked_doc_in` matches live sessions by
`(scope, HostedPty::same)`. `Terminals::track` forgets windowless exited shells and keeps failed command tabs open.
Rejected: detaching remote sessions or pruning `LetGo` by index. Rule: `docked_doc_in`, `let_go`, `keep_after_exit`.
Tests: `reopening_the_window_keeps_remote_terminals_controllable_and_forgets_exited_ones`,
`a_command_that_fails_keeps_its_tab_open_while_a_clean_exit_closes_it`.
To look at: "Continue in a terminal" still opens in whichever mission is current after its async setup finishes.

## End chat stops busy agents and refuses terminal mode
"End chat" closed busy or terminal-attached chats immediately, unlike Archive.
Decided: `chat::end` refuses terminal mode, stops busy sessions via `workset::end_agents`, re-checks idle/non-terminal
state, archives, and closes. `SessionChat::end_off` disables it when offline or in a terminal.
Rejected: routing `End chat` blindly through `history_edit`. Rule: `chat::end`, `SessionChat::end_off`.
Tests: `end_chat_refuses_terminal_mode_and_stops_busy_agent_before_closing`, `end_chat_is_disabled_while_offline`,
`end_chat_is_disabled_while_in_a_terminal`.

## Git locks: network off checkout locks, worktrees on the common dir
Checks, fetches, prunes, and remote branch deletes held `git::locked` over slow work (stalling saves and commits), and
worktree adds/removes locked only their checkout and ignored cancel.
Decided: `acceptance::apply_row` drops locks before checks/pushes (`publish::send` uses `sync_lock`). `prune`,
`fetch_mr`, and `fetch_refs` hold only `sync_lock` over the fetch (`fetch_mr` locks only to read `FETCH_HEAD`);
`delete_remote` takes no checkout lock. `Code::save_button` shows `Saving…`. `locked_common` locks checkout then
`common_lock` (skipping if equal) for worktrees (`worktree`, `council::tree`, `tasks::tree`); `hookless_cancel` /
`hookless_checkout` pass `cancel` (rebase temp cleanup stays uncancelled).
Rejected: holding checkout locks across network or gate work, or locking only the common dir without the checkout.
Rule: `git::locked_common`, `hookless_cancel`, `Code::save_button`, `sessions::acceptance::apply_row`.
Tests: `a_running_check_does_not_hold_git_locks_or_block_other_missions`, `prune_holds_sync_lock_while_fetching`,
`fetch_mr_holds_sync_lock_while_fetching`, `saving_shows_saving_while_the_write_waits`,
`worktree_add_and_remove_serialize_on_the_common_git_dir_across_checkouts`,
`cancelling_worktree_add_and_remove_stops_git`, `prepare_honours_cancel_and_never_masks_its_result_with_cleanup`.
To look at: other long ops (`acceptance::draft`, `sessions::naming`) still hold their locks as before.

## Hung local sockets, remote bridges, MCP servers, and held steers bound their wait
Frozen local peers, half-closed remote streams, hung MCP servers, or un-replayed steers leaked threads or hung calls.
Decided: `owner::ask` sets 15 s timeouts (300 s read for `Ask::Env`) and a 1 MiB cap; `Bound::serve` caps 32 clients
with 15 s timeouts. `host::http::serve` sets 15 s read/write timeouts and caps header lines at 8 KiB.
`remote::link::bridge_with` wraps `write` in `timeout(DIAL)` after `read` ends. `mcp::test` stops any running server
while sharing an in-flight start; two consecutive timeouts kill it. `claude::Client::ended` skips holding non-cancelled
errors and `Live::cancel` releases held results as `Unknown`.
Rejected: a thread pool or semaphore in `host::http`, cancelling in-flight MCP starts, or skipping cancelled holds.
Rule: `owner::ask`, `Bound::serve`, `host::http::serve`, `remote::link::bridge_with`, `plugins::mcp::test`.
Tests: `ask_times_out_on_a_silent_server_and_caps_oversized_replies`,
`serve_times_out_silent_clients_and_caps_header_lines`, `bridge_times_out_stalled_write_after_peer_closes_send_side`,
`server_times_out_silent_clients_and_caps_concurrent_connections`,
`test_restarts_a_hung_server_and_two_timeouts_in_a_row_stop_it`,
`cancel_releases_a_held_steer_result_and_errors_do_not_hold`.
To look at: `owner::windows::set_timeouts` is a no-op on Windows named pipes; `claude::Client::ended` still holds when
`st.cancelled` is true so an interrupted turn with a steer ends as one cancelled turn.

## Small ones
- `owner::watch_window_close` reads `Closing.stay` (`Shell::new` clears it)
  (`keeping_work_in_the_background_survives_an_ask_window`).
- Non-native close routes via `kit::frame::set_cross` (`the_cross_the_app_draws_asks_as_the_one_of_the_system`).
- `plugins::retain_hosted` keeps TUI PTYs in `Consent`
  (`updating_a_hosted_plugin_keeps_its_tui_in_consent_until_approved_or_disabled`).
- `wait_land` drops stale runs, `SILENCE` stops (`wait_land_ignores_stale_failure_on_retry_and_stops_on_disconnect`).
- Unix `git::runner::command` detaches `Kind::Network` (`network_git_runs_in_its_own_detached_session`).
- `watch_process` checks `has_ready()`, replies without a pattern
  (`watching_a_process_without_a_ready_pattern_says_so_at_once_and_watches_its_exit`).
- `session_cli::answer` prints choices, submits `answer_questions`
  (`questions_print_choices_and_submit_answers_and_refused_answers_report_errors`).
- `rpc::Daemon` and `mcp::Server` call `stop()` on send error; `Daemon::alive` checks `proc.running()`
  (`broken_stdin_stops_and_evicts_plugin_and_alive_tracks_process`).
- `remote::host::feed` pulses on `pulse_at` (`noisy_updates_from_another_workspace_do_not_starve_the_heartbeat`).
- `host::http::Entry` sets `ended` on drop/breach under `backend::with_end`
  (`dropping_or_breaching_a_route_sets_call_ended_for_in_flight_tool_calls`).
- `HostUpdates::question` says turns/processes end, terminals stay (`a_machine_updates_and_restarts_after_a_yes`).
