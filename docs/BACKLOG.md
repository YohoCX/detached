# Backlog

Features after milestone 1, newest first.

| Item | Notes |
| --- | --- |
| Read-only projects | A project attached to a workspace as a knowledge base: kept fresh by fetch and pull, Detached's writes refused in core, agents' file tools denied. [Decision](decisions/2026-11-18-workspaces.md); not built. |
| Council per workspace | Runs recorded under the workspace, trust marks by workspace id instead of name. Waits for Council's place in missions ([decision](decisions/2026-11-27-missions.md)). |
| Council from the MR page and Files | Start a triage from an MR and a plan review from a Markdown file; today only Council's form and agents start them. |
| Claude's label | The provider still shows "Claude Agent"; recommended "Claude Code" in plain text, no logo. Waits for the answer to the owner's letter and the Commercial Terms ([decision](decisions/2026-11-16-claude-direct-connection.md)). |
| Vault: workspace and repo documents outside git, synced, published to Drive for NotebookLM podcasts | [Plan](plans/VAULT.md), [decision](decisions/2026-12-02-vault.md). |
| Keys for Cmd+4 through Cmd+8 | Candidates: Review, Overview, Chats, Terminal/Processes. Waits for the owner. [Decision](decisions/2026-12-01-text-size-keys.md) |
| Dotfiles shared between the desktop and a host | Open with the owner. Helps a new host feel like the Mac; hurts across OSes (paths, macOS-only commands), risks secrets, conflicts on two sides and writes outside repos. Recommendation: not in Detached; chezmoi or a dotfiles repo on both machines. |

## Antigravity

| Item | Notes |
| --- | --- |
| Mid-turn steering and background task stop | `agy acp` lacks mid-turn steering (`Caps.steer`) and background task listing/termination (`Caps.stop_task`); prompts queue until the turn ends. |
| Structured user questions (`AskUserQuestion`) and finer Always rules | ACP `session/request_permission` carries tool approval options only (`Ask.questions` stays empty) and `Always` matches the exact call input rather than command prefixes. |
| Per-model effort lists and context breakdown | ACP `configOptions` reports one session-level `thought_level` rather than per-model effort options, and `UsageUpdate` carries no category breakdown (`parts`). |
| External CLI history, model metadata and remote delete | `crates/acp/src/history.rs` lists only Detached-owned chats (no `agy conversations list`), leaves `Past.model` empty, and `agy acp` has no `session/delete` (`DeletePolicy::KeepExternal`). |
| Detached skills store forwarding | Pass Local/Shared store skills (`spec.skills`) to Antigravity sessions, matching the gap shared with Codex. |
| Untrusted Council isolation and default verifier/Fixes | Isolate untrusted Antigravity Council participants (separate home/`--settings` sandbox) and allow Antigravity as an automatic cross-provider verifier and Fixer. |

## Plugin system v2

Gaps between the v2 design and the 0.9.4 implementation ([decision](decisions/2026-12-17-plugins-v2.md)).

| Item | Notes |
| --- | --- |
| `[[secrets]]` for trackers, hooks, tabs, actions, schedules, and worktrees | `plugins.rs` injects `[[secrets]]` into `[mcp]` and `[docs]` daemons only; `[tracker]` (`docs/plugins/linear`) and `[[hooks]]` (`docs/plugins/slack-ci`) still read tokens from the login environment. |
| Shared `[tracker]` + `[mcp]` daemon and crash backoff | `[tracker]` currently requires its own `run` and uses `plugins::rpc::Pool` without sharing `[mcp]`'s process, crash backoff, or ring-log stderr wiring. |
| Remaining `detached-cli plugin` templates and test modes | `plugin new` supports `mcp` and `table` only (`hook`, `skills`, `tracker` skipped); `plugin test` tests `[mcp]` only (`--hook` errors, no `--tracker-smoke`). |
| `min_app` in `plugin.toml` | `min_app` is checked on catalog entries in `plugins/plugins.json`, not in `plugin.toml` manifests (which reject unknown keys). |
| Richer consent review details | The Settings › Plugins review prompt lists commands, `[mcp.binary]` URLs, and hooks, but does not yet list requested `[[secrets]]` names or enumerate `skills/` and `playbooks/` files. |
| `inbox` stdout output on `[[actions]]` | `[[hooks]]` routes both `notice` and `inbox` stdout JSON; `[[actions]]` and `[[schedules]]` parse `notice` only. |
| Optional `[ci]` external provider & Outline `find-docs` skill | Phase 3 read-only `[ci]` fallback and a bundled `skills/find-docs/SKILL.md` in `docs/plugins/outline/` are not shipped yet. |
| Signed catalog public key | `CATALOG_KEY` in `crates/core/src/plugins/catalog.rs` is empty and `plugins/plugins.json` is at serial `0` until the owner signs the catalog (`make plugins-sign` / `PLUGINS_SIGNING_KEY`). |
