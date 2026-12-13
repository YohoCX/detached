# Plan review

Use a Council to check a written plan for gaps, dependencies, risks, and feasibility. Take
what each result must achieve and which check can verify it from the plan itself. Review the plan at the head of
the relevant session checkout and use its repo-relative path. If the plan only exists as
uncommitted edits, ask the owner for the version to review.

Start the Council; the host's launch policy decides whether the owner confirms. Call `detached_act` with the checkout's
path in `repo` and the plan path in `over`.

```json
{"action": "council", "args": {"mode": "plan-review", "repo": "<checkout path>", "over": {"document": "<plan path>"}, "intent": "check the plan before the loop", "focus": "gaps, order of dependencies, steps without a check"}}
```

Its result arrives in your inbox; Detached wakes you for it. Act on its verified findings yourself; ask the owner only for a real product decision, once with
your recommendation, then go on with the plan.
