# A mission worker takes its conductor's permission mode

2026-12-02, the owner ("нужно решить эту проблему", on a mission worker that asked before every edit).

## Decided

- A worker the conductor starts with `work` opens in the conductor's permission mode, along with its provider,
  model and effort. A conductor in Auto or Full access gets a worker that does not stop for each edit.
- Plan loop steps keep running in Full access.
- Dispatching a worker turns on the conductor's "Wake on messages", so the worker's report wakes it. The owner
  can turn it off again in the chat's menu.

## Rejected

- **Workers always in asking mode:** each edit and command waited for the owner in a chat nobody was watching,
  and switching the worker's mode by hand was the only way out.
