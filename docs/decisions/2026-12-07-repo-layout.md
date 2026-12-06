# Where each kind of doc lives

2026-12-07, decided with the owner.

- The root holds `README.md` (what a user installs today), `CLAUDE.md` (rules for agents) and
  `LICENSE`, and no other doc.
- Everything else is under `docs/`, in the places and shapes of the
  [docs mechanism](2026-11-12-docs-mechanism.md): `INDEX.md` and the module docs in `crates/`,
  decisions in `decisions/`, plans in `plans/`, features in `BACKLOG.md`, bugs and shortcuts in
  `TECHDEBT.md`.
- `plans/` holds active plans only; a finished one is deleted once its lasting parts are decisions.
- `KEYMAP.md` and `THEMES.md` are contracts: a change to default chords or theme tokens updates them
  in the same commit.
- `releases/<version>.md` are the release notes; they are history and stay as written.
- `design/` keeps the canvases and notes of the
  [approved design](2026-11-27-design-stillness.md).

Rejected: plans and notes at the root, where they read as current after they ship; a wiki or docs
outside the repo, which agents cannot read beside the code.
