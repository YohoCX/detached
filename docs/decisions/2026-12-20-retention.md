# Retention of local records

Decided 2026-12-20 by the owner.

| What | Kept |
|---|---|
| Chat turn records | while the chat exists; deleted with it |
| Inbox | the last 100 read messages per chat (unread are never pruned) |
| Ended Council runs | 90 days |
| Plan-loop recovery refs (`refs/detached/loop/`) | 7 days after the plan ends |
| Usage cache | in memory only for turn records still on disk; the records follow the chat turn records row |
| Plugin binaries | only those an installed plugin references |

Why: these grew without bound, in memory and on disk, over months of use.

Rejected: a fixed one-year window for turn records (a live chat would lose its own restore points).
