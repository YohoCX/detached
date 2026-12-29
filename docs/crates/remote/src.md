---
checked: 2026-12-07
covers:
  - crates/remote/src
  - crates/app/src/remote.rs
---
# crates/remote/src

## Purpose

`detached-remote` owns iroh and its own two-thread Tokio runtime, and turns authenticated QUIC
streams into the kernel's framed byte pipes. Device approval, revocation and workspace
authorization stay with the host kernel. Decisions: [transport](../../decisions/2026-11-27-remote-transport.md),
[relay](../../decisions/2026-11-30-remote-relay.md), [prediction](../../decisions/2026-12-01-remote-paths.md).

## Public API

- `Link::bind(key, relays, max_frame)` opens the endpoint and returns a bounded inbox of
  `Incoming { peer, pipe }`; `Link::open(addr)` dials a `BytePipe`; `close()` ends both.
- `id()`, `addr()` give the identity and invitation hints; `set_relays` swaps the relay map
  keeping live connections.
- `relay_latencies()`, `network_report()` (a plain `NetworkReport`) and `check_network(relays)`
  (a fresh report from a short-lived endpoint, five-second wait) serve diagnostics.
- `path(peer)` gives the selected route, RTT and `PathKind` (`Relayed`, `Direct`, `Predicted`);
  `try_direct(peer)` restarts prediction and answers within 20 s with what it tried.
- `Relays { public, owned }` (public on by default) and `OwnedRelay`; `Relays::urls()` validates.
- Own relay: `relay_identity(url)` (key and four comparison words), `enroll(relay, code)`,
  `grant(relay, revision, expires_at)`, `admit(relay, host, grant)`, `sync_roster(relays, roster)`.
- App side (`crates/app/src/remote.rs`): `client(cx)` and `host(cx)` start endpoints lazily;
  `open(link, addr)` makes a kernel pipe; `connect(addr, workspace, cx)` returns a paired `Remote`.

## Flow

1. Startup reads the device roster and the `remote_relays` block; a host with access on accepts
   streams. The client reconnects each `remote_hosts` entry in the background while staying local.
2. An invitation brings the host's endpoint id and hints; with public relays n0 lookup can resolve
   the id. A joiner submits its own-relay grant (`admit`) before dialing that relay; a refusal
   still dials with any access it has.
3. On approval the client saves the host's name, id, relay URLs, direct addresses, workspace and
   last seen; Remove and revocation clear it.
4. Each request is its own bidirectional stream; the bridge reads the four-byte kernel frame length,
   caps payloads at `max_frame`, and the host passes the authenticated peer key to `calls::serve`.
5. Before an IPv4 relay-capable dial's first packet the client waits up to 1.5 s for a fresh STUN
   sample (Cloudflare, Google; DNS warmed at link start, 2 s); without one it samples later.
6. Each host's first sample, then the address the host observed on a direct path, is remembered
   in memory per endpoint id for the life of the link.
7. On a relayed connection prediction advertises windows: the remembered port (-4..+16 if
   observed, +64 if sampled), then 64 above the fresh sample (or 64 below a late one).
8. Without either, ordinary traversal gets 5 s first. The fallback sweeps 96-port windows every
   2 s, alternating around iroh's QAD mapping to ±4096, restarting when it changes, retrying on a
   new report or after 60 s.
9. A path is `Predicted` when the host's observation for its path id matches an advertised guess.
10. The host pushes its signed, revisioned roster to own relays over HTTPS, retrying after
    failures and home-relay changes; it still authorizes locally against a stale relay roster.
11. A relay change projects settings to subscribers, waits for their acknowledgment, then changes
    the host's map. Clients save the projected URLs, refresh direct hints and track last seen.
12. Settings › Network › Check runs `check_network` on both machines, then `try_direct` on the
    live connection; the relay keeps carrying traffic and prediction goes on after the 20 s check.

## Gotchas

- Public relays off with no owned relay leaves only direct address hints.
- The host keeps `remote-endpoint.key` and its preferred UDP port (`remote-endpoint.port`) in its
  data directory for headless start and direct reconnects; the desktop client keeps its key in the
  token store.
- Own-relay control uses HTTPS with the endpoint's TLS roots; the full relay key binds signatures,
  the four words are for eyes only.
- The STUN sample must precede the first packet to the host, which may create the mapping; it
  matters on NATs that allocate from a shared counter.
- The fallback uses iroh's IPv4 mapping and skips destination-independent mappings.
- iroh adds a window's candidates before dropping the old, so `MAX_CANDIDATES` is 2 × 96 + 32.
- Guesses register in ascending order, serialized per endpoint, expire after the traversal window
  and are filtered from invitation hints.
- The relay cutover waits up to the subscription deadline for acknowledgments; a device that
  missed a private relay change may need a fresh invitation.

## Tests

- `crates/remote/src/link/tests.rs`: `direct_only_uses_the_invitation_address_and_checks_the_frame_limit`,
  `relay_only_skips_a_dead_relay_and_rejoins_after_a_change`,
  `a_relay_bootstrap_upgrades_the_live_connection_to_direct_udp`,
  `own_relay_enrollment_admission_and_roster_sync_recover_a_lost_reply`.
- `crates/remote/src/link/tests/nat.rs`: `prediction_upgrades_a_live_stream_through_two_nats`
  (Linux loopback NAT proxies).
- `crates/remote/src/link/prediction.rs`: window order and bounds, the sweep, the sample deadline
  before the dial, the tried line; `prediction/stun.rs` decodes STUN.
- `crates/kernel/src/remote.rs`: `relay_changes_wait_for_the_settings_acknowledgement`.
- `crates/app/src/remote.rs`: `paired_hosts_round_trip_in_settings`,
  `the_host_identity_survives_restart_and_a_damaged_key_is_refused`.
- `crates/app/tests/person/pairing.rs` (pairing, restart, reconnect, removal over a real link),
  `person/machines.rs` (relays, network check) and `remote_pair.rs` (a third device).
- Run: `cargo test -p detached-remote`, `cargo test --workspace --test person -- pairing::`, or `make check`.
