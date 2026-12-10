---
checked: 2026-12-07
covers:
  - crates/core/src/adapters.rs
  - crates/core/src/adapters
  - scripts/adapter-build.sh
  - scripts/adapters-sign.sh
  - .github/workflows/adapters.yml
---
# core::adapters

## Purpose
The provider manifests (`CLAUDE`, `CODEX`, `ANTIGRAVITY`), the `agents` settings block, the signed
adapters catalog and its installs under `data/adapters/<name>/`, and the checks of the user's own
CLI. Callers: `kernel::agents` (catalog checks, installs, the Agents page; see
[kernel::agents](../../kernel/src/agents.md)), `crates/acp` and `core::claude`/`core::codex` at
session start, the chat's terminal resume. Why signed in CI: docs/decisions/2026-11-17-catalog-signed-in-ci.md.

## Public API
- `Provider` and `PROVIDERS`: launch (`Direct`, `AcpAdapter`, `AcpCli`), repo trust, CLI name and
  floor `min_cli`, login, installer, passed env, trusted globs, modes and their wire names.
- `Config` (block `BLOCK = "agents"`): CLI paths, enabled providers, `codex_acp`, `council`;
  `backend(p)` picks Codex's direct backend unless `codex_acp`.
- `Catalog { serial, adapters, cli }`, `Entry`, `Artifact`, `CliRule`; `entries(name, app)` newest
  first for this app and `target()`; `entry(name, version)`; `auto(...)` the update to install.
- `fetch(url, key, data)`, `stored(data)`; `CATALOG_URL`, `CATALOG_KEY`, `COOL_DOWN` (3 days).
- `install(data, entry, cancel, progress)`, `rollback(data, name)`, `installed`, `exe`.
- `check_cli(p, entry, v)` (adapter in use), `check_own_cli(p, catalog, v)` (a CLI driven without
  one): `Cli::Ok`, `Old(need)`, `Blocked`.
- `find_cli`, `cli_version[_until]`, `login_status`, `login`, `installer`, `resume_command`.

## Flow
1. `adapters-<name>-<version>` tag on main: `adapters.yml` checks the package pin, builds with
   `scripts/adapter-build.sh` per target and publishes a prerelease with the archives and `entry.json`.
2. `plan` lists releases on main whose `entry.json` the catalog lacks; `sign` (environment
   `adapters`) adds them, runs `scripts/adapters-sign.sh` (serial + 1, minisign), checks every
   artifact's size and sha256, commits to main and uploads to the rolling `adapters` release.
3. `fetch` gets `adapters.json` and `.minisig`, verifies against `CATALOG_KEY`, refuses a serial
   below the stored one, then replaces `data/adapters/catalog.json`.
4. `auto` takes the newest entry past `published + COOL_DOWN` only when an adapter is installed and
   the entry is newer than both kept versions (`adapters.rs:475`).
5. `install` refuses a name no provider's adapter has, streams the artifact while hashing, checks
   size and sha256, unpacks into a temp folder and renames it to `<version>/` (`adapters.rs:572`).
6. `installed.json` gets `current` and `previous`; `prune` deletes every other version.
7. `rollback` swaps `current` and `previous`.
8. At session start the CLI is found and probed with `--version`; an adapter launch checks the
   entry in use, `AcpCli` and Claude check the catalog's `cli` rules.

## Gotchas
- A provider's floor always holds: `min_cli` in the catalog only raises it.
- `stored` reads the catalog without its signature; a serial equal to the stored one is accepted.
- `unpack` refuses links, absolute or `..` paths, and any file named a provider's CLI
  (`claude`, `codex`, `agy`): Detached never ships one.
- An existing `<version>/` folder is reused without a new download or check.
- `find_cli`: a configured path that is not a file finds nothing (no PATH fallback); PATH entries
  that are not absolute are skipped; `~/.local/bin` is the last try.
- Probes clear the env and pass only `proc::env(provider.env, …)`. One past its deadline (5 s for
  `login_status`) kills its process group; `cli_version` without a deadline waits 10 s; the error names the CLI.
- Codex on the direct backend checks only its floor: no catalog rule applies to it.
- Removing an entry takes deleting its line and its release, or `plan` adds it back.
- The committed `adapters/adapters.json` must parse as a `Catalog`.

## Tests
- `crates/core/src/adapters.rs`: `a_signed_catalog_lists_this_platforms_newest_entry_first`,
  `a_bad_signature_or_an_older_serial_is_refused_and_the_stored_catalog_stays`,
  `a_wrong_size_or_sha256_is_refused_and_leaves_nothing`,
  `an_entry_leaving_its_folder_is_refused_and_leaves_nothing`, `no_claude_cli_is_downloaded_or_shipped`,
  `a_version_inside_its_cool_down_does_not_auto_install`, `an_entry_outside_min_app_and_max_app_is_ignored`,
  `two_versions_sit_side_by_side_and_rollback_points_at_the_kept_one`, `a_cancelled_install_leaves_nothing`,
  `the_min_cli_check_refuses_a_cli_below_the_entry_or_the_floor_and_a_blocked_one`,
  `the_committed_catalog_parses`, `the_host_never_opens_the_login`, `a_timed_out_probe_kills_a_descendant_holding_its_pipe`.
- `crates/core/src/adapters/testutil.rs`: `Fixture` serves a catalog signed by a test key.
- `crates/core/src/claude/tests.rs`: `a_claude_below_the_floor_or_blocked_warns_a_chat_and_refuses_a_participant`.
- Run: `cargo test -p detached-core adapters::`.
