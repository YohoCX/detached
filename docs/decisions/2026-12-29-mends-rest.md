# Catalog crash safety and base64 wire bytes

2026-12-29

## Signed catalog updates keep the earlier pair until both new files land

A crash between saving a catalog's signature and saving its JSON left them mismatched on disk. On restart, signature
verification rejected the pair, leaving offline runs without a catalog or CLI blocklist and bypassing the rollback
serial check on the next fetch.

- Before replacing `catalog.json` and `catalog.json.minisig`, `save` copies the current verified pair to
  `catalog.json.prev` and `catalog.json.minisig.prev`, stages both new files in the same folder, replaces both live
  files, and removes the `.prev` pair only once both moves succeed.
- `stored_with_key` verifies the live pair first and falls back to the `.prev` pair when the live pair does not match.
- A second crash while the live pair is already mismatched leaves `.prev` untouched, because only a verified live pair
  overwrites `.prev`. Once a save finishes, `.prev` is removed so later tampering with `catalog.json` still fails.
- Both adapter and plugin catalogs go through `crates/core/src/adapters/verify.rs`: `save` and `stored_with_key`,
  watched by `interrupted_catalog_save_keeps_earlier_pair_and_rollback_check`.

Rejected: a new combined envelope file format (changes the on-disk format unnecessarily); keeping `.prev` forever after
a clean save (tampering with the live catalog could silently roll back to an older catalog and CLI blocklist).

To look at: none beyond confirming Windows file-replace retries through `store::persist_atomic` cover the `.prev`
fallback cleanly under antivirus scanners.

## Images and report chunks travel as base64 for peers that read it

Remote image reads (`FileData::Image`) and report downloads (`Reply::ReportChunk`) serialized raw `Vec<u8>` as JSON
number arrays, more than tripling payload size over the wire.

- `calls::wire::bytes` deserializes both base64 strings and legacy byte arrays, and serializes as base64 only inside
  `calls::wire::encode_for` when the peer's `Version::reads_base64` (`level >= 5`) is true.
- `Version::current().level` rises from 4 to 5 while `protocol` stays at 18, so 0.11.3 peers (`level: 1`) and earlier
  0.11.4 builds keep working both ways and default serialization stays compatible with older-wire round-trip tests.
- Held by `Version::reads_base64` in `crates/kernel/src/remote.rs`, `encode_for` and `bytes` in
  `crates/kernel/src/calls/wire/frame.rs`, and `serve_request` in `crates/kernel/src/calls/serve.rs`; watched by
  `images_and_report_chunks_use_base64_for_current_peers_and_arrays_for_older_ones` and `remote::tests::older`.

Rejected: raising `Version::protocol` (breaks 0.11.3 peers); adding a new bool field to `Version` (breaks existing
struct literals while `Version::level` already exists for additive wire capabilities); using `#[serde(untagged)]`
(buffers large legacy arrays in memory as untyped values).

To look at: `JiraAvatar.bytes` in `crates/core/src/jira/mod.rs` still crosses `Reply::JiraRead` as a JSON number array,
and if another parallel branch also bumps `Version::level` to 5, confirm whether both features share level 5 on merge.
