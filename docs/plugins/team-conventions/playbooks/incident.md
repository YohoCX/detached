# Incident

Run a focused mitigation mission before planning a permanent refactor.

1. Confirm blast radius, affected services, and the failing signal from repos, logs, and tracker context.
2. Separate immediate mitigation (revert, feature flag, config fix, or targeted patch) from follow-up hardening.
3. Record the mitigation scope, verification check, and rollback path in the mission brief and get approval once.
4. Dispatch a worker to apply the smallest safe fix, add a regression test for the failure mode, and run `gate`.
5. Summarize root cause, fix, checks run, and remaining follow-ups before calling `finish`.
