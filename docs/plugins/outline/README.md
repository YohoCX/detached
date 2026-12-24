# Outline plugin

Connects Detached's agents and command palette to an [Outline](https://www.getoutline.com/) wiki
using a single static Rust binary (`detached-outline`) that answers both MCP (`tools/list`,
`tools/call`) and external docs (`docs/search`, `docs/get`) over stdio. No Python or `uv` is
required.

## Prerequisites

- An Outline API key (in Outline: **Settings › API Keys**). A key with the `read` scope is enough.

## Install

### From the catalog (recommended)

1. Open **Settings › Installed** in Detached and install **Outline** from the catalog (Detached
   downloads and SHA-256 verifies the prebuilt `detached-outline` binary for your platform).
2. Review the plugin and click **Allow**.
3. Click **Secrets**, paste your `OUTLINE_API_KEY`, and if you self-host Outline set
   `OUTLINE_API_URL` to `https://<your-host>/api` (defaults to `https://app.getoutline.com/api`).
4. Click **Save**, then **Test** to verify its tools appear.

### From this folder (development)

The committed `plugin.toml` invokes `detached-outline` on `PATH` so the folder can be installed
directly without prebuilt `[binary.<target>]` hashes:

```sh
cargo install --path crates/plugins-native --bin detached-outline
```

Then in **Settings › Catalog**, press **From a folder** and choose `docs/plugins/outline`.

## Read-only tools

`detached-outline` exposes six read-only tools (`readOnlyHint: true`, runnable immediately):

- `search_documents` — search documents (`query`, optional `collection_id`, `limit`, `offset`)
- `read_document` — read a document as Markdown (`document_id`)
- `list_collections` — list collections (`limit`, `offset`)
- `get_collection_structure` — document tree of a collection (`collection_id`)
- `list_document_comments` — comments on a document (`document_id`, `limit`, `offset`)
- `get_document_backlinks` — documents linking to a document (`document_id`, `limit`, `offset`)

## External docs provider

`[docs]` omits `run` and shares the `[mcp]` daemon. Search everywhere / Find action shows Outline
hits after local results (Enter opens the page read-only as Markdown; Alt+Enter or Attach adds it
to the chat composer), and trusted agent chats can query `externalDocs` and `externalDoc` through
`detached_read`.
