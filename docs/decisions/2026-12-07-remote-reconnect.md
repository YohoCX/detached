# Remote: a fresh snapshot on every connect, writes never replayed

2026-11-30, the owner, with [full access](2026-11-30-remote-full-access.md). Recorded 2026-12-07.

- Every connect checks protocol and build versions, then takes a fresh snapshot; a mismatch shows
  both versions and refuses workspace calls.
- While disconnected the client keeps cached reads and drafts, cancels abandoned queries and
  pauses new writes, answers and PTY input. Accepted writes and turns keep running on the host.
- Writes and keystrokes are never queued or retried. A lost ack shows the outcome as unknown and
  reconciles from host state; a prompt stays in the composer until the feed confirms it.
- The first valid answer to an ask wins, whichever client sent it.

Rejected: offline write replay, which would apply a write against host state that moved meanwhile.
