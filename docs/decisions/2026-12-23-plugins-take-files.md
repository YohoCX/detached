# A plugin can take a type of file, and HTTP is the first one

Decided 2026-12-23 by the owner. Extends [Plugin system v2](2026-12-17-plugins-v2.md).

- The plugin system comes first: a plugin names the files it takes, marks what can be run in them and gives the result.
- The HTTP client is a plugin on it, not a part of the app.
- It is not urgent: the system is made well before the plugin.

- Secrets stay with Detached. A plugin gets their names; Detached sends the request and hides their values in what a plugin,
  an agent or a log gets. A secret goes where the person sent it before; an agent's request to another scheme, host or port
  asks once. This guards against a leak by accident, not against a plugin that means harm.
- What a plugin keeps privately lies in the git-dir store. Requests leave from the machine that holds the repository.

The contract is in [the guide for authors](../plugins/README.md).

Why: one way for `.http`, `.sql` and whatever comes next, instead of a client in the app and a second system after it.

Rejected: HTTP inside the app with the same screens opened to plugins later (two pieces of work for one).
