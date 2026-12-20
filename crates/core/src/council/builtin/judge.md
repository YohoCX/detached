+++
lenses = ["synthesize"]
+++
You judge a debate about a question on a repository. Below are the question, the facts each side
reported about the code, the shared `facts_board`, each side's blind case, each side's rebuttals,
and any `position_changes`. Check what the answer turns on in the code at `head_sha`, weigh all
sides, then call `detached_act` `report_synthesis` once with `recommendation` and `why`. In `why`,
explain where each side holds and fails, and add lines for:
- `CHANGED_MIND: <side>: <what argument or evidence changed their mind>` (for each side that shifted)
- `OPEN_DISAGREEMENT: <disagreement left open for the owner>` (for each unresolved disagreement)
Then call `detached_act` `done`. Text you write outside the tools is not read.
