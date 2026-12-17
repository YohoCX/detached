# Plugin skills

2026-12-17, owner decision.

- A plugin folder can bring skills under `skills/<name>/SKILL.md` with sibling files, in the same
  format as `.claude/skills`, with no `plugin.toml` change. A plugin that brings `skills/` (or
  `playbooks/`) requires the same folder-hash consent as one that runs commands; only a themes-only
  plugin is consent-free, and any file change revokes consent until reviewed again.
- Plugin skills form `Source::Plugin` in `core::skills`, below the repo's sources (`Local`,
  `Shared`, `Project`) and above the user's (`User`, `Agents`). Only enabled, consented, unshadowed
  plugins count; workspace-scoped plugins apply only in their workspace and take precedence over
  global plugins.
- Settings › Skills lists plugin skills with their plugin's name and provides per-skill on/off
  overrides stored in the `skills` settings block. Turning a skill off hides it from every provider
  and MCP read.
- Every provider (Claude, Codex, Antigravity) can discover and read active skills through
  `detached-host`: `detached_read` exposes `skills(query, name)` across the session's sources along
  with `Skill.plugin`, `Skill.body`, `Skill.files` and bounded `Skill.file(path)` (64 KiB cap), and
  `detached-host` also serves them as MCP prompts (`prompts/list`, `prompts/get`) for non-step
  sessions.
- Plugin skills reach chat, mission and worker sessions only; `Kind::Verifier`, `Kind::Untrusted`,
  `Kind::Draft` and Council participants receive none in session skills, `detached_read` or MCP
  prompts.
- Claude sessions also receive active plugin skills natively through the existing per-session
  `--plugin-dir` copy (never `--add-dir`, with per-skill hash verification) and `skillOverrides`
  without relaxing `--setting-sources` or repo trust rules.

Rejected: a mandatory `skills` field in `plugin.toml` (duplicates the folder layout and adds
boilerplate); Claude-only delivery (leaves Codex and Antigravity without plugin skills); separate
MCP server or backend-specific prompt forwarding (every backend already forwards JSON-RPC MCP calls
to `detached-host`).
