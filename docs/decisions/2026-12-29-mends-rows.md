# Rows, picks and clicks stay with their own thing

2026-12-29.

## One way to remember what a list chose

Late palette rows slid under Enter; Down looped on equal plugin rows; answering an ask sent "next waiting" back to 0;
Find in Files shifted matches under the picked index while streaming. Decided: `util::Chosen<K>` keeps key (`id`) and
index (`at`). `find` checks `at` first so equal rows step past each other, then scans `id`; `find_or_next` keeps `at`
(or 0) on removal. Used by `Palette` (`Item::key`), plugin tables, `today::needs::next`, `AskWindow` and
`ChatView::waiting_card`. Find in Files keeps `(file, hit)` indices instead, since files and hits only append.
Rejected: raw row indices (shift on insert); key alone (loops on equal rows, resets to 0). Holds: `Chosen`, `Find`.
Tests: `person home::next_waiting_goes_on_after_the_shown_ask_is_answered`,
`person plugins::the_keys_walk_past_rows_that_are_alike`, `person search::late_rows_keep_the_picked_item_under_enter`.
To look at: Find in Files still rebuilds `rows` on one-match batches (`calls/history.rs:find`) with no streaming test.

## Double clicks act once, and ended asks keep typed words

Double clicks on Allow once or a choice answered the next unseen ask; words for an ended ask vanished; stale chip
indices dropped the wrong file. Decided: `kit::controls::once` ignores `click_count() >= 2` in `Ask::answer`, single
`Choice` and `Held`; `unattach` removes by `Attached::id`; `keep_telling` moves unsent "Tell it what to do" to the box.
Rejected: per-view guards (left chat asks open); guarding multi-select choices. Holds: `once`, `keep_telling`.
Tests: `person asks::a_double_click_answers_only_one_ask_and_an_ended_ask_keeps_what_was_typed`,
`person composer::a_double_click_on_remove_drops_only_one_attachment`.
To look at: paste `expand`/remove (`held.rs`) call `pasted.remove(i)` unchecked; question own-words text is not kept.

## Callbacks hold identity and read live state

Clicks panicked or hit the wrong item after lists changed: mission card and Checks indexed `repos[i]`, task moves used
a stale `Rc<List>`, Add-a-repo's base picker indexed `rows[i]`, and Quick Look stepped by offset and caught input keys.
Decided: keep stable keys and read live state—repo paths via `Facts::repos_at`, live `Tasks::list` in `tasks::put`,
`(scope, set_id, repo)` in `Sheet::choose_base`, and `&QuickLookItem` (by SHA/path) with `QuickLook && !Input`.
Rejected: raw indices or snapshots; Quick Look commit-file keys. Holds: `repos_at`, `put`, `choose_base`. Tests:
`person panel::reordering_a_task_uses_the_live_list`, `person log::quick_look_keeps_inline_keys_and_steps_by_identity`,
`person missions::a_base_picked_for_one_mission_is_not_given_to_another`.
To look at: `Sheet::preview` still writes `f.rows[i].preview` by index (relies on reopening dropping `self.loading`).

## Checks retry failed runs first and fix every failure together

"Run again" on a failed GitHub check re-ran passing workflows too (all are `retryable`); "Fix it" sent one job of one
repo. Decided: `acts::run_again` retries only `Failed` runs when any failed (else all retryable); `acts::fix` sends
every failed check of every repo in one prompt, splitting the 12 KB log tail. Rejected: retrying all; per-job prompts.
Holds: `acts::{run_again, fix}`. Tests: `person panel::fix_it_sends_every_failed_check_of_every_repository`,
`person pipelines::run_again_retries_only_failed_workflows_and_all_when_all_passed`.
To look at: `run_again` has no busy guard against double-clicking before the forge refreshes.

## New queries drop stale results and defer Enter

Quick Enter opened an old match in Go to File, Search Everywhere, Find in Files and in-file Find; Replace stayed live
while searching and silently did nothing. Decided: `Palette::search` sifts `files` at once; `search_ext_docs` clears
old docs before debounce; Find in Files starts its pending search on Enter while waiting; in-file `Find::found` hides
matches while searching, shows "Searching…", disables Replace, and defers Enter. Rejected: flashing empty; no Enter.
Holds: `Palette::search`, `Find::found`. Tests: `person search::stale_results_do_not_open_on_a_new_query`,
`kit code::tests::stale_matches_are_not_shown_stepped_or_replaced_while_searching`.
To look at: Find in Files still allows clicking old rows during debounce; `Palette::nothing` loading text was left out.

## Log reloads hold scroll position and prune vanished picks

New commits jumped a scrolled log up; hidden commits stayed in `Log::sel` and broke "Compare the two"; filters picked
an unchosen commit. Decided: `Log::load(true, cx)` buffers in `came` until old count or end, `Log::renew` keeps the
top row by SHA, and `keep_picked` prunes absent SHAs (anchor only on same-query reload). Rejected: batch-1 clear.
Holds: `Log::{load, renew, keep_picked}`. Tests: `person log::commits_that_a_filter_hides_are_no_longer_picked`,
`person log::a_long_log_keeps_its_place_when_new_commits_arrive`.
To look at: `Log::renew` assumes uniform row height; `Pick::Toggle` relies on `keep_picked` rather than pruning `sel`.

## Diff notes follow line text across comparisons

Edits put notes on wrong lines and made Edit duplicate them; notes hid switching Uncommitted/Against main or moving
the base. Decided: `notes::of` shows a note while `patch.line` equals `anchor.source`, matching `DiffSide::New` across
comparisons with the same `(repo, path, right)`; edited lines stay in the bottom list. `Pane::write` reuses `Anchor`.
Rejected: exact `DiffDoc` alone; dropping edited notes. Holds: `notes::of`, `Pane::write`.
Test: `person panel::a_note_stays_with_its_line_in_every_comparison_until_the_line_changes`.
To look at: `DiffSide::Old` notes still require exact `DiffDoc`; shifted lines move to the bottom list.

## Overlaps identify peers by mission id and workspace

Overlaps matched by display name, mis-opening duplicates, failing across workspaces, and going stale on remote hosts.
Decided: `Overlap` adds optional `session_id` and `workspace` (0.11.3 falls back to name), `Mission::elsewhere` uses
`open_place` across workspaces, `overlap_targets` watches `sessions_on`, and remote queues keep receipts. Rejected:
required wire fields (breaks 0.11.3); name matching. Holds: `overlaps`, `elsewhere`, `overlap_targets`.
Tests: `person panel::overlapping_missions_open_by_id_and_across_workspaces`,
`person messages::identical_queued_messages_keep_their_own_files`,
`kernel workset::tests::overlap_targets_includes_other_workspaces_on_a_remote_host`.
To look at: `Overlap::merge_order` still stores display names, so two same-named missions repeat in that line.

## Board acts only on a visible card, and List syncs detail

Shift+arrow, Enter and `o` moved or opened another issue when filters hid the marked card; switching Board to List
left the detail pane blank or wrong. Decided: `JiraView::visible_selected` returns a key only if visible, else marks
the first card only; `set_mode(List)` loads `watch_detail` for it or the first row. Rejected: silent substitution.
Holds: `visible_selected`, `set_mode`. Tests: `person issues::switching_from_board_to_list_loads_the_marked_issue`,
`person issues::hidden_selection_is_not_moved_or_opened_on_the_board`.
To look at: switching to List while search results are still empty calls `watch_detail` on the board's key.

## Reopened waiting chats shelve colliding queues

After a restart, a waiting chat whose tab number was reused failed to reopen and left a blank chat. Decided:
`reopen::open_waiting` takes the queue key and conversation id; when the chat gets another number, `Chat::shelve` moves
the queue to History's conversation shelf and `take_back` takes it down after `open_past`; `reopen::place` uses
`os::real`. Rejected: a second queue store (History's shelf already cleans up). Holds: `open_waiting`, `Chat::shelve`.
Test: `kernel session::tests::restart::a_waiting_chat_reopens_after_its_tab_was_reused`.
To look at: `chat/mod.rs` observes `Chats` for `mirrors` only, not `locals`, so reopened chats miss `session::track`.

## Remote invites tag knocks and watch re-pair events

Concurrent remote invites could confirm the wrong knock, and a remote invite sheet stayed open after a known device
re-paired. Decided: `Knock` adds optional `invite` (`invite_tag(code)`, 16-byte blake3; 0.11.3 falls back to
`baseline_knocks`), and `devices::Change::repaired` increments `Remote::repaired()`, closing the sheet. Rejected:
putting the raw code on `Knock`; a new polling RPC. Holds: `invite_tag`, `knock_on_host`, `InviteSheet::check_knock`.
Test: `person pairing::the_code_of_another_machine_waits_for_the_device_it_was_given_to`.
To look at: `Remote::repaired()` closes any open remote invite sheet there; 0.11.3 still picks first on two knocks.

## Codex numbers duplicate questions

Two Codex questions with identical wording overwrote the first answer because answers are keyed by question text.
Decided: `codex::wire::questions` numbers repeats (` (2)`, …) for ask and reply, keeping `BTreeMap<String, String>`.
Rejected: changing `AskAnswer::Questions` to `Vec<String>` (breaks 0.11.3 wire). Holds: `codex::wire::questions`.
Test: `core codex::tests::a_question_asked_twice_has_two_answers`.
To look at: Claude and ACP still key answers by question text in `BTreeMap`, so duplicate wording there still collides.

## Transcript list splices by row key

Showing or hiding earlier chat messages jumped scroll and mismeasured heights because `ListState` spliced at the tail.
Decided: `Transcript` stores per-row `keys`, and `ChatView::place_rows` splices only the differing span between
matching prefix and suffix. Rejected: tail-only splice; special-casing `earlier` alone (misses Changes/Docs/Outgoing).
Holds: `ChatView::place_rows`. Test: `person answers::showing_and_hiding_earlier_messages_keeps_the_divider_in_place`.

## Small ones

- Upper-half Close passes `Some(node)` to `close_half`; the chord keeps closing the lower half.
- Clicking a broken repository check opens `Doc::Process { repo: row.checkout }` for that repo.
- Wide tables and Mermaid blocks key their wrapper by byte offset so copy buttons and diagrams do not collide.
- `create_mrs_for` skips opening the form when `repos` is empty (no test; `MrChip::open_form` assumes non-empty).
- `findings()` counts the empty-primary row (`aside && no_own`) when scrolling to a set-aside finding (no test).
- `ResultPane` keeps `now` apart from `mark`, so clicking another card shows its result while a request runs.
- Split-diff note buttons put side in their id, and commit-message Copy buttons put repo path in theirs.
- `Changes::step` orders by `(repo index, natural path)` when the open file leaves the list.
- `Pane::at` maps a selected `Old` line through `Patch::new_line` before opening Edit.
