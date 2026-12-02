---
checked: 2026-12-02
---
# crates/kernel/src/remote.rs

## Purpose

`Remote` subscribes to the host kernel from a client workspace. It projects repositories, worksets,
chats, waiting entries, Council and Fix runs, plan steps, messages, acceptance, settings, processes
and operations, including agent adapter progress. The host authorizes connections and manages paired devices.

## Public API

- `Remote::connect` subscribes over a pipe, `Remote::loopback` uses an in-process kernel and `Remote::workspace` subscribes to another workspace on that host.
- `Remote::scope()` — captures a route that opens calls against the current subscription.
- `Remote::get(id, cx)` and `Remote::all(cx)` — look up live remote subscriptions.
- `Remote::state()`, `Remote::attempt()`, `Remote::retry()` and `LinkState` — expose connection,
  retry count, manual reconnect wakeup, version mismatch and access refusal states.
- `Remote::devices()` — returns the host's last published device roster and pending knocks.
- `Remote::manage(command, cx)` — sends a device command from a paired client with a live subscription.
- `devices::local` runs those commands on the host, including recovery with zero clients.
  `devices::invite_status` looks up an invitation's status by code. `devices::snapshot` and
  `devices::observe` feed local settings and relay synchronization.
- `wait_for_settings(revision, cx)` — waits for authenticated subscriptions to acknowledge a
  settings revision, bounded by the subscription deadline.
- `owner::service::set_start_at_login(enabled)` — enables linger and the user unit on Linux, or disables the unit's boot startup. Call it from a blocking job.
- `Scope::check_host_update` captures the host boot, version and signed offer in a `HostUpdateTarget`.
  `HostUpdateTarget::confirm` requests the checked update or a service restart.
- `Scope::remote_info(cx)` and `remote::serve_info(provider, cx)` — query the host's endpoint identity, version, service state and NAT/UDP/relay diagnostics (`HostInfo`, `NetEndpoint`).
- `remote::serve_network_check(provider, cx)` registers the fresh measurement requested by `Scope::check_network(cx)`.
- `Scope::enroll_relay(cx, url, id, code)` and `remote::serve_relay_enroll(handler, cx)` — enroll an own `detached-server` on the host from a local or remote client.
- `SettingsEdit::RemoteRelays(value)` — saves the host's `remote_relays` settings block over the scoped call layer.
- `remote::knock(pipe, code, name, cx)` — submits an invitation on a pipe to the authenticated host. `Pairing::wait()` returns the decision.
- `Remote::last_seen()` — returns the client's monotonic time of the last accepted frame.
- `Version::current()` — returns the protocol and build versions used for the handshake.
- `Activity::host_ops` reads the scope's boot ID and operations. `Activity::cancel_host_op` cancels by scope, boot and op ID.

## Flow

1. The client subscribes by workspace ID. The host checks the transport's authenticated endpoint
   against its device file, sends its version and waits for the backing workspace listing before
   sending the snapshot. The ticket binds the host boot, subscription, workspace and endpoint.
2. The client checks both versions, applies the snapshot on the GPUI context, then enables calls.
   The snapshot installs the scoped route and reuses repo, chat, session and Council entities
   by identity. Waiting rows resolve session IDs after chat projection, and Council replays
   ordered records. The feed carries plan, inbox, worker and process readings. History revisions
   invalidate scoped chat and Council history. Agents reads CLI checks, catalog and install
   progress from the feed and Keep awake from host settings. Review reads projected draft results.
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
9. The host issues a five-minute, single-use invitation with dial addresses and its own relay grants.
   A valid knock from a currently authorized endpoint consumes the invitation, refreshes its name
   and publishes a re-pair event. A new or revoked endpoint waits for a paired client or the local
   host to approve that exact knock. An expired, denied or used invitation cannot admit a device.
10. The host commits device changes by atomic replacement of `remote-devices.json` in its data directory,
   then publishes the roster and recent pair and revoke events to subscribed clients. The initial
   roster sets the event baseline on each connection. Receiving the same event through several
   workspace subscriptions shows one toast. A pairing toast's Revoke action contacts the issuing
   host from any workspace. Revocation and remote off invalidate subscriptions, queries and PTY
   attachments immediately. Revocation clears the affected client's live mirrors, including chats
   and waiting entries, and forgets the host from its [saved list](../../remote/src.md#flow).
11. On a Unix host, `detached-cli devices`, `revoke <name or endpoint>`, `remote on`, and `pair`
    use the running host's owner socket in the data directory. The socket checks the peer's UID
    against the host process's effective UID. `pair` prints a desktop Connect invitation with the
    host fingerprint and waits for its knock. It exits after printing a re-pair or refusal. For a
    pending knock it asks the owner to compare the endpoint and approve or deny the exact knock ID.
12. The Linux desktop .deb installs `packaging/detached.service` under `/usr/lib/systemd/user`.
    `detached --host-service` claims the data directory before boot and reports readiness when its
    owner socket begins serving. **Start at login** in Settings › Remote enables the unit and linger.
    Quit a standalone instance before running `systemctl --user start detached.service`.
    For manual setup, run `loginctl enable-linger` and `systemctl --user enable --now detached.service`.
    The unit restarts on failure and reports a competing owner as exit status 73.
13. A graphical launch sends its display environment to the owner, which opens or activates a
    window and passes the display to new children. Closing the last window detaches the display
    while the kernel and socket keep running. Restart saves drafts through GPUI before reclaiming the data directory.
14. The service checks Secret Service every 30 seconds without requesting an unlock. A locked or
    unavailable keyring appears in service status and Activity while the owner socket stays up.
15. Settings › Remote and Settings › Updates show host controls in host workspaces and the service's
    local window. Confirmation explains that active turns and host terminal sessions end. The host
    checks the confirmed update version against the signed Debian entry in `latest.json`.
    The privileged `detached-cli host-update` action independently checks the feed, the installed
    version, the downloaded package signature, and its Debian package name, version and architecture.
    It installs via dpkg from a private temporary directory, then queues a user service restart.
    Restart on its own skips the package manager.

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
- Captured scopes keep their cache after `Remote` is released. A mismatch shows both versions
  and closes the rejected pipe. Releasing the serving app also closes its request pipes.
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

- `crates/kernel/src/remote.rs` covers frame order, repo removal, boot and version changes,
  reconnection, host shutdown, backpressure, authenticated tickets, devices and relay revisions.
- `crates/kernel/src/remote/devices.rs` covers save retries, invitation-scoped refusals and re-pairing.
  `crates/kernel/src/calls.rs` covers cancelling an operation after a lost write acknowledgment.
- `crates/core/src/owner.rs` checks UID authorization and tab scoping. `crates/app/tests/cli.rs`
  covers pairing, re-pairing, refusal and revocation at a local PTY. App owner and service tests cover
  window handoff, display propagation, competing owners, stale sockets, linger and keyring status.
- Kernel `update.rs` covers version changes, cancellation, failures and restart. Core `update/deb.rs`
  checks package signatures and the installed version. App `tests/settings.rs` checks confirmations.
- App `tests/remote_pair.rs` and `src/remote/pair.rs` cover encoding, QR rendering, pairing,
  re-pairing, denial, expiry, toast revocation and saved host reconnect and removal across restarts.
- App `tests/remote_settings.rs`, `src/settings/remote.rs` and `src/remote/setup.rs` cover guided
  setup, relay choices and enrollment, network diagnostics, device labels, guarded actions and restart.
- Kernel `session/tests.rs` and `session/plan_loop.rs` cover mirrored chats, asks, competing commands,
  prompt receipts, step progress and reports across reconnect and host restart.
- App `tests/remote.rs` covers pairing two desktops, popup parity, host settings and file reads
  after reconnect. `tests/plugins.rs` checks host plugin installation, table actions and TUI input.
