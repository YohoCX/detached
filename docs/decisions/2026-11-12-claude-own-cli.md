# Claude through the user's own `claude`, on any login

Superseded in part by [2026-11-16-claude-direct-connection.md](2026-11-16-claude-direct-connection.md): no adapter or SDK in the chain, and "only the public SDK" became "only the unmodified binary".

2026-11-12, the owner.

- Detached runs the user's own `claude`, from PATH or a setting, installed and updated by
  Anthropic's official installer. Detached never ships or downloads one.
- The user logs in with `claude` in a terminal tab; Detached never reads the saved login or passes
  a token.
- Any login type works, a subscription's cost shown as $0. If Anthropic refuses subscription
  logins, public builds take an API key or another login through the same `claude`, with no code
  change.
- If a separate SDK credit pool comes back: the pool a session draws from is shown, extra-usage
  errors get a clear message, and the official `claude` in a terminal tab stays the fallback on
  plan limits.
- Why: Anthropic said ACP, `claude -p` and SDK apps keep working with subscriptions
  (<https://zed.dev/blog/anthropic-subscription-changes>), and OpenCode shipped the same shape
  (<https://github.com/anomalyco/opencode/pull/58782>), claiming Anthropic's permission.

Rejected: an API-key-only rule for public builds unless Anthropic refuses; shipping our own copy
of the Claude CLI.
