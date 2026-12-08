# From shellio, second read

**Status (2026-12-09): candidates listed, the owner picks what to take.**

A read of shellio (dsbasko/shellio, MIT) at `c8100168`, after the
[first read](../decisions/2026-12-01-from-shellio.md). Since then shellio built session hosts
(P2.1), the keymap editor, a Linux check (PL.1) and a Linux terminal probe (PL.0). As a product it
is behind Detached (no terminal panel, agents, git or forge yet); it is ahead in the terminal
backend and in what its probes measured on GitHub, GitLab and macOS. Only places where its
solution beats ours are listed. MIT code may come into Detached with its notice.

## A. Working in shellio's code

| # | What | shellio | Detached | Cost |
| --- | --- | --- | --- | --- |
| 1 | Attaching a terminal | The host encodes its emulator's state and sends it before the live stream; attach works at any time | A new viewer replays the journal from offset 0 (`app/src/terminal/session.rs:394`); past 8 MiB or 8,192 changes the PTY can no longer be opened. Our viewer is libghostty-vt too, so `ghostty_snapshot_encode`/`decode` would do, with journal replay when snapshot versions differ | medium |
| 2 | A viewer that falls behind | Evicted, then reconnects with a fresh restore | `Unavailable`, stops for good (`session.rs:449`) | with 1 |
| 3 | Terminals surviving a crash or update | One `shellio-host` process per session, survives `kill -9` of the GUI and a bundle swap | Local and loopback PTYs live in the owner process. `packaging/detached.service` has `KillMode=mixed`, and `setsid` does not leave the cgroup: hosts need their own scope | large |
| 4 | Answers to VT queries | The host knows the theme: OSC 10/11/4, DA1 with Ghostty's identity, XTVERSION, 996, OSC 52 read, focus reports 1004 | `set_colors` only on the viewer (`view.rs:350`), so the host emulator answers OSC 10/11 with nothing and nvim guesses the background; no 1004 anywhere | small |
| 5 | PTY input queue | 256 KiB limit, a separate 64 KiB lane for host replies, explicit refusal | Unbounded `mpsc` (`kernel/src/pty.rs:109`); one blocked `write_all` holds back resizes and replies | small |
| 6 | Several clients on one terminal | Only the leader sets size and input | Last writer wins: iroh devices resize each other | small |
| 7 | Stopping processes | Identity by PID and start time; SIGHUP+SIGCONT before kill | SIGKILL by SID right after the child exits (`core/src/os.rs:289`), which may hit a reused SID | small |
| 8 | Keymap | Recording in the app, exact and prefix conflicts against the effective table, live reload, edits keep the file's formatting | `keymap.json` by hand; `bindings()` (`app/src/keymap.rs:279`) leaves both actions bound on a clash; reload needs a restart | medium |
| 9 | Single instance | A `flock` that is never deleted; the socket only hands off | Decided by binding the socket; two launches against a stale socket can race | small |
| 10 | Control API | `events --follow` with a cursor and a snapshot reset for a client that fell behind; stable exit codes (69, 74, 75); a fully sent mutation is never retried | GraphQL reads only, no event stream | medium |
| 11 | Dependency rules | The whole crate graph checked by a test | Partly: the seam scan in `core/src/backend.rs` and the kernel's `clippy.toml` | small |
| 12 | Linux check from a Mac | `make check-linux-docker`, run as non-root | CI only | small |
| 13 | Zig version | The build refuses another version | Not checked in `crates/app/build.rs` | trivial |
| 14 | libghostty-vt | 1.4.0 | 1.0.0, without the newer APIs | medium |

## B. Measured by shellio's probes; an assumption or a bug here

| # | What | The probe found | Detached |
| --- | --- | --- | --- |
| 15 | GitLab line comments | A position's base, start and head SHAs must come from one revision; CE silently moves an old-head note to the current head. Check the SHAs echoed back | Bug: fresh `base_sha`/`start_sha` with a stale `head_sha` (`core/src/forge/gitlab.rs:369`) |
| 16 | GitLab approve | `approve` with `sha` gets 409 once the head moved | Sends `{}` (`gitlab.rs:392`): can approve code the user never saw |
| 17 | GitLab request changes | `mergeRequestRequestChanges` works on CE Free | "unsupported" (`gitlab.rs:394`) |
| 18 | Batched review | GitHub's Create review with `comments[]`: one write per 200 comments | Diff Notes go to the forge one by one |
| 19 | Keychain after an update | A legacy-keychain item is bound to `cdhash`: the next version with the same requirement gets `errSecAuthFailed`, or likely a prompt on every release | `accounts/store.rs:213` uses the same API; the README says the same identity keeps access. Unchecked on a real update |
| 20 | Bundle swap | Atomic `RENAME_SWAP`, a journal and rollback on a failed health check, `codesign -R` | Two renames, no rollback, `codesign --verify` without a requirement (`core/src/update.rs:272`) |
| 21 | Process accounting | Session and group members counted too; an unreadable process marks the total partial | Children only; an unreadable child drops with its subtree (`core/src/os/process.rs:141`) |
| 22 | Terminal frames | Drawn on vsync, measured in refresh periods (raw compositor timestamps run up to 0.59 of a period late) | A fixed 16 ms timer (`kernel/src/blocking.rs:18`): about 62 fps at most, unmeasured |
| 23 | IME in the terminal | Mozc and ibus checked; a commit goes as typed text, not as a paste | No GPUI `InputHandler` anywhere in `crates/`; IME commits are likely dropped. A commit must not go through `keys::paste` |
| 24 | Terminal accessibility | Text readable over AT-SPI | No a11y role or text on the terminal view |
| 25 | Linux stand passport | OS, compositor, GPU and driver, refresh rate, scale and IME engines recorded with each run | Packages never started on a real desktop (TECHDEBT) |

## C. Only planned in shellio

26. Line history (`git log -L`) and comparing any two revisions; Detached has file history and
    Compare with Local.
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

Open: the owner picks the numbers. Picked items go to BACKLOG.md or TECHDEBT.md and a decision;
then this plan is deleted.
