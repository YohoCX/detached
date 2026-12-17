# Linear plugin

Example Detached v2 `[tracker]` plugin connecting Detached's native Issues list, Kanban board,
branch/commit/MR chips, MR-open transition offer, and agent `tracker*` tools to
[Linear](https://linear.app/) over Linear's GraphQL API using Python's standard library only.

## Configuration

`linear_tracker.py` reads these variables from your login shell environment (Detached currently
injects `[[secrets]]` into `[mcp]` and `[docs]` daemons only):

- `LINEAR_API_KEY` (required) — Personal API key from Linear (**Settings › Account › Security & Access**).
- `LINEAR_API_URL` (optional, default `https://api.linear.app/graphql`) — GraphQL endpoint.
- `LINEAR_DEFAULT_QUERY` (optional, default `assignee:me state:open`) — Default search filter.

## Prerequisites

- `python3` on `PATH` (stdlib only, no extra packages).

## Install

1. Export `LINEAR_API_KEY="lin_api_..."` in your login shell profile.
2. In Detached, open **Settings › Plugins**, click **Add a plugin…**, and choose this folder
   (`docs/plugins/linear`).
3. Review the command (`python3 {plugin_dir}/linear_tracker.py`) and click **Allow**.
4. Open **Issues** and select **Linear** in the tracker source picker.
