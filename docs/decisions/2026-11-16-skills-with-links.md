# Skills with a link inside load as the CLI loads them

2026-11-16, on the owner's "do all of it".

- A skill Claude reads itself (`~/.claude/skills`, a trusted repo's `.claude/skills`) loads as the
  CLI loads it, links and all.
- A skill Detached passes through the session's plugin (`~/.agents/skills`, the store's skills)
  keeps its links as links.
- A repo-shared skill (`<repo>/.detached/skills`) is a trust item: a link out of the skill's folder
  is refused, since the trust hash cannot cover its target; a link inside it is hashed by its
  target text.
- Special files (sockets, devices, pipes) are refused everywhere.
- Why: the owner's own skills are his; refusing them made Detached weaker than the bare CLI. The
  limit stays only where a hash has to stand for the content.

Rejected: copying a link's target into the plugin (a `.venv` in every session); keeping the
refusal.
