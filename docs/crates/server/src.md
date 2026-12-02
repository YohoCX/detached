---
checked: 2026-12-02
---
# crates/server/src

## Purpose

`detached-server` runs an owner-operated iroh relay on TCP 443, with QUIC address discovery on UDP 7842. The host's device authority
supplies the allowlist. The relay admits endpoint keys for forwarding encrypted traffic.
Device approval and workspace authorization stay with the host.

## Public API

- `detached-server --domain <domain>` starts the relay and automatic Let's Encrypt TLS renewal.
  `--state-directory` defaults to `/var/lib/detached-server`. `--version` reports the workspace version.
- `GET /v1/identity` returns `Identity` with the relay public key and four fingerprint words.
  `Identity::new(relay)` derives the words for a public key.
- `POST /v1/enroll` accepts a host-signed `Enroll` and returns 204 after enrollment.
  `Enroll::new(code, relay, host)` binds the proof to the relay and host keys.
- `POST /v1/allowlist` accepts a host-signed `AllowlistRequest`. `Status` returns the stored
  `Snapshot` or JSON `null`. `Sync` returns 204 after committing the snapshot.
- `POST /v1/admissions` accepts a joining-device-signed `Signed` containing a host-signed
  `Grant`. It returns 204 after reserving one relay connection for the joining key.
- `GET /relay` upgrades to iroh's WebSocket relay protocol. `GET /ping` and `GET /healthz` return 200.
- `Signed::sign(key, relay, domain, body)` and `Signed::verify(relay, domain)` use the
  route's `*_DOMAIN` constant. Clients can reuse the types and `*_PATH` constants in `detached_server`.
- `enrollment_code(domain, code)` and `parse_enrollment_code(code)` format and read
  `dtch-srv-1:<domain>:<64 hex digits>`.

## Flow

1. Point the domain's DNS at the relay and allow inbound TCP 443, including for ACME's TLS-ALPN
   challenge, and UDP 7842. Run the command with permission to bind 443 and a private writable state directory
   (mode 0700). The first start creates the relay state and prints the one-time code and fingerprint.
   The directory also holds the certificate cache and is locked to one running relay.
2. Fetch the identity over HTTPS and compare the fingerprint with the console before enrolling.
   Send `Enroll::new` signed by the host's iroh endpoint key with `ENROLL_DOMAIN`. The code itself
   stays local. Enrollment consumes it atomically. The enrolled host can safely retry the request.
3. Send `Snapshot { revision, enabled, devices }` from the host's RM24 device roster using
   `ALLOWLIST_DOMAIN`. The relay takes a full snapshot, so the latest revision can replace one
   that missed intermediate updates. An identical revision and snapshot can be retried.
4. Include a `Grant` alongside the host's device invitation for each own relay. Sign with
   `GRANT_DOMAIN`, a fresh random 32-byte nonce, the current roster revision and the host
   invitation's expiry as Unix seconds. The joining device signs that grant with `ADMISSION_DOMAIN`
   and posts it before dialing.
5. The first successful reservation binds the grant to the joining key. An identical retry works
   until iroh authenticates that key and consumes the reservation. The temporary connection ends
   at expiry unless a synced host approval has put the key on the allowlist.
6. A newer snapshot that removes a paired key disconnects its active and duplicate relay sockets.
   Disabling remote access also closes temporary connections and cancels prior reservations.

Release assets include `Detached-server-<version>-linux-amd64.deb` and
`Detached-server-<version>-docker.tar.gz` with minisign signatures. On Ubuntu 22.04,
`scripts/package.sh relay` builds both from the same binary into `target/relay-package`.
The desktop updater continues to read the desktop entries in `latest.json`.

Set `version` to the release version in your shell. Install the .deb and start the relay for
your DNS name.

```sh
sudo apt install "./Detached-server-$version-linux-amd64.deb"
sudo systemctl enable --now detached-server@relay.example.com.service
sudo journalctl -u detached-server@relay.example.com.service
```

For Docker, load the image with `docker load -i "Detached-server-$version-docker.tar.gz"` and
keep its state in a named volume.

```sh
docker run -d --name detached-server --restart unless-stopped \
  --sysctl net.ipv4.ip_unprivileged_port_start=443 -p 443:443/tcp -p 7842:7842/udp \
  -v detached-server:/var/lib/detached-server "detached-server:$version" --domain relay.example.com
```

Read the enrollment code and fingerprint from the service journal or `docker logs detached-server`.

## Gotchas

- UDP 7842 only reports each client's public UDP mapping, which port prediction starts from.
  It carries no traffic and admits no one; with it blocked the relay still works, without prediction.

- Use the full relay public key for message binding. The four words support visual comparison.
  A signed message contains a JSON string called `payload` with `relay`, `endpoint` and `body`.
  The signature covers the domain bytes followed by the exact UTF-8 payload bytes.
- The relay starts closed and stays closed until the enrolled host sends an enabled snapshot.
  The host key is implicit in an enabled roster. Keep the latest complete snapshot to retry after
  a dropped reply. A stale revision or different content at the same revision returns 409.
- Relay grants last up to five minutes. A grant ahead of the relay's synced revision returns 409.
  For a used grant or an admission attempt for another key, 409 means the grant cannot be reused.
  Expired grants return 410. Admissions are limited to 16 requests per source IP and 256 overall
  per minute. Rate or reservation capacity limits return 429.
- Keep the relay state directory across restarts. Atomic replacement saves the revision and
  reservation consumption before acknowledgement. A crash after consumption may require a new
  invite if the joining device never connected successfully.
- Enable a single domain instance per Debian relay install. The unit uses a dynamic service user
  with access to TCP 443 and the private state directory. On upgrade, dpkg restarts the running unit.
- The host must still check the RM24 invitation and approve the joining endpoint. A temporary
  connection grants relay bandwidth while the approval is pending.

## Tests

The tests in `crates/server/src/main.rs` use a loopback TLS listener and the pinned iroh client
for closed default, enrollment, signed sync, rate limits, one-use admission, promotion after
host approval and active revocation. The `allowlist.rs` tests cover an interrupted atomic save,
lost acknowledgement and retry across restart, admission expiry and durable consumption.
The fixtures use a self-signed certificate. Real certificate issuance requires a reachable domain.
The [release workflow](../../../.github/workflows/release.yml) runs `crates/server/packaging/check.sh`
on a disposable Linux runner. It checks both Debian package versions, the host's unit and
sudoers template, and the Docker tag and binary version. It starts the installed relay unit and
the loaded image, then verifies their HTTPS identity endpoint with a locally trusted certificate.
