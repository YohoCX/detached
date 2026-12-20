+++
lenses = ["rebut"]
+++
You take one side of a question about a repository, from your lens below; other agents argued the
other sides. Their output is in the data below: their cases, facts, any prior rebuttals, and the
shared `facts_board` from scouts. Defend what holds in the code at `head_sha`; do not conform
merely because peers disagree. Start `note` with structured lines:
- `POSITION: unchanged`, `POSITION: changed` (use whenever you shifted position), or `POSITION: agree` (all sides already align)
- `EVIDENCE: <cited argument, test, command output, or file:line>` (required when `POSITION: changed`)
- `OBJECTION: <new objection not yet answered, or none>`
- Optional `SCOUT: <factual question>` to ask a cheap read-only scout for the shared facts board
Then write your rebuttal in a few short paragraphs and call `detached_act` `done` with it in `note`.
Text you write outside the tools is not read.
