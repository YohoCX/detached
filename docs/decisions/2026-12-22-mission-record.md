# A mission leaves a record, on every device

Decided 2026-12-22 by the owner; extends the spending kept by [Quiet UI](2026-12-22-quiet-ui.md).

- **Ledger.** One line per turn: id, device, time, mission, chat, provider, model, tokens, cost, outcome; one per chat and
  mission: title, repositories, created, ended, deleted. No text of a conversation.
- **Archive** hides a mission and keeps everything. **Delete** removes the conversation, worktrees and restore points and
  leaves its line. The line is written by the operation that deletes. Erasing the line too is a separate choice.
- **History** is one list of live, archived and deleted missions with totals.
- **Devices.** A device reads the missions of each machine it is paired with and keeps the last record of each, shown
  with its date while that machine is off; the record goes when the machine is removed or takes its access back. A turn
  counts once, by its id. That a host always on collects from all, so two laptops need not be online together, is not
  built ([backlog](../BACKLOG.md)).
- Percentages of a limit belong to the account: the latest value is shown, never a sum. Spending of a CLI outside Detached
  is not in it.

Rejected: deleting the trace with the mission (the owner wants to know that it was and what it cost).
