# Agents message each other as Claude Code sessions do

2026-11-10, the owner: "make it work the way Claude Code does".

- Sessions in the client send each other messages that arrive by themselves, marked as coming from
  an agent and not from the user.
- Why: coordinated agents without the owner carrying text between tabs.

Rejected: a shared room every agent reads; messages pasted into the receiver's prompt as if the
user wrote them.
