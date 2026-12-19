# Usage turn record retention

2026-12-20, decided with the owner.

- **90-day retention for usage turn files:** `usage::Cache::read_dir` deletes turn record `.json` files in `runs/turns/` whose filesystem modification time is older than 90 days, and drops their in-memory cache entries along with any entries whose files are no longer on disk.
- **Why:** Turn records are written once per turn and accumulate across every repo over months; pruning on mtime bounds both disk usage and the work needed to build usage reports without requiring a separate background sweep or parsing expired JSON files.

Rejected: retaining turn records forever (unbounded disk and cache growth); keeping 365 days or a fixed file-count cap (longer than the owner needs for usage reporting and requires sorting all files on every scan).
