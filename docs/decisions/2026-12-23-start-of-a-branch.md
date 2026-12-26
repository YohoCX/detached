# What a mission's branch starts from

Decided by the owner on 2026-12-23.

- A new branch still starts from what the main checkout stands on, unless the repository's settings name a base or the
  person chooses another over the field it is started from.
- An agent chooses another start with `base` of `assemble`, when it adds a repository and also for one already in the
  mission, while its branch has no commits of its own, no changes and no task at work.

Why: a checkout that stands on a feature branch gives a new mission that branch's files as its own. Rejected for now:
starting from `origin/HEAD` always, as work merged into the local `main` and not pushed would be missing.
