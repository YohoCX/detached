# Read-only repositories (knowledge base)

2026-12-16, decided with the owner.

- **Per-workspace setting.** Read-only repositories and folders live in `settings.json` under their
  own top-level `"knowledge"` block (`workspace_id -> [path, …]`) written through `AppState::update`.
  Marking a folder marks every repository under it; making one repository inside a read-only folder
  writable expands the folder entry into its remaining siblings so the rest stay read-only.
  `RepoInfo.read_only` carries the resolved flag to the kernel, UI and remote host projections.
- **Core write guards.** One check (`knowledge::require_writable`) guards every write entry point in
  core: checkout/stash, branch create/delete/remote-delete/upstream/prune, worktree create/remove,
  chat turn snapshots/restores, file saves (repo and loose), session/mission provisioning/adoption/
  acceptance/plan-loop, Council/Fix trees and MR pinning, and git-dir store writes/moves/defaults.
  A path matches if any existing workspace marks it, an ancestor folder, or its main repo (for linked
  worktrees) read-only. Fetch, auto-fetch, and fast-forward-only Pull ("Update") stay allowed.
- **Agents and host tools.** Every `Kind::Chat` session (single-repo, mission conductor and worker)
  gets its workspace's read-only repos on `Spec.knowledge`. `Spec::instructions()` appends
  `Knowledge base, read only: <name> — <path>` for every backend.
  - **Claude:** `--add-dir` for each knowledge root, `--disallowedTools` rules denying
    `Edit`/`Write`/`MultiEdit`/`NotebookEdit` and mutating `Bash` patterns there, plus `denyWrite`
    when sandboxed.
  - **Codex:** knowledge roots are excluded from `writable_roots`/`writableRoots` while keeping
    Codex's default full read access (`readOnly` / `workspaceWrite`) and named in
    `developerInstructions`.
  - **Antigravity / ACP:** ACP's `additional_directories` has no read-only mode, so knowledge roots
    are omitted from `additional_directories` and exposed through prompt instructions and
    `detached_read`.
  - **GraphQL & acts:** `Workspace.knowledge` lists `[WorkspaceRepo!]!`, `Repo.readOnly` flags
    read-only repos, `workspace.available` excludes them, `availableSearch` reads them, and
    `detached_act` refuses write/execution actions (`proc`, `define`, `gate`, `council`, `assemble`,
    `work`, `loop`, `mission`) targeting them.
- **UI.** Read-only repos sit in a collapsible "Knowledge base" group below writable repos in the
  sidebar with a book icon and "Read only" badge, also shown in the Repository settings page and
  repo pickers. Write actions are hidden/disabled (sidebar menu, branch pill, file viewer with a
  "Read only" header badge, Worktrees, Sharing, Council); Pull is labelled "Update"; the new-session
  repo picker excludes read-only repos.

Rejected: OS-level `chmod -w` or filesystem locks (breaks external git tools the owner may run);
passing knowledge roots into ACP's `additional_directories` (grants write access without a read-only
protocol flag).
