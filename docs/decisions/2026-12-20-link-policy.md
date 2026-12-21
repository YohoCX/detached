# One policy for every link Detached opens

2026-12-20, ported from shellio's link and URL-opener checks (MIT, `crates/core/src/links/LICENSE-shellio.txt`).

- `core::links` decides whether a link may open; markdown, job logs, plugin tabs and the terminal go
  through it, and nothing calls `open_url` around it. A refused link shows why in a notice.
- Schemes: `http`, `https` (with a host), `mailto` (with a recipient) and local files (absolute or
  `~/`). Remote `file://` hosts and UNC paths are refused.
- Refused characters: control, invisible and bidi spoofing ones; invalid UTF-8 or percent-encoding.
- Refused files: missing ones, the exec bit, app bundles, types that run code or redirect when opened
  (`.command`, `.terminal`, `.webloc`, `.fileloc`, `.jar`, ...). Scripts are refused from hyperlinks,
  whose label can hide the path, and from any link on Windows, which has no exec bit (2026-12-21).

Why: links come from agents, MRs, logs and plugins; one opened executable or spoofed path is enough.

Rejected: each call site opening links on its own, as before.
