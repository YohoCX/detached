# Claude Code connects directly, behind the same interface as every provider

2026-11-16, the owner: "for now a connection of its own for Claude Code, and it uses the same
standard interfaces as any other AI agent in the client."

- Detached drives the user's own, unmodified `claude` over its stream-json interface, one process
  per session: no ACP adapter, no Agent SDK, no bun build, no download.
- One backend seam, `core::backend`. The kernel, the chat, Council, host tools, permissions, trust,
  the Agents page and the tests see a session, never a protocol. Three checks hold it: a private
  `core::claude`, `crates/app` not depending on `detached-acp`, and a source scan.
- A provider's manifest names its backend, so moving Claude elsewhere is that line and a backend.
- History comes from the CLI's own transcripts, read by a small tolerant reader that skips what it
  does not know and shows "history unavailable" rather than failing. Every past session shows,
  `claude`'s own in a terminal included.
- Claude's floor is in its manifest; a `cli` list in the signed adapter catalog can raise it and
  block versions. A scheduled job vets the floor and the latest `claude`.
- The ACP stack ships compiled in, with no feature flag ("build it, Codex is there").
- The label stays "Claude Agent" until Anthropic answers; the recommendation is "Claude Code" in
  plain text with no logo (docs/BACKLOG.md). The owner sent the letter to Anthropic; the Commercial
  Terms stay open.

Why:
- The spike's thirteen rows all worked against `claude` 2.1.325, and the adapter's costs went:
  `stop_task` with no JetBrains AIR declaration (which lost `rawOutput`, a read's text and an ask's
  kind), the `ConfigChange` block, the context breakdown and limits as fields, host tools on the
  session's own pipes with no listener or secret, one process and nothing to install.
- The terms (<https://code.claude.com/docs/en/legal-and-compliance>, 2026-11-16) allow "an end
  user … signing in to the unmodified Claude Code binary with their own Claude subscription,
  including where a platform hosts Claude Code", and do not tell the SDK from the CLI's own
  interface. The Claude Code name may be said in plain text, never in a product or feature name.

Risks, accepted: the protocol is Anthropic's own, unversioned and promised nowhere (`get_usage` is
experimental); the user's `claude` updates itself most days and a fix needs an app release, so a
break reaches users first, with `claude` in a terminal tab and the installer's floor version as the
way out; the transcript format is undocumented.

Rejected: the adapter with `isAirClient` patched (a modified third-party adapter on JetBrains's
private extension, the SDK still in the chain); the adapter without AIR (no background stop); our
own Agent SDK sidecar (a JavaScript process and a 100 MB download per user); Claude-specific calls
above the seam; the host's own log as history (only Detached's sessions would show).
