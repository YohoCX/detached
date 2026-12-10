# Plan loop

Choose the loop when the work has several independently checkable results. Ask the owner
only for missing goal, limits, acceptance or verification. Write ordered steps with an item,
its check, and any decisions or docs the worker may need. Identify the trusted repository
and stage branch. Propose the plan and call `loop` with the stage checkout, branch and
ordered steps. Each step has an `item`, a `check` and optional `paths` for doc lookup.
Include the owner's token budget as `budget` when they set one. Record the exact plan for
mission scope approval before launch. Auto or Full may skip the separate launch confirmation.

The runner dispatches one step at a time in a fresh worker session, resuming that session
for retries within the step. The worker commits on the stage branch and returns a typed
`report_step`. Leave all other refs and pushes to the owner. The runner verifies the SHA and
runs the gate before advancing. Use the inbox reports for progress. Bring a blocked step or
necessary decision back to the owner.
Use `resume_loop` with the plan id and any guidance to retry a paused step. A trust checkpoint
always needs the owner's confirmation to continue; a patience pause or spent budget does too
unless you are in Auto or Full mode. If the step is already done and committed, give `resume_loop` its full SHA as `commit`: it is verified
like a reported step and the plan goes on. `stop_loop` ends a plan and frees its checkout.
Workers run every command in the foreground; a step that ends its turn to wait kills its command.
After five failed
attempts at one step the plan stops. Let a rate-limited plan with a known reset wake on its own.
