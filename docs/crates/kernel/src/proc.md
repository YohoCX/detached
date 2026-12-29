---
checked: 2026-12-28
covers:
  - crates/kernel/src/proc.rs
  - crates/app/src/processes.rs
---
# kernel::proc

## Purpose
Runs of defined processes, owned by the kernel of the machine that starts them. The Processes app,
the session room and the right rail show the runs of the workspace they display, local or mirrored.

## Public API
- `Proc { repo, name, state, ready, log }` with `running()`; `State` is Stopped, Starting, Running,
  `Exited(code)` or `Failed(why)`. `LOG` (2,000) lines are kept.
- `definitions_in(cx, scope, repo)` is the checkout's definitions as a scoped `Resource`.
- `get_in`, `runs_in`, `all_in` look up run entities in a scope; `get` is local.
- `log_in(cx, scope, repo, name)` is a run's log tail as a named `Resource` (for mirrored runs).
- `start`, `stop`, `restart(cx, repo, name, agent)`; `agent` is refused where the owner closed it.
- `Scope::edit_process(cx, repo, Edit)` saves or deletes a definition or controls its run, on the host.
- `act(cx, &Identity, &ProcAct)` runs an agent's `proc` and records it in Events.
- `define` handles an agent's `define` (ask kind `DEFINE`), `set_environment` its `env`; see Flow.

## Flow
1. A start sets `Starting`, clears the log and spawns through `processes::start` off the UI thread.
   Output batches drain once per frame; past `LOG` lines the oldest go with a "lines dropped" mark.
2. `halt` bumps the stop count, waits for spawns and stops under way, then stops the run. A start or
   restart begun before a stop is refused; so is one while a run is still there or stopping.
3. A delete stops the run first and refuses starts meanwhile. Every save or delete calls
   `invalidate::process_definitions_changed` for the repository's checkouts.
4. Remote: the host's `capture` sends each run's state, readiness and log revision for the scope's
   paths; the client's `project` updates passive entities and refreshes `log_in` on a new revision.
5. `define` validates with `processes::check` and refuses a definition that its owner closed. It goes
   through `Session::ask_action` (allowed at once in Auto or Full). The owner is asked in every mode for
   a command on the short list, and for a `profile` while environments are closed to agents.
6. What the call leaves out of a definition that is there stays, an empty text clears it. It saves with
   `agents = start` only in the same turn and if the definition did not change meanwhile; the reply says when the owner must accept a shared one in the repository's Sharing.

7. `env` changes an environment at once in every mode (`secrets::change`, `remove`), refused where the
   owner closed them. Its card in the chat and its answer have names alone, and the answer names the
   runs that `Given::is_old` says still have the old values.

## Gotchas
- Whether a definition is open is checked again when the run launches: closing it stops a pending restart.
- A run belongs to the host kernel and survives a lost subscription; the client keeps the last
  state and takes the new snapshot when the link returns.
- `log_tail` keeps the latest lines within 4 MiB, as JSON escaping can grow each byte sixfold.
- A running process keeps its Stop in the Processes app when its definition is gone or untrusted.

## Tests
- `crates/kernel/src/proc.rs`: start and stop races, a definition closed meanwhile, and
  `the_host_process_keeps_its_run_and_log_through_a_dropped_subscription` over loopback.
- `crates/kernel/src/session/tests.rs`: `define_goes_by_the_mode_and_a_closed_environment_waits_for_the_owner`.
- `crates/app/tests/person/processes.rs`: run to ready, stop, exit and error; edits, controls and logs on
  the selected host.
- Run: `cargo test -p detached-kernel proc::` and `cargo test --workspace --test person -- processes::`.
