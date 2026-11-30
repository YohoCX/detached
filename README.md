# Detached

A native multi-repo git client for macOS and Linux, with AI agents beside your repos.

- **Every repo in one sidebar:** fetch and pull all, branches and smart checkout, diffs, files and
  find in files at any ref, the git log.
- **Merge requests and pipelines** for GitLab and GitHub, self-hosted GitLab and GitHub Enterprise
  included.
- **Agent chats** with Claude Code, Codex and Antigravity: per-repo trust, turn snapshots you can
  restore, skills, and a read-only view of the client.
- **Council of agents:** review a branch, gate a merge, triage an MR or issue, review a plan, argue
  a question. Each finding can be fixed in its own worktree and reaches your branch on your click.
- **Docs, processes, terminals:** a repo's plans and decisions, dev servers with encrypted env
  profiles, terminal tabs in the current repo.
- **JetBrains git features and keymap**, GPU-drawn (no web view), themes.

Default shortcuts: [docs/KEYMAP.md](docs/KEYMAP.md); Settings › Keymap lists them all, and
`keymap.json` in the config folder overrides them.

Detached itself does not commit, stage or push your code. It changes a repo only when you ask:
switch, stash and pull; worktrees it creates and removes for you; restoring a chat's turn; and
Council's fixes, which are committed on a branch of their own in their own worktree and reach your
branch only when you click Merge. Agents in a chat edit files with your permission.

Select **Main checkouts** to browse the workspace's repositories on their current branches.
Create a named session to work in a separate worktree for each member repository, or adopt
worktrees you already have. Files, Go to File and Find follow the selected session. Split its
panes to keep a file, chat or terminal visible side by side. Archive an idle session to keep
its worktrees and open tabs for later. Earlier chats and tabs are readable from Archive.

Detached opens code and Markdown files from Finder, Explorer and the file manager (and `detached <file>`):
a file in a workspace repo opens in the session that holds it, any other as a plain tab that offers to
add its git repo to the workspace. These files can be edited and saved (Cmd+S); a closing tab or window asks about
unsaved changes, and a change on disk reloads the tab or asks first.

Errors and warnings collect in Events. Themes include Indigo (the default), Slate, Fleet, Classic and Catppuccin, each
in System, Light or Dark mode. You can edit custom themes in the config folder's `themes` directory
and see changes as you save.

Folders belong to workspaces, e.g. "Office" and "Personal". Switch workspaces in the top bar.
Each session keeps its pane layout, and open terminals and chats keep running when you switch.
The project tree nests related files under their main file (`a.spec.ts` under `a.ts`, `bun.lock` under
`package.json`); `fileNesting` in `settings.json` adds or replaces rules by main suffix, e.g.
`{".vue": [".spec.ts"]}`, and an empty list drops one.

## Agents

Detached runs the Claude Code you installed: the `claude` command on your PATH, or a path set in
Settings › Agents, version 2.1.322 or later, on your own login and plan. It ships no copy of Claude
Code, never reads your login, and does not change what Claude Code sends. Settings › Agents runs
Anthropic's installer and logs you in from a terminal tab. Detached is an independent project, not
made or endorsed by Anthropic or OpenAI.

Enable Codex in Settings › Agents to use your own `codex` CLI (0.166.0 or later) and login.
The Codex backend defaults to Direct. Select `codex-acp` in the same settings to use the adapter
from Detached's signed catalog.
Antigravity is also optional (`"agents": {"antigravity": true}` or toggled in Settings › Agents) and
runs directly on your `agy` CLI (1.5.0 or later) over its built-in `agy acp` server, with no
separate adapter.
Settings › Agents shows the CLI version and whether it is logged in when the CLI reports its status.

- **Chats** on a repo or a whole folder, with the model, effort and permission mode you pick. A
  chat starts its agent on the first message, and a past conversation opens as history. Paste or
  drop images and files into a message; one sent while the agent works waits in a queue. Each
  tool call that needs permission asks you; "Always" is kept by Detached for that exact call, never
  written into the repo's settings. Each turn's changes are snapshotted, so you can restore them.
  For Claude, the bar shows what is left of your plan's 5-hour and weekly limits. Past
  conversations include chats started from the CLI. Delete is available for chats Detached identifies as its own.
  Images in an agent's reply show as links and never load by themselves.
- **Trust.** A repo's own agent settings (hooks, permissions, skills, commands) load only once you
  accept them, and a change to them asks again.
  Claude Code's Read tool and a plain `cat`, `head`, `tail` or `less` of a `.env` file are refused;
  other commands and scripts are not, so a `.env` is not safe from an agent that runs commands
  without asking. Codex chats have no such refusal.
- **No third-party MCP servers.** Detached's chats and Council runs load no MCP server but Detached's
  own: not yours, not a repo's `.mcp.json`, not a plugin's, not claude.ai connectors. Codex's are
  turned off by name, as listed in your `~/.codex/config.toml` (or `$CODEX_HOME`'s) and the repo's
  `.codex/config.toml`; a server Codex finds anywhere else still loads. They run outside every
  permission rule and cost context on every turn; extend the agents with skills that run scripts
  instead.
- **Council** puts several agents on one subject: a review or a pre-merge gate of a branch, triage of
  a merge request or an issue, a review of a plan or any document. On a question, a dialectic has
  two agents argue opposite sides and rebut each other, and a judge weighs them; a brainstorm
  collects ideas, groups them and ranks them by value and cost. Each finding is checked by another
  agent before you see it; you Fix, Dismiss or Defer it. A Fix runs in a worktree on its own branch
  and is checked again. A subject you have not marked trusted, such as a merge request from a fork,
  gets a sandboxed, read-only review and no Fix. Stats shows how each role, lens and model did, and
  past revmux rounds can be imported. With Codex on, Codex can verify the findings. A chat's
  agent can start a Council too: Settings › Agents asks you first (the default), lets it start
  without asking, or never; trust rules stay the same.
- **Agents read the client, not pasted text:** branches, merge requests, pipelines, docs and
  processes come to them through a read-only tool. Chats you put in one group can message each
  other.
- **Skills** from `.claude/skills`, `~/.claude/skills`, `~/.agents/skills` and the repo's own store
  reach every chat; Settings › Skills lists them.
- **Docs.** The Docs app reads a repo's `docs/INDEX.md`, its plans and decisions, and marks a doc
  stale when the code it covers changed after it. Agents look up docs the same way, and a turn that
  changed covered code says which docs may need an update.
- **Processes.** Define a dev server or any command once and run it from the Processes app, with an
  env profile whose values are encrypted under a key in the system's credential store and blanked
  out of the log. Each definition says whether agents can see its log or also start it.
- **Worktrees** from Settings › Worktrees, with a recipe of files to copy and an install command.
- **Sharing.** Skills, Council modes, recipes and process definitions are kept in the repo's git
  directory, or shared with your team in `.detached/` (Settings › Sharing).
- **`detached-cli`** (Settings › Command line installs it on PATH) lets a script in a Detached
  terminal tab ask the client what it knows, and run a command with an env profile after you
  confirm.

## Install

macOS 15 or later, on Apple silicon or Intel:

```sh
curl -fsSL https://github.com/YohoCX/detached/releases/latest/download/install.sh | sh
```

Installs the package for the Mac's chip, `Detached-macos-arm64.zip` or `Detached-macos-x64.zip`, as
`/Applications/Detached.app` (`DETACHED_DIR=~/Applications` to change). The app is signed
with a self-signed identity and not notarized, so a copy downloaded in a browser is blocked by
Gatekeeper; the script avoids that. Account tokens are kept in the macOS Keychain. Older Macs stay
on v0.3.0:

```sh
curl -fsSL https://github.com/YohoCX/detached/releases/download/v0.3.0/install.sh |
  DETACHED_URL=https://github.com/YohoCX/detached/releases/download/v0.3.0/Detached-macos.zip sh
```

Linux (x86-64, with a Vulkan or GL driver) packages are on the
[releases page](https://github.com/YohoCX/detached/releases/latest): `Detached-linux-x86_64.AppImage`
and `Detached-linux-amd64.deb`. They are built but not yet tested by hand. Tokens go to the Secret
Service (GNOME Keyring, KWallet). Windows is paused: 0.7.2 is its last package, and it gets no updates.

Chats and Council need Claude Code, which Settings › Agents installs and logs in to; Codex is
optional, and everything else works without either. The agents have been used by hand on macOS only; on Linux they have
passed the automated tests alone.

The app looks for a new release at launch and daily and offers it in the status bar, which opens
the Updates page of Settings: there it downloads with its progress, its signature is checked, and
it installs when you click Restart now, which first names the chats and shells a restart ends. A
deb is updated by installing the new `.deb`.

## Remote development

Install Detached on a Linux host and on your Mac or Linux desktop, using matching releases.
Use the desktop `.deb` on a systemd host to keep Detached running with its window closed.

1. **Turn remote on.** On the Linux host, open **Settings › Remote › Set up remote…** and
   enable remote access. Public relays are ready by default. Enable **Start at login** to
   enable the user service and linger, which lets it start at boot and run after logout.
   If you set this up in a standalone window, quit Detached once, run
   `systemctl --user start detached.service` as that user, then launch Detached again.
   The service opens the home window on request and keeps running when it closes.
2. **Invite your desktop.** On the host, choose **Invite device** and copy the one-time
   invitation. It expires in five minutes.
3. **Connect.** On your desktop, choose **Connect to a host…** and paste the invitation.
   Compare the host fingerprint, name the device, then compare the new device's fingerprint
   on the host and approve it. Open the host from the workspace switcher
   (Cmd+Shift+H on macOS, Ctrl+Shift+H on Linux).

**Pairing grants full owner access.** A paired desktop can read and edit host files, use Git,
review merge requests and pipelines, run chats, Council, the plan loop, processes and plugins,
open host plugin and agent terminals, and change host Settings. That access includes credentials
and environment values, and lets a paired device invite or revoke others. Approve only devices
you control.
The host runs the work and resolves its filesystem paths. Browser links open on the desktop
you are using, and appearance and keybindings belong to that desktop. A connection drop leaves
accepted work running. The client keeps drafts and cached reads and pauses new writes until
it reconnects.

### Bring your own relay

Detached has no central account service. iroh can connect directly over UDP and fall back to
encrypted relay traffic on TCP 443. Relays see encrypted traffic and routing metadata.
Public relays are provided by n0. In **Settings › Remote**, you can add your own
`detached-server` relays and switch public relays off. With no relays enabled, the devices need
a direct route.

Install the relay `.deb` or load the Docker image from the release on a server with a publicly
reachable DNS name and TCP 443 open for HTTPS and Let's Encrypt. Get the one-time enrollment
code and fingerprint from the service journal or container logs. In **Settings › Remote ›
Add server…**, paste the code, check the fingerprint and pair the server. The host syncs the
relay's allowlist as devices join or are revoked. Keep the old relay reachable during a
migration so offline devices can reconnect and learn the new route. A device that loses its
route can use a fresh invitation. [Relay installation commands](docs/crates/server/src.md#flow)

### Host updates and TTY recovery

In a host workspace, **Settings › Remote › Update host…** checks for a signed Debian update.
An administrator must first enable the installed update rule with
`sudo visudo -f /etc/sudoers.d/detached-update`, using the template at
`/usr/share/doc/detached/detached-update.sudoers.example` and replacing `HOST_USER` with the
Linux user running the service. You can also install a new desktop `.deb` on the host.
An update or **Restart host…** asks before dropping the connection and ending active turns
and shells. If the host is unavailable, check `systemctl --user status detached.service` on
Linux. A locked Secret Service can leave forge credentials unavailable until unlocked there.

If you lose access from every paired device, use an interactive terminal on the host as the
same Linux user, while the service is running.

```sh
detached-cli devices
detached-cli revoke '<device name or endpoint>'
detached-cli remote on
detached-cli pair
```

Revoke missing devices, then use the invitation printed by `pair` in **Connect to a host…**
and compare the host fingerprint. Compare the joining device's fingerprint on both screens
before approving it at the TTY. For custom data directories, give `detached-cli` the same
`DETACHED_CONFIG_DIR` and `DETACHED_DATA_DIR` as the service.

## License

[GPL-3.0-or-later](LICENSE). The license does not cover the Detached name and icon; forks should use their own.

## Development

Needs Rust 1.90+, git and curl; on macOS the Xcode command line tools, on Linux the packages
`.github/workflows/check.yml` installs. The terminal's emulator, libghostty-vt 1.0, is fetched by
the build: prebuilt on macOS, built from Ghostty's source with [Zig](https://ziglang.org) 0.17 on
`PATH` on Linux (a few minutes, once per target directory; `GHOSTTY_VT_DIR` keeps it
in a directory of your choice).

```sh
make app         # the app at release speed, on your real config directory
make check       # fmt, clippy, cargo test (core, unit and headless UI tests)
make ui-test     # the UI tests only
make smoke       # boots, draws one frame and exits, on a throwaway config directory
make sign-setup  # once: the "Detached Dev" signing identity that make build uses
make build       # the packages for this OS under target/package
make e2e-app     # packages Detached.app, starts it like Finder does on a temp config directory,
                 # checks PATH, node and hooks
make agent-test  # your `claude` on a fake Messages API, no model calls; needs `claude`
make release     # tags v<version in Cargo.toml>; CI builds every platform and publishes it
```

`DETACHED_CONFIG_DIR` points the app at another config directory; the tests use temp ones.

`.github/workflows/release.yml` signs the macOS build with the same "Detached Dev" identity, or
Keychain access breaks on update. Once, export it from Keychain Access (My Certificates, Detached
Dev, Export, `.p12` with an empty password), store it and delete the file:

```sh
base64 -i Detached.p12 | gh secret set MACOS_CERTIFICATE
```

Each package, and the `latest.json` the app checks for updates, is also signed with a minisign
key, whose public half is `PUBLIC_KEY` in `crates/core/src/update.rs`; the release job refuses to
publish without both. The key is a secret of the `release` environment: once, create it under
Settings, Environments, with yourself as required reviewer and only tags `v*` allowed.

With a key already in use, move it there; installed copies reject a new one:

```sh
gh secret set UPDATE_SIGNING_KEY --env release < minisign.key
gh secret delete UPDATE_SIGNING_KEY             # the repository copy, which any workflow can read
```

Only on first setup, make the key (`brew install minisign`):

```sh
minisign -G -W -p minisign.pub -s minisign.key  # -W: no password, so CI can sign
gh secret set UPDATE_SIGNING_KEY --env release < minisign.key
sed -n 2p minisign.pub                          # the PUBLIC_KEY value; commit it
```

Then keep `minisign.key` in a password manager and delete the file: an installed copy only takes
updates signed with the key it was built with.

Running the workflow by hand (`gh workflow run release.yml`) only builds, with the files as run artifacts.

The adapters catalog, from which Codex's adapter installs, is signed by
`.github/workflows/adapters.yml` in the `adapters` environment; its setup is in
[the decision](docs/decisions/2026-11-17-catalog-signed-in-ci.md).

A panic leaves a report in `crashes/` of the config directory (on macOS `~/Library/Application
Support/com.w-devs.detached`). Release builds carry no symbols, so its backtrace is addresses; on
macOS the release's `Detached-macos-<arch>-dSYM.zip` names them, with the report's load address:

```sh
ditto -x -k Detached-macos-arm64-dSYM.zip .
atos -o detached.dSYM -arch arm64 -l <load address> <addresses> | rustfilt  # cargo install rustfilt
```

`crates/core` is the backend (git, forges, accounts, search, settings, agents' processes, Claude
Code's client), `crates/acp` the client of agents on the Agent Client Protocol, `crates/kernel` the
app's live state, `crates/app` the GPUI client and `crates/forge-fake` a local GitLab and GitHub
Enterprise for the UI tests in `crates/app/tests`, which drive real views headless against temp
repos. The agent tests run scripted fakes of Claude Code and of an ACP agent.

Design and history: [PLAN-NATIVE.md](PLAN-NATIVE.md) (the native client), [PLAN-FOUNDATION.md](PLAN-FOUNDATION.md)
(the kernel), [PLAN-AGENT-HOST.md](PLAN-AGENT-HOST.md) and [PLAN-COUNCIL.md](PLAN-COUNCIL.md) (the
agents), [docs/decisions/](docs/decisions/), [docs/BACKLOG.md](docs/BACKLOG.md),
[docs/TECHDEBT.md](docs/TECHDEBT.md). Release notes: [docs/releases/](docs/releases/).
