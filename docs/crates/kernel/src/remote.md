# crates/kernel/src/remote.rs

## Purpose

`Remote` subscribes to the host kernel from a client workspace. It applies repository listings,
sessions, repository status, settings and running operations to the existing kernel entities.
The host authorizes connections and manages paired devices.

## Public API

- `Remote::connect(host, workspace, open, cx)` — starts a subscription over a byte-pipe opener.
- `Remote::loopback(host, workspace, server, cx)` — subscribes to another GPUI kernel in process.
- `Remote::scope()` — captures a route that opens calls against the current subscription.
- `Remote::state()` and `LinkState` — expose connection, version mismatch and access refusal states.
- `Remote::devices()` — returns the host's last published device roster and pending knocks.
- `Remote::manage(command, cx)` — sends a device command from a paired client with a live subscription.
- `devices::local(cx, command)` — runs the same commands on the trusted host path, including recovery with zero clients.
- `devices::pending_invite(cx, code)` — finds the knock for a live invitation or reports that the invitation has expired or been resolved.
- `devices::snapshot(cx)` and `devices::observe(cx, changed)` — read and watch the host authority for local settings and relay synchronization.
- `remote::knock(pipe, code, name, cx)` — submits an invitation on a pipe to the authenticated host. `Pairing::wait()` returns the decision.
- `Remote::last_seen()` — returns the client's monotonic time of the last accepted frame.
- `Version::current()` — returns the protocol and build versions used for the handshake.
- `Activity::host_ops(scope)` — returns the boot ID and last seen operations in that scope.
- `Activity::cancel_host_op(scope, boot, id, cx)` — asks the host to cancel that operation.

## Flow

1. The client subscribes by workspace ID. The host checks the transport's authenticated endpoint
   against its device file, then sends its version and the workspace snapshot. The ticket binds
   the host boot, subscription, workspace and endpoint.
2. The client checks both versions, applies the snapshot on the GPUI context, then enables calls.
   Snapshots install the scoped route and preserve existing repo entities for retained paths.
3. The host batches changes per frame and waits for each state frame's acknowledgment. Dirtiness
   accumulates as one signal. A reader that falls behind receives a fresh snapshot after it acks.
   The same feed sends coalesced resource invalidations even if projected values stay equal.
4. The client ignores older boot, subscription and sequence IDs. A sequence gap ends the
   subscription. The next connection starts with a new ticket and a full snapshot.
5. A healthy idle host sends a heartbeat every three seconds. After 12 seconds of silence or
   an earlier drop, the client closes calls and reconnects. At 30 seconds since last contact it
   reports the host down and keeps retrying.
6. Dropping or timing out a subscription releases its host queries. Accepted writes complete on
   the host. A lost acknowledgment yields an unknown outcome that the next snapshot can reconcile.
7. Each client sends changes to its held repo and file watch set over the subscription and replays
   the set after reconnecting. The host watches the union and drops each subscription's contribution
   on disconnect. The client refreshes held resources after a fresh connection.
8. The host issues a five-minute, single-use invitation. The first valid knock binds the invitation
   to the authenticated endpoint. A paired client or the local host approves or denies that exact
   knock. An expired, denied or used invitation cannot admit a device.
9. The host commits device changes by atomic replacement of `remote-devices.json` in its data directory,
   then publishes the roster to the subscribed clients. Revocation and remote off invalidate the
   affected subscriptions, queries and PTY attachments immediately. On revocation the client drops
   its workspace, settings, Activity and resource projections.
10. On a Unix host, `detached-cli devices`, `revoke <name or endpoint>`, `remote on`, and `pair`
    use the running host's owner socket in the data directory. The socket checks the peer's UID
    against the host process's effective UID. `pair` prints the authority's invitation code,
    waits for its knock, and asks the owner to compare the endpoint and approve it in the terminal.
    Approval and denial use the exact knock ID.

## Gotchas

- Each subscription stores one unacknowledged frame and one pending state-change signal.
  Pending invalidations are deduplicated by kind and watched path. Calls have independent pipes for
  ordered rows and final results.
- Host op IDs belong to a workspace and a boot. Cancellation checks the ticket and the host's
  current operation list. A cached Activity row retains its original boot ID.
- The caller keeps the `Remote` entity alive. When it is released, captured scopes lose their
  route and keep their cached state. A version mismatch exposes both versions.
- Remote access defaults to off. The enabled flag, roster, revoked keys and revision survive a
  restart. Invitations and pending knocks expire on the host clock and are cleared on restart.
  Turning remote off cancels invitations. Revocation cancels invitations issued by that device.
- A formerly revoked device needs a fresh invitation and approval. Authorization remains on the
  host even when a relay continues opening pipes for a revoked endpoint.
- TTY recovery uses the host's `DETACHED_CONFIG_DIR` and `DETACHED_DATA_DIR` settings for socket
  discovery. `q` and `env run` still require a registered Detached terminal tab.

## Tests

`crates/kernel/src/remote.rs` uses loopback pipes and the GPUI clock to cover stale and gapped
frames, status removal, boot changes, silent links, version mismatch and a stalled reader.
Authenticated loopback covers unknown endpoints, a paired endpoint presenting another device's ticket,
invite replay, expiry, denial, roster broadcasts, durable state and disconnect on revoke or off.
`crates/kernel/src/remote/devices.rs` covers a failed atomic save and retry, and checks that a knock
is visible only under its own invitation code. `crates/core/src/owner.rs` checks owner UID
authorization and tab scoping. `crates/app/tests/cli.rs` pairs and revokes a replacement device
through a local PTY and loopback connection with a windowless host.
`crates/kernel/src/calls.rs` drops a write acknowledgment, reconnects, then cancels the original
host operation once.
