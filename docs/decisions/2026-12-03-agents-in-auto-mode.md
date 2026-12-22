# Agents act on their own in Auto mode

Superseded in part in 0.11.0 by [agents do what people do](2026-12-22-agents-do-what-people-do.md).

2026-12-03, decided with the owner.

- One rule: when a chat's permission mode is Auto or Full, its own action cards for `work`,
  `loop`, `resume_loop`, `council`, `assemble` and a new `define` are allowed at once. The card
  stays in the feed, marked "allowed automatically", as the record. Ask, Edits and Plan modes still
  wait for the user. Workers take that mode
  ([2026-12-02-mission-worker-mode.md](2026-12-02-mission-worker-mode.md)). New chats default to
  Auto, so this is the out-of-the-box behavior.
- Still refused or asked in any mode: Settings › Agents set to Never refuses workers, loops and
  Councils; a Council blocked on an unaccepted trusted checkout keeps its card waiting; resuming
  a plan after a trust checkpoint waits for the user. A patience or token budget pause resumes
  on `resume_loop` without asking in Auto or Full mode.
- A woken turn (a chat woken by a message, as a worker's report) keeps the owner's Auto or Full,
  so its cards and the workers it starts go by that mode; in the other modes it still asks.
- `work`, `loop` and `resume_loop` are offered to every chat of a named session, not only its
  conductor. Chats outside a named session still get an error from them.
- A new act, `define`, creates or changes a repo's defined process (`command`, `folder`, `ready`,
  `profile`). A new definition lets agents start it, so `proc` runs it next once it is accepted.
  Only a brand-new one without a `profile`, not named `check`, goes by the mode; changing a
  process agents may start, any `profile` and the gate process `check` keep the owner's card
  waiting in every mode, so an agent cannot read secrets through a profile or fake the gate.
  An Off or Read process is refused: its owner keeps it out of agents' reach.
- The tool descriptions and the cookbook tell the agent that in Auto or Full mode these actions
  run at once and it should use them on its own.

Why: the owner does not want to babysit an agent he has already put in Auto mode; the mode is
his consent to let it work, and a card per action defeats it.

Rejected: keeping the per-action confirmation cards in Auto mode; letting `define` raise an
existing definition's agent access.
