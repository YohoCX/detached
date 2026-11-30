# Work

Choose one worker when there is one checkable result and the work fits in one agent context.
Ask the owner for the goal, limits, what done looks like, and how to check it. Resolve open
decisions before dispatch.

Use the session's worktrees. If the needed repositories are missing, propose their assembly
through `detached_act` and wait for the owner to confirm. Brief the worker on the checkout,
allowed changes, expected result, and check. Propose the dispatch and use the `work` action
when the host offers it.
Review the worker's report against the brief and surface failed checks or decisions that
still need the owner. Leave implementation to the worker except for a small change the owner
asks you to make directly.
