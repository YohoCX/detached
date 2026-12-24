# Detached Plugins — Author Guide & Manifest Reference

A plugin is a folder containing `plugin.toml` plus any scripts, themes, `skills/`, or `playbooks/`
it ships. Detached copies installed folders into its config/data directory (8 MB cap), checks the
folder hash before every spawn, and never executes plugins committed inside a git repository.

See [Plugin system v2](../decisions/2026-12-17-plugins-v2.md) for the design decisions.

## Folder layout

```text
my-plugin/
  plugin.toml                  # required manifest
  server.py                    # optional scripts referenced via {plugin_dir}/server.py
  themes/custom.json           # optional themes listed in `themes = [...]`
  skills/<name>/SKILL.md       # optional agent skills (no manifest key; YAML name == folder)
  playbooks/<name>.md          # optional mission playbooks (<plugin-id>:<name>, max 64 KiB)
```

- **Consent**: Any plugin with commands, `skills/`, or `playbooks/` requires one folder-hash
  consent in **Settings › Installed** ("this plugin runs code as you"). Pure `themes` plugins run
  without consent. Any file edit or update revokes consent and stops running daemons/schedules.
- **Scopes**: Global installs live in `config/plugins/<id>`, workspace installs in
  `data/workspaces/<ws>/plugins/<id>` and shadow global installs of the same `id`.
- **Programs & placeholders**: `argv[0]` is a bare program name resolved on absolute `PATH`
  entries, a relative file inside the plugin folder (`.exe` on Windows), or `"{binary}"` in any
  command when `[binary.<target>]` (or legacy `[mcp.binary.<target>]`) is defined. `{plugin_dir}`
  expands in `argv[1..]`.
  Substituted placeholders at the start of an arg cannot begin with `-` (or `/` on Windows) unless
  preceded by a literal `--`.
- **Environment**: Commands receive the login environment with all `DETACHED_*` variables stripped
  and only absolute `PATH` entries, plus `PLUGIN_OPT_<UPPER_KEY>` for every `[[settings]]` entry
  (and `TERM`/`COLORTERM` for TUI tabs). Encrypted `[[secrets]]` are currently injected into
  `[mcp]` and `[docs]` daemons only, and redacted in the plugin's 256 KB ring log.

## Authoring workflow (`detached-cli`)

```sh
detached-cli plugin new my-plugin --template mcp     # or table|hook|skills|tracker|files
detached-cli plugin check ./my-plugin                # validate manifest, paths, skills, pins
detached-cli plugin test ./my-plugin --env API_TOKEN=dev --call echo '{"text":"hi"}'
detached-cli plugin dev ./my-plugin                  # link in memory into a running Detached
```

- **Dev mode** (**Add dev plugin…** or `detached-cli plugin dev <dir>`) links a local folder in
  memory only (badged `DEV`, local machine only, not persisted across restarts), reloads on save
  via `core::watch`, and restarts running daemons.
- **Test & Logs**: Each card on **Settings › Installed** has **Test** (verifies `[mcp]` and refreshes
  cached `tools/list`) and **Logs** (opens the redacted ring log in a following read-only tab).

---

## Manifest reference (`plugin.toml`)

All tables use strict parsing (`deny_unknown_fields`). `skills/` and `playbooks/` are discovered by
folder layout and have no manifest keys.

### Top-level keys

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `detached` | `u32` | *required* | `1`, `2`, or `3`. `2` is required for `[mcp]`, `[docs]`, `[[secrets]]`, `[[hooks]]`; `3` is required for `[[files]]`. `detached = 3` |
| `id` | `string` | *required* | `[a-z0-9-]`, 1–40 chars; must match installed folder name. `id = "outline"` |
| `name` | `string` | *required* | Display name (non-empty). `name = "Outline"` |
| `description` | `string` | `""` | Short summary. `description = "Search Outline docs."` |
| `version` | `string` | `""` | Version string (semver for catalog updates). `version = "0.1.0"` |
| `themes` | `string[]` | `[]` | Relative paths inside plugin folder (global installs add to Appearance). `themes = ["themes/ink.json"]` |
| `tabs` | `Tab[]` | `[]` | `[[tabs]]` table or PTY TUI tabs. |
| `actions` | `GlobalAction[]` | `[]` | `[[actions]]` global command-palette commands. |
| `schedules` | `Schedule[]` | `[]` | `[[schedules]]` in-process periodic commands. |
| `worktree` | `Worktree` | none | `[worktree]` managed worktree provisioner. |
| `tracker` | `Tracker` | none | `[tracker]` JSON-RPC 2.0 issue-tracker provider. |
| `mcp` | `Mcp` | none | `[mcp]` stdio MCP server (`detached = 2`). |
| `docs` | `Docs` | none | `[docs]` external docs JSON-RPC provider (`detached = 2`). |
| `files` | `FileHandler[]` | `[]` | `[[files]]` file handlers (`detached = 3`). |
| `secrets` | `Secret[]` | `[]` | `[[secrets]]` encrypted credentials (`detached = 2`). |
| `hooks` | `Hook[]` | `[]` | `[[hooks]]` lifecycle event hooks (`detached = 2`). |
| `settings` | `Setting[]` | `[]` | `[[settings]]` editable options (`PLUGIN_OPT_<KEY>`). |
| `binary.<target>` | table | `{}` | `[binary.<target>]` prebuilt binary per platform, referenced as `"{binary}"` in any command. |

### `[[tabs]]` and `[[tabs.actions]]`

Registers command palette action `plugin.<plugin-id>.<tab-id>`. Exactly one of `source` or `tui` is
required; TUI tabs cannot set `columns`, `actions`, `detail`, `url`, or `poll_secs`.

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `id` | `string` | *required* | `[a-z0-9-]`, 1–40 chars; unique across `tabs` and global `actions`. `id = "dbs"` |
| `title` | `string` | *required* | Tab label. `title = "Databases"` |
| `icon` | `string` | none | The page's icon in the menu, one of the list below; without it the first letter of the plugin's name. `icon = "database"` |
| `source` | `string[]` | none | Command argv printing a JSON array of objects (max 8 MB). `source = ["python3", "{plugin_dir}/list.py"]` |
| `columns` | `[string, string][]` | `[]` | `[field_key, header_label]` pairs. `columns = [["name", "Name"], ["status", "Status"]]` |
| `detail` | `string` | none | Row field rendered as Markdown in a right-hand pane (non-empty). `detail = "notes"` |
| `url` | `string` | none | Row field with an `http(s)` URL; adds **Open in browser** (`plugin.<id>.<tab>.open-in-browser`) and Enter. `url = "web_url"` |
| `poll_secs` | `u64` | none | Visibility-gated refresh interval (`>= 10`). `poll_secs = 30` |
| `tui` | `string[]` | none | Interactive PTY command argv. `tui = ["psql"]` |
| `actions` | `TabAction[]` | `[]` | `[[tabs.actions]]` row actions (table tabs only). |

Icons, by their names in [Lucide](https://lucide.dev): `activity`, `archive`, `bell`, `book-open`,
`bot`, `bug`, `calendar`, `chart-column`, `chart-line`, `clock`, `cloud`, `code`, `database`,
`file-text`, `folder`, `git-branch`, `globe`, `image`, `inbox`, `key`, `link`, `list-todo`, `mail`,
`message-square`, `package`, `rocket`, `server`, `shield`, `square-terminal`, `tag`, `users`,
`workflow`. Another name is an error of the manifest.
Detached before 0.11.2 refuses a manifest with `icon`.

`[[tabs.actions]]`:

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `id` | `string` | *required* | `[a-z0-9-]`, 1–40 chars, unique in tab. `id = "drop"` |
| `title` | `string` | *required* | Action label. `title = "Drop"` |
| `run` | `string[]` | *required* | Non-empty argv; `{plugin_dir}` and `{<row_key>}` substituted in `run[1..]`. `run = ["pg-dev", "drop", "--", "{name}"]` |
| `confirm` | `string` | none | Confirmation message template (supports `{<row_key>}`). `confirm = "Drop {name}?"` |

### `[[actions]]` (global command palette)

Registers `plugin.<plugin-id>.<action-id>` in the Plugins palette group (bindable in `keymap.json`,
no default chord).

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `id` | `string` | *required* | `[a-z0-9-]`, 1–40 chars; unique across `actions` and `tabs`. `id = "copy-sha"` |
| `title` | `string` | *required* | Palette label. `title = "Copy HEAD SHA"` |
| `run` | `string[]` | *required* | Non-empty argv; `{repo}`, `{branch}`, `{head}`, `{plugin_dir}` substituted in `run[1..]`. `run = ["python3", "{plugin_dir}/sha.py", "--", "{head}"]` |
| `confirm` | `string` | none | Confirmation message template (same placeholders). `confirm = "Tag {branch}?"` |
| `output` | `"status" \| "notice" \| "clipboard"` | `"status"` | Destination for plain stdout. Stdout `{"notice": {...}}` always shows a notice. `output = "clipboard"` |

### `[[schedules]]`

In-process non-overlapping periodic commands (run while Detached or `--host-service` is open).

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `id` | `string` | *required* | `[a-z0-9-]`, 1–40 chars, unique. `id = "check-health"` |
| `every_secs` | `u64` | *required* | Interval in seconds (`>= 60`). `every_secs = 300` |
| `run` | `string[]` | *required* | Non-empty argv (`{plugin_dir}` expanded in `run[1..]`). Stdout may print `{"notice": {...}}`. `run = ["python3", "{plugin_dir}/health.py"]` |

### `[worktree]`

Managed worktree provisioner (a repo's own accepted `worktree.toml` takes precedence).

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `install` | `string[]` | *required* | Provisioning argv. With `profile`, stdout must be a JSON object of string env overrides. `install = ["pg-dev", "up"]` |
| `teardown` | `string[]` | *required* | Cleanup argv; failure keeps the checkout even with force. `teardown = ["pg-dev", "down"]` |
| `profile` | `string` | none | Valid env profile name receiving `install`'s JSON overrides. `profile = "dev"` |
| `base` | `string` | none | Default base ref. `base = "origin/main"` |
| `copies` | `string[]` | `[]` | Ignored files copied into the new worktree. `copies = [".env.local"]` |
| `removes` | `string` | none | Cleanup description shown to the user. `removes = "Drops the worktree database."` |

### `[binary.<target>]`

Declares a prebuilt binary per platform (`macos-aarch64`, `macos-x86_64`, `linux-x86_64`,
`linux-x86_64-gnu`, `windows-x86_64`), downloaded on first use into `data/plugin-bins/<sha256>/`
and verified before every spawn. Makes `"{binary}"` valid as `argv[0]` of any command (`[mcp] run`,
`[docs] run`, `[tracker] run`, `[[hooks]]`, `[[tabs]]`, `[[actions]]`, `[[schedules]]`,
`[worktree]`). Legacy `[mcp.binary.<target>]` is still accepted for installed plugins as the same
table; setting both `[binary.<target>]` and `[mcp.binary.<target>]` is an error.

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `url` | `string` | *required* | Non-empty download URL. `url = "https://example.com/tool-macos-aarch64"` |
| `sha256` | `string` | *required* | 64-character hex SHA-256 verified on download and before every spawn. `sha256 = "0123...abcd"` |
| `size` | `u64` | *required* | Exact byte size (`> 0`). `size = 1048576` |

### `[mcp]` (`detached = 2`)

Runs one lazy stdio MCP server per `(scope, id)` with `cwd = plugin_dir` and caches `tools/list` on
disk by folder hash.

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `run` | `string[]` | *required* | Non-empty argv (`{plugin_dir}` in `run[1..]`). `uvx` must pin `pkg==x.y.z` (no `*`); `npx` must pin `pkg@x.y.z`. `run[0]` may be `"{binary}"` when `[binary.<target>]` (or legacy `[mcp.binary.<target>]`) is set. `run = ["{binary}"]` |
| `prefix` | `string` | plugin `id` | `[a-z0-9-]`, 1–16 chars. Exposed `<prefix>__<tool>` must be `<= 36` chars. `prefix = "ol"` |
| `tools` | `string[]` | all tools | Allowlist of upstream tool names (each checked against the 36-char cap). `tools = ["search_documents", "read_document"]` |
| `always_confirm` | `string[]` | `[]` | Tool names that prompt in every mode (overrides `readOnlyHint`). `always_confirm = ["delete_document"]` |
| `exposure` | `"direct" \| "search"` | `"direct"` | `"direct"` uses the 12-tool direct budget before overflowing to `detached_tool`; `"search"` puts all tools behind `detached_tool`. `exposure = "search"` |
| `binary.<target>` | table | `{}` | Deprecated alias for top-level `[binary.<target>]` (cannot be combined with it). |

### `[docs]` (`detached = 2`)

External docs provider (`docs/search`, `docs/get` over line-delimited JSON-RPC 2.0 stdio).

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `run` | `string[]` | share `[mcp]` | Optional argv (`{plugin_dir}` in `run[1..]`, same `uvx`/`npx` pinning). Omit (or match `[mcp] run`) to share the `[mcp]` daemon; required when `[mcp]` is absent. `run = ["python3", "{plugin_dir}/docs_provider.py"]` |

### `[[files]]` (`detached = 3`)

File handler (`files/read`, `files/run`, `files/complete` over line-delimited JSON-RPC 2.0 stdio).
At least one of `extensions` or `names` is required.

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `extensions` | `string[]` | `[]` | Lowercase `[a-z0-9]`, 1–12 chars, at most 32 across the manifest; matches a file's last extension. `extensions = ["http", "rest"]` |
| `names` | `string[]` | `[]` | Exact file names with no slashes. `names = ["Makefile"]` |
| `run` | `string[]` | share `[mcp]` | Optional argv (`{binary}` and `{plugin_dir}` work, same `uvx`/`npx` pinning). Omit (or match `[mcp] run`) to share the `[mcp]` daemon; required when `[mcp]` is absent. `run = ["{binary}"]` |
| `private` | `string` | none | Optional name for private files kept by the plugin (non-empty, no slashes). `private = "Requests"` |

### `[tracker]`

Issue tracker provider (`tracker/*` over line-delimited JSON-RPC 2.0 stdio). Prefix precedence:
workspace plugin > global plugin > built-in Jira.

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `run` | `string[]` | *required* | Non-empty argv (`{plugin_dir}` in `run[1..]`). `run = ["{binary}"]` |

### `[[secrets]]` (`detached = 2`)

Stored encrypted under `plugin:global:<id>` / `plugin:ws:<ws>:<id>`, edited as masked fields on
**Settings › Installed**, deleted on remove, and redacted in logs. Injected into the environment of
every command the plugin runs; a secret left unset leaves the variable as the login shell has it.

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `name` | `string` | *required* | Valid env var name, unique, cannot start with `DETACHED_`. `name = "OUTLINE_API_KEY"` |
| `title` | `string` | `""` | Field label. `title = "API key"` |
| `description` | `string` | `""` | Helper text. `description = "Read-only key from Settings."` |
| `required` | `bool` | `false` | Refuses start when unset and no `default`. `required = true` |
| `default` | `string` | none | Fallback value when unset (no NUL bytes). `default = "https://app.getoutline.com/api"` |

### `[[hooks]]` (`detached = 2`)

Runs on kernel state transitions (desktop and headless modes) with typed event JSON on `stdin`
(30 s timeout).

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `id` | `string` | *required* | `[a-z0-9-]`, 1–40 chars, unique. `id = "red-ci"` |
| `on` | `string[]` | *required* | Non-empty list from: `session.started`, `session.waiting`, `session.finished`, `mr.opened`, `mr.merged`, `pipeline.failed`, `issue.transitioned`, `branch.created`, `council.finished`. `on = ["pipeline.failed"]` |
| `branches` | `string[]` | `[]` | Optional `*`/`?` globs matched against the event's branch (empty matches all). `branches = ["main", "release/*"]` |
| `run` | `string[]` | *required* | Non-empty argv (`{plugin_dir}` in `run[1..]`). `run = ["python3", "{plugin_dir}/notify.py"]` |

### `[[settings]]`

Rendered on **Settings › Installed**, persisted under the `plugins` settings block, and passed to
every command/server of the plugin as `PLUGIN_OPT_<UPPER_KEY>`.

| Key | Type | Default | Notes / example |
| :--- | :--- | :--- | :--- |
| `key` | `string` | *required* | `[a-z][a-z0-9_]{0,39}`, unique. `key = "default_query"` |
| `title` | `string` | *required* | Non-empty label. `title = "Default filter"` |
| `kind` | `"string" \| "bool" \| "enum"` | *required* | Input type. `kind = "enum"` |
| `options` | `string[]` | `[]` | Non-empty unique choices for `enum`; forbidden for `string` and `bool`. `options = ["open", "all"]` |
| `default` | `string \| bool` | `""` / `false` / `options[0]` | Must match `kind` (and be in `options` for `enum`). `default = "open"` |

---

## Wire contracts

- **Notice & inbox stdout**:
  - `[[actions]]` and `[[schedules]]` accept `{"notice": {"level": "info|warn|error", "title": "...", "body": "...", "url": "https://..."}}`.
  - `[[hooks]]` accepts `{"notice": {...}, "inbox": {"session": "<id>|current", "text": "..."}}`.
- **`[docs]` JSON-RPC 2.0**:
  - `docs/search` `{query, limit}` → `{"hits": [{"id", "title", "collection?", "url?", "snippet?", "updated?"}]}`
  - `docs/get` `{id}` → `{"id", "title", "collection?", "url?", "markdown", "updated?"}`
- **`[[files]]` JSON-RPC 2.0** (`line` from 1; `start`, `end` and `column` in characters; text over 2 MB is not sent; unknown kinds and fields are ignored; what lies outside the text is dropped; parts are capped with a note):
  - `files/read` `{path, text, environment?}` → `{"marks": [{"line", "title"}], "colors": [{"line", "start", "end", "kind"}], "problems": [{"line", "level", "message", "start?", "end?"}], "environments": bool, "cards?": [...], "variables?": [...]}`
    - `color.kind`: `"keyword" | "string" | "number" | "comment" | "name" | "variable" | "type"`
    - `problem.level`: `"error" | "warning"`; without `start` and `end` it is about the whole line
    - `card`: `{"line", "title", "about", "kind", "head": [piece], "rows": [{"name", "value": [piece]}], "steps": [{"when", "text"}], "code": [{"title", "language", "text"}], "first": [line]}`; a `piece` is `{"text": "…"}` or `{"variable": "NAME"}`
    - `variable`: `{"name", "state": "value|secret|made|missing", "text?", "place", "from?"}`
  - `files/run` `{path, text, mark, environment?}` (`mark`: the line of a mark) → `{"title", "state": "good|warns|bad", "parts": [{"title", "kind": "json|text|markdown|table", "text?", "columns?", "rows?"}]}`
  - `files/complete` `{path, text, line, column}` → `{"items": [{"label", "insert", "about?"}]}`
  - Calls come one at a time, with `tools/call` when `[mcp]` serves them too. During one the plugin may send its own requests (`method` and `id`) on the same pipe, at most 64; one that Detached does not serve gets `method not found` (`-32601`), and so does one sent after the answer.
  - A call has 30 seconds, without the time Detached takes to answer the plugin. A cancelled or late one ends the plugin's process, or sends `notifications/cancelled` when it is the one of `[mcp]`.
- **`[tracker]` JSON-RPC 2.0** (Markdown on the wire; `statusCategory`: `"todo" | "inProgress" | "done" | "unknown"`):
  - `tracker/verify` `{}` → `{"ok": true, "user": "..."}`
  - `tracker/projects` `{}` → `{"projects": [{"key", "name", "issueTypes": [...]}]}`
  - `tracker/search` `{query, cursor, limit}` → `{"issues": [...], "nextCursor": null}`
  - `tracker/issue` `{key}` → `{"issue": {...}, "transitions": [...]}`
  - `tracker/boards` `{project}` → `{"boards": [{"id", "name", "kind": "kanban|scrum", "project"}]}`
  - `tracker/board` `{board}` → `{"sprint": null, "columns": [{"name", "statuses", "min", "max"}], "issues": [...]}`
  - `tracker/transition` `{key, to}` → `{"key", "status", "statusCategory"}`
  - `tracker/comment` `{key, body}` → `{"id", "key"}`
  - `tracker/assign` `{key, to: "me"|"none"}` → `{"key", "assignee"}`
  - `tracker/create` `{project, issueType, summary, description}` → `{"key", "status", "webUrl"}`

---

## Files

A `[[files]]` plugin (`detached = 3`) handles files by extension or exact name over line-delimited
JSON-RPC 2.0 on stdio. Detached draws marks, colors, problems, completions, and results; the plugin
sends data only.

### Manifest

```toml
detached    = 3
id          = "my-files"
name        = "My Files"
description = "Handle .http and Makefile files."
version     = "0.1.0"

[[files]]
extensions = ["http"]          # lowercase a-z0-9, 1-12 chars, max 32 across the manifest
names      = ["Makefile"]      # exact file names, no slashes (need extensions or names)
run        = ["python3", "{plugin_dir}/files.py"]  # omit to share [mcp]'s process
private    = "Requests"        # optional single folder name for per-repo private files
```

### File calls

Lines start at 1; `start`, `end`, and `column` are 0-based character offsets. Files over 2 MB are
not sent. Calls run one at a time with a 30 s timeout (time spent in host calls does not count).

`files/read` — request and answer:

```json
{"jsonrpc":"2.0","id":1,"method":"files/read","params":{"path":"/repo/api.http","text":"### Ping\nGET {{HOST}}/ping\n"}}
```
```json
{"jsonrpc":"2.0","id":1,"result":{"marks":[{"line":1,"title":"Ping"}],"colors":[{"line":2,"start":0,"end":3,"kind":"keyword"}],"problems":[{"line":2,"level":"warning","message":"No timeout"}],"environments":true}}
```

`environment` is there when the owner has picked one. A plugin may also give the file as a form, which
**Read** shows in place of the text: `cards`, one for each mark, and `variables`.

```json
{"cards":[{"line":2,"title":"Ping","about":"Is it up?","kind":"GET","head":[{"variable":"HOST"},{"text":"/ping"}],"rows":[{"name":"Accept","value":[{"text":"*/*"}]}],"steps":[{"when":"After","text":"sets id"}],"code":[{"title":"Body","language":"json","text":"{}"}],"first":[]}],"variables":[{"name":"HOST","state":"value","text":"https://api.example","place":"http-client.env.json, dev"},{"name":"TOKEN","state":"secret","place":"Kept in Detached, dev"},{"name":"id","state":"made","place":"Set by Ping","from":2}]}
```

- A card's `line` is that of its mark. `kind` is one word before `head`, `rows` are its fields, `steps`
  say what happens around the run, and `code` is what fits no line. `first` has the lines of the marks
  that must run before it, since they make what it uses.
- A variable is a `value`, a `secret`, one that a run has `made` (`from`: the line of its mark; `text`
  once it ran), or `missing`. `text` of a secret or a missing one is dropped.
- Titles, names, values and pieces are one line of at most 500 characters; a `code` is cut at 512 KB.

`files/run` — request (`mark` is a mark's line; `environment` is optional) and answer:

```json
{"jsonrpc":"2.0","id":2,"method":"files/run","params":{"path":"/repo/api.http","text":"### Ping\nGET {{HOST}}/ping\n","mark":1,"environment":"dev"}}
```
```json
{"jsonrpc":"2.0","id":2,"result":{"title":"200 OK · 12 ms","state":"good","parts":[{"title":"Body","kind":"json","text":"{\"ok\":true}"},{"title":"Headers","kind":"table","columns":["Name","Value"],"rows":[["content-type","application/json"]]}]}}
```

`files/complete` — request and answer:

```json
{"jsonrpc":"2.0","id":3,"method":"files/complete","params":{"path":"/repo/api.http","text":"GET {{H","line":1,"column":7}}
```
```json
{"jsonrpc":"2.0","id":3,"result":{"items":[{"label":"HOST","insert":"HOST}}","about":"Environment variable"}]}}
```

Accepting an item replaces the longest suffix of the line before the caret that starts `label` (case-insensitively) with `insert`.

- **Color kinds** (`colors[].kind`): `keyword`, `string`, `number`, `comment`, `name`, `variable`, `type`.
- **Problem levels** (`problems[].level`): `error`, `warning`.
- **Run states** (`state`): `good`, `warns`, `bad`.
- **Part kinds** (`parts[].kind`): `json`, `text`, `markdown` (use `text`), and `table` (uses `columns` and `rows`; every row must have the same length as `columns`).

### Host calls and secrets

During a call the plugin may send up to 64 JSON-RPC requests (`id` and `method`) back to Detached on
the same stdio pipe. `host/send` and `host/private/write` are allowed during `files/run` (or
`tools/call`), not `files/read`.

`host/environments` — environments from Detached profiles and `http-client[.private].env.json`:

```json
{"jsonrpc":"2.0","id":"h1","method":"host/environments","params":{"path":"/repo/api.http"}}
```
```json
{"jsonrpc":"2.0","id":"h1","result":{"environments":[{"name":"dev","values":{"HOST":"https://api.example"},"secrets":["TOKEN"],"places":{"HOST":"http-client.env.json","TOKEN":"Kept in Detached"}}]}}
```

`places` says where each name is kept. An environment with an empty name has what the owner filled in for
this time with no environment picked: it is used when a call has no `environment`.

`host/send` — HTTP request with `{{SECRET}}` placeholders (`timeout_ms` and `redirects` optional):

```json
{"jsonrpc":"2.0","id":"h2","method":"host/send","params":{"environment":"dev","method":"GET","url":"{{HOST}}/ping","headers":[["Authorization","Bearer {{TOKEN}}"]],"body":null,"timeout_ms":30000,"redirects":true}}
```
```json
{"jsonrpc":"2.0","id":"h2","result":{"status":200,"reason":"OK","url":"https://api.example/ping","ms":12,"headers":[["content-type","application/json"]],"body":"{\"auth\":\"Bearer ⟦TOKEN⟧\"}","base64":false,"cut":false}}
```

`host/private/list` and `host/private/write` — repository private files (requires `private` in manifest):

```json
{"jsonrpc":"2.0","id":"h3","method":"host/private/list","params":{}}
```
```json
{"jsonrpc":"2.0","id":"h3","result":{"files":[{"name":"health.http","path":"/repo/.git/detached/local/private/Requests/health.http"}]}}
```
```json
{"jsonrpc":"2.0","id":"h4","method":"host/private/write","params":{"name":"health.http","text":"GET {{HOST}}/health\n"}}
```
```json
{"jsonrpc":"2.0","id":"h4","result":{"path":"/repo/.git/detached/local/private/Requests/health.http"}}
```

- **Secrets stay with Detached**: every value in an env profile or `http-client.private.env.json` is
  a secret. Plugins receive secret names only, never values. Detached fills `{{NAME}}` in
  `host/send`, redacts every form (plain, URL, JSON, HTML, Base64, UTF-16, Basic) as `⟦NAME⟧` in
  what the plugin, agents, and logs get, and restores values only on the person's screen. A person's
  run allows that secret for that origin; an agent asks once for each new origin. Same-origin
  redirects follow automatically; cross-origin redirects are returned as-is.
- **Private files**: declared with `private = "Requests"` (no slashes), stored per repository in the
  git-dir store (local by default), and shown under **Files** with **Share** and **Make local** to
  move files to and from `.detached/private/<name>`.

### Try it

```sh
detached-cli plugin new my-csv --template files
detached-cli plugin check ./my-csv
detached-cli plugin test ./my-csv
```

`plugin test` reads every matching file in `examples/`, runs its first mark, checks both answers
against the contract, and confirms a second `files/read` still answers (with fake environment `test`
holding `HOST` and secret `TOKEN`, `host/send` refused, and a temporary private folder). Install in
Detached from **Settings › Catalog › Install from a folder…** (or link live with `detached-cli plugin dev ./my-csv`).

---

## Minimal plugin example

A zero-command skills/playbooks plugin (add `skills/<name>/SKILL.md` or `playbooks/<name>.md`
beside `plugin.toml`), or swap in `themes = ["themes/ink.json"]` for a consent-free theme plugin:

```toml
detached    = 2
id          = "team-conventions"
name        = "Team Conventions"
description = "Shared review skills and incident playbook."
version     = "0.1.0"
```

## Full v2 plugin example

Every section below is valid against `crates/core/src/plugins.rs` and `detached-cli plugin check`
(place the referenced scripts and theme file in the same folder):

```toml
detached    = 2
id          = "acme-ops"
name        = "Acme Ops"
description = "MCP tools, external docs, tracker, table tab, actions, hooks, and schedules."
version     = "0.1.0"
themes      = ["themes/acme.json"]

[[secrets]]
name        = "ACME_API_KEY"
title       = "API key"
description = "Token injected into the MCP and docs servers."
required    = true

[[secrets]]
name     = "ACME_API_URL"
title    = "API URL"
required = false
default  = "https://api.acme.example"

[[settings]]
key     = "region"
title   = "Region"
kind    = "enum"
options = ["us", "eu"]
default = "us"

[[settings]]
key     = "include_archived"
title   = "Include archived"
kind    = "bool"
default = false

[mcp]
run            = ["python3", "{plugin_dir}/mcp_server.py"]
prefix         = "acme"
tools          = ["search_incidents", "ack_incident"]
always_confirm = ["ack_incident"]

[docs]
run = ["python3", "{plugin_dir}/docs_provider.py"]

[tracker]
run = ["python3", "{plugin_dir}/tracker.py"]

[[tabs]]
id        = "incidents"
title     = "Incidents"
icon      = "bell"
source    = ["python3", "{plugin_dir}/incidents.py"]
columns   = [["id", "ID"], ["title", "Title"], ["state", "State"]]
detail    = "summary_md"
url       = "web_url"
poll_secs = 30

[[tabs.actions]]
id      = "ack"
title   = "Acknowledge"
run     = ["python3", "{plugin_dir}/ack.py", "--", "{id}"]
confirm = "Acknowledge incident {id}?"

[[actions]]
id      = "copy-branch"
title   = "Copy branch"
run     = ["python3", "{plugin_dir}/echo_branch.py", "--", "{branch}"]
output  = "clipboard"

[[hooks]]
id       = "red-ci"
on       = ["pipeline.failed"]
branches = ["main", "release/*"]
run      = ["python3", "{plugin_dir}/on_ci.py"]

[[schedules]]
id         = "heartbeat"
every_secs = 300
run        = ["python3", "{plugin_dir}/heartbeat.py"]

[worktree]
install  = ["python3", "{plugin_dir}/wt_up.py"]
teardown = ["python3", "{plugin_dir}/wt_down.py"]
profile  = "dev"
copies   = [".env.local"]
removes  = "Tears down the worktree's dev resources."
```

## Example plugins in this repository

- [outline/](outline/README.md) — single Rust binary (`detached-outline`) serving `[mcp]`, shared `[docs]`, and `[[secrets]]`.
- [linear/](linear/README.md) — `[tracker]` GraphQL provider for Linear (`detached-linear`).
- [slack-ci/](slack-ci/README.md) — `[[hooks]]` posting failed `main`/`release/*` pipelines to Slack (`detached-slack-ci`).
- [team-conventions/](team-conventions/plugin.toml) — zero-process `skills/` and `playbooks/` bundle.
