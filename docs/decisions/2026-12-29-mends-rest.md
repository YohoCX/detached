# Terminal links, working directories and background checks

2026-12-29

## Local terminal paths follow the rule of links in an answer

Clicking a local path with a line number in a terminal opened another program at line 1, or refused an
executable script in a repository, while the same click in a remote terminal opened a tab at that line.

Decided: a click, menu open, or hint on a link in a local terminal calls `files::open_local_link` with
the shown text and the terminal's folder. Web addresses and unsafe targets go through the link policy.
Repository files open in a tab at their line when the workspace is local, documents outside a repository
open in their default program, and all other files are shown in the file manager. An executable is never
started by a click.

Why: one rule covers both chat answers and local terminals, keeps line numbers, and opens scripts in the
editor instead of running or refusing them.

Rejected: routing local terminal paths through `files::open_file_in`, which would open loose tabs for
files outside repositories instead of matching answer links; keeping `util::open_link_as` for bare paths,
which drops `:line` and leaves the app.

Rule: `files::markdown::policy::open_local_link` and `terminal::links::open`.
Test: `a_file_path_in_a_shell_opens_at_its_line` in `crates/app/tests/person/shells.rs`.

To look at: a local terminal opened beside a remote workspace treats local paths as external (opened if a
document, else revealed) instead of opening a local tab in the remote workspace. Also, local paths now go
through `open_agent_link`'s percent-decoding, matching answer links.

## Terminal drawing reads the 2 s look; closing asks anew

Drawing terminal tab titles and the hidden-running indicator queried OS processes synchronously on the
screen thread when a shell had no prompt marks.

Decided: drawing (`Session::running`, `Session::running_command`, `Session::work`, `TerminalDocs::title`,
`TerminalDocs::running`) reads only shell marks and the state kept by the existing 2 s `Ptys::look` task
in `kernel::pty::shells`, with no second timer. Closing (`DocKind::running_now` via `Session::work_now`
and fresh `told`) still asks the local process table anew so a just-started command is not lost. `install`
also starts `watch` when restored broker shells are already present.

Why: keeps tab rendering off the OS process APIs without adding another timer or weakening close prompts.

Rejected: adding a second timer on `Session` (redundant with `Ptys::look`); relying on the kept state
when closing (would miss a command started within the last two seconds).

Rule: `Session::work` / `Session::work_now` in `crates/app/src/terminal/session.rs` and `TerminalDocs` in
`crates/app/src/terminal/mod.rs`.
Test: `drawing_reads_kept_work_while_closing_asks_the_system_anew` in `crates/app/src/terminal/mod.rs` and
`closing_a_tab_ends_its_conpty_session_and_its_child` in `crates/app/tests/terminal.rs`.

To look at: on plain shells without prompt marks (such as Windows PowerShell or `/bin/sh`), a tab's
title and hidden-running dot can now trail a newly started command by up to 2 s while closing still asks
immediately. The Windows test was updated to check `tab.close` immediately and wait for `Session::running`.

## Small ones

- `parse_osc7` in `crates/app/src/terminal/ghostty/pwd.rs` strips the URI's leading `/` before a Windows
  drive prefix (`detached_core::any_path::is_drive`) on every OS, so a Windows terminal viewed from Unix
  does not get `/C:/...`; watched by `a_drive_of_windows_stands_without_the_slash_of_the_uri`.
- To look at: the fish 3 OSC 7 script in `crates/app/src/terminal/shell/fish/vendor_conf.d/detached.fish`
  was left unchanged because fish's `string escape --style=url` is expected to leave `/` unescaped; verify
  on fish 3 if a report appears.
