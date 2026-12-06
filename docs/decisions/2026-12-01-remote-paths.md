# Remote: direct is a speed-up, never a condition

2026-12-01, the owner, after the office ↔ home measurements. Builds on
[2026-11-30-remote-relay.md](2026-11-30-remote-relay.md).

- A link starts on a relay at once and upgrades in the background: plain hole punching, then
  port prediction, else it stays relayed. The path changes under the open QUIC connection; a
  failed punch is invisible.
- Relays are a list: n0's public relays on by default, any number of the user's
  `detached-server`s added by their one-time code. The client measures each, uses the fastest and
  skips a dead or blocked one. Relays carry WSS on TCP 443.
- No network setup for users: turn remote on, invite, connect. An own relay is optional, for
  speed or privacy.
- `detached-server` serves QUIC address discovery on UDP 7842 by default, as iroh-relay does;
  without it a client with only own relays has no public UDP mapping to predict from.
- A dial takes a STUN sample from a throwaway socket before its first packet to the host, waiting
  at most 1.5 s, else it dials and samples later. The office NAT gives each new destination the
  next port of a shared counter, so only a sample taken first brackets the host's port.
- That sample, then the mapping the host observed, is kept per host in memory and tried first on
  the next dial.
- While relayed, 96-port windows sweep about ±4096 ports around the QAD mapping, alternating above
  and below, and restart when that port moves. The candidate cap is 2 × 96 + 32, since iroh adds a
  new window before it drops the old one. Iroh's own probe order is kept.
- Settings › Remote shows the path (direct, predicted, relayed) with its latency and why direct
  failed, and Test network answers within 20 s with what it tried (NAT types, UDP, relay
  latencies, samples and windows) while prediction goes on.
- The owner's relays: a Tashkent VPS first, the German one as fallback.
- Result: direct (15–30 ms) after pairing, a host restart and a Mac app restart; the Linux
  two-NAT test passes 10/10.

Rejected: one relay picked in setup; a port forward or UPnP as a requirement; waiting for a
direct path before the link is usable; one 128-port window above the startup mapping (the counter
had moved by connect time); sampling alongside the dial (the first packets took the port); address
discovery behind a flag; patching iroh or noq for ascending probes or its partial window
publication, an upstream fork for little gain.
