# crates/kernel/src/remote.rs

## Purpose

`Remote` subscribes to the host kernel from a client workspace. It applies repository listings,
worksets, chats, waiting entries, Council runs and Fix phases, plan steps, message groups and inboxes,
acceptance results, repository status, settings and running operations to the existing kernel entities.

## Public API

- `Remote::connect(host, workspace, open, cx)` — starts a subscription over a byte-pipe opener.
- `Remote::loopback(host, workspace, server, cx)` — subscribes to another GPUI kernel in process.
- `Remote::workspace(scope, workspace, cx)` — uses a host route to subscribe to another workspace
  on the same machine.
- `Remote::scope()` — captures a route that opens calls against the current subscription.
- `Remote::state()` and `LinkState` — expose connecting, online, reconnecting, down and incompatible.
- `Remote::last_seen()` — returns the client's monotonic time of the last accepted frame.
- `Version::current()` — returns the protocol and build versions used for the handshake.
- `Activity::host_ops(scope)` — returns the boot ID and last seen operations in that scope.
- `Activity::cancel_host_op(scope, boot, id, cx)` — asks the host to cancel that operation.

## Flow

1. The client subscribes by workspace ID. The host sends its version and waits for the backing
   workspace listing, then sends a snapshot under a ticket carrying the boot and subscription IDs.
2. The client checks both versions, applies the snapshot on the GPUI context, then enables calls.
   Snapshots install the scoped route and preserve existing repo entities for retained paths.
   Chat upserts and removals are keyed by scoped host IDs. Each chat reuses retained session
   entries by their IDs and keeps the feed order. Waiting rows resolve their session IDs after
   chat projection. Council upserts preserve run identity and replay ordered record events.
   The same update carries step progress and the message view for the subscribed workspace.
   History revisions invalidate chat and Council history resources in the subscribed scope.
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

## Gotchas

- Each subscription stores one unacknowledged frame and one pending state-change signal.
  Pending invalidations are deduplicated by kind and watched path. Calls have independent pipes for
  ordered rows and final results.
- Chat snapshots carry display data, including full permission requests and queued attachment
  names and prompt receipts. Client sessions are passive and hold no backend handles, timers, watchers or replies.
  Chat snapshots and updates share the call layer's 32 MiB frame limit.
- Host op IDs belong to a workspace and a boot. Cancellation checks the ticket and the host's
  current operation list. The status bar displays the selected host workspace's progress and sends
  cancellation with the scope and boot ID captured from the row.
- The caller keeps the `Remote` entity alive. When it is released, captured scopes lose their
  route and keep their cached state. Protocol 10 adds plan progress and messages to the
  subscription. A version mismatch exposes both versions.

## Tests

`crates/kernel/src/remote.rs` uses loopback pipes and the GPUI clock to cover stale and gapped
frames, status removal, boot changes, silent links, version mismatch and a stalled reader.
`crates/kernel/src/calls.rs` drops a write acknowledgment, reconnects, then cancels the original
host operation once.
`crates/kernel/src/session/tests.rs` uses a headless host and `fake_claude` to compare
scoped chat feeds, including a resumed chain and the full permission payload.
`crates/kernel/src/session/tests.rs` also sends scoped chat commands from two clients and checks
the waiting index and prompt receipt after reconnect.
`crates/kernel/src/session/plan_loop.rs` releases a fake worker with the client disconnected,
then checks step progress, group membership and the report after reconnect and host restart.
