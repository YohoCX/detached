# Quit guards, workspace closing, and review check locks

2026-12-29.

## One list of work that ends with the app

Quitting or closing the last window killed running terminal commands and Git operations without asking, listed every
running local process once per open window, and quit silently when work ran without a window. Update restart used a
separate terminal list that warned about idle shell prompts instead of running commands.

Decided: `dock::closing::running` is the single source of local work that ends with the app. It gathers chats, workers
and councils, local defined processes (read once), local activity ops, and busy non-broker PTYs from
`Ptys::ends_with_app` (excluding broker shells, idle prompts, and plugin pages). Quit, last-window close, update
restart, and local service restart all read it. When Quit runs with live work or unsaved files and no open window, it
opens a window through `ShellHost::show` (`owner::show`) and asks there.

Rejected: registering a live-work hook inside `terminal` (unmounted and windowless runs live in `Ptys`, not only in open
tabs) and keeping `terminal::live` for updates (it named idle prompts and disagreed with Quit).

Rule: `dock::closing::running`, `Ptys::ends_with_app`, `dock::closing::quit`.
Tests: `quitting_names_running_processes_once_and_asks_about_ops_and_terminals`,
`an_update_names_a_running_terminal_command_and_not_an_idle_prompt`,
`quitting_without_a_window_opens_one_when_work_is_running`.

To look at: `chat::live` still names idle chats that have history so existing background-close behaviour stays intact;
only workspace deletion narrows chats to busy turns. Also, `Activity.ops` names every running local op.

## Updates stage first, check again, and relaunch last

While an update unpacked and verified (up to half a minute), edits typed into a file answered Discard, newly edited
files, and agents started during the wait were silently dropped or cut off once the install finished.

Decided: `Install::apply` only puts the verified package in place; `Install::start_again` starts it right before
`cx.quit()`. `dock::closing::confirm_restart` snapshots running work and the drafts of discarded tabs before `run`,
re-checks after `run` succeeds for newly added work or new and re-edited unsaved tabs, and asks again when anything was
added. Cancelling the second prompt leaves edits intact and leaves the new version staged for the next start. Before
`Update::start_again`, discarded tabs finish and `save_drafts` plus `blocking::save` flush to disk.

Rejected: unpacking and running the trial start automatically right after download before the user clicks Restart now
(bigger change to the update lifecycle and rollback journal across platforms).

Rule: `Install::apply`, `Install::start_again`, `Update::start_again`, `dock::closing::confirm_restart`.
Test: `work_and_edits_begun_during_an_update_are_asked_about`.

To look at: if the user cancels the second prompt after `apply_ready` already replaced the bundle on disk, `Update.state`
stays `Installing` for the rest of that run while the installed update waits for the next launch.

## Deleting a workspace or disconnecting a machine checks all windows

Deleting a workspace open in another window silently discarded unsaved edits, killed running agents, and closed a
homeless window through bare `remove_window()`. Disconnecting a remote machine silently dropped unsaved remote edits.

Decided: `dock::closing::confirm_leave` checks unsaved tabs across all windows for the target scopes first, holding back
any discard until live work is also confirmed, then asks about live work in those scopes (`running_where`, where
`chat::tabs::live_in` counts only busy chats so completed idle chats add no extra prompt). Both
`repos::places::sheets::delete` and `remote::api::remove_host` go through it, and `shell::Event::Homeless` closes via
`dock::close_window`.

Rejected: keeping the docked-terminal-only refusal in `repos::places::sheets` (it blocked on idle terminals while
missing unsaved edits, running agents, defined processes, ops, and remote terminals).

Rule: `dock::closing::confirm_leave`, `dock::closing::running_where`, `chat::tabs::live_in`.
Tests: `deleting_a_workspace_or_machine_asks_about_unsaved_files_and_live_work`,
`places_of_other_machines_are_found_and_opened_by_keys`,
`a_window_leaves_a_workspace_that_its_machine_no_longer_has`.

To look at: global plugin disable and remote past-chat bulk clear still skip other-window cleanup and were left out.

## Long checks and pushes run outside repository and session locks

Running a repository check held `git::locked_pair(repo, checkout)` for the whole run, stalling snapshots and worktree
operations on that repository; a second mission calling `apply_row` took the global sessions lock and then blocked on
that repository lock, freezing all missions.

Decided: `sessions::acceptance::apply_row` drops the sessions lock right after loading the member, validates the
reviewed row under `git::locked_pair`, and releases `git::locked_pair` before running `gate::run_for_review`,
`publish::publish`, or `publish::push`. `publish::send` takes `git::pull::sync_lock` around the network push, and
`publish::publish` locks only its brief upstream config write.

Rejected: holding `git::locked_pair` across checks or pushes; `gate::run_for_review` already takes its own per-checkout
`try_lock` and checks HEAD and cleanness at the end, and pushes send a named commit SHA.

Rule: `sessions::acceptance::apply_row`, `sessions::acceptance::publish::send`.
Test: `a_running_check_does_not_hold_git_locks_or_block_other_missions`.

To look at: other long operations that hold git or session locks (`acceptance::draft`, `sessions::naming`,
`sessions::tasks::tree`) were not changed here.

## Small ones

- Keeping work in the background (`owner::watch_window_close`): read `Closing.stay` instead of `mem::take`, and clear it
  in `Shell::new` via `owner::clear_stay`, so closing a popup ask window stays headless instead of quitting the app;
  test `keeping_work_in_the_background_survives_an_ask_window`.
- Non-native window close button: already wired through `kit::frame::set_cross` to `dock::closing::close_window` and
  watched by `the_cross_the_app_draws_asks_as_the_one_of_the_system`; no code change needed.
