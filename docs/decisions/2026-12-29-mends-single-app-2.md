# App view, tab, relay, Council and job log mends

2026-12-29.

## Self-check answers stand above findings and in summaries

Self-check over a question showed "Nothing found in this round." and counts in inbox summaries, hiding `done(note)`.
- `self-check` renders each `done(note)` from `state.cases()` above findings and prints `answer:` lines in summaries.
  Rejected: extending the `councils` GraphQL read schema here.
- Rule / Tests: `outcome::has`, `outcome::render`, `live::summary`; `person::council::a_self_check_shows_its_answer`,
  `kernel::council::tests::modes::a_self_check_summary_gives_the_answer_instead_of_counts`.
To look at: GraphQL `councils(run:)` still omits `note`, and `live::summary` omits finding counts on `self-check`.

## Removing a remote machine's last or active relay asks first

Turning off `Public relays` on another machine saved immediately and could cut off a relayed host.
- Remote relay edits ask when the new list is empty or drops the active relay (inline `Keep` / `Turn off` banner for
  `Public relays`; warning inside the owned-relay dialog). Local and safe removals save at once. Rejected: confirming
  every toggle or double-prompting.
- Rule / Tests: `Network::relay_cutoff` (`remote/network.rs`);
  `person::machines::removing_the_last_relay_of_another_machine_asks_first`,
  `person::machines::the_network_page_of_a_machine_changes_that_machine`.
To look at: the guard lives in the Network UI only, and active-relay checks rely on `live_path` / `live_route`.

## Moving a private plugin file or adding a Loose file's repo replaces its tab

Moving an open private plugin file left the tab on the deleted path; clicking `Add <repo>` on an external (`Loose`)
file opened a second tab and dropped unsaved edits, while reload errors were hidden when unsaved.
- Both `Tree::move_private` and `OpenFrom::AddedRepo` call `panel::replace_file` (`file_tabs::replace_file`), which
  saves drafts via `blocking::save`, only removes the old key when `old_key.file() != new_key.file()`, rebinds tabs
  and updates `Workspace::shown`. `Loose` shares `content::load_error` / `head::failed` and guards late focus via
  `keys`. Rejected: merging `Loose` and `FileView`, or refusing moves while dirty.
- Rule / Tests: `file_tabs::replace_file`, `open::open_in`, `Loose::loaded`, `content::load_error`, `Tree::render`;
  `person::forms::moving_an_open_private_file_keeps_its_tab_and_mark`,
  `person::edits::loose_file_add_repo_replaces_tab_with_draft_and_shows_reload_error_without_stealing_focus`.
To look at: clean non-empty files reopen in Read mode on replace, and `replace_file` rebinds the active window only.

## The leader key alone is reserved, and clashes name every command

Recording the lone leader key offered `Use them here` while naming one command and unbinding all leader sequences.
- The lone leader key is refused as reserved; multi-command clashes deduplicate and list every affected command.
  Rejected: subtracting single chords in `keymap.json` or forbidding custom leader sequences.
- Rule / Test: `Page::save`, `clashes` (`keymap/page.rs`);
  `person::keys::reserved_leader_and_multi_command_clashes_are_told_whole`.
To look at: a leader sequence clashing with an existing leader command still unbinds both chords on `Use them here`.

## Plugin themes apply to every workspace and load before the window opens

Workspace-scoped plugin themes never showed in Appearance, and user or plugin themes flashed Graphite at start.
- Theme-only entries (`Manifest::themes_only`) install for every workspace only; `appearance::take` saves `theme.path`
  in `ui.json`, loaded in `appearance::init` before open. Rejected: loading one workspace's themes globally or scanning
  plugins synchronously on startup.
- Rule / Tests: `Manifest::themes_only`, `Page::offer`, `appearance::start_file`;
  `person::plugins::a_plugin_of_one_workspace_says_its_themes_need_every_workspace`,
  `person::looks::an_own_or_plugin_theme_holds_from_the_first_look_after_a_restart`.
To look at: catalog publishing must set `themes_only: true`; an offline-removed plugin paints cached `theme.path` once.

## Every added folder without its own group gets a head, and orphan worktrees remove cleanly

Added folders with subfolders lacked a head, and removing a merged worktree whose main repo was outside failed.
- `rows::extra_groups` gives a folder head to every added folder without a group or solo repo (`build_group` hides
  empty rows and chevrons when unneeded). `calls::git::edit_worktree` allows `WorktreeEdit::Remove` when `path` is
  listed with `worktree_of == repo`. Rejected: folder actions only in Settings, or passing worktree path as `repo`.
- Rule / Tests: `rows::extra_groups`, `build_group`, `calls::git::edit_worktree`;
  `person::repos::an_added_folder_with_subfolders_is_marked_read_only_and_removed`,
  `person::trees::an_orphan_worktree_that_is_merged_is_removed`,
  `kernel::calls::git::tests::an_unlisted_repository_is_refused_except_removing_its_listed_worktree`.
To look at: a single-repo workspace now shows its default folder head; worktree match compares stored path strings.

## Unread chat scroll tracks view visibility instead of a one-second timer

Returning within a second jumped past unread replies; staying visible while preparing or with an expanded terminal
jumped up; and streaming more tokens into an already-started text item jumped to the bottom.
- `ChatDocs::set_visible` forwards `dock::sync_visible` to `ChatView::set_visible`, recording `placed` item count and
  any trailing `Item::Text`'s rendered length when leaving sight. On return (once visible and not preparing/expanded),
  `open_at_unread` scrolls to the grown text or first new row, removing the 1 s heuristic. Rejected: keeping a timer.
- Rule / Tests: `ChatDocs::set_visible`, `ChatView::set_visible`, `ChatView::open_at_unread`;
  `app::chat::view::tests::unread_scroll_restore_tracks_visibility_and_streaming_text`,
  `person::answers::a_chat_opens_at_unread_on_fast_return_and_stays_put_behind_an_expanded_terminal`.
To look at: `Shell::render` defers `set_in_sight`, so returning from Home restores unread scroll on the second frame.

## Returning to a file keeps its place, and Markdown headers follow preview state

Clicking an open file or pressing Back jumped to line 1; Find or Go to Line on Markdown left `Read` selected, and
read-only Markdown had no button back to Preview.
- `FileView::show` keeps place and focuses on the same file without a line; leaving a file (`show`, `Viewer::show`,
  `ViewerDocs::removed`) calls `nav::remember_line`, filling `None` without overwriting explicit Go-to-Line entries.
  `head::reading` reads `preview.is_none()` for Markdown, offers `Read | Source` when read-only, and Find/Go to Line
  syncs `code.set_edit(true)` on editable Markdown without changing `READS_MARKDOWN`. Rejected: resetting
  `Body::Loading` on `!same_file` (breaks typing-before-load) or adding a field to serialized `Location`.
- Rule / Tests: `Nav::remember_line`, `FileView::show`, `FileView::leaving`, `head::reading`;
  `kernel::nav::tests::remember_line_fills_nearest_entry_without_overwriting_an_explicit_line`,
  `person::files::reopening_the_open_file_or_going_back_keeps_where_one_was_reading`,
  `person::files::markdown_header_tracks_source_after_find_or_goto_and_read_only_markdown_returns_to_preview`.
To look at: switching tabs still shows previous file text until read (needed by `words_typed_before_a_file_is_read`),
and re-visiting a file with a remembered line keeps that first remembered line until a fresh visit.

## Job log retries job metadata without changing the wire shape

When `pipeline_jobs` failed, a finished job log dropped `Only failures` and `Open in browser`, and `Only failures`
drew dead section fold arrows.
- `JobLog::fetch` tracks `complete` and routes `pipeline_jobs` failures through the page's error banner, backoff and
  `Try again` without re-fetching a completed log; `JobLog::line` hides section chevrons when `only_failures` is set.
  Rejected: adding job metadata to `JobLogChunk` so 0.11.3 hosts keep working unchanged.
- Rule / Test: `JobLog::fetch`, `JobLog::line` (`forge/job_log.rs`);
  `person::pipelines::failed_job_recovers_metadata_after_jobs_failure_and_hides_fold_arrows_in_only_failures`.
To look at: a `Doc::Job` opened with `pipeline: None` still has no `pipeline_jobs` to retry.

## One review act carries verdict, summary, comments and original head

GitHub Request changes and Approve ignored waiting line comments, and an author push disabled Submit review.
- `MrPage::send_review` / `GitHub::submit_review` send `ReviewComments` with `ReviewVerdict` (`serde(default)`),
  summary, comments, original `head_sha` (clear after ok); `a_review_carries_its_verdict_and_comments_after_a_push`.
To look at: `base_sha` mismatches still block (pinned by core test); rejected dropping that; level-3 guards old hosts.

## Small ones

- `dock::place::widen` guards `room <= 0` / tight splits and `sizes::menu` clamps
  (`person::sizes::resizing_the_panel_by_keys_does_not_panic_in_a_small_window`).
- `appearance::reload` passes `active.path` only when matching the active theme
  (`person::looks::a_broken_theme_still_lets_one_switch_to_another`).
- `plugins::tab::View::reload` restarts failed TUI tabs
  (`person::plugins::a_failed_plugin_terminal_starts_when_tried_again`).
- Settings `Reset` resets text size directly; terminal zoom checks `kit::frame::whole`
  (`person::looks::reset_beside_text_size_and_zero_in_a_terminal_act_on_the_right_zoom`).
- `ChatView::paste` clears selection before pushing a long-paste chip
  (`person::composer::a_long_paste_replaces_the_selection_in_the_box`).
- `ChatView::work_key` and `open_resolved_asks` fix work/ask find unfolding
  (`app::chat::view::tests::find_unfolds_refused_first_work_and_resolved_asks_and_keeps_reveal_focus`).
- `ChatView::standing` renders `paused_council` alongside chat standing, with `chat.next` and `limited_until` ahead
  of stopped/cut (`person::council::a_paused_council_does_not_hide_a_chats_limit_or_next_agent_banner`).
- Council round headers show `Of::Issue`, `Of::Document`, and `Of::Question` subjects, and `CouncilDocs::title` / `tip`
  include document and question excerpts
  (`app::council::round::docs::tests::title_and_tip_cover_every_council_subject_kind`,
  `person::council::a_council_round_shows_its_question_and_document_in_header_and_tab`).
- `JobDocs::replace` calls `JobLog::reopen` (`pipelines::reopening_a_job_log_keeps_its_filter_and_retries_errors`).
- MR/Changes filters stay visible, show empty text, clear on Escape; `step(0)` picks first (reviews/diffs tests).
- `CommitDetails::range` titles ranges `From <old> to <new>` (`person::log::a_commit_range_names_its_ends`).
- `jira::view::query::jql_of` uppercases keys and checks leading field+op or `order by` (`jira::view::query::tests`).
- `JiraView` pager keeps `Prev` on empty pages and clears selection (`issues::paging_keeps_prev_and_updates_detail`).
