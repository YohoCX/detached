# RM37b: sample the NAT port at connect time

2026-12-01, decided with the owner. [Office measurements](../../PLAN-REMOTE.md#network).

- A new relay-capable dial samples the IPv4 port from a throwaway STUN socket. The office
  NAT's counter advances across sockets, so the sample can predict the endpoint's port
  toward the host. The first prediction window runs alongside ordinary traversal.
- While relayed, sweep bounded windows from the QAD mapping for networks with a different
  allocator. Retry after a backoff or a new report. Keep the open QUIC stream usable on the relay.
- The single 128-port window above the startup mapping missed the office route because the
  counter had advanced by the time the link was opened.
