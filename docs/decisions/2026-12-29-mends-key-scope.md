# Shortcuts and late focus act only on what is on screen

2026-12-29

## Keyboard shortcuts are gated by what is on screen

Tab, pane, terminal, session, and navigation shortcuts fired behind Settings, modal sheets, the welcome tour, or pages
without tabs, closing or shuffling hidden tabs and pulling focus off-screen.

Shortcuts from key bindings, Double Shift, and terminals pass through `actions::press` (`actions::works`) against one
table (`WithTabs`, `Uncovered`, `Anywhere`), wired from `shell::register_hosts`. `kit::basis::held` tracks active holds
per window (sheets, menus, popovers, palettes, narrow menu), and `tour::runs` blocks every shortcut except Quit during
a tour. `actions::all_in` greys commands blocked by Settings, a tour, or a page without tabs (not `held`, since
palettes hold focus). Refused terminal shortcuts fall through to the shell.

Rejected: gating `actions::dispatch` (breaks palette and menu items); repeating checks per action; blocking `nav.back`,
`panel.sessions`, or `tabs.switcher` on `held`.

Held by `actions::works`, `actions::press`, `actions::all_in`, `kit::basis::held`, `tour::runs`.
Watched by `keys::shortcuts_do_not_act_behind_settings_sheets_or_the_tour` and
`keys::hidden_file_tabs_ignore_tab_and_editor_shortcuts`.

To look at: `actions::all_in` greys tab, pane, and `chat.stop` commands on pages without tabs; `repos::showing` returns
`None` until a repository page is first drawn.

## File and diff handlers count only while drawn

File and diff shortcuts acted on off-screen tabs and left `Viewer`'s quiet no-ops above repository Log diffs.

`actions::while_drawn` keeps keyed window state during `render` so handlers count only while drawn and outrank
always-active fallbacks. `FileView`, `Loose`, `DiffView`, and `Changes`'s `Pane` call `while_drawn`; `Viewer` keeps its
silent fallbacks below them without advertising unavailable commands.

Rejected: manual `raise` hooks per container (misses hidden panels and cached pages); focus-tree `.on_action` (loses
diff and goto-line keys from headers and Quick Look).

Held by `actions::while_drawn` and `actions::here`.
Watched by `log::a_diff_in_the_log_keeps_its_keys_after_visiting_files`,
`diffs::n_p_and_find_action_walk_changes_in_changes_view`, and `keys::hidden_file_tabs_ignore_tab_and_editor_shortcuts`.

To look at: `vcs.lineHistory` has no quiet fallback in `Viewer` and shows an unavailable notice off-screen.

## Late focus and late sheets check Since and Settings

Slow chat opens, deferred tab mounts, terminal commands, file/diff/plugin-TUI loads, and delayed Jira/Pipeline/MR calls
stole keyboard focus or popped sheets over Settings, another page, or what the person had started typing.

`window::Since` (`window/since.rs`) records window, place `(scope, session, page)`, open peek, hold generation
(`kit::basis::last_hold`), and input count (keys in `shell::label_key` skipping lone modifiers; mouse downs in
`shell/view.rs` skipping `click_count > 1`). `Since::here` requires same place, `!covered_in`, no newer hold, and same
peek; `Since::quiet` also requires no input since. `focus_blocked` now asks Settings (`window::covered_in`) via
`window/float.rs::is_covered`; `DocTab::mount` rechecks focus and `focus_blocked` in its defer; `terminals::focus` and
`file_tabs::focus_file` check `focus_blocked`; `chats::add` preserves `chats.shown` when tabs exist; and
`dock::can_focus_doc_view` checks the active page (`on_file_tabs` or `MISSION` + `doc_visible`). Late chats, terminals,
and `sessions/api.rs` add tabs quietly when not `quiet`; `FileView`, `Loose`, `DiffView`, and `plugins::tab::View` gate
focus on `Since::quiet`; `MrChip`, `Pipelines::open_run_for`, and `JiraView::move_card_to_column` gate on `Since::here`.

Rejected: putting `kit::basis::held` in `focus_blocked` (menus release holds one frame late, breaking focus right after
a menu or palette pick); comparing `FocusHandle`s (closing menus shift focus in between).

Held by `window::Since`, `window/float.rs::is_covered`, `DocTab::mount`, `dock::can_focus_doc_view`, and
`chat/open/task.rs`. Watched by `window::since::tests`,
`chats::a_late_new_chat_leaves_what_one_types_and_settings_alone`,
`files::a_slow_file_load_does_not_steal_focus_from_home_settings_or_chat`,
`pipelines::a_late_run_form_does_not_pop_after_leaving_pipelines`, and
`issues::a_late_board_transition_menu_does_not_pop_after_leaving_issues`.

To look at: `Since` is not yet wired into late page turns (`archive/bulk.rs`, `waiting/api.rs`, `today/first.rs`,
`repos/places.rs`) or Settings pages; when started inside a floating peek, `Since::clear` checks `float::sheets` and an
unchanged peek rather than `focus_blocked` (since the peek itself blocks focus).

## Modal sheets stop Escape from reaching Settings

Pressing Escape inside inline Settings sheets (`accounts.form`, `plugins.git`) closed both the sheet and Settings.

`kit::patterns::sheet::stop_escape` wraps `Dialog` in `Sheet`, `Over`, and `Palette` to stop bubbling `"escape"`
keydowns after `Dialog` or inner menus/fields handle them, removing the one-off handler in `settings/log.rs`.

Rejected: per-sheet Escape handlers in Settings pages (easy to miss on new sheets); capture-phase blocking (swallows
Escape before inner menus or fields run).

Held by `kit::patterns::sheet::stop_escape` in `Sheet`, `Over`, and `Palette`; watched by
`kit::patterns::sheet::tests::escape_in_a_sheet_or_its_menu_does_not_bubble_to_outer_escape_handler` and
`settings::escape_in_settings_sheets_leaves_settings_open`.
To look at: custom dialogs built directly on `gpui_kit::base::Dialog` outside `kit::patterns` must stop Escape.

## Repository file strips filter from one shared helper

Shared `Layouts.files` caused "Close the others", preview reuse, tab close, and tab drag to cross repositories.

`dock::file_tabs::files_of` filters by repository and picks the active or last-visited tab, shared by `Files::open`,
`strip`, `show`, `move_file`, `close_other_files`, and `remove`; non-mission tab shortcuts read `strip` under
`actions::on_file_tabs`.

Rejected: splitting `Layouts.files` per repository (changes persisted layout keys).

Held by `dock::file_tabs::files_of` and `strip`; watched by
`tabs::a_repository_tab_strip_keeps_dragged_tabs_and_leaves_other_repositories_alone`.
To look at: closing the last file in one repository leaves `Layouts.files` on another while `Files::open` stays empty.

## Open menus carry their own Menu key context

Board card shortcuts and Settings `j`/`k`/`/` guarded on an unset `!DrawnMenu` context and fired behind context menus.

`kit::controls::menu` (`menu/open.rs`) sets `"Menu Select Tree"`, and `keymap.rs` and `settings/nav.rs` guard on `!Menu`.

Rejected: guarding on `!Select` (breaks `j`/`k` in Settings when group `Tabs` are focused).

Held by `keyed` in `menu/open.rs`, `keymap::bind_config`, and `settings/nav::bind_keys`; watched by
`issues::a_context_menu_on_the_board_blocks_board_shortcuts` and
`settings::a_context_menu_in_settings_blocks_page_navigation`.
To look at: custom popups skipping `kit::controls::menu` must set `"Menu"` themselves.

## Capture handlers check own focus, caret and dismissal

Capture handlers on Palette, Find, and `ChatView` stole keys from child inputs and reopened escaped slash suggestions.

`Palette::with_keys`, `Find::render`, and `ChatView::message_box` check own focus; Shift+Enter inserts a newline;
suggestions drop on blur or caret move (`.beside_text()` on rows) and stay closed via `dismissed_suggest` until edit.

Rejected: checking focus only on Enter and Paste; dropping suggestions without `.beside_text()`.

Held by `Palette::with_keys`, `Find::own_focus`, `ChatView::message_box`, `ChatView::escape`, and `composer/suggest.rs`.
Watched by `search::a_long_repo_menu_keeps_its_keys_in_palette_and_find`,
`composer::escaped_commands_stay_closed_and_shift_enter_adds_a_line`, and
`composer::composer_suggestions_leave_queued_edits_and_moved_carets_alone`.
To look at: `dismissed_suggest` resets on any text change; moving the caret mid-word hides slash refreshes.

## Small ones

- Changes Escape closes only the active tab (`close_picked`), focuses `self.list` (`focus_list`), and passes through
  when none is open; file clicks focus `self.list` so Up/Down step (`sessions/changes.rs`, `changes/opened.rs`).
- `TourOverlay::render` renders its tracked-focus veil while waiting for an anchor and keeps focus on clicks;
  `skip_missing` trims backward history so Back disables on step 1 (`tour/overlay.rs`).
- Hidden failed MR creation notifies without re-floating the form (keeping draft text in `ui_state`), and creating
  several MRs notifies each even when the form is open (`forge/request.rs::landed`).
- Empty chat composer Escape closes an open chat find bar before stopping the agent (`chat/view.rs`, `composer.rs`).
- Palette and Find in Files clear each other when opened (`search/mod.rs`, `search/api.rs`, `search/find.rs`).
- `dock::panes::next` and `focus_half` skip hidden halves; `pane.focusLeft` clears maximized fill (`dock/panes.rs`).
- Board filter uses `filter_keys` and drops `clean_on_escape` (`jira/view.rs`).
