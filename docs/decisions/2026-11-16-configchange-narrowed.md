# A mid-turn change to commands, agents or `.mcp.json` no longer ends Claude's turn

2026-11-16, on the owner's "do all of it".

- On Claude's backend `.claude/commands/**`, `.claude/agents/**` and `.mcp.json` are blocked trust
  paths: the `ConfigChange` block keeps the old ones for the running turn. ACP backends name no
  blocked path.
- The block carries the running turn, no further. The turn's end re-hash ends the session when a
  fingerprint moved; a change made between turns ends it at the next turn's start check.
- Why: the spike found no source whose hook ran before the block, on any OS, so ending the turn
  early only cost the owner turns.

Rejected: ending the turn at once on a changed command or agent.
