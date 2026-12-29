# Backlog

Features after milestone 1, newest first.

| Item | Notes |
| --- | --- |
| Notice of native crashes on Windows | Crash markers and fatal signal capture run on macOS and Linux; Windows reports Rust panics alone. |
| An agent arranges the window by a word in the chat | It sees what is open, opens any page, list, file and tool with its place and size, runs any command of the app's own list and changes settings, in the window where the person writes; `detached-cli` gets the same acts. The owner's wish of 2026-12-26. |
| A Council goes on after the app is started again | On this machine it ends as `Interrupted` with its app; on another one, and after a limit, it goes on. |
| A merge conflict or the log of a failed job goes to the agent | Both are shown, neither can be handed over with a button. |
| A tab of the terminal strip begins with its repository | In a mission of several, two worktrees of one branch both read `banner`; the terminal over the page says it already. |
| Suggestions in a merge request are applied | A `suggestion` block is shown as code; the forge's write is missing in core. |
| Issues: a comment, a new one, a move that asks for fields | People can read, assign and move; the rest is open to agents alone. |
| Replace in files | Find in Files finds only. |
| Agents of any mission, workspace and machine find each other | Addresses, tags, `@` and `Link a mission`, the page Agents, a workspace closed to others ([decision](decisions/2026-12-22-agents-find-each-other.md)). |
| Machines paired with each other | One pairing gives the way back too: both ways, one way, access taken back ([decision](decisions/2026-12-22-settings-five-groups.md)). |
| Ports both ways, databases for missions, Docker of another machine | After the machines paired with each other ([decision](decisions/2026-12-22-ports-both-ways.md)). |
| A plugin for `.sql`; JavaScript, gRPC and WebSocket in the HTTP one | The next for files ([decision](decisions/2026-12-23-plugins-take-files.md)). |
| Old and new instructions of the agents compared | The same small missions on both: finished or not, questions, Councils, tokens. It spends limits and waits for the owner's yes. |
| Failed pipelines reach the agent by themselves | Now only an agent that called `watch` for the merge request hears of it. |
| A plugin's private files in a repository's Sharing | Share and Make local stand in the menu of the Files tree alone. |
| Missions of a laptop that is off reach another through a host | A device keeps the last record it read itself; two laptops never online together do not see each other's. |
| The phone gets messages in parts | It names no level in its `Version`, so a host sends it whole inboxes; it must read the parts and name level 1. |
| Usage of a machine that is off for every period | It keeps what the last period in sight had. |
| Needs you on a phone from a Mac host | A Mac host cannot send Needs you notifications to a phone; revisit when Detached has a mobile app. |
| Build profile knobs | `codegen-units`, `opt-level`, `lld-link` and `ruzstd` were proposed during the 0.10.0 maintenance; the owner has not chosen ([decision](decisions/2026-12-20-release-0.10.0.md)). |
| Split `crates/app` into crates | Proposed during the 0.10.0 maintenance for build times; open for the owner. |
| Chords for actions that have none | The 0.10.0 keys task proposed chords and applied none: the owner decides ([decision](decisions/2026-12-20-keymap-windows.md)). |
| Linux dev loop | `scripts/warm.sh` clones `target/debug` with `--reflink=auto` on Linux too (`make drive` already runs on Linux). |
| Council per workspace | Runs recorded under the workspace (trust marks already go by workspace id). Waits for Council's place in missions ([decision](decisions/2026-11-27-missions.md)). |
| Claude's label | The provider still shows "Claude Agent"; recommended "Claude Code" in plain text, no logo. Waits for the answer to the owner's letter and the Commercial Terms ([decision](decisions/2026-11-16-claude-direct-connection.md)). |
| Vault: workspace and repo documents outside git, synced, published to Drive for NotebookLM podcasts | [Plan](plans/VAULT.md), [decision](decisions/2026-12-02-vault.md). |

## Antigravity

| Item | Notes |
| --- | --- |
| Mid-turn steering and background task stop | ACP v1 has no inject or per-task stop request (`session/inject` is an open ACP RFD), so prompts queue until the turn ends; revisit when agy ships one. |
| Finer Always rules for Antigravity | Questions now arrive through ACP elicitation forms; `Always` still matches the exact tool call, as ACP `session/request_permission` carries no rule shape. |
| Per-model effort lists and context breakdown | ACP `configOptions` reports one session-level `thought_level` rather than per-model effort options, and `UsageUpdate` carries no category breakdown (`parts`). |
| External CLI history, model metadata and remote delete | `crates/acp/src/history.rs` lists only Detached-owned chats (no `agy conversations list`), leaves `Past.model` empty, and `agy acp` has no `session/delete` (`DeletePolicy::KeepExternal`). |
| Disabling agy's and Codex's own skills | Detached's skills reach Antigravity and Codex sessions, but neither has a skills override, so skills in `~/.agents/skills` stay on when disabled in Detached. |
| Untrusted Council isolation and default verifier/Fixes | Isolate untrusted Antigravity Council participants (separate home/`--settings` sandbox); until then Antigravity is kept out of an untrusted subject, chosen or not. Allow Antigravity as an automatic cross-provider verifier and Fixer. |

## Plugin system v2

Gaps between the v2 design and the 0.9.4 implementation ([decision](decisions/2026-12-17-plugins-v2.md)).

| Item | Notes |
| --- | --- |
| Shared `[tracker]` + `[mcp]` daemon and crash backoff | `[tracker]` currently requires its own `run` and uses `plugins::rpc::Pool` without sharing `[mcp]`'s process, crash backoff, or ring-log stderr wiring. |
| `min_app` in `plugin.toml` | `min_app` is checked on catalog entries in `plugins/plugins.json`, not in `plugin.toml` manifests (which reject unknown keys). |
| Optional `[ci]` external provider & Outline `find-docs` skill | Phase 3 read-only `[ci]` fallback and a bundled `skills/find-docs/SKILL.md` in `docs/plugins/outline/` are not shipped yet. |

## Lost when screens were built anew

What 0.10.1 could do and the owner [put off](decisions/2026-12-25-what-comes-back.md). The rest comes back in
[section K of 0.11.3](plans/0.11.3.md).

| Item | Notes |
| --- | --- |
| The commits of a mission in one list | The log and the merge request show them for one repository. |
| What a pull brings, before it runs | Only the number of commits. |
| Ready commands to install a relay of one's own | They stand in the docs, without the domain filled in. |
| A chat over a folder of repositories from its menu | `New chat` on Home is over all repositories of the workspace. |
