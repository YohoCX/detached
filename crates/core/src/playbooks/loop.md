# Steps one after another

For a chat that has no list of tasks; a mission puts its steps on the list with `track`, each `after` the one before.

`loop` fits several results that can each be checked and build on one another. Give it the trusted stage checkout, its branch
and the ordered steps, each with an `item`, a `check` and the `paths` it is about.

A fresh worker does each step, commits on the stage branch and reports the commit; Detached checks it and goes on. Reports
come to your inbox and wake you. A paused step is yours: `resume_loop` with a `hint` tries it again, with the full SHA as
`commit` accepts a step that is done already, and `stop_loop` ends the plan and frees its checkout. A pause for a limit
ends by itself. After five attempts at a step the plan stops.

At the end hold the result against the request and go on with what is left.
