# Wait until state is known before acting or showing empty copy

2026-12-29

## Empty copy only when a load succeeded

When a load failed with no cached value, Council task, Installed plugins, and Ports showed contradictory empty copy
beneath the error banner. At startup with a plugin theme chosen, an unread plugin list was treated as empty and posted
a red error notice that stayed after the theme loaded.

- Empty states now render only on `Known::Is`; `Known::Failed` leaves the error banner alone with a `Try again` button.
- `appearance::reload` reads `active.plugins.known(cx)` and keeps a missing theme pending while `Known::Reading`,
  storing `plugins_reading` in `Seen` so the reload after plugins finish is not skipped. Loading a theme dismisses any
  prior theme error notice.
- Rejected: checking `loading()` alone (which collapses failed loads into empty states) or hiding the error banner.
- Held by: `TaskView::render`, `Page::installed`, `Ports::list`, `appearance::reload`, and `appearance::take`.
- Watched by: `notices::a_failed_load_shows_no_empty_state_beneath_its_error` and
  `appearance::tests::plugin_theme_waits_for_plugins_and_dismisses_notice_when_loaded`.

## Keep the chosen theme's path across restarts

After a restart, a broken user theme file whose filename stem did not match its JSON `name` was reported as missing
instead of naming the file and its parse fault.

- Persist the loaded theme's file path under `theme.path` in `ui.json` (absent in older data, so backward compatible)
  and pass it as `last` to `files::find` on startup; clear `active.path` when switching to another theme name.
- Rejected: reporting every broken file in `themes/` when `last` is `None`, which contradicts the existing `files::find`
  test expecting unrelated broken files to stay ignored without a previous path.
- Held by: `appearance::init`, `appearance::take`, and `appearance::choose`.
- Watched by: `looks::a_broken_own_theme_tells_its_fault_after_a_restart` and
  `appearance::files::tests::a_theme_that_cannot_be_had_says_why`.
- To look at: if someone writes a broken theme file and edits `ui.json` by hand without loading it once, `theme.path` is
  not set and `files::find` still only matches by filename stem.

## Show bound forwards while a machine is offline

When a remote host disconnected, Ports returned early with only the offline note, hiding active local forwards while
keyboard shortcuts still acted on hidden entries.

- `Ports::lines` is the single list for rendering and keys: while `away(cx)` is `Some`, it includes only bound forwards
  and omits cached remote ports. `Ports::list` draws them under the offline note (keeping the note alone when none are
  bound) and disables local-port editing while offline.
- Rejected: keeping forwards hidden and blocking keys while offline, which leaves bound local listeners uninspectable
  and unstoppable until reconnect.
- Held by: `Ports::lines` and `Ports::list`.
- Watched by: `ports::forwarded_ports_stay_visible_and_stoppable_while_a_machine_is_away` and
  `ports::a_program_of_a_machine_is_opened_through_a_port_here`.

## Startup actions wait for settings and the chat index

Startup task recovery raced with settings loading and could launch workers against default limits or broken settings.
Mission deletion read an unread in-memory chat index, orphaning transcripts on disk, and failed permanently if an owned
transcript file was already missing.

- Add `Settings::when_ready` (shared by `remote::host::subscribe` and `session::plan::recover`) and skip auto-starting
  saved tasks when `work::settings_broken` holds (corrupt file or invalid adapters/council block), keeping saved tasks
  intact in their list.
- In `delete_sessions`, await `chat::when_indexed` before `chat::owned_by`, and let `when_indexed` resolve after an
  index error instead of hanging forever. Treat a missing transcript file as already deleted while preserving real
  removal or directory-read errors.
- Rejected: bypassing `Index` to re-read disk directly inside `delete_sessions`, or letting missing files block mission
  deletion permanently.
- Held by: `Settings::when_ready`, `work::settings_broken`, `session::plan::recover`, `chat::when_indexed`,
  `delete_sessions`, and the transcript delete helpers.
- Watched by: `session::plan::tests::recover_waits_for_settings_and_skips_broken_settings`,
  `calls::worksets::tests::deleting_a_mission_waits_for_the_chat_index_and_handles_missing_transcripts`, and
  `delete_removes_the_transcript_and_its_folder_and_never_follows_a_path`.
- To look at: `delete_removes_the_transcript_and_its_folder_and_never_follows_a_path` previously asserted that deleting
  an already-removed transcript returns `Err`; that line now asserts `Ok(())` so missing transcripts count as deleted.

## Small ones

- Refuse closing a mission's sole chat tab in `DocTab::closable` via `dock::chats::only_chat` (leaving second chats and
  main-session chats closable), and show `New chat` in `shell/mission.rs` once the chat index is read and the mission
  has none; watched by `chats::a_mission_s_only_chat_does_not_close_with_the_tab_key`.
