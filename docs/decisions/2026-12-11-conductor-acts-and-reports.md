# A conductor acts after the approval and reports at the end

Decision for Desktop 0.8.9, recorded 2026-12-11. It refines [the owner approves the mission](2026-12-09-conductor-scope.md)
and [agents in Auto mode](2026-12-03-agents-in-auto-mode.md).

On 2026-12-10 the owner said he does not want agents to stop and wait for "go on": he gives a
conductor a task in Auto or Full and wants to check the result. In his transcripts 50 turns ended
asking permission for work the agent could do and already owed. One agent named the cause: the texts
Detached gave it contradicted each other ("use these actions on your own in Auto or Full" against
"ask the owner for the goal, limits, acceptance", "propose the dispatch, then call `work`",
"propose the plan", "bring a blocked step back to the owner").

- The texts say one thing. Start from the owner's request; ask only for what the repos, the tracker
  and the docs do not answer; make every other choice and record it in the mission.
- One approval per mission: the goal, limits, acceptance, checks and exact assignments, requested
  once. After it the conductor launches what it covers and does not propose a dispatch, plan or next
  phase and wait. In Auto and Full it dispatches, checks reports against the brief, runs the gate,
  fixes within the scope and goes on until the acceptance is met.
- A turn ends when the work is done, when the conductor waits for a report or a watch, or when it is
  truly blocked; then it says what is needed, from whom and what it tried, and does what does not
  depend on it. Never an offer to continue.
- Still the owner's, in every mode: the approval, an action outside the approved scope, something
  irreversible the mission does not name, a real product decision. The conductor names the
  deliveries the work ends with (push, merge request, merge, tag, tracker change) in the mission, so
  its approval covers them. Asked once with a recommendation, not
  again once answered in the mission. Ask, Edits and Plan keep their confirmations.
- The conductor reports at the end: what was done, how it was checked, what remains, what it decided.

Rejected: dropping the mission approval. It is code, binds the exact assignments, and is what stops a
worker starting from a mere question. A launch that differs from the approved assignment is still
refused, so a follow-up worker needs its assignment in the mission up front; a failure is fixed by
the conductor itself. Also rejected: a new setting for "never ask"; the texts were wrong, not the
modes.
