# Actions stay in the place where they began

2026-12-29

## Acts keep their scope, mission, and board across awaits and notices

Switching workspace, mission, tracker, or board while a request or save was running, or before clicking Open on a
notice, caused the follow-up to act on the newly visible place, pop a transition menu over another board, or drop moves
and error notices silently when the page view closed.

Decided: capture `scope`, `session` (and `board_id` on a board) before any await or notice creation, pass them as
plain arguments, and verify them after every await. Route notice opens through `Workspace::show_in_scope` after
checking `chat::route` so unreachable remote scopes report an error, and delete unused `ToastAction::Session`. Run
board transitions and their error notices via `kernel::spawn` so they outlive `JiraView`, and attach remote external
docs to the exact chat returned by `chat::open::opening_chat` rather than `session_primary`.

Why: GPUI keeps the window across spawns and defers, so only scope, mission, and board can change underneath an act.
Explicit arguments match the existing `Scope`-passing pattern without adding wrapper state.

Rejected: a shared `Spot` struct across features (too heavy for what varies); silently ignoring late failures or yanking
navigation back when a person has already moved on.

Held by: `notices::run_action`, `drafts::say_kept`, `forge::request::created`, `plugins::attach_ext_doc_hit`,
`chat::attach_external_doc`, `jira::board::actions::run_board_transition`, and `files::tree::private::NewPrivate`.
Watched by: `a_notice_opens_in_the_workspace_where_its_work_began`,
`an_attached_doc_stays_in_its_mission_and_keeps_focus`, and
`a_board_move_handles_closing_the_view_and_switching_boards`.

To look at: `chat::open::opening_chat` returns `None` if a remote chat takes over 12s to mirror, so attaching from
Search into a slow cold remote mission stops after the "opens here once it comes" notice instead of attaching late.
Also `notices::run_action` reports unreachable remote scopes via `chat::route`, while a deleted local workspace still
relies on `show_in_scope` doing nothing.

## A remote window keeps its slot's local workspace

Opening or restarting a window on another machine lost its local workspace (leaving it empty or taking another window's
active workspace), so live local terminals opened beside remote workspaces showed "The shell of this tab has ended." and
new local terminals opened in the wrong folder.

Decided: when `workspace::windows::add` opens a remote scope, set `window.local` from that slot's `workspace.current`
entry when not taken (falling back to a free workspace in Settings). In `Workspace::open_scope`, promote a pending `to`
into `local` when `local` is empty before clearing `to`. Have `prepare` relist when `local` is empty or unloaded, make
`sync::pick` prefer untaken workspaces for remote windows, and keep `TerminalDocs::closing_unseen` lenient for legacy
shells whose stored workspace is empty.

Why: `workspace.current` already stores only the slot's local workspace (remote scopes live in `workspace.away`), so
reusing it needs no new persisted key or migration and old `ui.json` files fall back to Settings.

Rejected: storing the local workspace id inside every `HostedPty` or `Doc::Terminal` record (changes persisted tab state
and leaves new local shell folders wrong); making `Workspace::has` claim `local` while showing a remote scope (would
prevent another window from switching to that local workspace).

Held by: `workspace::windows::add`, `workspace::windows::prepare`, `Workspace::open_scope`, `workspace::sync::pick`, and
`TerminalDocs::closing_unseen`.
Watched by: `a_local_terminal_in_a_remote_window_keeps_its_workspace` and
`a_window_opening_on_another_machine_keeps_its_own_local_workspace`.

To look at: during startup before Settings finishes loading (`!Settings::ready`), `add` trusts `workspace.current` until
the first rescan validates it; if that workspace was deleted offline, `sync::pick` replaces it on the first rescan.

## A waiting plugin run tracks its mark and environment

After filling missing values for a file-plugin request, a delayed read kept only a bare line number and used whatever
environment was selected later, so editing the file or changing environments could fire the wrong request or send it to
the wrong environment.

Decided: store `Option<MarkId>` in `Fill` and `Option<(MarkId, Option<String>)>` in `PluginFile::then`. Clear `then` in
`text_changed` and `pick_env`. In `show_read`, run only when the selected environment matches and `MarkId::line` finds
the mark; in `Fill::still_lacks`, resolve the mark via `MarkId::line` and keep `Fill` open if it vanished. Picking an
environment inside an open `Fill` (`FillEvent::Pick`) keeps working because `Fill` holds its own `MarkId`.

Why: `MarkId` already tracks marks by title and occurrence across line edits, and dropping stale pending runs prevents
surprising sends after the user moves on.

Rejected: adding a new running-card waiting state and cancel button while waiting for a busy plugin read (unnecessary UI
complexity once stale pending runs are dropped).

Held by: `PluginFile::show_read`, `PluginFile::text_changed`, `PluginFile::pick_env`, and `Fill::still_lacks`.
Watched by: `a_waiting_run_does_not_fire_after_env_or_text_changes_or_line_shift`.

To look at: if a future plugin lets `Keep` edit the open plugin file itself rather than `http-client.env.json` or the
secrets store, the resulting `text_changed` event would clear `then` before the follow-up read finishes.

## Terminal CLI requests follow their tab's workspace

Running `q` or `env run` inside a second window's terminal queried the frontmost window's workspace (or an empty local
workspace), opened the confirmation sheet in the frontmost window, and `sessions` queries exposed live sessions from
other workspaces.

Decided: make `host::query_in` public and filter `host::session_snaps` by `scope`. In `owner::setup`, route tab-scoped
`Ask::Q` through `Ptys::tab_context` and `host::query_in` (falling back to the frontmost window when no tab is present),
and open `Ask::Env` confirmation sheets in the window showing the tab's workspace.

Why: `Ptys::tab_context` already records every terminal tab's workspace and working directory, and resolving it in
`owner` avoids signature churn across callers.

Rejected: changing `owner::attach`'s closure signature; changing host-wide `Recovery::Invite`, which is not tab-scoped.

Held by: `owner::query_tab`, `owner::ask`, `host::query_in`, and `host::session_snaps`.
Watched by: `cli_q_and_env_target_the_calling_terminals_workspace` and
`query_in_does_not_leak_sessions_from_another_workspace`.

To look at: if a local terminal was opened inside a remote window whose local workspace is not active in any window,
`Workspace::window_of` returns `None` and `owner::ask` falls back to `main_window`. Host-wide `Recovery::Invite` still
reads the frontmost window's local workspace.

## Small ones

- Left mouse-down on `kit::patterns::notice` calls `window.prevent_default()` so clicking notice words does not steal
  keyboard focus or pause auto-dismiss (`a_click_on_the_words_of_a_notice_leaves_the_keyboard_alone`).
- `Palette::attach_doc` restores `return_focus` through `Palette::restore_focus` before closing the palette
  (`an_attached_doc_stays_in_its_mission_and_keeps_focus`).
- `nav::travel` steps through `kernel::nav` file history on `pages::REPOSITORY`, filtered to file locations of the open
  repository, before falling back to `pages::step` (`back_and_forward_walk_files_on_a_repository_page`).
