# Actions stay in the place where they began

2026-12-29

## Acts keep their scope, mission, and board across awaits and notices

Switching workspace, mission, tracker, or board while a request or save ran, or before clicking Open on a notice,
acted on the newly visible place, popped sheets over another place, or dropped moves and notices. Unloaded workspaces
brought back from History also lacked a recreate path and yanked focus instead of posting an Open notice.

Decided: capture `scope`, `session`, and `board_id` before awaits or notices, pass them explicitly (`tasks::edit`,
`away::archive_now`, `provision::recover`, `drop_members_now`, `Archive::ask_clear`), and verify them after awaits.
Route notice opens via `Workspace::show_in_scope` (with `chat::route`) or `ToastAction::Place`, delete
`ToastAction::Session`, own Resume sheets by active scope, load unloaded local worksets on demand in
`Archive::bring_back` (with `resume_recreate` on `Refusal::Recreate`), and unify resume completion in
`provision::finish_resume`. Notify when `recover` fires out of scope, run board transitions via `kernel::spawn`, and
attach remote external docs to `chat::open::opening_chat`.
Why: GPUI keeps the window across spawns and defers, so only scope, mission, and board change underneath an act.
Rejected: a shared `Spot` wrapper across features; silently dropping late failures or yanking navigation back.

Held by: `notices::run_action`, `drafts::say_kept`, `forge::request::created`, `plugins::attach_ext_doc_hit`,
`chat::attach_external_doc`, `jira::board::actions::run_board_transition`, `files::tree::private::NewPrivate`,
`provision::{recover, finish_resume}`, `archive::bulk::bring_back`, `mission::tasks::edit`.
Watched by: `a_notice_opens_in_the_workspace_where_its_work_began`,
`an_attached_doc_stays_in_its_mission_and_keeps_focus`, `a_board_move_handles_closing_the_view_and_switching_boards`,
`allowing_agents_from_a_stuck_task_starts_only_that_mission_s_task`,
`failed_worktree_recovery_in_another_workspace_tells_instead_of_popping_over_it`,
`bringing_back_another_workspace_s_mission_tells_and_opens_it`,
`bringing_back_an_unloaded_workspace_mission_recreates_and_tells`.
To look at: `opening_chat` returns `None` if a remote chat takes over 12s to mirror; deleted local workspaces still
rely on `show_in_scope` doing nothing; an unloaded remote mission hitting `Refusal::Recreate` shows generic recreate
copy until its member listing arrives.

## A remote window keeps its slot's local workspace

Opening or restarting a window on another machine lost its local workspace, so live local terminals beside remote
workspaces showed "The shell of this tab has ended." and new local terminals opened in the wrong folder.

Decided: in `workspace::windows::add`, set `window.local` from that slot's `workspace.current` when untaken (falling
back to Settings). In `Workspace::open_scope`, promote a pending `to` into empty `local`; have `prepare` relist when
`local` is empty or unloaded; prefer untaken workspaces in `sync::pick`; keep `closing_unseen` lenient for empty
legacy shell workspaces.
Why: `workspace.current` already stores only the slot's local workspace, avoiding any new persisted key or migration.
Rejected: storing local workspace ids inside `HostedPty`/`Doc::Terminal`; making `Workspace::has` claim `local`.

Held by: `workspace::windows::{add, prepare}`, `Workspace::open_scope`, `workspace::sync::pick`, `closing_unseen`.
Watched by: `a_local_terminal_in_a_remote_window_keeps_its_workspace`,
`a_window_opening_on_another_machine_keeps_its_own_local_workspace`.
To look at: before Settings finishes loading, `add` trusts `workspace.current` until the first rescan validates it.

## A waiting plugin run tracks its mark and environment

After filling missing values for a file-plugin request, a delayed read kept only a line number and used whatever
environment was selected later, firing the wrong request or targeting the wrong environment.

Decided: store `Option<MarkId>` in `Fill` and `Option<(MarkId, Option<String>)>` in `PluginFile::then`. Clear `then`
in `text_changed` and `pick_env`. In `show_read`, run only when the environment matches and `MarkId::line` finds the
mark; in `Fill::still_lacks`, resolve via `MarkId::line` and keep `Fill` open if missing.
Rejected: adding a new running-card waiting/cancel UI while waiting for a busy plugin read.

Held by: `PluginFile::{show_read, text_changed, pick_env}`, `Fill::still_lacks`.
Watched by: `a_waiting_run_does_not_fire_after_env_or_text_changes_or_line_shift`.
To look at: if a future plugin lets `Keep` edit the open plugin file itself, `text_changed` will clear `then`.

## Terminal CLI requests follow their tab's workspace and mission

`q` and `env run` in a second window's terminal targeted the frontmost window's workspace, `sessions` queries leaked
other workspaces' sessions, and `msg` could not find mission conductors running in scratch dirs or take unquoted
multi-word messages.

Decided: route `Ask::Q` via `Ptys::tab_context` and public `host::query_in` (filtering `session_snaps` by scope), open
`Ask::Env` sheets in the tab's workspace window, expose `Ptys::tab_place` so `inbox::shell_senders` also matches
active senders whose `workset` equals the tab's non-`MAIN` mission, and join `text @ ..` after `--` in `detached-cli`.
Rejected: changing `owner::attach`'s closure signature; matching `MAIN` shells by workset (would cross repositories).

Held by: `owner::{query_tab, ask}`, `host::{query_in, session_snaps}`, `Ptys::tab_place`, `inbox::shell_senders`.
Watched by: `cli_q_and_env_target_the_calling_terminals_workspace`,
`query_in_does_not_leak_sessions_from_another_workspace`, `msg_accepts_unquoted_multi_word_messages`,
`shell_peers_and_send_find_a_mission_conductor_from_its_terminal_tab`.
To look at: local terminals in a remote window whose local workspace has no window fall back to `main_window`;
headless `env run` still returns "No window to ask in.".

## A newly created remote workspace connects before follow-up edits

On a fresh remote machine with no workspace yet, adding a folder with excluded repos, cloning, or adding from a loose
file kept the empty-workspace scope so exclusions failed and the window stayed empty.

Decided: `repos::ready_workspace` opens a `Remote` for the created id, awaits `LinkState::Online`, updates `Hosts`,
and returns its live `Scope` before follow-up edits or `select_workspace`. Host `subscribe` waits for `Settings` to
reach `core.revision()`, and `calls::repos::edit_workspace` lists under the created id.
Rejected: `Scope::for_workspace` alone (drops the connection gate; host rejects writes outside a subscription).

Held by: `repos::ready_workspace`, `repos::list::add`, `files::loose`, `remote::host::subscribe`.
Watched by: `first_repositories_on_a_fresh_machine_keep_their_workspace`.
To look at: if a follow-up `ExcludeRepo` fails after `AddFolder`, the workspace exists while Add stays open with error.

## Late chats and gone-folder tabs stay in their own window and mission

A chat from a closed window hijacked another; a gone chat popped into a mission switched to meanwhile; repeated "Go on
in a new mission" clicks dropped silently; and `PastChat` tabs mounted with the active workspace, not their own scope.
Decided: store `Option<WindowId>` in `chat::open::At`, require matching window/scope/mission before showing or adding
in `open_task`/`come_local`/`come`, notify `"A mission is being made"` on `CreatingMission`, pass `(ScopeId, String)`
to `open_gone_in_archive` (`show_scoped`), guard deferred/async callers on `(scope, session)` and `pages_in_front`,
and pass the tab's `ScopeId` via `DocKind::view_in` to `PastChats`.
Rejected: changing `DocKind::view` across all kinds (`view_in` default leaves unrelated kinds untouched).
Held by: `chat::open::{go_on, come, come_local, open_task, open_gone_in_archive}`, `SessionChat::open_gone`,
`DocKind::view_in`, `PastChats::view_in`.
Watched by: `closing_a_window_while_a_chat_opens_does_not_hijack_another_window`,
`going_on_in_a_new_mission_twice_tells_instead_of_dropping`,
`gone_folder_chat_does_not_open_in_another_mission_switched_to_meanwhile`.
To look at: a `PastChat` tab whose workspace is no longer reachable falls back to the active workspace scope on mount.

## Out-of-chat prompts target their repository and report drops

Commit/Push on a Home repository sent prompts into another repo's chat; `tell` and `Fix it` dropped prompts silently
while switching workspaces or leaving a mission during log fetch.
Decided: `sessions::tell::tell_repo` picks a `MAIN` chat with `all_repos` or matching repo path (else `chat::ask` /
`open_there`); `tell` and `acts::fix` post a notice whenever nothing was sent.
Rejected: always starting a fresh chat on Commit/Push (would ignore an open `All repositories` or same-repo chat).
Held by: `sessions::tell::{tell, tell_repo}`, `mission::checkouts::go`, `mission::acts::fix`.
Watched by: `commit_from_home_targets_that_repository_not_another_repo_s_chat`,
`fix_it_and_tell_notify_when_left_behind_or_switching`.
To look at: `tell_repo` checks mounted chats in memory and starts a fresh repo chat if a saved tab is not mounted yet.

## Small ones

- Notice mouse-down calls `window.prevent_default()` (`a_click_on_the_words_of_a_notice_leaves_the_keyboard_alone`).
- `Palette::attach_doc` restores focus before closing (`an_attached_doc_stays_in_its_mission_and_keeps_focus`).
- `nav::travel` steps repo file history on `pages::REPOSITORY` (`back_and_forward_walk_files_on_a_repository_page`).
- Local actions from a remote window keep local scope
  (`machines_actions_for_this_computer_act_locally_from_a_remote_window`).
- `open_usage_mission` routes via `Archive::find`
  (`a_mission_of_another_workspace_opens_from_usage_with_its_chats_and_note`).
- `chat::tabs::{repo_label, place_in, named, title_with_topic_in}`, `waiting::checkout_name`, and `ask::card::asker`
  use the chat or entry's own `ScopeId` (`local_chat_names_survive_when_active_window_is_on_another_machine`).
- `dock::{open_beside, open_history, open_archived}` and `panes::{split, open_companion}` call `place::uncover`
  (not `panes::select`, so restores stay quiet; `opening_in_a_hidden_panel_brings_it_into_sight`).
