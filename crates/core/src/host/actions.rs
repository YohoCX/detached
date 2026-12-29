use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::backend::AgentChoice;
use crate::redact::REDACTED;
use crate::run_record::Scope;
use crate::sessions::tasks::Edit;
use crate::sessions::tasks::StepReport;

/// A tool call: a read's query, or an action.
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    Read(String),
    Act(Act),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", content = "args", rename_all = "snake_case")]
pub enum Act {
    ReportFinding(Finding),
    ReportVerdict(Verdict),
    ReportGroup(Group),
    ReportOutcome(Outcome),
    ReportSynthesis(Synthesis),
    ReportIdea(Idea),
    ReportRank(Rank),
    Done(Done),
    Proc(ProcAct),
    Define(DefineAct),
    Env(EnvAct),
    Gate(GateAct),
    Send(SendAct),
    Watch(WatchAct),
    Council(Box<CouncilAct>),
    Assemble(AssembleAct),
    Work(WorkAct),
    Answer(AnswerAct),
    /// A plan apart from the task list, or a brief to approve: old conversations still call it, and
    /// the chats of an older host still show it.
    #[serde(
        rename = "loop",
        alias = "resume_loop",
        alias = "stop_loop",
        alias = "mission"
    )]
    Gone(serde_json::Value),
    ReportStep(StepReport),
    AskLead(AskLeadAct),
    Track(Edit),
    Name(NameAct),
    Title(TitleAct),
    #[serde(alias = "finish")]
    FinishSession(FinishSessionAct),
    Jira(JiraAct),
    Tracker(TrackerAct),
    Forge(Box<ForgeAct>),
}

impl Act {
    pub fn name(&self) -> &'static str {
        match self {
            Act::ReportFinding(_) => "report_finding",
            Act::ReportVerdict(_) => "report_verdict",
            Act::ReportGroup(_) => "report_group",
            Act::ReportOutcome(_) => "report_outcome",
            Act::ReportSynthesis(_) => "report_synthesis",
            Act::ReportIdea(_) => "report_idea",
            Act::ReportRank(_) => "report_rank",
            Act::Done(_) => "done",
            Act::Proc(_) => "proc",
            Act::Define(_) => "define",
            Act::Env(_) => "env",
            Act::Gate(_) => "gate",
            Act::Send(_) => "send",
            Act::Watch(_) => "watch",
            Act::Council(_) => "council",
            Act::Assemble(_) => "assemble",
            Act::Work(_) => "work",
            Act::Answer(_) => "answer",
            Act::Gone(_) => "loop",
            Act::ReportStep(_) => "report_step",
            Act::AskLead(_) => "ask_lead",
            Act::Track(_) => "track",
            Act::Name(_) => "name",
            Act::Title(_) => "title",
            Act::FinishSession(_) => "finish_session",
            Act::Jira(_) => "jira",
            Act::Tracker(_) => "tracker",
            Act::Forge(_) => "forge",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub severity: Severity,
    pub class: Class,
    pub title: String,
    pub body: String,
    pub fix: Option<String>,
    pub file: String,
    pub line: u32,
    pub end_line: Option<u32>,
    pub quote: String,
    pub lenses: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Critical,
    Major,
    Minor,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Correctness,
    Security,
    Performance,
    Design,
    Docs,
    Tests,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verdict {
    pub finding: String,
    pub verdict: Judged,
    pub quote: String,
    pub body: Option<String>,
    /// The `id` of the earlier finding its brief shows that this one is the same issue as.
    pub same_as: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Judged {
    Confirmed,
    Refined,
    Rejected,
    Immaterial,
    PreExisting,
}

/// Findings that are one problem, the best-described first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub ids: Vec<String>,
}

/// A triage's outcome: an argument for each of the six answers, and the one it recommends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub recommend: Answer,
    pub accept: String,
    pub decline: String,
    pub defer: String,
    pub ask_author: String,
    pub split: String,
    pub duplicate: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Accept,
    Decline,
    Defer,
    AskAuthor,
    Split,
    Duplicate,
}

impl Answer {
    pub fn text(self) -> &'static str {
        match self {
            Answer::Accept => "Accept",
            Answer::Decline => "Decline",
            Answer::Defer => "Defer",
            Answer::AskAuthor => "Ask the author",
            Answer::Split => "Split",
            Answer::Duplicate => "Duplicate",
        }
    }
}

impl Outcome {
    /// Each answer with its argument, in the order the maintainer reads them.
    pub fn answers(&self) -> [(Answer, &str); 6] {
        [
            (Answer::Accept, &self.accept),
            (Answer::Decline, &self.decline),
            (Answer::Defer, &self.defer),
            (Answer::AskAuthor, &self.ask_author),
            (Answer::Split, &self.split),
            (Answer::Duplicate, &self.duplicate),
        ]
    }

    pub fn check(&self) -> Result<(), String> {
        match self.answers().iter().find(|(_, a)| a.trim().is_empty()) {
            Some((a, _)) => Err(format!("{} has no argument: argue each answer.", a.text())),
            None => Ok(()),
        }
    }
}

/// A dialectic's outcome: what to do, and why, having weighed both cases and their rebuttals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Synthesis {
    pub recommendation: String,
    pub why: String,
}

impl Synthesis {
    pub fn check(&self) -> Result<(), String> {
        match self.recommendation.trim().is_empty() || self.why.trim().is_empty() {
            true => Err("Give the recommendation and why.".into()),
            false => Ok(()),
        }
    }
}

/// A brainstorm's idea.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Idea {
    pub title: String,
    pub body: String,
}

/// An idea's value and cost, each 1 to 5, and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rank {
    pub idea: String,
    pub value: u8,
    pub cost: u8,
    pub reason: String,
}

impl Rank {
    pub fn check(&self) -> Result<(), String> {
        if self.reason.trim().is_empty() {
            return Err("A rank needs its reason: say why the idea is worth its cost.".into());
        }
        match (1..=5).contains(&self.value) && (1..=5).contains(&self.cost) {
            true => Ok(()),
            false => Err("Value and cost are each 1 to 5.".into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Done {
    pub nothing_found: bool,
    pub note: Option<String>,
}

/// Starts, stops or restarts a defined process that its owner did not close to agents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcAct {
    pub op: Op,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub name: String,
}

/// Creates or changes a defined process of a repo of the session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefineAct {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub name: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// Makes, changes or deletes an environment that processes run with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvAct {
    pub name: String,
    #[serde(default)]
    pub level: EnvLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set: BTreeMap<String, Hidden>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unset: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delete: bool,
}

/// Who gets what an `env` sets: the repositories of the workspace, or one of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvLevel {
    Workspace,
    #[default]
    Repository,
}

/// A value that is read from a call and never written or printed again.
#[derive(Clone, PartialEq, Deserialize)]
pub struct Hidden(pub String);

impl Serialize for Hidden {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(REDACTED)
    }
}

impl std::fmt::Debug for Hidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(REDACTED)
    }
}

impl EnvAct {
    pub fn check(&self) -> Result<(), String> {
        let changes = !self.set.is_empty() || !self.unset.is_empty();
        match self.delete != changes {
            true => Ok(()),
            false => Err("Give variables to `set` or `unset`, or `delete` alone.".into()),
        }
    }

    /// What it does, without a value: `Set PORT in the environment dev of api`.
    pub fn says(&self, of: &str) -> String {
        let set: Vec<_> = self.set.keys().map(String::as_str).collect();
        let does = match (self.delete, set.is_empty(), self.unset.is_empty()) {
            (true, ..) => return format!("Delete the environment {} of {of}", self.name),
            (_, false, true) => format!("Set {}", set.join(", ")),
            (_, true, _) => format!("Take out {}", self.unset.join(", ")),
            _ => format!(
                "Set {} and take out {}",
                set.join(", "),
                self.unset.join(", ")
            ),
        };
        format!("{does} in the environment {} of {of}", self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GateAct {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkAct {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub brief: String,
    /// 0.11.2 and older conversations send it.
    #[serde(default, rename = "requestId", skip_serializing)]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    #[serde(default, skip_serializing_if = "AgentChoice::is_empty")]
    pub agent: AgentChoice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameAct {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskLeadAct {
    pub question: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FinishSessionAct {
    pub force: bool,
    pub goal: String,
    pub result: String,
    pub checks: String,
    pub remaining: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForgeOp {
    OpenMr,
    SetDraft,
    CloseMr,
    ReopenMr,
    Comment,
    Reply,
    Resolve,
    Unresolve,
    RetryJob,
    CancelPipeline,
    RunPipeline,
    Approve,
    Merge,
}

impl ForgeOp {
    pub fn as_str(self) -> &'static str {
        match self {
            ForgeOp::OpenMr => "open_mr",
            ForgeOp::SetDraft => "set_draft",
            ForgeOp::CloseMr => "close_mr",
            ForgeOp::ReopenMr => "reopen_mr",
            ForgeOp::Comment => "comment",
            ForgeOp::Reply => "reply",
            ForgeOp::Resolve => "resolve",
            ForgeOp::Unresolve => "unresolve",
            ForgeOp::RetryJob => "retry_job",
            ForgeOp::CancelPipeline => "cancel_pipeline",
            ForgeOp::RunPipeline => "run_pipeline",
            ForgeOp::Approve => "approve",
            ForgeOp::Merge => "merge",
        }
    }
}

/// Performs a GitLab or GitHub action through Detached's configured forge account.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgeAct {
    pub op: ForgeOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mr: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub ref_: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variables: Option<BTreeMap<String, String>>,
}

/// A chat's answer to a permission ask of a worker it started.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerAct {
    pub ask: String,
    pub allow: bool,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TitleAct {
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Start,
    Stop,
    Restart,
}

/// A message to a session of the sender's group, or a reply to one it got.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendAct {
    pub to: String,
    pub text: String,
    pub reply_to: Option<String>,
}

/// One message to the watcher when a running process is ready, or when a pipeline of the repo's
/// branch ends: `pipeline`'s, else the newest; or `stop` to cancel an active watch by id.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchAct {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<String>,
}

/// Starts a Council over a subject, as the person's setting lets agents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "RawCouncilAct")]
pub struct CouncilAct {
    pub mode: String,
    pub over: CouncilOver,
    /// The repo's path; the asking session's when left out.
    pub repo: Option<String>,
    /// The decision the run informs; refused when missing.
    pub intent: Option<String>,
    /// What to look for; refused when missing.
    pub focus: Option<String>,
    pub criteria: Option<String>,
    pub paths: Vec<String>,
    /// Standard when left out.
    pub depth: Option<crate::council::mode::Depth>,
    pub lenses: Vec<String>,
    /// Who takes part, for all and by role; the mode's when left out.
    #[serde(flatten)]
    pub who: crate::council::seats::Choice,
}

// serde cannot combine deny_unknown_fields with flatten.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCouncilAct {
    mode: String,
    over: CouncilOver,
    repo: Option<String>,
    intent: Option<String>,
    focus: Option<String>,
    criteria: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
    depth: Option<crate::council::mode::Depth>,
    #[serde(default)]
    lenses: Vec<String>,
    #[serde(default)]
    agent: AgentChoice,
    #[serde(default)]
    agents: BTreeMap<String, AgentChoice>,
    /// Older agents and chats still name one.
    #[serde(default, rename = "budget")]
    _budget: serde::de::IgnoredAny,
}

impl From<RawCouncilAct> for CouncilAct {
    fn from(r: RawCouncilAct) -> Self {
        Self {
            mode: r.mode,
            over: r.over,
            repo: r.repo,
            intent: r.intent,
            focus: r.focus,
            criteria: r.criteria,
            paths: r.paths,
            depth: r.depth,
            lenses: r.lenses,
            who: crate::council::seats::Choice {
                all: r.agent,
                each: r.agents,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CouncilOver {
    /// A local branch against `base` (main when left out).
    Branch {
        branch: String,
        base: Option<String>,
    },
    Mr(u64),
    Issue(u64),
    /// A document's path in the repo's current branch.
    Document(String),
    Question(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssembleAct {
    pub branch: Option<String>,
    pub repos: Vec<AssembleRepo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssembleRepo {
    pub repo: String,
    pub branch: Option<String>,
    pub base: Option<String>,
}

pub type TrackerAct = JiraAct;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum JiraAct {
    Transition {
        key: String,
        to: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracker: Option<String>,
    },
    Comment {
        key: String,
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracker: Option<String>,
    },
    Assign {
        key: String,
        #[serde(alias = "to")]
        assignee: crate::jira::Assignee,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracker: Option<String>,
    },
    Create {
        project: String,
        #[serde(rename = "type")]
        issue_type: String,
        summary: String,
        #[serde(default)]
        description: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracker: Option<String>,
    },
}
