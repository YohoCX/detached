# Brainstorm

Use a Council when the owner needs several distinct approaches before choosing one. Take the
outcome, constraints and how he will choose from his request; ask only for what is missing.
Frame one question about the relevant checkout in the session. Ask the Council to describe the
scope of each approach.

Start the Council; the host's launch policy decides whether the owner confirms. Call `detached_act` with the checkout's
path in `repo` and the question in `over`.

```json
{"action": "council", "args": {"mode": "brainstorm", "repo": "<checkout path>", "over": {"question": "<question>"}, "intent": "options for the owner to choose from", "focus": "<what the options must satisfy>"}}
```

The Council groups and ranks ideas; its ranked summary arrives in your inbox and Detached wakes
you for it. Discuss the options with the owner: choosing among them is his decision, so ask once
with your recommendation, then carry on with the choice.
