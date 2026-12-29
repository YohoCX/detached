# Detached

**Give a task to a team of coding agents, across all the repositories it touches.**

Detached is a native desktop app for macOS, Linux and Windows. It runs the Claude Code, Codex and Antigravity
you already have, puts each task in a Git worktree of its own, runs your checks and merges what passes. It is
also a full Git client: diffs, history, branches, merge requests and pipelines of GitHub and GitLab, Jira
issues and a terminal.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/mission-dark.jpg">
  <img alt="A mission: the chat with the lead agent, and beside it the tasks, changes and checks of two repositories" src="docs/images/mission-light.jpg">
</picture>

- **Many repositories, one mission.** One chat leads work in several repositories at once, with a branch and a
  worktree in each.
- **Tasks run side by side.** What does not depend on each other runs at once. A task is merged when your
  repository's check passes, and is sent back to be fixed when it does not.
- **Few questions.** Routine work goes on by itself. An agent asks before a push to main, a deploy or what
  cannot be undone.
- **On your machines.** Leave the agents on a Mac or Linux host and connect from another desktop over an
  encrypted link. There is no Detached account to create.
- **Native.** Rust on [GPUI](https://gpui.rs), no browser inside. Free software under the GPL.

**Council** has several agents review a change and checks what they found before you read it:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/council-dark.jpg">
  <img alt="A Council: the findings of a review, and the first of them in full" src="docs/images/council-light.jpg">
</picture>

## Install

On macOS 15 or later on Apple silicon, use the installer script to put Detached
in `/Applications`.

```sh
curl -fsSL https://github.com/YohoCX/detached/releases/latest/download/install.sh | sh
```

Intel Macs stay on 0.8.0, the last build for them:

```sh
curl -fsSL https://github.com/YohoCX/detached/releases/latest/download/install.sh |
  DETACHED_URL=https://github.com/YohoCX/detached/releases/download/v0.8.0/Detached-macos-x64.zip sh
```

On Linux x86-64 with a Vulkan or GL driver, download `Detached-linux-amd64.deb`,
`Detached-linux-x86_64.rpm` or `Detached-linux-x86_64.AppImage`. Use the `.deb` or `.rpm` for the
systemd host service; on Fedora, `sudo dnf install ./Detached-linux-x86_64.rpm`. App updates appear
in Settings › Updates. Update a deb or rpm install with the new package.

On Windows 10 or later (x86-64), run `Detached-windows-x64-setup.exe`. It is unsigned, so SmartScreen
asks once. Windows is back in 0.9.2 and so far tested by CI only; a Council on an untrusted subject
needs WSL, which is not built yet, so it refuses to start there.
[Downloads and release notes](https://github.com/YohoCX/detached/releases/latest)

## Work with your repositories

- **Home** starts work from one field: say what to do, pick repositories and the agent. Under it stands what
  needs you, answered in place, finished work with its next step, and the repositories with something to do.
- **Repositories** lists every repository with its branch and changes. A repository opens on its files, the
  tree at the left and the open file at the right, with its log, changes, worktrees, processes, what it
  shares and its settings in tabs.
- **Changes, Terminal and New chat** on Home work on all repositories in their own folders. A mission works in
  worktrees of its own; `Adopt worktrees…` takes over existing ones.
- **Files** open for reading from the tree, the file manager or `detached <file>`; `Edit` begins editing and
  Cmd+S saves. With the HTTP plugin a `.http` file is a form: fill in what is missing and press `Send`.
  Auto-fetch refreshes the Git refs of the open workspaces every five
  minutes; turn it off in Settings › Repositories, for all or for one.
- **Merge requests, Pipelines and Issues** stand behind More, for GitHub, GitLab and Jira, self-hosted
  instances included.

Cmd+K finds a mission or a tab, Cmd+Shift+P an action, Cmd+J the next thing that waits for you.
Cmd+Shift+N opens another window, with a workspace of its own.
Cmd+Shift+Space shows the next keys of the leader sequence, and `f` puts two-letter labels on visible
controls when navigating. On Linux use Ctrl in place of Cmd, with Ctrl+Shift+K for the switcher. Change
shortcuts in Settings › Keys or in `keymap.json`. [Default keymap](docs/KEYMAP.md)

Four themes, each dark and light, and backgrounds behind the window are in Settings › Appearance.
[Your own themes](docs/THEMES.md)

## Missions and agents

Enable and check your installed CLI in Settings › Installed agents. Use Claude Code 2.1.322 or later,
Codex 0.166.0 or later, or Antigravity 1.5.0 or later. Repository hooks, permissions and skills
require per-repo trust.

- **A mission is one chat** with its tools in a panel at the right: Mission, Changes and Files, with Checks,
  Agents and more behind the plus. A card over the panel says what comes next: open merge requests, fix a check,
  finish. Agents merge; you can too, on the merge request's page, in a branch's menu or on Home.
- **Tasks run themselves.** The lead writes a list of tasks. Those that do not depend on each other run at
  once, each in its own worktree. Detached verifies the commits, runs the repository's check and merges the
  task into the mission's branch. A task that fails is fixed up to five times, then says it is stuck while the
  rest go on.
- **Routine work does not ask.** An agent asks before a push to main or a deploy, what cannot be undone, what
  the mission did not make, and what is done in your name. Settings › Asks you first lets each through.
- **Council** has several agents review a change or argue over a question; a fix goes to a branch of its own.
- **Finish and Archive** say what is still open. A mission that is gone keeps a line in History with its
  tokens and cost.
- **Limits.** The menu's foot shows the account limits each provider reports, the model's menu in the
  message box what is left of its own. When a limit is out, the chat says until when and offers to try now
  or go on with another agent; a chat that works on its own goes on by itself. **Keep awake** can hold off
  idle sleep while agents work.

## Remote development

Run Detached on a Mac or Linux host and connect from a desktop on the same release.

On macOS, quit any standalone Detached and run `detached-cli host start` to start a windowless
host for the current login. Open Detached normally to show its window. Closing the window leaves
the host running. Use `detached-cli host status` to inspect the job and `detached-cli host stop`
to stop it. The CLI is also in `Detached.app/Contents/MacOS/`. To start the host automatically
at future graphical logins, turn on **Settings › Network › Start at login**. The launch agent uses
the app’s installed location and the config, data and cache directories selected when enabled.

1. On the host, open **Settings › Network** and turn on **Let other computers in**. On Linux, **Start at login**
   enables the deb or rpm package's user service and linger so it can run after logout and at boot.
   If a standalone window is already running, quit it and start the service with
   `systemctl --user start detached.service`. A desktop launch opens the host's window on request.
2. On the host, open **Machines**, press **Connect a machine** and choose **Let one connect to this
   computer**. It shows a code that works once, for five minutes. On a server without a screen,
   `detached-cli pair` shows one.
3. On the other desktop, open **Machines**, press **Connect a machine** and paste the code. Both
   sides show the same words: compare them and say so on both.

After a restart, paired hosts reappear in **Machines** and reconnect in the background.
Remove a host on the **Machines** page to forget it on this desktop.

**Pairing grants full owner access.** A paired desktop can use host repos, files, merge requests
and pipelines, chats, missions, Council, processes, plugins, Settings and terminals.
This includes credentials, environment values and device management. In a host workspace, Cmd+T
opens a host terminal and Cmd+Shift+T opens a local one. Host work and shells keep running through
a dropped connection. The desktop keeps drafts and pauses new writes until it reconnects. Forward
a host's loopback ports to your desktop from **Ports** (Cmd+Shift+Space P); saved forwards come back on
startup.

Direct connections use iroh. Public relays from n0 are enabled by default and carry encrypted
traffic over TCP 443 when a direct path is unavailable. Add one or more of your own relays in
**Settings › Network** with the enrollment code and fingerprint from
`detached-server`. The relay comes as a Debian package or Docker image, with HTTPS on TCP 443,
address discovery on UDP 7842 and an allowlist the host keeps in sync. Turn off public relays to use your own, or use a
direct route only by disabling all relays. [Relay setup](docs/crates/server/src.md#flow)

Paired devices can manage access on the **Machines** page. If you lose all paired devices, use
`detached-cli devices`, `revoke`, `remote on` and `pair` from a terminal on the running Linux host
as the service user. The host can also check for signed Debian updates and restart after
confirmation. [Host setup, updates and recovery](docs/crates/kernel/src/remote.md#flow)

[What’s new in 0.11.4](docs/releases/0.11.4.md)

In a Detached terminal on macOS or Linux, `detached-cli events --follow` writes JSON pages from
the Events log. Resume with `--after <epoch>:<seq>` using the last page’s cursor. A page marked
`reset` starts a fresh snapshot when that cursor has expired or the owner has restarted.

`detached-cli msg peers` shows the conversations this terminal can send from, their group peers,
and a generation for each running recipient. Send with
`detached-cli msg <from> <to> -- "message text"`. Add `--generation <id>` before `--` when the
message is for that particular live runtime. Without it, the recipient’s conversation keeps the
message even while its agent is offline.

The control commands return 69 when the owner is absent, 75 on a temporary connection failure,
and 74 when the owner’s answer could not be confirmed. Inspect the recipient before repeating a
send that exited with 74.

## License

[GPL-3.0-or-later](LICENSE). The license does not cover the Detached name and icon; forks should use their own.

## Development

Needs rustup (`rust-toolchain.toml` pins the toolchain), git and curl; on macOS the Xcode command
line tools, on Linux the packages `.github/workflows/check.yml` installs. The terminal's emulator, libghostty-vt 1.0, is fetched by
the build: prebuilt on macOS, built from Ghostty's source with [Zig](https://ziglang.org) 0.17 on
`PATH` on Linux and Windows (a few minutes, once per target directory; `GHOSTTY_VT_DIR` keeps it
in a directory of your choice).

```sh
make app         # the app at release speed, on your real config directory
make check       # fmt, clippy, cargo test (core and unit tests)
make check-screens # the headless UI tests
make ui-test     # the UI tests only
make smoke       # boots, draws one frame and exits, on a throwaway config directory
make sign-setup  # once: the "Detached Dev" signing identity that make build uses
make build       # the packages for this OS under target/package
make e2e-app     # packages Detached.app, starts it like Finder does on a temp config directory,
                 # checks PATH, node and hooks
make agent-test  # your `claude` on a fake Messages API, no model calls; needs `claude`
make release     # tags v<version in Cargo.toml>; release.yml signs and publishes Check's packages
```

`DETACHED_CONFIG_DIR` points the app at another config directory; the tests use temp ones.

`.github/workflows/check.yml` signs the macOS build with the same "Detached Dev" identity so
each release satisfies the installed app’s signing requirement. The macOS login Keychain may still
ask to authorize a new build. Once, export the certificate and key from Keychain Access
(My Certificates, Detached Dev, Export, `.p12` with an empty password), store it and delete the file:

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

`.github/workflows/check.yml` (`gh workflow run check.yml --ref <branch>`) builds the packages and
uploads them as run artifacts; `.github/workflows/release.yml` runs on `v*` tags only and signs and
publishes the packages from that commit's green Check run.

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

`crates/core` is the backend (git, forges, accounts, search, settings, agents' processes and
clients), `crates/acp` the client of agents on the Agent Client Protocol, `crates/kernel` the app's
live state, `crates/kit` the theme and the app's components,
`crates/app` the GPUI client, `crates/cli` the `detached-cli` console client,
`crates/remote` the iroh link between desktop and host, `crates/server` the `detached-server` relay,
`crates/fakes` the standalone test binaries, and `crates/forge-fake` a local GitLab and GitHub
Enterprise for the UI tests in `crates/app/tests`, which drive real views headless against temp
repos. The agent tests run scripted fakes of Claude Code, Codex and an ACP agent.

Design: [docs/decisions/](docs/decisions/), [docs/plans/](docs/plans/), [docs/BACKLOG.md](docs/BACKLOG.md),
[docs/TECHDEBT.md](docs/TECHDEBT.md). Release notes: [docs/releases/](docs/releases/).
