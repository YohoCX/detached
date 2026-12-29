# Guards, repository trust and plugin secrets

2026-12-29

## Command guard: real paths, whole scripts and strictest risk

Agents bypassed the guard with `../`, symlinks, letter case, Windows paths, `cmd`/`powershell` wrappers or negative
group PIDs; compound commands offered `Always` when one part always asks; absent containers still asked.
- Guarded paths (`settings.json`, `agent-trust.json`, `plugin-secret-hosts.json`, `made.json`, secret files) use
  `os::real` and case-folding on macOS and Windows. Compound commands drop `Always` when any part forbids it and
  join all distinct reasons.
- On Windows, path backslashes stay intact, program names drop case and `.exe`/`.cmd`, `cmd /c` and `powershell`/
  `pwsh` (including `-EncodedCommand` and `.ps1`) unwrap, and `taskkill /IM` looks up PIDs via `tasklist`.
  `kill -N` / `-- -N` checks group members via `pgrep -g`; `-1` asks as stopping all; `0` stays free. Absent
  containers, volumes and compose projects ask nothing (if Docker cannot be queried, or for databases, it asks).
Why: one real path and the strictest part must decide the call while ordinary scripts stay quiet. Rejected: lexical
normalization alone (misses symlinks); asking on `kill 0` or absent containers (breaks routine cleanup scripts).
Rule: `asks::command::real`, `Scene::written`, `Guard::check`, `Parser::windows_shell`, `process::stopped`,
`Scene::foreign`, `Scene::idle`.
Tests: `asks::tests::its_own_rights_always_ask`, `secrets_and_machines_always_ask`, `another_spelling_asks_too`,
`always_is_offered_only_when_every_part_may_be_allowed_for_good`, `stopping_a_program_asks_unless_it_is_its_own`,
`an_ordinary_day_asks_nothing`, `asks::shell::tests::a_script_is_read_down_to_its_commands`,
`a_path_of_windows_is_read_whole`.
To look at: `taskkill /IM` has no test; `docker compose` ignores a file's `name:`, so an older project of that name
can pass as the mission's own; `kill` is skipped on Windows because Git Bash PIDs differ from OS PIDs.

## Read-only repositories: refused by the guard and closed in menus

Full-mode or ACP agents wrote to read-only repos; excluding an outer repo disabled the guard on an added nested
repo; worktrees, Commit Log, Issue chat and Start a Council still offered write actions.
- `Guard::refuses` rejects file edits and shell writes inside a read-only repo without asking across modes and
  OSes; reads, `git fetch` and fast-forward `git pull` stay free.
- `knowledge::excluded` (shared with `repo_defaults::listed`) keeps an added folder inside an excluded repo in its
  workspace. Worktrees carry `read_only`; `New mission here` maps a worktree to its main repo; `Log::menu`,
  `chat::compose`, `ask_agent_for_issue` and `council::run::look` refuse or omit writes on read-only repos.
Why: read-only is a workspace contract, and UI and core need one membership rule. Rejected: prompting on writes;
expanding Windows Bash deny lists in `claude.rs` (`Guard::refuses` handles both path styles without blocking reads).
Rule: `Guard::refuses`, `only_read::Scene::refuses`, `knowledge::excluded`, `council::run::look`, `chat::compose`,
`pages::new_work_over`.
Tests: `asks::tests::a_repository_that_is_only_read_is_read_and_not_written`,
`session::tests::owner_asks::what_is_only_read_is_written_in_no_mode`,
`knowledge::tests::a_repo_added_inside_an_excluded_one_is_only_read_as_its_row_says`,
`refuses_every_write_kind_on_read_only_repo_and_allows_fetch_and_fast_forward`,
`person::knowledge::a_repository_that_is_only_read_takes_no_work`,
`person::issues::an_issue_is_not_asked_about_where_nothing_is_written`.
To look at: agents in Full mode that send no asks (Antigravity) cannot be held by `Guard::refuses`; `claude.rs`
keeps older Bash deny rules that also block reads like `cp <docs>/a .`; `menus::folder` leaves Read only unchecked
on an empty folder; the Council picker still lists read-only repos until `run::look` fails; multi-repo issue chat
picks the first writable checkout without asking.

## Repository trust: missions, strict front matter, retries and watches

Mission chats never showed trust cards; quoted front-matter keys or `.MD` bypassed scanning; `Not now` locked Codex
and Antigravity chats; pressing Trust stopped a running turn; recreating `.claude`/`.codex` broke Linux watches.
- `Chat::check` scans writable mission checkouts one by one; accepting saves trust on the main repo when its
  `Project::key` matches, so worktrees inherit it. `Chat::saw` ignores `Not now` for `RepoTrust::RequireTrust`;
  `Chat::review_settings` uses `Session::end_after_turn` so active turns finish first.
- `trust::front` strips a BOM, unquotes keys and marks non-plain top-level lines unparsed; `trust::is_markdown`
  ignores case. `trust::watch_all` drops removed or renamed paths on non-macOS so recreated folders are re-watched.
Why: odd syntax must fail closed, trust must carry across worktrees, and Trust must not abort active work.
Rejected: a YAML crate (flagging non-plain lines is dependency-free); keying trust on worktree paths alone.
Rule: `trust::front`, `trust::trusted_worktree`, `trust::watch_all`, `chat::settings::untrusted`, `Chat::saw`,
`Chat::review_settings`.
Tests: `trust::tests::front_matter_is_read_as_the_agent_reads_it`,
`the_watch_sees_what_changes_in_a_folder_deleted_and_made_again`,
`person::asks::what_the_repository_of_a_mission_runs_waits_until_it_is_trusted`,
`an_agent_that_needs_trust_asks_until_it_has_it`, `what_a_repository_runs_waits_until_it_is_trusted`.
To look at: `the_watch_sees_what_changes_in_a_folder_deleted_and_made_again` was red on Linux; `trust::at` matches
`.claude` case-sensitively in commits while macOS and Windows load `.Claude`; odd valid YAML may flag as unparsed.

## HTTP plugin: separate caller and env state, env-scoped hosts, confined files

An agent's `client.global.set` steered a person's Send or carried a dev token to prod; secret-host approvals ignored
environments; `requests`/`send` read arbitrary paths or `.git`; body files sent raw secrets unasked.
- `http::server::States` separates `person` and `agents` `State` maps, each keyed by `(repository, environment)`.
- Secret-host approvals are keyed and prompted as `NAME of env`, invalidating un-scoped entries. For agents,
  `Prepared::find_written` scans URL, headers and body against all environments' secrets so raw values ask too.
- `tools::requests_file` canonicalizes paths and allows only `.http`/`.rest`; `run::body_path` stays in the repo
  root and refuses `.git/**` except `.git/detached`.
Why: person and agent runs are separate trust boundaries, and an approval belongs to one environment. Rejected:
letting env files override `client.global.set` (scripts rely on refreshing tokens for the next request).
Rule: `http::server::States`, `host::send::whose`, `Prepared::find_written`, `tools::requests_file`, `run::body_path`.
Tests: `http::tests::what_a_person_s_answer_kept_is_neither_an_agent_s_nor_of_another_environment`,
`agents_list_requests`, `a_body_file_stays_inside_the_repository`,
`plugins::host::tests::a_yes_is_for_one_environment_and_a_secret_asks_however_it_is_written`.
To look at: old `plugin-secret-hosts.json` entries without ` of <env>` will prompt once and prompt wording changed;
`http__requests` still reads `.http`/`.rest` outside the workspace by absolute path; `body_path` relies on
`find_written` for in-repo files, which skips lowercase words and secrets under 8 characters.

## HTTP secrets: valid JSON, trimmed values, form encoding, Basic auth and names

Hiding a numeric secret broke JSON answers; trailing spaces leaked secrets; form values were unencoded; colons in a
password broke `Basic user pass`; names like `db_pass` defaulted to the public file.
- `redact::quote_marks` quotes unquoted `⟦name⟧` marks in valid JSON answers; `Redactor::new` also hides
  `value.trim()` when trimmed differs and is at least 8 characters.
- `fill::Scope::form` encodes non-secret `key=value` values (leaving `{{secret}}` for `host::send::fill` and
  whole-pair vars intact). `fill::basic` inserts `:` in `Basic user pass` before filling. `sounds_secret` adds
  `pwd`, `credential`, `cookie`, `jwt`, `passphrase` and word matches `pass`, `auth`, `pin`, `session`.
Why: redaction and filling must keep valid wire formats and hide obvious secret names with low noise. Rejected:
re-serializing parsed JSON bodies (loses key order and large numbers).
Rule: `redact::quote_marks`, `Redactor::new`, `fill::Scope::form`, `host::send::fill`, `fill::basic`, `sounds_secret`.
Tests: `plugins::host::tests::an_answer_stays_json_and_a_value_is_hidden_without_its_line_end`,
`a_secret_in_a_form_arrives_as_it_is`, `http::tests::sends_bodies_as_their_type_wants`,
`a_name_and_a_password_stay_two_whatever_is_in_them`,
`files::form::variables::tests::a_name_that_sounds_like_a_secret_is_hidden_at_first`.
To look at: trimmed redaction skips 4-7 character secrets; `only this time` values still count as secrets with
Secret off; query values with `&`, `#` or spaces do not warn; `sounds_secret` inspects names only, not headers.

## Plugin secrets are redacted at every pipe and RPC boundary

Plugin secrets leaked in JSON-RPC and MCP errors and in `Output.stderr` shown in toasts and app logs.
- `pipe::without_secrets` redacts `Error::Other` for `rpc::Daemon` and `mcp::Server`; `run::execute_timed` and
  `execute_hook` spawn via `Proc::spawn_redacted`.
Why: redacting at the pipe and reply seam covers every caller once. Rejected: redacting only in logs or toasts.
Rule: `plugins::pipe::without_secrets`, `plugins::run::execute_timed`, `plugins::run::execute_hook`.
Tests: `plugins::rpc::tests::what_a_plugin_refuses_with_has_no_secret_in_it`,
`plugins::tests::what_a_failed_command_says_has_no_secret_in_it`.

## Core decides whether a repository check may run

The UI checked workspace trust alone, showing Run buttons that failed or hiding them on trusted branches.
- `sessions::acceptance::row` sets `Row::barred` from `marks::require_in`; the screen shows that reason in place
  of Run and reloads when repository settings change.
Why: branch marks, remotes and forks belong in core. Rejected: copying `marks::require` in UI (drifts, lacks git).
Rule: `sessions::acceptance::row`, `sessions::mission::acts::can_run_check`.
Tests: `person::panel::a_check_that_may_not_run_says_why`, `checks_run_where_agents_may_work`.

## Small ones

- Pipeline Run sheet drops `(scope, repo)` from `left` on success so dismissed secrets do not return (`pipelines.rs`).
- Untrusted Council `denied` adds `$CODEX_HOME/{auth.json,sessions}`, `.local/share/keyrings` and `kwalletd`.
- `acp::history::antigravity_log` accepts only ASCII alphanumeric and `-` conversation IDs, blocking `..` traversal.
- `git::files::literal_name` is shared by Hide and Undo so filenames with spaces or globs unhide cleanly.
- `git::clone` allows dot-named repos (except `.` and `..`) and requires an absolute destination folder.
- `git::log` passes `-F` for `--grep` and `--author` so literal `[` or `\` never fail as regexes.
To look at: `kwalletd6` is not on the Council deny list; `git::testutil::hook` writes hooks directly (possible Linux
`Text file busy`); the full `person` suite ran before the last two commits (`panel`, `knowledge`, `files` re-ran).
