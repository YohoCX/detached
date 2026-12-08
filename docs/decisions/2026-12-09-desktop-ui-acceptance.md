# Verify desktop changes one feature at a time

Decision for the Desktop 0.9.0 polish, recorded 2026-12-09.

A screenshot exposed a redundant New chat row. Following the next action exposed the harder
problem: opening older chats left no practical way to manage them. A check for the presence
of a button alone would have passed both screens.

1. Reproduce the owner's route on a known revision. Give each feature its own starting state,
   action and observable outcome. Use an isolated application profile and disposable Git repos.
2. Drive the same route after the fix. Cover the states that can change its outcome, such as an
   empty list, a pending request, cancellation or reconnect. Check keyboard focus and a narrow
   window when they affect the control. For writes, verify the resulting file, Git ref or
   host record and check that a neighbouring item is intact.
3. Return a failed case for rework and repeat it on the fix. Record the revision, platform and
   result. Keep a platform-dependent case open until it runs on that platform.
4. Remove the temporary profiles, processes, sockets and worktrees created by the run.
   Keep screenshots, traces and raw matrices with the run. Put lasting product decisions,
   repeatable checks and outstanding release work in the repository.
