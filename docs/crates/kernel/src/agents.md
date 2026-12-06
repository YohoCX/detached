---
checked: 2026-12-07
covers:
  - crates/kernel/src/agents.rs
  - crates/app/src/settings/agents.rs
---
# Agent settings and adapter installs

## Purpose

`kernel::agents` holds the ACP adapters' catalog, installs and CLI checks behind the Agents page.
The serving kernel owns catalog checks, adapter files, settings edits and interactive login.

## Public API

- `Agents::in_scope(cx, id)` — the local `Agents` or a host's mirror, filled from its subscription.
- `start(cx)` — checks the catalog at launch and then daily.
- `Scope::edit_agents(cx, edit)` — an `Edit` (scan, check, install, cancel, rollback, CLI path,
  enabled, Codex adapter, Council start, keep awake) on the captured machine.
- `Scope::open_agent_terminal(cx, cwd, id, install)` — a hosted PTY typing the login or installer line.
- `set_council(cx, start)` — saves the Council start choice, reporting a failure in Activity.

## Flow

1. The Agents page sends `Edit::Scan` on its first render while connected (finding a CLI runs it).
   The serving kernel reads installed adapters and finds the CLIs on a worker.
2. A catalog check fetches the signed catalog (falling back to the stored one) and auto-updates
   an installed adapter whose newer version is past its cool-down. It never installs a first one.
3. `Edit::Install` refuses unless the requested version is still the offer. The install runs
   under a core op id stored in `Row::install_op`; progress streams into `Row::state`, and success
   restarts the provider's probe.
4. A host's state reaches clients as `agents::Projection` in the subscription.
5. Log in and Run installer open a shell PTY on the serving machine and type the command.
6. `Edit::KeepAwake` saves Auto, On or Off under `keepAwake`. Auto keeps the machine awake while
   a session is busy or has pending replies, or a plan loop runs.

## Gotchas

- Adapter offers use the serving build's version and platform (`Projection` carries them).
- An accepted install survives a dropped connection; the next snapshot carries its progress.
  `Edit::Cancel` must name the row's current op id, or it is refused as ended.
- A revoked host clears its mirror (`Agents::clear`).

## Tests

- `crates/kernel/src/agents.rs`: catalog cool-down, rollback, `a_remote_install_and_its_progress_belong_to_the_host`.
- `crates/app/tests/agents.rs`: page install, update, rollback and login; `the_agents_page_scans_and_edits_the_selected_host`.
- Run: `cargo test -p detached-kernel agents`, `make ui-test t=agents`.
