# From shellio, second read

**Status (2026-12-09): implementation in progress. The owner selected the findings for investigation and repair.**

A read of shellio (dsbasko/shellio, MIT) at `c8100168`, after the
[first read](../decisions/2026-12-01-from-shellio.md). Since then shellio built session hosts
(P2.1), the keymap editor, a Linux check (PL.1) and a Linux terminal probe (PL.0). As a product it
is behind Detached (no terminal panel, agents, git or forge yet); it is ahead in the terminal
backend and in what its probes measured on GitHub, GitLab and macOS. Only places where its
solution beats ours are listed. MIT code may come into Detached with its notice.

## A. Working in shellio's code

| # | What | shellio | Detached | Cost |
| --- | --- | --- | --- | --- |
| 1 | Attaching a terminal | The host encodes emulator state before the live stream | A hosted terminal can restore a compatible viewer from a snapshot after the journal rolls over. Within the journal the viewer can still replay from its offset | tested on Linux |
| 2 | A viewer that falls behind | Evicted, then reconnects with a fresh restore | On reattachment a compatible viewer gets the host snapshot and the offset for subsequent changes | tested with 1 |
| 3 | Terminals surviving a crash or update | One `shellio-host` process per session, survives `kill -9` of the GUI and a bundle swap | Local and loopback PTYs live in the owner process. `packaging/detached.service` has `KillMode=mixed`, and `setsid` does not leave the cgroup: hosts need their own scope | large |
| 4 | Answers to VT queries | The host knows the theme: OSC 10/11/4, DA1 with Ghostty's identity, XTVERSION, 996, OSC 52 read, focus reports 1004 | `set_colors` only on the viewer (`view.rs:350`), so the host emulator answers OSC 10/11 with nothing and nvim guesses the background; no 1004 anywhere | small |
| 5 | PTY input queue | 256 KiB limit, a separate 64 KiB lane for host replies, explicit refusal | Bounded user input and host replies, with independent resize delivery. The kernel PTY suite covers queue saturation | verified on Linux |
| 6 | Several clients on one terminal | Only the leader sets size and input | One viewer controls input and resize. Another viewer can take control explicitly. The hosted wire test covers leadership and legacy clients | tested on Linux |
| 7 | Stopping processes | Identity by PID and start time; SIGHUP+SIGCONT before kill | SIGKILL by SID right after the child exits (`core/src/os.rs:289`), which may hit a reused SID | small |
| 8 | Keymap | Recording in the app, exact and prefix conflicts against the effective table, live reload, edits keep the file's formatting | Settings records a shortcut, checks conflicts, applies it immediately and can reload external edits. Four UI tests passed on Linux | verified on Linux |
| 9 | Single instance | A persistent file lock; the socket hands off | Already implemented on Unix in `core/src/owner.rs`, with a concurrent-start regression test | done |
| 10 | Control API | `events --follow` with a cursor and a snapshot reset for a client that fell behind; stable exit codes (69, 74, 75); a fully sent mutation is never retried | GraphQL reads only, no event stream | medium |
| 11 | Dependency rules | The whole crate graph checked by a test | `core/tests/workspace_layers.rs` checks the workspace edges, including renamed and test-only dependencies | done |
| 12 | Linux check from a Mac | `make check-linux-docker`, run as non-root | Added a disposable Ubuntu container. Its checks run as an unprivileged user. The finished gate still needs validation on a Mac Docker host | in progress |
| 13 | Zig version | The build refuses another version | `crates/app/build.rs` checks the CI version before downloading or building from source | done |
| 14 | libghostty-vt | Shellio pins a Ghostty application revision labelled 1.4.0 | Updated the standalone library to 1.0.2, verified its signed release checksums and built it on Linux. Its 1.0.0 release also supports snapshots | Linux build verified |

## B. Measured by shellio's probes; an assumption or a bug here

| # | What | The probe found | Detached |
| --- | --- | --- | --- |
| 15 | GitLab line comments | A position's base, start and head SHAs must come from one revision. CE can silently move an old-head note to the current head | The client pins all three SHAs from the displayed diff and checks the position returned by GitLab |
| 16 | GitLab approve | `approve` with `sha` gets 409 once the head moved | Approve uses the displayed head on GitLab and GitHub. The forge tests cover a changed head |
| 17 | GitLab request changes | `mergeRequestRequestChanges` works on CE Free | The MR menu submits the GraphQL mutation and reports server errors |
| 18 | Batched review | GitHub Create review accepts an inline `comments[]` array | The Changes page can submit queued inline comments in a single review at the displayed commit. Drafts survive reopening the MR |
| 19 | Keychain after an update | A legacy-keychain item may be tied to the old `cdhash` | Updated the account fallback and signing documentation. Token access across a signed release still needs a real macOS update check |
| 20 | Bundle swap | Atomic `RENAME_SWAP`, a journal and rollback on a failed health check, `codesign -R` | Two renames, no rollback, `codesign --verify` without a requirement (`core/src/update.rs:272`) |
| 21 | Process accounting | Session and group members counted too; an unreadable process marks the total partial | Children only; an unreadable child drops with its subtree (`core/src/os/process.rs:141`) |
| 22 | Terminal frames | Drawn on vsync, measured in refresh periods (raw compositor timestamps run up to 0.59 of a period late) | The terminal coalesces redraws on the window's next frame. The refresh rate on a 95 Hz display still needs a timing measurement |
| 23 | IME in the terminal | Mozc and ibus checked, including text commit | The focused terminal shows preedit and sends committed text as typed bytes. The Linux regression covers a Japanese character with bracketed paste enabled. A native IME engine check is pending |
| 24 | Terminal accessibility | Text readable over AT-SPI | The terminal exposes visible text through AccessKit. On Fedora, an AT-SPI client selected the terminal tab in isolated KWin/XWayland and read the shell's marker line through the Terminal text interface |
| 25 | Linux environment report | OS, compositor, GPU and driver, refresh rate, scale and IME engines recorded with each run | `make smoke` generates `target/linux-qa/stand.txt`. The development build passed smoke on Fedora Wayland. Installed package validation is separate |

## C. Only planned in shellio

26. Detached now exposes line history from the editor and comparison of two selected revisions.
    Both flows passed in the Linux history UI suite.
27. Sending to an agent's inbox from a shell (`shellioctl msg`), so scripts can wake an agent.
28. Generations in agent addresses: a restarted agent does not get the old mail.

## On the owner's Linux machine

KDE Plasma on Wayland, scale 1, 2560×1440 at 94.89 Hz, no ibus or fcitx, Detached from
`~/.local/bin`.

- Hits now: 22 (the terminal draws about two frames in three at 95 Hz), 4 (nvim in a host
  terminal), 1, 2 and 5 (any long-running terminal), 3 (an update ends every terminal), 15–17 (not
  OS-bound).
- Linux, not hit here: 23 (needs Mozc to check), 24, 25 (this machine would be the first stand;
  shellio checked only GNOME at 50 Hz), 13.
- Elsewhere: 19 and 20 on the Mac; 12 not needed on Linux.

Suggested order: 22, 4, then 1 with 2 and 5; 15–17 alongside.

## Not taken

Prototype conformance through passports, autonomous execution with ralphex, a CLI for every
action, shellio's agent messaging (our inbox already does more), the GTK and DMA-BUF build.

## Decision

Track the remaining items here until their implementation or platform checks are complete.
