# Retention of local records

Decided 2026-12-20 by the owner.

| What | Kept |
|---|---|
| Chat turn records | while the chat exists; deleted with it, their usage summaries kept ([2026-12-22](2026-12-22-quiet-ui.md)) |
| Inbox | the last 100 read messages per chat (unread are never pruned) |
| Ended Council runs | 90 days |
| Backups of the old plan loop (`refs/detached/loop/`) | 7 days after the plan ends |
| Usage cache | in memory for the turn records and summaries on disk |
| Plugin binaries | only those an installed plugin references |

Why: these grew without bound, in memory and on disk, over months of use.

Rejected: a fixed one-year window for turn records (a live chat would lose its own restore points).
