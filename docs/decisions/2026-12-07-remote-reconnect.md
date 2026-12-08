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

## Remote Send in the Desktop 0.9.0 candidate

Recorded 2026-12-09. The candidate changes where a submitted prompt waits for confirmation.
Waiting for the host feed in the composer made Enter look unresponsive and kept the owner
from typing the next message.

- Once a connected send passes local validation, move its text and attachments into an outgoing
  row and clear the composer immediately. Keep the new draft independent of the pending message.
- Give each submission a receipt. The host queue or transcript confirms that receipt. On a
  lost acknowledgment, show delivery as unconfirmed. An explicit Retry first asks the host for
  the receipt. If it is missing, resend with the same receipt. Reconnecting alone sends nothing.
- A refusal leaves the submitted content available to retry or restore. Restoring it preserves
  the draft the owner has started in the meantime.
