# Antigravity on ACP, and one set of modes for every provider

2026-11-25, from the `agy 1.5.17` spike and its review.

- Antigravity runs on the user's own `agy acp` (`Launch::AcpCli`), with no adapter in the catalog,
  `min_cli` 1.5.0, login `agy acp --login`, off by default. The Adapters card shows only for
  providers with an adapter.
- `core::backend::Mode` (`Auto`, `Edits`, `Plan`, `Ask`, `Full`) is shared by every provider, with
  Claude's labels; each backend maps it to its wire ids at the seam, and saved wire ids normalize
  on read. ACP's `thought_level` and `reasoning_effort` normalize to one effort.
- `agy` has no ACP mode that skips all prompts, so `Full` is the CLI flag
  `--dangerously-skip-permissions` (`FullMode::CliFlag`), passed only to a trusted session started
  in `Full` (a chat, Council, Fix) and never to an untrusted one. The flag is in the shared adapter's
  key, so a `Full` session shares a process only with other `Full` ones of the same CLI and env,
  never with one that prompts; Council participants, Fixes and loop workers get their own (their
  exit guard). Switching an open session into or out of `Full` is refused with a note.
- Host MCP calls are auto-allowed by how each provider names them (`HostToolMatch`): for
  Antigravity, only a tool name starting with `mcp_<host>_`, where `<host>` is random per session
  so a repo's `mcp_config.json` cannot predict it. Without a name the user is asked.
- Repo trust covers `.agents/`, `.agent/`, `_agents/` and `_agent/` whole, where `agy` finds hooks,
  MCP servers, plugins, rules, workflows and skills, stopping at the repo root. A refused layer
  keeps its reason beside the others. A problem in `.agents/` refuses Codex too, whose globs
  include `.agents/skills`.
- `agy` has no delete, so Delete drops local ownership (`DeletePolicy::KeepExternal`). Past chats
  are read passively from `~/.gemini/antigravity-cli/brain/<id>/`.

Rejected: no `Full` on Antigravity, which would break trusted Council runs; matching host tools by
`title`, which a command's text could spoof; a narrow trust glob, under which `agy`'s executable
hooks and plugins would run unreviewed.
