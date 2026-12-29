# Keeping heavy screens cheap and every control reachable by keys

2026-12-29

## Long diff lines are drawn cut and kept whole underneath

Opening a diff of a minified file froze the window while GPUI shaped a megabyte line on the UI thread.
`Text::push` precomputes a cut display string (`DRAW_LIMIT = 10_000` bytes on a char boundary plus `…`) off the UI
thread, and `File::new` measures `widest` from it. Selection past the cut maps to the source line's end so Copy
stays whole, Find still searches full `SourceLine.shown` while clamping horizontal scroll, and styles past the cut
collapse onto `…`.
Why: shaping 10 KB is instant while full Copy and Find keep minified files usable.
Rejected: truncating stored lines on parse (breaks Copy and hides matches); shaping megabyte lines in Split mode.
Rule: `kit::diff::file::Text::push`, `SourceLine::drawn`, `kit::diff::selection::LineText::styled`.
Test: `kit::diff::tests::a_line_of_a_megabyte_is_drawn_cut_and_found_and_copied_whole`.

## Check freshness by stamps before rebuilding search or view data

Typing, hovering, or stepping in long chats, Switch Mission, or busy terminals stalled the UI thread by cloning or
scanning full text on every frame.
`Searched::is_current` checks lightweight stamps (`ChatView::is_current` compares session write counts) before
building `Searched::Text`; `Palette::said` caches per-chat matches by lowercase query and session writes;
`ChatView::text_item` computes `answer_text` lazily inside its menu closure; `terminal::cells::rows` filters
viewport matches once per row instead of per cell.
Why: render and navigation run every frame, so stamp checks and lazy closures stay fast without UI flicker.
Rejected: moving every small lookup to async background tasks (flickers while stepping); caching GPUI elements.
Rule: `kit::find::Searched::is_current`, `Palette::said`, `ChatView::text_item`, `app::terminal::cells::rows`.
Test: `kit::find::tests::a_text_is_built_once_for_each_change_and_what_comes_is_found`,
`person::shells::what_a_shell_wrote_is_found_and_copied`.
To look at: `Find::search` still clones `ChatView::Said` on every streaming tick and on an empty query;
`Palette::rows` rebuilds on each step and `load_branches` spawns branch reads for all repos at once;
`ChatView::held_by_ask` still scans forward to `Item::End` per tool; `terminal::Session::frame_data` still calls
`term.search_refresh()` under `Mutex<Term>` every frame while Find is open.

## Keep last-seen diffs readable and banner reload failures

A failed diff reload hid behind stale text, an A-to-B-to-A edit let an in-flight parse of B overwrite A, and
hovering in Changes rescanned raw patch lines on every frame.
`Patch::landed` stores reload errors in `Patch.error` so `Patch::failed` shows a `Read it again` banner above the
last-seen diff in `DiffView` and `Changes::Pane`, cancels `_read` when `self.of == Some(&patch)`, and
`Changes::Pane` reads counts from `Patch::counts` over parsed `LineChange`s instead of scanning raw patch text.
Why: keeping the last-seen diff lets a person read while a remote machine is offline, with staleness made clear.
Rejected: blanking the diff on reload errors (breaks offline reading); replacing whole-file patches in
`core::git::patch` with partial hunks (line-pairing and context tests rely on the single-hunk contract).
Rule: `app::files::patch::Patch::landed`, `Patch::failed`, `Patch::counts`.
Test: `person::diffs::changes_stay_while_their_machine_is_away`,
`app::files::lines::tests::pairs_unchanged_lines_across_the_diff`.
To look at: `files::lines::other_line`/`order` and `Patch::change_from` still scan linearly (quadratic on large
deletion-heavy diffs); `DiffView::count` still allocates `starts` per render; `kit::diff::marks` has no whole-file
Tree-sitter cap; switching `DiffView` from an image to a failing diff keeps old `pictures` because `Patch::landed`
does not emit `Landed` when `loaded.value` is `None`.

## Back off idle polling and separate Home redraws from reloads

With many repositories and working agents, Home re-ran `Today::follow` every second and polled quiet repositories
for merge requests every minute.
`Today::watch` runs `follow` on `CALM` (20 s) while waking every `SECOND` only to redraw elapsed times when an
agent works; `Resource::poll` backs off idle resources to `IDLE.max(every * 5)` (5 minutes for 60 s polls) and
`forge::MRS` treats empty merge-request lists as idle.
Why: quiet repositories rarely gain review requests, and ticking clocks need no new git or forge subscriptions.
Rejected: stopping background polls on quiet repositories (new review requests would wait for manual refresh).
Rule: `app::today::page::Today::watch`, `kernel::resource::Resource::poll`, `kernel::forge::MRS`.
Test: `person::budgets::home_asks_quiet_repositories_every_five_minutes`,
`person::home::home_tells_how_long_a_turn_goes_on`.
To look at: `Today::watch` still calls `cx.notify()` on the whole Home page every second while an agent works;
`Today::follow` still builds `NextStep` (full `Facts`) and duplicated `previews` per ahead mission; multi-repo
fan-out in `Today`, `sessions::changes`, and `Facts` has no concurrency cap.

## Coarsen remote council activity and decode large wire replies off the UI thread

Running a Council over a remote link resent full snapshots on every wake as `Participant.quiet` drifted each
nanosecond, and large JSON replies blocked the UI thread during deserialization.
`council::live::mirror::Participant` compares a wire-skipped 10 s activity `beat` while `Snapshot::told` zeroes
`quiet`, so silence yields an empty patch and the client counts on locally; `calls::pages::read` and
`calls::wire::decode_apart` (> 64 KiB) deserialize on `background_executor()`.
Why: keeps wire compatibility with older clients and the mobile app while stopping silent storms and UI stalls.
Rejected: replacing `quiet` with a timestamp on the wire (breaks older clients); spawning background tasks for tiny
frames under 64 KiB (adds scheduling overhead).
Rule: `kernel::council::live::mirror::Projection::patch`, `kernel::calls::pages::read`, `calls::wire::decode_apart`.
Test: `kernel::council::live::mirror::tests::another_machine_is_told_of_signs_of_life_and_not_of_silence`,
`kernel::calls::pages::tests::pages_bound_the_wire_and_reject_a_missing_middle`.
To look at: `Stage::Merge` in `kernel::council::live::stages::Council::advance` still omits `self.schedule(cx)`
after adding the merge seat; `proc::on` still wakes `notify_host` per batch and `calls::dispatch::job` still runs
`proc::log_tail` on the UI thread; `kernel::council` history still scans all fixes.
To look at: coalescing command output deltas in `core::codex::session` and `acp::session` was left undone because
`core::codex::tests::a_direct_turn_streams_resumes_and_archives` and
`codex_delta_stream_and_wire_tool_keep_a_64k_tail` assert every delta arrives as its own snapshot; decide whether
to relax those tests and batch output per beat.

## Hint badges scale to text size and cover inputs, tables, folds and menus

At large text sizes or small windows, hint badges clipped off edges and the next-keys card overflowed; pressing `F`
skipped text fields, the composer, table headers and rows, fold chevrons, open menu items, and the mission title.
`Labels::render` clamps badges with measured two-letter monospace width and `height::letter()`, `next_keys` wraps
columns in a scrolling inset panel, and `kit::basis::target` is mounted on those controls (using `Press` where click
alone will not focus or act).
Why: one hint layer reaches every control and stays inside the viewport at 200% text and small windows.
Rejected: fixed pixel clamping margins (clip at large text); omitting inputs from hints (forces Tab-walking).
Rule: `kit::frame::hints::Labels::render`, `kit::frame::hints::next_keys`, `kit::basis::target`.
Test: `kit::frame::hints::tests::letters_and_the_next_keys_stay_inside_the_window`,
`letters_reach_fields_tables_folds_and_menus`, `person::keys::letters_reach_the_name_of_the_mission_and_the_message`.

## Escape, Tab and edge arrows leave recorders, task fields, asks and floating logs

Keyboard users were trapped in the shortcut recorder, could not walk or leave mission tasks, saw unusable ask digit
badges or lost focus when asks ended, and could not scroll a floating job log without `Left` closing it.
`Page::record` lets bare Escape cancel and Tab/Shift+Tab leave once a key is recorded; mission tasks use
`Section::rows`/`above`/`below` (guarding `walks` while an inline field holds focus) and Escape returns focus while
keeping typed drafts; `ChatView` hides ask digits unless `takes_digits` holds and restores focus via `lost_field`;
`JobLog` implements `Focusable` and arrow/page scrolling, letting `Left` pop `Peek` only at the left edge.
Why: overlays keep a clear keyboard exit without losing typed drafts or breaking first-key Tab or wide log scroll.
Rejected: wiping non-empty task drafts on Escape (loses typed text); popping `Peek` unconditionally on `Left`.
Rule: `app::keymap::page::Page::record`, `Tasks::group`, `ChatView::takes_digits`, `JobLog::on_key`.
Test: `person::keys::a_shortcut_is_saved_and_cleared_with_the_keyboard`,
`tasks_are_moved_and_a_new_one_is_left_with_the_keyboard`, `person::asks::a_question_is_answered_with_the_keyboard`,
`person::pipelines::a_log_over_the_page_scrolls_with_the_keyboard`.
To look at: in `Page::record`, Tab before recording still records `Tab` instead of reaching `No keys`; task rows
use `ListRow::right_click` (Shift+F10) with no `…` hint button; `AskPicks::at_hand` still disables digits for all
questions while any question has own-words open.

## Small ones

- Log computes `lit()` once per render with `anchor()` once (`Log::list`; `a_long_log_is_walked_with_the_keys`).
- Log tracks `cursor` for Shift+Up/Down range picks (`Log::step`; `commits_are_ranged_with_the_keyboard`).
- Panel and terminal tabs select in `on_click` on focused stops (`tab_item`; `tabs_open_with_enter_and_space`).
- Issues list/board scroll to the mark (`reveal_board_card`; `the_marked_issue_stays_in_sight_with_the_keyboard`).
- Theme tiles have roving focus and 2D arrows (`ThemeTiles`; `themes_are_walked_with_arrows`).
- Spoken keys use macOS words (`Command`, `Option`) in `keys::parts` (`keys_are_read_aloud_in_words`).
- Docs cites use `list_row` (`docs::doc_detail`; `cited_places_in_a_doc_are_opened_with_the_keyboard`).
- Enter closes the branch sheet when valid (`branch::Sheet::new`; `enter_closes_the_sheet_of_a_branch_that_can_be`).
To look at: `Log::key` still lacks PageUp/PageDown/Home/End; panel/terminal tabs lack Left/Right arrow walking;
`ThemeTiles` lacks `set_position`/Home/End and `Segmented::tip` lacks `aria_description`; `today::branch::Sheet`
closes on Enter if pressed during the 200 ms replan debounce before `wrong()` has a loaded plan.
