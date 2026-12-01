# A cookbook for the agents inside Detached

2026-12-01, asked for by the owner.

- Agents in chats, missions and Councils get recipes for the host tools (`detached_read`,
  `detached_act`) from `{ playbook(name: "cookbook") }`, built in at
  `crates/core/src/playbooks/cookbook.md`, overridable per repo like the other playbooks.
  `detached_read`'s description points to it, so every agent learns it exists.
- Tests keep it true: every `graphql` block runs against the real schema (kernel), every `json`
  block names an existing action with its required arguments (core).
- It states only what the code enforces. The host tools never commit, push or move a ref; git in
  the agent's own shell follows the owner's permission mode, and the cookbook says so.

Rejected: a docs page only (agents never see it); a hard "agents cannot push" rule nothing enforces.
