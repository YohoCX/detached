# Chat attachments, Detached as the files' default app, agents starting a Council

2026-11-26, the owner.

- The chat takes pasted and dropped images and dropped files, and collapses long pastes into a chip
  with a hover preview. A message sent while the agent works waits in a queue for the turn's end.
- A dropped file goes in with its contents (text up to 100 KB embedded); bigger files and binaries
  go as a link.
- An agent can start a Council: ask each time (the default), start without asking, or never. Trust
  rules do not change with it.
- Detached is the default app for code and Markdown files opened from the system, and edits and
  saves them in their tab. A file outside the workspace's repos opens as a plain tab without git;
  one inside a git repo offers to add the repo.
- Council's start form is steps on one page (what to review, how, who, access), the estimate and
  Start at the bottom.

Rejected: files as path links only (a tool call per file, maybe no permission outside the repo); a
Council an agent can only draft; read-only files with Open With only; default app for Markdown
only; preset cards on top of the form.
