# The adapters catalog is signed in CI

2026-11-17, the owner.

- The catalog's minisign secret key is `ADAPTERS_SIGNING_KEY`, with an empty password, a secret of
  the `adapters` environment only (owner as required reviewer; deployments from `main` and
  `adapters-*` tags).
- `adapters.yml` signs on an `adapters-*` tag, a push to main or a manual run. `plan` lists every
  `adapters-*` release the catalog lacks whose tag is on main and whose `entry.json` names it, into
  the run summary for the reviewer; `sign` adds exactly that, raises `serial`, signs, verifies
  against core's `CATALOG_KEY`, commits the catalog and its `.minisig` to main and uploads both to
  the rolling `adapters` release.
- Removing an entry takes deleting its line and its release, or the next run adds it back.
- Nothing runs on pull requests or forks. The workflow's checks can be dropped by an edited
  workflow; the real gate is the environment's rules and reviewers. Contents:write holders are
  trusted, today the owner alone.
- `make adapters-sign` stays as the manual fallback.
- The CI rule: no model calls and no model credentials in CI; signing keys are environment
  secrets (`release`, `adapters`).
- Why: no manual step between an adapter's release and the catalog that installs it.

Rejected: the key only on the owner's machine (every release and `blocked_cli` change waits for
him); the key in the repo.
