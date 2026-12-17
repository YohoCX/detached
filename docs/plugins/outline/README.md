# Outline plugin

Connects Detached's agents to an [Outline](https://www.getoutline.com/) wiki through
[`mcp-outline`](https://pypi.org/project/mcp-outline/) (`uvx mcp-outline==1.11.0`), so agents can
search documents, read documents and list collections.

## Prerequisites

- [`uv`](https://docs.astral.sh/uv/) (`uvx` on `PATH`)
- An Outline API key (in Outline: **Settings › API Keys**)

## Install

1. Open **Settings › Plugins** in Detached.
2. Click **Add a plugin…** (under **Global** or a workspace) and choose this folder
   (`docs/plugins/outline`).
3. Review the command and click **Allow**.
4. Click **Secrets**, paste your `OUTLINE_API_KEY` (and set `OUTLINE_API_URL` if you self-host; it
   defaults to `https://app.getoutline.com/api`), and click **Save**.
5. Click **Test** to start the server and verify its tools appear.

## Tools and confirmations

`plugin.toml` uses `[mcp] tools` to expose only Outline's read tools (searching and reading
documents, listing collections, comments, drafts and archives). Read tools advertise
`readOnlyHint: true` and run immediately. Remove or widen `tools` if you also want writing tools;
writing tools ask for confirmation unless the chat is in Auto or Full mode, and destructive tools
always ask.
