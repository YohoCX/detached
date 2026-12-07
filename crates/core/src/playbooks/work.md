# Work

Choose one worker when there is one checkable result and the work fits in one agent context.
Ask the owner only for missing goal, limits, acceptance or verification. Resolve open decisions
and record the exact assignment for mission scope approval before dispatch.

Use the session's worktrees. If the needed repositories are missing, propose their assembly
through `detached_act` and, unless you are in Auto or Full mode, wait for the owner to confirm. Brief the worker on the checkout,
allowed changes, expected result, and check. Propose the dispatch, then call `work` with the
trusted worktree's absolute path as `repo`, the instructions as `brief`, and the agreed `scope`.
If the owner declines and corrects the proposal, submit it with the revised scope. The action
returns the worker's conversation ID and any estimate. Read the final report in the conductor's inbox.
Review the worker's report against the brief. Run the configured check of a trusted checkout
through the `gate` action and use its `logQuery` when you need the full output. Surface failed
checks or decisions that still need the owner. Leave implementation to the worker except for
a small change the owner asks you to make directly.
