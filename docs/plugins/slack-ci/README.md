# Slack CI Alerts

Example Detached v2 event-hook plugin that posts failed `main` and `release/*` pipelines to a Slack Incoming Webhook using Python's standard library only.

## Configuration

`notify.py` reads `SLACK_WEBHOOK_URL` from the process environment (your login shell environment). Plugin-scoped `[[secrets]]` are not yet available in `plugin.toml` on this build; once `[[secrets]]` lands, `SLACK_WEBHOOK_URL` can move there instead of the environment.

## Install

1. Export `SLACK_WEBHOOK_URL="https://hooks.slack.com/services/..."` in your login shell profile.
2. In Detached, open **Settings › Plugins**, click **Add a plugin…**, and choose this folder.
3. Review and allow the hook command (`python3 {plugin_dir}/notify.py`) subscribed to `pipeline.failed`.

## What it does

- Runs once per failed pipeline `(project, ref, pipeline_id)` matching `main` or `release/*`.
- Reads the event JSON payload on `stdin` (including `pipeline.failedJobs` and their `logTail`).
- Posts a summary message to Slack and prints a `notice` JSON object on `stdout` so Detached shows a toast and records the run in the plugin's log.
