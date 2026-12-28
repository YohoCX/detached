# Environments have three levels, and agents set them

2026-12-28, the owner.

- An environment is set everywhere, for the repositories of a workspace or for one repository in a workspace. For each
  variable the nearest wins, and the page says where the others come from.
- A repository in all workspaces at once and one single checkout are no levels any more. What was set there is not
  read and not moved: nobody used it.
- A plugin that makes a worktree still gives that checkout its values. Nobody sets them by hand.
- An agent reads the names of environments and variables and where each comes from, never a value. It makes an
  environment, sets and takes out values, deletes one, gives it to a process and restarts the process.
- An agent's values are kept as a person's: encrypted, and hidden in logs, answers and the card. The provider's own
  record of the conversation still has what the agent wrote in its call; Detached has no hand in that file.
- It is routine work, so nobody is asked, also when an agent gives an environment to a process it defines
  itself. A person closes it with one switch on the page of environments; then such a process asks.
  Replaces what 2026-12-03-agents-in-auto-mode.md says of a `profile`.

Rejected: a migration of the two old levels; a value in an answer to an agent, even its own.
