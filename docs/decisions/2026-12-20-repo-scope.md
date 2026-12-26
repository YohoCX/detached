# Multi-repo scope and shared repository picker

2026-12-20, settling the repo-scope audit shipped across `crates/kernel`, `crates/ui` and
`crates/app`.

- **Session-clamped helpers:** `Workspace::session_repos()` and `Workspace::session_current()`
  (`crates/kernel/src/workspace.rs`) define the repositories visible in the active session.
- **One shared picker:** single-repo views (MRs, Pipelines, Branches, History, Changes, Processes,
  Council, Docs, Files, Search, Plugin tabs) use `repos::repo_picker` / `RepoScope`
  (`crates/app/src/repos/picker.rs`) over `ui::repo_picker` (`crates/ui/src/repo_picker.rs`),
  defaulting to `session_current()` until pinned. Aggregate views offer "All repos", show each
  row's repo as a muted `ui::repo_chip`, and target the row's repo on every item action.
- **Stable global current repo:** picking a repo inside a view never changes `Workspace::current()`.
  Only the Repositories sidebar and the title bar change `Workspace::current()`; Explorer clicks do
  not.
- **Global actions and title bar:** global single-repo actions (`vcs.*`, `mr.create`,
  `pipeline.run`, `Cmd+9`, `agent.chat`) act on the focused view's repo, or prompt via
  `search::choose_checkout` (`crates/app/src/search/mod.rs`) when focus is on Overview or an "All
  repos" view in a 2+ repo session. Bulk `vcs.fetchAll`, `vcs.pullAll` and `vcs.pruneAll` act on
  `session_repos()`. Title-bar Branch and MR chips follow `session_current()` (prefixed with the
  repo name when 2+ repos exist, `crates/app/src/forge/chip.rs`), while the CI badge aggregates
  `session_repos()` (`crates/app/src/forge/badge.rs`).
- **Terminals (2026-12-25):** a terminal asks nothing. It opens in the nearest folder that holds the
  mission's checkouts, or the workspace's main ones on Home; the strip's `+` names each of them.
- **Agent scope:** GraphQL `workspace.current` (`crates/kernel/src/host/exec.rs`) is the agent's
  own repo (`spec.repo` in single-repo chats, `null` in multi-repo session chats); UI clicks never
  change it.

Why: views silently acting on a different repo than the one shown caused cross-repo mistakes in
multi-repo sessions, and per-view pickers drifted in behavior and styling.

Rejected: letting view-level repo pickers or Explorer clicks mutate `Workspace::current()`;
defaulting ambiguous global actions to the first repo when 2+ repos are in the session.
