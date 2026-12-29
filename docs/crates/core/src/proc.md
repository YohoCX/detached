---
checked: 2026-12-07
covers:
  - crates/core/src/proc.rs
  - crates/core/src/proc
---
# core::proc

## Purpose
Starts the agents' processes (Claude, Codex, ACP adapters, plugin commands) with a clean env and
ends them with everything they started; `pty` puts a command on a PTY for shells, plugin TUIs and
defined processes. Callers: `core::claude`, `core::codex::transport`, `crates/acp`, `core::plugins`,
`core::processes`, `kernel::pty`. The kernel side of PTYs is in [kernel::pty](../../kernel/src/pty.md),
runs of defined processes in [kernel::proc](../../kernel/src/proc.md).

## Public API
- `ALLOWED`: the env names every agent gets when set (shell, locale, temp, SSH agent, XDG, display,
  Windows basics). `NETWORK`: proxies and certificates, for every agent too. `env(extra, get)` keeps
  those of both and of `extra` that `get` has.
- `parent(env)`: the lookup an agent's env reads: `PATH` from the login shell, then the display env,
  then core's vars, then the process's own, then what only the login shell sets. An
  `ANTHROPIC_API_KEY` of the login shell counts only beside its `ANTHROPIC_BASE_URL`.
- `GRACE` (5 s): from a term to a kill, and from a host's exit to the term.
- `Spec { program, args, cwd, env, temporary_dir }`: `env` is the whole env; the temp dir lives
  until the child is reaped.
- `Proc::spawn(spec)`: a process in a group of its own, no supervisor (plugin commands).
- `Proc::spawn_guarded(spec, exit_guard)`: the same under the leash on Linux and macOS.
- `Proc::spawn_agent(spec, exit_guard, temp)`: also retains an optional `AgentTemp` until reap.
  The directory sets `TMPDIR`, `TMP` and `TEMP`, plus `CLAUDE_CODE_TMPDIR` for Claude.
- `Proc`: `pid`, `process_tree`, `stdin`/`stdout`, `wait(timeout)`, `running`, `term`, `kill`,
  `stderr` (last 4,000 bytes), `stderr_after_exit` (waits up to 1 s for the reader).
- `ExitGuard`: any `Arc<dyn Send + Sync>` held until the reap.
- `run_agent_leash()`: the leash's entry; `main` of the app and `fake_agent_host` call it first.
- `pty::spawn(cmd, size)` → `Spawned { pty, reader, writer, child }`; `Pty::resize`,
  `foreground_job(shell)`, `hangup`, `kill_foreground` (signals to the PTY's foreground group).

## Flow
1. `spawn_guarded` builds `<current exe> --detached-agent-leash <program> <env names…> "" <args>`
   (on Linux by `/proc/self/exe`, which outlives an update) and puts the control pipe's read end on
   fd 3 (`proc/leash.rs`). A run with private scratch also passes the leash its locked file
   descriptor. The agent inherits the temp paths through its environment, and the leash retains the
   lock through descendant reaping.
2. `Proc::start` clears the env, sets `spec.env`, pipes stdio and spawns, retrying a busy
   executable (`unbusy`); a thread keeps the stderr tail, another waits for the exit (`proc.rs:180`).
3. `run_agent_leash` returns at once without the flag; with it, `run` clears the env, copies only
   the named variables, calls `setsid`, catches `SIGHUP` and on Linux becomes a child subreaper
   (`proc/leash.rs:67`).
4. Every 100 ms it reaps any child; the agent's exit or a hang-up starts the end.
5. Ending: one `SIGTERM` to each owned process, `SIGKILL` to all once `GRACE` has passed. Owned
   is the leash's descendants on Linux, its session plus escaped descendants on macOS.
6. Control bytes: `T` ends now, `K` kills now; EOF (the host is gone) ends after `GRACE`.
7. With nothing left it exits with the agent's code, or re-raises its signal; 127 if the launch
   failed. `Proc`'s exit thread then drops the temp dir, publishes the status, drops the guard.
8. `pty::spawn` opens a PTY, spawns on its slave, drops the slave; on Unix reader and writer are
   non-blocking dups of the master that poll a stop pipe first (`proc/pty.rs:117`).

## Gotchas
- A guarded `Proc` is `running` until the leash exits, so until its last descendant is gone, not
  just the agent; `term`/`kill` write to the leash, never signal the group directly.
- Trusted local chats get private scratch under `data/agent-tmp`. Startup takes the root lock
  and removes only abandoned runs whose leases are available. Provider caches and the runtime
  socket directory stay in their existing locations.
- Trusted local chats keep configured `GRADLE_USER_HOME`, `GRADLE_RO_DEP_CACHE`,
  `ANDROID_HOME` and `JAVA_HOME`. Auto chats without a Gradle home share an app-owned Gradle
  directory keyed by their exact set of trusted Git common directories. Only that directory is
  added to the backend's writable roots. Full-access chats with neither a configured Gradle home
  nor an existing default home get the shared path `cache/gradle`. Detached starts no toolchain
  installers.
- The leash gets env names on its command line and values from its own env, then clears what
  its startup added; argv never carries a value.
- Under tests the leash is `fake_agent_host`, as the test harness's `main` cannot dispatch it.
- macOS has no subreaper: the leash samples descendants once a second and before forwarding
  stdin EOF, so a command that starts a new session and loses its parent in between can survive
  (docs/TECHDEBT.md).
- Dropping a `Pty` ends its reader and writer threads even while the shell holds the slave.
- `pty` signals reach only the foreground process group; a defined process's whole session is
  stopped by `processes::Stopper`.
- Windows uses Job Objects and ConPTY (docs/decisions/2026-12-16-windows-resumed.md).

## Tests
- `crates/core/src/proc/vars.rs`: `the_env_holds_only_allowed_names_and_the_extra_ones_that_are_set`,
  `the_parent_takes_path_from_the_login_shell_and_core_vars_first`,
  `display_env_overrides_display_variables_for_agents`,
  `an_agent_gets_what_only_the_login_shell_sets_and_an_api_key_only_with_its_address`.
- `crates/core/src/proc/leash.rs`: `an_agent_starts_after_an_update_replaced_the_app` (Linux).
- `crates/core/src/proc.rs`: `a_temporary_directory_stays_until_the_child_exits`,
  `a_busy_program_is_spawned_again_and_another_error_is_not`.
- `crates/core/src/proc/agent_temp.rs`: independent scratch, cleanup on exit and an orphaned
  run whose lease stays held until its supervisor exits.
- The leash, through Claude, in `crates/core/src/claude/tests.rs`:
  `a_close_with_a_command_in_front_leaves_nothing_and_signals_term_before_kill`,
  `a_close_kills_a_command_deaf_to_term_once_the_grace_is_over`,
  `closing_stdin_cleans_up_a_new_child_in_its_own_session`,
  `host_exit_ends_claude_and_a_command_deaf_to_term`, `a_hang_up_on_the_leash_ends_the_session`.
- Through ACP in `crates/acp/src/tests.rs`: `host_exit_ends_the_adapter_and_its_background_command`,
  `a_killed_host_leaves_no_process`.
- PTYs: see [kernel::pty](../../kernel/src/pty.md) Tests.
- Run: `cargo test -p detached-core proc::` and `cargo test -p detached-core claude::`.
