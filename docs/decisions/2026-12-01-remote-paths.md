# Remote: direct is a speed-up, never a condition

2026-12-01, the owner ("а как сделать так чтобы не зависать от таких сетей"; "да, делай всё"). Builds on
[2026-11-30-remote-relay](2026-11-30-remote-relay.md). Measurements: PLAN-REMOTE.md, Network.

## Decided

- **A link starts on a relay at once and upgrades in the background:** plain hole punching, then port prediction
  (the client advertises its next ports above its STUN mapping, ascending; the host probes them), then stays relayed.
  The path changes under the open QUIC connection; a failed punch is invisible.
- **Relays are a list, not a choice:** n0's public relays on by default, any number of the user's
  `detached-server`s added by their one-time code. The client measures each and uses the fastest; a dead or blocked
  relay is skipped. Relays carry WSS on TCP 443.
- **No network setup for users:** remote is turn on, invite, connect. An own relay is optional, for speed or privacy.
- **Diagnostics in Settings › Remote:** the path now (direct, predicted, relayed) with latency, why direct failed in
  plain words, and Test network (NAT type on both ends, UDP, relay latencies).
- **The owner's relays:** a Tashkent VPS first, the German one as fallback.

## Rejected

- One relay picked in setup; a manual port forward or UPnP as a requirement; waiting for a direct path before the
  link is usable.
