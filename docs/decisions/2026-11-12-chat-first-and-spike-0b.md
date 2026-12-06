# The chat moves to the new backend first, and spikes run before code depends on them

Superseded in part by [2026-11-16-claude-direct-connection.md](2026-11-16-claude-direct-connection.md): the chat moved to `kernel::Session` on Claude's direct backend, not to ACP.

2026-11-12, the owner.

- The chat moved to the agent host right after the host tools and skills, before any live Council
  step, so the owner lived on it while Council was built. The old path went only once every parity
  row held and the owner had used the new chat for 5 working days.
- A spike answers the platform questions (sandbox, argv, deny checks, every OS) before the code
  that depends on it is written.
- Why: parity gaps and platform failures show before code depends on them, and every later owner
  check uses the real chat instead of a debug view.

Rejected: the chat moved last, with a minimal Session view for checks; accepting the plans with
the spike's rows as tests to pass later.
