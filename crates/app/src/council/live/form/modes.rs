/// A mode: its id, its name and what it does.
pub(super) type ModeRow = (&'static str, &'static str, &'static str);

/// What a run can be over, and the modes each takes, the first the default.
pub(super) const SUBJECTS: [(&str, &[ModeRow]); 5] = [
    ("Branch", &[REVIEW, GATE]),
    ("MR", &[TRIAGE, REVIEW, GATE]),
    ("Issue", &[TRIAGE]),
    ("Document", &[PLAN_REVIEW]),
    ("Question", &[DIALECTIC, BRAINSTORM, SELF_CHECK]),
];
const REVIEW: ModeRow = (
    "review",
    "Review",
    "Find bugs and design issues; a second pass verifies each finding",
);
const GATE: ModeRow = (
    "gate",
    "Gate",
    "Is it OK to merge: a review that blocks on critical or major findings",
);
const TRIAGE: ModeRow = (
    "triage",
    "Triage",
    "What to do with it: the facts from the code and the case for and against",
);
const PLAN_REVIEW: ModeRow = (
    "plan-review",
    "Plan review",
    "Check the plan against the code it plans for, with the edit that fixes each problem",
);
const DIALECTIC: ModeRow = (
    "dialectic",
    "Dialectic",
    "Up to three models argue blind, rebut with evidence, then a verdict",
);
const BRAINSTORM: ModeRow = (
    "brainstorm",
    "Brainstorm",
    "Several framings propose ideas for the question, clustered and ranked",
);
const SELF_CHECK: ModeRow = (
    "self-check",
    "Self-check",
    "One model investigates the question and verifies each finding",
);
