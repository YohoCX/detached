# Remote: everything ships in 0.8.0

2026-11-30, the owner ("в 0.8.0 входит всё"). Extends [2026-11-27-release-0.8.0](2026-11-27-release-0.8.0.md), which
put only R1 (whole chats) in the release. Plan: [PLAN-REMOTE.md](../../PLAN-REMOTE.md).

## Decided

- 0.8.0 ships the whole of [2026-11-30-remote-full-access](2026-11-30-remote-full-access.md) and
  [2026-11-30-remote-relay](2026-11-30-remote-relay.md):
  - the one layer: calls to the host, the kernel's live entities mirrored;
  - chats and missions, git, files, Council, the plan loop, processes, MRs and pipelines, Settings;
  - the host's terminal over the link;
  - pairing between equal clients, recovery on the host's TTY;
  - the relay choice and `detached-server`.
- The phone client stays out of 0.8.0.

## Rejected

- **Chats, git, files and the terminal first, Council, the loop and processes in 0.8.x**: the one layer carries them
  all, so splitting the release saves little and ships a host workspace where some pages do not work.
