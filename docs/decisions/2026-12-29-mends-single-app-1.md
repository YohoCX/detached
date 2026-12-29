# Terminal input, search, history filters and mission base picker

2026-12-29

## Terminal keys off macOS and Windows AltGr

On Linux and Windows, Alt with space or shifted keys sent literal key names or dropped Shift, and Windows AltGr
chords (`Ctrl+Alt`) were eaten as control bytes or dropped.

- Off macOS, Alt encodes `key_char` when printable, else a single-character key name, and `Alt+Space` sends ESC plus
  space. macOS Option keeps its own rule.
- On Windows, `Ctrl+Alt` with printable non-control `key_char` emits `key_char` directly in legacy and Kitty modes.
- Rejected: sending raw `k.key` (injects words like `space` and drops Shift); changing macOS Option (breaks Option
  character composition).
- Rule: `windows_altgr` and `alt_text` in `crates/app/src/terminal/keys.rs`.
- Test: `terminal::keys::tests`.

To look at: Windows AltGr relies on the toolkit delivering `Ctrl+Alt` with printable `key_char`; this is covered by
synthetic unit tests rather than a live non-US Windows keyboard, and any real Windows `Ctrl+Alt` chord that carries
printable `key_char` will emit text instead of a control sequence.

## Tell when held terminal keys are not sent

While connecting to a hosted terminal, the overlay promised typed keys wait for the shell, then dropped them silently
when another window held control.

- Keep buffering keys while connecting, and if the host reports `leader == false` with non-empty held bytes, discard
  them and notify once with `Not sent: another window controls this terminal` via `kernel::activity::say`.
- Rejected: auto-requesting control on buffered input (steals a live terminal from another viewer); dropping the
  buffer on attach (breaks typing while reconnecting when this window leads).
- Rule: `apply_state` in `crates/app/src/terminal/session/host.rs`.
- Test: `terminals::what_is_typed_while_connecting_to_a_controlled_terminal_is_not_dropped_silently`.

To look at: clicking Home's `Terminal` button when the terminal strip was saved open enters the session without
focusing the terminal (`crates/app/src/today/repositories.rs`), so keys only buffer after focusing the tab; left
untouched here.

## Search Everywhere loads merge requests and keeps forge signs

Search Everywhere found merge requests only after another page had fetched them, bypassed `show_mr`, and GitHub pull
requests displayed GitLab's `!` sign in search, peek sheets, loading tabs, Council tabs and fetch progress.

- Hold `kernel::forge::mrs(.., Open)` Interests only while Search Everywhere is open, showing `Loading…` or per-repo
  errors in the group, and open picked MRs through `dock::show_mr` registered by `forge`.
- Format `!N` and `#N` in one place (`kernel::forge::{format_number, number, number_in}`) for search, forge, Council
  and fetch operations.
- Rejected: keeping MR Interests alive when the palette is closed (polls forges in the background); importing `forge`
  from `search` or `council` (breaks module layering).
- Rule: `Palette::watch_mrs` and `Palette::merge_requests` in `crates/app/src/search/palette/live.rs`,
  `kernel::forge::number_in` in `crates/kernel/src/forge.rs`, and `dock::show_mr` in `crates/app/src/dock/hooks.rs`.
- Test: `requests::search_everywhere_loads_merge_requests_and_keeps_github_sign` and `forge::mr::tests`.

To look at: before a repository's MRs or detail are loaded, `number_in` defaults to `#` in UI views, so a cold GitLab
tab briefly shows `#N` until data arrives. Search Everywhere fetches open MRs of the current mission's repositories
only, not closed ones or other missions' repositories.

## Search saved chat words on the host

Searching chats by words said in them only matched chats opened in the current run and missed saved chats after a
restart.

- Add `ChatQuery::Search` on the host to scan saved transcripts off the UI thread, triggered 200 ms after typing
  stops.
- On an older 0.11.3 host that returns `OLDER`, fall back to scanning live in-memory chat feeds as before.
- Rejected: reading transcripts on the UI thread or scanning live feeds every frame on current hosts; building a
  persistent full-text index now.
- Rule: `search_words` in `crates/kernel/src/session/chat_history.rs` and `Palette::search_chats` in
  `crates/app/src/search/palette/live.rs`.
- Test: `search::a_chat_is_found_by_its_words_after_a_restart` and `session::chat_history::tests`.

To look at: `search_words` reads transcripts on disk per debounced query, which may grow slow in workspaces with many
large transcripts. `Palette::search_chats` collects workspace folders directly instead of calling
`chat::history_places` to stay within module layering caps, so changes to where chat history lives need to stay in
sync.

## Base picker shows local branches beside remote ones

The mission base picker hid any local branch whose name also existed on a remote, and hid a manually entered base ref
when reopened.

- List all local branches under `Here` and remote branches under `Remote` by full `refs/remotes/...` ref name so
  local and remote branches stay distinct and tags are not confused with remote branches.
- Always surface an active `Chosen::Branch` in `BranchPick::lines` even when it is not in the fetched branch list.
- Rejected: dropping local branches that match remote names (blocks starting from unpushed local commits); storing
  short remote names (collides with local branches and tags).
- Rule: `groups` in `crates/app/src/sessions/base_pick.rs` and `BranchPick::lines` in
  `crates/app/src/repos/branches/pick.rs`.
- Test: `home::base_picker_lists_local_branches_beside_remote_and_keeps_manual_pick`.

To look at: remote bases picked now store `refs/remotes/...` and display shortened via `base_pick::short`, while
previously saved short branch names keep their existing resolution.

## Repository checks show state, logs and Fix it

Failed repository checks had no log or Fix it, running checks stayed stale with active buttons, dirty worktrees hid
button and reason, and Fix it sent only page 0 of >4 MB CI logs with raw ANSI and no double-click guard.

- Keep `gate_log` on `acceptance::Row`, read via `Call::GateLog` (`gate::owner_log`) in `JobLog`, track `Run.checking`,
  show the dirty-worktree reason, and surface `At::CheckFailed` with `Fix it`.
- `acts::fix` pages CI and gate logs with `push_output_tail`, strips ANSI (`core::ansi::strip`), surfaces fetch errors
  without sending empty prompts, and disables `Fix it` while busy. Rejected changing `gate::Status::Failed` (compat).
- Rule & test: `gate::status_with_log`, `acts::fix`, `checks::own_check`; `panel::a_repository_check_*`,
  `panel::fix_it_*`.

To look at: `crates/kernel/src/hooks/forge.rs` still reads only page 0 of failed job logs for hooks; left untouched.

## Last turn picks the latest chat once

Last turn scanned chats in tab order per repository, mixed chats across repos, and fell back to older turns.

- Pick the mission chat whose last turn began last (tie-breaking to the shown chat), stop at no-op, attachment-only and
  woken turns, then filter per repo or say `The last turn changed no files.`. Rejected per-repo scans and fallback.
- Rule & test: `last_turn`, `files` in `changes/turn.rs`; `work::last_turn_follows_the_latest_chat_and_empty_turns`.

## Packaged Linux updates report install on handoff

Upgrading a `.deb` or `.rpm` left the running app saying the release is out with no restart path.

- Carry `version` in `DisplayEnv` on `Ask::Show`, record newer packages in `Update::note_installed`, show `is installed`
  with `Restart` / `Restart now`, and relaunch `/usr/bin/detached` in `Install::start_again`. Rejected inode polling.
- Rule & test: `Update::note_installed` (`kernel/src/update.rs`), `owner::show`; `updates::a_renewed_package_*`.

To look at: `Detached X is out. The package manager updates it.` stays unchanged because existing unit and UI tests
assert it verbatim; change both together if the owner wants manual download wording instead.

## Small ones

- Search Everywhere settings-by-content: keep Settings pages matching `settings::holds` whenever that page is not
  already in title hits, rather than only when all title hits are empty (`Palette::everywhere`,
  `search::search_everywhere_finds_a_setting_when_another_page_title_matches`).
- History filters: key `Filter::machine` by `kernel::calls::Machine` ID instead of display name so same-named hosts
  stay distinct and renames stay selected, and prune gone repo or machine filters in `Archive::sync`
  (`crates/app/src/sessions/archive/missions.rs`,
  `past::history_clears_gone_filters_and_tells_same_named_machines_apart`).
- Finish every mission: handle 0 archived missions in `done_words` and omit `MAIN` from `Job::Tabs`
  (`finish.rs`, `finish/plan.rs`; `finish::finish_every_mission_with_none_keeps_main_tabs_and_says_so`).
- Stuck tasks: add `Try again` (keeping the worktree) and `Leave it for later` on stuck and workerless `Now` tasks
  (`sessions/mission/tasks.rs`; `tasks::a_stuck_task_can_be_retried_or_left_for_later`).
- Agents Messages: stamp `Message.at`, pick newest 8 (or 2 per inbox if undated), pass tasks to `display_name`, strip
  `Your task` in `chat::name_of` (`team/messages.rs`, `chat/tabs.rs`; `panel::agents_messages_keep_the_leads_inbox_*`).
