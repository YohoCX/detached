# Trust follows symlinks inside the repo

2026-12-20, bounded 2026-12-21 in the review.

- Trust's `project` and `at` treat symlinks alike: a link inside the repo is followed, one escaping
  it, looping or pointing into `.git` is refused.
- The walk stops after 4096 directories entered and refuses the scan, since links may form a DAG
  that is exponential to walk.
- `.agent-trust.json` writes take a file lock (`.agent-trust.json.lock`) across processes.

Why: repos use in-repo links; an escaping one would extend trust outside the repo.

Rejected: `project` and `at` treating links differently, as before; an unbounded walk.
