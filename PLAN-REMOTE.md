# Detached — remote development plan

**Status (2026-12-01): full desktop access ships in 0.8.0. RM1–RM35 and RM37 are implemented
and merged to main. RM36 setup docs and desktop journey coverage are in place. The office ↔ home
retest goes direct (15–30 ms) after pairing, after a host restart and after a Mac app restart:
RM37f takes the STUN sample before the first packet to the host and bounds Test network at 20 s
with what it tried ([decision](docs/decisions/2026-12-01-rm37-sample-before-dial.md)). The installed Linux host
check (spike B) is left for real-route acceptance.**

Decisions: [scope](docs/decisions/2026-11-30-remote-scope.md), [relay](docs/decisions/2026-11-30-remote-relay.md),
[full access](docs/decisions/2026-11-30-remote-full-access.md), [transport](docs/decisions/2026-11-27-remote-transport.md),
[whole chats](docs/decisions/2026-11-23-remote.md), [design questions](docs/decisions/2026-11-30-remote-ui.md), [paths](docs/decisions/2026-12-01-remote-paths.md).
Design: `remote.html`, use cases 1–11 (https://claude.ai/artifact/ShM5MHRDP7nzhPdhXNXk64). Release: [phase 5](PLAN-0.8.0.md#phase-5-remote-080remote).

## Rulings

- **One host.** One Linux Detached process per data dir, headless under `systemd --user`. Its kernel owns the repos,
  chats, sessions, Activity, Waiting, Council, loop, processes, watcher and PTYs. F2's owner socket claims before boot,
  handles `Ask::Show` and returns the same process to headless when the window closes. The home window is an equal
  client on the local path. Each desktop can also run its own local workspaces.
- **One call layer.** Add `kernel::calls` with named serde `Call` variants and typed task results. A captured
  `Scope` selects the local dispatcher or a host link behind a byte transport. Both use the same kernel actions.
  The dispatcher runs core on `blocking` workers and live actions on the owning GPUI context. Existing closures stay
  below that boundary or do client-only work. Put composite jobs in one named handler when they share a lock or sequence.
- **Calls and streams.** Send the scope, request ID, ordered chunks and one result/refusal. Batch chunks on the
  client with `blocking::FRAME`. Give the host its own `AppState::ops` IDs. Map query handles to requests so
  `QueryId` drop can send cancel before the host op ID arrives. Cancel a visible write by its host op ID through
  `Activity`. Bound subscriber buffers, coalesce state, and resync a lagging subscriber. Keep command results and
  ordered log, search and PTY data out of the coalescer.
- **Mirrors.** Send a subscription snapshot followed by ordered updates keyed by host, workspace and stable object
  IDs. Use a host boot ID and subscription sequence to reject stale frames and resnapshot on gaps. Apply upserts
  and removals in batches on the client GPUI context. Preserve view accessors and subscriptions through the
  existing entities and events. Inert mirrors hold no process handles, timers, replies or watchers. Reuse F3
  ask IDs, F4 full cards and F10's Waiting index.
- **Workspace selection.** Keep the observed `Workspace` facade stable. Switch its source at the existing
  switcher, keep each client's current session, repo and document in `ui_state`, and key tabs, resources and drafts
  by machine and workspace. Jobs capture the target from the tab, entity or action when started. Host handlers
  and background work use backing registries by explicit workspace/session ID. The home window keeps its own
  selection through remote switches and calls in flight.
- **Full access.** Host workspace calls cover chat and missions, git and worktrees, files, Council, the loop,
  processes, forge and Settings. Host paths resolve on the host. The client opens browser links and owns presentation,
  its local settings and update, and native notifications. Hide Reveal in Finder and Open folder on host paths.
- **Terminal.** The host kernel owns a PTY per tab. Send input, resize and output over the same link. The client
  draws with `libghostty-vt`. A link drop keeps the PTY alive; reattach restores the screen and scrollback before
  accepting input. Mac tabs keep local PTYs. Host restart ends its PTYs.
- **Link.** iroh inside Detached prefers direct UDP. Choose n0 public relays (default), the user's `detached-server`
  (WSS on TCP 443) or none (LAN/public IP). Invitations carry host endpoint ID and relay/direct dialing info.
  The project runs no central service. `detached-server` packages `iroh-relay` and pairs with the host for allowlist
  updates. The host's device file is authoritative. Send new dial info to connected devices before changing relay.
  An offline device that loses its route can use a fresh invitation.
- **Pairing and recovery.** Any paired client or the host TTY can invite, approve, revoke and change access.
  Confirm both endpoint fingerprints on an expiring, one-use invite bound to the requesting endpoint ID.
  Broadcast pair/revoke and close revoked links immediately. Show the revoked state and clear cached host views
  and PTY mirrors. Confirm self-revoke, remote off, host update and restart before the cut.
  The host TTY uses the owner socket for `detached-cli devices`, `pair`, `revoke` and
  `remote on`, even with zero paired clients. Keep recovery separate from the socket's tab-scoped `q` and `env`.
- **Reconnect.** Check protocol/build versions, then take a fresh snapshot on every connect. On mismatch show
  both versions and refuse workspace calls. Keep cached reads and drafts while disconnected.
  Cancel abandoned queries and keep accepted writes and turns running. Pause new writes, answers and PTY input.
  Never queue or retry writes or keystrokes. If an ack is lost, show the outcome as unknown
  and reconcile from host state. A prompt stays in the composer until the feed confirms it. First valid ask answer wins.
- **Host resilience.** A dead link becomes “Host down” after a deadline, with last seen and last known live work.
  Linger starts the host at boot. Use `Restart=on-failure` and a service restart for guarded restart/update.
  Reopen persisted chats and recover loop steps from their records. Old asks expire with their process. An exited agent restarts in its
  saved session when its backend can resume; show interruption and Restart when it cannot.
- **Keyring.** Keep credentials and agent logins at home. Until B, use linger and a host endpoint key and env store
  key available before graphical login. Verify forge tokens too. Surface a locked Secret Service when a credential
  is unavailable. Store client endpoint keys in the device keyring.
- **Security.** Pairing grants the host user's full authority, including credentials and env through Settings or the
  terminal. Protect endpoint private keys and store keys locally. Keep invitations, feed, logs and PTY bytes out of
  diagnostics. The relay sees ciphertext plus routing metadata; its allowlist protects bandwidth. Check the authenticated
  endpoint and current authorization on the host. Keep transport identity separate from agent `host::Identity`
  and its tool trust checks. Same-UID code with a host shell already has the user's access.

## Surface

Production `crates/{app,kernel}/src`, excluding test files and `cfg(test)` items. Columns count direct
`blocking::run` / `stream` / `Activity::run_op` call sites, `Resource::new` loaders, and qualified
`detached_core::api` function references (including function values). Helpers can hide several calls behind one
site. The last column also names calls outside `api.rs`.

| Where | Run / stream / op | Loaders | API refs | Core work |
| --- | ---: | ---: | ---: | --- |
| app `repos/`, `history/` | 11 / 1 / 3 | 0 | 40 | Workspace/account changes, checkout, branch, fetch/pull/prune, log/detail |
| app `files/`, `search/` | 17 / 1 / 0 | 3 | 15 | `git_files`, diff, text/image/loose reads, save and drafts, find/quick open |
| app `forge/` | 14 / 0 / 1 | 0 | 24 | MR, threads, fetch/compare, pipeline actions and job logs |
| app `chat/`, `sessions/` | 19 / 0 / 0 | 0 | 3 | `sessions` provisioning/archive, trust, presets, attachments, resume command |
| app `processes.rs`, `plugins/`, `settings/` | 11 / 0 / 2 | 0 | 3 | `processes`, `plugins`, `secrets`, sharing, worktrees, skills, CLI install |
| app `owner.rs`, `terminal/`, `shell/`, `notices.rs`, `keymap.rs`, `ui/` | 13 / 0 / 0 | 0 | 9 | Socket, env, PTY, Quick Look, event logs, OS open/reveal, theme/keymap |
| kernel `workspace`, `repo`, `invalidate`, `autofetch`, `workset` | 7 / 0 / 3 | 5 | 10 | Repo list/status/branches, watcher, compare, assembly and acceptance |
| kernel `forge` | 0 / 0 / 0 | 3 | 5 | MR and pipeline resources |
| kernel `session`, `inbox`, `waiting` | 27 / 0 / 0 | 3 | 6 | Backend lifecycle, gate/snapshot/restore, chat index/history, messages, loop store |
| kernel `council` | 21 / 0 / 4 | 1 | 0 | Runs, worktree pin/merge/teardown, Fix, marks and records |
| kernel `proc`, `plugins`, `host` | 5 / 0 / 0 | 3 | 0 | Process definitions/start/stop, plugin rows, owner/agent query |
| kernel `settings`, `agents`, `secrets`, `sharing`, `skills`, `update` | 8 / 2 / 0 | 3 | 1 | Settings revision, adapters, env, remotes, skills, update |
| kernel `docs`, `nav`, `activity`, `resource`, `crash` | 3 / 1 / 0 | 1 | 0 | Docs, path availability, op and loader wrappers, crash report |
| **Total** | **156 / 5 / 13** | **22** | **116** | App 85 / 2 / 6, kernel 71 / 3 / 7 |

- **Read surface.** `GlobalWorkspace` holds `Workspace` and its `Repo` entities. Views read `Doc`,
  `GlobalActivity` (`Activity`), settings `Snapshot`, `Resources` via `Resource<T>`/`Interest`, `Sessions`
  (`Session`), Waiting's `Index`, `GlobalAgents`, `GlobalMessages`, `Procs`, `Councils`, `Fixes`, acceptance
  `Runs` and `GlobalUpdate`. Loop state comes through sessions and records. The kernel owns
  `Chat`/`Chats`. `terminal::Session`/`Terminals` are still in app. Views also reach `Core` through `kernel::core`, plus local
  `Nav` and `UiState` and the watcher/invalidation entry points. Keep local and host backing registries apart.
- **Selection today.** `app/src/repos/workspaces.rs::switch` calls `Workspace::switch`, which sets `to` and
  calls `invalidate::relist`. The listing applies via `kernel/src/workspace.rs` and emits `Event::Switched`;
  `workspace.current` is restored at boot. `shell.rs` subscribes to the stable entity. Keep that path for
  both sources. `Workspace::switch_session` and `nav.rs` keep the client selection in the captured scope.
- **Hard parts.** Closures in `repos::{core_then,run_core}`, `Resource::new` and forge job polling hide context;
  replace them at their callers. Audit synchronous `kernel::core`, path probes, file pickers and callbacks as well.
  Equal path strings on both machines must stay distinct. `Waiting::Kind::Ask` holds an entity and `Session`
  has backend replies; send IDs and plain view data, then resolve them in each kernel. The pinned VT wrapper has
  no checkpoint API exposed. Relay admission for a new key and privileged Debian updates need proofs with fakes.

## Work

Paths below are crate-relative unless rooted at the repo. Use temp data dirs, `Sandbox`, `fake_claude`,
`fake_codex`/`fake_acp` where applicable, and `forge-fake`. Kernel tests use GPUI's test context and clock.
App tests use the headless harness. Use loopback first and local fakes for any automated network test.

- **RM1 Call seam.** Kernel `calls.rs`, `blocking.rs`, `lib.rs`. Add the dispatcher, byte framing over a
  loopback pipe, a status call and a streamed log. Done when two headless kernels in one test process return the
  host's data with distinct temp repos, ordered batches, early cancel and a final result. Needs phase 1.
- **RM2 Workspace scope.** Kernel `workspace.rs`, `repo.rs`, `settings.rs`, `nav.rs`. Add machine/workspace
  scope, stable facade and scoped status/settings projections. Done when equal paths/IDs stay separate, switches
  keep subscriptions and late jobs retain their target. Needs RM1.
- **RM3 Mirrors and reconnect.** Kernel `remote.rs`, `activity.rs`, `calls.rs`. Add snapshot/update apply,
  link states, deadlines and host op cancellation. Done when loopback covers stale/gapped frames, a slow reader,
  sleep/drop, lost ack, retained write, and fresh reconnect with no duplicate action. Needs RM2.
- **RM4 Resources and watcher.** Kernel `resource.rs`, `invalidate.rs`, `autofetch.rs`. Add a named loader
  that returns a scoped task and keeps `Interest` and refresh policy. Host watches cover the union of repo/file
  interests, emit invalidations and preserve F6 status order. Done when a host edit reloads interested mirrors
  and closing one client preserves the other's watch. Needs RM3.
- **RM5 Repos and branches.** App `repos/` and named calls. Route workspace/folder
  changes, host folder browsing, branch actions and checkout. Done when two sandboxes show only the host changed
  and checkout notices still arrive. Needs RM4.
- **RM6 Git operations.** App `repos/sync.rs`, `settings/worktrees.rs`; kernel `activity.rs`. Name fetch,
  pull/confirm, prune and worktree changes. Done when progress and cancel target the host op, confirmation is
  checked there, and locks, stash behavior and invalidation match local. Needs RM5.
- **RM7 History and search.** App `history/{api,log}.rs`, `search/{find,palette}.rs`. Route detail, history,
  find and quick open through named queries. Done when streaming, cancel, result links and branch creation work
  against host fixtures with a matching client path. Needs RM4.
- **RM8 File views.** App `files/{open,tree,file,loose,diff,changes,markdown}.rs`. Route trees, text/images,
  diffs and Markdown link reads. Done when parity covers loose and repo files, symlinks/path validation,
  watched reloads and host-path navigation. Needs RM4.
- **RM9 File saves.** App `files/{code,settings}.rs`, `dock/doc.rs`. Route saves and file settings. Key
  client drafts by scope and keep them through a drop. Done when fake-host tests cover save conflicts, ack loss,
  retry by the user, and reopening the draft. Needs RM8.
- **RM10 Worksets.** Kernel `workset.rs`, `workset/assembly.rs`; app `sessions/{provision,sheet,archive}.rs`.
  Name preview/provision/assembly/archive calls and keep sessions on the host. Done when a remote client can
  create, switch, edit and archive a workset while the other stays in its session. Needs RM5, RM6.
- **RM11 Forge reads.** Kernel `forge.rs`; app `forge/{mr_page,pipelines,job_log}.rs`. Scope list/detail
  resources and poll jobs/log chunks by host cursor. Done when the forge fake gives the same MR, threads,
  pipeline and log in both workspaces. Needs RM4.
- **RM12 Forge actions.** App `forge/{mr_page,chip,pipelines}.rs`, `shell/popups/event_popover.rs`. Name MR
  creation, reviews, fetch, job and pipeline actions. Done when forge-fake records the host requests and
  client notices, event log and browser links work. Needs RM6, RM11.
- **RM13 Accounts and settings.** App `repos/pages.rs`, `settings/{mod,api}.rs`; kernel `settings.rs`.
  Route host settings revisions and account/Git options. Keep theme/keymap and OS actions client-scoped.
  Done when saving from either window updates the host snapshot and host fake credential store only. Needs RM4.
- **RM14 Env and sharing.** App `settings/{env,sharing}.rs`; kernel `secrets.rs`, `sharing.rs`. Name
  env/profile/override and share edits. Done when fake stores cover read/save, host worktree resolution and locked
  credentials, and sensitive values stay out of logs. Needs RM13.
- **RM15 Processes.** Kernel `proc.rs`; app `processes.rs`. Mirror definitions, running state, readiness and
  log tail; route definition edits and start/stop/restart. Done when a scripted process survives a drop and the
  mirror agrees after reconnect. Needs RM4.
- **RM16 Chat ownership.** Kernel `chat.rs`, `session.rs`; app `chat/{mod,session}.rs`. Move live Chat
  ownership out of app and keep a thin app wrapper for composer and window actions. Give chats and the session
  chain stable IDs and use passive Session mirrors. Done when a headless host with `fake_claude` and a mirror
  show equal feeds across two sessions, including F4's full card. Needs RM3, RM10.
- **RM17 Chat commands.** Kernel `chat.rs`, `session.rs`, `waiting.rs`; app `chat/{view,list}.rs`. Route
  missions, history, prompt with attachments, Stop, ask/Always, trust, model/mode, Restart and restore. Apply F10
  entries by ID. Done when two clients race one F3 answer, reconnect mid-turn, and reject a stale ask or restore.
  Needs RM7, RM9, RM16.
- **RM18 Council runs.** Kernel `council/{launch,live}.rs`, `council.rs`. Name start/stop and run actions;
  mirror live state, ordered record events and history. Done when a fake run keeps ticking without clients and
  the mirror applies the same run and record after reconnect. Needs RM3, RM10.
- **RM19 Fix and review.** Kernel `council/fixes.rs`, `workset/acceptance.rs`; app `shell/review.rs`.
  Route preview, Fix, Merge, Discard and acceptance commit/push. Done when fake repos cover concurrent actions, stale preview
  refusal and matching Waiting and Activity updates. Needs RM6, RM12, RM18.
- **RM20 Loop and messages.** Kernel `session/{plan_loop,work}.rs`, `inbox.rs`. Route controls through the host
  session and mirror step state, reports and groups. Done when a fake worker completes during a drop and the
  record recovers once after a host restart. Needs RM17, RM18.
- **RM21 Host PTYs.** Kernel `pty.rs`; app `terminal/{mod,session}.rs`. Give terminal and plugin PTYs host
  IDs and a lifetime independent of tabs on clients. Reuse core's PTY spawn and F2's socket registration.
  Done when a scripted shell takes input/resize and keeps running after the subscriber closes. Needs RM3.
- **RM22 PTY reattach.** App `terminal/{ghostty,session,view}.rs`; kernel `pty.rs`. Prove a restorable VT
  checkpoint or complete resize-aware replay, then stream from the next offset. Keep VT replies on the host
  and suppress replay side effects. Done when a headless comparison covers cursor, modes, alternate screen,
  resize and scrollback before and after a drop, with a bounded retention strategy. Needs RM21.
  Implemented on loopback (2026-11-30).
- **RM23 Agents and extensions.** Kernel `agents.rs`, `skills.rs`, `plugins.rs`; app `settings/{agents,skills}.rs`
  and `plugins/{settings,tab}.rs`. Route host settings, install progress, plugin rows and actions. Use RM21's
  PTY for plugin TUI. Done when fixtures prove install, rows, action and TUI target the host. Needs RM13, RM21.
- **RM24 Device authority.** Kernel `remote/devices.rs`, `remote.rs`. Add durable atomic device state,
  expiring invite/knock/approve, endpoint checks and broadcasts. Done when loopback refuses unknown, expired,
  reused and revoked keys and disconnects on off/revoke even if a relay is stale. Needs RM3.
- **RM25 TTY recovery.** App `owner.rs`, `bin/detached-cli.rs`; core `owner.rs`. Add explicit
  owner-UID recovery variants to `Ask` and route them to RM24. Done when a local TTY fixture recovers with zero
  clients, and F2 handoff and tab checks still pass. Needs RM24.
- **RM26 Host service.** App `main.rs`, `owner.rs`, `packaging/detached.service`. Add a headless `systemd --user`
  unit with restart, linger setup and display handoff. Done when fake windowing and unit checks cover single
  ownership, close-to-headless, restart and locked-keyring status. Needs RM25.
- **RM27 Host updates.** Kernel `update.rs`, core `update.rs`, app `settings/updates.rs`. Route confirmed
  update/restart through the host. For Debian, use an admin-enabled package-manager action that verifies the
  signed Detached .deb and takes no caller path or command. Done when a fake installer covers version checks,
  cancel, failed install and restart after success. Needs RM24, RM26.
- **RM28 Relay service.** New `crates/server/src/{main,allowlist}.rs` (`detached-server`). Wrap pinned
  `iroh-relay` with one-command TLS/Let's Encrypt setup, host enrollment by the one-time code it prints at
  install (the four-word fingerprint shown to compare; never first knock wins) and an authenticated,
  revisioned allowlist. Own-relay invites reserve a one-use, short-lived admission for the joining key through a rate-limited
  HTTPS endpoint, then still require host approval. Done when local fakes cover closed default, invite, interrupted
  sync, retry, expiry and revoke of an active relay user. Needs RM24.
- **RM29 iroh transport.** New `crates/remote/src/{lib,link}.rs`. App `main.rs` wires it to the byte transport.
  Keep the runtime here. Dial by endpoint ID, usable on a relay at once, upgrade to direct UDP in the background;
  relays are a list (n0 public by default, any number of own servers), measured, fastest used, a dead one skipped; report path and latency,
  sync the own relay's allowlist on changes and after a drop. Done with two local endpoints and local relay
  fixtures covering direct, relay-only, direct-only, bootstrap, relay change and rejoin. A/B qualify the real
  route. Needs RM24, RM28.
- **RM37 Port prediction.** Remote `link/prediction.rs`. RM37b samples a fresh IPv4 mapping with
  STUN before each new relay-capable connection, including reconnects, and tries the next 64 ports
  when the relay path is selected. RM37c keeps the client's last working IPv4 mapping per host
  for the life of the link and tries a window around it before the fresh STUN window.
  The fallback sweeps up to 4096 ports above the QAD mapping and 32 below in 128-port rounds,
  then retries after 60 s or on a new report while relayed. Iroh
  probes on the live connection and Detached reports a selected predicted path. The two-NAT fixture
  covers a 600-port gap. `detached-server` serves QUIC address discovery on UDP 7842.
  [Probe order](docs/decisions/2026-12-01-rm37-probes.md) and
  [connect-time prediction](docs/decisions/2026-12-01-rm37-connect-time-prediction.md). Needs RM29.
- **RM30 Packages.** `crates/server/{Dockerfile,packaging/}`, `scripts/package.sh`, `.github/workflows/release.yml`.
  Build a versioned Docker image and relay .deb. Install the host unit and update action in the host .deb.
  Keep relay artifacts separate from the desktop update feed. Done when package checks and local TLS smoke cover both relay
  installs and the release job publishes matching versions. Needs RM27, RM28.
- **RM31 Switcher and states (1, 5, 8, 10).** App `repos/workspaces.rs`, `shell.rs`, `actions.rs`,
  `keymap.rs`. Group Local/Remote hosts, add Connect and a quiet host chip linking to Remote settings. Show
  connecting/reconnecting strip, cached-read view, down with last seen/work, and revoked with fingerprint,
  Switch/Remove/Pair again. Use Stillness tokens, color for state and in-window overlays. Done when
  headless UI covers every state, banner-free direct and relay, and a chip only in host workspaces. Needs RM3, RM24.
- **RM32 Pairing sheets (2, 3).** App `remote/pair.rs`, `ui/overlay.rs`. Paste/decode invite, name device,
  compare four-word fingerprints with expiry, then open the synced host. Invite with copyable code and a real
  quad-rendered QR; replace the invite sheet with Approve/Deny and full-equal-access copy on knock. Done when
  headless UI covers both sides, expiry, deny, approval and Escape with one sheet. Needs RM24, RM31.
- **RM33 Remote settings and setup (4, 8, 10, 11).** App `settings/remote.rs`, `remote/setup.rs`.
  Scope settings to the host. Relays as a list with latency and Add server; the path now and why direct failed;
  Test network (NAT type both ends, UDP, relay latencies). Show identity/key, path/latency, this-device marker, device fingerprints,
  last seen and TTY recovery. Add guarded revoke/off/update/restart and guided enable, relay choice,
  own-server pairing and invitation. Done
  when loopback UI covers first setup, all relay choices, confirmations and return from a restart. Needs RM25–RM29, RM32.
- **RM34 Notifications (7).** App `waiting.rs`, `shell/popups/waiting_hud.rs`, `chat/mod.rs`. Mix local
  and subscribed hosts' F10 entries with machine pills/filter. When Detached is inactive, deep-link OS alerts
  by `(host_id, chat_id)`. Broadcast pair/revoke with a Revoke action on the pair toast. Done when harness tests click through from another
  workspace and reconnect emits no backlog of old alerts. Needs RM17, RM24, RM31.
- **RM35 Terminal tabs (6, 10).** App `terminal/{mod,view}.rs`, `dock/tabs.rs`, `actions.rs`, `keymap.rs`.
  Mark host PTY number vs local tab, offer both targets in `+`, show link/latency and pause input in the
  reconnect overlay. Done when the harness opens both scopes, switches to an existing tab and resumes the
  host tab without input replay. Needs RM22, RM31.
- **RM36 Docs and parity.** `README.md`, `docs/KEYMAP.md` if chords change, app `tests/remote.rs`.
  Document Linux setup (remote in three steps), own relays, full access, update and TTY recovery. Check workspace parity
  against the home window, including popup reads, plugin and Settings actions, and no client disk access by host
  path. Done when the two-kernel/headless suite covers the desktop journey and the owner verifies Linux ↔ Mac
  on the qualified route. Needs RM5–RM23, RM29–RM35 and A/B for the owner check.

## Network

- The owner's relay is a VPS in Germany. Home sits behind the ISP's NAT. UPnP on the Xiaomi opens
  nothing outside the building's ISP equipment.
- Spike A, first run (2026-11-30, `iroh-doctor`): home UDP open, endpoint-independent mapping, no IPv6; the Mac on a
  mobile hotspot behind symmetric NAT stayed relayed through n0's Frankfurt relay, about 120 KiB/s; relay latency
  110 ms from home, 160 ms from mobile.
- Why stock punching fails here (`natprobe.py`, 2026-11-30): home's ISP NAT maps endpoint-independently but filters by
  address and port; the mobile carrier maps per destination but allocates sequentially (+96..+118 from the last STUN
  mapping). Predicting the port works: home sprays the Mac's next ports, direct both ways in 0.25–7 s with random order,
  RTT 23 ms min, 33 ms median, against about 270 ms relayed. ZeroTier worked from the parents' home, where
  the NAT kept one port.
- The later home/mobile run punched after home tried about 3600 ports (18 s at 200/s).
- Office Mac to home (2026-12-01) stayed on n0 euc1 at about 300–370 ms. UDP was open on both ends.
  The office NAT mapped per destination IP and the home NAT kept one port and filtered by address and port.
  STUN against 12 servers used one socket per round, with a few seconds between rounds.

  ```text
  11895 11895 11895 11895 11895 23583 2048 23586 23588
  11899 11899 11899 11899 11899 23592 2049 23593 23594 23595 23597
  11901 11901 11901 11901 11901 23604 2050 23605 23606 23607 23609
  ```

  Repeated destinations reused their port. New destinations advanced shared counters across
  sockets, with the main sequence advancing by about 1–2 ports/s from other traffic. The QAD
  mapping from endpoint startup was already minutes old at connect. RM37b samples a new mapping
  from a throwaway socket immediately before dialing.
- Direct comes from UDP hole punching or IPv6 on both sides. iroh's port mapping (UPnP/NAT-PMP/PCP) stays on, but
  behind CGNAT it reaches only the home router.
- Relayed through Germany a keystroke costs about 150–250 ms round trip. If A shows the office path is mostly relayed,
  a second `detached-server` on a VPS in Tashkent (about 5–15 ms): a setting, no code.
- A public IP from the ISP would make every path direct (UPnP is on); without one, the near relay is the fix,
  ideally a Tashkent VPS on TAS-IX.
- A relay at home (direct over TCP 443) needs a public IP; possible later, not planned.

## Owner spikes

- **A, office link.** Run `dumbpipe` via n0, then an iroh client with the owner's VPS relay. Record direct/relay,
  RTT, long-feed throughput, an hour idle, sleep and reconnect; whether UDP leaves the office, IPv6 on both
  sides, CGNAT at home, and the share of time direct. Target 443 through the office, ≤150 ms RTT,
  disconnect seen within a minute and fresh state within 5 s. Gates the real route and relay defaults if the
  measured path fails.
- **B, installed Linux host.** Verify the .deb on the owner's display, Claude ask, terminal and `detached-cli q`;
  leave it headless overnight. Reboot without login and verify keys and forge access. Prove F2 Show, close-to-headless
  and display env for new children. Gates the home-host leg of real network acceptance and the keyring default.
- Both spikes run alongside the loopback work. Automated tests use only loopback or local fakes.

## Not built

- The phone (use case 9), web client, macOS/Windows hosts, cross-host workspaces or moving a live chat between machines.
- Central accounts/device directory, permission tiers, custom relay protocol, ssh/tmux transport, port forwarding
  and dev-server preview.
- Remote keyring unlock and offline write replay.

## Open questions for the owner

The design's questions are settled ([remote-ui](docs/decisions/2026-11-30-remote-ui.md)).

- **Home sleep and keyring.** Recommend OS sleep settings and linger with a boot-readable key store if B passes.
  If B finds locked forge credentials, choose the headless credential backend before shipping.
- **Office link if A fails.** Recommend a nearer relay (Tashkent), then rerunning A.
