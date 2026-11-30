---
covers:
  - crates/kernel/src/waiting.rs
  - crates/app/src/waiting.rs
---
# kernel::waiting

## Purpose

The host keeps one observable queue of pending asks, ready Council fixes and stale docs.
Needs you, Overview, the session switcher, and the macOS Dock badge read it.

## Public API

- `Waiting::global(cx)` returns the entity to observe. `Waiting::get(cx)` borrows its current data.
- `Waiting::entries()` lists `Entry` values, with a checkout path and an `Ask`, `Fix` or `Doc` kind.
- `Waiting::ask(id)` resolves a pending ask by its host-generated id.
- `Waiting::has_ask(entity_id)` gives the waiting flag for an agent session, for chat summaries and R1.
- `Waiting::places(repo)` lists the workspace and session pairs that can open a checkout.

## Flow

1. The session indexes an ask when it keeps the reply. The first accepted answer, Stop, turn end,
   session end or release removes it. The index exposes the id used by `Session::answer` and
   `Session::answer_questions`.
2. The workspace rescan lists main checkouts and usable worktrees of visible sessions across
   workspaces. The index holds their docs and Council rounds resources even with no window.
3. A docs reload contributes each path whose covered files have newer commits. A Council reload
   contributes tracked fixes with a passing re-check that are awaiting disposition.
4. On Main checkouts, Overview lists the global queue. A named session's Overview shows the
   entries for that session. Needs you and the switcher can open an item in another workspace.

## Gotchas

- An ask holds a weak reference to its session. Its full input and questions live in the feed.
- Docs staleness is based on commits. A turn's advisory doc suggestions stay in its feed.
- Several workspaces can share a checkout. The index loads it once per path and keeps its places.

## Tests

- `crates/kernel/src/session/tests.rs` covers concurrent asks, rejected stale answers and removal
  on answer, cancel and release. `crates/kernel/src/council/tests/fixes.rs` covers Fix readiness
  and removal on discard.
- `crates/app/tests/sessions.rs` covers Overview, the switcher and Cmd+J across sessions.
  `crates/app/tests/docs.rs` covers cross-workspace stale doc navigation and clearing after a
  doc update. `crates/app/tests/council.rs` covers removal on merge.
