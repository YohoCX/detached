# Agent settings and adapter installs

## Purpose

The Agents page shows the selected machine's CLI checks, adapter versions and download progress.
The serving kernel owns catalog checks, adapter files, settings edits and interactive login.

## Public API

- `Agents::in_scope(cx, id)` returns the local agent state or the subscribed workspace's mirror.
- `Scope::edit_agents(cx, edit)` requests a scan, catalog check, install, cancellation, rollback
  or settings edit on the captured machine.
- `Scope::open_agent_terminal(cx, cwd, id, install)` opens the host PTY for login or CLI installation.

## Flow

1. Settings captures the workspace scope. The Agents page requests a CLI scan through the call
   layer when it first renders.
2. The serving kernel checks its configured paths and runs CLI probes on workers. The remote
   subscription carries CLI status, available adapter versions and current install progress.
3. Installing checks that the requested version is still offered. The host creates an operation
   ID, downloads and verifies the release, and publishes progress from the agent state.
4. Log in and Run installer open a terminal on the selected machine. For a host scope the
   host resolves the command and the client attaches through the PTY stream.
5. Keep awake (`Edit::KeepAwake`) saves Auto, On or Off in the serving kernel's
   `KeepAwake::BLOCK`. Auto keeps the host awake while an agent turn runs or waits.

## Gotchas

- Adapter offers use the serving build's version and platform.
- An accepted install survives a dropped connection. The next snapshot carries the current
  progress or result. Cancellation identifies the install by its host operation ID.

## Tests

`crates/kernel/src/agents.rs` uses a signed local catalog and a held download to check host
progress, installation and settings. `crates/app/tests/agents.rs` exercises the selected host's
CLI and settings from the Agents page. Both run through the workspace gate.
