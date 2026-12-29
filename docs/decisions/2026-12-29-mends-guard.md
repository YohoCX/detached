# Guards on host reads, actions, read-only repositories, and forms

2026-12-29

## Restricted agents cannot read trackers, usage, or unscoped forge data

Untrusted, verifier, draft, subject-scoped, and Council agents could read private Jira/plugin tracker issues, spawn
tracker plugins, read machine-wide usage, and fetch arbitrary forge issues/pipelines via `detached_read` despite
`plugins_ws: None`.
- `Ctx::tracker` (`crates/kernel/src/host/exec/rows.rs`) guards all six tracker/Jira queries, `transitions`,
  `issueTypes`, and `Query.usage` on `snap.plugins_ws`. `Ctx::repo_issue` and `Ctx::repo_pipelines`
  (`crates/kernel/src/host/exec/forge.rs`) return null/empty when `snap.subject_mr` is set.
- Rejected: silent empty lists (an error matches `core.is_none()`); a separate `tracker_access` flag on `Snap`.
- Watched by: `kernel::host::tests::restricted_identities_cannot_read_trackers_usage_or_unscoped_forge`.
To look at: Subject-scoped agents reviewing a forge issue get `null` from `repo.issue` because `subject_mr` holds only
an MR number.

## Actions check availability before running

Shortcuts bypassed `register_when`/`register_with_context`, so `file.edit` broke read-only markdown preview and
`session.rename` on Main yanked pages silently.
- `actions::run` and `dispatch` (`crates/app/src/actions.rs`) check `disabled(Some(window), cx)` first; `dispatch`
  shows `<title>: <reason>` unless registered with `actions::register_silent` (the seven `files::viewer::STAND_INS`).
- Rejected: keeping all disabled shortcuts silent; returning `Result` from `actions::run`.
- Watched by: `app::actions::tests::run_skips_disabled_actions`, `person::keys::disabled_shortcuts_do_not_run`.
To look at: Non-stand-in disabled shortcuts now show `<title>: Unavailable in this view`.

## Typed ask fields validate before leaving the form

Non-boolean/non-numeric input in ACP form elicitations looked accepted while ACP declined the whole form.
- `Question` carries `#[serde(default)] kind: AnswerKind` with `AnswerKind::invalid` (`crates/core/src/backend/ask.rs`),
  filled in `crates/acp/src/elicitation.rs` and checked across chat, Home/mission cards, and `Session::answer_questions`.
- Rejected: submitting and surfacing a decline error afterward (the ask is already gone on the agent side).
- Watched by: `person::asks::a_typed_question_keeps_an_invalid_answer_in_the_form`.
To look at: Older remote hosts omit `kind`, so their typed forms fall back to `Text`.

## Read-only repositories take no branch switches or prunes

Branch switchers, Search Everywhere, and VCS actions let people prune or check out read-only repositories, and tool
actions looked enabled in an empty workspace.
- `repos::writable_in` (`crates/app/src/repos/mod.rs`) guards `checkout_in` and `prune_in`; `with_active_writable_repo`,
  `CheckoutPicker`'s `writes` flag, and `Palette::load_branches` skip read-only repos; `Item::DockApp` carries action
  `disabled` reasons; `pipeline.run` uses `register_when`.
- Rejected: filtering only in UI pickers without guarding `checkout_in` and `prune_in`.
- Watched by: `person::knowledge::read_only_and_empty_workspace_guards_hold_in_search_and_vcs`.
To look at: With focus on a read-only repo while another writable repo exists, `vcs.checkout`/`vcs.prune` acts on the
writable repo instead of stopping with a read-only notice.

## Disabled controls explain why and match live state

Controls across chat, Council, Mission git, Repos, Settings, Usage, Plugins, and Today either gave no reason, collapsed
loading/error/empty/permission holds into one false string, or stayed live on inactive Council rounds.
- `ChatView::send_blocked`, `Council::can_retry` (with `bool` cancel/resume/retry), `no_request`/`no_check`/`no_message`
  /`no_commit` (`sessions/mission/card.rs`), and per-state checks in `repos/list/menus.rs`,
  `settings/project/exceptions.rs`, `settings/env.rs`, `usage/view.rs`, `plugins/tab/page.rs`, and `today/ready.rs`
  compute the actual hold reason via `.grey(...)` while leaving busy controls plainly disabled.
- Rejected: one cross-crate guard abstraction or a Reason enum per control (plain functions returning `Option` are
  smaller and reuse `.grey`).
- Watched by: `person::composer::offline_and_paused_send_controls_explain_why`,
  `person::reviews::disabled_buttons_give_a_reason`, `person::council::a_council_can_be_cancelled_while_preparing`,
  `sessions::mission::card::tests`, `person::missions::mission_git_menu_gives_honest_disabled_reasons`,
  `person::repos::empty_workspace_menus_give_honest_reasons`,
  `person::usage::save_as_csv_says_counting_while_loading_and_error_when_unreadable`.
To look at: `Council::can_retry` derives the rebuttal round from `rebut<n>-` names; `sessions/delete.rs` and multi-repo
Push in `sessions/mission/card.rs` were already fixed before this pass.

## Remote settings, mission menus, and terminals lock while offline

When a remote machine went offline, Repositories, Workspaces, Repo Settings, mission menus, and terminal close controls
stayed active and failed after interaction, or dropped a terminal tab while its remote shell kept running.
- `settings::away` (`crates/app/src/settings/api.rs`) locks mutating controls across `settings/project.rs` (with check,
  skills, env, exceptions, trust), `settings/workspace.rs`, and `repos/repo_settings.rs` (which also shows `on_host`).
- `shell/missions.rs::acts` and `shell/head.rs` grey host actions with `"Its machine is not connected"`, and background
  mission add/remove/archive act directly on `Workset` (`add_to`, `archive_set`) without switching the active page.
- `terminal::shared::cant_close` via `DocKind::close_blocked` disables offline remote terminal close buttons/menus and
  keeps the tab on `close_doc`/`close_others`; `shared::end` reports `"Still open on <machine>: ..."` on mid-close race.
- Rejected: locking Repositories/Workspaces/Repo Settings on `is_older()` (`level() == 0` edits work on older hosts);
  reusing `DocTab::closable` for offline terminals (breaks local teardown on revocation or shell exit).
- Watched by: `person::settings::remote_repository_and_workspace_settings_lock_when_offline`,
  `person::missions::mission_menus_disable_host_actions_offline_and_background_archive_keeps_page`,
  `person::terminals::closing_a_remote_terminal_offline_says_so_and_keeps_the_tab`.
To look at: `settings/project.rs` and `settings/workspace.rs` stay editable on pre-0.11.3 connected hosts since their
edits are protocol level 0 (only `TrustPart` upgrades via `.whole()`).

## Actions and shortcuts follow what is visible and focused

Reveal, Show diff, file/diff, hidden plugin tab, and terminal actions ignored visible focus; `hints.open` did nothing
from text fields, terminals, or Keyboard Shortcuts; the panel toggle showed in All repositories with no chat.
- `files::shown_on_screen` gates reveal/diff; views use `register_when`/`register_plugin_when` and raise in `set_visible`;
  `keymap::continuations` and `shortcuts::toggle` use `actions::all_in(Some(window), cx)`.
- `hints.open` (`crates/app/src/shell.rs`) focuses `&shell.focus` and defers one paint (`open_labels`) whenever not
  navigating or leaving Palette/Chooser, dropping `show_labels_after_palette`.
- `dock::can_hide_panel` (`crates/app/src/dock/place.rs`) hides the panel toggle, gates `panel.rightRail`/`pane.close`,
  and stops `hide_panel` from setting `place.hidden = true` when no chat exists to take the page.
- Rejected: taking focus on plain `F` (would break modal sheet hints); keeping a palette-only hook for `hints.open`.
- Watched by: `person::files`, `person::plugins`,
  `person::keys::navigation_labels_open_from_fields_terminals_and_shortcuts`,
  `person::frame::all_repositories_without_a_chat_hides_the_panel_toggle_and_keeps_the_panel`.
To look at: `shortcuts::toggle` snapshots availability on open; `main.rs` menu bar still calls `actions::all(cx)`.

## Updates check folder writability before offering a download

A Mac `.app` or AppImage in a read-only folder downloaded the full package before failing with raw `Permission denied`.
- `Install::writable` (`crates/core/src/update.rs`) probes the parent directory with a temp file on the blocking thread
  in `Update::check`, setting `Update::writable` and gating `Update::can_update_in_place`. Unwritable installs show
  `"Open releases page"` and move/admin instructions instead of `Download`.
- Rejected: checking `permissions().readonly()` alone (misses root-owned `0755` folders and read-only volumes);
  keeping the package after `apply_ready` fails (existing tests assert `Download` returns and temp files clear).
- Watched by: `core::update::tests::install_writability_checks_the_apps_folder`,
  `kernel::update::tests::an_unwritable_install_never_downloads`,
  `person::updates::an_update_in_an_unwritable_folder_offers_releases_instead_of_download`.
To look at: `apply_ready` still discards the downloaded package on install failure because three existing tests in
`crates/app/tests/person/updates.rs` assert `Download` reappears and the package file is gone after a failed install.

## Running pipelines lift only pipeline merge holds

`held_with`/`block_reason` (`crates/app/src/forge/merge.rs`) lift only `PipelineRuns`/`PipelineFailed` while running.
Rejected: lifting no holds (breaks auto-merge). Watched by `reviews::running_pipeline_only_lifts_pipeline_holds`.
To look at: `Hold::Checking` stays blocked while a pipeline runs until the forge finishes checking.

## Small ones

- Moved `jira.board.moveLeft`/`moveRight` to `Group::Navigate`; scoped `FixCard` clicks to the card's workspace scope.
- Greyed Prepare `Try again` offline; subscribed Worktrees and Tell fields to input changes.
- Moved `Question`/`Choice` to `crates/core/src/backend/ask.rs`; suppressed `DragFile`/Reveal on historical refs; added
  `GotoLine` to `Loose`.
- `Activity::cancel_in` reports `Refused`/`Unknown` via `say`; `sync_actions` deduplicates Fetch by repo family.
- `Markdown::go_to` queues `#heading` anchors (`sought_heading`) until progressive `feed()` loads them.
- Clicking another queued message while one is edited (`chat/view/queue.rs`) saves the open edit first, then opens it.
- Greyed `"Second tool under this one"` (`dock/panes.rs::split_blocked`) with `"there are two already"` at two halves.
- `DiffView::open_goto` targets `State::default_side()` (`Side::Old` on deleted files) and notifies on missing lines.
- Guarded `"Open in browser"` and `o` on `!web_url.is_empty()`, refocused board on `Clear`, added `"Earlier columns"`.
- `remove_folder` and `relocate_repo` prune uncovered exclusions; `RepoList`/`Listing` track missing excluded paths on
  disk so removed rows show `"Not on disk"` and `"Forget"` instead of `"Put back"`.
- Deleted files grey `"Edit"` (`"The file is deleted"`) and hide Reveal in `files::changed_menu` and `Pane::head`.
- `inbox::awaited` reads `Messages::in_scope` and `inbox::capture`/`View::patch` mirror active council asker ids.
To look at: `today/repositories.rs` still lists main checkouts only.
To look at: An excluded repo deleted from disk updates to "Not on disk" on rescan, since excluded dirs are unwatched.
