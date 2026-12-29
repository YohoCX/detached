# File places, workspace folder paths, and cross-OS path names

2026-12-29.

## One parser for file places across links, terminal and search

Clicking `src/pay.rs:12:5` or `README.md:1-2` in an answer failed to open the file, `#L40` and `#L12-L20` links in
answers and Markdown pages opened at the top, terminal link detection missed ranges and `#L` anchors, and pasting
`src/main.rs:42`, a backslash path, or a full repository path into Go to File found nothing.

- One pure function splits a trailing line place (`:n`, `:n:m`, `:n-m`, `#Ln`, `#Ln-Lm`, `#LnCm`) with positive
  numbers only, leaving non-`file://` URLs with `://` and colons in filenames untouched.
- Agent links strip non-line `#` fragments separately after place parsing; repository and loose Markdown pages read
  only `#L…` anchors so colons inside page filenames stay literal.
- Go to File and Search Everywhere normalize pasted queries on the client: split the trailing place, strip a matching
  repository root with `any_path::inside_slashed` (narrowing the query to that repository), normalize `\` to `/` and
  leading `./`, and attach the line to each `Location`.

Why: one parser stops answers, pages, terminals, and file search from drifting apart, and normalizing search queries on
the client works with older remote hosts too.

Rejected: separate parsers per caller; parsing places inside `core::search::quick` on the host (older hosts would not
get it); adding a heading field to `Location` for cross-file Markdown headings (`Location` is serialized, sent over the
wire, and built across dozens of call sites).

Rule: `detached_core::links::split_place`, used by `markdown::policy::split_agent_line`,
`markdown::policy::anchor_line`, `terminal::links` (`strip_path_location` and remote `open`), and
`search::palette::items::file_query`.

Tests: `core::links::tests::split_place_parses_lines_columns_ranges_and_anchors`,
`markdown::policy::tests::agent_routes_remote_bidi_and_non_file_schemes_to_policy_while_keeping_file_lines`,
`terminal::links::tests::detects_path_line_ranges_and_hash_anchors`,
`search::palette::items::tests::file_query_splits_place_normalizes_slashes_and_strips_repo_root`, and person tests
`a_page_of_words_is_read_with_its_links`, `a_link_of_an_answer_opens_its_file`, and
`a_file_is_opened_by_a_part_of_its_name`.

To look at: cross-file Markdown headings (`guide.md#setup`) still open at the top because `Location` has no heading
field, and loose-to-loose links (`../notes.txt#L40` outside any repository) still open at the top because
`Doc::Loose(String)` carries no line.

To look at: pasting a full path whose parent uses a symlink spelling different from the workspace's stored repository
path will not match `any_path::inside_slashed` on the client.

## Normalize workspace folder paths and hide nested removals

Removing a repository added as its own folder while also sitting inside another added folder said it was off the list
while leaving it listed; relocating it did the same. Trailing separators in stored folder paths broke add, remove, and
solo-folder detection, while naive trimming turned `/` empty and `C:\` into relative `C:`.

- Workspace folder paths are normalized and matched with `any_path::trimmed` (keeping `/` and `X:\`) in
  `Settings::add_folder`, `AppState::remove_folder`, `AppState::relocate_repo`, and `repos::api::take_off`.
- When a removed or relocated solo folder is still inside another added folder (`any_path::inside`), the workspace
  removes the folder and excludes the repository. `Undo` adds the folder back and lifts the exclusion before restoring
  previously excluded children and read-only marks.

Why: one trimming rule keeps root paths valid and stops dead folders from lingering; pairing `RemoveFolder` with
`ExcludeRepo` (and `AddFolder` with `IncludeRepo` on `Undo`) makes nested solo removal behave as stated, including
against older hosts.

Rejected: `trim_end_matches(['/', '\\'])` (corrupts `/` and `X:\`); changing `util::in_folder` globally (existing tests
and callers rely on its empty-prefix behavior).

Rule: `detached_core::any_path::trimmed` and `any_path::inside` in `crates/core/src/settings.rs` and
`crates/app/src/repos/api.rs::take_off`.

Tests: `core::settings::tests::folder_paths_trim_trailing_separators_and_relocate_hides_nested_repo` and person test
`a_repository_leaves_the_list_and_comes_back`.

To look at: `crates/app/src/settings/workspace.rs:157` still filters excluded repositories against workspace folders
with local `Path::starts_with` instead of `any_path::inside`.

## Leave local terminal file clicks to the owner

Ctrl/Cmd-clicking a local file path like `/work/api/src/main.rs:42` in a terminal hands the bare path to the system
default program (dropping the line and refusing executable scripts), while the same click in a remote terminal opens a
Detached tab at line 42.

- Left local terminal link opening unchanged until the owner decides whether local file paths should open inside
  Detached (like agent links and remote terminals) or keep opening in the system default program.

Why: switching local terminal clicks from external programs to in-app tabs changes established user-facing behavior.

Rejected: routing local terminal clicks straight to `files::open_file_in` or `open_agent_link` without confirmation.

Rule: `crates/app/src/terminal/links.rs::open`.

To look at: decide whether Ctrl/Cmd-clicking a local file path in a terminal should open a Detached tab at the line
or keep handing the path to the system default program.

## Keep local home paths and shell commands off remote screens

Remote paths that matched this computer's home prefix displayed as `~/…` across repository, workspace, and worktree
removal screens, and Install/Log in tooltips in Installed agents showed this computer's shell syntax for another host.

- `util::shown_path(path, local)` shortens home to `~` only when `local` is true and trims trailing separators with
  `any_path::trimmed` otherwise; all scoped path displays (and excluded filtering via `any_path::inside` in workspaces)
  use it.
- Install/Log in tooltips format local shell commands only for local scopes; remote scopes show `Runs on <machine>`
  via `kernel::calls::Scope::called`, keeping `settings` independent of `remote`.

Why: remote screens stay truthful without sending host OS details over the wire or duplicating path helpers per view.

Rejected: parameterizing `adapters::installer`/`login` by remote OS; keeping private `display_path` helpers; reaching
from `settings` into `crate::remote` for the host name.

Rule: `crates/app/src/util.rs::shown_path`, `crates/app/src/settings/agents.rs::Page::buttons`, and
`crates/kernel/src/calls.rs::Scope::called`.

Tests: `only_this_computers_paths_are_shortened_with_home`, `an_agents_install_and_login_tips_match_its_machine`, and
`remote_display_path_strips_trailing_separators_except_roots`.

To look at: `crates/app/src/terminal/ghostty/pwd.rs::parse_osc7` strips `/` before a Windows drive letter only under
`cfg!(windows)` (asserted by `a_drive_of_windows_stands_without_the_slash_of_the_uri`); decide whether Unix clients
should strip it too for remote Windows shells. `detached.fish` was left untouched; verify on fish 3 if needed.

To look at: `crates/app/src/repos/list/rows.rs` still trims folders with `trim_end_matches(['/', '\\'])` instead of
`any_path::trimmed`.

## Small ones

- Council finding rows shorten paths with `util::folder_name` instead of `Path::file_name`, so Windows backslash paths
  shorten on Unix too (`crates/app/src/council/round/findings.rs::short_place`, watched by
  `short_place_uses_the_last_segment_for_unix_and_windows_paths`).
- HTML report transfer uses `os::canonical` and pushes `expected.path.split('/')` onto `path.parent()` in
  `core::report::chunk` so Windows verbatim paths keep `\`; the per-chunk `manifest()` check stays as a change guard
  (`reads_manifest_and_chunks_for_report_with_subfolder_image`).
- Linked worktree discovery normalizes nested branch names with `super::files::slashed` in
  `core::git::discovery::add_linked` (`linked_worktrees_under_nested_branches_keep_forward_slashes`).
- Windows CLI PATH checks in `core::owner::on_path` and `path_with` share `same_entry` (case-insensitive, trailing `\`
  trimmed on Windows; exact on Unix; `path_entries_match_case_and_trailing_backslashes_only_on_windows`).
- Windows `core::os::reveal_path` rewrites `\\?\UNC\` to `\\` only in Explorer's `/select` arg (`explorer_select_arg`),
  leaving `os::canonical` UNC paths intact, and `core::plugins` uses `os::canonical` instead of raw `canonicalize`
  (`explorer_select_arg_rewrites_verbatim_unc_paths`,
  `install_copies_the_folder_without_its_git_off_and_records_its_source`).
- Configured agent CLI paths expand leading `~/` or `~\` via `HOME`/`USERPROFILE` in `core::adapters::cli::find_cli`,
  keeping the setting as typed (`a_configured_cli_path_opens_a_leading_tilde_from_home`).
- Local Council `owner_findings` and `ready_fixes` resolve aliases across local workspaces via `View::local_key`
  (`owner_findings_match_symlink_aliases_across_local_workspaces_and_remote_windows`).
