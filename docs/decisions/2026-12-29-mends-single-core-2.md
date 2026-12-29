# Jira markup and routing, unindexed docs, Windows commands and small mends

2026-12-29.

## Jira Cloud ADF keeps structure both ways

- Reading Jira Cloud issues dropped checklists, decisions, expand titles, status marks, dates, cards and media on
  screen and in agent briefs; writing flattened quotes, rules, tables and nested lists into one-line paragraphs.
- Decided: render those nodes on read (media as `alt` or `attachment`), print any `attrs.title` bold, and fall back
  to `render_inlines` when an unknown node starts with an inline child. On write (split to `markup/encode.rs` under
  the 800-line limit), emit `blockquote`, `rule`, outer-pipe `table` and `indent / 2` nested lists; inside a quote
  emit only paragraphs, lists and code so Jira Cloud accepts the ADF. Rejected: dropping unknown nodes; headings
  or tables inside quotes; borderless pipe tables (risks misreading prose with `|`).
- Rule: `crates/core/src/jira/markup.rs` (`render_block`, `render_inlines`) and `markup/encode.rs` (`adf_blocks`,
  `adf_table`, `adf_list`). Tests: `core jira::tests::no_words_of_an_adf_node_are_lost`,
  `quotes_rules_tables_and_deeper_lists_reach_jira_cloud_and_come_back`.

To look at: unknown nodes check only the first child with `is_inline` (mixed children can drop or flatten text), and
`date` reads `timestamp` only as a string. Tab-indented lists and borderless tables still flatten; `markdown_to_wiki`
still lacks quotes, rules and tables.

## Wiki fences split anywhere outside code and tables

- On Jira Data Center, `{code}`, `{noformat}` or `{quote}` sharing a line with text stayed raw, so a lone closer
  opened a code block over the rest of the issue; `{noformat:title=...}` was not recognized.
- Decided: `split_fences` puts `{code…}`, `{noformat…}` and `{quote}` on their own lines first, skipping `{{mono}}`,
  `|...|` table rows, open code blocks, and inline `{code}`/`{noformat}` with no later closer. `code_fence` strips
  `key=value` params; only the matching word closes a block, and an open block closes at EOF. Keeps the line loop
  simple without turning prose like "The `{code}` macro" into code. Rejected: blind splitting; a full wiki parser.
- Rule: `crates/core/src/jira/markup.rs` (`split_fences`, `code_fence`, `wiki_to_markdown`).
  Test: `core jira::tests::wiki_fences_are_known_wherever_they_stand`.

To look at: an unpaired inline `{quote}` still splits and quotes the rest of the text; the closer check can match a
literal `{code}` inside `{{mono}}` or a table row, and an unclosed `{code}` with text on its line stays raw.

## A Scrum board joins all of its active sprints

- A Scrum board with several active sprints showed only the first and pulled cards from other boards.
- Decided: fetch every active sprint via `/board/{id}/sprint/{sprint}/issue`, deduplicate by key, and merge several
  sprints into one `JiraSprint` naming them all with `None` dates (one sprint keeps its dates). The board-scoped
  route applies the board's filter and merging keeps wire and UI types unchanged without misleading dates.
  Rejected: changing `sprint` to a list across core, kernel, remote and UI.
- Rule: `crates/core/src/jira/board.rs` (`board_issues`).
  Test: `core jira::tests::a_board_shows_its_part_of_every_sprint_that_runs`.

To look at: active sprints are not paginated; merged ones keep the first `id`; Cloud plans `/rest/software/1.0`.

## Creating never guesses a tracker; reading tries every one

- With several trackers, a failed project fetch made issue creation silently target the first tracker; colliding
  prefixes stopped `get_issue` at 404, and 401/403 on one Jira account aborted lookup on the next account.
- Decided: `source_for_project` defaults silently only with one tracker; with several, an unknown project errors
  naming all trackers and any whose projects failed to load. `get_issue` and `tracker_transitions` try
  `ordered_sources` (mapped prefix first) and fall through on error; `for_issue` continues on 401, 403, 404 and
  transport errors. Creating in the wrong tracker is silent misrouting; reading across trackers is safe.
  Rejected: failing on a lone tracker when projects fail; continuing `for_issue` on 5xx.
- Rule: `crates/core/src/tracker.rs` (`source_for_project`, `get_issue`), `crates/core/src/jira/mod.rs`
  (`ordered_sources`), `crates/core/src/jira/client.rs` (`for_issue`). Tests:
  `core jira::tests::an_issue_is_looked_for_in_every_tracker_and_never_made_in_a_wrong_one`,
  `multi_account_routes_issues_across_accounts`.

To look at: `source_for_key` still returns the first prefix-mapped tracker on a collision without falling through;
`source_for_project` picks the first tracker if two own the same project; `for_issue` stops on 5xx from account one.

## Cloud Jira URLs drop browser paths; self-hosted URLs keep them

- Pasting `https://<site>.atlassian.net/jira/your-work` hid the email field, gave the wrong token link, and failed.
- Decided: `cloud_site` reads scheme and host before `/`, `?` or `#`; `site` strips the path on `*.atlassian.net`
  and keeps paths (minus trailing `/`) for self-hosted servers. `save_account`, `sign_in`, `stored_token` and
  `flavor_of` (including the Settings token link) all use it. Cloud sits at the origin while Data Center often
  uses a subpath like `/jira`. Rejected: stripping paths for all URLs.
- Rule: `crates/core/src/jira/mod.rs` (`cloud_site`, `site`, `flavor_of`).
  Test: `core jira::tests::an_address_out_of_the_browser_names_the_site_of_the_cloud`.

To look at: Cloud URLs with `:443` or a custom domain keep their path, as do Data Center URLs copied from an issue.

## Docs not named in the index still show on screen

- A repo with `docs/*.md` and a `docs/INDEX.md` in another format showed "No docs yet." with no hint why.
- Decided: `Docs::read` lists top-level `docs/*.md` not in the index as `Kind::Unindexed` under "Not in the index",
  and counts non-alphabetic `.md` index lines failing `entry` in `Docs.unread` for a warning banner. Unindexed docs
  stay out of `Docs::find` and `Docs::may_need` so agents keep the strict index contract. Rejected: loosening
  `entry` to guess covers or triggers; walking all subfolders; showing "Create index…" over an existing index.
- Rule: `crates/core/src/docs.rs` (`Docs::read`, `unread`), `crates/app/src/docs.rs` (`DocsApp::body`),
  `crates/app/src/docs/rows.rs` (`groups`). Tests: `person knowledge::docs_the_index_does_not_name_are_listed`,
  `core docs::tests::docs_no_index_line_names_are_listed_and_lines_not_understood_counted`.

To look at: docs in subfolders below `docs/` (outside `plans/` and `decisions/`) stay hidden; `unread` misses lines
starting with a letter and counts headings naming `.md`; no action is offered to repair an index in another form.

## Windows commands keep quotes, lines and batch chains

- On Windows, `os::shell` lost quotes and lines after the first on `cmd /C`; a process `.cmd` wrapper stopped after
  a `.cmd`/`.bat` tool and kept going in `%TEMP%` if `cd` failed.
- Decided: `os::shell` joins non-blank lines with `" & "` and runs `cmd /D /S /C` with outer quotes (`/S` strips
  only the outer pair). `processes::start_run` keeps its temp `.cmd` file (`portable-pty` quotes argv for the C
  runtime, breaking `cmd` quoting and `%VAR%`), adds `|| exit /b 1` to `@cd /d`, and passes lines through
  `called()`, prefixing `call ` before `&&`-separated `.bat`/`.cmd` tools found in `cwd` or `PATH`. Rejected:
  replacing the `.cmd` wrapper with `cmd /D /S /C`; switching `@cd /d` to `pushd`.
- Rule: `crates/core/src/os.rs` (`shell`), `crates/core/src/processes.rs` (`start_run`, `called`). Windows tests:
  `core os::session_tests::a_script_keeps_its_quotes_and_all_its_lines`,
  `core processes::tests::every_line_after_a_batch_file_runs`.

To look at: tests are Windows-only. Joining `os::shell` lines with `" & "` breaks `if`, `for`, `rem` and `^`;
`called()` splits only on `&&` (not `&`, `||`, `|`) and ignores `PATHEXT`; UNC folders still fail on `@cd /d`.

## Windows uses COMPUTERNAME and strips the OSC 7 drive slash

- On Windows, `host_name()` always returned `None` (pairing named every computer "My computer" and OSC 7 host
  matching failed), and `parse_osc7` left the leading `/` on `/C:/...` paths.
- Decided: `sys_hostname()` reads `COMPUTERNAME` on non-Unix and `host_name()` uses it when `$HOSTNAME` is unset;
  `parse_osc7` strips the leading `/` before `<drive>:` under `cfg!(windows)`. Avoids Win32 FFI and keeps Unix
  `/C:/...` paths intact. Rejected: `GetComputerNameExW` via FFI; stripping `/<drive>:` on Unix.
- Rule: `crates/core/src/os.rs` (`host_name`, `sys_hostname`), `crates/app/src/terminal/ghostty/pwd.rs` (`parse_osc7`).
  Test: `app terminal::ghostty::pwd::tests::a_drive_of_windows_stands_without_the_slash_of_the_uri` (host: none).

To look at: `COMPUTERNAME` is the 15-char NetBIOS name and can be unset in a stripped env (OSC 7 can reject a DNS
host); `sys_hostname` on Windows has no test, and `cfg!(windows)` checks the viewer's OS, not a remote host's.

## A Linux keyring without a default collection is unavailable

- On Linux with no default Secret Service collection, `keyring_status` reported `Available` while saving failed.
- Decided: `keyring_status` maps any `get_default_collection()` error except `Error::Locked` (including `NoResult`)
  to `KeyringStatus::Unavailable`. Status and writes must agree without a background poll opening a creation
  prompt. Rejected: creating the default collection inside `native::set`.
- Rule: `crates/core/src/accounts/store.rs` (`keyring_status`). Test: none (live D-Bus `SecretService::connect`).

To look at: untested against live D-Bus; Linux setups without a default collection stay unavailable until created.

## Small ones

- HTTP JSON colors map via `body[at].0` and `Painter::to` skips bad ends (`crates/plugins-native/src/http/read.rs`).
- Legacy adapter rollback checks `folder.is_dir()` when no hash exists (`crates/core/src/adapters/verify.rs`).

To look at: in `crates/plugins-native/src/http/parse.rs`, a `//` comment after a response handler on a JSON request
is still taken as a body line and sent; `verify_rollback` checks only the folder, not the adapter executable inside.
