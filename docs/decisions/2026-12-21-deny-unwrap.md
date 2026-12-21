# No unwrap or expect in app, ui and render

Decided 2026-12-21.

- `#![deny(clippy::unwrap_used, clippy::expect_used)]` at the roots of `crates/app`, `crates/ui` and
  `crates/render`; tests may unwrap. A failure goes to a notice, the status message or a default; a
  true invariant is restructured so it needs neither.

Why: CLAUDE.md's rule held only by review; the lint keeps it.
