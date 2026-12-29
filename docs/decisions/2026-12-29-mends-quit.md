2026-12-29

# Quit guards, workspace closing, waits, terminals, and restarts

## One list of work that ends with the app
Quit, last-window close, update restart, and local service restart disagreed on what ends with the app: running shells,
Git ops, and installs were cut off silently, processes were named per window, idle chats triggered warnings, the update
banner froze stale work, Linux updates skipped unsaved checks, and windowless Quit exited without asking.
Decided: `dock::closing::running` lists local work that ends with the app: non-quiet chats (`chat::tabs::is_live`),
workers, councils, local processes once, local activity ops, busy non-broker PTYs (`Ptys::ends_with_app`), and installs
(`Update::installing`). `Updates` observes these and reads `running` live. Windowless Quit with work or unsaved files
opens a window (`ShellHost::show`); local `HostUpdates` uses `dock::confirm_host_restart`.
Rejected: a live-work hook in `terminal`, keeping `terminal::live`, or a new multi-exit abstraction.
Rule: `dock::closing::running`, `chat::tabs::is_live`, `Ptys::ends_with_app`, `Update::installing`.
Tests: `quitting_names_running_processes_once_and_asks_about_ops_and_terminals`,
`an_update_names_a_running_terminal_command_and_not_an_idle_prompt`, `a_restart_names_only_chats_that_are_working`,
`the_restart_warning_updates_as_live_work_ends`, `quitting_without_a_window_opens_one_when_work_is_running`,
`quitting_while_installing_asks_and_an_undone_update_is_told_at_start`,
`a_local_service_update_names_running_work_and_asks_about_unsaved_files`.
To look at: `Activity.ops` names every running local op. Three tests in `crates/app/src/owner/tests.rs` now attach a
running test session where they previously tested quit and background-keep with idle chats.

## Updates stage first, check again, clean stray files, and relaunch last
Edits and agents started during install were lost; on Windows NSIS spawned early from `%TEMP%` before quit hooks ran;
interrupted macOS/Linux updates left `.detached-update-*` or `.new` files and rolled back silently.
Decided: `Install::apply` stages it (Windows: unique `Detached-setup-*.exe` in `cache_dir`); `Install::start_again`
runs before `cx.quit()` (Windows: hidden PowerShell waits on this PID so quit hooks finish first). `confirm_restart`
re-checks live work and unsaved tabs after `apply` and flushes `save_drafts` + `blocking::save`. `update::clean_stale`
and `mac::recover_and_clean` sweep stale files/dirs, and `mark_undone`/`take_undone` notifies after an undone swap.
Rejected: automatic post-download trial starts or env-var rollback signals.
Rule: `Install::apply`, `Install::start_again`, `update::clean_stale`, `mac::recover_and_clean`, `confirm_restart`.
Tests: `work_and_edits_begun_during_an_update_are_asked_about`, `orphan_staging_dirs_are_removed_without_a_journal`,
`windows_updates_stage_uniquely_in_cache_and_stale_files_are_cleaned`.
To look at: if PowerShell fails to spawn on Windows, `relaunch_windows` starts NSIS directly. Cancelling the second
prompt leaves `Update.state` at `Installing` (`applied` avoids re-asking). Undone swaps leave `updates/.undone` until
a newer build clears it.

## Deleting a workspace or disconnecting a machine checks all windows
Deleting a workspace open in another window dropped unsaved edits, killed agents, and closed homeless windows via bare
`remove_window()`; disconnecting a remote machine dropped unsaved remote edits.
Decided: `dock::closing::confirm_leave` checks unsaved tabs across all windows for the target scopes first, holding
discard until live work (`running_where`) is confirmed. Both `repos::places::sheets::delete` and
`remote::api::remove_host` use it, and `shell::Event::Homeless` calls `dock::close_window`.
Rejected: keeping the docked-terminal-only refusal in `repos::places::sheets`.
Rule: `dock::closing::confirm_leave`, `dock::closing::running_where`, `chat::tabs::live_in`.
Tests: `deleting_a_workspace_or_machine_asks_about_unsaved_files_and_live_work`,
`places_of_other_machines_are_found_and_opened_by_keys`, `a_window_leaves_a_workspace_that_its_machine_no_longer_has`.
To look at: global plugin disable and remote past-chat bulk clear still skip other-window cleanup.

## Server reads share one bounded lane
With the VPN off, silent tracker calls filled the 16 common worker threads and froze git, files, and diffs.
Decided: `Call::asks` marks calls asking a server (forge by `read.asks()`, tracker reads except `Sources`). `dispatch`
uses the 4-thread server lane via `Call::asks`, `host` uses `Need::Server`, and tracker actions share that lane.
Rejected: a separate tracker lane or an exhaustive per-call lane enum.
Rule: `Call::asks` in `crates/kernel/src/calls/dispatch.rs`, `Need::Server` in `crates/kernel/src/host/exec/snap.rs`.
Tests: `a_silent_tracker_leaves_common_reads_free`, `tracker_fields_wait_for_the_server_lane`.
To look at: plugin external-doc reads in `host/exec/rows.rs` were left outside this scope.

## Timeouts scale with payload size on slow links
Over a slow link, prompts with pictures timed out in 5 s (host) / 12 s (client) with no way back into the box, and big
workspace snapshots dropped every 12 s while buffered pages drained.
Decided: `transfer_timeout(base, bytes)` beside `ACK_TIMEOUT` (at 64 KiB/s) extends deadlines for client call sends,
paired host opening frames (capped at `MAX_FRAME`), and host snapshot acks; strangers keep 5 s. Client `greet` gives
the first snapshot page `SILENCE` instead of `DIAL`. "Put back in the box" checks receipts and restores drafts and
images; `Frame.invalidations` skips unknown variants.
Rejected: chunking opening frames or changing the wire protocol; dropping transcripts from the first snapshot.
Rule: `transfer_timeout`, `read_invalidations`, `ChatView::check_receipt`.
Tests: `a_slow_link_carries_a_big_snapshot_and_a_large_prompt`, `a_slow_first_snapshot_page_gets_silence_not_dial`,
`unknown_invalidations_from_a_newer_host_do_not_drop_the_link`,
`a_message_with_a_picture_can_be_put_back_in_the_box_after_the_line_breaks`.
To look at: older hosts keep a 5 s opening-frame limit; receipt-checked "Put back in the box" recovers drafts.

## Terminals survive background close and keep failed commands
Closing the last window while staying running dropped `LetGo`, making a duplicate follower `Session` on reopen;
windowless exited shells leaked in `Terminals.docked`; failed command tabs closed immediately, hiding the error.
Decided: `dock::terminals::let_go` keeps `LetGo` on the last window; `terminal::docked_doc_in` matches live sessions by
`(scope, HostedPty::same)`. `Terminals::track` forgets shells exited with no window and keeps failed command tabs open.
Rejected: detaching remote viewer sessions on close or pruning `LetGo` by index.
Rule: `docked_doc_in`, `dock::terminals::let_go`, `Session::keep_after_exit`.
Tests: `reopening_the_window_keeps_remote_terminals_controllable_and_forgets_exited_ones`,
`a_command_that_fails_keeps_its_tab_open_while_a_clean_exit_closes_it`.
To look at: "Continue in a terminal" still opens in whichever mission is current after its async setup finishes.

## End chat stops busy agents and refuses terminal mode
"End chat" closed busy or terminal-attached chats immediately, unlike Archive.
Decided: `chat::end` refuses terminal mode, stops busy sessions via `workset::end_agents`, re-checks idle/non-terminal
state, archives, and closes. `SessionChat::end_off` disables the item when offline or in a terminal.
Rejected: routing `End chat` blindly through `history_edit`, which rejects unowned, missing-folder, or starting chats.
Rule: `chat::end`, `SessionChat::end_off`.
Tests: `end_chat_refuses_terminal_mode_and_stops_busy_agent_before_closing`, `end_chat_is_disabled_while_offline`,
`end_chat_is_disabled_while_in_a_terminal`.

## Git locks: network off checkout locks, worktrees on the common dir
Checks, fetches, prunes, and remote branch deletes held `git::locked` over slow work (stalling saves and commits while
Save vanished), and worktree adds/removes locked only their checkout and ignored cancel.
Decided: `acceptance::apply_row` drops locks before checks/pushes (`publish::send` uses `sync_lock`). `prune`,
`fetch_mr`, and `fetch_refs` hold only `sync_lock` over the fetch (`fetch_mr` locks only to read `FETCH_HEAD`);
`delete_remote` takes no checkout lock. `Code::save_button` shows a busy `Saving…` button while saving. `locked_common`
locks checkout then `common_lock` (skipping if equal) for worktree writes (`worktree`, `council::tree`, `tasks::tree`),
and `hookless_cancel`/`hookless_checkout` pass `cancel` (rebase temp cleanup stays uncancelled).
Rejected: holding checkout locks across network or gate work, or locking only the common dir without the checkout.
Rule: `git::locked_common`, `hookless_cancel`, `Code::save_button`, `sessions::acceptance::apply_row`.
Tests: `a_running_check_does_not_hold_git_locks_or_block_other_missions`, `prune_holds_sync_lock_while_fetching`,
`fetch_mr_holds_sync_lock_while_fetching`, `saving_shows_saving_while_the_write_waits`,
`worktree_add_and_remove_serialize_on_the_common_git_dir_across_checkouts`,
`cancelling_worktree_add_and_remove_stops_git`, `prepare_honours_cancel_and_never_masks_its_result_with_cleanup`.
To look at: other long ops (`acceptance::draft`, `sessions::naming`) still hold their locks as before.

## Hung IPC peers, MCP servers, and un-replayed steers bound their wait
A frozen owner hung launches and CLI calls forever; a hung MCP server stayed stuck across "Try its tools"; and stopping
or erroring a Claude turn with an un-replayed steer held the result for 60 s and triggered a forced kill.
Decided: `owner::ask` sets 15 s timeouts (300 s read for interactive `Ask::Env`) and a 1 MiB reply cap; `Bound::serve`
caps concurrent connections at 32 with 15 s socket timeouts in `answer`. `mcp::test` stops any running server while
keeping an in-flight start shared, and two consecutive `Broken::TimedOut` calls kill the server (reset on any reply).
`claude::Client::ended` skips holding non-cancelled errors and `Live::cancel` releases held results as `Unknown`.
Rejected: cancelling an in-flight MCP start from `mcp::test`, or skipping the hold on already-cancelled Claude turns.
Rule: `owner::ask`, `owner::Bound::serve`, `plugins::mcp::test`, `Server::request_with_host`, `claude::Client::ended`.
Tests: `ask_times_out_on_a_silent_server_and_caps_oversized_replies`,
`server_times_out_silent_clients_and_caps_concurrent_connections`,
`test_restarts_a_hung_server_and_two_timeouts_in_a_row_stop_it`,
`cancel_releases_a_held_steer_result_and_errors_do_not_hold`.
To look at: `owner::windows::set_timeouts` is a no-op because Windows named pipes use blocking `File` handles.
`claude::Client::ended` still holds a result when `st.cancelled` is true so an interrupted turn with a steer in flight
ends as one cancelled turn instead of leaking a second turn.

## Small ones
- `owner::watch_window_close` reads `Closing.stay` (cleared in `Shell::new` via `owner::clear_stay`), so ask popups do
  not quit headless runs (`keeping_work_in_the_background_survives_an_ask_window`).
- Non-native close routes via `kit::frame::set_cross` to `close_window`
  (`the_cross_the_app_draws_asks_as_the_one_of_the_system`).
- `plugins::retain_hosted` keeps hosted TUI PTYs alive in `Consent`
  (`updating_a_hosted_plugin_keeps_its_tui_in_consent_until_approved_or_disabled`).
- `wait_land` ignores stale `Run.results`, watches `Remote`, stops after `SILENCE`
  (`wait_land_ignores_stale_failure_on_retry_and_stops_on_disconnect`).
- Unix `git::runner::command` uses `detach_session` for `Kind::Network` so SSH skips `/dev/tty`
  (`network_git_runs_in_its_own_detached_session`).
- `watch_process` checks `has_ready()`, replies at once without a pattern, nullable `Process.ready`
  (`watching_a_process_without_a_ready_pattern_says_so_at_once_and_watches_its_exit`).
- `session_cli::answer` prints question choices, calls `answer_questions`, and reports refused answers
  (`questions_print_choices_and_submit_answers_and_refused_answers_report_errors`).
