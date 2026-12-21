# Slack CI Alerts

Detached v2 event-hook plugin that posts failed `main` and `release/*` pipelines to a Slack
Incoming Webhook using the static Rust binary `detached-slack-ci` (no Python required).

## Configuration

`detached-slack-ci` reads `SLACK_WEBHOOK_URL` from your login shell environment.

## Install

### From the catalog (recommended)

1. Export `SLACK_WEBHOOK_URL="https://hooks.slack.com/services/..."` in your login shell profile.
2. Open **Settings › Plugins** in Detached and install **Slack CI Alerts** from the catalog
   (Detached downloads and SHA-256 verifies the prebuilt `detached-slack-ci` binary).
3. Review and allow the hook command subscribed to `pipeline.failed`.

### From this folder (development)

The committed `plugin.toml` invokes `detached-slack-ci` on `PATH`:

```sh
cargo install --path crates/plugins-native --bin detached-slack-ci
```

Then in **Settings › Plugins**, click **Add a plugin…** and choose `docs/plugins/slack-ci`.

## What it does

- Runs once per failed pipeline `(project, ref, pipeline_id)` matching `main` or `release/*`.
- Reads the event JSON payload on `stdin` (including `pipeline.failedJobs` and their `logTail`).
- Posts a summary message to Slack and prints a `notice` JSON object on `stdout` so Detached shows
  a toast and records the run in the plugin's log.
