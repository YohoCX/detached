# crates/kernel/src/remote.rs

## Purpose

`Remote` subscribes to the host kernel from a client workspace. It projects repositories, worksets,
chats, waiting entries, Council and Fix runs, plan steps, messages, acceptance, settings, processes
and operations, including agent adapter progress. The host authorizes connections and manages paired devices.

## Public API

- `Remote::connect(host, workspace, open, cx)` — starts a subscription over a byte-pipe opener.
- `Remote::loopback(host, workspace, server, cx)` — subscribes to another GPUI kernel in process.
- `Remote::workspace(scope, workspace, cx)` — uses a host route to subscribe to another workspace
  on the same machine.
- `Remote::scope()` — captures a route that opens calls against the current subscription.
- `Remote::get(id, cx)` and `Remote::all(cx)` — look up live remote subscriptions.
- `Remote::state()`, `Remote::attempt()`, `Remote::retry()` and `LinkState` — expose connection,
  retry count, manual reconnect wakeup, version mismatch and access refusal states.
- `Remote::devices()` — returns the host's last published device roster and pending knocks.
- `Remote::manage(command, cx)` — sends a device command from a paired client with a live subscription.
- `devices::local(cx, command)` — runs the same commands on the trusted host path, including recovery with zero clients.
- `devices::pending_invite(cx, code)` — finds the knock for a live invitation or reports that the invitation has expired or been resolved.
- `devices::snapshot(cx)` and `devices::observe(cx, changed)` — read and watch the host authority for local settings and relay synchronization.
- `wait_for_settings(revision, cx)` — waits for authenticated subscriptions to acknowledge a
  settings revision, bounded by the subscription deadline.
- `owner::service::set_start_at_login(enabled)` — enables linger and the user unit on Linux, or disables the unit's boot startup. Call it from a blocking job.
- `Scope::check_host_update(cx)` — checks the host service's version and signed release offer. It returns the captured `HostUpdateTarget` for confirmation.
- `HostUpdateTarget::confirm(cx, action)` — submits an update to the named version or a service restart. Remote confirmation is bound to the checked host boot.
- `Scope::remote_info(cx)` and `remote::serve_info(provider, cx)` — query the host's endpoint identity, version, service state and NAT/UDP/relay diagnostics (`HostInfo`, `NetEndpoint`).
- `Scope::enroll_relay(cx, url, id, code)` and `remote::serve_relay_enroll(handler, cx)` — enroll an own `detached-server` on the host from a local or remote client.
- `SettingsEdit::RemoteRelays(value)` — saves the host's `remote_relays` settings block over the scoped call layer.
- `remote::knock(pipe, code, name, cx)` — submits an invitation on a pipe to the authenticated host. `Pairing::wait()` returns the decision.
- `Remote::last_seen()` — returns the client's monotonic time of the last accepted frame.
- `Version::current()` — returns the protocol and build versions used for the handshake.
- `Activity::host_ops(scope)` — returns the boot ID and last seen operations in that scope.
- `Activity::cancel_host_op(scope, boot, id, cx)` — asks the host to cancel that operation.

## Flow

1. The client subscribes by workspace ID. The host checks the transport's authenticated endpoint
   against its device file, sends its version and waits for the backing workspace listing before
   sending the snapshot. The ticket binds the host boot, subscription, workspace and endpoint.
2. The client checks both versions, applies the snapshot on the GPUI context, then enables calls.
   Snapshots install the scoped route and preserve existing repo entities for retained paths.
   Chat upserts and removals are keyed by scoped host IDs. Each chat reuses retained session
   entries by their IDs and keeps the feed order. Waiting rows resolve their session IDs after
   chat projection. Council upserts preserve run identity and replay ordered record events.
   The same update carries step progress, the message view, active worker sessions and agent
   resource readings for the subscribed workspace.
   History revisions invalidate chat and Council history resources in the subscribed scope.
   The Agents page reads the host's CLI checks, catalog, install progress and Keep awake mode
   from the feed. Review reads draft progress and results from the acceptance projection.
3. The host batches changes per frame and waits for each state frame's acknowledgment. Dirtiness
   accumulates as one signal. A reader that falls behind receives a fresh snapshot after it acks.
   The same feed sends coalesced resource invalidations even if projected values stay equal.
4. The client ignores older boot, subscription and sequence IDs. A sequence gap ends the
   subscription. The next connection starts with a new ticket and a full snapshot.
5. A healthy idle host sends a heartbeat every three seconds. After 12 seconds of silence or
   an earlier drop, the client closes calls and reconnects. At 30 seconds since last contact it
   reports the host down and keeps retrying.
6. Dropping or timing out a subscription releases its host queries. Accepted writes complete on
   the host. A lost acknowledgment yields an unknown outcome. Held file resources reread host
   text after reconnect, which lets the editor reconcile an accepted save with its local draft.
7. Each client sends changes to its held repo and file watch set over the subscription and replays
   the set after reconnecting. The host watches the union and drops each subscription's contribution
   on disconnect. The client refreshes held resources after a fresh connection.
8. The feed projects process state and readiness for the workspace's checkouts. A changed log
   revision refreshes its held log resource through a separate call.
9. The host issues a five-minute, single-use invitation. The first valid knock binds the invitation
   to the authenticated endpoint. A paired client or the local host approves or denies that exact
   knock. The host supplies dial addresses and its own relay admission grants for invitations
   issued from either desktop. An expired, denied or used invitation cannot admit a device.
10. The host commits device changes by atomic replacement of `remote-devices.json` in its data directory,
   then publishes the roster and recent pair and revoke events to subscribed clients. The initial
   roster sets the event baseline on each connection. Receiving the same event through several
   workspace subscriptions shows one toast. A pairing toast's Revoke action contacts the issuing
   host from any workspace. Revocation and remote off invalidate the affected subscriptions,
   queries and PTY attachments immediately. On revocation the client drops its workspace and live
   mirrors, including chats and waiting entries.
11. On a Unix host, `detached-cli devices`, `revoke <name or endpoint>`, `remote on`, and `pair`
    use the running host's owner socket in the data directory. The socket checks the peer's UID
    against the host process's effective UID. `pair` prints a desktop Connect invitation with the
    host fingerprint, waits for its knock, and asks the owner to compare the endpoint and approve it.
    Approval and denial use the exact knock ID.
12. The Linux desktop .deb installs `packaging/detached.service` under `/usr/lib/systemd/user`.
    The unit runs `detached --host-service`, which claims the data directory before boot and
    reports readiness when its owner socket begins serving. Quit any standalone owner, run
    `loginctl enable-linger`, then run `systemctl --user enable --now detached.service`. The unit
    restarts on failure and reports a competing owner as exit status 73.
13. A graphical `detached` launch sends its display environment to the running owner. The
    owner opens or activates its window and gives newly launched children the attached display
    variables. Closing the last window detaches the display while the same kernel and socket
    keep running. A service restart quits through GPUI to save drafts and reclaims the same data directory.
14. The service checks Secret Service without requesting an unlock. A locked or unavailable
    keyring is reported in `systemctl --user status detached.service` and in Activity. The owner
    socket stays up. The status is refreshed every 30 seconds.
15. Settings › Updates shows host controls in a host workspace and in the service's local window.
    Confirmation explains that active turns and host terminal sessions end. For an update, the host
    checks the confirmed version against the signed Debian entry in `latest.json`.
    The privileged `detached-cli host-update` action independently checks the feed, the installed
    version, the downloaded package signature, and its Debian package name, version and architecture.
    It installs the package from a private temporary directory through dpkg. A successful install
    queues a user service restart. Restart on its own skips the package manager.

## Gotchas

- The [iroh transport](../../remote/src.md) waits for the relays setting to reach connected
  clients before switching the host's relay configuration. Local pipes do not delay the switch.
- Each subscription stores one unacknowledged frame and one pending state-change signal.
  Pending invalidations are deduplicated by kind and watched path. Calls have independent pipes for
  ordered rows and final results.
- Chat snapshots carry display data, including full permission requests and queued attachment
  names and prompt receipts. Client sessions are passive and hold no backend handles, timers, watchers or replies.
  Chat snapshots and updates share the call layer's 32 MiB frame limit.
- Host op IDs belong to a workspace and a boot. Cancellation checks the ticket and the host's
  current operation list. The status bar displays the selected host workspace's progress and sends
  cancellation with the scope and boot ID captured from the row.
- Captured scopes keep their cache when the caller releases `Remote`. Protocol 13 carries
  session preview queries and stale-doc details. A mismatch shows both versions.
- Remote access defaults to off. The enabled flag, roster, revoked keys and revision survive a
  restart. Invitations and pending knocks expire on the host clock and are cleared on restart.
  Turning remote off cancels invitations. Revocation cancels invitations issued by that device.
- A formerly revoked device needs a fresh invitation and approval. Authorization remains on the
  host even when a relay continues opening pipes for a revoked endpoint.
- TTY recovery uses the host's `DETACHED_CONFIG_DIR` and `DETACHED_DATA_DIR` settings for socket
  discovery. `q` and `env run` still require a registered Detached terminal tab.
- A custom data directory must match in the service and in launchers. Disabling boot startup
  leaves linger enabled. Linger keeps the user manager running after logout and starts it at boot.
  The service's clean Quit leaves it stopped until started again.
- The desktop .deb installs `detached-cli host-update` and puts the opt-in sudoers template at
  `/usr/share/doc/detached/detached-update.sudoers.example`. To grant access, copy its rule
  with `visudo -f /etc/sudoers.d/detached-update` and replace `HOST_USER` with the service account.
  The command receives only a release version on stdin. It chooses the source, signing key and
  package path itself.
- Cancel in Activity stops an update before dpkg begins. Once dpkg starts, it runs to completion.
  An install failure leaves the service running. If the update installed but restart failed, use
  Restart host to start the installed version. A lost reply leaves the outcome unknown until
  the client checks the host again.

## Tests

`crates/kernel/src/remote.rs` uses loopback pipes and the GPUI clock to cover stale and gapped
frames, status removal, boot changes, silent links, version mismatch and a stalled reader.
Authenticated loopback covers endpoint-bound tickets, invite replay, expiry, denial, roster
broadcasts, durable state and clearing the revoked client's chat mirror.
The settings delivery test checks that a relay change waits for the corresponding revision.
`crates/kernel/src/remote/devices.rs` covers atomic save retries and invitation-scoped knocks.
`crates/core/src/owner.rs` checks owner UID authorization and tab scoping. `crates/app/tests/cli.rs`
pairs and revokes a device through a local PTY and loopback with a windowless host.
`crates/kernel/src/calls.rs` drops a write acknowledgment, reconnects, then cancels the original
host operation once.
`crates/app/src/owner.rs` uses fake windowing to exercise show, display propagation and close to
headless. `crates/app/src/main.rs` covers a competing owner, graphical launch and reclaim after a
stale socket. `crates/app/src/owner/service.rs` checks the unit, linger commands and keyring status.
`crates/kernel/src/update.rs` uses a fake installer to cover host version changes, cancellation
after the acceptance deadline, install failure and restart after success.
`crates/core/src/update/deb.rs` checks signed package verification and the installed version guard.
`crates/app/tests/settings.rs` covers cancelling and confirming the host controls.
`crates/app/tests/remote_pair.rs` and `crates/app/src/remote/pair.rs` cover invitation encoding,
ISO/IEC 18004 quad-rendered QR codes, both sides of pairing (Connect, Invite and in-place Confirm),
expiry, denial, approval and Escape with one sheet.
`crates/app/tests/remote_settings.rs`, `crates/app/src/settings/remote.rs` and
`crates/app/src/remote/setup.rs` cover guided first-time setup, all relay choices, own-server
enrollment, path/NAT network checks, device markers and fingerprints, guarded confirmations
(revoke, self-revoke, remote off, host update, restart) and recovery after a host restart.
`crates/kernel/src/session/tests.rs` uses a headless host and `fake_claude` to cover scoped chat
feeds, full permission payloads, competing commands and prompt receipts after reconnect.
`crates/kernel/src/session/plan_loop.rs` releases a fake worker with the client disconnected,
then checks step progress, group membership and the report after reconnect and host restart.
`crates/app/tests/remote.rs` pairs two headless desktops, compares home and client popup reads,
checks a host settings save from both windows and reconnects before reading a host file.
`crates/app/tests/remote_pair.rs` clicks Revoke on a pairing broadcast from a local workspace
and checks that the paired client's link closes and the observer receives the revocation.
`crates/app/tests/plugins.rs` checks host plugin installation, table actions and TUI input.
