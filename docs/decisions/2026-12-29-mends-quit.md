2026-12-29

# Quit guards, workspace closing, waits, terminals, and restarts

## One list of work that ends with the app

Quit, last-window close, update restart, and local service restart disagreed on what ends with the app: running
terminal commands and Git ops were killed silently, processes were listed once per window, idle chats and idle shell
prompts triggered needless prompts, local Linux service updates skipped unsaved-file checks, and Quit with no open
window exited without asking.
Decided: `dock::closing::running` is the single list of local work that ends with the app. It collects non-quiet chats
via `chat::tabs::live_in` (`is_live`: actively preparing or `!session.quiet()`, excluding workers), workers and
councils, local defined processes once, local activity ops, and busy non-broker PTYs from `Ptys::ends_with_app`
(excluding broker shells, idle prompts, and plugin pages). Quit with work or unsaved files and no window opens one
through `ShellHost::show`. Local `HostUpdates` names `running` and gates through `dock::confirm_host_restart`, which
checks unsaved files without calling `cx.quit()` so the service manager stops the app.
Rejected: a live-work hook inside `terminal`, keeping `terminal::live`, or a new multi-exit abstraction.
Rule: `dock::closing::running`, `chat::tabs::is_live`, `Ptys::ends_with_app`, `dock::closing::confirm_host_restart`.
Tests: `quitting_names_running_processes_once_and_asks_about_ops_and_terminals`,
`an_update_names_a_running_terminal_command_and_not_an_idle_prompt`,
`a_restart_names_only_chats_that_are_working`,
`a_local_service_update_names_running_work_and_asks_about_unsaved_files`,
`quitting_without_a_window_opens_one_when_work_is_running`.

To look at: `Activity.ops` names every running local op. Three tests in `crates/app/src/owner/tests.rs` now attach a
running test session where they previously tested quit and background-keep with idle chats.

## Updates stage first, check again, and relaunch last

While an update unpacked and verified, edits typed into discarded tabs, newly edited files, and agents started during
the wait were silently dropped or cut off once the install finished.
Decided: `Install::apply` stages the verified package; `Install::start_again` starts it right before `cx.quit()`.
`dock::closing::confirm_restart` snapshots running work and approved discarded drafts before `run`, re-checks after
`run` succeeds, and asks again only for what is new. Cancelling leaves edits intact and leaves the update staged for
the next start. Before relaunching, discarded tabs finish and `save_drafts` plus `blocking::save` flush to disk.
Rejected: unpacking and running a trial start automatically after download (larger lifecycle and rollback change).
Rule: `Install::apply`, `Install::start_again`, `Update::start_again`, `dock::closing::confirm_restart`.
Test: `work_and_edits_begun_during_an_update_are_asked_about`.

To look at: if the user cancels the second prompt after `apply_ready` replaced the bundle on disk, `Update.state`
stays `Installing` for the rest of that run while the installed update waits for the next launch.

## Deleting a workspace or disconnecting a machine checks all windows

Deleting a workspace open in another window silently dropped unsaved edits, killed running agents, and closed homeless
windows through bare `remove_window()`; disconnecting a remote machine silently dropped unsaved remote edits.
Decided: `dock::closing::confirm_leave` checks unsaved tabs across all windows for the target scopes first, holding
discard until live work (`running_where`, using `chat::tabs::is_live`) is confirmed. Both
`repos::places::sheets::delete` and `remote::api::remove_host` use it, and `shell::Event::Homeless` calls
`dock::close_window`.
Rejected: keeping the docked-terminal-only refusal in `repos::places::sheets`.
Rule: `dock::closing::confirm_leave`, `dock::closing::running_where`, `chat::tabs::live_in`.
Tests: `deleting_a_workspace_or_machine_asks_about_unsaved_files_and_live_work`,
`places_of_other_machines_are_found_and_opened_by_keys`,
`a_window_leaves_a_workspace_that_its_machine_no_longer_has`.

To look at: global plugin disable and remote past-chat bulk clear still skip other-window cleanup.

## Server reads share one bounded lane

With the VPN off, silent tracker calls filled the 16 common worker threads and froze git, files, and diffs.
Decided: `Call::asks` decides whether a call asks a server (forge by `read.asks()`, tracker reads except `Sources`).
`dispatch` picks the 4-thread server lane via `Call::asks`, `host` uses `Need::Server` for tracker fields, and tracker
actions (`jira.rs`, `calls/jira.rs`) run on that same lane.
Rejected: a separate tracker lane or an exhaustive per-call lane enum.
Rule: `Call::asks` in `crates/kernel/src/calls/dispatch.rs`, `Need::Server` in `crates/kernel/src/host/exec/snap.rs`.
Tests: `a_silent_tracker_leaves_common_reads_free`, `tracker_fields_wait_for_the_server_lane`.

To look at: plugin external-doc reads in `host/exec/rows.rs` were left outside this scope.

## Timeouts scale with payload size on slow links

Over a slow link, prompts with pictures timed out in 5 s on the host and 12 s on the client with no way back into the
box, and big workspace snapshots dropped every 12 s while buffered pages drained.
Decided: `transfer_timeout(base, bytes)` beside `ACK_TIMEOUT` (at 64 KiB/s) extends deadlines for client call sends,
paired host opening frames (capped at `MAX_FRAME`), and host snapshot acks; strangers still time out at 5 s. Client
`greet` gives the first snapshot page `SILENCE` instead of `DIAL`. "Put back in the box" on an unconfirmed prompt
checks the receipt and restores the draft and images when the host says it did not get or returned it.
`Frame.invalidations` skips unknown variants from newer hosts on the same protocol.
Rejected: chunking opening frames or changing the wire protocol; dropping transcripts from the first snapshot.
Rule: `transfer_timeout`, `read_invalidations`, `ChatView::check_receipt`.
Tests: `a_slow_link_carries_a_big_snapshot_and_a_large_prompt`, `a_slow_first_snapshot_page_gets_silence_not_dial`,
`unknown_invalidations_from_a_newer_host_do_not_drop_the_link`,
`a_message_with_a_picture_can_be_put_back_in_the_box_after_the_line_breaks`.

To look at: older 0.11.3 hosts keep a 5 s opening-frame limit; receipt-checked "Put back in the box" recovers drafts.

## Terminals survive background close and keep failed commands

Closing the last window while staying running dropped `LetGo`, creating a duplicate follower `Session` on reopen;
windowless exited shells leaked in `Terminals.docked`; failed command tabs closed immediately, hiding the error.
Decided: `dock::terminals::let_go` keeps `LetGo` on the last window; `terminal::docked_doc_in` also matches live
sessions by `(scope, HostedPty::same)`. `Terminals::track` forgets shells that exit with no window open and keeps
command tabs open on non-zero exit (`Session::running` returns `!self.ended`).
Rejected: detaching remote viewer sessions on close or pruning `LetGo` by index.
Rule: `docked_doc_in`, `dock::terminals::let_go`, `Session::keep_after_exit`.
Tests: `reopening_the_window_keeps_remote_terminals_controllable_and_forgets_exited_ones`,
`a_command_that_fails_keeps_its_tab_open_while_a_clean_exit_closes_it`.

To look at: "Continue in a terminal" still opens in whichever mission is current after its async setup finishes.

## End chat stops busy agents and refuses terminal mode

"End chat" closed busy or terminal-attached chats immediately, unlike Archive.
Decided: `chat::end` refuses terminal mode, stops busy sessions via `workset::end_agents`, re-checks idle and
non-terminal state, archives, and closes. `SessionChat::end_off` disables the item when offline or in a terminal.
Rejected: routing `End chat` blindly through `history_edit`, which rejects unowned, missing-folder, or starting chats.
Rule: `chat::end`, `SessionChat::end_off`.
Tests: `end_chat_refuses_terminal_mode_and_stops_busy_agent_before_closing`, `end_chat_is_disabled_while_offline`,
`end_chat_is_disabled_while_in_a_terminal`.

## Long checks and pushes run outside repository and session locks

Repository checks held `git::locked_pair(repo, checkout)` throughout, stalling snapshots and blocking other missions'
`apply_row` behind the global sessions lock.
Decided: `sessions::acceptance::apply_row` drops the sessions lock after loading the member, validates under
`git::locked_pair`, and releases it before `gate::run_for_review`, `publish::publish`, or `publish::push`.
`publish::send` takes `git::pull::sync_lock` around the network push; `publish::publish` locks only upstream config.
Rejected: holding `git::locked_pair` across checks or pushes (`gate::run_for_review` re-checks HEAD and cleanness).
Rule: `sessions::acceptance::apply_row`, `sessions::acceptance::publish::send`.
Test: `a_running_check_does_not_hold_git_locks_or_block_other_missions`.

To look at: other long operations holding git or session locks (`acceptance::draft`, `sessions::naming`, `tasks::tree`)
were left unchanged.

## Small ones

- `owner::watch_window_close` reads `Closing.stay` instead of `mem::take`, cleared in `Shell::new` via
  `owner::clear_stay`, so popup ask windows do not quit headless runs; test
  `keeping_work_in_the_background_survives_an_ask_window`.
- Non-native window close button already wires through `kit::frame::set_cross` to `dock::closing::close_window`;
  watched by `the_cross_the_app_draws_asks_as_the_one_of_the_system`.
