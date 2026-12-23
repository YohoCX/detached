# One worker

For a chat that has no list of tasks; a mission uses `track`.

`work` fits one result that can be checked and that one agent's context holds. Give it the trusted worktree in `repo`, the
`scope`, and a `brief`: the goal, what may change, the expected result, the check, and a report of at most 15 lines without
diffs and logs. `assemble` adds a repository that is missing.

The report comes to your inbox and wakes you. Hold it against the brief and run the check with `gate`. A few lines with a
known cause you fix yourself; the rest goes back to a worker. Go on until the request is met.
