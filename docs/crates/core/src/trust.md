---
checked: 2026-12-11
covers:
  - crates/core/src/trust.rs
---
# core::trust

## Purpose
Decides whether an agent may load a repo's own agent settings: lists what they would run or grant
(hooks, MCP servers, allowed tools, env) and keeps the owner's yes to exactly those files in
`<config dir>/agent-trust.json`. A session shows no trust dialog, so this is the only gate.
Callers: `kernel::session` (a session's access and its watch), `kernel::chat` (the trust card),
`core::skills`, `core::council::run` (a subject's head), `core::sessions::plan_loop`. This is not a
Council subject's trust, which `council::marks` decides
(docs/decisions/2026-11-12-untrusted-read-only.md).

## Public API
- `Project { items, key, fingerprint, refused }`: one line per thing that would run or grant, the
  `key` to compare settings by (per file, its path and what it may run or grant in full: settings
  and `.mcp.json` as canonical JSON minus quiet keys, optional-layer files by git oid, front matter
  whole; not shown), the
  `<git oid> <path>` lines of the files read, and why an optional provider layer was not scanned.
- `Project::refuses(globs)`: the refusal that concerns a provider whose trust globs are `globs`.
- `project(env, repo)`: the scan of the working tree.
- `at(env, repo, sha)`: the same scan of a commit's blobs, without a checkout.
- `with_file(env, p, repo, rel)`: `p` plus an untracked file on disk (Council's
  `.claude/settings.local.json`).
- `trusted(config_dir, repo, p)`: nothing to trust, or the stored fingerprint equals `p`'s.
- `trust(config_dir, repo, p)`: stores `p`'s fingerprint for `repo`.
- `watch(tree, globs, changed)` → `Watch`: calls `changed` when a file the globs may name changes,
  while the `Watch` lives.
- `names(glob, rel)`: whether `glob` may name `rel` or a file under it (case-blind on macOS).

## Flow
1. `project` (`trust.rs:76`) reads `.claude/settings.json`, `.claude/settings.local.json`,
   `.mcp.json`, every `.md` under `.claude/skills`, `agents`, `commands`, and the optional layers
   `.codex`, `.agent`, `.agents`, `_agents`, `_agent` whole.
2. A layer with a link or over 1 MiB is skipped and listed in `refused`.
3. Each file is scanned: settings JSON by key, `.mcp.json` by server, Markdown and
   `.agents/skills/**/*.md` by front matter (`hooks`, `allowed-tools`, `mcpServers`,
   `permissionMode`); any other non-empty layer file is listed as `unparsed`.
4. The fingerprint is `git hash-object` of every file read, sorted by path.
5. `at` (`trust.rs:130`) lists the same roots at `sha` from the tree and reads blobs; a link
   outside the optional layers, or over 1 MiB in total, fails the scan.
6. Callers compare with `trusted`; a session also refuses to start when `refuses` names its
   provider, and `watch`es each tree it reads (see [kernel::session](../../kernel/src/session.md)).
7. `watch` (`trust.rs:392`) watches each glob's fixed folder (recursively when the glob goes
   deeper) and its parents, and adds folders created later.

## Gotchas
- `trusted` is true when `items` is empty, whatever the fingerprint; a quiet key (`model`,
  `$schema`, `outputStyle`, ...) or `permissions.deny`/`ask` adds no item.
- Any change to a file read, or a new one, changes the fingerprint and asks again.
- A fingerprint from `at` equals the checkout's when the files are the same, as both use git oids.
- On disk, links under `.claude` are followed; only the optional layers refuse links. At a sha,
  links are refused everywhere.
- A refusal blocks only providers whose trust globs read that layer (`adapters.rs` `trust:`;
  docs/decisions/2026-11-25-antigravity-acp.md).
- A settings file that does not parse becomes an item, so it needs a yes.
- `trust` holds a process-wide lock around read, change and rename of a uniquely named temp, so
  accepts in one process all land. Another process writing at once can still overwrite one (no
  file lock); the key is the repo string the caller passes.

## Tests
- `crates/core/src/trust.rs`: `lists_what_would_run_and_skips_what_runs_nothing`,
  `trust_holds_until_a_file_changes_or_appears`,
  `the_watch_sees_a_trust_file_in_a_folder_made_after_it_started`,
  `the_watch_names_trust_files_and_their_folders_alone`,
  `codex_s_project_layer_and_skills_are_trust_files_on_disk_and_at_a_sha`,
  `a_link_in_or_as_codex_s_layer_or_its_size_refuses_codex_alone`,
  `antigravity_layers_and_skill_scripts_are_trusted_without_leaving_the_repo`,
  `a_refusal_in_codex_does_not_mask_a_problem_in_agents`,
  `the_scan_at_a_sha_reads_blobs_and_refuses_links_and_size`,
  `accepts_at_once_all_land`.
- Run: `cargo test -p detached-core trust::`.
