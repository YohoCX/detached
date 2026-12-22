# Linear plugin

Detached v2 `[tracker]` plugin connecting Detached's native Issues list, Kanban board,
branch/commit/MR chips, MR-open transition offer, and agent `tracker*` tools to
[Linear](https://linear.app/) over Linear's GraphQL API using the static Rust binary
`detached-linear` (no Python required).

## Configuration

`detached-linear` reads these variables; set the API key on **Settings › Installed** (or export it in
your login shell):

- `LINEAR_API_KEY` (required) — Personal API key from Linear (**Settings › Account › Security & Access**).
- `LINEAR_API_URL` (optional, default `https://api.linear.app/graphql`) — GraphQL endpoint.
- `LINEAR_DEFAULT_QUERY` (optional, default `assignee:me state:open`) — Default search filter.

## Install

### From the catalog (recommended)

1. In Detached, open **Settings › Installed** and install **Linear** from the catalog (Detached
   downloads and SHA-256 verifies the prebuilt `detached-linear` binary for your platform).
2. Review the plugin and click **Allow**.
3. Enter the API key in the plugin's fields.
4. Open **Issues** and select **Linear** in the tracker source picker.

### From this folder (development)

The committed `plugin.toml` invokes `detached-linear` on `PATH`:

```sh
cargo install --path crates/plugins-native --bin detached-linear
```

Then in **Settings › Catalog**, press **From a folder** and choose `docs/plugins/linear`.
