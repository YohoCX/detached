# Finish work records the outcome in the workspace

Decision for Desktop 0.9.0, recorded 2026-12-09.

Closing a tab only dismisses a view. The owner also needs a way to finish a session, see what
will stop, and later recover a short account of the work.

1. Offer **Finish work** for a named session or its whole workspace. Preview the affected
   sessions, active agents and processes, drafts and working copies. The owner can cancel,
   wait for active work, or explicitly stop the listed work. New work discovered after the
   preview requires attention before resuming.
2. Preserve drafts and working copies, archive the selected sessions and close their tabs.
   Finishing one workspace leaves its neighbours running.
3. Start a durable record on the host before applying the first change. Keep the goal, result,
   checks, remaining work and the outcome of each step in the workspace's `work-history.json`.
   The note stands on the mission's page in History. Record the reason when an agent confirms
   a stop and leave the reason unknown if it cannot be established.
4. After interruption, resume from the recorded steps. If the final acknowledgment was lost,
   recover the completed record. Repeating Finish must produce one summary per operation.
   A stopped finish holds its own mission alone, and Cancel lets it go (2026-12-25).

A blanket stop on window close would lose the distinction between dismissing a view and
ending work. Writing the summary only after cleanup would lose the recovery point on a disconnect.
