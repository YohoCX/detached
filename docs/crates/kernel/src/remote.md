---
checked: 2026-12-25
covers:
  - crates/kernel/src/remote.rs
  - crates/kernel/src/remote
  - crates/kernel/src/activity.rs
  - crates/core/src/update.rs
  - crates/core/src/update
  - crates/kernel/src/update.rs
  - crates/app/src/owner.rs
  - crates/app/src/owner
  - crates/core/src/owner.rs
  - crates/app/src/settings/updates.rs
  - packaging
---
# kernel::remote

## Purpose
`Remote` subscribes a client workspace to a host kernel and projects its state: repos, worksets, chats,
waiting rows, Council and Fix runs, messages, settings, processes and operations. The host
authorizes endpoints, manages paired devices, runs as a service and updates itself.

## Public API
- `Remote::connect` (over a pipe), `Remote::loopback` (in-process host), `Remote::workspace` (another
  workspace on the same host); `Remote::get(id, cx)`, `Remote::all(cx)`. Each workspace of a host has its own;
  `Remote::forget(id, cx)` drops what is mirrored from one the host no longer has.
- `Remote::scope()` is the route for calls; `state()`, `attempt()`, `retry()`, `last_seen()`,
  `last_error()` and `LinkState` expose the link, including version mismatch and refused access.
- `Remote::devices()` is the host's roster and pending knocks, each with the `invite_tag` of its code;
  `Remote::repaired()` counts the known devices that paired anew. `Remote::manage(command, cx)` sends a
  device `Command`. On the host, `devices::local` runs one even with no client.
- `remote::knock(pipe, code, name, cx)` submits an invitation; `Pairing::wait()` returns the decision.
- `wait_for_settings(revision, cx)` waits, at most 12 s, until subscribers acknowledged a settings revision.
- `Scope::remote_info`, `check_network`, `enroll_relay` are served by `serve_info`,
  `serve_network_check`, `serve_relay_enroll`; `SettingsEdit::RemoteRelays` saves `remote_relays`.
- `Scope::check_host_update` returns a `HostUpdateTarget`; its `confirm` asks for that update or a restart.
- `Activity::host_ops(scope)` and `Activity::cancel_host_op(scope, boot, id, cx)` for host operations.
- `owner::service::set_start_at_login` (Linux) and `owner::launchd::set_start_at_login` (macOS); blocking.

## Flow
1. The client subscribes by workspace ID. The host checks the transport's endpoint against its
   device file, sends `Version::current()`, then a snapshot; the ticket binds host boot,
   subscription, workspace and endpoint.
2. The client checks the protocol (`Version::compatible`; a different build still links, and on a
   protocol mismatch `LinkState::Incompatible` shows both builds), applies the snapshot (reusing
   repo, chat, session and Council entities by identity), then enables calls. Client sessions are passive mirrors.
   `Version::level` names what a build knows within one protocol: a call above the host's level is refused here in
   words, and a client of level 0 gets what older builds read.
3. The host batches changes per frame, sends only the parts that changed and waits for each state frame's ack.
   A reader that falls behind gets all that changed in one update after it acks. Resource invalidations ride the same feed.
4. The client ignores older boot, subscription and sequence IDs; a sequence gap ends the
   subscription and the next connection starts with a full snapshot.
5. An idle host sends a heartbeat every 3 s. After 12 s of silence the client closes calls and
   reconnects; at 30 s it reports the host down and keeps retrying. Revoked and deleted-workspace
   links (`Access::Revoked`, `Access::Gone`) stop redialing until retried.
6. Each client sends its held repo and file watch set and replays it after reconnecting; the host
   watches the union. Held resources refresh after a fresh connection.
7. Accepted writes complete on the host even if the link drops; a lost ack is an unknown outcome.
8. Pairing: the host issues a five-minute single-use invitation with dial addresses and relay
   grants. A known endpoint's knock re-pairs at once; a new or revoked one waits for a paired client
   or the local host to approve that exact knock.
9. Device changes replace `remote-devices.json` atomically, then publish the roster and recent pair
   and revoke events. Revocation or remote off cuts subscriptions, queries and PTY attachments.
10. On Unix, `detached-cli devices | revoke <device> | remote on | pair` talk to the running host over the
    owner socket, which checks the peer's UID against the host's.
11. `detached --host-service` claims the data directory before boot. Linux: the .deb installs
    `detached.service` as a user unit; Start at login enables it with linger; exit 73 (owner in use)
    is not restarted. macOS: `detached-cli host start|stop|status` and a per-user launch agent.
12. A graphical launch hands its display env to the owner, which opens a window; closing the last
    window detaches the display while the kernel keeps running.
13. Updates: the host checks the confirmed version against the signed `latest.json`.
    `detached-cli host-update` (via sudo) rechecks the feed, signature, package and installed version,
    installs with dpkg from a private temp dir, then restarts the user service.
14. The macOS desktop updater verifies the candidate against the installed app’s designated
    requirement. A journal records both bundle identities before the atomic swap. The candidate
    draws a frame with isolated settings before relaunch. Startup restores a swap that failed or
    was interrupted before the journal recorded success.

## Gotchas
- The relay switch waits for `wait_for_settings`, so connected clients learn the new relays first;
  see [remote transport](../../remote/src.md).
- Snapshots and updates are paged up to 128 MiB of encoded JSON per message.
- Host op IDs belong to a workspace and a boot; cancel sends the scope and boot captured from the row.
- Captured scopes keep their cache after `Remote` is released.
- Remote access defaults to off. Roster, revoked keys and the flag survive restarts; invitations and
  knocks do not. Remote off cancels invitations; revoking a device cancels the ones it issued.
- Authorization stays on the host even when a relay keeps opening pipes for a revoked endpoint.
- Revocation clears the client's mirrors and forgets the host from its saved list.
- TTY recovery finds the socket through `DETACHED_CONFIG_DIR` and `DETACHED_DATA_DIR`; `q` and
  `env run` still need a registered terminal tab.
- The service and launchers must agree on a custom data directory. Disabling boot startup leaves
  linger on.
- The sudoers rule is opt-in: copy `/usr/share/doc/detached/detached-update.sudoers.example` with
  `visudo -f /etc/sudoers.d/detached-update` and set `HOST_USER`. The command reads only a version.
- Cancel stops an update before dpkg starts; after that dpkg runs to the end. A failed install
  leaves the service running.
- The Linux service polls Secret Service every 30 s without asking for an unlock; a locked keyring
  shows in status and Activity.

## Tests
- `crates/kernel/src/remote.rs`: stale frames and gaps, silence and down, protocol mismatch, a
  different build linking, pairing and revocation, expired knocks, a slow reader, retry, relay acknowledgement.
- `crates/kernel/src/remote/devices.rs`: save retries, invitation-scoped refusals, re-pairing.
- `crates/kernel/src/update.rs` (versions, cancel, failures, restart); `crates/core/src/update/deb.rs`.
- The swap and journal tests in `crates/core/src/update/mac.rs` use actual directory exchange on
  Linux and macOS. Signed bundles, LaunchServices and login Keychain access across releases need
  a native macOS run.
- `crates/core/src/owner.rs` (UID check, tab scoping); `crates/app/src/owner.rs`, `owner/service.rs`,
  `owner/launchd.rs` (handoff, competing owners, keyring status, the login plist).
- `crates/app/tests/`: `cli.rs` (pairing at a PTY, TTY recovery), `remote_pair.rs`, `remote_states.rs`,
  `person/pairing.rs`, `person/machines.rs`, `person/places.rs`.
- Run: `cargo test -p detached-kernel remote` and `cargo test --workspace --test person -- machines:: pairing::`.
