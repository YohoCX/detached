# Plan review

Use a Council to check a written plan for gaps, dependencies, risks, and feasibility. Clarify
what each result must achieve and which check can verify it. Review the plan at the head of
the relevant session checkout and use its repo-relative path. If the plan only exists as
uncommitted edits, ask the owner for the version to review.

Propose the Council and use the host's launch policy. Call `detached_act` with the checkout's
path in `repo` and the plan path in `over`.

```json
{"action": "council", "args": {"mode": "plan-review", "repo": "<checkout path>", "over": {"document": "<plan path>"}}}
```

Use the run id to track the Council. Discuss its verified findings and settle any owner
decisions before dispatching the plan.
