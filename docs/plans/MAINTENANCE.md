# Maintenance plan: tests, builds, packages

**Status (2026-12-07): 1-7 done; 8 and later open.** Items marked *tonight* are low risk,
mechanical and checked by `make check`; the rest wait for the owner. Also done: the Docs index
reads plans from `docs/plans/`, and the zsh env tests skip without `/bin/zsh`.

## Findings

### Tests

| Crate | Tests | Kinds | Fakes and fixtures |
| --- | --- | --- | --- |
| core | 573 `#[test]`, 6 ignored | unit next to code, real git | `git::testutil::Sandbox`, `testutil::api` (fake Messages API), `testutil::claude`, `fake_claude`, `fake_codex`, `update::testutil`, `adapters::testutil`, forge-fake |
| kernel | 314 `#[gpui::test]` + 29 `#[test]` in src, 2 in `tests/`; 26 ignored | GPUI test context, real git; `tests::real` on the real `claude` | Sandbox, `fake_acp`, fake CLI, forge-fake |
| app | 628 `#[gpui_kit::test]` in 37 files under `tests/`, 167 in src; `shots` and `drive` with `harness = false` | headless UI, real git | `tests/common/mod.rs` (660 lines), forge-fake |
| acp | 44 | unit | `fake_acp` |
| forge-fake | 45 | unit | itself |
| remote | 5 `#[test]` + 7 `#[tokio::test]` | unit, a two-NAT test | iroh test relay |
| server | 3 | unit | none |

About 1,816 tests. Ignored ones: `make codex-live` (core `codex/tests/live.rs`, 4), `make agent-test`
(kernel `session/tests/real.rs` 16, `council/tests/real.rs` 10), a benchmark (`git/log.rs:587`)
and a sub-run (`adapters.rs:1437`).

- Wall-clock upper bounds not scaled by `testutil::scaled` (`core/src/testutil.rs:213`), the kind
  the flake fixes of 2026-11-17/18 moved to scaled waits or `#[ignore]`:
  `core/src/search/quick.rs:174` (`fifty_thousand_files_rank_in_under_100_ms`, < 100 ms in a debug
  build), `core/src/env.rs:218` (< 4 s), `core/src/git/checkout.rs:464` (< 7 s),
  `core/src/git/runner.rs:359` (< 8 s), `core/src/council/run.rs:1041` (< 5 s),
  `kernel/src/blocking.rs:213`, `app/src/shell.rs:1612`, `app/src/owner.rs:497` (< 10 s).
- Sleeps: none used for timing in tests; the ones in test code are poll loops with a deadline
  (`core/src/plugins.rs:924`, `core/src/claude/tests.rs:364`, `core/src/testutil.rs:186`) and a
  300 ms stopper thread in `core/src/council/run.rs:1031`.
- Flakes, last 300 commits: `tests/chat.rs` was touched by 8 flake/race fixes, `tests/repos.rs` 6,
  `kernel/src/session/tests.rs` 5, `tests/search.rs` and `tests/files.rs` 4 each. Open: the Codex
  start-crash test on Linux (TECHDEBT); the remote workset and load flakes were fixed in `2f1d744e`
  and `a63b9668`.
- Duplicated helpers: `eventually` in `core/src/plugins.rs:920` and `core/src/claude/tests.rs:360`;
  kernel `wait_until` in `src/lib.rs:114`, `tests/rescan.rs:17` and `tests/status_order.rs:19`
  (integration tests cannot see `#[cfg(test)]` helpers); a raw `git` runner in
  `kernel/src/host/tests.rs:370` beside `Sandbox::git`.
- `e2e` and `testutil` stay in dev-dependencies (`app/Cargo.toml`, `kernel/Cargo.toml`); `make
  check`'s second clippy lints the product without them. No leak found.
- `keymap_md_lists_every_action_with_its_default_chord` (`app/src/keymap.rs:698`) checks code to
  doc only: a KEYMAP row for a removed action passes. Today both lists hold the same 94 ids.
- `this_repo_s_docs_keep_the_layout_and_route_the_watcher` (`core/src/docs.rs:712`) checks module
  docs (five sections, 150 lines, covered paths exist); not plans' status lines or the root's files.
- `remote/src/link/tests/nat.rs:29` unwraps a proxy connect, the panic TECHDEBT lists.
- macOS only: `drive`, `shots`, `make warm`, `make ramdisk`, `make e2e-app`. The owner's Linux box
  (Fedora, 16 cores, btrfs `/home`, tmpfs `/tmp`) has no drive or warm; its sandboxes are already
  in RAM.

### How tests run

- `Makefile:5` `TESTS`: `cargo test --no-run` then `cargo test`, `TMPDIR` on the RAM disk when
  mounted. Plain `cargo test`; nextest was rejected (decisions/2026-11-18-ci-speed.md).
  `.cargo/config.toml` sets `RUST_TEST_THREADS=5`, CI overrides it with the core count.
- `check.yml` runs only by hand (`workflow_dispatch`), macOS and Ubuntu 22.04, 60 min. Nothing runs
  `make check` on a push, so main can go red unseen; `release.yml` runs no tests and does not check
  that a tag is on main (`adapters.yml` does).
- `agent.yml` runs on pushes touching listed paths, macOS + Ubuntu 22.04/24.04, 90 min; its paths
  miss `rust-toolchain.toml` and `Cargo.toml`. `agent-vet.yml` runs daily.
- `adapters.yml` jobs have no `timeout-minutes` (default 6 h).
- Release-path breakage shows up only at tag time: four fixes on 2026-12-02 (`7be49262`,
  `cf3f4419`, `0be28a7e`, `7a72e7e4`: OOM on LTO links, AppRun mode, macOS targets).

### Builds

- Toolchain pinned `1.100.0` (`rust-toolchain.toml`); `rust-version = "1.90"` (`Cargo.toml:8`)
  with `resolver = "3"`, so `cargo update` prefers deps that build on 1.90.
- Profiles (`Cargo.toml`): dev line tables, deps at opt-level 3 without debuginfo; release thin LTO,
  one codegen unit, stripped, packed line tables; `app` incremental without LTO. Sound.
- gpui-kit `=0.9.0` and gpui-pre `=0.3.11` pinned exactly; one copy of each in `Cargo.lock`.
- 1,105 packages in `Cargo.lock`, 105 names in more than one version, mostly windows-* and
  hashbrown from upstream. Ours: `getrandom 0.3` in kernel and remote beside iroh's 0.4 (gpui-pre
  also needs 0.3, so no gain).
- No unused direct dependency found by name. `tempfile` is in kernel's dependencies and again in
  its dev-dependencies (`kernel/Cargo.toml:19,26`).
- `detached-remote` depends on the whole `detached-server` package (`remote/Cargo.toml:11`) for
  its 169-line `lib.rs`; the app therefore compiles clap, hyper, socket2 and tokio-rustls-acme.
- Three HTTP clients: ureq (core, app), reqwest (remote, server, iroh), gpui-pre-reqwest (kit).
- `crates/app/build.rs` downloads libghostty-vt (SHA-256 pinned) or builds it with Zig on Linux:
  a cold build needs network.
- No `cargo deny` / `cargo audit` anywhere.

### Packages and release

- `scripts/package.sh`: macOS arm64 app + zip + dSYM, signed with "Detached Dev" or ad hoc; Linux
  deb and AppImage via cargo-packager 0.11.8; the relay deb and Docker image. Desktop builds lack
  `--locked` (`package.sh:60,61,84`); the relay has it (`:15`).
- The AppRun binary is downloaded unpinned, no checksum (`package.sh:88-89`).
- No rpm: a Fedora host has no packaged `systemd --user` service; README sends host users to the
  deb.
- `scripts/install.sh:12` tells pre-macOS-15 users to install v0.3.0 "see the README"; the README
  dropped that line in `46bce8a6`. It also accepts any valid signature, ad hoc included
  (`install.sh:26`), while `release.yml:72` checks `Authority=Detached Dev`.
- Updater: `latest-json.sh` is tested from core (`update.rs:515`); the release job verifies every
  signature against the compiled `PUBLIC_KEY`. The AppImage self-update and a desktop start of the
  Linux packages never ran (TECHDEBT).
- `adapters.yml` never built an adapter (TECHDEBT).
- Untested in the release path: `package.sh` outside a tag or manual run, `install.sh`,
  `e2e-app.sh` (manual, macOS), the relay's `check.sh` (release job only).

### Already in TECHDEBT, this area

Native Linux packages never started on a desktop; adapters.yml never built; installed Linux host
never ran unattended; `drive` macOS only; two-NAT proxy panic; Codex start-crash test on Linux;
Windows code neither built nor checked.

## Proposed changes

1. **Scale the wall-clock bounds.** Done. Wrap the upper bounds listed above in
   `testutil::scaled`; make `fifty_thousand_files_rank_in_under_100_ms` an ignored benchmark like
   `git/log.rs:587`. Why: unscaled bounds fail under a loaded `make check`. Risk low. Check:
   `make check`. Owner: no.
2. **Two-NAT proxy without the panic.** Done. `nat.rs:29`: `let Ok(mut server) = … else
   { return };`, then drop the TECHDEBT row. Risk low. Check: `make check`, no panic in
   `cargo test -p detached-remote` output. Owner: no.
3. **KEYMAP test both ways.** Done. In `keymap.rs:698` also assert every backticked id in the
   table's first column is in `ACTIONS`. Risk low (both lists match today). Check: `make check`.
   Owner: no.
4. **One `eventually`.** Done. Move it into `core::testutil` (scaled), use it from
   `plugins.rs` and `claude/tests.rs`. Risk low. Check: `make check`. Owner: no.
5. **Drop kernel's duplicate `tempfile` dev-dependency.** Done. `kernel/Cargo.toml:26`.
   Risk low. Check: `make check`. Owner: no.
6. **install.sh's old-Mac message.** Done (not covered by `make check`). `install.sh:12`:
   "Detached needs macOS 15." without v0.3.0, matching the README. Risk low. Check: `sh -n
   scripts/install.sh`. Owner: no, unless v0.3.0 should come back to the README.
7. **`--locked` on the desktop builds.** Done. `package.sh:60,61,84`, as the relay does. Risk low.
   Check: `gh workflow run release.yml` (build only). Owner: no.
8. **Pin AppRun's checksum.** Check its SHA-256 after the download in `package.sh:88`. Risk low.
   Check: manual release run. Owner: no.
9. **Timeouts and paths in workflows.** `timeout-minutes` on `adapters.yml`'s jobs; add
   `rust-toolchain.toml` and `Cargo.toml` to `agent.yml`'s paths. Risk low. Check: the next runs.
   Owner: no.
10. **A release gate.** `release.sh` refuses a tag unless Check passed on HEAD (`gh run list
    --workflow check.yml --commit <sha> --status success`); `release.yml` checks the tag is on main
    as `adapters.yml:44` does. Why: release runs no tests, and the release path broke four times
    on one day. Risk low. Check: `make release` on a commit without a green Check refuses.
    Owner: yes.
11. **Check on a schedule.** Declined by the owner 2026-12-07: no automatic runs. A nightly `schedule` on main for `check.yml` (save-if already limits
    the cache to main). Why: today a red main is found by the next person who runs it. Risk low,
    costs runner minutes. Owner: yes (amends decisions/2026-11-18-ci-speed.md).
12. **A release dry run before tagging.** Run `release.yml` by hand on the release commit, or on
    any change to `package.sh`, `release.yml` or `crates/app/Cargo.toml`'s packager metadata.
    Risk none. Owner: yes (a habit, or a path-triggered build-only run).
13. **Split the relay's protocol types.** Deferred by the owner 2026-12-07. Move `server/src/lib.rs` into a small crate (or into
    remote) so the app stops compiling the server's binary deps. Why: build time and binary scope.
    Risk medium (crate moves, paths in docs). Check: `make check`, `make build` with the relay.
    Owner: yes.
14. **`rust-version` to the pinned toolchain.** `Cargo.toml:8` to `1.100`, or drop it. Why: with
    resolver 3 it holds deps back to 1.90 builds. Risk low. Check: `make check`. Owner: yes
    (whether a 1.90 MSRV matters).
15. **install.sh checks the identity.** `codesign -dvv … | grep 'Authority=Detached Dev'`, as the
    release job does. Why: a swapped ad hoc build passes `--verify` today. Risk low. Check:
    install on a Mac. Owner: yes.
16. **Linux dev loop.** `warm.sh` with `cp -a --reflink=auto` on Linux (btrfs clones as APFS does);
    `ramdisk` stays macOS-only, `/tmp` is tmpfs. Then `drive` on Linux's headless renderer (TECHDEBT
    row). Risk low for warm, medium for drive. Check: `make warm` in a new worktree, then a build.
    Owner: yes for drive.
17. **A Fedora host package.** Accepted 2026-12-07: an rpm next to the deb. cargo-packager has no rpm; either an rpm from `package.sh` like the
    relay's deb, or README steps for the AppImage plus `packaging/detached.service`. Risk medium.
    Owner: yes.
18. **Dependency audit.** `cargo deny check advisories bans` in Check, with a short `deny.toml`.
    Risk low, adds a tool install. Owner: yes.
19. **Kernel test helpers for integration tests.** A `testutil` feature on kernel exporting
    `wait_until`, used by `src/lib.rs` and both files in `tests/`. Risk low. Check: `make check`.
    Owner: no; after 1-5.
20. **Watch `tests/chat.rs`.** 8 flake fixes in 300 commits; a repeat failure there gets a
    TECHDEBT row the same day. Owner: no.

Safe tonight: 1, 2, 3, 4, 5, and 6 (checked by `sh -n`).
