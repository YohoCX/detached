use super::{Event, Fixing, Found, Idea, Participant, Stage, State, Status};

pub(super) fn is_zero(n: &u64) -> bool {
    *n == 0
}

pub(super) fn is_zero_cost(c: &f64) -> bool {
    *c == 0.
}

impl Found {
    /// What the verifier wrote to its verdict.
    pub fn said(&self) -> &str {
        let verdict = self.verdict.as_ref().map(|(v, _)| v);
        (verdict.and_then(|v| v.body.as_deref()))
            .unwrap_or_default()
            .trim()
    }

    /// Its text, with what the verifier wrote.
    pub fn told(&self) -> String {
        match self.said() {
            "" => self.finding.body.clone(),
            said => format!("{}\n\nThe verifier: {said}", self.finding.body),
        }
    }

    /// The earlier finding its verifier ruled it the same issue as.
    pub fn same(&self) -> Option<&String> {
        let r = self.verdict.as_ref()?.0.same_as.as_deref()?;
        let n: usize = r.strip_prefix('e')?.parse().ok()?;
        self.earlier.get(n.checked_sub(1)?)
    }
}

impl State {
    pub fn tokens(&self) -> u64 {
        let active: u64 = self.participants.iter().map(|p| p.tokens).sum();
        active.saturating_add(self.dropped_tokens)
    }

    /// Whether this run looks for findings to mend rather than an answer, ideas or a triage.
    pub fn seeks_findings(&self) -> bool {
        let mode = self.started.as_ref().map_or("", |s| s.mode.as_str());
        !matches!(mode, "triage" | "dialectic" | "brainstorm")
            && self.outcome.is_none()
            && self.synthesis.is_none()
            && self.ideas.is_empty()
    }

    /// Whether a prior dismissal covers `f` at its severity or lower.
    pub fn dismissed_before(&self, f: &Found) -> bool {
        let (Some(same), Some(started)) = (f.same(), &self.started) else {
            return false;
        };
        let rank = super::super::track::rank;
        started.priors.iter().any(|p| {
            p.key == *same
                && p.dismissed
                    .is_some_and(|at| rank(f.finding.severity) <= rank(at))
        })
    }

    pub(super) fn apply_participant(&mut self, at: i64, e: &Event) {
        match e {
            Event::ParticipantStarted {
                participant,
                role,
                lenses,
                stage,
                model,
                effort,
                actual,
                attempt,
                session,
            } => {
                self.line(at, "agent_started", participant, lenses.join(", "));
                let p = Participant {
                    name: participant.clone(),
                    role: role.clone(),
                    lenses: lenses.clone(),
                    stage: *stage,
                    model: model.clone(),
                    effort: effort.clone(),
                    actual: actual.clone(),
                    attempt: *attempt,
                    status: Status::Running,
                    activity: String::new(),
                    raised: 0,
                    tokens: 0,
                    cost: 0.,
                    cause: String::new(),
                    session: session.clone(),
                    note: None,
                };
                match self.participant(participant) {
                    Some(was) => {
                        let (raised, tokens, cost) = (was.raised, was.tokens, was.cost);
                        *was = Participant {
                            raised,
                            tokens,
                            cost,
                            ..p
                        };
                    }
                    None => self.participants.push(p),
                }
            }
            Event::Activity { participant, text } => {
                if let Some(p) = self.participant(participant) {
                    p.activity = text.clone();
                }
            }
            Event::ToolCall { .. } => {}
            Event::Usage {
                participant,
                tokens,
                cost,
            } => {
                if let Some(p) = self.participant(participant) {
                    p.tokens += tokens;
                    p.cost += cost.unwrap_or_default();
                }
            }
            Event::TurnFinished {
                participant,
                record,
                ..
            } => {
                if let Some(p) = self.participant(participant) {
                    p.actual.clone_from(&record.metrics.model);
                    p.tokens = p.tokens.saturating_add(record.metrics.total_tokens());
                    p.cost += record.cost.unwrap_or_default();
                }
            }
            Event::Reported {
                participant, note, ..
            } => {
                self.line(
                    at,
                    "agent_done",
                    participant,
                    note.clone().unwrap_or_default(),
                );
                if let Some(p) = self.participant(participant) {
                    (p.status, p.note) = (Status::Done, note.clone());
                }
            }
            Event::Attempt {
                participant,
                attempt,
                cause,
            } => {
                self.line(at, "attempt", participant, cause.clone());
                if let Some(p) = self.participant(participant) {
                    (p.attempt, p.cause) = (*attempt, cause.clone());
                }
            }
            Event::Degraded { participant, cause } => {
                self.line(at, "agent_degraded", participant, cause.clone());
                let mut stage = None;
                if let Some(p) = self.participant(participant) {
                    (p.status, p.cause) = (Status::Degraded, cause.clone());
                    stage = Some(p.stage);
                }
                // A merge or a cluster that did not finish leaves everything standing.
                match stage {
                    Some(Stage::Merge) => self.findings.iter_mut().for_each(|f| f.folded = None),
                    Some(Stage::Cluster) => self.ideas.iter_mut().for_each(|i| i.folded = None),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub(super) fn apply_findings(&mut self, at: i64, e: &Event) {
        match e {
            Event::Finding {
                participant,
                id,
                finding,
                unverified,
            } => {
                self.line(at, "findings", participant, finding.title.clone());
                let model = self.participant(participant).map(|p| {
                    p.raised += 1;
                    p.model.clone()
                });
                self.findings.push(Found {
                    id: id.clone(),
                    participant: participant.clone(),
                    model: model.unwrap_or_default(),
                    finding: finding.clone(),
                    unverified: unverified.clone(),
                    folded: None,
                    verdict: None,
                    earlier: vec![],
                    at,
                });
            }
            Event::Group { ids, .. } => {
                let mut standing: Vec<String> = vec![];
                for id in ids {
                    let stands = self.found(id).is_some_and(|f| f.folded.is_none());
                    if stands && !standing.contains(id) {
                        standing.push(id.clone());
                    }
                }
                // A leader whose quote failed would keep a member that holds from its verifier.
                let checked = |id: &String| self.found(id).is_some_and(|f| f.unverified.is_none());
                standing.sort_by_key(|id| !checked(id));
                fold(
                    self.findings.iter_mut().map(|f| (&f.id, &mut f.folded)),
                    &standing,
                );
                let mut standing: Vec<String> = vec![];
                for id in ids {
                    let stands = self.idea(id).is_some_and(|i| i.folded.is_none());
                    if stands && !standing.contains(id) {
                        standing.push(id.clone());
                    }
                }
                fold(
                    self.ideas.iter_mut().map(|i| (&i.id, &mut i.folded)),
                    &standing,
                );
            }
            Event::Verdict {
                model,
                verdict,
                earlier,
                ..
            } => {
                if let Some(f) = self.findings.iter_mut().find(|f| f.id == verdict.finding) {
                    f.verdict = Some((verdict.clone(), model.clone()));
                    f.earlier = earlier.clone();
                }
            }
            Event::Dropped { reason } => {
                self.notes.push(reason.clone());
                for p in self
                    .participants
                    .iter()
                    .filter(|p| p.stage == Stage::Verify)
                {
                    self.dropped_tokens = self.dropped_tokens.saturating_add(p.tokens);
                    self.dropped_cost += p.cost;
                }
                self.participants.retain(|p| p.stage != Stage::Verify);
                self.findings.iter_mut().for_each(|f| f.verdict = None);
            }
            Event::Note { text } => {
                if !self.notes.iter().any(|n| n == text) {
                    self.notes.push(text.clone());
                }
            }
            _ => {}
        }
    }

    pub(super) fn apply_outcomes(&mut self, at: i64, e: &Event) {
        match e {
            Event::Outcome {
                participant,
                outcome,
            } => {
                self.line(
                    at,
                    "outcome",
                    participant,
                    format!("{:?}", outcome.recommend),
                );
                self.outcome = Some(outcome.clone());
            }
            Event::Synthesis {
                participant,
                synthesis,
            } => {
                let text = synthesis.recommendation.clone();
                self.line(at, "outcome", participant, text);
                self.synthesis = Some(synthesis.clone());
            }
            Event::Idea {
                participant,
                id,
                idea,
            } => {
                self.line(at, "findings", participant, idea.title.clone());
                if let Some(p) = self.participant(participant) {
                    p.raised += 1;
                }
                self.ideas.push(Idea {
                    id: id.clone(),
                    participant: participant.clone(),
                    idea: idea.clone(),
                    folded: None,
                    rank: None,
                });
            }
            Event::Rank { participant, rank } => {
                let text = format!("{}: value {}, cost {}", rank.idea, rank.value, rank.cost);
                self.line(at, "rank", participant, text);
                let lead = self
                    .idea(&rank.idea)
                    .map(|i| i.folded.clone().unwrap_or(i.id.clone()));
                if let Some(i) = self.ideas.iter_mut().find(|i| Some(&i.id) == lead.as_ref()) {
                    i.rank = Some(rank.clone());
                }
            }
            Event::Fact(fact) => {
                self.line(at, "fact", &fact.asked_by, fact.question.clone());
                let key = super::super::debate::normalize_question(&fact.question);
                if !self
                    .facts
                    .iter()
                    .any(|f| super::super::debate::normalize_question(&f.question) == key)
                {
                    self.facts.push(fact.clone());
                }
            }
            _ => {}
        }
    }

    pub(super) fn apply_resolution(&mut self, at: i64, e: &Event) {
        match e {
            Event::Kept {
                participant,
                branch,
                dirty,
            } => self
                .kept
                .push((participant.clone(), branch.clone(), *dirty)),
            Event::BranchDone { branch, .. } => self.kept.retain(|k| k.1 != *branch),
            Event::Disposition {
                finding,
                disposition,
                reason,
            } => {
                _ = (self.dispositions).insert(finding.clone(), (at, *disposition, reason.clone()))
            }
            Event::Fix {
                finding,
                branch,
                tree,
                base,
            } => {
                let f = Fixing {
                    branch: branch.clone(),
                    tree: tree.clone(),
                    base: base.clone(),
                    recheck: None,
                    merged: false,
                    discarded: false,
                };
                self.fixes.insert(finding.clone(), f);
            }
            Event::Recheck { finding, run } => {
                if let Some(f) = self.fixes.get_mut(finding) {
                    f.recheck = Some(run.clone());
                }
            }
            Event::FixMerged { finding } => {
                if let Some(f) = self.fixes.get_mut(finding) {
                    f.merged = true;
                }
            }
            Event::FixDiscarded { finding } => {
                if let Some(f) = self.fixes.get_mut(finding) {
                    f.discarded = true;
                }
            }
            _ => {}
        }
    }
}

/// Folds the `standing` ids after the first, with what folded into them, into the first.
fn fold<'a>(all: impl Iterator<Item = (&'a String, &'a mut Option<String>)>, standing: &[String]) {
    let Some((head, rest)) = standing.split_first() else {
        return;
    };
    for (id, folded) in all {
        if rest.contains(id) || folded.as_ref().is_some_and(|h| rest.contains(h)) {
            *folded = Some(head.clone());
        }
    }
}
