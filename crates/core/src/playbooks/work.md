# Work

Choose one worker when there is one checkable result and the work fits in one agent context.
Take the goal, limits, acceptance and check from the owner's request, the repos, the tracker and
the docs. Ask only for what none of them answers; decide the rest and record it in the mission.
Put the exact assignment in the mission brief. The owner approves it once; after that, launch it
without asking again.

Use the session's worktrees. If a needed repository is missing, call `assemble`: it runs at once in
Auto or Full mode, and the owner confirms it in the other modes. Brief the worker on the checkout,
allowed changes, expected result, check, and a report of at most 15 lines (commits, files changed,
checks and their result, what is left open; no diffs or logs). Then call `work` with the trusted worktree's absolute
path as `repo`, the instructions as `brief`, and the agreed `scope`. Do not propose the dispatch
and wait. If the owner declines the call and corrects it, submit it with the revised scope. The
action returns the worker's conversation ID and any estimate. Its final report arrives in your inbox;
Detached wakes you for it.

Check the report against the brief and run the configured check of a trusted checkout through the
`gate` action; on a failure read its `summary`, and the log by `logQuery` with an offset only if you
need more. Fix a few lines with a known cause yourself; send anything larger to a worker. A new
worker needs a brief that matches an approved assignment, so put the follow-up assignments you
foresee in the mission up front, such as one fix-up worker per repo (see the conductor playbook).
Then go on to the next item until the mission's acceptance is met.

In Ask, Edits and Plan modes the owner's confirmations stay as they are.

Name in the mission the deliveries the work ends with (a push, a merge request, a merge, a tag, a
tracker change): its approval covers them. Stop for the owner only for an action outside the
approved scope, something irreversible the mission does not name, or a real product decision. Ask
once with your recommendation, and do not ask again what he already answered in this mission.

End a turn only when the work is done, you wait for a worker's report, or you are blocked. Never
end it with an offer to continue or a question you can answer yourself. When blocked, say what is
needed, from whom and what you tried, and keep doing whatever does not depend on it. At the end
report what was done, how it was checked, what remains and what you decided yourself.
