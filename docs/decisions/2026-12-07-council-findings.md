# Council findings: reported through tools, checked by a quote and another model

2026-11-16, accepted with the Council plan, from 21 revmux rounds. Recorded 2026-12-07.

- Participants report only through typed host tools (`report_finding`, `report_verdict`, `done`
  and the modes' own); prose is ignored, and a turn that ends without `done` fails its attempt.
- A finding's quote is checked mechanically at its `file:line` in the pinned commit; one that does
  not match is marked unverified with the reason.
- The verifier is another model and sees the finding and the code, not the finder's transcript.
- Rejected, immaterial and pre-existing verdicts go to "Set aside", never deleted. Every finding
  ends fixed, dismissed with a reason, deferred or open; a dismissal follows the finding by its
  fingerprint across rounds.
- The untrusted threat model's lines each have a test, and a line that does not hold on this
  machine is shown before the run starts.
- Why: in revmux's archive verify dropped at most 5 of 111 findings, agreement came from one prompt base,
  and agents kept writing prose after reporting.

Rejected: parsing findings from prose; a verifier that reads the finder's reasoning; deleting
rejected findings.
