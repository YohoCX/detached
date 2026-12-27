---
checked: 2026-12-17
covers:
  - crates/core/src/skills.rs
  - crates/kernel/src/skills.rs
  - crates/app/src/settings/skills.rs
---
# core::skills

## Purpose

Finds the skills a session may get from a folder list in precedence order: the repo's store
(local, then shared), the repo's `.claude`, enabled consented plugins (`skills/<name>/SKILL.md`),
the user's Claude config dir, then `~/.agents`. Marks each trusted, disabled, broken or overridden,
reads skill text/files with bounds and hash checks, and copies one's files for a session's plugin.
Used by session start, the agent host tools and a repository's settings, Skills.

## Public API

- `BLOCK` (`"skills"`) holds `Config { agents, disabled }`: whether `~/.agents/skills` is read
  (default on) and the set of disabled skill keys (`Skill::key()`).
- `Source`: `Local`, `Shared`, `Project`, `Plugin`, `User`, `Agents`, in precedence order; `title()`.
- `PluginSource { id, name }`: identifies the plugin behind a `Source::Plugin` skill or folder.
- `Folder { source, plugin, path, on, present }`: one source as the serving filesystem sees it.
- `Skill`: name, source, `plugin`, folder, `description`, store/plugin `hash`, `trusted`, `disabled`,
  `error`, `overridden` (the source that loads instead); `loads()` is trusted, enabled, no error,
  not overridden.
- `Skills::load(core, repo)` / `Skills::load_in(core, workspace, repo)` return `Skills { folders, all }`;
  `workspace` adds workspace-scoped plugins, `repo: None` omits repo folders. `active()` yields the
  skills that load; `without_plugins()` drops `Source::Plugin` and recomputes `overridden` for
  restricted roles (`Verifier`, `Untrusted`, `Draft`, Council participants).
- `body(skill)`, `files(skill)`, `read_file(skill, path)` (bounded to `MAX_FILE_BYTES`, 64 KiB,
  hash-verified), `find(skills, query, name)` for `detached_read` and MCP prompts.
- `copy(skill, to)` writes a skill's files under `to`, built aside and renamed whole.
- Kernel: `skills::get(cx, scope, repo)`, reloaded on `On::Skills`, `On::Plugins` and repo status;
  `Scope::read_agents_skills(cx, on)` and `Scope::toggle_skill(cx, key, on)` save overrides.

## Flow

1. Store folders (`local/skills`, shared `skills`): an entry with a store item and a `SKILL.md`
   gets the item's hash and trust; an item that fails to open is listed untrusted with its error.
2. `<repo>/.claude/skills` is trusted when the repo's project trust is granted.
3. `<claude config dir>/skills` and `~/.agents/skills` (unless `agents` is off) are trusted.
4. Entries are read sorted by name, skipping `.detached-trash`; a folder without `SKILL.md` is
   not a skill. Non-store skills get an error if `store::read` refuses their files.
5. Each skill takes `overridden` from an earlier same-name skill that loads, and `description:`
   from `SKILL.md`'s front matter.
6. Session start passes every skill (`all`) in the spec; Claude's direct client copies those that
   load and the CLI does not read itself into a plugin, and turns off names the CLI would read
   itself that must not load.

## Gotchas

- Only a skill that loads overrides: an untrusted or broken one lets a later same-name one load.
- A special file inside a skill is an error. Links follow the CLI: in user and project skills any
  link loads and is copied as a link back to the original; a store item's links must be relative
  and stay inside it. On Windows a copied source (`Local`, `Shared`, `Agents`) with a link inside
  is an error.
- A store entry whose item opens but has no `SKILL.md` is skipped silently.
- `copy` checks the hash only for store items, refusing one changed since it was accepted; the
  plugin then leaves that skill out without an error.
- `description` is a line scan, not YAML: it strips quotes, nothing more.
- Session start and `detached-host` (`detached_read` and MCP prompts) exclude `Source::Plugin` for
  `Kind::Verifier`, `Kind::Untrusted`, `Kind::Draft` and Council participants.
- Session start ignores a load error and starts with no skills.

## Tests

- `crates/core/src/skills.rs` (a `Sandbox` with its own `CLAUDE_CONFIG_DIR`):
  `agents_skills_are_read_when_present_unless_turned_off`,
  `the_repo_s_skills_override_the_user_s_and_its_claude_folder_loads_once_trusted`,
  `share_then_make_local_round_trips_a_skill_and_its_copy`,
  `a_foreign_local_skill_asks_once_and_a_changed_shared_one_is_not_copied`,
  `links_load_as_the_cli_loads_them_and_a_store_skill_s_stay_inside_it` (unix).
- Kernel: `skills_and_folder_presence_follow_the_host` (`skills.rs`),
  `a_repo_s_skills_load_within_the_wait_for_the_owner_and_its_subject` (`host/tests.rs`),
  `skills_the_cli_does_not_read_itself_reach_it_as_a_plugin_and_an_untrusted_shared_one_not`
  (`session/tests/claude.rs`).
- `crates/app/tests/person/knowledge.rs`: the page's rows and toggle, here and on another machine.
- Run with `make check`.
