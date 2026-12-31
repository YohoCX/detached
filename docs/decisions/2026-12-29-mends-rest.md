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
