# Messages and files stay until an agent has them

2026-12-29

## One way back for unheard messages

Local prompts vanished on submit into a closed run, on Stop while steering, over restarts with a closed tab, on a
headless host, or when worktree setup ended with a disabled agent. `Session::give_back` is now the one exit for an
unheard message: it marks a receipt `Returned` or pushes to `returned`. `Chat::changed` drains every session into
`Chat::kept.returned` (appending, never replacing) and saves it in `chat.queue`. With a box (`has_box`), the joined
prompt enters the composer on open; without one, it waits in the resting queue (`holds_queue`) and does not count as
work. `Session::return_queue` returns queued prompts at once while a steer runs; `Chat::submit_or_queue` queues
refused held prompts. One path keeps words and files over closed tabs, restarts, swaps and headless hosts.
Rejected: RAM-only `Composers` or writing straight into the draft (lost on quit or mixed with typed words); client
receipts on mission start (a resting host queue already shows the message with `Send now`).
Rule: `Session::give_back`, `Chat::take_back_from`, `Chat::submit_or_queue`. Tests (`session::tests::restart`):
`a_message_to_a_conversation_open_elsewhere_comes_back_to_the_box`, `a_steer_and_a_stop_lose_nothing`,
`what_a_stop_gives_back_waits_for_the_box_over_a_restart`, `without_a_box_what_a_stop_gives_back_waits_in_the_queue`.
To look at: `has_box` is never cleared on tab close; a local chat opened headless by a wake keeps `has_box == false`
and leaves stopped prompts in its queue rather than the box.

## Files alone begin a turn

A chat begun with only an image or file had no conversation id, vanished on restart and broke `has_heard` and turn
boundaries. `Item::is_user_turn` now matches `Item::User` and `Item::Attached`, `topic_of` falls back to the first
file's name, and every turn check calls it. Once a mission's first message enters the session, `Chat::keep` clears
`start`, so quitting before the agent replies leaves it waiting for `Send now` on restart rather than running unasked.
Rejected: storing files inside `Item::User` (changes row layout and wire shape); keeping `start` until the first
reply (auto-sends after a quit).
Rule: `Item::is_user_turn`, `Chat::keep`. Tests: `session::tests::restart::a_chat_begun_with_a_file_alone_comes_back`,
`person messages::the_first_message_waits_too_when_the_agent_never_heard_it`.
To look at: `claude::history::summary` still drops image-only external chats, and `claude::history::history` only
checks `Update::User` when placing `PastTurn`.

## Edited waiting messages live in the session

Leaving a chat or closing a window while editing a waiting message reverted it, and Stop then Cancel sent it at once.
A local edit now lives in `Session.editing` (`Session::take_queued`); keystrokes update it via `Chat::edit_text` and
`Session::unheard` saves it on disk. Leaving a view puts the edit back (`leave_edited`). Stop returns `editing` with
the queue and `ChatView::follow_edited` closes the editor. Items taken from a resting queue keep `held = true` so
`Chat::requeue` never sends them. One owner in the kernel keeps edits across window closes, restarts and Stop.
Rejected: keeping edits only in `ChatView` or `HostDrafts`; returning to the box on every idle `requeue`.
Rule: `Session::take_queued`, `Chat::edit_text`, `Chat::requeue`, `ChatView::leave_edited`. Tests:
`person windows::a_change_of_a_waiting_message_outlives_its_window`,
`person messages::a_changed_message_comes_to_the_box_when_its_agent_is_stopped`,
`session::tests::restart::a_message_that_is_changed_outlives_the_app_once_with_its_files`,
`a_stop_gives_back_what_is_changed_and_nothing_goes`.
To look at: if a running turn ends on its own during an edit, Cancel still sends it (`can_reinsert` and `held` are
false). Remote edits go on Save or release, not per keystroke, and clicking a second waiting row does nothing.

## Retrying or editing a past message reloads its files

`Try again` after a failed file-only turn resent an earlier turn; `Try again` and `Edit` both dropped files. Now
`message_before` stops at turn boundaries (`is_user_turn`, `Woken`, `End`, `PastTurn`) and `message_at` pairs words
with adjacent `Item::Attached`. `ChatView::say_again` reloads saved copies (`read_files`) under one task (`_again`),
sending whole on `Try again` or putting words and chips (with a missing-file note) in the box. One path covers both
actions, ignores double-clicks while reading and warns when a copy is gone.
Rejected: hiding `Try again` on turns with files; separate loaders for `Edit` and `Try again`.
Rule: `ChatView::say_again`, `message_at`, `message_before`. Tests (`person messages`):
`a_message_that_failed_is_sent_again_with_its_files`, `a_message_that_was_sent_is_changed_with_its_files`.
To look at: file-only bubbles have no `Edit` button of their own, only `Try again` on failure.

## Preparing chats mirror receipts and show files

Follow-ups sent while another machine prepared worktrees stayed on `Sending…`, locked Send, hid errors and omitted
file names. `prepare::Held` now carries `receipt` in `chat::Snapshot.preparing` and `Chat::prompt_state` maps it to
`Queued`. `ChatView::preparing` renders held chips via `on_its_way` and draws `on_way` rows beneath them, reusing
live status, retry and put-back controls.
Rejected: a separate preparing-only receipt map on `Snapshot`.
Rule: `Chat::prompt_state`, `ChatView::preparing`, `on_its_way`.
Test: `person messages::what_is_written_while_a_mission_is_prepared_waits`.

## Remote waiting messages match by receipt and stay put on uncertainty

Editing or removing one of two identical or file-only waiting messages hit the wrong row; remote edits vanished on
restart; lost answers copied messages into the box; removing a row deleted its copy during Undo. `session::Snapshot`
sends `queue_receipts` beside `queue_keys`, and `ChatView::waiting_there` matches by receipt (text only for older
hosts). `Outgoing::rewrite` notifies so `ChatView::keep` saves the edit. On `WriteOutcome::Unknown`, the editor or
Undo stays; on refusal (or release), `to_box` / `Chat::removed_to_box` returns the whole prompt with files.
`Outgoing::forget_copies` clears `saved` on remove so a restored row writes fresh copies.
Rejected: tracking `queue_removed` in `ChatView::keep`; text matching on current hosts.
Rule: `ChatView::waiting_there`, `ChatView::rewrite`, `ChatView::undo_queued`, `Outgoing::forget_copies`. Tests:
`person messages::of_two_alike_the_one_that_is_changed_is_changed`,
`a_change_that_its_machine_does_not_answer_is_not_put_in_the_box`,
`a_changed_message_that_cannot_go_comes_to_the_box_with_its_files`,
`session::tests::restart::a_removed_message_that_cannot_wait_again_comes_to_the_box_whole`.
To look at: `Outgoing::forget_copies` has no test of its own (the loss takes Undo, restart and Stop within 10 s).

## Crash recovery carries unheard prompts and counts prior turns

Crashes during snapshot prep dropped or doubled local prompts; repeated or file-only prompts looked heard on restart;
retracting could delete older history and skew `whole`; a failed send stranded a retried prompt or dropped wake retry.
`Session::take_over` passes `given` to the next run; `Session::close` clears it only on Stop or normal close, and
`Session::prompted` retracts and gives back only when closed/cancelled and `given.is_some()`. `Session::to_give` counts
prior matches in `replayed + items` (matching file-only turns by chip name), and `Submission::is_heard` requires a
higher count (using after the last `PastTurn` only when history shrank). `Session::retract` scans `self.history..` and
clamps `whole`; a failed send keeps an earlier-run `given` ahead of the next `submit` and retries failed wakes.
Rejected: returning on crash (doubles after `take_over`); dropping `starts_with` in `times_in` (logs append text).
Rule: `Session::{take_over, to_give, retract, prompted}`, `Submission::is_heard`. Tests:
`session::tests::restart::a_message_that_was_not_heard_before_a_crash_goes_again_on_restart`,
`a_message_that_the_next_agent_got_after_a_crash_is_not_given_back`, `a_file_alone_is_known_by_its_name`,
`what_was_stopped_does_not_go_again_after_a_crash`, `what_is_said_again_in_the_same_words_is_not_taken_for_heard`,
`session::tests::resilience::what_did_not_go_is_taken_out_alone`, `a_report_whose_wake_failed_is_told_later`,
`a_message_that_failed_to_go_goes_before_the_next_one`.
To look at: `times_in` still uses `starts_with` (and kind when labels are absent), which can false-match after
compaction. A crash-retried prompt whose send fails stays invisible in `given` until the next prompt or restart.

## Heard receipts outlive a host restart and deferred sends keep order

`Try again` after a host restart sent an answered message twice (and queued a "now" prompt); a message pressed while
the first was in flight left out of order after the first failed. Each chat saves its last 32 heard receipts under
`chat.heard` (`Chat::keep_heard`, read with `chat.queue` in `Chat::kept_state`, cleared on close or mission delete).
`Sent` keeps `now`, and `Outgoing::can_be_lost` flips dropped host rows to `Unknown` so a lost prompt can be retried.
`ChatView::send_unsent` sends only when the prior outgoing row is `Queued` or `Sent`, and clears `unsent` on failure.
Rejected: scanning transcripts on `prompt_receipt` (breaks on identical text); auto-sending `unsent` after an error.
Rule: `Chat::keep_heard`, `Chat::kept_state`, `Outgoing::can_be_lost`, `ChatView::send_unsent`. Tests:
`person messages::a_message_the_agent_has_is_not_sent_again_after_its_machine_restarts`,
`a_message_its_machine_lost_in_a_crash_is_sent_again`, `a_message_after_one_that_did_not_arrive_stays_in_the_box`,
`session::tests::restart::receipts_are_kept_until_the_chat_is_closed`.
To look at: `ui_state` debounces writes by 500 ms; a host that crashes within half a second after the agent heard a
message has not saved `chat.heard` yet, so `Try again` would send it twice.

## Worker steer notes leave the list only after confirmation

Notes steered to a running task worker were removed from `run.notes` before confirmation, losing rejected steers and
racing with initial-turn drain. `plan::tell` gives each steered batch a receipt, tracks in-flight notes in
`Control.given` and skips them on re-steer. `plan::worker::Run::converse` removes initial notes in `has_it` and steered
notes after `worker.finish` only when `prompt_state` is `Sent`; rejected or unconfirmed notes stay for the next turn.
Rejected: persistent note IDs in `tasks.json`; draining on `open.steer` return.
Rule: `plan::tell`, `plan::worker::Run::converse`, `tasks::Run::told`. Tests (`session::plan::tests`):
`a_note_that_a_running_worker_does_not_take_goes_in_its_next_turn`, `a_worker_gets_each_note_once`.
To look at: `Run::told` matches notes by text; an `Unknown` steer stays in `run.notes` and may repeat next turn.

## Small ones

- Slow remote open: after 12 s `chat::open::opening` posts plain news and keeps watching `comes` until it arrives.
- ACP settings: `Live::dispatch` calls `ack(Err)` on error, and `Open::abandon_setting_ack` calls `live.go_on`.
- Codex history: `codex::history::metadata` skips blank lines, and `said` parses content arrays via `wire::message`.
- File-only returns: `ChatView::put_back` returns early on empty text so files alone add no blank line over a draft.
