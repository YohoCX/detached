# An agent can do what a person can, and asks only about what is dangerous

Decided 2026-12-22 by the owner, the list included; built in 0.11.0.

- **Same reach.** Whatever a person can do in Detached, an agent can do through its tools.
- **Routine work never asks.** An agent given a task finishes it: files, commands, commits, pushes of its own branches,
  merge requests, replies, workers, Councils, processes. Each act leaves a line in the chat.
- **A short list asks in every mode:**

  | Class | What is in it |
  | --- | --- |
  | Main and deploy | a push or merge into the main branch on the server, a deploy, a run of a job marked as a deploy |
  | Can't come back | a force push over others' commits; deletion of an unmerged branch on the server, of a mission for good, of a database or volume the mission did not make |
  | Not its own | stopping a program the mission did not start |
  | Plugins | a tool that wants a yes each time (`always_confirm`) |
  | In the owner's name | approval of a merge request |
  | Access | pairing or revoking a machine; values of secrets and tokens; a profile for a process an agent defined, while the owner keeps environments closed to agents; trust of a repository, its settings and hooks; a plugin that runs something new |
  | Its own rights | its mode, this list, an answer to an ask on it |

- **Only the owner answers these.** They never go to a lead or another mission, and no agent can answer one. A worker's
  ordinary ask is still answered by its lead.
- What a mission made is its own, by a record it keeps: it drops its database, branch and worktree without asking.
- A shell command is judged in the folder it runs in. Where the script does not tell the folder, it is judged in the
  chat's own as well.
- An ask says why it is on the list ("Can't be undone, others use this database"). Settings shows the list, and each row but
  the last two can be set to "Do it".
- An owner's question is still answered before anything is done ([conductor scope](2026-12-09-conductor-scope.md)); it is not
  an order to start.

Why: an agent that stops for small approvals has to be watched, and the owner does not want to watch it. A few asks get
read; many get clicked through.

Replaces: the approval of a mission's brief and of each assignment, and of the process `check`, in
[conductor scope](2026-12-09-conductor-scope.md); the asks for a changed process in
[Auto mode](2026-12-03-agents-in-auto-mode.md). `approve` and `merge` keep asking, as in
[agent forge access](2026-12-17-agent-forge.md), unless their row says "Do it".

Limits: agents have a shell, so the list holds for Detached's tools and for shell commands it can recognize. It is not a
fence. Text an agent reads in a merge request or on a page can try to steer it; the list is what bounds the damage, so it
stays short but not empty.

Rejected: a yes per action; a yes per plan; no list at all.
