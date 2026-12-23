# A plan read by others

A `plan-review` Council fits a written plan of many tasks, before the first one starts. It reads the plan as committed at
the head of the checkout: commit it first.

```json
{"action": "council", "args": {"mode": "plan-review", "repo": "<checkout path>", "over": {"document": "<plan path>"}, "intent": "check the plan before the work", "focus": "gaps, order of dependencies, tasks without a check"}}
```

Its findings come to your inbox and wake you. Correct the plan yourself and go on.
