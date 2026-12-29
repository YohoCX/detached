# Shortcuts act only on what is on screen

2026-12-29

## Keyboard shortcuts are gated by what is on screen

Pressing tab, pane, terminal, session, or navigation shortcuts while Settings, a modal sheet, the welcome tour, or
another page stood in front closed or shuffled hidden tabs and pulled focus off-screen.

Every shortcut from key bindings, Double Shift, or a terminal now passes through `actions::press` (backed by
`actions::works`) against one scope table (`WithTabs`, `Uncovered`, `Anywhere`), wired from `shell::register_hosts`.
`kit::basis::held` tracks active holds per window (sheets, menus, popovers, palettes, narrow menu), and `tour::runs`
tracks active tours so a tour stops every shortcut except Quit. `actions::all_in` greys out commands blocked by
Settings, a tour, or a page without tabs (without checking `held`, because palettes and shortcut sheets hold focus).
In a terminal, a refused shortcut falls through into the shell.

One gate covers all bindings without repeating visibility checks across registrations, while `actions::dispatch` stays
open for menus, buttons, and the command palette.

Rejected: gating inside `actions::dispatch` (breaks palette and menu items invoked while they lie over the page);
repeating checks at every action registration (scatters the rule); blocking `nav.back`, `panel.sessions`, or
`tabs.switcher` on `held` (they close peeks, close the narrow menu, and step through the open tab switcher).

Held by `actions::works`, `actions::press`, `actions::all_in`, `kit::basis::held`, and `tour::runs`.
Watched by `keys::shortcuts_do_not_act_behind_settings_sheets_or_the_tour` and
`keys::hidden_file_tabs_ignore_tab_and_editor_shortcuts`.

To look at: `actions::all_in` greys out `tab.*`, `tabs.next`/`prev`, `pane.*`, and `chat.stop` on pages without tabs;
check whether any command-palette flow expects them on Home. `repos::showing` returns `None` until a repository page's
view is built on first draw.

## File and diff handlers count only while drawn

File and diff shortcuts (`editor.gotoLine`, `file.save`, `file.edit`, `file.run`, `markdown.preview`,
`vcs.lineHistory`, `diff.next`, `diff.prev`) stayed registered off-screen, stealing focus into invisible inputs, saving
hidden files, advertising unavailable commands, and leaving `Viewer`'s quiet no-ops above a repository Log diff after
visiting Files.

`actions::while_drawn` uses keyed window state inside `render` to mark a view's registrations active only while it is
drawn and put them ahead of always-active fallbacks; dropping the keyed state hides them when the view unmounts.
`FileView`, `Loose`, and `DiffView` call `while_drawn`. `Viewer` registers its quiet no-ops as unavailable in `all_in`
without `while_drawn`, so they stay below any drawn view and no longer advertise unavailable commands.

Visibility follows the real render tree across hidden panels, Settings, Quick Look, peeks, and repository tabs without
manual raise hooks per container.

Rejected: adding manual `raise` calls in `Repository::pick`, `Log::show_diff`, and page switches (misses hidden panels,
Settings, and cached pages); moving diff and editor shortcuts to focus-tree `.on_action` (would lose `diff.*` and
`editor.gotoLine` when focus is outside the diff body, such as in headers or Quick Look).

Held by `actions::while_drawn` and `actions::here`, called from `FileView::render`, `Loose::render`, and
`DiffView::render`.
Watched by `log::a_diff_in_the_log_keeps_its_keys_after_visiting_files` and
`keys::hidden_file_tabs_ignore_tab_and_editor_shortcuts`.

To look at: `vcs.lineHistory` has no quiet no-op fallback in `Viewer`, so pressing its shortcut off-screen shows an
unavailable notice while the other file and diff shortcuts stay quiet.

## Repository file strips filter from one shared helper

Repository pages share `Layouts.files`, so "Close the others" closed files of other repositories, opening a preview in
one repository replaced another's preview, closing a file could land on another repository's file and blank the viewer,
and dragging a preview tab left it as a preview.

`dock::file_tabs::files_of` filters open files by repository and picks the active tab (falling back to the most recently
visited tab in that strip), shared by `Files::open` and `file_tabs::strip`. Preview reuse checks `in_strip`,
`close_other_files` uses `strip`, `remove` selects the nearest remaining tab in the same strip before focusing, and
`move_file` keeps the moved tab. Non-mission tab close, move, and switch read `strip` gated by `actions::on_file_tabs`
without calling `on_file_page`, which mutates the active page or tab.

Keeping one backing list preserves saved layouts while isolating each repository's strip in one place.

Rejected: splitting `Layouts.files` into separate maps per repository (changes persisted layout keys).

Held by `dock::file_tabs::files_of`, `strip`, `show`, `move_file`, `close_other_files`, and `remove`.
Watched by `tabs::a_repository_tab_strip_keeps_dragged_tabs_and_leaves_other_repositories_alone`.

To look at: closing the last file in one repository while another repository still has open files leaves `Layouts.files`
pointing at the other repository's tab; `Files::open` shows the empty state and `remove` avoids focusing off-strip.

## Open menus carry their own Menu key context

Board card shortcuts (`Shift+Left`/`Shift+Right`) and Settings `j`/`k`/`/` navigation guarded on `!DrawnMenu`, which
nothing ever set, so pressing those keys with a context menu open moved cards or switched pages behind the menu.

`kit::controls::menu` (`menu/open.rs`) now sets `"Menu Select Tree"` on open menus, and `keymap.rs` and
`settings/nav.rs` guard on `!Menu`.

Rejected: guarding on `!Select` (breaks `j`/`k` in Settings when a group tab is focused, since `Tabs` uses `walks` with
`Select Tree`).

Held by `keyed` in `kit/src/controls/menu/open.rs`, `keymap::bind_config`, and `settings::nav::bind_keys`.
Watched by `issues::a_context_menu_on_the_board_blocks_board_shortcuts` and
`settings::a_context_menu_in_settings_blocks_page_navigation`.

To look at: any future custom popup menu that skips `kit::controls::menu` will need the `"Menu"` context itself.

## Capture handlers check own focus, caret and dismissal

Capture-phase key handlers on Palette, Find, and `ChatView` stole Escape, Enter, Tab, and arrows from child inputs (long
repository dropdowns and the queued-message editor), kept stale suggestions after caret moves or blur, accepted commands
on Shift+Enter, and reopened an escaped slash list on every chat update.

`Palette::with_keys` and `Find::render` guard `Escape`/`Enter`/`MoveUp`/`MoveDown` on own field focus (`own_focus`).
`ChatView::message_box` checks one `own` closure across all six captures, lets Shift+Enter insert a newline, drops
suggestions on blur or caret move (`at_word` / `drop_stale_suggest`, with `.beside_text()` on suggestion rows so clicks
do not blur), checks focus and caret when late `@`-mentions arrive, and stores `dismissed_suggest` on Escape until text
changes.

Rejected: checking focus only on Enter and Paste in the composer (leaves Tab, Escape, and arrows hijacked); dropping
suggestions without `.beside_text()` on rows (mouse-down blur wiped suggestions before click ran).

Held by `Palette::with_keys`, `Find::own_focus`, `ChatView::message_box`, `ChatView::escape`, and
`chat/view/composer/suggest.rs`.
Watched by `search::a_long_repo_menu_keeps_its_keys_in_palette_and_find`,
`composer::escaped_commands_stay_closed_and_shift_enter_adds_a_line`, and
`composer::composer_suggestions_leave_queued_edits_and_moved_carets_alone`.

To look at: `dismissed_suggest` resets on any text change; moving the caret inside a word also hides slash refreshes
until the caret is back at a word end.

## Small ones

- Escape in an empty chat composer skips stopping the agent while the chat find bar is mounted and open
  (`ChatView::finding` in `chat/view.rs` and `ChatView::escape` in `chat/view/composer.rs`), so Escape closes find
  first; watched by `composer::escape_closes_the_find_bar_before_stopping_the_agent`.
- Opening any palette mode clears `Search.find`, and opening Find in Files clears `Search.mode` and `Search.checkout`
  (`search/mod.rs`, `search/api.rs`, `search/find.rs`), so the two overlays are never open together; watched by
  `search::opening_one_search_closes_the_other`.
- `Changes` sets `"Changes Diff"` while a diff is shown and `Pane` sets `keymap::DIFF` and registers `diff.next` /
  `diff.prev` via `actions::while_drawn` instead of `.on_action(Run)`, so `N`/`P` and Find Action step changes from
  either the file list or the diff; watched by `diffs::n_p_and_find_action_walk_changes_in_changes_view`.
- `dock::panes::next` includes chat and panel halves only when `dock::place::shown` shows them, `focus_half` ignores
  hidden panels, and `pane.focusLeft` calls `dock::to_chat` to clear maximized fill; watched by
  `keys::pane_focus_shortcuts_never_land_in_a_hidden_panel_or_chat`.
- `JiraView::render` passes `board.filter_input` and `board.focus` to `filter_keys` in Board mode (and drops
  `clean_on_escape` on `board.filter_input`), so Escape clears the filter and empty Backspace returns focus to cards;
  watched by `issues::board_filter_keys_clear_with_escape_and_return_to_cards_on_backspace`.
