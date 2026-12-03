---
checked: 2026-12-02
---
# crates/kernel/src/proc.rs

## Purpose

The kernel owns defined process runs on the machine that starts them. The Processes app,
session room and right rail show runs from the workspace they display.

## Public API

- `proc::definitions_in` loads the checkout's definitions as a scoped resource.
- `proc::get_in`, `runs_in` and `all_in` look up process entities in the supplied scope.
- `proc::log_in` loads a remote run's retained log tail when the view holds it.
- `Scope::edit_process` saves or deletes a definition or starts, stops or restarts its run.
- `proc::act` handles a local agent's request and checks the definition's agent grant.
- `proc::define` handles a chat's `define`: it validates the definition with `processes::check`
  and refuses one whose owner set agents to Off or Read. A brand-new one without a `profile`,
  not named `check`, asks through `Session::ask_action` (allowed at once in Auto or Full mode);
  a change, a `profile` or the gate asks through `Session::ask_user` in every mode. It saves with
  `agents = start` once the turn is still the same and the existing definition did not change
  meanwhile; the reply says when the owner has to accept a shared one on the Sharing page.

## Flow

1. The host resolves definitions and env profiles at the checkout. A delete stops the run first.
   Definition writes invalidate held resources for the repository's checkouts.
2. The host drains process output in batches and tracks readiness and exit. The workspace feed
   applies run state, readiness and a log revision to passive entities keyed by scope, checkout
   and name. A fresh snapshot reconciles removed runs. Revocation clears the client projection.
3. The Processes view reads the retained log tail over a separate named query. New output
   refreshes the selected log. Reconnect refreshes held definition and log resources.

## Gotchas

- A run belongs to the host kernel and survives subscription loss. The client keeps the last
  state it received and uses the new snapshot when the link returns.
- Remote log replies keep the latest lines within 4 MiB before JSON encoding. The host retains
  up to 2,000 lines and core redacts profile values before they reach the kernel.
- A running process retains its Stop control if the definition disappears or becomes untrusted.

## Tests

`define_goes_by_the_mode_only_for_a_new_plain_process` in
`crates/kernel/src/session/tests.rs` covers `define` in Auto and Ask mode.
`crates/kernel/src/proc.rs` covers start and stop races, agent grants and a loopback drop while a
scripted process is running. The loopback test checks the same host PID and restored readiness and
log tail. `crates/app/tests/processes.rs` covers editing, controlling and reading a host process
through the Processes panel.
