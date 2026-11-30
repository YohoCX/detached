# Detached — remote development plan

Detached stays on at home on a Linux machine, one process without a window; the owner drives it from a Mac at the
office, later from a phone. The agents, the repos and the logins never leave the home machine; every other device
is a client to it.

**Status (2026-11-30): full access and equal clients decided, relay choice and `detached-server` decided; the
rulings below predate them and get rewritten once the R1 scope is settled; nothing implemented; spikes A and B
pending.**

Decisions: [2026-11-23-remote](docs/decisions/2026-11-23-remote.md) (equal owner, whole chats first, access changes
at home only), [2026-11-27-remote-transport](docs/decisions/2026-11-27-remote-transport.md) (one process, iroh,
pairing), [2026-11-27-release-0.8.0](docs/decisions/2026-11-27-release-0.8.0.md) (R1 ships in 0.8.0),
[2026-11-27-missions](docs/decisions/2026-11-27-missions.md) (the session chat). Superseding in part: [2026-11-30-remote-full-access](docs/decisions/2026-11-30-remote-full-access.md)
(everything remote, the host's terminal over the link, every client equal, one layer),
[2026-11-30-remote-relay](docs/decisions/2026-11-30-remote-relay.md) (no central service, relay of the user's
choosing, `detached-server`). Release plan:
[PLAN-0.8.0.md](PLAN-0.8.0.md), phase 5.

## Rulings

- **The cut: everything long-lived runs on the host, everything else stays local.** Two other cuts were rejected:
  - core behind remote calls: 111 `blocking::run/stream` closures and 14 `run_op`, and the turn would run on the
    laptop;
  - a copy of the whole kernel: 310 `kernel::` uses from app, 131 of `Workspace`, 45 process globals.
- **The yardstick is a remote desktop, or `ssh + tmux + claude`.** R1 has to beat them for "saw a question, answered
  it, carried on".
- **Host (Linux, one Detached process per data dir, windowless under `systemd --user`):**
  - the data and config dirs;
  - `Chats` and their `Session` chains, with turns, `Reply`, Always rules, snapshots and trust checks;
  - Council, Fix, the plan loop, processes, the watcher;
  - git, forge and its tokens, the env store, agent logins, the keyring;
  - `Activity`;
  - its iroh endpoint and the paired-devices file.
- **Client (the Mac: a full Detached with its own core):**
  - the window, theme, layout, `ui_state`, its own update, system notifications, opening links;
  - `crates/remote`: the iroh endpoint, dial and reconnect;
  - `kernel::remote`: link state, the host's chat summaries;
  - mirrors of the open chats;
  - the device's endpoint secret key in the keyring;
  - the composer draft.
- **Each piece of state has one owner.** Whatever changes a turn or the disk belongs to the host process. A client
  holds only read-only copies with one way to refresh them (PLAN-FOUNDATION.md "one owner").

### One process at home

- **No server binary, no second kernel.** gpui-kit 0.9.0 links X11 and Wayland into every binary of `crates/app`;
  `App::request_windowing(Headless | Windowed(GraphicalEnvironment))` (gpui-pre 0.3.11 `app.rs:1347-1366`) lets the
  same process run without a display.
- **The unit:** `systemd --user` with `Restart=on-failure` and `loginctl enable-linger`, so it starts at boot without
  a login. It starts headless.
- **Ownership first.** The owner socket is taken atomically before `AppState::boot` (`main.rs:43`), whose migrations
  write; today `owner::start` comes later (`main.rs:82`).
- **The hand-off.** A launch of `detached` that finds a live owner sends a new `Ask::Show` with its
  `GraphicalEnvironment` (display, runtime dir, activation token) and exits; only `Ask::Open` with paths exists today
  (`main.rs:35-41`, `owner.rs:18-25`). The running process calls `request_windowing(Windowed(env))`, then opens the
  window. While a window is open a second `Show` only activates it, since the switch fails with a window open.
- **Closing the last window** goes back to `Headless` instead of quitting (`QuitMode::Explicit`; today
  `on_window_closed` quits, `main.rs:72`). An explicit quit asks if chats are live.
- **PTYs inherit the process's environment**, which under systemd names no display: a tab or agent started after the
  hand-off gets `graphical_environment().apply_to`; one started headless keeps none.

### The line

- **Transport: iroh, in `crates/remote`**, tokio inside and a blocking API, as `crates/acp`. The frames know only a
  byte stream, so the tests run over a pipe and the transport stays behind that seam.
  - The relay is `iroh-relay` on the owner's VPS, TCP 443, with a domain and a certificate. Host and clients use it
    alone, not n0's presets. It carries ciphertext; QUIC rides inside its WebSocket, and a direct path is used when it
    gets through. UDP 7842 (QAD) is optional.
  - A proxy that blocks WebSocket upgrades breaks it. The fallback, ssh to the VPS on 443 with a reverse tunnel, is
    written down, not built.
  - The owner socket stays local and keeps its refusal outside a tab (`owner::REFUSED`).
- **ssh is for the terminal on the host only** (`ssh -t <home> tmux new -A -s <session>`), never for chats.
- **Hello.** It carries one `proto` number and both builds' versions.
  - On a `proto` mismatch the client sends no command and shows both versions.
  - An unknown command is refused with "host 0.x can't do this, update it at home".
  - There is no capability list.
- **Frames.** JSON lines, three kinds:
  - **command** with a request number, answered `ok` or `refused`;
  - **state:** chat summaries, and for an open chat its session chain, `review` and `topic`. It is sent whole first,
    then the tail from the first difference, merged per frame;
  - **read:** an `api.rs` call and its answer.
- **Back-pressure.** A slow client gets fewer intermediate frames. The host keeps no queue, and its main thread never
  waits on a write to the link.
- **Never crosses:** env values, forge tokens, agent logins, the store key, endpoint secret keys. Feed and log
  contents stay out of the link's diagnostics.
- **Versions.** The feed types are append-only, a test reads the last release's JSON snapshot, and an unknown `Item`
  variant reads as a note. `.deb` updates only through the package manager, so a client newer than its host is
  normal.

### Who the client is

- **A paired device is an equal owner, and its iroh endpoint id is its key.** iroh authenticates the id in its
  handshake, so there is no separate key pair or challenge. The client keeps its secret key in its keyring and dials
  the host by the host's endpoint id, which authenticates the host as well.
- **Pairing happens at home only.** Settings › Remote or `detached-cli pair` on the host's TTY makes a one-time
  invitation (host id, relay URL, a secret); it binds to the endpoint id that first uses it. The device's id and
  name are then confirmed in the home window or on that TTY, and the host writes the devices file.
  - Every paired device gets a notice naming the new one, so a pairing nobody made shows at once.
- **Devices and the remote switch live in their own file** in the config dir, read on every connect, as `trust.rs`
  does. They are not in `settings.json`, whose second writer would bring a revoked device back.
- **Revocation** from the window or the host's TTY closes that device's live links at once.
- **Commands are a closed list in app next to `Chats`.** They call what the window's buttons call. This is not
  `kernel::host`'s `Identity` and not a terminal tab.
  - Missing from the list, so impossible from a device: pairing, the remote switch, env values out, editing
    credentials, updating or quitting the host.
- **The home window and every device are equal:** the first answer to an ask wins.
- **The limit, named:** an agent with Bash under the same uid can add its own id to the devices file. This is
  PLAN-AGENT-HOST.md's same-uid limit; the notice to every device makes it visible, it does not prevent it.

### Reconnect

- **Every connect is a fresh start:** the `proto` check, then a whole snapshot. Nothing is replayed, and there is no
  pile of stale notifications.
- **A dropped link or a night's sleep:** the host drops the subscriber, the turn runs on or the ask waits.
  `crates/remote` redials; `kernel::remote` shows "reconnecting", then "host down" after a deadline.
- **Acks.** Every command gets an `ok` or `refused` with its request number.
  - The client never retries a write on its own.
  - A dropped link cancels the client's reads, but not an accepted write or a turn.
  - After a host crash in the middle of a write the outcome is unknown, and the client rereads git.
  - Where today's methods are silent (`prompt` outside `Idle`, `answer` without a `Reply`, `plan_back`,
    `confirm_back`), the host's handler checks the precondition and refuses.
  - The prompt text stays in the composer until the feed shows it.
  - Ids from before a host restart are refused. Nothing keeps a table of accepted intents or epochs: the random ask
    and chat ids do that job, and from R4 the host's `Activity` journals git writes.

### Host resilience

- **systemd restarts the process**; systemd-coredump keeps C crashes. While it is away clients show "host down".
- **After a restart** turns and asks are lost and old ids refused; chats resume from their sessions.
- **An agent that exits mid-turn is restarted** and its session resumed, in R1.
- **A worker's result is on disk before its conductor is woken.** Inbox and groups live in memory today
  (docs/crates/kernel/src/inbox.md), with a wake cap of 5, and ACP sessions are not woken; the missions' message
  group on disk closes this.

### The keyring at home

- The Linux store is Secret Service over zbus (`accounts/store.rs:79-111`). After a reboot it stays locked until a
  graphical login, and auto-login does not unlock a password-protected one: forge tokens and the env store's key
  fail, while Claude's and Codex's logins are files and work.
- **Default, until spike B says otherwise:** linger, and a store key and host endpoint key that do not need an
  unlocked Secret Service. Otherwise clients show "host keyring locked"; unlocking from a device would send a
  secret over the line, so it is not built.

### The open chat on a client

- **The kernel cannot simply be filled from the line.** `Chat` lives in crates/app (`chat/session.rs:37`,
  `chat/mod.rs:36`), asks are answered by feed index (`kernel/src/session.rs:203`, `:934`), and the view checks trust,
  runs file search (`chat/view.rs:605`) and calls `stop_task` itself. Turns, replies, trust and writes stay on the
  host; the feed data is mirrored; commands go by stable ids.
- **A mirror is the same `Entity<Chat>` with a link, over inert `Session`s**, so the feed's drawing in
  `chat/view.rs` stays as it is. It has three conditions:
  1. A separate constructor builds the mirror, not `open_as`: no repo holds, host tools or backend, and no entry in
     `Sessions.all`. Every `Session` mutator does nothing on a mirror because of a flag, not because `open` is
     empty.
  2. A linked `Chat` does not resend `unsent`, run `check_trust` or `alert`.
  3. The host's chat list with states, and its notifications, live in one client kernel entity, `kernel::remote`.
     Mirrors exist only for open tabs.
- **About ten places in the view need a branch**, among them `past_of`, `quick_open`, `Agents`, `Messages` and
  `inbox`, `nav::open`, `Doc::Diff` and `Workspace`. `ensure` and `check_trust` from the constructor go too, and
  `stop_task` goes through `Chat`.
- **A host path on a client is a name, not a path.** `Notice.open`, `reveal` and `open_folder` are hidden for the
  host.
  - An agent's browser login is done at home or in the ssh+tmux tab.
  - Forge links open in the client's browser, and the MR card comes through the host.
- **Ids come from the host.**
  - Opaque chat and session ids go over the line; the missions' session chat changes what stands behind them
    without a protocol change.
  - `Chat` gets its own random id at creation.
  - The host's handler creates a chat without a tab and calls `ensure` and `check_trust` itself, so the home window
    never switches because of a client. A new mission from a client is a new, empty host session with its chat.
- **Several hosts are not built.** The owner has one. A repo or chat address carries the host's endpoint id, so a
  second host needs no protocol change. A workspace belongs to one machine, and a mixed workspace is not allowed.

### Host git, from R2

- **Routing is inside `api.rs`.** It goes by the string in the `repo` slot, `host + path`, which is never a local
  path, so none of `api::`'s 116 call sites change.
- **What the host checks.** `repo` must be on its own list: workspace repos, their worktrees, the chat's folder.
  `path` must be `Component::Normal` only.
  - It runs the owner's `api::*`, and `detached_read`'s schema does not grow.
  - Today `git/diff.rs` does `repo.join(path)`, so `../../.claude/.credentials.json` would hand out a login.
- **Each routed call has a deadline**, and is refused at once on a dead link. Otherwise the client's local statuses
  queue behind the link.
- **Never routed:** `restore` (its plan comes from the caller), `open_folder`, and writes.
- **Restore goes only through the chat's commands.**
  - The confirm names `Changes` by its host id and carries the `undo` of the plan the client saw. The host refuses
    if the plan is no longer the same.
  - Restore takes the repo lock (TECHDEBT "restore and snapshot run without the repo lock").
- **From R4, git writes are host commands through `Activity`,** not an `api.rs` route. Otherwise the repo locks,
  invalidation and the journal stay on the client.

### Council and the plan loop, from R3

- The same `record::Event`s go over the line, in `emit` order with their times, and the client replays them with
  the same `state.apply`.
- On connect the run's in-memory state comes first.
- The record file is read only for runs the host no longer holds in memory, since memory runs ahead of the file and
  holds the write error.

## Step 0: the one-process host

1. **The Linux host, proven in use** (spike B). Whatever fails is fixed before spike A's second leg and everything
   else. TECHDEBT "Native Linux packages never started on a desktop".
2. **One instance per data dir**, ownership taken before `AppState::boot`.
3. **The hand-off:** `Ask::Show` with the launcher's `GraphicalEnvironment`, `request_windowing`, `apply_to` for
   PTYs started after it.
4. **Closing the last window** goes headless; an explicit quit asks if chats are live.
5. **The systemd unit** with `Restart=` and linger, shipped in the `.deb`.

Sleep inhibition is not a gate: keeping the machine awake is a system setting.

## Pre-work, useful without remote

1. **An id on `Item::Ask`.** The kernel makes it random when it creates the ask, and it keys `replies` and is
   `answer`'s argument.
   - Today the key is the feed index (`replies: HashMap<usize, …>`), and after `Chat::end` a stale `(k, i)` lands
     on someone else's ask.
   - `Tool.id` won't do: `fake_acp` sends `t-ask` for every ask, so a second ask would evict the first `Reply`.
   - `answer_questions` refuses empty `questions`, and `answer` with `Once`/`Always` refuses non-empty ones.
   - Test: two asks in one `fake_acp` session, where answering the second leaves the first alone; an answer with a
     past session's id is refused.
2. **The ask card shows the whole input**, a security fix once an ask is answered from another device. Today the
   title is the first line up to 200 characters (`claude.rs:1411-1417`), while Always builds its rule from the whole
   Bash command. It should show Bash in full, other tools folded after a few lines, and the title as a line above.
3. **Refuse a mode outside `provider.modes` before the backend.** `claude.rs` checks `Setting::Model` against the
   models but sends `Setting::Mode` through `wire_mode(..).unwrap_or(&m)`.
4. **Before R2:** the repo lock around `snapshot::apply` and `plan`, and an id on `Item::Changes`.

## Spikes

- **A, the transport, from the office.**
  1. `dumbpipe listen` at home, `dumbpipe connect <ticket>` from the office, over n0's relays (dumbpipe has no
     custom-relay option).
  2. A small iroh client against `iroh-relay` on the VPS.

  Each records direct vs relayed, round trip, and a long idle link. It passes when:
  - the relayed path gets through on 443 from the office network;
  - a round trip fits in 150 ms on the path it gets;
  - an idle link lives an hour without being throttled or cut;
  - after the Mac sleeps, the host sees the link's end within a minute, and reconnecting with a snapshot takes up to
    5 s.

  If it fails, the fallback is ssh to the VPS on 443 with a reverse tunnel, and the owner decides it.
- **B, the Linux host, on an installed `.deb` at home.** It gates everything else. It passes when:
  - the package starts, the window opens on the owner's display server, a Claude turn with an ask gets an answer,
    and a terminal tab and `detached-cli q` work;
  - after a night windowless under `systemd --user`, the machine answers and the turn has ended or the ask waits;
  - after a reboot without a graphical login, the store key and forge token read (or the default changes);
  - launching `detached` hands the window to the running process, closing it goes headless, and a tab opened after
    the hand-off reaches the display.
- **C, the linked `Chat`, in one process, before the plan's R1 tasks.** A scripted `fake_claude` conversation covers
  every `Item` variant and a chain of two sessions. It passes when the view gives the same element tree over the
  host's `Chat` and over a mirror filled from in-memory JSON, with view changes only in the named places. If it
  fails, the view reads a trait over the feed data, and R1 costs about twice as much.
- **D, size and tolerance, on the owner's longest real session as JSON.** It passes when:
  - the full snapshot is at most 2 MB and takes at most a second on his link;
  - the per-frame feed diff is invisible on the host's main thread;
  - an unknown `Item` variant reads as a note.

  If it fails, the snapshot is sent as a tail and history is fetched on demand.

## Releases

- **R1, whole chats, in 0.8.0.**
  - At home: Settings › Remote (the switch, an invitation, the device list, revocation), `detached-cli pair` on the
    TTY, the windowless process under systemd, restarting an exited agent.
  - On the Mac:
    - the host's chats, waiting ones first;
    - the feed;
    - answering an ask;
    - prompt, Stop, model, effort and mode;
    - a new chat in a host session;
    - the trust banner with the fingerprint;
    - "reconnecting" and "host down";
    - a notification carrying the host's and the chat's ids.
  - Hidden on a host chat: `@` suggestions, past conversations, the agent-messages menu, file links, the diff from
    Changes, Restore.
  - Tests:
    - kernel: a session on `fake_claude`, a mirror, a drop in the middle of a turn, equal feeds;
    - `crates/remote`: two endpoints and a local relay in one process;
    - `tests/remote.rs` with two apps in the harness over a pipe: a connect from an unknown id, a revoked id and a
      second use of an invitation are refused; `q` and `env` are out of reach; two clients answering one ask leave
      one answer; a lost ack leaves one answer and one end of turn.

    The owner checks the real relay with a Makefile target of his own.
- **The phone, after R1.** An equal owner. Which client kind is an open question below.
- **R2, the host's git for a chat.**
  - Six routed reads: `repo_status`, `list_changes`, `file_patch`, `read_file`, `read_image` and `quick_open`.
  - With them come the diff from Changes, file links, `@` and Restore. A host test covers `..` and absolute paths.
  - A "terminal on the host" tab: a local tab running `ssh -t <home> tmux new -A -s <session>`.
- **R3, Council, the plan loop and processes.**
  - First, to read: a run's stages and results, and the processes' state, readiness and log tail.
  - Then the actions: start, Fix, Merge, Discard, process start and stop.
- **R4, the host's workspace.**
  - The rest of `api.rs`'s reads, with streams and cancel.
  - Watcher nudges over the union of the subscribers' interests.
  - Git writes as host commands through `Activity`.
  - Forge.

R1 and the session chat (missions) are not worked on in parallel: both touch `crates/app/src/chat`, so the second
rebases on the first.

## Not built

- core behind remote calls as the general cut;
- a copy of the whole kernel, a `detached-server` binary, `Chat` moved into the kernel;
- a relaying `Backend`;
- `detached_read`'s schema widened for the UI;
- permission tiers and a control token;
- an intent table and epochs;
- a capability list;
- a relay protocol of our own (WSS with Noise), n0's public relays in a release;
- ssh as the chats' transport;
- our own terminal protocol and port forwarding;
- a dev server's preview on a client (its localhost is at home);
- unlocking the host's keyring from a device;
- web;
- auto-sending a prompt typed offline;
- updating the host from a device;
- handing a chat between machines;
- macOS or Windows as a host;
- a UI for several hosts;
- webhooks before R4.

## Open questions for the owner

1. **How ssh reaches home for the terminal:** a forwarded port, a reverse tunnel through the VPS, or dumbpipe as
   `ProxyCommand`.
2. **Where the host's chats show on the Mac in R1:** a host workspace in the switcher (recommended, it matches the
   workspaces decision), or a section in any workspace's chat list.
3. **What comes first:** R1 or the session chat.
4. **The phone's client:** GPUI on iOS (gpui-pre-ios), which reuses the mirror, or another kind, which draws the
   feed from its JSON. To settle before R1 fixes the frames.
5. **The home machine's sleep:** a system setting (recommended), or sleep inhibition in Detached.
6. **The notification text on a device:** with the chat's topic, as today, or without it on the lock screen.
