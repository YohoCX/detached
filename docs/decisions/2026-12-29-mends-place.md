# Actions stay in the place where they began

2026-12-29

## Acts keep their scope, mission, and board across awaits and notices
Switching workspace, mission, tracker, or board during a request, save, diff, or notice acted on the new place, popped
sheets elsewhere, or dropped actions; unloaded workspaces lacked recreate. Decided: capture `scope`, `session`, and
`board_id` before awaits/notices, pass explicitly (`tasks::edit`, `away::archive_now`, `provision::recover`,
`drop_members_now`, `Archive::ask_clear`), and verify after (with `spawn_window` + `shown_on_screen` in `diff_shown`).
Route notices via `show_in_scope` (`chat::route`) or `ToastAction::Place`, drop `ToastAction::Session`, report stale
errors (`bring_back`, `ports::start`, `open_target`, deleted workspaces), use `name_of_in` in MR notices, notify on
hidden MR failures, load unloaded worksets in `Archive::bring_back`, unify resume in `finish_resume`, spawn board moves,
attach remote docs to `opening_chat`. Why: GPUI keeps the window across spawns/defers. Rejected: a `Spot` wrapper.
Held by: `notices::run_action`, `drafts::say_kept`, `forge::request::{landed, created, failed_to_create}`, `bring_back`,
`remote::ports::start`, `attach_ext_doc_hit`, `attach_external_doc`, `run_board_transition`, `NewPrivate`, `diff_shown`,
`provision::recover`, `away::finish_resume`, `archive::bulk::bring_back`, `mission::tasks::edit`.
Watched by: `a_notice_opens_in_the_workspace_where_its_work_began`,
`a_delayed_show_diff_does_not_open_in_another_workspace`, `an_attached_doc_stays_in_its_mission_and_keeps_focus`,
`stale_notice_actions_say_why_instead_of_doing_nothing`, `a_board_move_handles_closing_the_view_and_switching_boards`,
`a_hidden_request_failure_notifies_without_reopening_and_names_its_workspace_repo`,
`allowing_agents_from_a_stuck_task_starts_only_that_mission_s_task`,
`failed_worktree_recovery_in_another_workspace_tells_instead_of_popping_over_it`,
`bringing_back_another_workspace_s_mission_tells_and_opens_it`,
`bringing_back_an_unloaded_workspace_mission_recreates_and_tells`.
To look at: `opening_chat` returns `None` if a remote chat takes >12s; unloaded remote `Refusal::Recreate` shows
generic recreate copy until its listing arrives.

## A remote window keeps its slot's local workspace
Opening/restarting a remote window lost its local workspace, breaking local terminals. Decided: set `window.local` in
`windows::add` from that slot's `workspace.current` when untaken (else Settings), promote `to` in `open_scope`, relist
in `prepare` when empty/unloaded, prefer untaken in `sync::pick`, keep `closing_unseen` lenient for empty legacy
workspaces. Rejected: workspace ids in `HostedPty`/`Doc::Terminal`. Held by: `windows::{add, prepare}`, `open_scope`,
`sync::pick`, `closing_unseen`. Watched by: `a_local_terminal_in_a_remote_window_keeps_its_workspace`,
`a_window_opening_on_another_machine_keeps_its_own_local_workspace`.
To look at: before Settings loads, `add` trusts `workspace.current` until the first rescan validates it.

## A waiting plugin run tracks its mark and environment
After filling missing values for a file-plugin request, a delayed read kept only a line number and active environment.
Decided: store `Option<MarkId>` in `Fill` and `Option<(MarkId, Option<String>)>` in `PluginFile::then`, clearing `then`
in `text_changed` and `pick_env`; resolve via `MarkId::line` in `show_read` and `Fill::still_lacks`. Held by:
`PluginFile::{show_read, text_changed, pick_env}`, `Fill::still_lacks`.
Watched by: `a_waiting_run_does_not_fire_after_env_or_text_changes_or_line_shift`.
To look at: if a future plugin lets `Keep` edit the open plugin file itself, `text_changed` will clear `then`.

## Private plugin files follow the requested repository
Asking an agent for one repository's saved requests or saving one mixed in another repository's private files. Decided:
`host/private/list`, `host/private/write`, and HTTP `requests`/`send`/`save` accept an optional `path` passed through
`Host::place_of`; omitting `path` falls back to `self.place` so older plugins keep working. Rejected: requiring `path`
or moving `self.place` on list/write. Held by: `Host::{store, private_list, private_write}`, `http::tools`.
Watched by: `private_files_follow_the_requested_repository`, `tools_pass_path_to_private_host_calls`.
To look at: omitting `path` on `save` still writes to the agent chat's anchored repository.

## Terminal CLI requests follow their tab's workspace and mission
`q` and `env run` in a second window targeted the frontmost window, `sessions` leaked other workspaces' sessions, and
`msg` missed conductors in scratch dirs or unquoted multi-word messages. Decided: route `Ask::Q` via `Ptys::tab_context`
and `host::query_in` (filtering `session_snaps` by scope), open `Ask::Env` in the tab's window, match non-`MAIN`
workset senders via `Ptys::tab_place`, and join `text @ ..`. Rejected: matching `MAIN` shells by workset.
Held by: `owner::{query_tab, ask}`, `host::{query_in, session_snaps}`, `Ptys::tab_place`, `inbox::shell_senders`.
Watched by: `cli_q_and_env_target_the_calling_terminals_workspace`, `msg_accepts_unquoted_multi_word_messages`,
`query_in_does_not_leak_sessions_from_another_workspace`,
`shell_peers_and_send_find_a_mission_conductor_from_its_terminal_tab`.
To look at: local terminals in remote windows use `main_window`; headless `env run` says "No window to ask in.".

## A newly created remote workspace connects before follow-up edits
On a fresh remote machine, adding a folder with exclusions, cloning, or adding from a loose file kept the empty scope.
Decided: `repos::ready_workspace` opens a `Remote`, awaits `LinkState::Online`, updates `Hosts`, and returns its live
`Scope` before follow-up edits or `select_workspace`; host `subscribe` waits for `core.revision()`, and
`calls::repos::edit_workspace` lists under the created id. Rejected: `Scope::for_workspace` alone (drops the gate).
Held by: `repos::ready_workspace`, `repos::list::add`, `files::loose`, `remote::host::subscribe`.
Watched by: `first_repositories_on_a_fresh_machine_keep_their_workspace`.
To look at: if a follow-up `ExcludeRepo` fails after `AddFolder`, the workspace exists while Add stays open with error.

## Late chats and gone-folder tabs stay in their own window and mission
Closed-window chats hijacked another window; gone chats popped into switched missions; repeated "Go on in a new
mission" clicks dropped; and `PastChat` tabs mounted with the active workspace. Decided: store `Option<WindowId>` in
`chat::open::At`, verify window/scope/mission before showing or adding, notify `"A mission is being made"` on
`CreatingMission`, route `open_gone_in_archive` via `show_scoped`, guard deferred/async callers on `(scope, session)`
and `pages_in_front`, and pass `ScopeId` via `DocKind::view_in` to `PastChats`.
Held by: `chat::open::{go_on, come, come_local, open_task, open_gone_in_archive}`, `DocKind::view_in`, `PastChats`.
Watched by: `closing_a_window_while_a_chat_opens_does_not_hijack_another_window`,
`going_on_in_a_new_mission_twice_tells_instead_of_dropping`,
`gone_folder_chat_does_not_open_in_another_mission_switched_to_meanwhile`.
To look at: a `PastChat` tab whose workspace is no longer reachable falls back to the active workspace scope on mount.

## Out-of-chat prompts target their repository and report drops
Commit/Push on Home targeted another repo's chat; `tell` and `Fix it` dropped prompts when switching or leaving.
Decided: `sessions::tell::tell_repo` picks a `MAIN` chat with `all_repos` or matching repo path (else `chat::ask` /
`open_there`); `tell` and `acts::fix` post a notice whenever nothing was sent. Held by: `tell::{tell, tell_repo}`,
`checkouts::go`, `acts::fix`. Watched by: `commit_from_home_targets_that_repository_not_another_repo_s_chat`,
`fix_it_and_tell_notify_when_left_behind_or_switching`.
To look at: `tell_repo` checks mounted chats in memory and starts a fresh repo chat if a saved tab is not mounted yet.

## Settings close in their own window, and tours leave saved menu state untouched
Picking an item navigated behind Settings, callers without `window_at_hand` hit `main_window`, and narrow tours lost
`MENU_HIDDEN`. Decided: close Settings via `settings::close_in(window, cx)` (and `open_in`) in person-initiated callers
(`enter_session`, `show_overview`, `Palette::choose_item`, `Find::choose`, `apply_landing`, `ports::open_for`,
`notices::run_action`, `bring_back`, `tour`), keeping Settings open on automatic switches; override `menu_hidden` while
`tour::runs` and use `set_menu_temporary` so tours never write `MENU_HIDDEN`. Rejected: saving/restoring `MENU_HIDDEN`.
Held by: `settings::api::{close_in, open_in}`, `shell::controls::{menu_hidden, set_menu_temporary}`, `TourOverlay`.
Watched by: `search_find_and_places_close_settings_when_navigating`,
`narrowing_during_a_tour_keeps_the_saved_menu_state_and_background_tour_keeps_settings`.
To look at: callers without `&Window` (`come_forward`, `settings::close`) still fall back to `main_window`.

## Mission steps stay in page history and narrow menus hide on re-selection
Moving between missions wrote no Back step, and clicking an open page or usage limit in a narrow window kept the menu.
Decided: resolve `pages::MISSION` to `Page::of(MISSION, session_id)` when `Workspace` exists, skip archived/gone
missions in `pages::step`, drop mission steps on `pages::reset`, switch session before opening `MISSION` (and open
`REPOSITORY` before switching to `MAIN`), and call `hide_narrow_menu` on page, mission, and usage limit clicks.
Held by: `pages::{resolve, step, reset}`, `shell::controls::hide_narrow_menu`, `sessions::select`, `repos::open`.
Watched by: `back_and_forward_return_between_missions_and_skip_archived`,
`choosing_the_already_open_page_hides_the_narrow_menu`.
To look at: any direct `pages::open(MISSION)` before switching sessions still records a step for the previous mission.

## Usage chats carry their workspace when starting a new mission
"Go on in a new mission" from Usage created the mission in the active workspace instead of the chat's. Decided: record
optional `workspace` on `TurnItem`/`SessionRow`, expose `Scope::for_workspace`, resolve it in `archive::chat_scope`
(folder fallback for older hosts), connect unloaded remote workspaces via `repos::ready_workspace` in `Past::go_on`.
Rejected: remote `Scope::for_workspace` alone. Held by: `usage::report_at`, `archive::chat_scope`, `Past::go_on`.
Watched by: `going_on_from_a_usage_chat_starts_the_mission_in_the_chats_workspace`.
To look at: chats from deleted workspaces or unmatched paths fall back to the machine's active workspace scope.

## Terminal tab renames follow their tab's scope and confirm with the host
Renaming a terminal tab offline, during a workspace switch, or before open silently dropped host updates. Decided: pass
`Entity<DocTab>` and prior title into `DocKind::renamed`, save via `dock::save_tab`, resolve scope via `DocTab::scope`
/`host_target`, notify and revert on `Refused`/`Unknown` (skipping older hosts without shell lists), and send pre-open
titles in `dock::terminals::opened`. Rejected: blocking local rename on host reply. Held by: `dock::save_tab`,
`rename::commit`, `dock::terminals::opened`, `TerminalDocs::renamed`, `shared::rename`.
Watched by: `terminal_tab_rename_handles_pre_open_offline_and_workspace_switch_blur`.
To look at: a one-way network drop reverts the title locally even if the host applied it until the next shell sync.

## Small ones
- Notice mousedown prevents default; `Palette::attach_doc` restores focus; `nav::{travel, visible}` stay in scope.
- Local machine actions keep local scope; Usage mission opens use `Archive::find`; chat/waiting names & `Session::past`
  use own `ScopeId` (`resuming_a_past_chat_in_another_workspace_keeps_that_workspace_and_its_repos`).
- `dock`/`panes` call `place::uncover`; `Selected` keys `DiffDoc` by mission; `confirm_unsaved` uses `names_of`
  (`quit_unsaved_prompt_names_each_window_s_repository_in_its_own_workspace`).
- `plugins::tab` keeps `cwd` in `Doc::Plugin`; remote adopt defers `Files` via `flush_reveal`/`show_tree_in`; Repo
  Changes `notes::foot` stays per repo and `compare_with` clears `compare`; task `Answers` uses per-window `Own`.
- `Archive` is `Focusable` for `HISTORY`, Back restores focus/Usage, `More` is `.unsorted()`; commit `draft::one_turn`
  saves under `job.repo`/`job.id` and calls `usage::recorded`.
