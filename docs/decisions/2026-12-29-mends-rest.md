# Terminal links, working directories and background checks

2026-12-29

## Local terminal paths follow the rule of links in an answer

Clicking a local path with a line number in a terminal opened another program at line 1, or refused an
executable script in a repository, while the same click in a remote terminal opened a tab at that line.

Decided: a click, menu open, or hint on a link in a local terminal calls `files::open_local_link` with
the shown text and the terminal's folder. Web addresses and unsafe targets go through the link policy.
Repository files open in a tab at their line when the workspace is local, documents outside a repository
open in their default program, and all other files are shown in the file manager. An executable is never
started by a click.

Why: one rule covers both chat answers and local terminals, keeps line numbers, and opens scripts in the
editor instead of running or refusing them.

Rejected: routing local terminal paths through `files::open_file_in`, which would open loose tabs for
files outside repositories instead of matching answer links; keeping `util::open_link_as` for bare paths,
which drops `:line` and leaves the app.

Rule: `files::markdown::policy::open_local_link` and `terminal::links::open`.
Test: `a_file_path_in_a_shell_opens_at_its_line` in `crates/app/tests/person/shells.rs`.

To look at: a local terminal opened beside a remote workspace treats local paths as external (opened if a
document, else revealed) instead of opening a local tab in the remote workspace. Also, local paths now go
through `open_agent_link`'s percent-decoding, matching answer links.

## Terminal drawing reads the 2 s look; closing asks anew

Drawing terminal tab titles and the hidden-running indicator queried OS processes synchronously on the
screen thread when a shell had no prompt marks.

Decided: drawing (`Session::running`, `Session::running_command`, `Session::work`, `TerminalDocs::title`,
`TerminalDocs::running`) reads only shell marks and the state kept by the existing 2 s `Ptys::look` task
in `kernel::pty::shells`, with no second timer. Closing (`DocKind::running_now` via `Session::work_now`
and fresh `told`) still asks the local process table anew so a just-started command is not lost. `install`
also starts `watch` when restored broker shells are already present.

Why: keeps tab rendering off the OS process APIs without adding another timer or weakening close prompts.

Rejected: adding a second timer on `Session` (redundant with `Ptys::look`); relying on the kept state
when closing (would miss a command started within the last two seconds).

Rule: `Session::work` / `Session::work_now` in `crates/app/src/terminal/session.rs` and `TerminalDocs` in
`crates/app/src/terminal/mod.rs`.
Test: `drawing_reads_kept_work_while_closing_asks_the_system_anew` in `crates/app/src/terminal/mod.rs` and
`closing_a_tab_ends_its_conpty_session_and_its_child` in `crates/app/tests/terminal.rs`.

To look at: on plain shells without prompt marks (such as Windows PowerShell or `/bin/sh`), a tab's
title and hidden-running dot can now trail a newly started command by up to 2 s while closing still asks
immediately. The Windows test was updated to check `tab.close` immediately and wait for `Session::running`.

## Small ones

- `parse_osc7` in `crates/app/src/terminal/ghostty/pwd.rs` strips the URI's leading `/` before a Windows
  drive prefix (`detached_core::any_path::is_drive`) on every OS, so a Windows terminal viewed from Unix
  does not get `/C:/...`; watched by `a_drive_of_windows_stands_without_the_slash_of_the_uri`.
- To look at: the fish 3 OSC 7 script in `crates/app/src/terminal/shell/fish/vendor_conf.d/detached.fish`
  was left unchanged because fish's `string escape --style=url` is expected to leave `/` unescaped; verify
  on fish 3 if a report appears.
# Post-turn limits, command output cadence and Windows shims

2026-12-29

## Only the opening limits read disables Codex limits

A slow Codex rate-limit check after a turn stalled the next message for five seconds and, when it timed out or
failed, hid rate limits for the rest of the chat.

- `Request::Limits` now records whether the read is the opening probe (`opening: bool`) alongside the pending turn end.
- Only the opening read blocks queued prompts before inference and turns limits off on failure (`Update::Lacks`).
- A post-turn read blocks only until its two-second wait ends the turn. Once the turn has ended, a late reply updates
  limits with `before_turn: false`, a late failure or timeout drops that sample without blocking anything, and the next
  turn asks again.
- Rejected: giving up on limits after any late post-turn read (a temporary slowdown loses figures for the whole chat);
  or waiting out the full five-second timeout before ending the turn (slows every turn when the server is sluggish).
- Rule: `Live::tick`, `Live::dispatch` and `Live::answered` in `crates/core/src/codex/session.rs` and `frames.rs`.
- Test: `a_turn_ends_without_waiting_out_the_limits_read` in `crates/core/src/codex/tests.rs`.

## Running command output coalesces to one update per 50 ms beat

A command that prints many small chunks cloned and sent its whole accumulated output on every delta, making chats
sluggish over a remote link.

- One shared state machine, `OutputBeat` (`OUTPUT_BEAT = 50 ms`), governs both Codex and ACP.
- The first output piece of a running tool goes out at once so feedback starts immediately. Further deltas within the
  beat append in place and wait; one update sends when the beat elapses.
- When a command finishes, changes status, or the turn ends, any buffered tail is flushed immediately so the last state
  is always complete.
- Rejected: buffering the first piece too (adds visible lag to short commands); writing separate timers and rules in
  Codex and ACP (lets the two backends drift); or changing the wire protocol to delta-only updates (would break older
  clients).
- Rule: `OutputBeat` in `crates/core/src/backend/output_beat.rs`, used by `Live` in
  `crates/core/src/codex/session.rs` and `Demux` in `crates/acp/src/session.rs`.
- Tests: `OutputBeat` unit tests, `rapid_command_output_deltas_coalesce_and_complete_with_full_output` in
  `crates/core/src/codex/tests.rs`, and `acp_output_deltas_coalesce_per_beat_and_flush_on_completion_or_turn_end` in
  `crates/acp/src/tests.rs`.

To look at: `Demux::schedule_flush` spawns a short-lived timer thread only while buffered ACP deltas wait for a beat.
Verify under heavy concurrent ACP sessions that no thread outlives its adapter after drop.

## Windows PATH checks PATHEXT and resolves agent shims before launch

On Windows, agent CLIs and plugin tools installed via npm expose `.cmd` shims on `PATH`. Because `env::which` looked
only for `.exe`, Detached reported them as missing; yet launching a `.cmd` shim directly fails when arguments contain
line breaks (such as system prompt additions).

- On Windows, `env::which` tries `.exe` across every absolute `PATH` folder first so a native binary always wins, then
  tries the runnable `PATHEXT` endings (`.cmd`, `.bat`, `.com`) in `PATHEXT` order (ignoring non-runnable entries such
  as `.js` or `.vbs`).
- For auto-discovered `.cmd`/`.bat` agent shims, `resolve_shim` reads the shim text (finding an `.exe` or `node` with a
  `.js`/`.mjs`/`.cjs` script, falling back to `package.json` `bin` under sibling `node_modules`) and launches that
  program directly with the arguments, bypassing `cmd.exe`.
- If an auto-discovered shim cannot be resolved, Detached never executes it: `CliInfo` marks `unreadable_shim`
  (`#[serde(default)]` for wire compatibility), `Hindrance::NeedsPath` reports `Installed, enter its path`, Installed
  agents hides Install and Log in and asks for the program path in Details, and the chat banner offers Set up.
- An explicitly typed path in Settings still resolves readable shims, and falls back to running the given path directly
  so custom wrapper scripts keep working when arguments have no line breaks.
- Rejected: keeping agents `.exe`-only on Windows (leaves npm-installed agents unseen); spawning `.cmd` through
  `cmd.exe` (breaks on multiline arguments and risks shell metacharacter parsing).
- Rule: `which_windows` in `crates/core/src/env.rs`, `parse_cmd_shim` / `resolve_shim` in
  `crates/core/src/adapters/cli/shim.rs`, `resolve_cli` / `installed_command` in `crates/core/src/adapters/cli.rs`, and
  `Hindrance::NeedsPath` in `crates/kernel/src/agents/readiness.rs`.
- Tests: `which_tests` in `crates/core/src/env.rs`, `shim::tests` in `crates/core/src/adapters/cli/shim.rs`,
  `resolve_cli_resolves_configured_cmd_shims_and_keeps_custom_cmd_runnable` in `crates/core/src/adapters/cli.rs`,
  `hindrance_and_verdict_cover_every_readiness_state_including_catalog_blocked_codex` in
  `crates/kernel/src/agents/tests.rs`, and
  `an_unreadable_shim_says_the_agent_is_installed_and_asks_for_its_path` in `crates/app/tests/person/agents.rs`.

To look at: the optional Codex ACP adapter passes the CLI through a single `CODEX_PATH` environment variable, which
cannot carry `node.exe` plus a `.js` script; when Codex runs through that opt-in adapter with a Node `.cmd` shim, the
shim path is still passed in `CODEX_PATH` (direct Codex launches `node.exe` and the script directly).

To look at: plugin commands resolved via `env::which` on Windows now find `.cmd` tools such as `npx.cmd` on `PATH` and
spawn them directly; a plugin command that passes multiline arguments to a `.cmd` on Windows would still be refused by
`std::process::Command`.
# Finish notices, Home picks, and the Snow offer

2026-12-29

## Finish notifies instead of popping over active work

Clicking Finish on a mission and switching to another mission, page, or Settings let the Finish sheet pop up seconds
later over active work.

Decided: `Sheet` captures a `window::Since` when Finish starts. When something is left or loading fails and the person
is no longer in that place, the sheet closes and posts a notice (`<name> is not finished: something is left`, or
`<name> is not finished` with the error) whose `Open` action returns to the mission or workspace and opens Finish. The
patience timer only opens the loading sheet while the person is still there. A clean finish with nothing left still
completes silently.

Why: late background work must not steal focus or cover active work, while still giving a single click back to the
unfinished mission.

Rejected: cancelling Finish on navigation (leaves the person assuming the mission finished); showing the sheet over
another mission or Settings (steals focus and interrupts typing).

Rule: `Sheet::show` and `reopen_in` in `crates/app/src/sessions/finish.rs`.
Tests: `two_missions_finished_at_once_are_both_finished` and
`finish_while_away_notifies_when_something_is_left_and_finishes_when_clean` in `crates/app/tests/person/finish.rs`.

To look at: clicking `Open` on a Finish notice for a remote workspace that is still reconnecting waits on a Workspace
observer and cancels if the person moves to another workspace; verify multi-window focus when clicked from a second
window.

## The only repository stays unticked on Home

In a workspace with a single writable repository, unticking it on Home to start a mission without a worktree was
re-ticked by the next workspace notification or `Mod+N`.

Decided: auto-tick the sole repository only when the loaded set of writable repositories changes, or when a started
mission clears the form, and keep picks restored from `ui.json` alongside a draft.

Why: starting a mission without a worktree is a deliberate choice and must survive workspace refreshes and restarts.

Rejected: forbidding untick when only one repository exists (removes the ability to start without a worktree).

Rule: `Field::follow` in `crates/app/src/today/start.rs`.
Test: `the_only_repository_stays_unticked_when_unticked` in `crates/app/tests/person/home.rs`.

To look at: six single-repository person tests previously clicked the already-ticked repository chip before `Mod+N`,
relying on `follow` to tick it back; those redundant presses were removed in `home.rs`, `messages.rs`, `missions.rs`,
and `windows.rs`.

## Offer Snow once around New Year

The Background popover never showed the seasonal Snow offer described in `docs/LOOK.md`.

Decided: from 25 December through 7 January by the local clock (`kernel::clock::now` and `detached_core::os::local`),
the Background popover offers Snow once (`Try Snow` / `Not now`) unless Snow or Night snow is already active or
`ground.snow_offer` is set in `ui.json`. Answering the offer or picking another ground during the window stores
`ground.snow_offer = true`; toggling Motion or Behind the chat leaves the offer open. Nothing turns on by itself.

Why: matches `docs/LOOK.md` in the smallest way, persists across launches, and lets tests pin the date through
`kernel::clock::set`.

Rejected: turning Snow on automatically (goes against `docs/LOOK.md`); deleting the seasonal offer from `docs/LOOK.md`.

Rule: `offers_snow`, `answer_snow_offer`, and `set_ground` in `crates/kernel/src/ground.rs`, wired by `picker` in
`crates/app/src/shell/ground.rs` and `GroundPicker::offer` in `crates/kit/src/patterns/ground_picker.rs`.
Tests: `snow_is_offered_from_25_december_to_7_january_until_answered_or_changed` in `crates/kernel/src/ground.rs`,
`the_snow_offer_shows_and_answers_both_buttons` in `crates/kit/src/patterns/ground_picker.rs`, and
`snow_is_offered_once_around_new_year_without_turning_on_by_itself` in `crates/app/tests/person/looks.rs`.

To look at: `ground.snow_offer` is a boolean, so once answered the offer will not return in later winters; store the
season year instead if a yearly offer is desired.

## Small ones

- Prune completed `Task<()>` handles before pushing in Council's start form (`crates/app/src/council/live/form.rs`) and
  fix card (`crates/app/src/council/fix.rs`).
# Watcher branch wakeups, global plugin schedules, and pipeline hooks

2026-12-29

## Only the checkout on a moved branch re-reads its git status

When a commit happened in one mission worktree, every sibling worktree and the main checkout shared `<common>/refs`
and re-read git status at once.

Decided: a loose ref change under `refs/heads/<name>` marks `Batch::repos` only for checkouts whose `HEAD` points
to that ref (or whose `HEAD` cannot be read). `Batch::refs` still records the ref for every sibling so subscribers
holding `On::Refs` or `On::Ref` (branch lists, mission ahead/behind comparisons) stay current. `packed-refs`,
`HEAD`, `index`, and remote refs wake as before. `State::move_head` also maps the local default branch to
`refs/remotes/origin/HEAD`, and `watch::run` dispatches batches whose only changes are in `Batch::refs`.

Why: avoids fanning out `git status` across ten worktrees on every commit while keeping branch lists and ahead/behind
counts right after a commit in `main`.

Rejected: rewriting all `On::Refs` subscribers to branch-specific keys or adding batch coalescing in invalidation,
which is broader than needed here.

Rule: `State::mark`, `State::move_head`, and `on_branch` in `crates/core/src/watch.rs`.
Tests: `a_linked_worktree_commit_marks_it_and_a_ref_moved_in_the_main_repo_marks_both` in
`crates/core/src/watch/tests.rs`, `a_commit_compares_its_own_mission_and_a_push_to_the_target_every_one` and
`a_commit_in_main_updates_other_missions_branches_and_behind_without_rereading_their_status` in
`crates/kernel/src/workset/tests.rs`.

To look at: `On::Refs` subscribers still wake across sibling worktrees on loose branch writes; a brand-new slash
branch folder under `refs/heads/` still emits `None` and wakes all checkouts once.

## Global plugin schedules stay in the first workspace

Global plugin schedules followed whichever local workspace happened to be in the front window, so switching to
another workspace or a remote host moved or broke where global schedules ran.

Decided: a schedule of a global plugin always uses the first workspace in Settings for both its working folder and
its activity/inbox scope. Background auto-fetch already covers remote-subscribed workspaces via `autofetch::open`.

Why: gives global schedules a predictable home in headless and multi-window setups without adding a new setting.

Rejected: adding a per-plugin workspace setting, or widening auto-fetch and settings invalidation to all configured
workspaces (which would fetch unused repositories all day).

Rule: `collect_schedules` and `trigger_schedule` in `crates/kernel/src/plugins.rs`.
Tests: `global_schedules_follow_workspace_changes_and_quit_waits_for_running_children` in
`crates/kernel/src/plugins/tests.rs`.

To look at: settings invalidation on open windows and unscoped process or council lookups were left as they are.

## Pipeline failure hooks prime on first load and read a clean bounded tail

Every app restart or first open of Pipelines fired `pipeline.failed` hooks for old already-failed runs and
downloaded up to 24 MiB of raw ANSI job logs per failed job.

Decided: the first pipeline list for a repository after startup records known failed pipelines in `fired_pipelines`
and fires nothing, gated by `Hooks::pipelines_primed` like `mr_primed`. A pipeline that was active on that first
load and fails later fires once. Failed job logs are fetched from the end with a suffix byte range (`bytes=-<limit>`,
capped at one 4 MiB page in `api::job_log_tail`, 64 KiB in hooks) and passed through `forge::strip_ansi` before
trimming to `LOG_TAIL_BYTES`.

Why: stops repeat alerts on restart and caps network and memory work per failure while still delivering the end of
large logs cleanly.

Rejected: persisting fired pipeline IDs to disk (unnecessary once primed in memory) or reading the first page from
offset 0 (which misses failures at the end of long logs).

Rule: `observe_pipelines` and `fetch_failed_jobs` in `crates/kernel/src/hooks/forge.rs`, `Api::log_range` in
`crates/core/src/forge/http.rs`, and `log::chunk_tail` in `crates/core/src/forge/log.rs`.
Tests: `pipeline_failure_fires_once_with_payload_routes_notice_and_inbox_and_logs` in
`crates/kernel/src/hooks/tests.rs`, `job_log_pages_send_bounded_ranges_on_gitlab_and_github` in
`crates/core/src/forge/tests.rs`.

To look at: `pipelines_primed` is keyed by repository path only, so opening a single-branch list first and later
switching to all branches can still fire once for an older failure on another branch; servers that ignore `Range`
fall back to streaming the body while keeping only the tail in memory.
# Catalog crash safety and base64 wire bytes

2026-12-29

## Signed catalog updates keep the earlier pair until both new files land

A crash between saving a catalog's signature and saving its JSON left them mismatched on disk. On restart, signature
verification rejected the pair, leaving offline runs without a catalog or CLI blocklist and bypassing the rollback
serial check on the next fetch.

- Before replacing `catalog.json` and `catalog.json.minisig`, `save` copies the current verified pair to
  `catalog.json.prev` and `catalog.json.minisig.prev`, stages both new files in the same folder, replaces both live
  files, and removes the `.prev` pair only once both moves succeed.
- `stored_with_key` verifies the live pair first and falls back to the `.prev` pair when the live pair does not match.
- A second crash while the live pair is already mismatched leaves `.prev` untouched, because only a verified live pair
  overwrites `.prev`. Once a save finishes, `.prev` is removed so later tampering with `catalog.json` still fails.
- Both adapter and plugin catalogs go through `crates/core/src/adapters/verify.rs`: `save` and `stored_with_key`,
  watched by `interrupted_catalog_save_keeps_earlier_pair_and_rollback_check`.

Rejected: a new combined envelope file format (changes the on-disk format unnecessarily); keeping `.prev` forever after
a clean save (tampering with the live catalog could silently roll back to an older catalog and CLI blocklist).

To look at: none beyond confirming Windows file-replace retries through `store::persist_atomic` cover the `.prev`
fallback cleanly under antivirus scanners.

## Images and report chunks travel as base64 for peers that read it

Remote image reads (`FileData::Image`) and report downloads (`Reply::ReportChunk`) serialized raw `Vec<u8>` as JSON
number arrays, more than tripling payload size over the wire.

- `calls::wire::bytes` deserializes both base64 strings and legacy byte arrays, and serializes as base64 only inside
  `calls::wire::encode_for` when the peer's `Version::reads_base64` (`level >= 5`) is true.
- `Version::current().level` rises from 4 to 5 while `protocol` stays at 18, so 0.11.3 peers (`level: 1`) and earlier
  0.11.4 builds keep working both ways and default serialization stays compatible with older-wire round-trip tests.
- Held by `Version::reads_base64` in `crates/kernel/src/remote.rs`, `encode_for` and `bytes` in
  `crates/kernel/src/calls/wire/frame.rs`, and `serve_request` in `crates/kernel/src/calls/serve.rs`; watched by
  `images_and_report_chunks_use_base64_for_current_peers_and_arrays_for_older_ones` and `remote::tests::older`.

Rejected: raising `Version::protocol` (breaks 0.11.3 peers); adding a new bool field to `Version` (breaks existing
struct literals while `Version::level` already exists for additive wire capabilities); using `#[serde(untagged)]`
(buffers large legacy arrays in memory as untyped values).

To look at: `JiraAvatar.bytes` in `crates/core/src/jira/mod.rs` still crosses `Reply::JiraRead` as a JSON number array,
and if another parallel branch also bumps `Version::level` to 5, confirm whether both features share level 5 on merge.
# Private request saves, mission renames and windowless `env run`

2026-12-29, decided with the owner.

## The HTTP `save` tool requires `replace: true` to overwrite a private file

A private `.http` file sits outside git, so an agent calling `save` with an existing name could wipe a person's
requests without asking.

- `save` checks existing private files (case-insensitively, matching `RepoStore::new_private`) and refuses to write
  over a taken name unless `replace: true` is passed. Saving the very same text to the same name is allowed.
- The tool's description and input schema name `replace`, and the refusal states in one sentence that the file already
  exists and that `replace: true` writes over it.
- `RepoStore::write_private` keeps putting differing overwritten text into the store's trash as a second safety net.
- Rejected: changing `host/private/write` to require a new parameter, which would break third-party file plugins.
- Rule: `tools::save` in `crates/plugins-native/src/http/tools.rs`.
- Tests: `save_refuses_to_overwrite_a_private_file_unless_replace_is_true` in
  `crates/plugins-native/src/http/tests.rs`, `private_files_follow_the_requested_repository` in
  `crates/core/src/plugins/host/tests.rs`.

To look at: third-party plugins calling `host/private/write` directly still overwrite (leaving a copy in the store's
trash), as the overwrite guard lives in the HTTP plugin's `save` tool to keep the host RPC stable.

## An agent may rename a mission until the owner names it

An agent that called `name` a second time was refused even when the person asked it to rename the mission, because the
check treated an agent-given name like an owner-given one.

- `retitle` allows `By::Agent` when the mission is unnamed, named from the first prompt, or named by the agent
  (`by_agent: true` in `manifest.json`). Only an owner-given name locks the agent out with "The owner named this
  session; keep its name."
- Legacy manifests without `by_agent` still count as named by the owner once `prompted` is false and the name is not
  the default, so nothing a person named earlier can be overwritten.
- The branch is still renamed only once, while it waits for a name.
- Rejected: keeping the single-rename limit on the mission title, which stopped an agent from carrying out an owner's
  rename request in chat.
- Rule: `retitle` in `crates/core/src/sessions/naming.rs` (also noted in `docs/decisions/2026-12-03-mission-name.md`).
- Tests: `a_mission_is_named_once_and_never_over_the_owner` and
  `a_first_prompt_names_a_mission_until_the_agent_or_the_owner_does` in `crates/core/src/sessions/tests.rs`,
  `an_agent_names_a_branch_that_neither_the_owner_nor_a_server_has` in `crates/core/src/sessions/beginning.rs`.

## `detached-cli env run` runs without a prompt only in a user's shell on a windowless machine

On a headless host or a host with no open window, `detached-cli env run` always failed with "No window to ask in.",
and it always resolved repository overrides against the tab's launch folder instead of its current directory.

- When no window is open at all (`cx.windows().is_empty()`), `env run` from a user's shell tab (`RunKind::Shell` or a
  durable shell) runs without prompting and is not cached, so opening a window later restores the usual confirmation
  sheet.
- When any window is open, `env run` asks in the tab's workspace window (falling back to the main window) as before.
- Managed agents on the machine are outside `owner::Tabs` and stay refused by peer PID (`owner::REFUSED`), and a
  resumed agent terminal (`RunKind::Command`) is refused when no window is open.
- `Ptys::tab_env` reads the shell's live folder via `os::Session::cwd()`, falling back to its launch folder, and
  passes `(workspace, cwd)` to `secrets::values_for`.
- Rejected: forwarding `env run` approval sheets to remote clients through `Waiting`, which adds cross-machine sheet
  plumbing for a command the person typed in that shell.
- Rule: `owner::env` and `owner::ask` in `crates/app/src/owner.rs`, `Ptys::tab_env` in
  `crates/kernel/src/pty/processes.rs`.
- Tests: `windowless_env_run_allows_user_shells_follows_cd_and_refuses_agents` and
  `cli_q_and_env_target_the_calling_terminals_workspace` in `crates/app/src/owner/tests.rs`.

To look at: on Windows `os::Session::cwd()` returns `None`, so `env run` still falls back to the tab's launch folder
there, and a `cd` inside a subshell does not move the outer shell's cwd on Unix. Also, any program a person starts
manually inside an ordinary terminal tab shares that tab's OS session and therefore counts as that shell while no
window is open.
