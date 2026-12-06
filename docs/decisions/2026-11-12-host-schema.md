# The host's read tool: an SDL file and our own synchronous executor

2026-11-12, the owner.

- `detached_read` is described by one SDL file, `crates/kernel/src/host/schema.graphql`, the
  single source of truth. Asking what is there returns the SDL itself; there is no introspection.
- Queries and the SDL are parsed with `graphql-parser`; our own synchronous executor runs over a
  kernel snapshot through `kernel::blocking`, validates against the SDL and limits depth and size.
- No subscriptions: events and messages go through the host's delivery.
- Why: agents get one precise query surface, and the kernel stays synchronous.

Rejected: `async-graphql`, about 100 crates and 47k lines with HTTP, multipart, federation and
dataloader, plus async resolvers against the kernel's model.
