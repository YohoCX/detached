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
   in `crates/app/src/remote.rs`. A host with access enabled starts accepting streams. Clients
   start their endpoint on demand.
2. An invitation supplies the host's endpoint ID and address hints. With public relays enabled,
   iroh's n0 lookup can also resolve the ID. For enrollment, compare the relay fingerprint, then
   submit the signed proof. A joining device submits its own-relay grant before dialing that relay.
3. iroh probes the relay list, selects a reachable home relay by latency and discovers direct
   UDP paths in the background. A QUIC connection can carry requests while the path migrates.
   If ordinary traversal leaves a connection relayed, the client reads iroh's IPv4 QUIC
   address-discovery report and registers up to 128 consecutive ports above that mapping.
   The host probes the candidates on the open connection. The client reports a predicted
   path when the host's observation for the selected path ID matches a guessed address.
4. Each request gets an independent bidirectional stream on the connection. The bridge reads
   the four-byte kernel frame length and caps payloads at the kernel's frame limit.
   The host passes the authenticated peer key to `calls::serve`.
5. The host syncs its latest signed, revisioned roster over HTTPS. The sync worker retries after
   a failed push and after changes to its home relay connection. The host checks authorization
   locally even while an own relay still has a stale roster.
6. Changing the relay list projects the settings to existing subscribers before changing the
   host endpoint's map. Subsequent client opens use the projected relay URLs with the
   invitation's direct hints. The kernel takes a fresh snapshot after reconnect.

## Gotchas

- Public relays are enabled by default. A private-only setup uses the relays named in the
  invitation. An empty list with public disabled uses direct address hints.
- The host stores a private `remote-endpoint.key` in its data directory for headless startup.
  The desktop client stores its key through the existing token store.
- Own-relay control requests use HTTPS with the endpoint's TLS trust anchors. The full relay
  key binds the signature. The fingerprint supports visual comparison.
- Prediction uses an IPv4 mapping observed from iroh's UDP socket. It skips mappings reported
  as destination-independent. A private-only relay set needs a QUIC address-discovery listener
  on UDP 7842 to supply a mapping. `detached-server` currently serves WSS on TCP 443.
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
per-destination mapping and exact address-and-port filtering. It checks the predicted path
classification and exchanges frames on the original stream after stopping the relay.
`crates/kernel/src/remote.rs` tests the settings acknowledgment barrier on the GPUI clock.
`crates/app/src/remote.rs` covers host-key persistence and damaged keys. The owner's spikes A
and B qualify the office route and installed headless host.
