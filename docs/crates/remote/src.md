# crates/remote/src

## Purpose

`detached-remote` owns iroh and its Tokio runtime. The app adapts authenticated QUIC streams to
the kernel's framed byte pipes. The host kernel remains responsible for device approval,
revocation and workspace authorization.

## Public API

- `Link::bind(key, relays, max_frame)` opens an endpoint and returns its bounded inbox of
  `Incoming { peer, pipe }` requests.
- `Link::open(addr)` opens a `BytePipe` to the given `EndpointId` or `EndpointAddr`.
- `Link::id()` and `Link::addr()` provide the local identity and the current invitation hints.
- `Link::set_relays(relays)` changes the relay map while keeping the endpoint and its live connections.
- `Link::relay_latencies()` reports the latest HTTPS measurements for the configured relay URLs.
- `Link::network_report()` returns a plain `NetworkReport` (UDP IPv4/IPv6 reachability, per-destination port mapping behavior, preferred relay and measured relay latencies).
- `Link::check_network(relays)` takes a fresh report against the selected relay list.
- `Link::try_direct(peer)` restarts prediction on the peer's live relay connection and returns, within
  20 seconds, a line naming what it tried and whether a direct path is in use.
- `Link::path(peer)` reports the selected address and QUIC RTT of an outbound connection
  with `PathKind::Relayed`, `Direct` or `Predicted`.
- `Link::close()` closes the endpoint and its connections.
- `Relays` and `OwnedRelay` describe the maintained relay list. `Relays::urls()` returns its URLs
  after checking the own-relay addresses.
- `Link::relay_identity(url)` fetches the relay key and derives its four comparison words.
- `Link::enroll(relay, code)` enrolls the host key with the relay that issued the one-time code.
- `Link::grant(relay, revision, expires_at)` signs the own-relay grant for an invitation.
- `Link::admit(relay, host, grant)` verifies the host's grant and reserves a relay slot for the client key.
- `Link::sync_roster(relays, roster)` replaces the pending allowlist snapshot for the host's own relays.
- `remote::client(cx)` and `remote::host(cx)` return the desktop's lazily started endpoints.
- `remote::open(link, addr)` opens a kernel pipe for an invitation knock.
- `remote::connect(addr, workspace, cx)` uses the same transport for a paired workspace and its calls.

## Flow

1. Desktop startup observes the persistent device roster and `remote_relays` settings block
   in `crates/app/src/remote.rs`. A host with access enabled starts accepting streams. The client
   reads its `remote_hosts` settings block and reconnects each paired host in the background.
   The switcher shows each host's status while the active workspace stays local at startup.
2. An invitation supplies the host's endpoint ID and address hints. With public relays enabled,
   iroh's n0 lookup can also resolve the ID. For enrollment, compare the relay fingerprint, then
   submit the signed proof. A joining device submits its own-relay grant before dialing that relay.
   If the grant is refused, the device still tries to dial using any access it already has.
   On approval the client saves the host's name, endpoint ID, relay URLs, direct addresses, workspace
   ID and last seen time. Remove in the workspace switcher and revocation clear the saved entry.
3. Before a new relay-capable IPv4 dial sends its first packet to the host, including on reconnect,
   the client waits up to 1.5 seconds for a fresh UDP mapping from Cloudflare or Google STUN.
   The STUN servers' DNS is resolved once, at link start, with a two-second deadline. Without an
   answer, the client samples again once the relay carries the connection. When a direct IPv4 path
   is selected, the client keeps the address the host observed for it in memory, keyed by host
   endpoint ID for the life of the link. Until then it keeps the host's first pre-dial STUN sample.
   On a relayed reconnect the client first advertises the remembered port's neighbors: from 4 below
   to 16 above an observed port, or the 64 above a sampled one. Next it tries the 64 ports above the
   fresh sample, or the 64 below a sample taken after the dial. When neither mapping is available
   on connect, ordinary traversal gets at least five seconds before the sweep.
   The fallback uses two-second rounds of 96-port windows that alternate above and below iroh's
   QAD mapping, up to 4096 ports either side, and restarts when that mapping changes. After a
   sweep it retries on a new report or after 60 seconds. Requests continue on the relay as iroh
   probes candidates. The client reports a predicted path when the host's observation for the
   selected path ID matches an advertised guess.
4. Each request gets an independent bidirectional stream on the connection. The bridge reads
   the four-byte kernel frame length and caps payloads at the kernel's frame limit.
   The host passes the authenticated peer key to `calls::serve`.
5. The host syncs its latest signed, revisioned roster over HTTPS. The sync worker retries after
   a failed push and after changes to its home relay connection. The host checks authorization
   locally even while an own relay still has a stale roster.
6. Changing the relay list projects the settings to existing subscribers before changing the
   host endpoint's map. Clients save the projected relay URLs, refresh direct hints from successful
   direct paths and track last seen while connected. A reconnect can use a saved relay to reach the
   same endpoint after its direct address changes. The kernel takes a fresh snapshot on reconnect.
7. Settings › Remote › Test network requests fresh iroh reports on both machines using the
   selected workspace's relays. Each starts a short-lived measurement endpoint and waits up to
   five seconds for a report. The sheet then restarts the initial prediction windows and sweep
   on a live relayed connection and shows what was tried: the STUN sample, the remembered and QAD
   mappings, the windows and their port range, and whether a direct path is in use. The relay
   still carries traffic during the attempt, and prediction goes on after the 20-second check.
   Its live RTT fills in when the active public relay lacks an HTTPS result.

## Gotchas

- Public relays are enabled by default. A private-only setup uses the relays named in the
  invitation. An empty list with public disabled uses direct address hints.
- The host stores a private `remote-endpoint.key` in its data directory for headless startup.
  The desktop client stores its key through the existing token store.
- Own-relay control requests use HTTPS with the endpoint's TLS trust anchors. The full relay
  key binds the signature. The fingerprint supports visual comparison.
- The fresh STUN sample helps when the NAT allocates from a counter shared by sockets.
  The fallback uses an IPv4 mapping from iroh's UDP socket and skips mappings reported as
  destination-independent. `detached-server` serves QAD on UDP 7842 and WSS on TCP 443.
- The STUN sample must leave before the first packet to the host, which can create the mapping.
- iroh adds a window's candidates before it drops the previous ones, so the candidate cap holds
  two windows.
- Guess registration is ascending and serialized per endpoint. Iroh 1.5 controls the order
  of traversal frames and probes. The guesses expire after the traversal window and are
  filtered from invitation hints.
- The relay cutover waits up to the kernel subscription deadline for online acknowledgments.
  A device that missed a private relay change may need a fresh invitation.

## Tests

`crates/remote/src/link/tests.rs` uses local endpoints and TLS fixtures for direct-only and
relay-only paths, a dead relay, live direct upgrade from relay bootstrap, relay replacement
and rejoin, framed data and limits, and signed enrollment, admission and roster retry.
`crates/remote/src/link/tests/nat.rs` uses Linux loopback proxies to model sequential
per-destination mapping with a 400-port gap and exact address-and-port filtering. It checks the
predicted path classification, that the host's observed mapping is remembered, and exchanges
frames on the original stream after stopping the relay.
`crates/remote/src/link/prediction.rs` checks the order of the remembered and fresh STUN windows,
port bounds, the alternating sweep, the sample's deadline before the dial on Tokio's clock, and
the tried line. `crates/remote/src/link/prediction/stun.rs` checks STUN response decoding.
`crates/app/tests/remote_settings.rs` checks the live RTT fallback, root-dot trimming, and that
Run again shows both progress stages and uses fresh client and host measurements.
`crates/kernel/src/remote.rs` tests the settings acknowledgment barrier on the GPUI clock.
`crates/app/src/remote.rs` covers the paired-host settings round-trip, host-key persistence and
damaged keys. `crates/app/tests/remote_pair.rs` covers client restart, reconnect and removal over
local iroh endpoints. The owner's spikes A and B qualify the office route and installed headless host.
