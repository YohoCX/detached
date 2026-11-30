# Brainstorm

Use a Council when the owner needs several distinct approaches before choosing one. Ask
what outcome they want, what constraints apply, and how they will choose among the ideas.
Frame one question about the relevant checkout in the session. Ask the Council to describe the
scope of each approach.

Propose the Council and use the host's launch policy. Call `detached_act` with the checkout's
path in `repo` and the question in `over`.

```json
{"action": "council", "args": {"mode": "brainstorm", "repo": "<checkout path>", "over": {"question": "<question>"}}}
```

The Council groups and ranks ideas. Use the run id to track the Council and discuss the
ranked options in its tab with the owner before dispatching implementation.
