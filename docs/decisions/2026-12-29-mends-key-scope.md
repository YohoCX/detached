# Shortcuts and late focus act only on what is on screen

2026-12-29

## Keyboard shortcuts are gated by what is on screen

Tab, pane, terminal, session, and navigation shortcuts fired behind Settings, modal sheets, the tour, or tabless pages.

Key bindings, Double Shift, and terminals pass through `actions::press` (`actions::works`) against one table
(`WithTabs`, `Uncovered`, `Anywhere`), wired from `shell::register_hosts`. `kit::basis::held` tracks active holds per
window (sheets, menus, popovers, palettes, narrow menu), and `tour::runs` blocks all shortcuts except Quit during a
tour. `actions::all_in` greys commands blocked by Settings, a tour, or a tabless page (not `held`, since palettes hold
focus). Refused terminal shortcuts fall through to the shell. Rejected: gating `actions::dispatch` (breaks palettes and
menus); per-action checks; blocking `nav.back`, `panel.sessions`, or `tabs.switcher` on `held`.

Held by `actions::works`, `actions::press`, `actions::all_in`, `kit::basis::held`, `tour::runs`. Watched by
`keys::shortcuts_do_not_act_behind_settings_sheets_or_the_tour` and
`keys::hidden_file_tabs_ignore_tab_and_editor_shortcuts`.
To look at: `repos::showing` returns `None` until a repository page is first drawn.

## File and diff handlers count only while drawn

File and diff shortcuts acted on off-screen tabs and left `Viewer`'s quiet no-ops above repository Log diffs.

`actions::while_drawn` keeps keyed window state during `render` so handlers count only while drawn and outrank
always-active fallbacks. `FileView`, `Loose`, `DiffView`, and `Changes`'s `Pane` call `while_drawn`; `Viewer` keeps
silent fallbacks below them without advertising unavailable commands. Rejected: manual `raise` hooks (misses hidden
panels and cached pages); focus-tree `.on_action` (loses diff and goto-line keys from headers and Quick Look).

Held by `actions::while_drawn` and `actions::here`. Watched by
`log::a_diff_in_the_log_keeps_its_keys_after_visiting_files`, `diffs::n_p_and_find_action_walk_changes_in_changes_view`,
and `keys::hidden_file_tabs_ignore_tab_and_editor_shortcuts`.
To look at: `vcs.lineHistory` has no quiet fallback in `Viewer` and shows an unavailable notice off-screen.

## Late focus, sheets and page turns check Since and Settings

Slow chat/mission opens, deferred mounts, file/diff/plugin loads, delayed Jira/Pipeline/MR/plugin calls, and late
resumes, Fix diffs, First-start adds, or connecting hosts stole focus, popped sheets, or turned pages unexpectedly.

`window::Since` (`window/since.rs`) records window, place `(scope, session, page)`, open peek, hold generation
(`kit::basis::last_hold`), and input count (keys in `shell::label_key` skipping lone modifiers; mouse downs in
`shell/view.rs` skipping `click_count > 1`). `Since::here` requires same place, `!covered_in`, no newer hold, and same
peek; `Since::quiet` also requires no input; `Since::quiet_entered` allows entering the new mission itself.
`focus_blocked` asks Settings via `window/float.rs::is_covered`; `DocTab::mount` rechecks in its defer;
`terminals::focus`, `file_tabs::focus_file`, and `dock::can_focus_doc_view` check `focus_blocked`/page; `chats::add`
keeps `chats.shown`. Late chats, terminals, and `sessions/api.rs` add tabs quietly; `FileView`, `Loose`, `DiffView`,
and `plugins::tab::View` gate focus on `quiet`; `MrChip`, `Pipelines::open_run_for`, and `JiraView::move_card_to_column`
gate on `here`. Plugin previews (`plugins/tab.rs`, `plugins/mod.rs`) check `here`, visibility, folder, and read-only
before confirming, else cancel with `"<action> was not run"`. Mission resumes (`sessions/away.rs`, `archive/bulk.rs`,
`provision.rs`) skip the empty sheet for non-recreate, check `Since` + `Archive::nav`, and notify with `Open`;
`Name::save` (`places/sheets.rs`) checks `sink_it` + place/covered. `waiting::open` drops late Fix diffs via `Since` +
`OpenSeq`. `places::open_target` re-calls itself on `Online` (routing to another window) or notifies if `Since` left.
`today/first.rs::add_for` cancels `Adding` on Add close, Repositories hide, or scope/page change. Rejected: `held` in
`focus_blocked`; comparing `FocusHandle`s or `Archive::open`; `Since` in `Name::save` (breaks Settings).

Held by `window::Since`, `window/float.rs::is_covered`, `DocTab::mount`, `dock::can_focus_doc_view`, `chat/open/task`,
`sessions/away.rs`, `waiting/api.rs`, `repos/places.rs`, `today/first.rs`. Watched by `window::since::tests` and person
tests in `chats`, `missions`, `files`, `pipelines`, `issues`, `plugins`, `past`, `tour`, `council`, and `windows`.
To look at: `Finish` (`sessions/finish.rs`) was left untouched because
`finish::two_missions_finished_at_once_are_both_finished` expects queued Finish sheets after switching missions.

## Settings pages check visibility and clean up on close

Cached Settings pages stayed alive after closing Settings or switching pages: late agent logins/installs, account
saves, and plugin installs stole focus or switched pages, and agent login consoles leaked PTYs and kept polling.

`settings::shows_page` checks `window::covered_in`, no floating sheet (`window::afloat`), and `window::in_sight_in`,
with `Screen::sync_shown` and `Following` updating `window::shows` synchronously on open and page switch.
`terminal::console` no longer focuses; `agents::Page` counts runs, focuses only when `shows_page` and run match, closes
rejected or late sessions (including on `attach_hosted` error or window close), and stops its console PTY and scan
polling via `agents::leave` in `Host::save_open`. `accounts::Page` focuses on close only under `shows_page`.
`plugins::settings::catalog::installed` switches to Plugins only when `shows_page`, else posts `"<name> is installed"`.
Rejected: focusing inside `terminal::console` (unaware of page visibility); dropping remote launch tasks (leaks PTYs).

Held by `settings::shows_page`, `window::in_sight_in`, `agents::Page::run`, `agents::leave`, `accounts::Page::close`,
`plugins::settings::catalog::installed`. Watched by
`agents::closing_settings_stops_agent_login_console_and_late_launch_does_not_steal_focus`,
`accounts::a_late_account_save_does_not_steal_focus_after_closing_settings`, and
`plugins::a_late_plugin_install_keeps_another_settings_page_and_notifies`.
To look at: switching Settings pages while an agent login console is open keeps it alive until Settings closes.

## Modal sheets stop Escape from reaching Settings

Pressing Escape inside inline Settings sheets (`accounts.form`, `plugins.git`) closed both the sheet and Settings.
`kit::patterns::sheet::stop_escape` wraps `Dialog` in `Sheet`, `Over`, and `Palette` to stop bubbling `"escape"`
keydowns after `Dialog` or inner controls handle them, removing the one-off handler in `settings/log.rs`. Rejected:
per-sheet handlers; capture-phase blocking (swallows Escape before inner menus).

Held by `kit::patterns::sheet::stop_escape`; watched by `settings::escape_in_settings_sheets_leaves_settings_open` and
`kit::patterns::sheet::tests::escape_in_a_sheet_or_its_menu_does_not_bubble_to_outer_escape_handler`.
To look at: custom dialogs built directly on `gpui_kit::base::Dialog` outside `kit::patterns` must stop Escape.

## Repository file strips filter from one shared helper

Shared `Layouts.files` caused "Close the others", preview reuse, tab close, and tab drag to cross repositories.
`dock::file_tabs::files_of` filters by repository and picks the active or last-visited tab, shared by `Files::open`,
`strip`, `show`, `move_file`, `close_other_files`, and `remove`. Rejected: splitting `Layouts.files` per repository.

Held by `dock::file_tabs::files_of` and `strip`; watched by
`tabs::a_repository_tab_strip_keeps_dragged_tabs_and_leaves_other_repositories_alone`.
To look at: closing the last file in one repository leaves `Layouts.files` on another while `Files::open` stays empty.

## Open menus carry their own Menu key context

Board shortcuts and Settings `j`/`k`/`/` guarded on an unset `!DrawnMenu` context and fired behind context menus.
`kit::controls::menu` (`menu/open.rs`) sets `"Menu Select Tree"`; `keymap.rs` and `settings/nav.rs` guard on `!Menu`.
Rejected: guarding on `!Select` (breaks `j`/`k` in Settings when group `Tabs` are focused).

Held by `keyed` in `menu/open.rs`, `keymap::bind_config`, `settings/nav::bind_keys`; watched by
`issues::a_context_menu_on_the_board_blocks_board_shortcuts` and
`settings::a_context_menu_in_settings_blocks_page_navigation`.

## Capture handlers check own focus, caret and dismissal

Capture handlers on Palette, Find, and `ChatView` stole keys from child inputs and reopened escaped slash suggestions.
`Palette::with_keys`, `Find::render`, and `ChatView::message_box` check own focus; Shift+Enter inserts a newline;
suggestions drop on blur or caret move (`.beside_text()` on rows) and stay closed via `dismissed_suggest` until edit.

Held by `Palette::with_keys`, `Find::own_focus`, `ChatView::message_box`, `ChatView::escape`, `composer/suggest.rs`.
Watched by `search::a_long_repo_menu_keeps_its_keys_in_palette_and_find`,
`composer::escaped_commands_stay_closed_and_shift_enter_adds_a_line`, and
`composer::composer_suggestions_leave_queued_edits_and_moved_carets_alone`.

## Small ones

- `keymap::Page::finish` restores `return_focus` only when the recorder still holds focus (`keymap/page.rs`).
- `FixCard::request` focuses only on user presses, not async `Step::Accept` -> `Step::Preview` (`council/fix.rs`).
- `Form::create` finishes via `kernel::spawn`; `MrChip::open_form_for` checks target repo MRs (`forge/`).
- Changes Escape closes only the active tab (`close_picked`), focuses `self.list`, and passes through when none open.
- `TourOverlay::render` renders its veil while waiting for an anchor; `skip_missing` trims backward history.
- Hidden failed MR creation notifies without re-floating and keeps draft text; several created MRs each notify.
- Empty chat composer Escape closes an open chat find bar before stopping the agent (`chat/view.rs`, `composer.rs`).
- Palette and Find in Files clear each other; `dock::panes` skips hidden halves; Board filter uses `filter_keys`.
- `CommitDetails` and `Log::key` ignore modified navigation keys, keeping Shift+Up/Down in Log (`history/`, `log.rs`).
- `CustomizeMenu` container handles `Up`/`Down` as no-ops so Alt+Up/Down do not switch missions (`customize.rs`).
