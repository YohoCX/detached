# Running work outlives its view and keeps its own lock

2026-12-29

## Writes outlive their view, and tell() finds the person
Closing a sheet, leaving Settings, or switching workspaces killed clones, relay enrollment, and History clears, or
silently dropped failures and plugin consent prompts. Writes now run on detached tasks; failures go through
`crate::tell`, which writes to the view if `window::in_sight` holds (containers report children via `window::shows`)
and otherwise calls `kernel::activity::say`. When Settings closed before a plugin needs approval, `review` posts a
`Look` notice. Why: slow or remote work must finish when the person moves on, with one failure path. Rejected: keeping
every Settings page alive in drafts or locking sheets open until RPCs finish (blocks other work).
Holds: `crate::tell`, `window::in_sight`, `window::shows`, `plugins::settings::review`, `Add::clone_link`,
`Adding::add`, `HostUpdates::apply`, `archive::bulk::clear`, `away::resume_live`.
Tests: `app a_failure_is_told_once_wherever_the_person_is`; `person repos::a_clone_goes_on_in_another_workspace`,
`a_clone_that_failed_is_told_once_its_sheet_is_closed`, `trees::a_worktree_that_is_not_made_is_told_on_another_page`,
`forms::values_are_kept_though_the_file_is_closed_at_once`, `machines::a_relay_added_as_its_form_closes_is_kept`,
`plugins::a_plugin_that_comes_once_settings_are_closed_is_told_of`,
`settings::a_value_not_saved_is_told_once_settings_are_closed`,
`updates::a_machine_that_serves_is_updated_and_restarted_only_after_a_yes`,
`past::old_chats_go_for_good_though_another_workspace_is_opened`.
To look at: `plugins::settings`, `ConfirmSheet::decide`, `Removal::go`, `run_edit`, and `accounts::Page::save` still
use `spawn_entity_in`/`spawn_window` (check window close); `Removal::go` stops if dropped; `Rename::save` sinks early;
`accounts::Page::remove` skips `tell()`; Erase, Bring back, and Council form have no tests.

## Late replies match their own form, sheet, and text
Dismissing a saving Accounts form lost fields and errors or clobbered a new form; double-submitting a workspace or
branch sent duplicate RPCs, closed newer sheets, or yanked navigation; hiding a file wiped newer typing. Accounts
`put_away` keeps a busy form in `draft` and `save` tags it with `form.address.entity_id()`. `Name::save` guards with
`saving`, closes via `window::sink_it` (by `EntityId`), and navigates only if still on the same scope and page (else
posts an `Open` notice). Inputs clear via `kit::controls::clear_if` only if unchanged. Why: matching identity stops
late remote replies from overwriting newer work. Rejected: blocking Escape while busy or matching `window::afloat`.
Holds: `window::sink_it`, `kit::controls::clear_if`, `accounts::Page::save`, `places::sheets::Name::save`,
`NewBranch::create`. Tests: `person accounts::what_was_typed_outlives_a_closed_form_that_failed`,
`an_account_connected_late_leaves_another_form_alone`; `repos::a_workspace_one_gave_up_does_not_open`;
`settings::two_names_are_hidden_one_right_after_the_other`.
To look at: Cancel on a busy Accounts form calls `close()` and drops fields (errors still use `tell()`);
`files::settings::Page::write` still skips `tell()`; `NewBranch` has no test.

## Locks follow the item or workspace, not the whole view
One busy process locked all others and dropped agent-access clicks; a worktree install locked other workspaces; one
slow terminal open froze terminal sync everywhere and skipped `settled` on error; slow ask clicks and board drops sent
twice and failed. Busy state is now keyed per item or workspace: `(session, ask_id)` in `Answered` (`answer_once`),
process name in `Processes::busy`, `ScopeId` in `provision::Sheets` and `terminal::shared::Asked::opening`
(`Session::open` calls `settled` on error), and issue key in `BoardState::moving` (drawing dropped cards in their
target column at once). Why: independent items and workspaces stay usable on slow remote calls. Rejected: global flags.
Holds: `answer_once`, `Processes::edit_process`, `provision::Sheets`, `shared::opening`, `move_card_to_column`.
Tests: `person asks::an_act_allowed_twice_on_a_slow_line_is_answered_once`,
`processes::one_process_starts_while_another_stops`, `missions::worktrees_are_added_while_another_workspace_installs`,
`issues::a_card_dropped_twice_moves_once`.
To look at: Council fix `Take it`/`Throw away` in `today/asks.rs` lack a busy guard; `Asked::ended` is never pruned
and `terminal::shared` has no test; two worktree acts in one workspace still share one `Sheet`; moving board cards
show no busy cue and can be dragged to a third column while the first `optimistic` transition runs.

## A busy Finish sheet stays open until it ends
Pressing Escape, close, or backdrop while Finish ran dropped `Sheet` and aborted finish mid-step; opening Finish again
overwrote a running sheet. `Finish` now holds a `Vec<Entity<Sheet>>`, refuses an overlapping open with a notice, and
ignores dismiss while `busy`. Why: Finish shows per-step progress and stops on errors for `Go on`, so keeping the
sheet up fits better than detaching. Rejected: moving finish into a background task detached from the sheet.
Holds: `finish::open`, `finish::Sheet::asks`. Test: `person finish::a_finish_that_goes_on_is_not_cut_off`.
To look at: when idle with a stopped record, Escape/backdrop calls `close()` (keeping it) while Cancel drops it.

## A failed review can be sent again beside a warning
Any pull-request review failure permanently greyed `Submit review` with no retry or tip, kept the summary editable
while busy, wiped it on finish, and leaked `PendingReview` on window close. `PendingReview` now stores `summary` and
`verdict`; on failure `Submit review` becomes `Send again` beside an "It may have arrived" warning, inline comments
stay queueable, the summary disables while busy, disabled acts show `.grey` tips, and `ui_state` clears off-window
with `clear_if`. Why: retrying beside a warning saves comments without fragile status logic. Rejected: 4xx-only reset.
Holds: `MrPage::send_review`, `MrPage::review_acts`. Test: `person reviews::a_review_that_did_not_go_is_sent_again`.
To look at: pre-send or 4xx refusals also show "It may have arrived" because `attempted` is set before sending.

## A save during a save waits and writes newer edits
Saving or clicking Save in close confirmation while a save ran returned `false`, dropping new edits and aborting close.
`Code::save` now queues `oneshot` waiters while `saving` is true; when the first write succeeds, waiters re-enter
`save` so edits typed meanwhile flush and close waits. Why: close confirmation expects one `Task<bool>`, and typing
goes on during remote saves. Rejected: blocking typing while saving or failing the second save.
Holds: `Code::save` (`files/code/save.rs`). Test: `person edits::what_is_typed_during_a_save_is_saved_by_the_next`.

## Home Start recovers and gives words back
Pressing Start before agents loaded (after a scan error or offline remote) locked Home on `Starting` with no cancel.
`Field::start` rejects offline hosts with a notice, triggers `look()` when agents are unknown, clears `asked` on scan
error or disconnect (`let_go`), and lets clicking `Starting` call `let_go` to return the words. Why: reusing `Starting`
avoids extra composer chrome for a brief wait. Rejected: adding a Cancel button or blocking Start until scan finishes.
Holds: `Field::start`, `Field::let_go`. Test: `person home::work_that_waits_for_the_agents_is_given_back`.
To look at: the offline branch has no test; failed scans leave `looked = true`, so window activation will not re-scan.

## A running file request keeps its tab and refuses a double send
Opening another file reused the preview tab and killed a running request; sending twice resent the same mark, and
another mark dropped the first silently. `file_tabs::show` now keeps a running tab (`t.runs`) like an edited one;
`PluginFile::run` ignores a repeat send of the same `MarkId` and marks displaced runs `Stopped` via `keep_stopped`.
Why: matches edit tabs with less shared state. Rejected: global runs map beside `Results`, or queuing different marks.
Holds: `file_tabs::show`, `PluginFile::run`, `ResultPane::keep_stopped`.
Test: `person forms::a_run_goes_on_while_one_reads_another_file`.
To look at: closing the tab itself still cancels the run; double-sending the same mark has no test of its own.

## Pending pairing knocks are watched by the app
Closing the Invite sheet hid incoming knocks until the five-minute code expired, and `ConfirmSheet` on a remote host
stalled silently on disconnect. `pair::watch_knocks` now observes local devices at app scope and posts a `Compare`
notice whenever no invite or confirm sheet is afloat (and again if `ConfirmSheet` closes unanswered);
`ConfirmSheet::follow` errors on `LinkState::Refused` or `Down`. Why: alerts without stealing focus, and remote knocks
stay on their own machine. Rejected: auto-popping `ConfirmSheet` over active work or alerting on remote knocks.
Holds: `pair::watch_knocks`, `pair::tell_of_knocks`, `ConfirmSheet::follow`.
Test: `person pairing::a_computer_that_waits_is_told_of_when_the_code_is_closed`.
To look at: remote disconnect in `ConfirmSheet::follow` has no test (needs a third machine).

## Restored remote drafts resume reading attached files
Closing or reconnecting a remote `ChatView` mid-attachment stored `reading: true` chips in `HostDrafts`; the read
dropped on the dead view and reopening locked Send permanently. `ChatView::read_on` now restarts reading in
`ChatView::new` via `read_again` for `saved` copies and `read` (preserving local vs host `there`) for `source` paths.
Why: one loader path without racing `HostDrafts`. Rejected: patching `HostDrafts` from `fill` when the view is gone.
Holds: `ChatView::read_on`. Test: `person composer::a_file_goes_though_its_machine_began_anew_as_it_was_read`.
To look at: `read_on` checks `attached` only, not `reading` chips in restored `outgoing`, or chips with no path.

## Turn restores block overlapping turns and protect skipped files
Turn restore ran while `Session` stayed `Idle`, racing with turns, wakes, or another restore; restoring a file over a
folder failed because `checkout-index` ran before deletes. `Session::restores()` now queues prompts, defers wakes, and
refuses a second restore; `snapshot::apply_unlocked` deletes before `checkout-index`, `holds_only` lets tracked-only
folders give way, and paths over skipped files become `Skip::Edited`. Why: keeps `Idle` clean while serializing writes
(two chats already serialize on `snapshot::locked`). Rejected: `State::Running` or deleting folders with edited files.
Holds: `Session::restores`, `Session::restore`, `snapshot::plan_unlocked`, `snapshot::apply_unlocked`.
Tests: `kernel main_folder_chat_lists_repos_snapshots_touched_repos_and_skips_non_repo_folders`;
`core a_file_comes_back_where_a_folder_stands_and_goes_again`, `a_file_does_not_come_back_over_what_would_be_lost`.
To look at: failed Undo in `recovery.rs` still resets `back` to `Back::Done` instead of `Back::Failed` (returns `Err`,
keeps Undo button); verify `checkout-index -f` removes empty directories on all platforms.

## Small ones
- Council Next round: busy guard, drops off providers, observes runs (`a_next_round_pressed_twice_begins_once`).
- MR `Thread::is_busy` follows `MrPage::is_busy`, reports refused queue (`words_wait_while_a_request_is_changed`).
- Plugin `Consent` disables `Not now` while busy and tells errors (`a_plugin_of_the_catalog_is_updated_after_a_yes`).
- Fill popover spins/disables `Only this time` while saving (`a_form_asks_for_what_is_missing_and_runs_what_it_needs`).
- `sync_repos_in` notices an active sync; `run_edit` queues edits (`a_pull_asked_for_during_a_fetch_says_why_not`).
- Sharing buttons stay disabled while busy or reloading (`settings::sharing::Page::waits`; no test).
- Branch `Checkout` runs via `Activity::run_op_in` so Activity shows it (`kernel a_checkout_is_seen_while_it_runs`).
- `host_action` clears `host_busy` after 30 s (`kernel remote_updates_check_versions_and_restart_only_after_install`).
To look at: `Consent` Escape/close still sinks while busy; Sharing keeps `preview` until reload; `edit_branch` runs
only `Checkout` in Activity without cancel/progress; `owner::service::start` still registers `Installer` off systemd.
