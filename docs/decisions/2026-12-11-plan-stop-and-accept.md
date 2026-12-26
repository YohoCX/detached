# Agents stop a plan and accept a finished step

Decision for 0.8.9, recorded 2026-12-11. The plan loop is gone since 0.11.3: see
[the plan that runs itself](2026-12-22-plan-runs-itself.md).

A step worker started `make check` in the background and ended its turn to wait. That ended the
step and killed the command; the conductor then finished and committed the step itself, but
`resume_loop` could only rerun it, and the paused plan kept its checkout with no agent action to
free it.

1. `stop_loop {plan}` stops a plan of the caller's own named session as the owner's Stop does:
   the step ends, the plan ends as stopped, the checkout is free when the action returns. It is
   offered with `resume_loop`; another session's plan is refused by name. Confirmation follows
   2026-12-03-agents-in-auto-mode.md: at once in Auto and Full, the owner's card otherwise. It
   does not need an app-started turn, so a turn the CLI began after a background notification can
   use it.
2. `resume_loop` takes an optional `commit` (full SHA). The paused step counts as reported with it
   and the `hint` as the summary, and gets the verification of any reported step (stage branch,
   descends from the step's start, clean worktree, the check). A pass goes on; a failure leaves
   the pause with the reason in the inbox. Only a failed step accepts one.
3. Step and worker prompts tell the agent to run every command in the foreground with a long
   timeout and never to end a turn to wait. Refusals of a busy checkout name the plan, its state
   and the two actions.

Rejected: a `skip_step` action (the commit is evidence the step is done, a skip is not); stopping
without a wait (the next `loop` would race the plan's teardown); an env var for the Claude CLI's
background timeout (none is confirmed by its documentation or `--help`).
