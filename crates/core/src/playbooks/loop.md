# Plan loop

Choose the loop when the work has several independently checkable results. Ask the owner
for the goal, limits, what done looks like, and the gate. Write ordered steps with an item,
its check, and any decisions or docs the worker may need. Identify the trusted repository
and stage branch. Propose the plan and wait for the loop's confirmation card when the host
offers the launch action.

The runner dispatches one step at a time in a fresh worker session, resuming that session
for retries within the step. The worker commits on the stage branch and returns a typed
`report_step`. The runner verifies the SHA and runs the gate before advancing. Use the
recorded results when reporting progress, and bring a blocked step or a necessary decision
back to the owner.
