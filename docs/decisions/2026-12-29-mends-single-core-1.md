# Core mends: repositories, skills, council, search, updates and processes

2026-12-29

## Repositories keep their settings when hidden, re-added or moved
Putting a read-only repo back made it writable, re-adding or cloning over an excluded path left it hidden, and Locate
dropped its settings. Decided: `exclude_repo` keeps read-only entries (pruned only on folder/workspace removal),
splitting a read-only folder keeps excluded siblings read-only, `add_folder`/`clone_repo` clear covered exclusions, and
`relocate_repo` copies read-only, accounts, remote, exceptions and env values in one edit while keeping old keys for
other workspaces; Undo still sends `SetReadOnly` for 0.11.3 hosts. Rejected: restoring read-only only in Undo, or
deleting old keys on move. Rule: `AppState::relocate_repo`, `Settings::add_folder`, `knowledge::set_read_only`.
Test: `a_repository_taken_off_the_list_comes_back_as_it_was`, `a_repository_found_elsewhere_keeps_what_is_set_for_it`,
`person::repos::a_repository_leaves_the_list_and_comes_back`.
To look at: `Relocate` is wire level 2 so Locate fails on 0.11.3 hosts; old account/remote keys stay on the old path.

## Codex and ACP sessions get Detached's active skills
Skills and toggles had no effect in direct Codex or Codex ACP. Decided: `skills::selected` picks active, trusted,
enabled, non-overridden skills outside `~/.agents/skills`; direct Codex gets `skills::index` in `developerInstructions`
(via `detached_read`), and every ACP agent gets staged copies. Rejected: marking Codex unsupported, or staging for
direct Codex. Rule: `skills::selected`, `skills::index`, `codex::instructions`, `acp::skills::stage`.
Test: `codex_is_told_of_the_skills_it_does_not_find_itself`, `codex_gets_the_skills_too`.
To look at: Codex always loads `~/.agents/skills` itself so Detached toggles cannot turn them off (Settings does not
warn); `skills::selected` skips `~/.agents/skills` for all ACP agents, and Codex without `spec.tools` gets no index.

## A verifier's note stays beside its finding and goes to Fix
Refined and rejected findings hid the verifier's words, and Fix worked from the uncorrected body. Decided:
`Finding.said` (serde default, omitted when empty) shows the note in the round view and Flow; `Found::told` appends
"The verifier: <said>" to `body` for Fix and `detached_read`. Rejected: overwriting `body` or adding a schema field.
Rule: `Found::said`, `Found::told`, `State::run`. Test: `what_the_verifier_wrote_is_shown_and_told_to_the_fix`.
To look at: the asker summary (`council::live::summary`) still lists only titles without verifier notes.

## Questions hash into their task folder and show their own words
Different questions normalized to the same 40-char ASCII folder collided into one task and hid each other. Decided:
`run::task_of` appends 8 hex chars of SHA-256 to `Over::Question` when sanitization or truncation changes it; list, tab
and header show the question via `finding::name_of`. Rejected: hashing branches/docs (would split existing histories).
Rule: `council::run::task_of`, `app::council::finding::name_of`. Test: `a_question_is_argued_by_several`.
To look at: branches (`feat/a` vs `feat-a`) and documents (`a/b.md` vs `a-b.md`) are still unhashed and can collide.

## Council maps findings across file renames
Renaming a file made `git diff --no-renames` emit `/dev/null`, marking findings Fixed and passing Fix re-checks; paths
with `\` or `./` mismatched git. Decided: on `+++ /dev/null`, `track::map` follows renames with `-M --diff-filter=R`
and diffs the blobs; `brief::git_path` normalizes paths at intake and lookup. Rejected: blocking Fix on deleted files.
Rule: `council::track::map`, `council::brief::git_path`. Test: `a_finding_goes_with_its_file_to_another_name`.
To look at: default `-M` (50%) misses a heavy-rewrite rename; `track::map` strips `./` directly, not via `git_path`.

## Regex search at a revision uses Detached's matcher
Stock macOS git lacks PCRE, so `git grep -P` failed on regex Find in Files at a rev (brace globs and CRLF `$` were
already mended by `globs`, `Mask`, and `.crlf(true)`). Decided: `regex_at_rev` filters masked blobs `<= 8 MiB`, loads
batches (256 files / 8 MiB) via `tree::blobs`, and runs `grep_regex`; plain text keeps `git grep -F`. Rejected: falling
back to `git grep -E` (breaks regex parity across platforms and revisions).
Rule: `search::find::regex_at_rev`. Test: `regex_means_the_same_in_the_tree_and_at_a_rev`.
To look at: files over 8 MiB at a rev are silently skipped by regex search; cancel checks run between batches only.

## Updates: RPM installs, host-service restarts and per-profile downloads
Linux `.rpm` installs at `/usr/bin/detached` looked like `.deb` and broke remote updates; updating a macOS host service
opened a plain window without `--host-service` or its env vars; two profiles in `/tmp` deleted each other's packages.
Decided: `Install::current` checks `/var/lib/dpkg/info/detached.list` (`Deb` vs `Rpm`), both share `packaged()` and
never download in place, and non-`.deb` hosts tell the person to update there. `relaunch` uses its own process group
(`os::group`), `mac::start_again` runs `launchctl kickstart` for `--host-service`, and AppImage/packaged keep the flag.
Packages download to `data_dir/updates` (not `cache_dir`, which profiles can share) and clear >24 h `/tmp` leftovers.
Rejected: downloading to `cache_dir`, or running `dpkg` without checking package ownership.
Rule: `Install::current`, `update::relaunch`, `mac::start_again`, `kernel::update::init`.
Test: `a_deb_or_rpm_never_downloads`, `a_download_left_behind_is_cleared_and_a_fresh_one_stays`, `settings::updates`.
To look at: macOS host restart has no automated test and assumes the standard launchd job; any non-`.deb` binary at
`/usr/bin/detached` becomes `Install::Rpm`, and multi-arch dpkg `.list` names are not checked.

## Aborting panics clear SIGABRT so their report stays newest
A Rust panic into `extern "C"` or double-panic wrote a report, then `SIGABRT` wrote `native-pending` and covered it
with a bare signal-6 stub on restart. Decided: on Rust's aborting-panic messages, `crash::save` resets `SIGABRT` to
`SIG_DFL` via `leave_abort`; other aborts still record. No `sigaltstack` was added as std gives threads one already.
Rejected: suppressing `SIGABRT` whenever `SAVED` is true (would hide unrelated later aborts).
Rule: `crash::save`, `crash::native::leave_abort`. Test: `an_abort_after_a_panic_leaves_the_panics_report_the_newest`.
To look at: depends on std's exact panic message prefixes (fragile on `panic=abort` or wording changes); Windows still
has no native crash capture (`SetUnhandledExceptionFilter` was not added).

## Archiving a mission marks only the chats it took along
Bringing back an archived mission (or Undo) restored chats archived earlier. Decided: `Entry.with_mission` (serde
default, omitted when false) marks live chats archived by `archive_session`; `unarchive_session` restores only marked
chats, or all when none are marked (0.11.3 compatibility). Rejected: deriving archive state without per-chat flags.
Rule: `chat_index::archive_session`, `unarchive_session`. Test: `a_mission_brings_back_only_the_chats_it_took_along`.
To look at: if every chat was manually archived before the mission was, none get `with_mission` and all come back.

## Git plugin updates respect pinned commits and diff binaries and playbooks
Checking updates on a commit-pinned plugin offered an older tag, and pre-update diffs hid binaries and playbooks.
Decided: `pick_target` rejects hex commits (`>= 7` hex) as pinned, reports missing revs as gone, and offers only newer
tags; `git/diff.rs` adds `[binary]`/`[mcp.binary]` and `playbooks/` to `ManifestDiff`. Rejected: adding a revision-kind
field to settings (inferred for existing installs), or diffing themes and settings (they execute nothing).
Rule: `plugins::git::pick_target`, `plugins::git::diff::diff_plugin`.
Test: `an_update_is_only_what_is_newer`, `manifest_diff_reports_commands_secrets_hooks_mcp_and_skills`.
To look at: a deleted `>= 7`-hex branch looks like a pinned commit; a deleted semver branch falls through to tags.

## Open process lines show after 500 ms and update in place
Prompts without a newline stayed hidden forever and never matched readiness. Decided: a `"process lines"` thread emits
`Output::Open` after 500 ms of silence (redacted, `mask_tail` hides partial secrets, readiness checked), and `Proc::on`
replaces the open last line in place; `pty.rs` is untouched. Rejected: flushing every chunk (flickers and splits
UTF-8/secrets) or adding stdin replies to the page. Rule: `Lines::show_open`, `processes::run::drive`, `Proc::on`.
Test: `a_line_not_ended_is_shown_redacted_and_again_when_it_ends`, `a_question_is_seen_before_its_line_ends`.
To look at: the Processes page still has no way to type an answer to a prompted process.

## Mission overlap checks only paths both missions touched
Missions from different `main` commits falsely conflicted on `main`'s changes and snapshotted disjoint dirty worktrees.
Decided: `overlap::meet` checks touched path/ancestor overlap (both names of renames) before snapshotting or running
`git merge-tree`; `check_pair` strips `~<rev>` and keeps only conflicts on shared paths. Rejected: rebasing both
worktrees onto `main` (costly and alters merge results). Rule: `overlap::meet`, `overlap::check_pair`.
Test: `sessions::overlap::tests::a_mission_on_a_newer_main_is_not_told_of_what_main_changed`.

## Usage days follow the viewer's local clock
"Today", custom dates and day charts cut at UTC midnight with no label. Decided: `day_start_ms` binary-searches
`os::local` for each day's start (exact across 23/25 h DST days); `Scope::usage` converts periods via `Period::of_here`
to `Period::Custom` (known to 0.11.3 hosts), and `merge_reports` re-buckets returned `turns` on the viewer's clock.
Rejected: a UTC offset wire field (breaks 0.11.3 and DST ranges) or merely printing "UTC".
Rule: `usage::day_start_ms`, `Period::of_here`, `merge_reports`.
Test: `days_go_by_the_clock_of_this_computer`, `another_machine_is_asked_for_the_days_of_this_one`.
To look at: older hosts returning aggregated `by_day` without `turns` still merge under the host's day keys.

## Task receipts live on each task beside the compatibility set
Retrying a multi-task edit with a duplicate `receipt` pushed `None` into `ids`, breaking relative `after: [-1]` and
re-notifying the lead. Decided: `Task.receipt` (serde default, omitted when none) sits beside `List.receipts` (kept for
0.11.3); retries resolve the existing task's ID and skip `owner_news`. Rejected: turning `List.receipts` into a map.
Rule: `tasks::edit::apply`, `tasks::edit::owner_news`. Test: `a_call_made_again_links_to_the_task_it_made_before`.
To look at: if a receipt's task was removed (or made by 0.11.3 without `Task.receipt`), relative `after` still fails.

## Small ones
- Claude steered turns sum result usage in `State.spent` (`a_steer_carried_past_a_result_adds_to_the_turns_usage`).
- Council `parse_mode`/`parse_role` turn `\r\n` into `\n` (`a_file_with_windows_line_ends_reads_the_same`).
- `AgentTemp` closes `lease` before deleting its dir (`the_folder_goes_with_its_process_or_at_the_next_start`).
- Process PTY `\x1b[6n` reply is Windows-only (`a_run_that_asks_for_the_cursor_gets_no_words_typed`).
- `plugin test` resolves `{binary}` and forwards `cancel` (`a_plugin_that_ships_its_binary_is_tested_with_it`).
- `skills::index::has_links` checks dirs without reading bytes; store skills have no cap (`skills::link_tests`).
- `run_startup_chores` runs `assign_ids` first (`startup_chores_assign_workspace_ids_and_upgrade_repo_defaults`).
- MR Councils skip branch check; debates need >=2 finders (`only_sides_that_made_their_case_are_answered`).
- `Host::place_of` uses file's parent (`environments_merge_profiles_and_env_files_and_give_only_names_of_secrets`).
To look at: on Windows ConPTY `\x1b[1;1R` still writes on the PTY read thread; `AgentTemp` cleanup is only proved on
Windows; Issue, Document and Question Councils still require an attached local branch.
