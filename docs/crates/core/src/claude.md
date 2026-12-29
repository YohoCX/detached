---
checked: 2026-12-07
covers:
  - crates/core/src/claude.rs
  - crates/core/src/claude
---
# core::claude

## Purpose
Claude's direct backend: the user's own, unmodified `claude` over its stream-json interface, one
process per session, behind [core::backend](backend.md). Private to core; the kernel reaches it as
`backend::direct()` when the provider's launch is `Launch::Direct`. Why direct and not ACP:
docs/decisions/2026-11-16-claude-direct-connection.md and 2026-11-12-claude-own-cli.md.

## Public API
- `backend()` (crate-private, exported as `backend::direct()`): open, resume, past, transcript,
  delete, probe and reprobe. `caps()` has limits, `stop_task` and the trust paths it blocks mid-turn.
- `home(get)`, `config_dir(get, wsl)`: the CLI's home and config dir (`CLAUDE_CONFIG_DIR` or
  `~/.claude`) in a given env.
- `responder::Api` (also `testutil::api::Api`): a scripted Messages API on loopback; `serve`,
  `serve_on`, `requests`, `results`.

## Flow
1. `start` checks the start mode, builds the env (allowlist plus the manifest's names, claude.ai
   connectors off) and finds the CLI, here or in the WSL distro (`claude.rs:308`).
2. `start_in` checks the version against the floor and the catalog: old or blocked warns a chat
   with a note and refuses every other kind (`claude.rs:342`).
3. A resume reads the transcript before the CLI holds the file; unreadable sets `Opened.unread`.
4. Skills that load but the CLI does not read itself go into a per-session plugin `detached`; ones
   it reads but must not load are turned off by `skillOverrides` (`claude.rs:514`).
5. `flags` passes mode, setting sources, `--strict-mcp-config`, the `.env` deny, sandbox settings,
   tools by kind and `--session-id` or `--resume`, all again on a resume (`claude.rs:595`).
6. The process spawns (under the WSL leash in a distro); `initialize` registers the
   `ConfigChange` hook for a trusted chat and the host tools as an SDK MCP server.
7. Without `validate_choices` model and effort go as flags; with it they are set by control
   requests after init and fall back to the default when refused (`claude.rs:409`).
8. `Opened` goes out, then the history, then `get_usage` for limits (2 s at most).
9. A prompt samples limits before the turn and sends the user frame. Stream deltas become text and
   thought; assistant and user frames become tool calls and results (`claude.rs:1105`).
10. The CLI's control requests: `can_use_tool` becomes an ask card, `hook_callback` answers
    `ConfigChange`, `mcp_message` goes to the host tools on a thread of its own (the reader goes on;
    its `backend::call_ended` turns true when stdout ends, so a waiting call can give up), anything
    else gets an error.
11. `result` ends the turn: context usage, then limits, then `Event::Ended`. The context reply is awaited
    2 s (`CONTEXT_WAIT`); after that `Ended` goes without limits and a late reply only updates the usage.
12. Cancel sends `interrupt` and stops the tasks the turn started; a task started after it is
    stopped as it starts.
13. Drop closes on its own thread: interrupt if busy, stop tasks, close stdin, wait 2 s, TERM,
    `GRACE`, KILL. Stdout's end sends `Closed` when asked, else `Exited` with stderr's end.

## Gotchas
- An old or blocked CLI only warns a chat; the ACP client refuses an old one for every kind
  ([detached_acp](../../acp/src/lib.md)).
- Setting sources follow kind and trust (`sources`, `claude.rs:565`): a trusted chat reads
  `user,project,local` (a session chat no `local`), a verifier `user`, untrusted and drafts none.
- `Full` runs only for a verifier or a trusted chat (`may_run_full`), at start and on a switch.
- An untrusted participant is always sandboxed (`failIfUnavailable`, network on a strict
  allowlist) with tools `Read,Grep,Glob,Bash`; a draft gets no tools.
- The `.env` deny matches literal paths only: a mitigation, not a boundary.
- `ConfigChange` from project or local settings or skills is answered `block` and sends
  `Update::Trust`; the CLI keeps what it loaded and the kernel ends the session at the turn's end.
- Host tools run on the session's own pipes (`mcp_message`), allowed as `mcp__detached-host__*`;
  nothing goes in argv.
- A stdout line that is not UTF-8 is decoded lossily and counts as a stray line; only the end of
  the stream ends the reader.
- Frames are loose: unknown ones are skipped, a subagent's frames are dropped (they show as the
  parent's call). A request answered "unsupported" drops that piece for the session (`Lacks`).
- Non-JSON on stdout or a refused `initialize` means another protocol: the error names the
  terminal tab and the vetted floor with its installer.
- An "Always" key is the exact Bash command, or the tool and its whole input with sorted keys;
  `AskUserQuestion` takes none and its answers go back as `updatedInput.answers`.
- A rate-limit reset seen during a turn is attached only to that turn's failure.
- Transcripts live at `<config>/projects/<folder(cwd)>/<id>.jsonl`; `folder` copies the CLI's
  naming, cut at 200 with a JavaScript hash (`history.rs:112`). Unix lists by the real path and
  the given one.
- The list reads 64 KiB of a long transcript's head and tail only; a session without a title is
  not listed, as in the CLI.
- History follows `parentUuid` from the last message back to a compaction boundary on resume,
  and continues through `logicalParentUuid` with a compaction note when read-only; sidechains
  are skipped and parallel calls' results are kept (`history.rs:321`).
- Delete accepts only `[A-Za-z0-9-]` ids, never a path.
- The sandbox probe runs one Bash turn against the responder with a fake API key; it passes when
  the command ran and its write was denied. A pass is cached in `sandbox-probe` under a key of
  boot, CLI and sandbox helpers; `reprobe` drops it. WSL is not built; native Windows fails.
- Debug builds log every frame with `DETACHED_WIRE=<file>`.

## Tests
- `crates/core/src/claude/tests.rs` on `fake_claude`: e.g.
  `a_claude_below_the_floor_or_blocked_warns_a_chat_and_refuses_a_participant`,
  `the_host_tools_answer_on_the_session_s_own_pipes_with_nothing_in_argv`,
  `a_config_change_the_cli_reports_is_blocked_and_asks_for_a_trust_recheck`,
  `a_close_with_a_command_in_front_leaves_nothing_and_signals_term_before_kill`,
  `the_probe_passes_only_when_its_write_is_denied_and_reaches_its_responder_whatever_the_env`.
- `crates/core/src/claude/history/tests.rs`: e.g.
  `a_long_cwd_s_folder_is_cut_at_200_with_its_hash_and_lists_its_sessions`,
  `each_of_parallel_calls_has_its_result_though_one_alone_is_on_the_chain`.
- `a_probe_key_changes_with_the_boot_or_cli_version` in `probe.rs`.
- Kernel side: `crates/kernel/src/session/tests/claude.rs`.
- Run `cargo test -p detached-core claude::`; `make agent-test` runs the user's `claude` on a fake
  Messages API.
