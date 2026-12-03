# Detached — vault plan

**Status (2026-12-02): brainstorm settled with the owner, not started. After 0.8.0.**

Decision: [vault](docs/decisions/2026-12-02-vault.md).

The vault holds what a workspace or repo needs but git must not track: ADRs, structure, BA documents, plans,
research, notes. People and agents read and write it; it syncs between paired devices, and marked parts publish to
Google Drive, where NotebookLM turns them into podcasts.

## Rulings

- **Where:** `<config dir>/vaults/workspace/<workspace id>/` and `<config dir>/vaults/repo/<repo id>/`, never in a
  working tree, never in the git-dir store (the sandbox denies agents reads there). A repo id is its origin URL and
  root commit, so the same repo on the Mac and the host maps to one vault.
- **Layout:** a folder per kind with a template: `adr/`, `structure/`, `ba/`, `plans/`, `research/`, free folders
  besides. Branch notes in the repo vault under `branches/<branch>/`; a deleted branch's notes go to the Archive.
- **Identity:** each document has a stable id; links and history follow it through renames and moves between scopes.
- **Version store:** content-addressed blobs and a version vector per document. It gives per-file history, undo of an
  agent turn's vault edits together, and sync's merge bases. No git, internal or otherwise.
- **Sync:** over the paired devices' iroh link. Markdown merges three ways against the last synced version; lines
  changed on both sides keep both and show a conflict copy. Binaries: latest wins, the other kept as a conflict copy.
  Deletes are tombstones. Each device holds a full copy and merges on reconnect. Repo vaults link by repo id;
  a workspace vault syncs once linked to a workspace on the other device.
- **Agents:** a chat starts with a context pack (the vault's index, the docs pinned to its workspace, repo or branch,
  one line naming the vault's path). The rest comes from a host tool that routes by the index and returns a section.
  The vault is `--add-dir`ed (Codex: writable roots). Read-only projects and untrusted Council seats get the pack only.
- **Maintenance:** a document declares the code it covers (paths or globs) and the commit it was checked against.
  When that code moves, it is flagged stale and a maintenance job asks an agent to update it.
- **Recipes:** named transforms produce derived documents linked to their sources and regenerate when a source goes
  stale: the generated `structure/`, per-kind bundles, digests, splits and merges, a podcast focus prompt.
- **Drive publishing, one-way:** a marked document or folder publishes to `Detached/<workspace>/<repo>/<kind>/` as a
  Google Doc. Detached keeps the document id ↔ Drive file id map, so an update overwrites the same file and
  NotebookLM keeps its source; a move moves it, a delete trashes it. Secrets are never published. OAuth asks only
  `drive.file`, with the app published to production so tokens do not expire after 7 days.
- **Bundles:** one generated Google Doc per kind ("All ADRs", "BA overview", "Structure"), so a notebook needs a
  handful of sources and one Drive sync refreshes them.
- **NotebookLM:** the owner adds the Drive docs to a notebook once, syncs after changes and generates the Audio
  Overview with a focus prompt a recipe writes from what changed since the last podcast.

## Steps

| Step | What | Done when |
| --- | --- | --- |
| V1 | `core::vault`: scopes, ids, kinds and templates, the version store, history | a document round-trips with history in a `Sandbox` |
| V2 | Vault tab category and sidebar tree, the Markdown editor, search, moves between scopes | a UI test creates, moves and finds a document |
| V3 | Context pack, the section tool, `--add-dir`, read-only rules | a fake agent's first turn carries the pack |
| V4 | Sync over the paired link: merge, conflict copies, tombstones, linking | two hosts in a test converge after offline edits on both |
| V5 | Covers, stale flags, the maintenance job, recipes and derived docs | a code change flags its doc and a recipe regenerates a bundle |
| V6 | Drive publishing: OAuth, folder layout, id map, conversion, bundles, trash | a fake Drive receives updates in place |
| V7 | Podcast focus prompt recipe; the NotebookLM steps documented in README | the owner generates a podcast from a workspace |

## Open

- Maintenance: update stale docs on its own, or ask first (a setting like Council's launch policy)?
- Sync: between any paired devices, or the Mac and the host only?
- An opt-in `nlm` skill to add sources, generate and fetch the audio (cookie-based, unofficial, a separate Google
  account), or the owner's clicks only?
- To check with real files: Markdown → Google Docs conversion on upload, NotebookLM's source and size limits.
