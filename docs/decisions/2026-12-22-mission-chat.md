# A mission opens on its chat

Superseded in part by [the frame](2026-12-22-frame-and-keys.md) (the room, the right column) and
[settings in five groups](2026-12-22-settings-five-groups.md).
Decided 2026-12-22 by the owner, who disliked how the chat used its space and how Settings were
laid out; built on `feat/quiet-ui`, the base of 0.11.0.

- **A mission is its chat.** Its row opens the tabs it had, or its chat when it had none. The room is
  one click further: its tab, or the row of the mission already open.
- **The mission stands beside its chat.** On a wide window the right side shows the same column as the
  room (stage, chats, tasks, checkouts) under Mission, and the old right rail under Activity. It gives
  way while the room itself is shown.
- **A mission is named by its first prompt** until the agent or the owner names it.
- **An empty chat puts the composer in the middle**, with recent conversations under it; a short chat
  starts at the top.
- **Copy is in sight** on code, tables, commands, output and answers; on one's own prompt it shows on
  hover. A table copies as Markdown.
- **Settings are a tree** of General, Agents & chat, Git & accounts, Devices & tools, Workspace &
  projects. Groups fold and stay folded; left and right fold and open the current one. The search also
  finds a page by a setting on it and shows which one.
- **Enter while the agent works** puts the message in the queue; Mod+Enter gives it to the agent at once.
- **A mission opens** at the first line not read yet, else at the end.
- **Notes on lines in Changes** gather and go to the agent as one message.

- **The panel** of a new mission is hidden until there is something in it, and comes beside the chat where the chat
  has 420 px and the panel 320; after that [their sizes are the person's](2026-12-26-every-size-is-a-share.md).
- **The next step** is one button for all repositories of the mission: `Fix it`, `Resolve` or `Finish`. It never merges
  (2026-12-25) nor [opens a merge request](2026-12-26-git-is-where-git-is.md): the agent does, and a person where git is,
  on the merge request's page, in the branch's menu or in the menu of the changed files. While agents work it is there only for a conflict,
  a failed check or a review.
- **The limit is out:** the chat says until when in every way of working; only one that works on its own goes on by
  itself then. `Try now` goes on at once, and so does a picked model whose limit is free. `Go on with …` names another
  agent only when one is on, logged in and not used up; it goes on in the same chat with the mission's memory.
- **Finish** shows what is left and what will happen to each thing; with nothing left it just finishes.

Rejected: the room as a mission's first screen (it says little before the first prompt); copy buttons
only on hover (they were not found).
