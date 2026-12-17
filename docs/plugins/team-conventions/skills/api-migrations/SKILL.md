---
name: api-migrations
description: "Check backward compatibility and rollout ordering for HTTP, RPC, and schema migrations."
---
# API Migrations

When changing an existing API contract, wire payload, or persisted schema:

1. Expand first: add new optional fields or endpoints while continuing to accept and serve the old shape.
2. Migrate callers and storage before removing or tightening legacy fields.
3. Preserve unknown fields on deserialization when older and newer builds coexist.
4. Add a round-trip test covering both the previous payload shape and the new one.
