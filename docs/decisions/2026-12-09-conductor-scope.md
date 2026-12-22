# The owner approves the mission and its assignments

Superseded in part in 0.11.0 by [agents do what people do](2026-12-22-agents-do-what-people-do.md): no approval of a brief or
an assignment.

Decision for Desktop 0.9.0, recorded 2026-12-09. It extends the
[mission workflow](2026-11-27-missions.md) and its [task checklist](2026-12-03-mission-tracker.md).

A conductor mistook an empty session for an empty workspace, then started a worker after a
question from the owner. A tool's permission mode and a task's check mark cannot establish
what the owner agreed to run.

- Answer an owner's question before taking action. For a mission, read the cookbook and
  mission state. Record its goal, limits, acceptance criteria, verification and unresolved
  decisions. The mission read exposes the stage, missing facts and next step after a restart.
- Discover repositories with a read. `workspace.available` lists workspace repositories,
  `workspace.repos` lists attached checkouts and `awaitingRepos` explains provisioning
  problems. For a source search, identify the revision or working tree. Reading an available
  repository must leave session membership and Git state intact.
- Bind owner approval to the revision of the brief and the proposed worker or loop assignment.
  A changed assignment requires fresh approval. Auto mode still needs that agreement.
  A repeated launch request with the same request ID returns the existing result.
- A worker report records the last observed action, stop reason and initiator when known,
  plus checkout changes and commits relative to the starting state. Preserve an unknown
  outcome when the process disappears without reporting a reason.
- Creating or replacing the exact process named `check` needs owner approval. Report the
  missing definition, trust or access when `gate` is unavailable. Suggested checks are
  proposals until the owner accepts a definition.
