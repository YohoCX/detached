# A worktree whose directory is gone counts as vanished

Decided 2026-12-21, after an agent that archived its own session left `fatal: cannot change to …`
errors in Activity.

- At turn end, in status refresh and in the watcher, a session worktree whose directory is gone has
  no changes, no status and raises no notice, also when it disappears between the check and the git
  call. A git error on an existing directory still surfaces.

Rejected: ordering the archive after the turn end, which an agent's own tool call cannot wait for.
