# Late answers and switches leave newer work alone

2026-12-29

To look at: none of these tests ran on Linux or Windows yet.
To look at: a float over a mission closed once on another machine, unexplained (its test passes without a mend).
To look at: `tracker.rs` masks transition-read errors as empty; a Council closed while preparing leaves no record.
To look at: finished `Task` handles in Council form and fix views were left unpruned (a few bytes per edit).

## In-flight acts finish where they began; unseen failures become notices

Moving a board card, running a pipeline, changing network or relay settings, editing a branch, or starting a mission
could corrupt a newer view, hijack focus, or drop failures. An already-sent act now finishes on its captured target,
updates the view only while it still shows that target, and tells unseen failures via `crate::tell` (`in_sight`).
Unmerged branch deletes post a notice if the person moved on; the relay code and Cancel stay disabled while busy;
mission start cleans up draft and branch in `kernel::spawn` only if unchanged. Why: cancelling writes drops remote
work or burns a one-time relay code. Rejected: cancelling writes on switch, focus-stealing dialogs, live code edits.
Rule: `crate::tell`, `window::in_sight`, `window::sink_it`, `Pipelines::act`, `Network::run`, `Adding::add`,
`JiraView::move_card_to_column`, `edits::stays`, `accounts::Page::save`, `today::start::Field::start`.
Tests: `a_failure_is_told_once_wherever_the_person_is`, `branches::a_branch_that_stays_says_so_where_one_is_now`,
`pipelines::a_run_that_starts_late_leaves_another_repository_alone`,
`issues::a_card_dropped_as_one_leaves_its_board_moves_only_there`.
To look at: `board.moving` clears before `edit_jira` ends, so a fast second drop can send two transitions.
To look at: `Field::start` keeps repo/model chips active; `Network::run`, `Adding::add`, `Field::start` lack tests.

## A row or slot owns the task that updates it

Late account checks stuck broken-token badges after removal, a second Undo vanished early, a brief free-model pick
cleared another model's rate limit, and stale catalog or folder reads overwrote newer ones. Each replaceable `Task`
now lives in the row or single slot (`checks`, `Removed.goes`, `_model_check`, `_stored`, `walking`), so replacing or
removing the item drops and cancels the old task. Why: cancellation follows ownership with no counter to miss on
delete or undo. Rejected: detached tasks with separate generation maps.
Rule: `accounts::Page::check`, `ChatView::show_removed`, `Session::model_picked`, `Page::read_catalog`,
`Add::walk_to`.
Tests: `messages::a_message_removed_twice_can_come_back_as_long_again`,
`kernel limit_out::a_free_model_picked_for_a_moment_takes_no_limit_away`.
To look at: `Page::check`, `read_catalog`, `walk_to` lack tests; `model_picked` clears waits if saved limits lag.

## Resources never starve on rapid changes, and edits block late reads

On another machine, rapid agent writes discarded every in-flight load so files and trees stayed at "Reading"; a late
error after an edit overwrote the resource, and a pre-save read could revert a saved file. `Resource` now tracks
`thrown` so at most one load is discarded in a row on `Input::Scoped` and `Input::Machine` (`On::Head` and
`On::MrRemote` still reset it). `Resource::refresh` drops late `Err` like `Ok` when `edited` is set, and `Code::save`
writes confirmed text via `Resource::edit` before refreshing. Why: guarantees progress under constant changes without
flashing pre-save text. Rejected: discarding on every `refresh` (starves); gating `On::Status` alone.
Rule: `Resource::refresh`, `Resource::input`, `Code::save`.
Tests: `kernel resource::changes_that_never_stop_keep_no_value_from_being_shown`,
`kernel resource::a_load_that_fails_after_an_edit_does_not_tell_of_it`.
To look at: writes refreshing without `edit` can briefly show an old load; `status_loaded` fires even when unchanged.

## Views keep prior content only with its own label, else they clear

While the next file, tree ref, or Usage period loaded, old diff lines stood under a new name, tree clicks opened old
rows at the new ref, and Usage showed and exported the previous period under the new button. Views that keep old
content to avoid flashing now carry its own source: `Patch.shown_of` labels the diff while noting `Reading …` and
aiming buttons at the newly picked file, and `Listing::listed_rev` matches shown tree rows. Where controls already
claim the new choice, `UsageView::pick_period` clears `report` to show "Counting…" and disable CSV export. Why:
steady browsing without mislabeled sums or exports. Rejected: blanking diffs and trees; old sums under a lit period.
Rule: `Patch::put`, `Pane::head`, `Listing::listed_rev`, `UsageView::pick_period`.
Tests: `diffs::a_diff_says_which_file_it_is_of_while_the_next_is_read`,
`files::a_file_opens_as_the_tree_shows_it_until_another_is_read`,
`usage::the_numbers_of_another_period_do_not_stand_under_this_one`.

## Concurrent finishes queue in the overlay instead of dropping each other

Starting Finish on a second mission replaced the only sheet and cancelled the first between steps. `Finish` now keeps
a `Vec<Entity<Sheet>>`: `open` rejects only a duplicate overlapping a busy finish in the same workspace, renders the
first shown sheet, and closes only itself. Why: keeps finish self-contained in `Sheet` while clean or other-workspace
finishes run together. Rejected: moving finish out of the view into a kernel global.
Rule: `sessions::finish::open`, `Finish::render`, `Sheet::show`.
Test: `finish::two_missions_finished_at_once_are_both_finished`.
To look at: closing the window mid-finish cancels the task (resumable on reopen); queued sheets show no count.

## Saved forms and restart restores preserve newer edits

Saving a reopened process form wiped new edits; queued messages read after restart overwrote a moved-on chat; Plugins
Settings stayed on the old workspace; a reopened Run pipeline form kept an old branch. `edit_process` now closes a
form or draft only if its `Definition` matches what was sent (else updates its base); `Chat::take_back` puts late
messages in the box when the chat moved on and keeps newer provider choices; Plugins Settings keeps one `Page` per
workspace; `mount_run_form` reloads options and uses the current branch unless one was picked. Why: never loses typed
work across saves, restarts, or switches. Rejected: cancelling `take_back`; one Plugins page; keeping Run forms.
Rule: `Processes::edit_process`, `Chat::take_back`, `following::page`, `Pipelines::mount_run_form`.
Tests: `processes::what_is_written_while_a_process_is_saved_stays`,
`kernel restart::what_waits_comes_to_the_box_of_a_chat_that_went_on_with_another_conversation`.
To look at: `edit_process` drops `left` forms on switch unchecked; `following::page` and `mount_run_form` lack tests.

## Saved choices and opened state win over older scans and replay

A slow agent scan overwrote a newly saved CLI path or enabled flag, and resuming an ACP session replayed pre-configure
mode and model updates over `Opened`. `Agents` now counts `saves` and discards scans or update checks begun before a
save, scheduling a fresh scan; `Demux::open` drops early `Config` and `Mode` updates when `Opened` carries config, and
`Demux::got` pins `Mode::Full` under `full_by_flag`. Why: newer saved or opened state wins over background scans and
replay. Rejected: dropping all early ACP events (loses history); overwriting `row.cli` unconditionally.
Rule: `Agents::apply`, `Agents::check`, `Demux::open`, `Demux::got`.
Tests: `kernel agents::a_look_begun_before_a_choice_was_saved_does_not_undo_it`,
`acp settings_told_before_a_session_is_open_do_not_undo_those_it_opened_with`.

## Workspace switches close their sheets and reset tracker queries

Branch and council sheets survived workspace switches with old repo paths, while switching trackers kept old queries,
selection, and board filters. `Float` now closes sheets in `OF_WORKSPACE` on switch; `JiraView` clears selection,
queries, and board filters when the tracker changes (no-op on the same one). Why: keeps global dialogs open while
blocking cross-workspace and cross-tracker leaks. Rejected: closing every sheet on switch; keeping stale sheets open.
Rule: `window::float::register`, `JiraView::sync`, `JiraView::switch_source`, `BoardState::reset_account`.
Test: `issues::words_typed_for_one_tracker_do_not_search_another`.
To look at: new workspace sheets must join `OF_WORKSPACE` (`mr.form` is out); same tracker keeps query; no sheet test.

## 'While you were away' marks one workspace at a time

Opening away items one by one never cleared `today.since`, and 'Mark as read' wiped unread items in other workspaces.
`today::away::read` now marks only the current workspace's rows (keeping each mission's latest chat time) and clears
`today.since` once no workspace has unread items left. Why: keeps other workspaces' news without per-workspace away
windows. Rejected: per-scope `(since, until)` windows in `ui_state`.
Rule: `today::away::read`. Test: `home::what_ended_while_one_was_away_is_told_until_it_is_read` (existing).
To look at: `today.since` has no upper bound while another workspace stays unread; sidebar opens do not mark reviewed.

## Small ones

- `Form::follow_issue` clears `jira_move` before loading a new key.
- `Changes::take` checks `self.at == mission_key(cx)` so hidden mission views do not steal clicks.
- `council::live::Form::switch_repo` re-watches branch, clears `base`, uses `rounds_in`; Usage/Councils scope rounds.
- `MrChip::sync` cancels `opening` on repo as well as workspace change.
- `Log::sync` cancels `timers[PATH]` and syncs the path input on repo change.
- `open_usage_chat` clears `Archive.open` before `read_chat` so Usage chats do not wear a prior mission.
- `Mission::follow` no longer closes the commit message panel when peer overlaps change.
- `Api::call_raw` keys forge rate limits by `(base, account.id)`; `a_limit_of_one_account_does_not_hold_back_another`.
- `files::waiting` asks the active plugin; `a_workspace_with_its_own_plugin_does_not_hear_what_the_global_one_asks`.
- `kernel::proc::run` drops `_drain` before spawning the next run so old output cannot mix in.
- `agents::Page::buttons` disables other Log in / Install buttons while one runs, rather than hosting several.
- `Client::ask_context` drops late usage replies; `a_context_usage_that_comes_after_the_next_turn_is_not_told`.
- `Repo::load_branch_names` keeps only the reply matching `names_asked`.
- `kit::code::Code::render` keys its indentation latch by `(editor_id, file)` so preview tabs re-detect per file.

To look at: `Form::follow` still skips commit subjects and `landed` moves the issue on partial multi-repo MR failure.
To look at: `Log::sync` debounce mend has no test (the attempted test stayed green without it).
