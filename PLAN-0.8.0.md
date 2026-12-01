# Detached — 0.8.0 plan

The new design, missions (the chat as conductor, the plan loop) and remote (full access), on a fixed foundation; every
tech debt and backlog row done or dropped.

**Status (2026-12-01): released as 0.8.0. Phases 1–3, L1–L5, phase 5 implementation, phase 6 P1–P3 and phase 7
merged to main. The gate is green on main (fmt, clippy both ways, 1679 tests). P5 docs are done.
Left: P4, L6, the owner's checks on macOS and the installed home Linux host (spike B), and
the rest of spike A: the office ↔ home run went direct and reconnected after restarts on
both ends; reconnect after sleep and a long feed through the VPS relay remain.**

Decisions: [release](docs/decisions/2026-11-27-release-0.8.0.md), [missions](docs/decisions/2026-11-27-missions.md),
[remote transport](docs/decisions/2026-11-27-remote-transport.md), [Codex app-server](docs/decisions/2026-11-27-codex-app-server.md), [design](docs/decisions/2026-11-27-design-stillness.md), [Windows paused](docs/decisions/2026-11-30-windows-paused.md), [text size keys](docs/decisions/2026-12-01-text-size-keys.md), [agent cookbook](docs/decisions/2026-12-01-agent-cookbook.md). Remote details: [PLAN-REMOTE.md](PLAN-REMOTE.md).

## How the work runs

- Four tracks, one worktree and branch each: `080/foundation`, `080/design`, `080/missions`, `080/remote`.
- Agents by kind of task (the owner, 2026-11-30): core, kernel and protocol work on Codex `gpt-6.2-sol` high,
  UI and design on Antigravity `gemini-4-neon-high`; one task each in a fresh session, the
  CLAUDE.md code style in every prompt. Agents run `cargo check` before they answer (the owner, 2026-11-30);
  nobody runs `make check` or the tests until the end; agents write the tests with the code. The owner runs the gate once, then we debug.
- Order: phase 0 → phase 1 (with phase 2 alongside) → phases 3 and 5 → phase 4 → phase 6. The design is approved
  before shell code; `work` (M5) before the loop; F2–F4 before ⌘J, missions and R1.
- Estimates are scope (decision): items, files, repos, owner decisions.

## Phase 0: decisions and spikes

- **S0 decisions:** the three files above, and 2026-11-23's superseded line. Done.
- **S1 PLAN-REMOTE rewrite** for the one-process host and iroh. Done.
- **Spike A, transport (the owner):** `dumbpipe` from the office through n0's relays, then a small iroh client
  against `iroh-relay` on the VPS: direct or relayed, reconnect after sleep, throughput of a long feed.
  The first home-to-mobile measurements are in [PLAN-REMOTE.md](PLAN-REMOTE.md#network). The office run is left.
- **Spike B, the home Linux host (the owner):** the installed `.deb` starts; a night without a window under
  `systemd --user`; the keyring after a reboot (linger + own store key); a window handed to the running process.
- **Spike C, Codex `app-server`:** parity with `codex-acp` (permissions, modes, cancel, resume, history, usage).
  Go → task M14; no-go → F12 and TECHDEBT's Codex rows are fixed in ACP. Result: go. codex-acp 2.6.0 already
  runs `codex app-server` with `experimentalApi`, so direct drops a hop and the bun build; stable surface covers
  everything but background terminals and `requestUserInput` (experimental, used today through the adapter). First
  step: `core::codex` + `fake_codex`, one session end to end, codex-acp kept selectable until the ported tests pass.
  Decided go ([2026-11-27](docs/decisions/2026-11-27-codex-app-server.md)).

## Phase 1: foundation (`080/foundation`)

F1–F13 done and merged.

1. **F1 Quit keeps edits:** every quit path (updater restart, `cx.quit()`, the host's window close) asks Save /
   Discard / Cancel or saves drafts.
2. **F2 One process per data directory:** ownership taken before boot migrations; a plain second launch sends a
   new `Ask::Show`; last window closed no longer quits when the host runs windowless.
3. **F3 Stable ask ids:** asks keyed by an id the host makes, first answer wins, a stale id is refused
   (`kernel::Session::answer`, `replies`).
4. **F4 The full ask card:** the whole input, the workspace and checkout, and what Always would allow
   (`claude.rs:1411`).
5. **F5 Claude's permission mode validated** (`claude.rs:561`, `:784`).
6. **F6 Status loads ordered:** a load begun before `invalidate::status` cannot overwrite a newer one.
7. **F7 Restore and snapshot under the repo lock** (`core::api::restore`, `snapshot`).
8. **F8 A session's base fixed at creation** (`sessions::Member::base_ref`).
9. **F9 Teardown waits for each CLI's exit;** a woken turn waits for the mode ack (with a timeout).
10. **F10 The waiting index:** one kernel entity of every ask, ready Council fix and stale doc across sessions;
    ⌘J, Overview, the switcher, the Dock badge and R1 read it.
11. **F11 The run record:** per turn and per step: tokens, the actual model, duration, limit share, gate result;
    Council's participants write it too (closes "actual model not recorded").
12. **F12 Messages last:** groups and inboxes on disk; a worker's report kept before its notice; wakes for reports
    off the cap; ACP sessions woken (or after M14).
13. **F13 Small debts:** CLI probes killed by group, not pid; a refused watch shows a notice; nested repo names
    with `/` on Windows; Install to PATH from an AppImage links `$APPIMAGE`; the sandbox probe's pass keyed by the
    versions and boot; a rate limit's reset read where the backend gives one; a C crash leaves a marker the next
    start reports (systemd-coredump on Linux, the system report on macOS); a layout test for libghostty's hand
    declarations.

## Phase 2: design (`080/design`)

D1–D3 done and merged.

1. **D1 The canvas:** design agents draw "Stillness": monochrome at rest, color only
   for a signal; left rail (Overview, Review, Chats, Sessions, plugins, quota), Overview (Needs you, mission cards,
   dispatch), right rail (working now, events, processes), the session room (turns, group, commits; lenses Changes,
   Preview, Council and CI, Processes and Files), chat-only view; the file tree stays. Approved 2026-11-27 with the popups canvas
   ([design](docs/decisions/2026-11-27-design-stillness.md)).
2. **D2 Tokens and widgets:** the theme's tokens (spacing scale for the ~840 `px()`, a `syntax` block, one preview
   slot so a reload leaks nothing), new `ui/` widgets one commit each.
3. **D3 The shell:** the new layout on the kernel's entities; the in-window popups (mission peek, ask sheet,
   Quick Look, event popover, action toasts); the bottom-zone drop target; space under markdown h1/h2.

## Phase 3: missions (`080/missions`)

M1–M14 implementation done and merged.

1. **M1 New mission is a chat** in a new, empty session that shows only as its tab until it has a repo.
2. **M2 `detached_act` assembles a session:** repos and worktrees from the workspace, with a card.
3. **M3 The session chat** (replaces W5): its own folder, `--add-dir` per trusted repo, read scope the session.
4. **M4 Playbooks** as built-in `.md` with repo overrides: work, brainstorm / plan review (Council modes), loop.
   They tell the agent to estimate scope, never time.
5. **M5 `work`:** a worker with a brief in a session worktree, in the conductor's group, its report kept.
6. **M6 The gate:** a repo's check as a defined process, trusted subjects only, its output compressed for the
   agent (failures and their stack; the full log one read away).
7. **M7 Diff Notes to a chat.**
8. **M8 Acceptance per repo:** base, commit, gate and merge result each; push and an MR set over the session's
   repos (`api::create_mr`).
9. **M9 ⌘J "Needs you":** every session, answer in place, review actions; the Dock badge; the native "Needs you"
   HUD (`WindowKind::PopUp`).
10. **M10 Estimates:** scope from the agent, time and limit share from F11's record once five comparable runs exist.
11. **M11 Docs:** `docs::find` over decisions and plans, by text.
12. **M12 Overlap warning** between a session's worktrees and other sessions, committed changes included.
13. **M13 Agent comfort:** Restart on an exited agent; continue a chat in the terminal (`claude --resume`, `codex
    resume`); hibernate an idle chat after 30 minutes (not while it waits or runs a task); Antigravity transcript
    tool outputs.
14. **M14 Codex on `app-server`:** direct by default. `codex-acp` stays selectable pending the
    separate adapter removal.

## Phase 4: the plan loop (`080/missions`)

1. **L1 The runner:** one step at a time, fresh session per step, resume within a step; the brief (item and check,
   STATE, the previous report, branch and SHA, `may_need` docs); `report_step`; the gate; SHA check; record. Done.
2. **L2 STATE** generated from the record, in the git-dir store. Done.
3. **L3 Patience and limits:** stop when the diff hash or the failing set does not change twice; budget and hard
   stop; sleep to a known reset, else pause; chats first. Done.
4. **L4 Recovery:** the record written before dispatch, replayed on start; a landed commit verified once; a dirty
   tree kept on a backup ref and the step rerun. Done.
5. **L5 Trust:** trusted repos in orchestrator mode only; a step's tools `proc` and `report_step`; no push; no ref
   outside the stage branch moves; a trust change is a checkpoint. Done.
6. **L6 First run:** 5–10 core/kernel items with crate tests as the gate, one interrupted after its commit.

## Phase 5: remote (`080/remote`)

[PLAN-REMOTE.md](PLAN-REMOTE.md) covers full desktop access in 0.8.0. Implementation and
loopback coverage are merged. The owner's installed-host and office-route checks are left.

Items: RM1 call seam, RM2 workspace scope, RM3 mirrors and reconnect, RM4 resources and watcher, RM5 repos and
branches, RM6 git operations, RM7 history and search, RM8 file views, RM9 file saves, RM10 worksets, RM11 forge reads,
RM12 forge actions, RM13 accounts and settings, RM14 env and sharing, RM15 processes, RM16 chat ownership, RM17 chat
commands, RM18 Council runs, RM19 Fix and review, RM20 loop and messages, RM21 host PTYs, RM22 PTY reattach, RM23
agents and extensions, RM24 device authority, RM25 TTY recovery, RM26 host service, RM27 host updates, RM28 relay
service, RM29 iroh transport, RM30 packages, RM31 switcher and states, RM32 pairing sheets, RM33 remote settings and
setup, RM34 notifications, RM35 terminal tabs, RM36 docs and parity, RM37 port prediction.

## Phase 6: the rest and the release

1. **P1 Files:** markdown preview in a loose-file tab; image files open in a tab. Done.
2. **P2 Git:** auto-fetch (300 s, quiet); the smarter switcher (recent and waiting first, `!123`). Done (2026-11-30).
3. **P3 Plugins for DHP:** the manifest tables and TUI tabs DHP needs, the DHP plugin (`wt`, pg-dev, redis-dev as
   an environment provider), the env store's overrides it uses. Done.
4. **P4 Platforms:** start the Linux packages on a desktop and check a GitHub token pull.
   The first `adapters.yml` build remains open for the optional `codex-acp` backend.
5. **P5 Docs:** README, docs/releases/0.8.0.md, KEYMAP, plan statuses, CLAUDE.md's write list if it changed.
   Done (2026-12-01).
6. **Gate:** `make check`, `make smoke`, `make agent-test`, the owner on macOS and on the home Linux, the office Mac
   driving home over the relay. Then the debugging.
   2026-12-01: `make check` on e51aa8d7: 1696 passed, 2 failed (the remote workset test, also alone; the terminal
   test under load). The office Mac drove the home Linux directly. `make smoke` and `make agent-test` (26 passed)
   green on 0.8.0. The remote workset test raced the host's session list in the test itself; fixed.

## Phase 7: from shellio (`080/extras`)

[Decision](docs/decisions/2026-12-01-from-shellio.md).

**Status (2026-12-01): X1–X5 done and merged to main with remote support.**

1. **X1 Limits, one shape for every provider.** Core keeps the provider's reported windows and read times
   per account across chats and restarts. The rail and composer share `ui::quota_meter`, amber at 10 % left
   or less and dimmed after 30 minutes. The loop and run records use the same store. Done (2026-12-01).
2. **X2 Keep awake:** `core::os` holds an idle-sleep inhibitor while any session's turn runs or waits, window or
   not; Auto, On, Off in Settings; released on quit and on crash. Done (2026-12-01).
3. **X3 AI commit message:** in acceptance (M8), a one-shot agent call drafts the message from the staged diff; tied
   to HEAD and the tree OID, marked stale when either moves, never replaces typed text, cancellable. Done (2026-12-01).
4. **X4 Which-key and labels:** after a leader chord a quiet hint shows the next keys. In navigation,
   `f` puts two-letter labels on visible controls. Both use `keymap.rs` and are documented in
   docs/KEYMAP.md. Done (2026-12-01).
5. **X5 Agent resources:** CPU and memory per agent process tree (procfs on Linux, `proc_pid_rusage` on macOS),
   sampled cheaply, shown in the room and Working now. Done (2026-12-01).

## Triage: docs/TECHDEBT.md

| Row | Verdict |
| --- | --- |
| Quit outside Cmd+Q drops edits | F1 |
| Stale status load overwrites a fresh one | F6 |
| Session base resolved at read time | F8 |
| Codex setting with no answer holds prompts | M14, else an ack timeout in F9 |
| Timed-out CLI probes killed by pid | F13 |
| Stop on a Codex chat ends its session | M14, else stays as designed (drop the row) |
| Woken turn trusts the mode switch | F9 |
| Sandbox probe pass keyed by nothing | F13 |
| Rate limit reset not read | F13, L3 |
| Participant's actual model not recorded | F11 |
| Teardown does not wait for the CLI | F9 |
| Restore and snapshot without the repo lock | F7 |
| A refused watch is skipped silently | F13 |
| C crash leaves no report | F13 |
| libghostty C API declared by hand | F13 |
| Shell released over the bottom zone | D3 |
| Themes leave syntax colors to the kit; theme reload leaks | D2 |
| No space under markdown h1/h2 | D3 |
| Owner socket's Windows side never ran | paused with Windows ([decision](docs/decisions/2026-11-30-windows-paused.md)) |
| Packages never started on Linux | P4 |
| adapters.yml never built an adapter | still open for the optional `codex-acp` backend |
| Install to PATH from an AppImage | F13 |
| Nested repo names hold `\` on Windows | F13 |
| Token pull not checked against GitHub | P4 |
| Codex start crash on Linux | the debugging after the gate |
| WSL leash samples once a second; WSL skills assume `/mnt`; folder move with an open file on Windows; ConPTY by rote; Windows Stop leaves commands | paused with Windows: TECHDEBT's Windows section |
| FSEvents tests time out under load | drop: the machine, not the code |
| Zig 0.17 for Linux builds | drop: a build requirement, moves to the README |
| Plan limits from an experimental call | drop: no other source |
| Side-by-side wraps; diff loses scroll; line number colors; long markdown reload blocks a frame | drop: kit limits (#3819, #3670, #3695) |
| Terminal does not compose text | drop: Latin and Cyrillic layouts type |
| Tree order not quite `localeCompare` | drop |
| The rows that list Unix-only or macOS-only tests | stay: CLAUDE.md's register, not debt |

## Triage: docs/BACKLOG.md

| Row | Verdict |
| --- | --- |
| Antigravity transcript tool outputs | M13 |
| Dock badge | M9 |
| Restart an exited agent | M13 |
| Image and PDF viewers | P1 for images; PDF and CSV dropped (Mermaid shipped) |
| Global overview | F10, M9 |
| Smarter session switcher | P2 |
| Diff notes to a chat | M7 |
| Continue a chat in the terminal | M13 |
| Hibernate idle chats | M13 |
| Files and images in the prompt | shipped in 0.7.2: remove |
| Bots on the home host | the plan loop (phase 4): remove |
| Plugins from a folder; DHP plugin; Local env store, the rest | P3, as far as DHP needs |
| Auto-fetch | P2 |
| Browser for agents | drop |
| Several agent accounts | drop |
| Council calibration | drop: F11's record and M10 cover it |
| A free, committing agent on untrusted code; native Windows sandbox | drop |
| Theme editor; icon packs | drop |
| Density and a spacing scale | D2 |
| Plugin catalog; plugin install with account tokens; process plugins and host widgets | drop |

## Not in 0.8.0

Windows (paused, [decision](docs/decisions/2026-11-30-windows-paused.md)), the phone client, the floating mini monitor and the global dispatch hotkey, a preview of a dev server (Chrome or
wry), parallel steps inside a plan, a night batch, process
plugins, and everything dropped above.
