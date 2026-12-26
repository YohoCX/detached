# Repositories share their settings, exceptions stand apart

2026-12-23, decided by the owner.

- Settings › Repositories is one page. At its top are the settings of all repositories: fetch in the background,
  finished work, the check, whether agents may work there, skills, environments.
- A repository has its own value only as an exception. The page lists the repositories that differ, says what differs,
  and `Back to the default` removes the exception.
- A new repository takes the defaults. What belongs to one repository alone (its folder, account, remote, taking it off
  the list) is on the repository's own page.
- The upgrade keeps what works today: a value most repositories share becomes the default, the others become exceptions.

Why: a workspace of a dozen repositories had a dozen equal pages, and one change took a dozen visits.

Rejected: a page for each repository in the menu of Settings
([before](2026-12-22-settings-five-groups.md)); copying settings from one repository to others.
