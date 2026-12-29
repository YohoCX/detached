# Self-check answers, remote relay guards, private file tabs and key clashes

2026-12-29.

## Self-check answers stand above findings and in summaries

A Self-check Council over a question finished with "Nothing found in this round." on screen and finding counts
in the inbox summary, hiding the answer written in `done(note)`.

- `self-check` is handled as an outcome mode: the round page renders each `done(note)` from `state.cases()` above
  findings (and a waiting line until reported), and the inbox summary prints `answer:` lines instead of counts.
- Why: the built-in `self-check` mode instructs the reviewer to put its answer in `done(note)` with zero findings
  as a valid result, and the record already keeps participant notes.
- Rejected: adding `note`, `synthesis`, `outcome` and `ideas` to the `councils` GraphQL schema here, because
  changing the read schema is a wider contract decision.
- Rule: `outcome::has`, `outcome::render` (`crates/app/src/council/outcome.rs`) and `live::summary`
  (`crates/kernel/src/council/live/summary.rs`).
- Tests: `person::council::a_self_check_shows_its_answer` and
  `kernel::council::tests::modes::a_self_check_summary_gives_the_answer_instead_of_counts`.

To look at: agents querying `councils(run:)` over GraphQL still cannot read a participant's `note` directly, only
through the inbox summary; and `live::summary` returns after `answer:` lines for `self-check` without listing
finding counts if a self-check run also reports findings.

## Removing a remote machine's last or active relay asks first

Turning off `Public relays` on another machine's Network page saved at once and dropped its last relay, cutting it
off until someone sat down at it.

- Changing relays on another machine asks first whenever the new list is empty or drops the relay carrying a
  relayed connection. Turning off `Public relays` opens an inline `Keep` / `Turn off` banner like `Let other
  computers in`; removing an owned relay adds the warning to its existing confirmation dialog. Local changes and
  removals that leave another active relay save at once.
- Why: stops remote lockout without adding confirmation noise locally or prompting twice for an owned relay.
- Rejected: asking on every relay toggle, or showing a second banner after the owned-relay confirmation dialog.
- Rule: `Network::relay_cutoff` (`crates/app/src/remote/network.rs`).
- Tests: `person::machines::removing_the_last_relay_of_another_machine_asks_first` and
  `person::machines::the_network_page_of_a_machine_changes_that_machine`.

To look at: the guard lives only in the Network page UI, not in the kernel; and when another relay exists,
detecting removal of the active relay depends on `live_path` and `live_route` reporting `PathKind::Relayed`.

## Moving a private plugin file takes its open tab and draft with it

Sharing or making local an open private plugin file moved it on disk while the tab stayed on the deleted path, so
saving recreated the old copy (shadowing the shared file), and open private files never highlighted in the tree.

- `Tree::move_private` calls `panel::replace_file` (wired to `dock::file_tabs::replace_file`), which saves any
  unsaved draft under the new path's draft key, drops the old draft key, rebinds matching open tabs to the new
  `Doc` and updates `Workspace::shown`. `Tree::render` matches local private files against `Doc::Loose` and shared
  ones against `Doc::File` under `.detached/private/`.
- Why: routing through `panel::Opener` keeps `files/tree.rs` off `dock::` and gives future file renames one helper.
- Rejected: refusing the move while open or dirty (blocks normal work); keeping shared private files as
  `Doc::Loose` (loses repository file features).
- Rule: `file_tabs::replace_file` (`crates/app/src/dock/file_tabs.rs`), `Tree::move_private` and `Tree::render`
  (`crates/app/src/files/tree.rs`).
- Test: `person::forms::moving_an_open_private_file_keeps_its_tab_and_mark`.

To look at: moving a clean file open in Edit mode remounts the new view in Read mode (clean non-empty files open
in Read mode); and `replace_file` rebinds tabs in the current window only, not a second window on the same scope.

## The leader key alone is reserved, and clashes name every command

Recording the leader key alone on Keys offered `Use them here` while naming only the first command, then silently
unbound every leader sequence. Other multi-command prefix clashes also named only the first command.

- Recording the lone leader key is refused as reserved (like macOS menu keys), with no `Use them here` button.
  When a recorded chord clashes with several commands, `taken` is deduplicated and the error names every command
  that loses its keys while keeping the single-command wording unchanged.
- Why: `keymap.json` stores one override per command, so taking a prefix unbinds whole commands; refusing the lone
  leader stops accidental mass unbinding and listing every clashing command makes real prefix clashes plain.
- Rejected: changing `keymap.json` to subtract individual chords (breaks the one-override-per-action rule);
  refusing sequences that start with the leader key (blocks custom leader bindings).
- Rule: `Page::save` and `clashes` (`crates/app/src/keymap/page.rs`).
- Test: `person::keys::reserved_leader_and_multi_command_clashes_are_told_whole`.

To look at: binding a sequence that starts with the leader and hits an existing leader command still offers
`Use them here`, which unbinds both the direct chord and the leader chord of that command.

## Plugin themes apply to every workspace and load before the window opens

Themes in a workspace-scoped plugin never showed in Appearance, and user or plugin themes flashed Graphite at start.

- Theme-only catalog entries (`Entry::themes_only`, `Manifest::themes_only`) are offered for every workspace only;
  workspace-scoped plugins with themes note on Installed that themes show when installed for every workspace.
  `appearance::take` saves `theme.file` in `ui.json`, read via `themes::read_file` in `appearance::init` before open.
- Why / Rejected: Appearance is shared across all windows, so loading one workspace's themes would recolor other
  windows; scanning all plugins synchronously on startup was rejected in favor of reading the one saved theme file.
- Rule / Tests: `Manifest::themes_only`, `Page::offer`, `Page::entry`, `appearance::start_file`;
  `person::plugins::a_plugin_of_one_workspace_says_its_themes_need_every_workspace`,
  `person::looks::an_own_or_plugin_theme_holds_from_the_first_look_after_a_restart`.

To look at: catalog publishing must set `themes_only: true` for future theme-only entries; if a plugin is disabled
offline, its cached `theme.file` paints once on startup before `reload` reports it missing.

## Every added folder without its own group gets a head

Adding a folder whose repositories sit in subfolders or alone in `Other folders` left no head to remove or lock it.

- `extra_groups` gives a folder head and menu to every added folder without its own group or solo repo; `build_group`
  shows the empty-folder row only when no listed repo sits inside and hides the fold chevron with no direct rows.
- Why / Rejected: listing folders only in Settings was rejected because folder actions live on Repositories.
- Rule / Test: `rows::extra_groups` (`repos/list/rows.rs`), `build_group` (`repos/list.rs`);
  `person::repos::an_added_folder_with_subfolders_is_marked_read_only_and_removed`.

To look at: a workspace with one repo in its default folder now shows that folder's head under `Other folders`.

## Orphan worktree removal accepts a listed worktree's main repository

Removing a merged worktree whose main repo lives outside the workspace failed as "no longer listed".

- `calls::git::edit_worktree` accepts `WorktreeEdit::Remove` when `path` is listed and its `worktree_of` equals
  `repo`, while still refusing unlisted `Create`, unlisted `Remove` and mismatched `repo`.
- Why / Rejected: passing the worktree path as `repo` was rejected because `git worktree remove` acts on the main
  repository and the kernel still validates both paths.
- Rule / Tests: `calls::git::edit_worktree` (`crates/kernel/src/calls/git.rs`);
  `person::trees::an_orphan_worktree_that_is_merged_is_removed`,
  `kernel::calls::git::tests::an_unlisted_repository_is_refused_except_removing_its_listed_worktree`.

To look at: matching compares stored strings (`r.path == *path`, `r.worktree_of == repo`), relying on listed paths.

## Small ones

- `dock::place::widen` returns early when `room <= 0` or `part::least() / room >= 0.5` so keyboard resize never
  panics in tight windows or at 200% text, and `sizes::menu` clamps to `whole - part::least()`
  (`person::sizes::resizing_the_panel_by_keys_does_not_panic_in_a_small_window`).
- `appearance::reload` passes `active.path` as `last` to `files::find` only when `active.name == name`, so a broken
  active custom theme does not block switching to another theme
  (`person::looks::a_broken_theme_still_lets_one_switch_to_another`).
- `plugins::tab::View::reload` clears `error` and calls `start_tui` (bumping `launch`) for failed TUI tabs
  (`person::plugins::a_failed_plugin_terminal_starts_when_tried_again`).
- Settings `Reset` calls `appearance::reset_text_size` directly; `terminal::input::handle_font_action` checks
  `kit::frame::whole(window)` before resetting terminal font size
  (`person::looks::reset_beside_text_size_and_zero_in_a_terminal_act_on_the_right_zoom`).
- `ChatView::paste` clears any non-empty selection via `replace("", window, cx)` before pushing a long-paste chip so
  undo still restores it (`person::composer::a_long_paste_replaces_the_selection_in_the_box`).
- `ChatView::work_key` (first non-held step) is shared by `work_row`, `prepare_work_focus` and `find::open_to`, and
  answered asks unfold via `open_resolved_asks`
  (`app::chat::view::tests::find_unfolds_refused_first_work_and_resolved_asks_and_keeps_reveal_focus`,
  `person::answers::find_unfolds_an_answered_question`).
