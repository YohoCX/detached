# Agent Jira actions through detached_act

2026-12-17, decided with the owner.

- **Agents act on Jira through Detached, never with tokens:** Agents already read Jira through
  `detached_read` (`jiraIssue`, `jiraSearch`). They now also read allowed transitions
  (`JiraIssue.transitions`) and projects with issue types (`jiraProjects`, `JiraProject.issueTypes`),
  and perform writes (`transition`, `comment`, `assign`, `create`) through a single `jira` action on
  `detached_act`. Credentials stay in Detached's token store and are never exposed to agents.
- **Flavor translation lives in `core::jira`:** Agents always pass Markdown for comment bodies and
  new issue descriptions. Detached converts Markdown to ADF for Jira Cloud (REST v3) and to Jira
  wiki markup for Data Center/Server (REST v2), and resolves `assign: me` using `/myself`'s
  `accountId` (Cloud) or `name` (Data Center).
- **Human-friendly transitions:** `transition` accepts a transition id, transition name, or target
  status name (case-insensitive) and answers unknown or ambiguous targets with the allowed
  transitions.
- **Confirmation and role boundaries:** Every `jira` op follows the standard confirmation rule
  (owner confirms on a card showing the op, issue key/summary and text, unless the chat is in Auto
  or Full mode). Council participants and untrusted roles never receive `jira` in `tools/list` or
  execution.

Rejected: handing Jira API tokens or a separate Jira MCP server to agents; exposing raw ADF or wiki
markup to agents; auto-applying Jira writes without confirmation outside Auto/Full mode.
