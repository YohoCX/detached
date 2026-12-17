---
name: error-style
description: "Write actionable Rust errors without unwrap/expect in production paths."
---
# Rust Error Style

When writing or reviewing Rust error handling:

1. Avoid `unwrap()` and `expect()` outside tests and proven invariants; propagate `Result` instead.
2. Name the failing subject and reason in user-facing messages so the caller can act without reading logs.
3. Keep domain error variants small; preserve the underlying cause when crossing IO or network boundaries.
4. Test both the error path and that partial state is cleaned up on failure.
