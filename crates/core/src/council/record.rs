//! A live run's record: `events.jsonl`, append-only, and the state replaying it derives.

mod apply;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::graphs::{Lineage, Outcome, Stages};
use super::mode::{Seat, Stage, family};
use super::track::Prior;
use super::{Finding, Participant as Row, Run};
use crate::error::Result;
use crate::host::{self, Judged};
use crate::run_record::TurnRecord;

pub const SCHEMA: u32 = 1;

/// What a run reviews: a branch against its base, at two SHAs; an MR, an issue, a document or a
/// question read in the tree at `head_sha`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Subject {
    /// The owner's repo.
    pub repo: String,
    /// A local branch, or a remote one as `<remote>/<branch>`; an MR's source branch.
    pub branch: String,
    pub remote: bool,
    pub base: String,
    pub base_sha: String,
    pub head_sha: String,
    #[serde(default)]
    pub of: Of,
}

/// What the subject is beyond its tree.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Of {
    #[default]
    Branch,
    /// Its head is fetched into `refs/detached/subjects/<run>` for the run.
    Mr {
        number: u64,
        title: String,
        author: String,
        url: String,
        remote: String,
        head_ref: String,
        fork: bool,
    },
    Issue {
        number: u64,
        title: String,
        author: String,
        url: String,
    },
    /// A file of the tree.
    Document { path: String },
    /// The owner's question, for a dialectic or a brainstorm.
    Question { text: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Started {
    pub subject: Subject,
    pub mode: String,
    pub trusted: bool,
    pub seats: Vec<Seat>,
    /// Each prompt's hash, by participant.
    pub prompts: BTreeMap<String, String>,
    pub cli: Option<String>,
    pub schema: u32,
    /// Threat-model lines that do not hold for this run, and other limits, as the header shows them.
    #[serde(default)]
    pub limits: Vec<String>,
    /// The task's earlier findings still tracked, mapped to this head.
    #[serde(default)]
    pub priors: Vec<Prior>,
    /// The owner ran a trusted subject untrusted this once.
    #[serde(default)]
    pub untrusted: bool,
    #[serde(default)]
    pub budget: Option<u64>,
    /// Codex verified first.
    #[serde(default)]
    pub codex: bool,
    #[serde(default)]
    pub ask: Option<super::run::Ask>,
    /// An older record's run was deep.
    #[serde(default)]
    pub depth: super::mode::Depth,
    #[serde(default)]
    pub lenses: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// What was chosen; `seats` and the participants say who took part.
    #[serde(default, skip_serializing_if = "super::seats::Choice::is_empty")]
    pub who: super::seats::Choice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Open,
    Dismissed,
    Deferred,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    Ship,
    Block,
    /// Not every participant reported, or verify failed.
    Incomplete,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "end", rename_all = "snake_case")]
pub enum End {
    Done {
        gate: Option<Gate>,
    },
    Cancelled,
    Failed {
        reason: String,
    },
    /// Found without an end and closed: its app went away mid-run.
    Interrupted,
}

/// How a run came out, as a person reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Done,
    Ship,
    Block,
    /// Some did not report.
    Incomplete,
    /// It stopped, or no reviewer reported.
    Failed,
    Cancelled,
    Interrupted,
}

impl Ending {
    pub fn word(self) -> &'static str {
        match self {
            Self::Done => "Done",
            Self::Ship => "Ship",
            Self::Block => "Do not ship",
            Self::Incomplete => "Incomplete",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::Interrupted => "Interrupted",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    RunStarted(Box<Started>),
    Stage {
        stage: Stage,
    },
    ParticipantStarted {
        participant: String,
        role: String,
        lenses: Vec<String>,
        stage: Stage,
        model: String,
        #[serde(default)]
        effort: String,
        /// The model the agent reports, when it differs from the one asked for.
        actual: Option<String>,
        attempt: u32,
        session: Option<String>,
    },
    Activity {
        participant: String,
        text: String,
    },
    ToolCall {
        participant: String,
        title: String,
    },
    Usage {
        participant: String,
        tokens: u64,
        cost: Option<f64>,
    },
    TurnFinished {
        participant: String,
        attempt: u32,
        record: TurnRecord,
    },
    Finding {
        participant: String,
        id: String,
        finding: host::Finding,
        /// Why the quote check failed.
        unverified: Option<String>,
    },
    Group {
        participant: String,
        ids: Vec<String>,
    },
    Outcome {
        participant: String,
        outcome: host::Outcome,
    },
    Synthesis {
        participant: String,
        synthesis: host::Synthesis,
    },
    Idea {
        participant: String,
        id: String,
        idea: host::Idea,
    },
    Rank {
        participant: String,
        rank: host::Rank,
    },
    Fact(super::debate::Fact),
    Verdict {
        participant: String,
        model: String,
        verdict: host::Verdict,
        /// The earlier findings the verifier saw beside it, as `<run>/<id>`, `e1` first.
        #[serde(default)]
        earlier: Vec<String>,
    },
    /// The participant called `done`.
    Reported {
        participant: String,
        nothing_found: bool,
        note: Option<String>,
    },
    Attempt {
        participant: String,
        attempt: u32,
        cause: String,
    },
    Degraded {
        participant: String,
        cause: String,
    },
    Paused {
        reason: String,
    },
    Resumed,
    /// A stage's verdicts dropped, and why.
    Dropped {
        reason: String,
    },
    /// A finder's branch kept at the run's end.
    Kept {
        participant: String,
        branch: String,
        dirty: bool,
    },
    /// Merged or discarded from the run view.
    BranchDone {
        branch: String,
        merged: bool,
    },
    Disposition {
        finding: String,
        disposition: Disposition,
        reason: Option<String>,
    },
    /// A Fix of `finding`: its own branch from the subject's head `base`, checked out in the
    /// managed worktree `tree`.
    Fix {
        finding: String,
        branch: String,
        tree: String,
        base: String,
    },
    /// The Fix's re-check, a run of its own over the Fix's commits.
    Recheck {
        finding: String,
        run: String,
    },
    FixMerged {
        finding: String,
    },
    FixDiscarded {
        finding: String,
    },
    Asker {
        session: String,
    },
    RunEnded(End),
}

#[derive(Serialize, Deserialize)]
struct Line {
    at: String,
    #[serde(flatten)]
    event: Event,
}

/// Appends events to a run's `events.jsonl`.
#[derive(Clone)]
pub struct Record {
    pub dir: PathBuf,
}

impl Record {
    pub fn create(dir: &Path) -> Result<Record> {
        fs::create_dir_all(dir.join("brief"))?;
        fs::create_dir_all(dir.join("transcripts"))?;
        Ok(Record { dir: dir.into() })
    }

    /// Appends `e` at `at`, in ms.
    pub fn append(&self, at: i64, e: &Event) -> Result<()> {
        let line = Line {
            at: crate::utc::format_rfc3339_millis(at),
            event: e.clone(),
        };
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("events.jsonl"))?;
        // Begun on a line of its own, as the last one may be torn.
        f.write_all(format!("\n{}\n", serde_json::to_string(&line)?).as_bytes())?;
        Ok(())
    }
}

/// The time now in ms.
pub fn now() -> i64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    t.unwrap_or_default().as_millis() as i64
}

/// The events of `dir`'s log with their times; a torn line is skipped.
pub fn read(dir: &Path) -> Result<Vec<(i64, Event)>> {
    let log = fs::read(dir.join("events.jsonl"))?;
    let lines = log.split(|b| *b == b'\n');
    let lines = lines.filter_map(|l| serde_json::from_slice::<Line>(l).ok());
    Ok(lines
        .map(|l| (super::timestamp(&l.at).unwrap_or_default(), l.event))
        .collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Status {
    Queued,
    Running,
    Done,
    Degraded,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Participant {
    pub name: String,
    pub role: String,
    pub lenses: Vec<String>,
    pub stage: Stage,
    pub model: String,
    #[serde(default)]
    pub effort: String,
    pub actual: Option<String>,
    pub attempt: u32,
    pub status: Status,
    pub activity: String,
    pub raised: usize,
    pub tokens: u64,
    pub cost: f64,
    pub cause: String,
    pub session: Option<String>,
    /// What it said with `done`: a triage finder's case.
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub id: String,
    pub participant: String,
    pub model: String,
    pub finding: host::Finding,
    pub unverified: Option<String>,
    /// The group's first finding, when this one folded into it.
    pub folded: Option<String>,
    pub verdict: Option<(host::Verdict, String)>,
    /// The earlier findings its verifier saw beside it, `e1` first.
    pub earlier: Vec<String>,
    /// When it was reported, in ms.
    pub at: i64,
}

impl Found {
    /// The earlier finding its verifier ruled it the same issue as.
    pub fn same(&self) -> Option<&String> {
        let r = self.verdict.as_ref()?.0.same_as.as_deref()?;
        let n: usize = r.strip_prefix('e')?.parse().ok()?;
        self.earlier.get(n.checked_sub(1)?)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Idea {
    pub id: String,
    pub participant: String,
    pub idea: host::Idea,
    /// Its cluster's first idea, when this one folded into it.
    pub folded: Option<String>,
    /// A cluster's lead's rank.
    pub rank: Option<host::Rank>,
}

/// A finding's latest Fix.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fixing {
    pub branch: String,
    pub tree: String,
    pub base: String,
    pub recheck: Option<String>,
    pub merged: bool,
    pub discarded: bool,
}

/// A run as its log says it went.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct State {
    pub started: Option<Started>,
    pub at: i64,
    pub last: i64,
    pub stage: Option<Stage>,
    pub participants: Vec<Participant>,
    pub findings: Vec<Found>,
    pub paused: Option<String>,
    pub notes: Vec<String>,
    /// Finder branches kept, with whether their tree is dirty; merged or discarded ones leave.
    pub kept: Vec<(String, String, bool)>,
    pub ended: Option<End>,
    pub timeline: Vec<super::Event>,
    /// The owner's latest disposition of each finding, with its time.
    pub dispositions: BTreeMap<String, (i64, Disposition, Option<String>)>,
    pub fixes: BTreeMap<String, Fixing>,
    pub outcome: Option<host::Outcome>,
    pub synthesis: Option<host::Synthesis>,
    pub ideas: Vec<Idea>,
    #[serde(default)]
    pub facts: Vec<super::debate::Fact>,
    #[serde(default)]
    pub askers: Vec<String>,
}

impl State {
    pub fn replay(events: &[(i64, Event)]) -> State {
        let mut s = State::default();
        for (at, e) in events {
            s.apply(*at, e);
        }
        s
    }

    pub fn apply(&mut self, at: i64, e: &Event) {
        if self.at == 0 {
            self.at = at;
        }
        self.last = at;
        match e {
            Event::RunStarted(s) => self.started = Some((**s).clone()),
            Event::Stage { stage } => {
                self.stage = Some(*stage);
                self.line(at, "stage", "", String::new());
            }
            Event::Paused { reason } => self.paused = Some(reason.clone()),
            Event::Resumed => self.paused = None,
            Event::Asker { session } => {
                if !self.askers.contains(session) {
                    self.askers.push(session.clone());
                }
            }
            Event::RunEnded(end) => {
                self.ended = Some(end.clone());
                self.paused = None;
            }
            Event::ParticipantStarted { .. }
            | Event::Activity { .. }
            | Event::ToolCall { .. }
            | Event::Usage { .. }
            | Event::TurnFinished { .. }
            | Event::Reported { .. }
            | Event::Attempt { .. }
            | Event::Degraded { .. } => self.apply_participant(at, e),
            Event::Finding { .. }
            | Event::Group { .. }
            | Event::Verdict { .. }
            | Event::Dropped { .. } => self.apply_findings(at, e),
            Event::Outcome { .. }
            | Event::Synthesis { .. }
            | Event::Idea { .. }
            | Event::Rank { .. }
            | Event::Fact(_) => self.apply_outcomes(at, e),
            Event::Kept { .. }
            | Event::BranchDone { .. }
            | Event::Disposition { .. }
            | Event::Fix { .. }
            | Event::Recheck { .. }
            | Event::FixMerged { .. }
            | Event::FixDiscarded { .. } => self.apply_resolution(at, e),
        }
    }

    fn line(&mut self, at: i64, kind: &str, agent: &str, text: String) {
        let stage = self.stage.map(|s| format!("{s:?}").to_lowercase());
        self.timeline.push(super::Event {
            kind: kind.into(),
            agent: agent.into(),
            stage: stage.unwrap_or_default(),
            text,
            at: crate::utc::format_rfc3339_millis(at),
        });
    }

    fn participant(&mut self, name: &str) -> Option<&mut Participant> {
        self.participants.iter_mut().find(|p| p.name == name)
    }

    pub fn found(&self, id: &str) -> Option<&Found> {
        self.findings.iter().find(|f| f.id == id)
    }

    pub fn idea(&self, id: &str) -> Option<&Idea> {
        self.ideas.iter().find(|i| i.id == id)
    }

    /// Each cluster's lead with its other ideas, best first: by value less cost, then by value;
    /// unranked ones last.
    pub fn clusters(&self) -> Vec<(&Idea, Vec<&Idea>)> {
        let mut all: Vec<(&Idea, Vec<&Idea>)> = (self.ideas.iter())
            .filter(|i| i.folded.is_none())
            .map(|lead| {
                let of = |i: &&Idea| i.folded.as_ref() == Some(&lead.id);
                (lead, self.ideas.iter().filter(of).collect())
            })
            .collect();
        let score = |i: &Idea| {
            i.rank
                .as_ref()
                .map(|r| (r.value as i8 - r.cost as i8, r.value))
        };
        all.sort_by_key(|(lead, _)| std::cmp::Reverse(score(lead)));
        all
    }

    pub fn role_of(&self, id: &str) -> String {
        let by = self.found(id).map(|f| f.participant.as_str());
        self.participants
            .iter()
            .find(|p| Some(p.name.as_str()) == by)
            .map_or("bugs".into(), |p| p.role.clone())
    }

    /// Findings that stand: those not folded into another.
    pub fn heads(&self) -> impl Iterator<Item = &Found> {
        self.findings.iter().filter(|f| f.folded.is_none())
    }

    /// The models that raised the group `head` leads.
    pub fn sources(&self, head: &str) -> Vec<&Found> {
        let of = |f: &&Found| f.id == head || f.folded.as_deref() == Some(head);
        self.findings.iter().filter(of).collect()
    }

    pub fn cases(&self) -> Vec<(String, String)> {
        super::debate::cases(self)
    }

    pub fn rebuttals(&self) -> Vec<(String, String)> {
        super::debate::rebuttals(self)
    }

    /// "3 of 4 reported" for the stage's participants.
    pub fn reported(&self, stage: Stage) -> (usize, usize) {
        let all = self.participants.iter().filter(|p| p.stage == stage);
        let done = all.clone().filter(|p| p.status == Status::Done).count();
        (done, all.count())
    }

    pub fn tokens(&self) -> u64 {
        self.participants.iter().map(|p| p.tokens).sum()
    }

    fn failed(&self, stage: Option<Stage>) -> usize {
        let failed = |p: &&Participant| {
            p.status == Status::Degraded && stage.is_none_or(|stage| p.stage == stage)
        };
        self.participants.iter().filter(failed).count()
    }

    /// None while the run goes on.
    pub fn ending(&self) -> Option<Ending> {
        let (_, finders) = self.reported(Stage::Find);
        Some(match self.ended.as_ref()? {
            End::Cancelled => Ending::Cancelled,
            End::Failed { .. } => Ending::Failed,
            End::Interrupted => Ending::Interrupted,
            End::Done { .. } if finders > 0 && self.failed(Some(Stage::Find)) == finders => {
                Ending::Failed
            }
            End::Done { .. } if self.failed(None) > 0 => Ending::Incomplete,
            End::Done { gate } => match gate {
                None => Ending::Done,
                Some(Gate::Ship) => Ending::Ship,
                Some(Gate::Block) => Ending::Block,
                Some(Gate::Incomplete) => Ending::Incomplete,
            },
        })
    }

    pub fn gate(&self, block: &[String]) -> Gate {
        if self.failed(None) > 0 {
            return Gate::Incomplete;
        }
        let blocks = |f: &&Found| {
            let sev = serde_json::to_value(f.finding.severity).unwrap_or_default();
            block.iter().any(|b| sev == b.as_str()) && verified(f)
        };
        if self.heads().any(|f| blocks(&f)) {
            Gate::Block
        } else {
            Gate::Ship
        }
    }

    /// The run in the shape the round view draws.
    pub fn run(&self, task: &str, round: &str) -> Run {
        let started = self.started.as_ref();
        let subject = started.map(|s| &s.subject);
        let sources = |head: &Found| -> Vec<String> {
            let all = self.sources(&head.id).into_iter();
            all.map(|f| format!("{} ({})", f.participant, f.model))
                .collect()
        };
        let card = |f: &Found, sources: Vec<String>| Finding {
            id: f.id.clone(),
            file: f.finding.file.clone(),
            line: f.finding.line,
            end_line: f.finding.end_line.unwrap_or(f.finding.line),
            severity: serde_json::to_value(f.finding.severity)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_default(),
            title: f.finding.title.clone(),
            body: f.finding.body.clone(),
            said: f.said().unwrap_or_default().into(),
            fix: f.finding.fix.clone().unwrap_or_default(),
            sources,
            verdict: Some(verdict(f)),
        };
        let raw: Vec<Finding> = self
            .findings
            .iter()
            .map(|f| card(f, vec![f.participant.clone()]))
            .collect();
        let heads: Vec<&Found> = self.heads().collect();
        let merged: Vec<Finding> = heads.iter().map(|f| card(f, sources(f))).collect();
        let verified: Vec<Finding> = (heads.iter())
            .filter(|f| f.verdict.is_some())
            .map(|f| card(f, sources(f)))
            .collect();
        let aside = |f: &Finding| {
            matches!(
                f.verdict.as_deref(),
                Some("rejected" | "immaterial" | "pre_existing")
            )
        };
        let (set_aside, findings): (Vec<Finding>, Vec<Finding>) =
            merged.iter().cloned().partition(aside);
        let index = |list: &[Finding], id: &str| list.iter().position(|f| f.id == id);
        let lineage = (self.findings.iter().enumerate())
            .map(|(i, f)| {
                let head = f.folded.as_deref().unwrap_or(&f.id);
                Lineage {
                    raw: i,
                    merged: index(&merged, head),
                    verified: index(&verified, head),
                }
            })
            .collect();
        let outcomes = (merged.iter().enumerate())
            .map(|(i, f)| Outcome {
                merged: i,
                finding: f.clone(),
                verdict: f.verdict.clone().unwrap_or_default(),
            })
            .collect();
        let past = |s: Stage| {
            self.timeline
                .iter()
                .any(|e| e.kind == "stage" && e.stage == format!("{s:?}").to_lowercase())
        };
        let limits = started.iter().flat_map(|s| s.limits.clone());
        let paused = (self.paused.iter()).map(|p| crate::said::PAUSED.to_owned() + p);
        let warnings = self.notes.iter().cloned().chain(limits).chain(paused);
        let participants = (self.participants.iter())
            .map(|p| Row {
                name: p.name.clone(),
                lenses: p.lenses.clone(),
                requested_model: p.model.clone(),
                actual_model: p.actual.clone().unwrap_or_else(|| p.model.clone()),
                effort: p.effort.clone(),
                tokens: p.tokens,
                raised: p.raised,
                degraded: p.status == Status::Degraded,
                cause: p.cause.clone(),
            })
            .collect();
        Run {
            task: task.into(),
            round: round.into(),
            profile: started.map(|s| s.mode.clone()).unwrap_or_default(),
            scope: subject.map_or_else(String::new, |s| {
                format!(
                    "Branch {} against {}: git diff {}..{}",
                    s.branch, s.base, s.base_sha, s.head_sha
                )
            }),
            reviewed_range: subject.map(|s| (s.base_sha.clone(), s.head_sha.clone())),
            participants,
            findings,
            set_aside,
            duration_ms: (self.last - self.at).max(0) as u64,
            tokens: self.tokens(),
            started_at: self.at,
            stages: Stages {
                raw,
                merged,
                verified,
                lineage,
                outcomes,
                merged_available: past(Stage::Merge),
                verified_available: past(Stage::Verify),
            },
            timeline: self.timeline.clone(),
            warnings: warnings.map(Into::into).collect(),
        }
    }
}

/// A rebut participant's name is its side's after this.
pub const REBUT: &str = "rebut-";

/// A verifier confirmed it, or refined it.
pub fn verified(f: &Found) -> bool {
    f.unverified.is_none()
        && f.verdict
            .as_ref()
            .is_some_and(|(v, _)| matches!(v.verdict, Judged::Confirmed | Judged::Refined))
}

/// A finding's verdict as the cards say it.
pub fn verdict(f: &Found) -> String {
    match (&f.unverified, &f.verdict) {
        (Some(why), _) => format!("unverified: {why}"),
        (None, Some((v, _))) => serde_json::to_value(v.verdict)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default(),
        (None, None) => "unverified".into(),
    }
}

/// How many models stand behind a group: two sources on one model count once.
#[cfg(any(test, feature = "testutil"))]
pub fn corroboration(sources: &[&Found]) -> usize {
    let mut models: Vec<String> = sources.iter().map(|f| family(&f.model)).collect();
    models.sort();
    models.dedup();
    models.len()
}

/// The verifier's model for a group raised by `sources`: the first of `verifiers` on another
/// family, or the first with a note that none is.
pub fn verifier(verifiers: &[String], sources: &[&Found]) -> (String, Option<&'static str>) {
    let used: Vec<String> = sources.iter().map(|f| family(&f.model)).collect();
    let other = verifiers.iter().find(|v| !used.contains(&family(v)));
    let note = Some("cross-model verification unavailable");
    match (other, verifiers.first()) {
        (Some(v), _) => (v.clone(), None),
        (None, Some(v)) => (v.clone(), note),
        (None, None) => ("default".into(), note),
    }
}

#[cfg(test)]
mod tests;
