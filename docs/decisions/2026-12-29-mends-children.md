# Children: shells, agents, processes and git

2026-12-29

## Each machine watches its own shells

Restored or unopened remote tabs forgot running work and closed unasked. Background and paused jobs died unasked on
close or Finish. Bash tabs showed the prompt title instead of the command, and quiet plain-shell work stayed unseen.
- Each machine polls its shells off the UI thread every 2 s (`Ptys::look`) and sends `Shell::work` (`Idle`,
  `Front(Option<String>)`, `Behind(String)`) in `Shells`. `os::Session::job` flags children still reading the tty.
- Tab names prefer OSC 133 command, then `in_front()`, then told `Work::Front`, then title. Mounted tabs observe
  `Shells` (`learn_work`); unopened tabs read `told()`, and unseen local tabs close in their own workspace.
- Why: one host-side source covers mounted, unopened, restored, plain and Windows shells. Rejected: putting work only
  in `Event::Snapshot` (misses unopened/plain tabs); flagging every session pid (prompt helpers warn falsely).
- Rule: `Work::of`, `Ptys::look`, `os::Session::job`, `Session::running_command`, `TerminalDocs::running`.
- Tests: `an_unopened_tab_of_another_machine_says_what_runs_and_asks_before_it_ends_it`,
  `a_job_behind_the_prompt_is_asked_about_too`, `a_shell_tells_what_runs_in_it_and_the_folder_it_is_in_now`,
  `a_tab_names_the_program_in_front_and_not_the_title_of_the_prompt`.
To look at: `nohup` jobs and pipelines whose first program exited are not seen; Windows `Session::job` is `None`; a
0.11.3 host sends no `work` (unopened tabs close unasked); local tabs without OSC 133 still call `busy()` and
`in_front()` on the UI thread while drawing (`Session::running`, `running_command`, `terminal::told`).

## Finish checks mission, origin and live folder

A shell that `cd`ed into a worktree from elsewhere was missed by Finish, and remote checks inspected local PTYs.
- `Ptys::at_work_in` asks the OS for live cwd (`os::Session::cwd`) and blocks Finish if a busy shell belongs to the
  mission, opened there, or stands there now. `workset::works_in` checks `scope.is_local()` and calls `told_in`.
- Why: Finish closes a mission's own shells, so work in them dies even after `cd /`. Rejected: releasing a mission's
  shell after `cd` elsewhere; tracking cwd only through OSC 7 (misses plain and unopened shells).
- Rule: `Ptys::at_work_in`, `os::Session::cwd`, `workset::works_in`, `pty::told_in`.
- Tests: `a_shell_of_a_mission_holds_it_wherever_it_works`,
  `a_shell_tells_what_runs_in_it_and_the_folder_it_is_in_now`.
To look at: `Shell` carries no live cwd over the wire, so remote `told_in` checks opening `place.cwd` and
`place.session` only; Windows `os::Session::cwd` returns `None`.

## Closing a terminal waits; shell exit spares nohup

Closing a tab sent `SIGKILL` after 75 ms, cutting off clean exits; typing `exit` killed `nohup` and disowned jobs.
- Closing sends `SIGHUP` + `SIGCONT` and waits `proc::GRACE` (5 s) off the UI thread before `SIGKILL`; app quit keeps
  `QUIT_GRACE` (75 ms). On natural shell exit, `before_reap` sends only `SIGHUP` + `SIGCONT`, sparing `nohup`.
- Why: programs need seconds to flush, `nohup` means outlive shell exit, and quit cannot block 5 s per tab.
- Rejected: 75 ms on manual close; `SIGKILL` in `before_reap`; blocking the UI thread on close.
- Rule: `os::terminal_session::Shutdown::{terminate, before_reap}`, `Ptys::close`, `Run::drop`.
- Tests: `a_program_whose_terminal_closes_has_time_to_end_its_work`,
  `what_was_told_to_outlive_its_shell_goes_on_after_exit`.
To look at: app quit still stops shells one by one; on macOS an exiting child lingers until its PTY drains or closes.

## Stopping a defined process signals its whole session

Stopping a Unix defined process leaked children in their own process group, leaving ports bound.
- Unix defined processes hold an `os::Session`. `Stopper::stop` signals the group and session strays (`SIGTERM`,
  then `SIGKILL` after 5 s), and the wait thread stays until `session.alive()` is false.
- Why: reuses session tracking without the agent leash. Rejected: wrapping defined PTYs in the agent leash.
- Rule: `os::Session::{signal, alive}`, `Stopper::stop`. Test: `stop_ends_a_child_with_a_group_of_its_own`.
To look at: children calling `setsid()` still escape Stop; post-spawn setup errors in `processes::run::drive` do not
kill the child, and `kernel::proc::init`'s quit hook does not wait for in-flight starts.

## Agents get login-shell and network vars, API keys gated

GUI launches hid shell-profile vars from agents; Codex and Antigravity lost proxy, CA cert and base URL vars.
- `proc::NETWORK` (upper/lowercase proxy and CA vars) goes to every agent. `CODEX.env` adds `OPENAI_BASE_URL`,
  `ANTIGRAVITY.env` adds `GOOGLE_GEMINI_BASE_URL`, `CLAUDE.env` has `CLAUDE_CODE_GIT_BASH_PATH`. `proc::parent` falls
  back to `env.login` last; `proc::vars::login` passes `ANTHROPIC_API_KEY` only beside `ANTHROPIC_BASE_URL`.
- Why: GUI launches lack shell env, while a stray key in a profile would switch subscribers to pay-per-use.
- Rejected: `env.login` ahead of `std::env::var_os`; passing `ANTHROPIC_API_KEY` or `OPENAI_API_KEY` unconditionally.
- Rule: `core::proc::vars::{parent, login}`, `proc::NETWORK`, `adapters::providers`.
- Test: `an_agent_gets_what_only_the_login_shell_sets_and_an_api_key_only_with_its_address`.
To look at: `CODEX.env` omits `OPENAI_API_KEY`; `adapters::find_cli` still reads `HOME` without `proc::parent`.

## Linux agent leash execs /proc/self/exe

Replacing a `.deb` or `.rpm` under a running app made `current_exe()` return `... (deleted)`, breaking agent starts.
- On Linux, `proc::leash::command` execs `/proc/self/exe` directly (with `arg0`), opening the running inode.
- Why: outlives replacement and keeps the leash at the app's version. Rejected: caching `current_exe()` at start
  (would exec the new package's binary under the old app).
- Rule: `core::proc::leash::unix::command`. Test: `an_agent_starts_after_an_update_replaced_the_app` (Linux).
To look at: `settings/cli.rs` still calls `current_exe()`; restart copy in `settings/updates.rs` is unchanged.

## Windows force-stops hung Git writes after 5 s

Cancelling or timing out a stuck Git write on Windows wedged the repo lock because polite kill is a no-op there.
- Windows force-kills a stopped Git write after 5 s (`stop()`, with 0 s polite wait for `Kind::Network`) and adds an
  `index.lock` hint; Unix stays polite-only (`SIGTERM`).
- Why: windowless Windows processes ignore polite signals. Rejected: force-killing on Unix; Job Object/CTRL_BREAK.
- Rule: `core::git::runner::{once, stop::{stop, uncertain}}`.
- Test: `a_write_stuck_in_a_hook_is_ended_after_it_was_cancelled` (`cfg(windows)`).
To look at: type-checked only, not run on real Windows yet; force-killing mid-write can leave `.git/index.lock`.

## Windows reads the process table via ToolHelp

On Windows, Ports hid Detached processes and terminals as "Other" and Process tabs showed no port badges.
- `os::process::windows::Snapshot` reads `(pid, ppid)` via `CreateToolhelp32Snapshot`, and `Ptys::live_terminals`
  includes live Windows runs. `ProcessTree::new` and `ProcessSampler::sample` stay stubs on Windows.
- Why: `ProcessSnapshot::tree` fixes Ports, badges and ownership checks without Windows CPU/memory sampling.
- Rejected: full Windows `ProcessSampler` in this pass.
- Rule: `os::process::windows::Snapshot::{read, tree}`, `Ptys::live_terminals`.
- Test: `a_snapshot_holds_a_child_of_this_process` (`cfg(windows)`).
To look at: type-checked only, not run on Windows yet; mission CPU/memory stay missing on Windows; agents stopping
foreign processes on Windows now trigger the "Not its own" ask as on Unix.

## PATH lookup skips non-executables; .cmd shims stay out

Non-executable files shadowed Unix binaries on `PATH`; npm `.cmd` shims on Windows are not discovered automatically.
- `env::which` checks `os::is_executable` (`access(X_OK)` on Unix). Windows `PATHEXT` lookup was left out.
- Why: Claude passes a multi-line `--append-system-prompt`, which `cmd.exe` cannot forward through a `.cmd` shim.
- Rejected: iterating `PATHEXT` for agents before solving multi-line prompts, or adding a second `which` variant.
- Rule: `core::env::which`, `core::os::is_executable`. Test: `a_program_is_a_file_that_can_run`.
To look at: Windows `PATHEXT` (`.cmd`/`.bat`) stays open for both agents and plugins.

## Inline agent installs wait for version and idle shell

Settings closed the inline installer console as soon as the binary appeared, killing post-install steps.
- `Page::follow` closes an install only when `c.version.is_some() && !work.console.read(cx).running(cx)`.
- Why/Rejected: `beside` opens an interactive shell that returns to a prompt, so waiting for `Closed` never finishes.
- Rule: `app::settings::agents::Page::follow`, `Console::running`. Test: none (the installer hits the network).
To look at: untested; on a 0.11.3 remote host without OSC 133 marks, `running()` is false so early close can return.

## Small ones

- Worktree LFS: `hookless_checkout` passes `lfs_cred` with hooks off (`core::git::cred_tests`).
- ACP startup crash: `Adapter::call` checks `self.gone()` and quotes code/stderr (`acp::tests`).
- Codex replay crash: `codex::start` restarts once without replay and reads the rollout file (`core::codex::tests`).
- Claude stdout EOF: `Client::read` closes stdin and kills after `GRACE` (no test: Unix leash holds stdout).
- Windows agent jobs: `Proc::start` uses `Job::spawn` (`CREATE_SUSPENDED`) (no test: race cannot be hit).
- Windows `.exe` title: `Session::set_title` strips `.exe` case-insensitively in `Event::Title` and `apply_state`.
- Windows ACP Codex home: ACP calls `codex_isolation::home`, which reads `USERPROFILE` (no test).
- Own AppImage: `update::own_appimage` checks `APPDIR` for `Install::current` and `owner::install` (`core::update`).
- Linux service display: `open_path`, `reveal_path`, `open_file_as` take `DisplayEnv` (`core::os::open`).
- Missing `$SHELL`, blank `gitPath`: `Env::detect` uses `os::login_shell()`; `env::chosen` ignores blanks.
- Windows CLI exit codes: `proc::exit_byte` maps non-zero codes ending in `0` to `1` (`a_failure_never_ends_well`).
- Hook tests: `kernel::hooks::tests::setup_fake_hook` now creates `data_dir` (as the app does at start).
To look at: `os::show_in_file_manager` (`dbus-send`/`gdbus`) omits `DisplayEnv`; `processes::run::drive` still uses
`Job::new` after `pty::spawn`; `store::tracked::load` still uses `Env::from_process(None)`; `settings/cli.rs` reads
`env_now()` once; `fallback_path` has no Linux user dirs; `exec_appimage_cli` skips `own_appimage`; and
`stage_writes_private_scripts_and_is_idempotent` flaked once under parallel test runs.
