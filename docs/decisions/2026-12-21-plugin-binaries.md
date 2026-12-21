# Shipped plugins run on their own Rust binaries

Decided 2026-12-21. After Outline's `uvx mcp-outline` timed out on its first download, the owner
asked for the Outline plugin on its own Rust binary and for every shipped plugin to be "clean and
light", with no Python or uv to install.

- `crates/plugins-native` builds `detached-outline`, `detached-linear` and `detached-slack-ci`:
  ureq + rustls, serde_json, no async runtime and no workspace crate, Linux on musl. The Python
  scripts are gone.
- A plugin's top-level `[binary.<target>]` (url, sha256, size) makes `{binary}` usable as the
  program of any command: MCP, docs, tracker, hooks, tabs, actions, schedules. Detached downloads it
  once per target, checks the hash and size, and caches it. `[mcp.binary.<target>]` still reads as the
  same table for installed plugins; setting both is an error.
- `detached-outline` is one daemon that answers MCP and `docs/search`/`docs/get`, so `[docs]` shares
  the `[mcp]` process. Its tools are read-only: an Outline key with the `read` scope is enough.
- plugins.yml builds macOS arm64 and x64, Linux musl and Windows, uploads an asset to the rolling
  `plugins` release only when it is missing (so a published hash never changes), and writes the
  tables into the packaged `plugin.toml`. The committed `plugin.toml` stays installable from the
  folder for development.

Rejected: bundling the binaries in the app (every plugin would ride every app release); keeping uv
or Node launchers (a first-run download the owner cannot see or clean); building them in
release.yml (plugins version and publish on their own).
