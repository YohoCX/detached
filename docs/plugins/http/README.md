# HTTP plugin

Detached v3 `[[files]]` and `[mcp]` plugin for running `.http` and `.rest` files in the editor
and letting agents send HTTP requests without ever reading secret values, powered by the static
Rust binary `detached-http`.

## What it reads

Opens `.http` and `.rest` files in the JetBrains HTTP client format:

- Request separators `###`, named requests `# @name`, file variables `@var = value`, headers,
  inline bodies or `< ./file` bodies inside the repository.
- Placeholders `{{var}}`, built-ins `$uuid`, `$timestamp`, `$isoTimestamp`, `$randomInt`,
  per-request `# @timeout` and `# @no-redirect`.
- Response capture `> {% client.global.set("token", response.body.access_token) %}` kept across
  subsequent runs.
- In the editor, each request gets a run button in the gutter, `Mod+Enter` runs the request at or
  above the caret, and responses appear beside the file (or below it when narrow) with JSON,
  headers and request tabs.

## Environments and secrets

Choose an environment from the selector in the file's header (remembered per repository).
Environments come from:

- Detached's env store profiles (**Settings › Environments**), including repository and checkout
  overrides.
- `http-client.env.json` and `http-client.private.env.json` beside the file or in folders above it
  up to the repository root.

Every value in an env store profile or `http-client.private.env.json` is a secret. Secrets stay
with Detached: the plugin receives names only, Detached fills `{{name}}` when sending, and hides
their values (and URL-encoded, JSON-escaped, Base64 and Basic forms) as `⟦name⟧` in everything the
plugin, agents and logs receive. A secret under 4 characters cannot be hidden, so an agent may not
send it; one the request did not send is hidden from 8 characters on. Running a request yourself shows the real response on screen and
allows that secret for that scheme, host and port in the repository; an agent sending a secret to a
new address asks you once first.

## Tools for agents

Exposes three MCP tools under the `http` prefix:

- `requests` — lists saved requests in the repository and in `Requests`.
- `send` — runs a saved request by name or sends request text directly, using the repository's
  environments and secret address rules.
- `save` — saves a `.http` request file under the repository's private `Requests`.

## Private files (`Requests`)

`Requests` appears in **Files** for each repository, stored in the repository's git-dir store
(private to your machine by default). Use **New…** to create a request file, and **Share** /
**Make local** in its menu to move it between local storage and `.detached/private/Requests`.

## Install

### From the catalog (recommended)

1. In Detached, open **Settings › Catalog** and install **HTTP** (Detached downloads and SHA-256
   verifies the prebuilt `detached-http` binary for your platform).
2. Review the plugin and click **Allow**.

### From this folder (development)

The committed `plugin.toml` invokes `detached-http` on `PATH`:

```sh
cargo install --path crates/plugins-native --bin detached-http
```

Then in **Settings › Catalog**, press **From a folder** and choose `docs/plugins/http`.
