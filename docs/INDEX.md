# Docs index

Use one line per module doc, `- <doc> — <covered paths> — read when <trigger>.` The read tool's
`docs(query)` uses these lines to route module docs and searches plans and decisions by text.
PLAN-AGENT-HOST §12 defines the layout.

- docs/crates/acp/src/history.md — crates/acp/src/history.rs — read when changing the parser for Antigravity's transcript files.
- docs/crates/app/src/chat.md — crates/app/src/chat, crates/kernel/src/chat.rs, crates/kernel/src/session.rs — read when changing chat ownership, mirrored feeds, mission tabs, worker approval cards, restart, hibernation, composer quota or terminal handoff.
- docs/crates/app/src/files/content.md — crates/app/src/files — read when changing file views, saves, drafts, file settings or Markdown navigation.
- docs/crates/app/src/history.md — Git log, commit details and history actions — read when changing filters, commit selection, preview or actions on a commit.
- docs/crates/app/src/keymap.md — crates/app/src/keymap.rs, crates/app/src/ui/key_hints.rs — read when changing leader sequences, navigation labels, or keymap overrides.
- docs/crates/app/src/plugins.md — Settings, plugin dock tabs, commands, and terminal isolation — read when opening a plugin tab, confirming an action, or managing an install.
- docs/crates/app/src/repos.md — workspace edits, folder picking, branch actions and sync — read when changing where these actions run or how their results reach the UI.
- docs/crates/app/src/search/find.md — Find in Files — read when changing search scope, streamed matches or match navigation.
- docs/crates/app/src/search/palette.md — Quick Open, Search Everywhere, session switcher and dock recency — read when changing query routing, switcher order, shortcuts or session lookup.
- docs/crates/app/src/sessions/overview/changes/notes.md — crates/app/src/sessions/overview/changes, crates/app/src/files/diff.rs, crates/kernel/src/diff_notes.rs, crates/core/src/git/patch.rs — read when changing Diff Notes, their line anchors or sending a review to chat.
- docs/crates/app/src/settings/worktrees.md — crates/app/src/settings/worktrees.rs — read when changing Worktrees settings, recipe summaries, creation or removal.
- docs/crates/app/src/terminal.md — crates/app/src/terminal — read when changing terminal rendering, VT replies or host PTY reattach.
- docs/crates/core/src/codex.md — crates/core/src/codex.rs, crates/core/src/codex — read when changing how direct Codex starts, switches settings, streams a turn, handles approvals or Stop, or finds and resumes a conversation.
- docs/crates/core/src/crash.md — crates/core/src/crash.rs, crates/core/src/crash, crates/kernel/src/crash.rs — read when changing how crashes are recorded or reported on the next start.
- docs/crates/core/src/docs.md — crates/core/src/docs.rs, crates/kernel/src/docs.rs — read when changing how docs are indexed, routed, flagged stale or offered for an update after a turn, or a docs query that finds the wrong doc.
- docs/crates/core/src/host.md — crates/core/src/host.rs, crates/core/src/host/http.rs — read when changing the MCP server behind `detached_read` and `detached_act`, action schemas including session assembly, or how tool errors reach the agent.
- docs/crates/core/src/inbox.md — crates/core/src/inbox.rs — read when changing message storage, the persisted groups, or the on-disk report format.
- docs/crates/core/src/limits.md — crates/core/src/limits.rs, crates/kernel/src/session/limits.rs, crates/app/src/ui/quota_meter.rs — read when changing saved agent quotas, account selection or quota meters.
- docs/crates/core/src/os/sleep.md — crates/core/src/os/sleep.rs, crates/kernel/src/keep_awake.rs, crates/app/src/settings/agents.rs — read when changing idle sleep inhibition or the Keep awake setting.
- docs/crates/core/src/playbooks.md — crates/core/src/playbooks.rs, crates/core/src/playbooks — read when changing mission playbooks, adding repo overrides, or debugging which instructions a conductor sees.
- docs/crates/core/src/plugins.md — manifest formats, consent, scopes, CLI actions and environment providers — read when authoring a plugin or debugging command refusal or provisioning.
- docs/crates/core/src/processes/gate.md — crates/core/src/processes/gate.rs, crates/core/src/processes.rs, crates/core/src/council/marks.rs — read when configuring a repo's check, diagnosing a trust refusal, or reading a gate summary or log.
- docs/crates/core/src/run_record.md — crates/core/src/run_record.rs, crates/kernel/src/session.rs — read when saving or reading turn and step metrics or plan checkpoints, estimating a mission worker, or interpreting limit share and gate results.
- docs/crates/core/src/secrets.md — encrypted env profiles, repository and checkout overrides — read when changing which environment a process or terminal receives.
- docs/crates/core/src/sessions.md — crates/core/src/sessions.rs, crates/core/src/sessions — read when changing mission creation, session membership, worktree provisioning and recovery, or how a member's comparison base is saved.
- docs/crates/core/src/sessions/acceptance.md — core, kernel and Review acceptance modules — read when changing session acceptance, commit-message drafts, gate readiness, local merges or publishing an MR set.
- docs/crates/core/src/sessions/overlap.md — crates/core/src/sessions/overlap.rs, crates/kernel/src/workset.rs, crates/app/src/sessions/overview.rs — read when changing session overlap warnings or investigating which committed and working changes they cover.
- docs/crates/core/src/skills.md — crates/core/src/skills.rs, crates/kernel/src/skills.rs, crates/app/src/settings/skills.rs — read when asking where a session's skills come from, why a skill does not load (trust, a link inside, overridden by name), or how skills are copied into a session.
- docs/crates/core/src/watch.md — crates/core/src/watch.rs, crates/kernel/src/invalidate.rs — read when changing watches, status invalidation or watch warnings, or debugging missing, repeated or over-reported events.
- docs/crates/kernel/src/agents.md — crates/kernel/src/agents.rs, crates/app/src/settings/agents.rs — read when changing CLI checks, adapter installs, login or host agent settings.
- docs/crates/kernel/src/autofetch.md — background Git fetch, interval setting and repository errors — read when changing automatic fetch scope, scheduling or refreshes.
- docs/crates/kernel/src/calls.md — scoped calls, workset operations, forge and settings actions, ordered log streaming and loopback framing — read when adding a named call, routing a session edit or changing request cancellation.
- docs/crates/kernel/src/council/live.md — Council scheduling, teardown, scoped commands, Fix actions, mirroring and history — read when changing run ownership, record ordering or participant shutdown.
- docs/crates/kernel/src/forge.md — scoped merge requests, discussions, pipelines, jobs and logs — read when changing how forge views load, poll or send actions.
- docs/crates/kernel/src/host.md — crates/kernel/src/host.rs, crates/kernel/src/host, crates/kernel/src/workset/assembly.rs — read when adding a GraphQL field, changing a session's scope, assembling a session, running a check through `detached_act`, or debugging a refused query.
- docs/crates/kernel/src/inbox.md — crates/kernel/src/inbox.rs, crates/kernel/src/inbox, crates/app/src/sessions/overview/room.rs — read when changing messages between sessions, scoped inbox and group mirrors, worker reports, wake and its cap, a group's Stop or `watch`, or debugging a session woken too often, never, or in the wrong mode.
- docs/crates/kernel/src/proc.md — crates/kernel/src/proc.rs, crates/app/src/processes.rs — read when changing process definitions, run controls or remote process state and logs.
- docs/crates/kernel/src/pty.md — host PTY ownership, input, resize and attachments — read when changing shell or plugin TUI lifetime or streaming output.
- docs/crates/kernel/src/remote.md — crates/kernel/src/remote.rs, crates/kernel/src/remote/devices.rs, crates/kernel/src/activity.rs, crates/{core,kernel}/src/update.rs, crates/app/src/settings/updates.rs, owner socket, CLI and packaging/detached.service — read when changing remote mirrors, reconnect, host operation cancellation, pairing, TTY recovery, Linux host startup or host updates and restart.
- docs/crates/kernel/src/resource.md — crates/kernel/src/resource.rs — read when adding or changing a kernel Resource or Interest, or debugging a value that reloads too often or never (reload on status or head change, window activation, polling, stale data, Refresh button).
- docs/crates/kernel/src/session/plan_loop.md — crates/kernel/src/session/plan_loop.rs, crates/core/src/sessions/plan_loop.rs — read when changing plan dispatch, mirrored step progress, step reports, retry, startup recovery, commit verification, gate recording or generated STATE.
- docs/crates/kernel/src/session/resources.md — crates/kernel/src/session/resources.rs, crates/core/src/os/process.rs, the room and Working now — read when changing agent process sampling or how CPU and memory are shown.
- docs/crates/kernel/src/session/work.md — crates/kernel/src/session/work.rs — read when changing worker dispatch, its launch policy, checkout scope or final report.
- docs/crates/kernel/src/sharing.md — repository sharing and Council settings — read when changing how sharing loads, how an item is accepted or moved, or where Council settings are saved.
- docs/crates/kernel/src/waiting.md — crates/kernel/src/waiting.rs, crates/app/src/waiting.rs, crates/app/src/shell — read when changing Needs you, the Dock badge or waiting-first chat and session lists.
- docs/crates/kernel/src/workspace.md — workspace selection, repository and settings projections, navigation and dock identity — read when switching machines or applying a scoped status or settings snapshot.
- docs/crates/remote/src.md — iroh byte transport, endpoint keys, relay selection and allowlists — read when connecting a remote workspace, changing relays or diagnosing the active path.
- docs/crates/server/src.md — relay packages, TLS, enrollment, allowlist synchronization and temporary admissions — read when installing or operating an own relay or wiring the host and joining device to it.
