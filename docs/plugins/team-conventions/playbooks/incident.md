# Incident

Run a focused mitigation mission before planning a permanent refactor.

1. Confirm blast radius, affected services, and the failing signal from repos, logs, and tracker context.
2. Separate immediate mitigation (revert, feature flag, config fix, or targeted patch) from follow-up hardening.
3. Put the smallest safe fix on the task list with `track`: its scope, its check and its rollback path.
4. Ask in its brief for a regression test of the failure mode.
5. Summarize root cause, fix, checks run, and remaining follow-ups before calling `finish`.
