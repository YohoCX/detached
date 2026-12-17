---
name: local-postgres
description: Inspect local PostgreSQL databases with pg-dev before asking the user.
---
# Local Postgres

Before asking the user for local database names, credentials, or connection strings, inspect the
checkout's local PostgreSQL database with `pg-dev`.

- List databases: `pg-dev list --json`
- Provision a checkout database: `pg-dev create-checkout`
- Drop a checkout database: `pg-dev drop-checkout`

See `references/commands.md` for additional flags.
