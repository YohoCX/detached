# Build, test and release hygiene

2026-12-20, settling the test, build and packaging maintenance plan (alongside
[the rpm decision](2026-12-07-rpm.md)).

- **Tests:** wall-clock bounds scale via `core::testutil::scaled`; one shared `eventually` lives in
  `crates/core/src/testutil.rs`; `detached-kernel`'s `testutil` feature exports `wait_until`
  (`crates/kernel/Cargo.toml`); the `KEYMAP.md` contract test checks both directions; the
  50,000-file ranking benchmark stays `#[ignore]`.
- **Releases and CI:** desktop builds run `--locked`; `rust-version = "1.101"` matches the pinned
  toolchain (`Cargo.toml`); `scripts/package.sh` pins AppRun's SHA-256; `scripts/install.sh`
  refuses apps not signed by Detached Dev and matches the README's Intel Mac note; `make release`
  (`scripts/release.sh`) requires a green Check on `HEAD` and `.github/workflows/release.yml`
  refuses tags off `main`; a manual `check.yml` dry run precedes tagging; `make deny` runs by hand
  over `deny.toml` rather than in CI.
- **Relay dependencies:** `detached-server` gates its HTTP/ACME server dependencies behind the
  `server` Cargo feature (`crates/server/Cargo.toml`), and `crates/remote/Cargo.toml` depends on it
  with `default-features = false` so the desktop app does not compile the relay server stack.

Why: flaky unscaled test timeouts, unpinned packaging inputs and accidental releases off unchecked
commits cost review cycles, while pulling relay server crates into the desktop slowed builds.

Rejected: running Check on a schedule (the owner wants no automatic CI runs); splitting the relay's
small protocol module into a separate crate when a Cargo feature on `detached-server` isolated the
dependencies without moving files.
