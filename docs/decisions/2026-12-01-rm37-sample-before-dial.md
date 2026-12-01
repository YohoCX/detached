# RM37c–f: sample before the first packet, keep the mapping, bound the check

2026-12-01, decided with the owner after the office ↔ home retest. Builds on
[RM37b](2026-12-01-rm37-connect-time-prediction.md); [office measurements](../../PLAN-REMOTE.md#network).

- The STUN sample is taken before the first packet to the host. The dial waits for it at most
  1.5 s (STUN DNS is warmed when the link starts); without one it dials and samples later, and the
  window then lies below the late sample. The office NAT gives the host's IP the next port of a
  shared counter, so only a sample taken first brackets it.
- A host's first sample, and then the mapping the host observed, is kept per host and tried first
  on the next dial or check. It lives in memory for now.
- Sweep windows are 96 ports and the candidate cap is 2 × 96 + 32 = 224: iroh adds a new window's
  candidates before it drops the old ones, and a 160 cap cut most of the next window. The sweep
  covers about ±4096 ports around the QAD mapping, alternating above and below, and restarts when
  the QAD port moves.
- Test network answers within 20 s with what it tried (STUN sample, remembered and QAD mappings,
  windows and port range); prediction keeps going in the background.

Result: direct (15–30 ms) after pairing, after a host restart and after a Mac app restart; the
Linux two-NAT test passes 10/10.

Rejected:
- Sampling alongside the dial (RM37e): the first packets to the host could take the port before
  the STUN packet, and the route stayed relayed after an app restart.
- Waiting for the connection to drop the old window: iroh 1.5 exposes no view of a connection's
  candidates.
- Working around iroh's partial window publication (`trigger_holepunching` reads the newest
  address set, not the one noq holds): ours could only make it rarer; it belongs upstream.
