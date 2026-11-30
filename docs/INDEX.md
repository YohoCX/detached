# Docs index

One line per module doc: `- <doc> — <covered paths> — read when <trigger>.` Agents read docs
through the read tool's `docs(query)`, which routes by these lines; PLAN-AGENT-HOST §12 has the
layout.

- docs/crates/app/src/files/content.md — file tabs, image loading, loose Markdown — read when changing how files open or render in a tab.
- docs/crates/app/src/plugins.md — Settings, plugin dock tabs, commands, and terminal isolation — read when opening a plugin tab, confirming an action, or managing an install.
- docs/crates/app/src/search/palette.md — session switcher, dock recency, MR number search — read when changing switcher order, shortcuts or session lookup.
- docs/crates/core/src/crash.md — crates/core/src/crash.rs, crates/core/src/crash, crates/kernel/src/crash.rs — read when changing how crashes are recorded or reported on the next start.
- docs/crates/core/src/docs.md — crates/core/src/docs.rs, crates/kernel/src/docs.rs — read when changing how docs are indexed, routed, flagged stale or offered for an update after a turn, or a docs query that finds the wrong doc.
- docs/crates/core/src/host.md — crates/core/src/host.rs — read when changing the MCP server behind `detached_read` and `detached_act`, the actions (finding, verdict, done, proc) and their JSON schemas, or how tool errors reach the agent.
- docs/crates/core/src/inbox.md — crates/core/src/inbox.rs — read when changing message storage, the persisted groups, or the on-disk report format.
- docs/crates/core/src/plugins.md — manifest formats, consent, scopes, CLI actions and environment providers — read when authoring a plugin or debugging command refusal or provisioning.
- docs/crates/core/src/run_record.md — crates/core/src/run_record.rs, crates/kernel/src/session.rs — read when saving or reading turn and step metrics, or interpreting limit share and gate results.
- docs/crates/core/src/secrets.md — encrypted env profiles, repository and checkout overrides — read when changing which environment a process or terminal receives.
- docs/crates/core/src/sessions.md — crates/core/src/sessions.rs, crates/core/src/sessions — read when changing session membership, worktree provisioning and recovery, or how a member's comparison base is saved.
- docs/crates/core/src/skills.md — crates/core/src/skills.rs, crates/kernel/src/skills.rs — read when asking where a session's skills come from, why a skill does not load (trust, a link inside, overridden by name), or how skills are copied into a session.
- docs/crates/core/src/watch.md — crates/core/src/watch.rs, crates/kernel/src/invalidate.rs — read when changing file watches, status invalidation or watch warnings, or debugging missing or repeated events.
- docs/crates/kernel/src/autofetch.md — background Git fetch, interval setting and repository errors — read when changing automatic fetch scope, scheduling or refreshes.
- docs/crates/kernel/src/council/live.md — crates/kernel/src/council/live.rs — read when changing Council scheduling, participant shutdown, or the order of run teardown.
- docs/crates/kernel/src/host.md — crates/kernel/src/host.rs, crates/kernel/src/host — read when adding a field to `detached_read`'s GraphQL schema, changing what a session or review may see or do, or debugging a read query that returns null or is refused.
- docs/crates/kernel/src/inbox.md — crates/kernel/src/inbox.rs, crates/kernel/src/inbox, crates/app/src/sessions/overview/room.rs — read when changing messages between sessions, worker reports, groups, wake and its cap, a group's Stop or `watch`, or debugging a session woken too often, never, or in the wrong mode.
- docs/crates/kernel/src/resource.md — crates/kernel/src/resource.rs — read when adding or changing a kernel Resource or Interest, or debugging a value that reloads too often or never (reload on status or head change, window activation, polling, stale data, Refresh button).
- docs/crates/kernel/src/waiting.md — crates/kernel/src/waiting.rs, crates/app/src/waiting.rs, crates/app/src/shell — read when changing Needs you, the Dock badge or waiting-first chat and session lists.
