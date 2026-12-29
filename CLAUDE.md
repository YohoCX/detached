# Detached

Multi-repo git client, native on GPUI. It writes to a repo only through switch, stash, pull, fetch
(including auto-fetch) and prune, branch creation, deletion (local, and remote on the owner's Delete or
a merge that removes the source branch) and upstream changes, managed worktrees
(`git worktree add`/`remove`), Council's pinned trees and finder branches with their Merge and Discard,
a Fix's branch and worktree, a mission's tasks (a `detached-task/` branch and worktree for each, merged
into the mission's branch or, by the repository's setting, the local `main`), MR subject refs under `refs/detached/subjects/`, chat turn snapshots
and restores, the removal of old versions' backups under `refs/detached/loop/`,
the git-dir store and Share / Make local moves, a file saved in its tab, and Review's local
fast-forwards and branch pushes for an MR set. The host makes the same writes on its machine.
- `crates/core`: the backend (git, forge, accounts, search, settings, store, the agents' processes
  and PTYs in `proc`, defined processes in `processes`, plugins from a folder in `plugins`, the env
  store in `secrets`, the agent backend seam in `backend`, Claude's direct client in the private
  `claude`, Codex's in the private `codex`, and trust),
  blocking Rust, no UI types.
- `crates/acp`: the ACP client on `agent-client-protocol`, a blocking API whose async deps stay
  inside.
- `crates/kernel`: the app's live state and its exchange as GPUI entities (`blocking`, `ui_state`,
  `Activity`, `Doc`, `Session`, the `Settings` snapshot), on gpui-pre alone; it draws nothing. See [the kernel decision](docs/decisions/2026-12-07-kernel.md).
- `crates/kit`: the theme, display text and the app's own components (`detached-kit`, lib `kit`);
  see [the decision](docs/decisions/2026-12-22-own-kit.md).
- `crates/app`: the client on GPUI (gpui-kit), binary `detached`; see [the native client decision](docs/decisions/2026-12-07-native-client.md).
- `crates/cli`: `detached-cli`, the console client on `core` alone.
- `crates/remote`: the iroh link between desktop and host, on its own Tokio runtime.
- `crates/server`: `detached-server`, the self-hosted relay.
- `crates/fakes`: the standalone `fake_*` test binaries (`fake_acp`, `fake_claude`, `fake_codex`, `fake_hook`, `fake_mcp`, `fake_pg`, `fake_tracker`).
- `crates/forge-fake`: a local GitLab and GitHub Enterprise for the tests.
- `vendor/gpui-pre`: GPUI with two additions, `Window::magnify` ([the pinch decision](docs/decisions/2026-12-24-pinch.md))
  and `App::window_at_hand` ([several windows](docs/decisions/2026-12-22-several-windows.md)), and tips that a press
  keeps away; see `vendor/README.md`.

## Commands

```sh
make check    # the merge gate: fmt, structure, clippy -D warnings and all tests but the screens
make check-screens # the screens as a person uses them (`--test person`); also green before a merge and a release
make structure # the baseline ratchet, structure checks and crate layer tests alone
make check-linux-docker # Linux merge gate and smoke in Docker, with logs in target/linux-qa
make linux-stand # report the active Linux graphics and input setup
make app      # the client at release speed, on the real config directory (the owner's only)
make kit      # the gallery: a whole mission, and every component of crates/kit in every state and theme;
              # SHOTS=<dir> draws the mission there instead, with FROM=<section> the components
make ui-test  # the UI tests only; t=repos runs tests/repos.rs alone
make agent-test  # your `claude` on a fake Messages API, through the direct backend
make codex-live  # the owner's, never CI's: Codex's live rows on his own `codex` and login, a few
                 # model turns
make agent-login # the owner's, never an agent's: `detached --session` on his own `claude` and login,
                 # a temp repo and config directory; prompt=, args="--past|--resume <id>|--delete <id>"
make clean-build AGE=7d DRY_RUN=1 # list old Cargo incremental units; omit DRY_RUN to clean
make clean-runs AGE=7d DRY_RUN=1  # list old target/runs outputs of committed completed plans
make warm     # macOS, in a new worktree: clones target/debug of the worktree that built last
make ramdisk  # macOS, once per boot: the tests' sandboxes go on a RAM disk, a quarter faster
make smoke    # build and run `--smoke` on a temp config directory, recording the stand on Linux
make drive    # macOS and Linux: the app for an agent to drive, headless over temp repos and the fake Claude;
              # repos=<n>, DRIVE=<dir> (default $TMPDIR/detached-drive), PLUGIN=<dir> to install, REAL=1 for data
              # like a person's; usage below
make fmt      # cargo fmt over the workspace
make build    # the packages for this OS under target/package (scripts/package.sh)
make deny     # cargo deny over deny.toml (advisories, bans, licenses, sources); by hand, not in CI
make e2e-app  # macOS: packages Detached.app and runs its --self-test through LaunchServices
make sign-setup  # once, macOS: the "Detached Dev" signing identity that make build uses
make release  # tags v<version in Cargo.toml> once Check passed on HEAD; release.yml signs and
              # publishes Check's packages. Run `gh workflow run check.yml --ref main` by hand first
make adapters-sign  # the owner's fallback to adapters.yml, which signs in CI: signs
                    # adapters/adapters.json (entry=<entry.json> adds one); the first run makes the key
make plugins-sign   # the owner's fallback to plugins.yml, which signs in CI: signs
                    # plugins/plugins.json (entry=<entry.json> adds one); the first run makes the key
```

Keep this list in sync with the Makefile.

Driving the app: run `make drive` in the background; once it prints `ready <sock>` (`<dir>/sock`, or
one in /tmp when that path is too long for a socket), each `echo '<command>' | nc -U <sock>` answers
one JSON line, `{"ok": …}` or `{"error": "…"}`:
`shot <name>` (the PNG's path), `tree` (visible elements: id, role, label, value, bounds),
`click <id>`, `hover <id>` (its tip comes up), `type <text>`, `key <chord> [<chord>…]`, `act <action>` (`text.increase`), `scroll <id> <dy>` (dy > 0 goes down),
`pinch <id> <delta>` (0.5 enlarges by half), `drag <x> <y> <to x> <to y>`,
`wait <id|text>` (30 s), `resize <w> <h>`, `mode light|dark`,
`frame macos|windows|bare` (whose window buttons it has), `window main|<n>|over` (which window the next commands go to:
the first, the nth one opened, or the small one where an ask is answered over other apps), `quit`. An id is `name` or `name:3`;
`scope/id` picks one of several. The chat runs `fake_claude` (crates/fakes/src/bin): `pong` answers
`said pong`; `wait chat.send` before the next prompt, as a busy chat drops Enter.
Look at a screen with `REAL=1` (`crates/app/tests/real.rs`): thirty repositories of which several share a name,
long names of missions, models and commands, full lists and ten machines that do not answer; `show answer` says an
answer with a wide table.

Opening files: `detached <path>…` hands the paths to the running app over the owner socket (`Ask::Open`,
answered to any local process) and exits; without one it starts and opens them. macOS gets Finder's files
from GPUI's `on_open_urls`; `file-associations` in `crates/app/Cargo.toml` and `scripts/package.sh` (the
bundle's `LSHandlerRank`) make Detached their default app.

## Code style

- Simple, clean, short. If it can be shorter without losing clarity, make it shorter. Fewer lines,
  fewer abstractions, fewer helpers; no speculative code, no options nobody asked for.
- Comments only where code cannot explain itself: a non-obvious reason, a workaround, a trap. One
  short line. No comments that restate code, narrate history, cite tickets or reviews, or shout in
  capitals. History belongs in the commit message.
- This beats matching the surrounding style: in over-commented code, write the new code short and
  trim comments in what you touch.
- No duplicated code: one home per helper kind (display text `kit::fmt`, notices
  `kernel::activity`, tips `kit::controls::tip`, overlays `window`, git `core::git`); a helper moves
  there at its second user, a one-use helper stays private next to its use.
- One responsibility per module, type and function. Crates depend down the layers of
  [the architecture decision](docs/decisions/2026-12-20-architecture.md); inside `crates/app` a module
  names only modules before it in that decision's order, and verticals reach each other through
  a kernel entity, a `Doc` or action, a lower vertical's `api.rs`, or a registry.
- Sizes: a non-test file at most 800 lines, a test file 3,000, a function 120, at most 7 arguments,
  no new `#[allow]`. Touching code past a limit, split the part you change first.
- A commit that moves code changes no behavior; a commit that changes behavior moves nothing.
- Name things for what they do; no `util`/`helpers`/`common` grab-bags in a vertical, no flags that
  switch a function between two jobs.
- `make structure` checks these; its baselines only shrink: never raise one to pass.
- Every subagent prompt that writes code carries this section.

## Rust

- `cargo fmt`, `clippy --all-targets -D warnings`, edition 2024.
- Errors: `core::error::Result`; UI code shows them through notices, never
  `unwrap`/`expect` outside tests and true invariants.
- Core stays blocking and UI-free: no gpui, no async runtime in `crates/core`.
- Never call core on the UI thread or on GPUI's executors: go through `kernel::blocking::run`/`stream`.
- Long ops take an op id and honor cancel; streams are batched per frame on the UI side.
- The kernel draws nothing and imports no kit component: `crates/kernel/clippy.toml` bans GPUI's
  elements, `Render` and `Window`, and `forbid` at its root keeps an `#[allow]` from lifting that.
- Core owns `settings.json`: `AppState::update` is its only writer, and the kernel's `Settings` is a
  read-only snapshot that a `blocking::run` reloads when core's revision moved. A module keeps its
  own top-level key, a block (`block`, `set_block`); keys a build does not know survive its saves.
- Nothing above `core::backend` names a provider's protocol: `core::claude` and `core::codex` are private and
  `crates/acp` exports `backend()` alone, `crates/app` does not depend on `detached-acp`, and a source
  scan in `core::backend`'s tests fails on a protocol word in the kernel or the app.
- Platform code goes in `core::os` or behind `cfg` in the one place that needs it.
- The `e2e` feature of core is test-only: never a normal dependency of `crates/app`.

## Native UI

- Views read the kernel's entities (`Workspace`, `Repo`, `Activity`, `Settings`, `Update`) and their
  own state. A view may keep what exists only to draw (a laid-out text, a scroll position); it keeps
  no state the kernel holds. The exception: the Settings pages reload their own copy of the settings in
  the job that writes them, so a picker never lags a change made on the page.
- What a view loads and others share or reload is a kernel `Resource` the view holds an `Interest`
  in; its policy, not the view, decides when it reloads. A Refresh button calls `refresh()`; a write
  outside a job declares the repo's status stale with `kernel::invalidate::status`.
- Screens are built from `crates/kit` ([decision](docs/decisions/2026-12-22-own-kit.md), [the look](docs/LOOK.md)):
  `basis` (text, surfaces, lists), `controls`, `patterns` (page, rows, sheets, settings), `frame`. A piece that is
  missing is added there in its own commit, with its states in the gallery (`make kit`).
- Colors come from `kit::colors(cx)` and `Tone`, sizes from `kit::tokens`, never literals in views.
- The window ([decision](docs/decisions/2026-12-22-frame-and-keys.md)): the menu at the left, one page beside it. A page
  registers in `pages.rs`, a tool of a mission's panel in `panel.rs`; neither paints a ground of its own, so the
  background shows through.
- Layout ([decision](docs/decisions/2026-12-20-layout-rules.md)):
  - Pair `.truncate()` with `.min_w_0()` in flex rows (and `.w_full()` in columns that do not stretch).
  - A dynamic name shrinks with a tip that says it whole; what stands beside it is `.flex_none()`.
  - Never `.flex_wrap()` beside dynamic text or a `flex_1()` spacer; split a toolbar into a shrinking left group and a `flex_none` right group.
  - Keep ticking numbers (`kit::controls::counts`) and toggling buttons at a stable `min_w`.
  - Disable a busy button instead of unmounting it; hover, focus and a spinner never change a row's height.
  - Text-coupled sizes come from the functions of `kit::tokens`, which follow the text size.
  - A sheet is `kit::patterns::sheet`: its body scrolls, its foot stays.
- Repo scope ([decision](docs/decisions/2026-12-20-repo-scope.md)):
  - Single-repo views use `repos::repo_menu`, defaulting to `Workspace::session_current()` until pinned; aggregate views offer "All repos".
  - Picking a repo in a view never changes `Workspace::current()`; only opening a repository's page or a place in the chooser does.
  - Item actions act on that item's repo; global single-repo actions act on the focused view's repo (or prompt via `search::choose_checkout` on Home / "All repos" with 2+ repos); bulk sync acts on `Workspace::session_repos()`.
  - The panel's foot (branch, merge request) follows `session_current()`; the state of the checks on their tab covers `session_repos()`; agent GraphQL `workspace.current` is the agent's own repo (`spec.repo`, or null in multi-repo chats).
- A mission is one chat with its tools in a panel at the right; it keeps its tabs, sizes and focus, and switching
  missions preserves running work.
  History reads the chats of archived missions; tabs closed before missions open read-only in the live center.
- Keys: built-in ids live in `actions.rs`. Plugins register namespaced ids at runtime without
  default chords. Default chords in `keymap.rs` match docs/KEYMAP.md. Text fields and the editor
  keep their keys through binding contexts.
- UI state that persists goes through `kernel::ui_state` with the owner's key prefix (`sidebar.`, `size.`,
  `tree.`, `viewer.`, ...).
- gpui-kit and gpui-pre are pinned exactly (`=`). An upgrade is its own commit: bump, fix breakage,
  `make check`, a short note in the message of what broke. Do not patch the kit; work around in our
  code and link the upstream issue in a one-line comment. The one exception is `vendor/gpui-pre`.

## Tests

- Core: unit tests next to the code, temp repos through `git::testutil::Sandbox`, no network
  except the local fakes.
- Kernel: unit tests next to the code, in GPUI's test context without a window, on GPUI's clock.
- Native UI: `crates/app/tests/person/<area>.rs`, by the rules of docs/TESTING.md: real git, the fakes, found by the
  words on the screen and pressed with the mouse, here, in another workspace and on another machine. A new behavior
  gets a test unless it would be expensive; say so in the commit. A test of a mended fault is seen red without the mend.
- The tests of the binary `all` (`crates/app/tests/<vertical>.rs`) are the old ones: none is added, and each goes when a
  new one does the same.
- docs/ABILITIES.md names the test of each thing a person can do. A change that alters what an
  ability's test asserts needs the owner's word, and a new ability brings its line.
- Tests and agents never touch the real config directory: `Sandbox` has a temp one and `make smoke`
  sets a temp `DETACHED_CONFIG_DIR`; run the app yourself only that way, never through `make app`.
- No sleeps for timing; wait on state with the fixtures' `settle`/`wait_until`.
- Tests run on macOS, Linux and Windows: the screens (`make check-screens`) on our own computers, the rest in CI too. A test that can only work on Unix is `#[cfg(unix)]` and
  listed in docs/TECHDEBT.md.
- Windows fix loop: a push to `win/<name>` runs win.yml, `make check` and `make smoke` on Windows; a
  `WIN_TESTS` file narrows it (format in win.yml) and goes before merge.
- Screenshots, macOS: `SHOTS=<dir> [PAGES=main,chat,skills] [THEME=<name>] [MODE=light|dark] cargo
  test -p detached-app --test drive` draws a diff, a chat and each Settings page (or the listed ids)
  to `<dir>/<id>.png` for a look by eye.

## Parallel work (verticals)

- One vertical per worktree and branch (`native/v1-repos`, ...); `make warm` first. Touch only
  your directory, your test file, and the append-only registration points (`actions.rs`,
  `keymap.rs`, your feature's `register(cx)` with its pages, tools, document kinds and Settings pages, its
  line in `lib.rs`'s `register`, `crates/kit/` additions). A vertical's `api.rs` is a contract: its owner fills in the
  bodies; others only add to it, as below. Need a change elsewhere? Ask the foundation owner, or make it a
  separate commit with a reason.
- Contracts ([decision](docs/decisions/2026-12-07-vertical-contracts.md)): changing an existing
  signature takes the owner's agreement; adding a missing piece is your own small commit on main
  (stub in the provider's `api.rs` or the kernel).
- Before merge: rebase on main, `make check` and `make check-screens` green, a revmux round (claude-only profile, opus high)
  without blocking findings, the owner's check on macOS.

## Docs

- Layout: [repo layout](docs/decisions/2026-12-07-repo-layout.md). The root keeps README,
  CLAUDE.md and LICENSE only; README describes what a user installs today.
- Plans in docs/plans/ keep a dated status line; update it when a step closes. A finished plan is
  deleted: its decisions go to docs/decisions/, what is left to docs/BACKLOG.md.
- docs/KEYMAP.md, docs/THEMES.md and docs/LOOK.md are contracts; docs/BACKLOG.md takes features, docs/TECHDEBT.md
  bugs and shortcuts found along the way.
- docs/decisions/ holds one file per owner decision, `YYYY-MM-DD-<topic>.md`: what was decided,
  why, what was rejected. Write one when the owner settles a question; plans link to it.

## Git

- Commit and push only when the owner asks (vertical agents commit on their own branch when the
  owner started them for that).
- Work goes into `main` squashed: one commit per version or merge request. Its steps stay on their branch.
- Messages: one summary line in the style of `git log` (what changed, comma-separated parts), body
  only for the why.
- Never add Co-Authored-By or "Generated with" lines for Claude or Anthropic.
