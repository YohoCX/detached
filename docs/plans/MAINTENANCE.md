# Maintenance plan: tests, builds, packages

**Status (2026-12-07): all done but 13 (deferred), 16 and 20 (open); 11 declined.**

## Done

1. Wall-clock bounds in tests scaled by `testutil::scaled`; the 50,000-file ranking is an ignored
   benchmark.
2. The two-NAT test returns instead of panicking on a failed proxy connect.
3. The KEYMAP test checks both ways.
4. One `eventually`, in `core::testutil`.
5. Kernel's duplicate `tempfile` dev-dependency dropped.
6. install.sh's old-Mac message matches the README.
7. `--locked` on the desktop builds.
8. AppRun's SHA-256 pinned in `package.sh`.
9. `timeout-minutes` on `adapters.yml`'s jobs; `agent.yml` watches `Cargo.toml` and
   `rust-toolchain.toml`.
10. Release gate: `make release` needs a green Check on HEAD; `release.yml` refuses a tag off main.
12. A release dry run before tagging: a habit, in CLAUDE.md's `make release` line.
14. `rust-version` is the pinned toolchain's, 1.100.
15. install.sh refuses an app not signed by Detached Dev.
17. An rpm beside the deb (`package.sh`).
18. `make deny`, by hand, over `deny.toml`; its advisories are TECHDEBT rows.
19. Kernel's `testutil` feature exports `wait_until` to its integration tests.

Declined: 11, Check on a schedule (the owner wants no automatic runs).

## Open

13. **Split the relay's protocol types.** Deferred by the owner 2026-12-07. `detached-remote`
    depends on the whole `detached-server` package (`remote/Cargo.toml:11`) for its 169-line
    `lib.rs`, so the app compiles clap, hyper, socket2 and tokio-rustls-acme. Move it into a small
    crate (or into remote). Risk medium (crate moves, paths in docs). Check: `make check`,
    `make build` with the relay.
16. **Linux dev loop.** `warm.sh` with `cp -a --reflink=auto` on Linux (btrfs clones as APFS does);
    `ramdisk` stays macOS-only, `/tmp` is tmpfs. Then `drive` on Linux's headless renderer (TECHDEBT
    row). Risk low for warm, medium for drive. Check: `make warm` in a new worktree, then a build.
    Owner: yes for drive.
20. **Watch `tests/chat.rs`.** 8 flake fixes in 300 commits; a repeat failure there gets a
    TECHDEBT row the same day.
