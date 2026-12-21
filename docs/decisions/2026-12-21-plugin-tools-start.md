# Agent tools never wait for a plugin server to start

Decided 2026-12-21, after a chat with the Outline plugin got no Detached tools at all: the host's
`tools/list` started every uncached plugin server first, and the CLI timed out before it answered.

- `tools/list` answers at once with the built-in tools and the plugins' cached tools. Uncached
  plugin servers start in the background; when one lists its tools, the host sends
  `notifications/tools/list_changed`, and a CLI that cannot take it gets them on the next turn.
- A fresh server's `initialize` gets a start budget of minutes while its process lives, for a first
  run that downloads. A start in flight is shared, never killed and restarted by a second caller.
  Later requests keep the 30-second timeout.
- A server that fails to start or list raises one Activity notice with the plugin's name and why.

Rejected: a longer timeout on the whole `tools/list` (the agent would still wait on the slowest
plugin); dropping plugin tools until the next chat (a plugin that was only slow would look broken).
