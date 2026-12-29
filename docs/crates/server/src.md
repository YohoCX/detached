---
checked: 2026-12-07
covers:
  - crates/server/src
  - crates/server/packaging
  - crates/server/Dockerfile
---
# crates/server/src

## Purpose

`detached-server` is an owner-operated iroh relay on TCP 443 with QUIC address discovery on UDP
7842. It forwards encrypted traffic only for endpoint keys on the allowlist its enrolled host
syncs; device approval and workspace authorization stay with the host
([decision](../../decisions/2026-11-30-remote-relay.md)).

## Public API

- `detached-server --domain <domain> [--state-directory <dir>]` (default `/var/lib/detached-server`)
  starts the relay with Let's Encrypt TLS-ALPN certificates; `--version` prints the version.
- `GET /v1/identity` returns `Identity` (relay key and four fingerprint words, `Identity::new`).
- `POST /v1/enroll`: a host-signed `Enroll` (`Enroll::new(code, relay, host)`); 204.
- `POST /v1/allowlist`: a host-signed `AllowlistRequest` — `Status` returns the stored `Snapshot`
  or `null`, `Sync` commits a `Snapshot { revision, enabled, devices }` and returns 204.
- `POST /v1/admissions`: a joiner-signed `Signed` wrapping a host-signed `Grant`; 204 reserves one
  relay connection for the joining key.
- `GET /relay` (iroh WebSocket relay), `GET /ping` and `GET /healthz` (200).
- `Signed::sign(key, relay, domain, body)` / `verify(relay, domain)` with the route's `*_DOMAIN`;
  clients reuse the types and `*_PATH` constants from the `detached_server` lib.
- `enrollment_code` / `parse_enrollment_code` handle `dtch-srv-1:<domain>:<64 hex digits>`.

## Flow

1. Point DNS at the relay, open TCP 443 (also used by the ACME challenge) and UDP 7842 (both bind
   `::` dual-stack and fall back to `0.0.0.0` when the kernel has no IPv6). The first start creates
   a private (0700) state directory and locks it to one relay; each start prints the fingerprint and,
   until a host enrolls, the one-time enrollment code.
2. The host fetches the identity over HTTPS, the owner compares the fingerprint with the console,
   and the host posts `Enroll` signed with its endpoint key and `ENROLL_DOMAIN`. The code never
   leaves the host; enrollment consumes it atomically and the same host may retry.
3. The host syncs full roster snapshots (`ALLOWLIST_DOMAIN`), so the latest revision replaces any
   missed ones; an identical revision and snapshot may be retried.
4. Each invitation carries a `Grant` per own relay: `GRANT_DOMAIN`, a random 32-byte nonce, the
   roster revision and the invitation expiry (Unix seconds). The joiner signs it with
   `ADMISSION_DOMAIN` and posts it before dialing.
5. The first reservation binds the grant to the joining key; an identical retry works until iroh
   authenticates that key. The temporary connection ends at expiry unless a synced approval has
   added the key.
6. A newer snapshot that drops a key disconnects its sockets (checked every 100 ms); disabling
   access also closes temporary connections and cancels reservations.
7. Release: `scripts/package.sh relay` builds `Detached-server-<version>-linux-amd64.deb` and
   `Detached-server-<version>-docker.tar.gz` into `target/relay-package`; CI signs them with minisign.
8. Debian: install the .deb, then `systemctl enable --now detached-server@<domain>.service`; the
   code is in its journal. Docker: `docker load`, then run with `-p 443:443/tcp -p 7842:7842/udp`, a
   named volume on `/var/lib/detached-server`, `--domain <domain>`, and read `docker logs`.

## Gotchas

- UDP 7842 only reports clients' public UDP mapping for port prediction; blocked, the relay works
  without prediction.
- A signed message is a JSON string `payload` (`relay`, `endpoint`, `body`); the signature covers
  the domain bytes then the exact payload bytes. Bind to the full relay key; the words are visual.
- The relay starts closed until the enrolled host syncs an enabled snapshot; the host key is
  implicitly allowed. A stale revision, or different content at the same revision, returns 409.
- Grants last at most five minutes (`INVITE_SECONDS`). A grant ahead of the synced revision, reused
  or for another key returns 409; expired 410; over 16 admissions per IP (IPv6 by `/64`) before body
  parsing, over 256 verified admissions total per minute, or no reservation capacity, 429.
- Keep the state directory: revision and reservation use are saved atomically before the reply. A
  crash after consumption may need a new invite if the joiner never connected.
- One domain instance per Debian install; the unit uses `DynamicUser` with only
  `CAP_NET_BIND_SERVICE`, and dpkg restarts it on upgrade. The Docker image needs
  `--sysctl net.ipv4.ip_unprivileged_port_start=443`.
- A temporary connection only grants relay bandwidth while the host's approval is pending.

## Tests

- `crates/server/src/tests.rs`: `https_enrollment_and_admission_keep_the_relay_closed_and_revoke_a_live_socket`,
  `ipv6_absence_falls_back_to_ipv4_for_both_listeners`,
  `unauthenticated_admissions_do_not_exhaust_global_quota_and_ipv6_buckets_by_64`.
- `crates/server/src/allowlist.rs`: `interrupted_sync_keeps_the_last_revision_and_retry_survives_restart`,
  `admissions_expire_and_consumption_survives_restart`,
  `pending_enrollment_code_is_returned_on_reopen_until_enrolled`.
- `crates/server/packaging/check.sh` runs in `.github/workflows/release.yml` on Linux: package
  versions, the unit, the Docker tag, and both installs answering `/v1/identity` over HTTPS.
- Run: `cargo test -p detached-server`, or `make check`.
