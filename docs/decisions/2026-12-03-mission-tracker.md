# A task checklist per mission

Superseded in 0.11.0 by [the plan that runs itself](2026-12-22-plan-runs-itself.md).

2026-12-03, decided with the owner.

- Each named session keeps a checklist in `tasks.json` beside its manifest
  (`crates/core/src/sessions/tasks.rs`): ids that only grow, a title, done, and who does it.
- The mission conductor edits it with the `track` act, without asking: it only touches the
  session's own list. The conductor guidance tells it to write the agreed plan there and tick
  items as they finish.
- A plan loop adds one task per step (`by: loop:<plan id>`) and ticks it when the step passes.
  A failed write is logged and never stops the loop.
- The owner adds, ticks and removes tasks in the session Overview. The progress ("3/7") shows on
  the session's sidebar row, and later on the board of sessions and missions.

Rejected: storing the tasks in the manifest, which session edits and provisioning rewrite under
the same lock and which other readers would have to parse in full; GitLab issues, as the board
shows only sessions and missions.
