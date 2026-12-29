# Remote acts, chat lifecycles, hooks and settings

2026-12-29

## Close remote chat tabs before ending, reuse blank ones on the client, keep Undo's mission

Ending a fresh remote chat reopened it at once. Pressing New chat there made extra empty tabs. Clicking Undo after
archiving a remote or closed chat opened tab 0 instead of the archived conversation.

- `SessionChat::end` closes a remote tab with `dock::close_chat_there` before `scope.end_chat`, and re-shows it on
  error. Leaving the tab open until the mirror drops lets `Late` ask the host to open the chat again.
- `open_there_as` reuses an untouched chat via `empty_there` on the client, where drafts and unsent box text live.
- `ConversationHistory` keeps `owner` apart from `tab` so Undo returns to the chat's mission, and `ended::bring_back`
  tells the person when the host cannot be reached.
- Rule: `SessionChat::end`, `empty_there`, `SessionChat::history`, `ended::bring_back`.
- Tests: `person::chats::an_empty_chat_is_there_once_and_can_be_ended`, `an_archived_chat_comes_back_beside_another`,
  `a_chat_is_found_put_away_and_deleted`.

Rejected: closing remote tabs after `end_chat` (loses the race with mirror removal); deduplicating blank chats in host
`calls::chat::open::show` (the host does not see client drafts).

To look at: `SessionChat::history` still sets `tab` to `None` on remote scopes, so archiving from the History menu
skips `ChatView::leave` and `close_chat`. `ended::bring_back` still falls back to tab 0 when `owner` is `None`. Two
quick clicks on New chat over a slow link can still open two blank tabs before the first projects.

## A remote chat whose folder is gone opens read-only

On another machine, a chat whose folder was deleted vanished on restart, and resuming it failed with a stale Archive
error instead of opening read-only.

- `OpenChat::Tab` adds an optional `gone` flag (default false). When true and the folder is gone, `tab` archives the
  chat and replies `Reply::ChatGone(Earlier)`; older peers still get `Reply::Written`.
- `Late::ask` and `open_task` open `Doc::PastChat` via `open_gone_in_archive`; stale Archive wording now says History.
- Rule: `calls::chat::open::tab`, `Late::ask`, `open_task`.
- Test: `person::chats::a_chat_whose_folder_is_gone_is_still_read`.

Rejected: changing `Reply::Written` for all callers (breaks 0.11.3 clients); querying history after every ended tab
(extra round trip and races with indexing).

To look at: `calls::chat::open::tab` checks `past.archived` before `is_gone`, so if host startup already archived a
gone-folder chat before `OpenChat::Tab` arrives, the host still replies `Reply::Written` and the tab closes silently.

## The host updates untouched chats; a staged next agent governs the box

An untouched remote chat ignored default agent or model changes in Settings and lacked `/` suggestions before turn one.
Switching the next-turn agent kept the old agent's commands, image limit and saved defaults. Concurrent remote
model-price edits could freeze the Pricing table.

- `kernel::chat::settings::init` watches host `Settings` and refreshes all untouched local chats without a local view.
- `Chat::commands`, `Chat::takes_no_images` and `Chat::as_defaults` follow `self.agent()`, ignore the outgoing session
  when `next` is staged, and fall back to synced `Settings::in_scope` on mirrors.
- `usage/settings.rs` clears pending `Pricing` on the next settings snapshot once a write finishes or fails.
- Rule: `kernel::chat::settings::init`, `Chat::commands`, `Chat::takes_no_images`, `usage::settings::Page::edit`.
- Tests: `person::composer::an_empty_chat_follows_what_new_missions_start_with`,
  `person::usage::a_price_set_elsewhere_shows_beside_ones_own`,
  `kernel::chat::tests::the_agent_picked_for_the_next_turn_sets_what_one_can_do`.

Rejected: pushing defaults from client views (misses headless hosts and races across windows); per-model pending price
maps (more state for a short write window).

To look at: `ChatView::subscriptions` subscribes to remote `Settings` only if its entity exists at view open. Holding
one whole `Pricing` map in `usage/settings.rs` still briefly hides a concurrent remote edit until the local write lands.

## Plugin hooks run on mission and agent writes, and agent MR writes check the project

Hooks missed mission-published MRs, agent MR opens and merges, and agent issue transitions; unsourced UI transitions
sent a null `accountId`; agent finish dropped its summary. Changing a repo's MR remote during approval hit the wrong MR.

- Mission publish (`workset::acceptance::after_row`), agent forge (`kernel::forge::act`), agent tracker
  (`kernel::jira::act`) and `finish_session` fire hooks before invalidation. `hooks::mr_opened` deduplicates via
  `opened_mrs` alongside `seen_mrs` for merges. `calls::jira::edit` resolves `TrackerSource` before `account_id`.
- Agent MR actions share `Prepared::Mr { project, .. }` and run via `detached_core::api::mr_action_on` to verify the
  captured project.
- Rule: `hooks::mr_opened`, `hooks::mr_merged`, `hooks::issue_transitioned`, `kernel::forge::run_prepared`.
- Tests: `person::plugins::what_an_agent_does_runs_the_hooks_of_a_plugin`,
  `kernel::forge::tests::open_mr_rechecks_branch_and_push_state_and_allows_fork_same_branch`.

Rejected: building one new facade across UI, mission acceptance and agent approvals (wide refactor across lifecycles).

To look at: hook calls still sit at each execution path rather than one shared entry point, so a new caller can miss
one; unsourced UI transitions have no dedicated hook test yet. Forwarding host plugin notices and log entries to remote
clients (`remote/projection.rs`) was left out as a separate change.

## Remote workers share one mirrored session and trimmed inbox state

On another machine, the Agents panel hid watches, Team messages showed 8-character IDs instead of worker names, and a
waiting worker's ask card in the lead's chat showed a raw folder name while its session mirrored twice.

- `inbox::capture` projects scope-filtered `watches`, trimmed `dispatches` (no volatile activity or baseline), and
  `councils` (only `askers` in scope); `View::patch` diffs them. `chat::tabs::name_of` reads `inbox::workers` and
  mirrored dispatches. `waiting::project` reuses `inbox::workers` sessions instead of duplicating mirror entities.
- Rule: `inbox::capture`, `inbox::mirror::View::patch`, `waiting::project`, `chat::tabs::name_of`.
- Tests: `person::panel::a_message_to_a_worker_names_the_worker`, `agents_say_what_they_use_and_one_is_stopped`,
  `person::asks::a_worker_that_asks_is_named_by_its_brief`.

Rejected: dropping worker sessions from `waiting::capture` (0.11.3 clients expect them there); mirroring full council
and dispatch fields that no remote screen reads.

To look at: keeping `waiting::capture` unchanged for 0.11.3 means a waiting worker's transcript still crosses the wire
twice until 0.11.3 support is removed.

## A remote window picks a local workspace at start

A window opened straight onto another machine kept an empty `local_id`, so Machines claimed this computer had nothing
on it and local pairing invites carried an empty workspace.

- `workspace::windows::add` seeds `window.local` from the saved last or first free local workspace, and `prepare`
  relists whenever `w.local` is empty or unloaded. Rule: `kernel::workspace::windows::add` and `prepare`.
- Test: `person::windows::a_window_opened_on_another_machine_still_knows_this_computer`.

Rejected: falling back to `Workspace::home` in Machines, invites, owner and places (leaves `window.local` broken).

## Remote docs run on the host behind a level-2 call

Opening Docs for a remote repository read the local disk under an unscoped cache key.

- Added `Call::Docs { repo }` (level 2) and `Reply::Docs(Docs)`. `kernel::docs::get` takes `Scope` with a scoped view
  resource invalidated by `On::status_changed` and `On::Head`; `DocsApp::follow` passes `workspace.scope()`.
- Rule: `kernel::docs::get`, `Call::Docs`. Test: `person::knowledge::docs_of_another_machine_are_checked_there`.

Rejected: reading docs via generic file-read calls (duplicates doc discovery rules across machines).

## Small ones

- Broken remote repo Try again calls `invalidate::status_in` (`Repository::repair`; `person::repos`).
- Mission panel Stop/Start use `processes::control` with mission `Scope` (`mission/group.rs::service`).
- Remote process port button/menu call `util::open_link_of`; delete uses `name_of_in` (`processes/rows.rs::reach`).
- Over-100 KB remote local file reports size via `TEXT_MAX` (`composer.rs::read`; `person::composer`).
- Remote plugin catalog checks `Scope::app_version` (`plugins/settings/catalog.rs`, `installed.rs`).
- Past chat titles use scope-aware `chat::label_in` without local `core` (`chat/tabs.rs::label_in`).
- UI and agent tracker transitions share `JiraTransition::leads_to` and `TrackerSource::target_of`.
- Remote repo menu keeps Open in Terminal via `dock::terminal_below_in` (`repos/list/menus.rs::places`).
- Home Working now reads projected `Session::turn_began_ms` (`today/work.rs::turn_elapsed`).

To look at: `Sources::refresh` (`workspace/sync.rs`) still drops remote `Err(_)`, so Try again applies recovery but not
a new git error. `short_text_paths` still strips local `home_dir` from remote transcripts. `processes/rows.rs::allow`
still reads the active workspace instead of `self.scope`. Non-image files >100 KB report size without checking text.
