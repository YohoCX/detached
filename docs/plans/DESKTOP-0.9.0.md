---
covers:
  - crates/app/src/chat
  - crates/app/src/sessions
  - crates/kernel/src/host
---
# Desktop 0.9.0 UI acceptance

**Status (2026-12-09).** The polish is on the local branch `qa/desktop-090-candidate`,
tip `9aa712ddc56394711fc6e5b99020585eb8f944ff`. The 0.8.6 patch on main includes
Copy Absolute Path. The session navigation, prompt delivery and Finish work changes described
below are for 0.9.0.

## What Linux covered

The full per-control run used `699003b033b2e11b2a1f7fef6faee168a8c4e134`. All 107 UX
tasks passed acceptance. Of 138 tasks overall, 136 were accepted. The matrix covered 917 UI
controls and 94 commands across 24 routes. Linux passed 1,005 of the 1,011 cases. Native
windows at 1440×900 and 960×680 passed smoke. Copy Absolute Path and a terminal test fix
were added to the branch after this run.

Four routes exercised changes across screens: reopen a conversation through the archive,
recover a remote send and the following draft, resolve an external file edit and complete
Review, and reopen the Finish work summary after restarting.

For regressions in adjacent screens, keep these checks with the feature that owns them:

| Surface | Observable result |
| --- | --- |
| Git status and Review | A slow or unavailable checkout remains identifiable. Overview and Review agree on the eligible merge targets, excluded checkouts and reason for each blocker. |
| Editor and Diff Notes | Saving through the toolbar, shortcut or close prompt preserves both versions of an externally changed file until the owner chooses. Unsent review notes can be recovered. |
| Processes, Settings and Council | A duplicate process name preserves the existing command and permissions. Navigation, approval dialogs and a failed Council Fix launch preserve edited drafts. |
| Events and worktree removal | Clearing filtered events preserves other and newly arrived entries. A protected checkout offers no force removal. |

## Checks still open

1. **QA-01, macOS menus.** On a Mac, use a disposable profile and a second visible app.
   Exercise Hide Detached and restore its window. Use Hide Others and Show All. Minimize
   and restore from the Dock. Toggle Zoom and check the split-view case. Use Quit Detached
   and ⌘Q, relaunch and check the saved state. Record the outcome for each of the six menu
   actions.
2. **OPS-06, platform parity.** Run `make check` and `make smoke` on the same candidate
   revision on Linux and macOS. Record the SHA and results together with the native menu
   checks. If the release candidate changes, rerun the affected routes on the new revision.

## Decisions for integration

- [Session navigation and worker history](../decisions/2026-12-09-session-navigation.md)
- [Remote Send and lost acknowledgments](../decisions/2026-12-07-remote-reconnect.md#remote-send-in-the-desktop-090-candidate)
- [Conductor scope and owner approval](../decisions/2026-12-09-conductor-scope.md)
- [Finish work and workspace history](../decisions/2026-12-09-finish-work.md)
- [Feature-by-feature UI acceptance](../decisions/2026-12-09-desktop-ui-acceptance.md)

0.8.7 (main, 2026-12-09) already changed what this branch touches: the session row's frame and
New chat button (`crates/app/src/shell/rails.rs`), no End item for a turn the agent ran on its own
(`crates/kernel/src/session.rs`), and `agent` on `work` and `loop` (`crates/kernel/src/session/work.rs`,
`plan_loop.rs`). Keep one version of each when rebasing.

At merge, reconcile the version-specific notes in the module docs with the code. Close QA-01
and OPS-06 after the native checks pass and retire this plan when its remaining work is complete.
