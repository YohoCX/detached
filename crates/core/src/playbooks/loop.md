# Plan loop

Choose the loop when the work has several independently checkable results. Take the goal, limits,
acceptance and checks from the owner's request, the repos, the tracker and the docs; ask only for
what none of them answers, and record your other choices in the mission. Write ordered steps with
an item, its check, and any decisions or docs the worker may need. Identify the trusted repository
and stage branch. Put the exact plan in the mission brief: the owner approves it once, and after
that you call `loop` with the stage checkout, branch and ordered steps without proposing the plan
and waiting. Each step has an `item`, a `check` and optional `paths` for doc lookup. Include the
owner's token budget as `budget` when he set one. Auto or Full skips the separate launch
confirmation; the other modes keep it.

The runner dispatches one step at a time in a fresh worker session, resuming that session
for retries within the step. The worker commits on the stage branch and returns a typed
`report_step`. Leave all other refs and pushes to the owner. The runner verifies the SHA and
runs the gate before advancing. Use the inbox reports for progress; Detached wakes you for them.
Deal with a paused step yourself: use `resume_loop` with the plan id and guidance to retry it. A
trust checkpoint always needs the owner's confirmation to continue; a patience pause or spent
budget does too unless you are in Auto or Full mode. If the step is already done and committed,
give `resume_loop` its full SHA as `commit`: it is verified like a reported step and the plan goes
on. `stop_loop` ends a plan and frees its checkout. Workers run every command in the foreground;
a step that ends its turn to wait kills its command. After five failed attempts at one step the
plan stops. Let a rate-limited plan with a known reset wake on its own.

When the plan ends, check the result against the mission's acceptance and go on to the next item.
Ask the owner only for a decision outside the approved scope or a real product decision, once and
with your recommendation. End a turn only when the work is done, you wait for the plan's report, or
you are blocked; then say what is needed, from whom and what you tried. Report what was done, how it
was checked, what remains and what you decided yourself.
