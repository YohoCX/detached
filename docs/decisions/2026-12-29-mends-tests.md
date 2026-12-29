# Tests that hold under load and isolation

2026-12-29. Tests that passed vacuously, raced wall time, mutated global env, or leaked processes are tightened so
CI catches regressions instead of hiding them or flaking.

## Isolated child tests go through one checked helper

Renaming or moving a self-re-exec test let `--exact` match zero tests and exit 0, silently disabling isolation
checks. Other tests called `unsafe remove_var` in parallel or wrote temp folders inside `crates/core`.

- Decided: tests needing their own env, umask, or working directory re-exec through `testutil::again` (deriving the
  name from `std::thread::current().name()`) or `testutil::alone` (for `#[ignore]` helpers). Both require exit 0
  and `" 1 passed;"` in stdout.
- Why: one helper catches renamed targets and child failures loudly, avoids parallel env mutation, and keeps temp
  working directories out of the source tree.
- Rejected: hardcoding paths per test (drifts on rename); locking `remove_var` (still UB in Rust 2024 beside
  concurrent env reads); per-test marker files (repeated boilerplate).
- Rule: `testutil::again` and `testutil::alone` (`crates/core/src/testutil.rs`).
- Tests: `testutil::tests::a_test_alone_fails_when_it_is_missing_or_fails`, `store::tiers::tests`, `adapters::tests`,
  `backend::tests::a_probe_uses_a_private_directory`, `env::tests`, `crates/app/tests/terminal.rs`.

To look at: under `--test-threads=1`, libtest names the thread `"main"`, so `again` fails with 0 passed (unlike
`git::runner::tests`, which falls back on `"main"`). `alone` matches libtest's `" 1 passed;"` text, and
`run_login_flow` still passes `"adapters::tests::login_flow"` as a string (now failing loudly on rename).

## Tests pin the login shell in memory, not through SHELL

Parallel app tests called `unsafe set_var("SHELL", "/bin/sh")` while sibling tests read env and spawned processes,
risking Rust 2024 UB and cross-test races.

- Decided: `os::pin_shell("/bin/sh")` stores the shell in a `OnceLock` read first by `os::login_shell()`, called in
  `common::launch` and `common::headless`.
- Why: thread-safe and process-wide without mutating env; shell-integration tests pass an explicit `CommandBuilder`
  and stay unaffected.
- Rejected: plumbing a shell override through `AppState` and every terminal call site (invasive for a test default);
  locking `set_var` (still UB beside concurrent env reads).
- Rule: `os::pin_shell` and `os::login_shell` (`crates/core/src/os.rs`), called from `crates/app/tests/common/mod.rs`.
- Tests: `os::login_shell_prefers_the_account_then_the_environment`, `crates/app/tests/terminal.rs`, `cli.rs`.

To look at: `OnceLock` pins one shell per test binary, so a test in the same binary cannot pick another shell via
`login_shell()`. `crates/core/tests/structure.rs` does not yet ban `set_var`/`remove_var` in tests.

## Waits are bounded, scaled, or driven by state and the test clock

Silent `recv_timeout` loops let checks pass vacuously on timeout; bare `while` loops hung test binaries on failure;
real-clock waits (5-20 s) and tight respawn timings flaked on slow hosts or I/O jitter.

- Decided: ACP loops use `until(&rx, ...)` (panics on timeout); fixed timeouts and bounds use `testutil::scaled`;
  bare spins use `testutil::eventually`, `cx.run_until_parked()`, or atomic/file gates (`release` file in
  `kernel::proc::tests`, atomic end flag in `council::run::tests`). `forge::http::agent` uses 3 s under `cfg!(test)`.
  Limit-reset tests schedule +600 s from `clock::now` and advance with `clock::pass`. MCP tests `backoff_delay`
  directly and checks `Instant::now() >= backoff_until` on a 1 s base. `execute_kills_command_past_timeout` raises
  its scaled timeout from 500 ms to 2 s.
- Why: virtual clocks and gates make waits deterministic and fast; `scaled` adapts real-process waits to host load on
  Unix and 3x on Windows.
- Rejected: real sleeps and bare loops; adding a timeout override API on `forge::http` when `cfg!(test)` 3 s works;
  injecting a fake clock into the MCP pool.
- Rule: `testutil::scaled`, `testutil::eventually` (`crates/core/src/testutil.rs`), `clock::pass`
  (`crates/kernel/src/clock.rs`), `forge::http::agent` (`crates/core/src/forge/http.rs`), and `until`
  (`crates/acp/src/tests.rs`).
- Tests: `acp::tests`, `forge::tests`, `git::runner::tests`, `council::run::tests`, `plugins::mcp::tests`,
  `plugins::tests`, `kernel::session::tests::resilience`, `kernel::inbox::tests`, `kernel::council::tests`,
  `kernel::proc::tests`, `kit::markdown::tests`, `app::shell::tests`.

To look at: fake HTTP servers in `forge/tests.rs`, `plugins/host/tests.rs`, and `update/testutil.rs` still leave
detached accept threads open until exit, and Unix `git::runner::tests` does not join its cancel thread.
`forge::http::agent` uses an unscaled 3 s test timeout. `execute_kills_command_past_timeout` still bets 2 s scaled
beats `sleep.pid` cold start. MCP's `Instant::now() >= until` would stay green if backoff sleep broke on a slow host
whose respawn alone exceeds 1 s.

## External test tools fail loudly instead of silently passing

Shell tests returned green when `zsh` or `bash` was absent, egress probes could pass vacuously without `curl`,
`env.rs` leaked an orphan `sleep 30`, and missing `perl` or `python3` failed with raw `NotFound` unwraps.

- Decided: fail when `CI` is set and `/bin/zsh` (`env.rs`) or `zsh`/`bash` (`terminal_shell.rs`) is missing, while
  still skipping locally; assert `curl` on `PATH` before live egress probes; end the disowned `zsh` job in `env.rs`
  when `$ZDOTDIR` disappears. Keep `perl` (with `POSIX`) and `python3` as documented prerequisites in
  `docs/TESTING.md` with clear errors from `testutil::need_perl()` and `working_python()`.
- Why: CI catches missing shells instead of going false-green; polling `$ZDOTDIR` cleans up on panic without PID
  races; `perl` covers `fork`, `setsid`, pipes, and signals already present on macOS and Linux CI.
- Rejected: a `setsid` fake binary in `crates/fakes` (extra binary for four Unix tests that also need `fork`/signals);
  recording and killing the disowned `zsh` PID in a `Drop` guard.
- Rule: `testutil::need_perl` (`crates/core/src/testutil.rs`), `env::tests::zsh` (`crates/core/src/env.rs`),
  `exercise_shell` (`crates/app/tests/terminal_shell.rs`), `working_python`
  (`crates/core/src/plugins/check/tests.rs`).
- Tests: `core::env::tests`, `app::tests::terminal_shell`, `cli`, `terminal_broker`, `core::claude::tests`,
  `core::proc::leash::tests`, `core::plugins::check::tests`, `codex::tests::live`, `kernel::council::tests::real`.

To look at: `fish` is still skipped in CI (`terminal_shell.rs`) because CI images do not install it. Minimal Linux
hosts without `perl` or `python3` still cannot run those tests. `os::process::tests` still cleans up its reparented
`sleep 30` child inline, so an earlier panic leaves it alive for 30 s.

## The abilities gate checks every named test and ignored everywhere!

`abilities()` checked only the last backticked name on each bullet of `docs/ABILITIES.md`, and `screen_tests()` kept
`#[ignore]` `everywhere!` tests while leaking `ignored = true` to the next `fn`.

- Decided: `ability_held` splits on the last `": "` and requires at least one backticked test name, with all present
  in `tests`; `screen_tests_in` tracks multi-line `everywhere!(...)`, skips ignored ones, and resets its flags.
- Why: multi-test bullets are enforced in full while backticks in prose before `": "` are not mistaken for tests.
- Rejected: checking every backtick on the line (breaks on inline code in descriptions); parsing Rust with `syn`.
- Rule: `ability_held` and `screen_tests_in` (`crates/core/tests/structure.rs`).
- Tests: `structure::abilities` and `structure::an_ability_is_held_by_all_its_tests_and_by_no_ignored_one`.

To look at: bullets without `": "` scan the whole line; `screen_tests_in` is line-based and assumes `#[ignore` starts
a line or immediately follows `everywhere!(`.

## Real platform font loading guards the terminal icon font

`ensure_nerd` sets `NerdLoaded` before `add_fonts` and discards errors, and GPUI's unit-test text system accepts any
bytes without parsing, so the unit test stays green on corrupt font data.

- Decided: keep `ensure_nerd` as a one-shot guard and check `add_fonts` on the embedded icon TTF bytes against the
  real platform text system in `crates/app/tests/drive.rs::blocks_in_a_terminal_have_no_gaps`.
- Why: only the real platform text system parses the TTF bytes and rejects bad data.
- Rejected: splitting `NerdTried`/`NerdLoaded` with a mock `PlatformTextSystem` (tests mock wiring, not the font).
- Rule: `ensure_nerd` (`crates/app/src/terminal/font.rs`) and `blocks_in_a_terminal_have_no_gaps`
  (`crates/app/tests/drive.rs`).
- Tests: `app/tests/drive.rs::blocks_in_a_terminal_have_no_gaps` and
  `terminal::font::tests::the_icons_load_with_the_first_terminal`.

To look at: `drive.rs` runs only on macOS and Linux, not Windows, and calls `add_fonts` directly on the TTF bytes
instead of going through `ensure_nerd` (which still marks `NerdLoaded` even on error).

## Small ones

- Ground contrast (`crates/kit/src/basis/ground/tests.rs`): use `colors_of` + `over_ground`/`menu` over `names()`.
- Offline errors (`crates/core/src/error.rs`): test `unread()` on `ureq::Error` values and loopback, not live DNS.
- Windows task gate (`crates/core/src/sessions/tasks/tests.rs`): use `cmd` on `cfg!(windows)` instead of `test`.
- Host-tools argv (`crates/acp/src/tests.rs`): check the adapter's exact PID, not `"1.0.0"`, while scanning all args.
- Git commit time (`crates/core/src/git/status.rs`): fix commit dates and assert exact `last.time == 1_700_000_000`.
- Markdown copy (`crates/kit/src/markdown/tests.rs`): check `md.copy` flips to `"Copied"` and back after 2 s.
