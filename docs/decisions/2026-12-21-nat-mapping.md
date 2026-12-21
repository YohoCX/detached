# A host keeps its working NAT mapping for a day

Decided 2026-12-21.

- A host saves the NAT mapping that last worked (`remote_nat` block); the first prediction window
  after a restart starts from it. It expires when it fails or after 24 hours.
- Nothing turns Remote access on without the owner: fresh and migrated configs keep it off.

Left open: iroh announces only part of a prediction window (TECHDEBT; the upstream issue waits for
the owner).
