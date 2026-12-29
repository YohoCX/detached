# Actions stay in the place where they began

2026-12-29

## Acts keep their scope, mission, and board across awaits and notices
Switching workspace, mission, tracker, or board during a request, save, or diff, or before clicking a notice, acted on
the new place, popped sheets over it, or dropped actions; unloaded workspaces lacked recreate.
Decided: capture `scope`, `session`, and `board_id` before awaits/notices, pass them explicitly (`tasks::edit`,
`away::archive_now`, `provision::recover`, `drop_members_now`, `Archive::ask_clear`), and verify after awaits (with
`spawn_window` + `shown_on_screen` in `viewer::diff_shown`). Route notice opens via `Workspace::show_in_scope` (with
`chat::route`) or `ToastAction::Place`, delete `ToastAction::Session`, report stale notice errors (`away::bring_back`,
`ended::bring_back`, `ports::start`, `places::open_target`, deleted local workspaces in `notices::run_action`), use
`name_of_in` in MR notices, notify instead of `window::float` on hidden MR failures, load unloaded local worksets in
`Archive::bring_back`, unify resume in `finish_resume`, run board moves via `kernel::spawn`, and attach remote external
docs to `chat::open::opening_chat`.
Why: GPUI keeps the window across spawns and defers, so only scope, mission, and board change underneath an act.
Rejected: a shared `Spot` wrapper across features; silently dropping late failures or yanking navigation back.
Held by: `notices::run_action`, `drafts::say_kept`, `forge::request::{landed, created, failed_to_create}`,
`away::bring_back`, `ended::bring_back`, `remote::ports::start`, `plugins::attach_ext_doc_hit`,
`chat::attach_external_doc`, `jira::board::actions::run_board_transition`, `files::tree::private::NewPrivate`,
`files::viewer::diff_shown`, `provision::{recover, finish_resume}`, `archive::bulk::bring_back`, `mission::tasks::edit`.
Watched by: `a_notice_opens_in_the_workspace_where_its_work_began`,
`a_delayed_show_diff_does_not_open_in_another_workspace`,
`a_hidden_request_failure_notifies_without_reopening_and_names_its_workspace_repo`,
`stale_notice_actions_say_why_instead_of_doing_nothing`, `an_attached_doc_stays_in_its_mission_and_keeps_focus`,
`a_board_move_handles_closing_the_view_and_switching_boards`,
`allowing_agents_from_a_stuck_task_starts_only_that_mission_s_task`,
`failed_worktree_recovery_in_another_workspace_tells_instead_of_popping_over_it`,
`bringing_back_another_workspace_s_mission_tells_and_opens_it`,
`bringing_back_an_unloaded_workspace_mission_recreates_and_tells`.
To look at: `opening_chat` returns `None` if a remote chat takes over 12s to mirror; an unloaded remote mission hitting
`Refusal::Recreate` shows generic recreate copy until its member listing arrives.

## A remote window keeps its slot's local workspace
Opening or restarting a remote window lost its local workspace, breaking live local terminals and opening wrong dirs.
Decided: set `window.local` in `windows::add` from that slot's `workspace.current` when untaken (else Settings),
promote pending `to` in `open_scope`, relist in `prepare` when empty/unloaded, prefer untaken in `sync::pick`, keep
`closing_unseen` lenient for empty legacy workspaces. Why: reuses `workspace.current`, avoiding migration.
Rejected: storing local workspace ids inside `HostedPty`/`Doc::Terminal`; making `Workspace::has` claim `local`.
Held by: `workspace::windows::{add, prepare}`, `Workspace::open_scope`, `workspace::sync::pick`, `closing_unseen`.
Watched by: `a_local_terminal_in_a_remote_window_keeps_its_workspace`,
`a_window_opening_on_another_machine_keeps_its_own_local_workspace`.
To look at: before Settings finishes loading, `add` trusts `workspace.current` until the first rescan validates it.

## A waiting plugin run tracks its mark and environment
After filling missing values for a file-plugin request, a delayed read kept only a line number and active environment.
Decided: store `Option<MarkId>` in `Fill` and `Option<(MarkId, Option<String>)>` in `PluginFile::then`, clearing `then`
in `text_changed` and `pick_env`; resolve via `MarkId::line` in `show_read` and `Fill::still_lacks`.
Rejected: adding a new running-card waiting/cancel UI while waiting for a busy plugin read.
Held by: `PluginFile::{show_read, text_changed, pick_env}`, `Fill::still_lacks`.
Watched by: `a_waiting_run_does_not_fire_after_env_or_text_changes_or_line_shift`.
To look at: if a future plugin lets `Keep` edit the open plugin file itself, `text_changed` will clear `then`.

## Private plugin files follow the requested repository
Asking an agent for one repository's saved requests or saving one mixed in another repository's private files.
Decided: `host/private/list`, `host/private/write`, and HTTP `requests`/`send`/`save` accept an optional `path` passed
through `Host::place_of`; omitting `path` falls back to `self.place` so older plugins keep working.
Rejected: requiring `path` (breaks older plugins) or moving `self.place` on list/write (affects `host/send`).
Held by: `Host::{store, private_list, private_write}`, `http::tools::{requests, send_one, find, save}`.
Watched by: `private_files_follow_the_requested_repository`, `tools_pass_path_to_private_host_calls`.
To look at: omitting `path` on `save` still writes to the agent chat's anchored repository.

## Terminal CLI requests follow their tab's workspace and mission
`q` and `env run` in a second window targeted the frontmost window, `sessions` leaked other workspaces' sessions, and
`msg` missed conductors in scratch dirs or unquoted multi-word messages.
Decided: route `Ask::Q` via `Ptys::tab_context` and `host::query_in` (filtering `session_snaps` by scope), open
`Ask::Env` in the tab's window, match non-`MAIN` workset senders via `Ptys::tab_place`, and join `text @ ..`.
Rejected: changing `owner::attach`'s closure signature; matching `MAIN` shells by workset (would cross repositories).
Held by: `owner::{query_tab, ask}`, `host::{query_in, session_snaps}`, `Ptys::tab_place`, `inbox::shell_senders`.
Watched by: `cli_q_and_env_target_the_calling_terminals_workspace`,
`query_in_does_not_leak_sessions_from_another_workspace`, `msg_accepts_unquoted_multi_word_messages`,
`shell_peers_and_send_find_a_mission_conductor_from_its_terminal_tab`.
To look at: local terminals in remote windows use `main_window`; headless `env run` says "No window to ask in.".

## A newly created remote workspace connects before follow-up edits
On a fresh remote machine, adding a folder with exclusions, cloning, or adding from a loose file kept the empty scope.
Decided: `repos::ready_workspace` opens a `Remote`, awaits `LinkState::Online`, updates `Hosts`, and returns its live
`Scope` before follow-up edits or `select_workspace`; host `subscribe` waits for `core.revision()`, and
`calls::repos::edit_workspace` lists under the created id.
Rejected: `Scope::for_workspace` alone (drops the connection gate; host rejects writes outside a subscription).
Held by: `repos::ready_workspace`, `repos::list::add`, `files::loose`, `remote::host::subscribe`.
Watched by: `first_repositories_on_a_fresh_machine_keep_their_workspace`.
To look at: if a follow-up `ExcludeRepo` fails after `AddFolder`, the workspace exists while Add stays open with error.

## Late chats and gone-folder tabs stay in their own window and mission
Closed-window chats hijacked another window; gone chats popped into switched missions; repeated "Go on in a new
mission" clicks dropped; and `PastChat` tabs mounted with the active workspace.
Decided: store `Option<WindowId>` in `chat::open::At`, verify window/scope/mission before showing or adding, notify
`"A mission is being made"` on `CreatingMission`, route `open_gone_in_archive` via `show_scoped`, guard deferred/async
callers on `(scope, session)` and `pages_in_front`, and pass `ScopeId` via `DocKind::view_in` to `PastChats`.
Rejected: changing `DocKind::view` across all kinds (`view_in` default leaves unrelated kinds untouched).
Held by: `chat::open::{go_on, come, come_local, open_task, open_gone_in_archive}`, `DocKind::view_in`, `PastChats`.
Watched by: `closing_a_window_while_a_chat_opens_does_not_hijack_another_window`,
`going_on_in_a_new_mission_twice_tells_instead_of_dropping`,
`gone_folder_chat_does_not_open_in_another_mission_switched_to_meanwhile`.
To look at: a `PastChat` tab whose workspace is no longer reachable falls back to the active workspace scope on mount.

## Out-of-chat prompts target their repository and report drops
Commit/Push on Home targeted another repo's chat; `tell` and `Fix it` dropped prompts when switching or leaving.
Decided: `sessions::tell::tell_repo` picks a `MAIN` chat with `all_repos` or matching repo path (else `chat::ask` /
`open_there`); `tell` and `acts::fix` post a notice whenever nothing was sent.
Rejected: always starting a fresh chat on Commit/Push (would ignore an open `All repositories` or same-repo chat).
Held by: `sessions::tell::{tell, tell_repo}`, `mission::checkouts::go`, `mission::acts::fix`.
Watched by: `commit_from_home_targets_that_repository_not_another_repo_s_chat`,
`fix_it_and_tell_notify_when_left_behind_or_switching`.
To look at: `tell_repo` checks mounted chats in memory and starts a fresh repo chat if a saved tab is not mounted yet.

## Settings close in their own window, and tours leave saved menu state untouched
Picking an item navigated behind Settings, callers without `window_at_hand` hit `main_window`, and narrow tours lost
`MENU_HIDDEN`. Decided: close Settings via `settings::close_in(window, cx)` (and `open_in`) in person-initiated callers
(`enter_session`, `show_overview`, `Palette::choose_item`, `Find::choose`, `apply_landing`, `ports::open_for`,
`notices::run_action`, `away::bring_back`, `ended::bring_back`, `tour`); keep Settings open on automatic switches
(`pages::open`); override `menu_hidden` while `tour::runs` and use `set_menu_temporary` so tours never write
`MENU_HIDDEN`. Rejected: saving/restoring `MENU_HIDDEN` in `TourOverlay` (breaks starting narrow and finishing wide).
Held by: `settings::api::{close_in, open_in}`, `shell::controls::{menu_hidden, set_menu_temporary}`, `TourOverlay`.
Watched by: `search_find_and_places_close_settings_when_navigating`,
`narrowing_during_a_tour_keeps_the_saved_menu_state_and_background_tour_keeps_settings`.
To look at: callers without `&Window` (`come_forward`, `settings::close`) still fall back to `main_window`.

## Mission steps stay in page history and narrow menus hide on re-selection
Moving between missions wrote no Back step, and clicking an open page or usage limit in a narrow window kept the menu.
Decided: resolve `pages::MISSION` to `Page::of(MISSION, session_id)` when `Workspace` exists, skip archived/gone
missions in `pages::step`, drop mission steps on `pages::reset`, switch session before opening `MISSION` (and open
`REPOSITORY` before switching to `MAIN`), and call `hide_narrow_menu` on page, mission, and usage limit clicks.
Rejected: keeping a parallel mission stack in `Shell` (would split Back/Forward ordering across missions and pages).
Held by: `pages::{resolve, step, reset}`, `shell::controls::hide_narrow_menu`, `sessions::select`, `repos::open`.
Watched by: `back_and_forward_return_between_missions_and_skip_archived`,
`choosing_the_already_open_page_hides_the_narrow_menu`.
To look at: any direct `pages::open(MISSION)` before switching sessions still records a step for the previous mission.

## Small ones
- Notice mouse-down prevents default (`a_click_on_the_words_of_a_notice_leaves_the_keyboard_alone`).
- `Palette::attach_doc` restores focus; `nav::{travel, visible}` and chat/waiting names stay in their scope.
- Local machine actions stay local (`machines_actions_for_this_computer_act_locally_from_a_remote_window`).
- Usage mission opens use `Archive::find` (`a_mission_of_another_workspace_opens_from_usage_with_its_chats_and_note`).
- `Session::past` takes `ScopeId` (`resuming_a_past_chat_in_another_workspace_keeps_that_workspace_and_its_repos`).
- `dock`/`panes` open paths call `place::uncover` (`opening_in_a_hidden_panel_brings_it_into_sight`).
- `files::changes::Selected` keys `DiffDoc` by mission (`show_diff_from_changes_keeps_active_comparison_and_mission`).
- `plugins::tab` stores `cwd` in `Doc::Plugin` (`a_plugin_tab_remembers_its_picked_repository_across_restarts`).
- `confirm_unsaved` uses `names_of` (`quit_unsaved_prompt_names_each_window_s_repository_in_its_own_workspace`).
