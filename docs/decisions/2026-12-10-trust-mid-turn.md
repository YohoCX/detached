# Trust check in the middle of a turn

Decision for Desktop 0.8.9, recorded 2026-12-10.

A rebase, merge or checkout moves trust files (`.claude/settings*.json`, `.mcp.json`,
`.claude/skills`, `.codex/**`). The fingerprint of any moved file changed, so the session was
cancelled and ended with `End::Trust`, which killed workers mid-work and left hundreds of
uncommitted files.

1. The mid-turn check compares the settings' key, not the fingerprint. `Project::key` is built
   per trust file from its path and what the file may run or grant, in full: settings JSON
   without the quiet keys, `.mcp.json`, both as canonical JSON with sorted keys (raw text if it
   does not parse); a file under an optional provider layer (`.codex`, `.agents`, ...) by its git
   object id; a skill's, agent's or command's whole front matter, not its body. Same key: the
   turn goes on and the remembered snapshot takes the new state. A new key that
   `core::trust::trusted()` accepts for the new state: the turn goes on too. The turn's end check
   uses the same rule.
2. New untrusted settings end the turn and the session, except for moved paths the backend never
   reloads mid-turn (`Caps.blocks`) or the session's provider does not load at all (its `trust`
   globs: a Claude turn ignores `.codex/**` and `.agents/**`, a Codex turn `.claude/**`): there
   the turn is not interrupted, even in a rebase or merge, and its end ends the session, so the
   trust request comes before the next turn.
3. A plan step follows the same rule. The plan loop's checkpoint (`Guard`) keeps the trusted
   fingerprint and the key: a moved fingerprint with the same key passes, the same fingerprint
   must still be trusted, a different key asks again. A saved baseline without a key compares
   as before: any moved fingerprint fails. Codex blocks nothing, so for it new untrusted
   settings still interrupt.
4. The chat's settings review (`review_settings`, `saw`) compares the key too: an accept after a
   rebase that kept it goes through and trusts the current bytes, and an answered review is not
   shown again for them.

Why not the items: they are a display summary and lose information. `env` lists key names
without values, `permissions.deny` and `ask` give no item, values are cut at 120 characters,
hooks drop their matcher, and an optional-layer file is only "unparsed". Equal items would
accept a changed env value, a dropped deny rule or a rewritten `.codex/config.toml`.

## Experiment, `make agent-test`, the CLI 2.1.341 on the fake Messages API, direct backend

Each test writes the file in a tool call mid-turn and a later tool call checks the effect
(tests in `crates/kernel/src/session/tests/real.rs`).

- Hooks in `.claude/settings.json` (PreToolUse on Bash): never ran for the next Bash call.
- A `permissions.deny` rule in `.claude/settings.local.json`: the denied command still ran.
  Control: the same rule present and trusted at the start denies it.
- A new `.mcp.json` server: never started. Control: even present at the start it does not,
  because the direct backend passes `--strict-mcp-config`; the file is read only by other tools.
- A skill, a command and an agent: absent from the next request of the same turn. Control:
  present at the start, all three are in the first request.

So for Claude every kind in `blocks` is confirmed not to load mid-turn, and no interruption
is needed for them. Not shown: whether the CLI loads them on the next turn of the same
process (the app ends the session before then, so it does not matter).

Codex could not be run: the stand has no Codex counterpart of the fake API, and `make
codex-live` is the owner's. From the docs: project `.codex/` layers load only for a trusted
project, and a third-party post claims that since v0.130 a running thread reloads
`config.toml` and applies hooks on the next turn. Neither the sources nor the docs I could
read settle whether a change lands inside a running turn, so Codex keeps the safe behaviour,
the interruption, and `blocks` stays empty.

## Rejected

- Comparing the items: see above.
- Comparing only fingerprints, as before: any unrelated edit to a trust file kills the work.
- Blocking every path for Claude regardless of the experiment: it would hide hooks that a
  future CLI starts loading live; the list stays per path and tested.
- Trusting the new state silently: the user's yes is for specific items.
