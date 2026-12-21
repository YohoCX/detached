# Outline plugin

Connects Detached's agents and command palette to an [Outline](https://www.getoutline.com/) wiki
through [`mcp-outline`](https://pypi.org/project/mcp-outline/) (`uvx mcp-outline==1.11.0`) for MCP
agent tools and a small stdlib-only `[docs]` provider (`docs_provider.py`, speaking `docs/search`
and `docs/get` against Outline's `documents.search` and `documents.info` APIs). `mcp-outline` only
speaks MCP `tools/*`, so `[docs]` runs its own lightweight script using the same `OUTLINE_API_KEY`
and `OUTLINE_API_URL` secrets.

## Prerequisites

- [`uv`](https://docs.astral.sh/uv/) (`uvx` on `PATH`) for the `[mcp]` server
- `python3` on `PATH` for the `[docs]` provider (stdlib only, no extra packages)
- An Outline API key (in Outline: **Settings › API Keys**; a key with the `read` scope is enough
  for the default read-only tools and `[docs]` search)

## Install

1. Open **Settings › Plugins** in Detached.
2. Click **Add a plugin…** (under **Global** or a workspace) and choose this folder
   (`docs/plugins/outline`).
3. Review the command and click **Allow**.
4. Click **Secrets**, paste your `OUTLINE_API_KEY` (for a self-hosted Outline, also set
   `OUTLINE_API_URL` to `https://<your-host>/api`; it defaults to
   `https://app.getoutline.com/api`), and click **Save**.
5. Click **Test** to start the server and verify its tools appear.

## Tools and confirmations

`plugin.toml` uses `[mcp] tools` to expose only Outline's read tools (searching and reading
documents, listing collections, comments, drafts and archives). Read tools advertise
`readOnlyHint: true` and run immediately. Remove or widen `tools` if you also want writing tools;
writing tools ask for confirmation unless the chat is in Auto or Full mode, and destructive tools
always ask.

## External docs provider

With `[docs]` enabled, Search Everywhere / Find Action shows Outline hits after local results
(Enter opens the page read-only as Markdown; Alt+Enter or the Attach button attaches it to the chat
composer as a context chip), and trusted agent chats can query `externalDocs` and `externalDoc`
through `detached_read`.
