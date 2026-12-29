---
checked: 2026-12-07
covers:
  - crates/core/src/processes.rs
  - crates/core/src/processes/lines.rs
---
# core::processes

## Purpose
A repo's defined processes (a dev server, a watcher): definitions as one TOML file each in the
`processes` store kind, and their runs on a PTY with the login env and an env profile, the log
plain and redacted. Why: docs/decisions/2026-11-10-processes-and-env.md. Callers: `kernel::proc`
(runs, see [kernel::proc](../../kernel/src/proc.md)), `kernel::calls` (`list`), the task list
(`get`) and the gate, covered in [core::processes::gate](processes/gate.md). Callees: `store`,
`secrets::values_for`, `proc::pty`, `council::marks::checkout`.

## Public API
- `Definition { name, command, folder, profile, ready, agents }`: `name` is the file name without
  `.toml`; `ready` a regex; unknown keys are refused.
- `Agents`: what is left to agents, ordered: `Closed`, `Read` (its log), `Start` (also start, stop, restart), the
  default. `Definition::allows(level)` refuses them the rest. `Closed` is `closed` in a file, where `off` is the
  unchosen default of 0.11.3, but `off` on the wire, the word a computer on 0.11.3 knows.
- `Entry { name, item, def }`: a listed definition; `def` is `Unusable` when it does not load:
  not accepted yet, or broken and why, in one line.
- `list(state, repo)`, `get(state, repo, name)`, `save(state, repo, def)`, `remove(state, repo, name)`;
  `change(state, repo, was, def)` is a `save` refused when the definition is no longer `was`; new
  `agents` alone are set on what stands now.
- `check(def)`: name of letters, digits, `.`, `_`, `-` not starting with `.`; a command; a folder
  inside the repo; a valid `ready`.
- `start(state, repo, def, out)` runs it; `start_local` is a task's run: no Git transports, a
  trusted checkout.
- `Output`: `Line(text)`, `Ready` (once), `Exit(code)` (`None` after a signal).
- `Run`: derefs to its `Stopper`; dropping it hangs up on the PTY.
- `Stopper`: `pid()`, `stop()`, cloneable, usable from any thread.
- `REDACTED`: `"[redacted]"`, what replaces a profile value in the log.

## Flow
1. `list` takes the repo store's non-overridden `processes` items ending in `.toml`; one not yet
   accepted, changed while read, or a folder reports why instead of loading.
2. `save` checks; an existing item must be accepted and is overwritten in place, its hash
   remembered; a new one goes to the kind's default scope; the store's lock is held from the reading on.
3. `start_run` (`processes.rs:217`) checks again, loads the profile's values, needs the folder,
   and runs `sh -c <command>` there.
4. The env, later wins: the login shell's env, `PATH`, the display env (unset where empty), core's
   vars, the profile's values; `start_local` adds an empty `GIT_ALLOW_PROTOCOL`.
5. `check` and `start_local` refuse an untrusted checkout (see the gate doc's Flow 2).
6. It spawns on a 200×50 PTY. A read thread cuts lines; a wait thread waits for the leader, then
   for its session to empty (every 100 ms), then up to 1 s for the reader, then sends `Exit`.
7. Each line (`Lines::emit`, `processes.rs:492`): redact, strip escapes and control characters,
   redact again, keep what the last carriage return wrote, trim the end.
8. `stop` sends the session `SIGTERM`, waits `proc::GRACE`, then `SIGKILL` and waits again; it
   returns once `Exit` was sent.

## Gotchas
- `ready` matches the line before redaction; the line sent is redacted. It fires once.
- Values under 4 characters are not redacted; a multi-line value is redacted line by line,
  longest first.
- A line over 16 KiB keeps its start with `… (line cut)`; the rest up to the newline is dropped,
  and a value cut at the end is masked.
- `Exit` waits for the whole session, not just the leader; what called `setsid` is out of reach of
  `stop` and only gets 1 s for its output.
- Dropping a `Run` sends `SIGHUP` to the PTY's foreground group; to stop it, call `stop`.
- A shared definition must be accepted in the repository's Sharing before it lists, saves or runs.
- `remove` deletes the file whether or not it was accepted.

## Tests
- `crates/core/src/processes.rs`: `a_line_loses_its_escapes_and_what_a_carriage_return_overwrote`,
  `lines_are_redacted_and_readiness_fires_once_on_the_line_as_printed`,
  `a_value_at_a_blank_edge_or_split_by_an_escape_is_redacted`,
  `a_long_line_keeps_its_start_with_a_value_across_the_cut_redacted`,
  `a_value_repeated_across_a_long_line_never_shows_a_piece`, `a_missing_folder_fails_the_start`,
  `a_definition_round_trips_and_a_bad_one_is_refused`,
  `a_run_gets_its_profile_prints_redacted_and_shows_its_exit`,
  `stop_ends_the_process_and_what_it_started`, `stop_still_ends_what_outlived_the_leader`,
  `stop_ends_a_child_with_a_group_of_its_own`,
  `a_run_gets_the_login_shell_s_environment`.
- `crates/app/tests/person/processes.rs` drives runs through the Processes app.
- Run: `cargo test -p detached-core processes::`.
