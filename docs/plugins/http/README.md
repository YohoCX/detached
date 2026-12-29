# HTTP plugin

Detached v3 `[[files]]` and `[mcp]` plugin for running `.http` and `.rest` files in the editor
and letting agents send HTTP requests without ever reading secret values, powered by the static
Rust binary `detached-http`.

## What it reads

Opens `.http` and `.rest` files in the JetBrains HTTP client format:

- Request separators `###` with a title, names for agents `# @name`, file variables `@var = value`, headers,
  inline bodies or `< ./file` bodies inside the repository, but not from git's own folder.
- In a form (`application/x-www-form-urlencoded`) the value of a name is encoded; what is written out
  is sent as it stands, as is a name that stands for whole `a=1&b=2` pairs.
- Placeholders `{{var}}`, built-ins `$uuid`, `$timestamp`, `$isoTimestamp`, `$randomInt`,
  per-request `# @timeout` and `# @no-redirect`.
- Scripts before a request (`< {% … %}`) and after it (`> {% … %}`), see below.
- Each request is also given as a card with its address, headers, body and what its scripts do, and
  each variable with its value and where it is kept. A secret has its name and place alone.
- In the editor, each request gets a run button in the gutter, `Mod+Enter` runs the request at or
  above the caret, and responses appear beside the file (or below it when narrow) with JSON,
  headers and request tabs.

## Scripts

The plugin runs the JavaScript that files of JetBrains' client use, in bounds (100,000 steps, 1 MB of
new text), without a JavaScript engine:

- `const`, `let`, `var` (a value is never assigned anew), `if`/`else`, `return`, arrow functions and
  `function (…) {…}`, texts and templates with `${…}`, lists, objects, `?:`, `?.`, `??`, `&&`, `||`,
  comparisons and arithmetic.
- `client.global.set/get/clear/isEmpty` (kept for the next requests of the repository in the same environment until
  the plugin stops; what a request of yours kept is not there for agents, nor theirs for you), `client.test`, `client.assert`, `client.log`.
- `response.status`, `response.body`, `response.headers.valueOf`, `response.contentType.mimeType`,
  `request.variables.get/set` (for this request alone), `request.environment.get`.
- `JSON.parse/stringify`, `parseInt`, `String`, `Number`; of a text `split`, `includes`, `startsWith`,
  `endsWith`, `slice`, `substring`, `trim`, `replace`, `toLowerCase`, `toUpperCase`, `length`; of a list
  `length`, `map`, `filter`, `join`, `includes`.
- `crypto.sha256()`, `sha1()`, `md5()` and `crypto.hmac.sha256().withTextSecret(…)` with
  `.updateWithText(…).digest().toHex()` or `.toBase64()`.

A script with anything else (a loop, a regular expression, a script in its own file) is not run: the
request is still sent, and a warning names the first thing that was not understood. Results of
`client.test` and `client.assert` are the first part of a run, `Tests`; one that failed makes the run
bad. A script that stops before a request keeps it from being sent.

A secret reaches a script only as `⟦name⟧`: comparing, cutting or hashing it is refused, and a variable
made of it is not sent.

## Environments and secrets

Choose an environment from the selector in the file's header (remembered per repository).
Environments come from:

- Detached's env store (**Settings › Environments**): what is set everywhere, for the workspace or
  for this repository, the nearest wins. A value kept as a secret from a file goes to this repository.
- `http-client.env.json` and `http-client.private.env.json` beside the file or in folders above it
  up to the repository root.
- Values filled in for this time, which Detached holds in memory until it closes, as secrets.

Every value in an env store profile or `http-client.private.env.json` is a secret. Secrets stay
with Detached: the plugin receives names only, Detached fills `{{name}}` when sending, and hides
their values (and URL-encoded, JSON-escaped, Base64 and Basic forms) as `⟦name⟧` in everything the
plugin, agents and logs receive. A secret under 4 characters cannot be hidden, so an agent may not
send it; one the request did not send is hidden from 8 characters on. Running a request yourself shows the real response on screen and
allows that secret of that environment for that scheme, host and port in the repository; an agent
sending a secret to a new address asks you once first, also when it wrote the value itself in place
of the name.

## Tools for agents

Exposes three MCP tools under the `http` prefix:

- `requests` — lists saved requests in the repository and in `Requests`; it reads `.http` and `.rest`
  files alone.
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
