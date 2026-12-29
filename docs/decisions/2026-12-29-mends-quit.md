2026-12-29

# Server waits, slow links, terminals, ending chats, and restarts

## Server reads share one bounded lane

With the VPN off, silent tracker calls filled the 16 common worker threads and froze git, files, and diffs.
`Call::asks` now decides whether a call asks an external server: forge reads by `read.asks()`, and every tracker read
except local `Sources`. `dispatch` uses it to pick the 4-thread server lane, `host` treats tracker fields like forge
fields via `Need::Server`, and tracker actions (`jira.rs` and `calls/jira.rs`) run in the same server lane.
This isolates stalled servers without adding another pool.
Rejected: a separate lane for trackers or an exhaustive lane enum per call, both unneeded while one 4-thread server
lane already exists.
Rule: `Call::asks` in `crates/kernel/src/calls/dispatch.rs` and `Need::Server` in `crates/kernel/src/host/exec/snap.rs`.
Tests: `a_silent_tracker_leaves_common_reads_free` and `tracker_fields_wait_for_the_server_lane`.

To look at: plugin external-doc reads (`externalDocs`/`externalDoc`) in `host/exec/rows.rs` also touch plugins and
were left untouched as outside this scope.

## Timeouts scale with payload size on slow links

Over a slow uplink, a message with a screenshot timed out in 5 s on the host and 12 s on the client, with no way to
put an unconfirmed message back in the box. A large workspace snapshot also dropped every 12 s because the host counted
silence while five buffered 256 KiB pages were still draining, and the client shared the 5 s dial limit with the first
page.
One helper, `transfer_timeout(base, bytes)` beside `ACK_TIMEOUT` (at 64 KiB/s), now extends the deadline on both sides:
client call sends (`invoke`, `write_call`), paired hosts reading the opening frame (`serve::opening`, capped at
`MAX_FRAME`), and host snapshot acks (`remote/host.rs` using the byte count from `pages::send`). Unpaired strangers
still time out at 5 s. On the client, `greet` gives the first snapshot page `SILENCE` instead of `DIAL`. For an
unconfirmed outgoing message, "Put back in the box" checks the host receipt first and restores the draft and images
only when the machine says it did not receive or returned the message. `Frame.invalidations` skips unknown variants
from newer hosts on the same protocol.
Rejected: chunking opening frames or changing the wire protocol, which would break older hosts; omitting transcripts
from the first snapshot frame, left for separate work.
Rule: `transfer_timeout` in `crates/kernel/src/calls.rs`, `read_invalidations` in
`crates/kernel/src/remote/projection.rs`, and `ChatView::check_receipt` in `crates/app/src/chat/view/outgoing.rs`.
Tests: `a_slow_link_carries_a_big_snapshot_and_a_large_prompt`, `a_slow_first_snapshot_page_gets_silence_not_dial`,
`unknown_invalidations_from_a_newer_host_do_not_drop_the_link`, and
`a_message_with_a_picture_can_be_put_back_in_the_box_after_the_line_breaks`.

To look at: older 0.11.3 hosts still keep a fixed 5 s opening-frame limit, so large uploads to them still fail;
receipt-checked "Put back in the box" recovers the draft and images there.

## Terminals survive background window close and keep failed commands

Closing the last window while the app stayed running in the background dropped `LetGo`, so reopening a window created a
second `Session` for the same remote shell and locked the user out as a follower. Shells that exited with no window
open remained in `Terminals.docked`, and commands run in a tab closed immediately when they failed, hiding the error.
`dock::terminals::let_go` now keeps `LetGo` even on the last window. `terminal::docked_doc_in` matches an existing live
session by id or by matching `(scope, HostedPty::same)` so reopening never attaches a duplicate. `Terminals::track`
forgets shells that exit while no window is open, and leaves a command tab open when it exits non-zero;
`Session::running` returns `!self.ended` for command tabs so closing a finished error tab does not prompt.
Rejected: detaching and reattaching remote viewer sessions on close, or pruning `LetGo` entries by index (which would
misalign `Strip::load`).
Rule: `docked_doc_in` in `crates/app/src/terminal/mod.rs`, `let_go` in `crates/app/src/dock/terminals.rs`, and
`Session::keep_after_exit` in `crates/app/src/terminal/session.rs`.
Tests: `reopening_the_window_keeps_remote_terminals_controllable_and_forgets_exited_ones` and
`a_command_that_fails_keeps_its_tab_open_while_a_clean_exit_closes_it`.

To look at: "Continue in a terminal" still opens its tab in whichever mission is current after its async setup
finishes; fixing mission targeting and focus after await was left open.

## End chat stops busy agents and refuses terminal mode

Choosing "End chat" while an agent was working or open in a terminal closed the chat immediately, unlike Archive.
`chat::end` now refuses chats in terminal mode, stops busy sessions through `workset::end_agents`, re-checks that the
chat is idle and not in a terminal, archives the conversation, and only then closes the chat. In the UI menu,
`SessionChat::end_off` disables "End chat" when the machine is disconnected or the chat is in a terminal.
Rejected: routing `End chat` blindly through `history_edit`, because `history_edit` rejects unowned external chats and
chats whose folder disappeared, and does not cover starting chats with no conversation id yet.
Rule: `chat::end` in `crates/kernel/src/chat/registry.rs` and `SessionChat::end_off` in
`crates/app/src/chat/open/history.rs`.
Tests: `end_chat_refuses_terminal_mode_and_stops_busy_agent_before_closing`, `end_chat_is_disabled_while_offline`, and
`end_chat_is_disabled_while_in_a_terminal`.

## Restart prompts list only live work and protect unsaved files on local services

Restart and quit prompts listed every open chat with history even after its agent finished, hiding which chats were
actually working. On local host services, Machines update and restart used a static sentence and skipped unsaved-file
checks.
`chat::live` now lists only non-worker chats that are actively preparing or whose session is not `quiet()`. For local
scopes, `HostUpdates::question` names `dock::running(cx)` and `HostUpdates::run` goes through
`dock::confirm_host_restart` (the shared `confirm_for_exit` unsaved-file guard, without calling `cx.quit()` so the
service manager stops the app).
Rejected: a new multi-exit abstraction; sharing `confirm_for_exit` with `confirm_restart` keeps one rule.
Rule: `chat::live` in `crates/app/src/chat/tabs.rs`, `confirm_host_restart` in `crates/app/src/dock/closing.rs`, and
`HostUpdates` in `crates/app/src/remote/host_update.rs`.
Tests: `a_restart_names_only_chats_that_are_working`,
`a_local_service_update_names_running_work_and_asks_about_unsaved_files`, and
`closing_the_last_window_can_keep_live_chats_in_the_background`.

To look at: `closing_the_last_window_can_keep_live_chats_in_the_background` in `crates/app/src/owner/tests.rs` was
updated to attach a running test session, because it previously tested background-keep with an idle chat.
