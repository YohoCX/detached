//! The host's tools as an MCP server: `detached_read` and `detached_act`, a JSON-RPC message in and
//! its answer out, whatever carries them.

pub mod http;

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::backend::{AgentChoice, Tools};
use crate::run_record::Scope;
use crate::sessions::plan_loop::{Plan, StepReport};
use crate::sessions::tasks::Edit;

pub const READ: &str = "detached_read";
pub const ACT: &str = "detached_act";
pub const TOOL: &str = "detached_tool";
pub const DIRECT_TOOL_BUDGET: usize = 12;
const SEARCH_LIMIT: usize = 8;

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
    Gate(GateAct),
    Send(SendAct),
    Watch(WatchAct),
    Council(Box<CouncilAct>),
    Assemble(AssembleAct),
    Work(WorkAct),
    Loop(Plan),
    ResumeLoop(ResumeLoop),
    StopLoop(StopLoop),
    ReportStep(StepReport),
    Track(Edit),
    Name(NameAct),
    Title(TitleAct),
    Mission(crate::sessions::mission::Proposal),
    Finish(FinishAct),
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
            Act::Gate(_) => "gate",
            Act::Send(_) => "send",
            Act::Watch(_) => "watch",
            Act::Council(_) => "council",
            Act::Assemble(_) => "assemble",
            Act::Work(_) => "work",
            Act::Loop(_) => "loop",
            Act::ResumeLoop(_) => "resume_loop",
            Act::StopLoop(_) => "stop_loop",
            Act::ReportStep(_) => "report_step",
            Act::Track(_) => "track",
            Act::Name(_) => "name",
            Act::Title(_) => "title",
            Act::Mission(_) => "mission",
            Act::Finish(_) => "finish",
            Act::FinishSession(_) => "finish_session",
            Act::Jira(_) => "jira",
            Act::Tracker(_) => "tracker",
            Act::Forge(_) => "forge",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
pub struct Verdict {
    pub finding: String,
    pub verdict: Judged,
    pub quote: String,
    pub body: Option<String>,
    /// The `ref` of the earlier finding its brief shows that this one is the same issue as.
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
pub struct Group {
    pub ids: Vec<String>,
}

/// A triage's outcome: an argument for each of the six answers, and the one it recommends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
pub struct Idea {
    pub title: String,
    pub body: String,
}

/// An idea's value and cost, each 1 to 5, and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
pub struct Done {
    pub nothing_found: bool,
    pub note: Option<String>,
}

/// Starts, stops or restarts a defined process, where its definition lets agents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
    #[serde(default, rename = "requestId", skip_serializing_if = "Option::is_none")]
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
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FinishAct {
    pub goal: String,
    pub result: String,
    pub checks: String,
    pub remaining: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FinishSessionAct {
    pub force: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForgeOp {
    OpenMr,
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TitleAct {
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeLoop {
    pub plan: String,
    pub hint: Option<String>,
    pub commit: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopLoop {
    pub plan: String,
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
pub struct SendAct {
    pub to: String,
    pub text: String,
    pub reply_to: Option<String>,
}

/// One message to the watcher when a running process is ready, or when a pipeline of the repo's
/// branch ends: `pipeline`'s, else the newest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WatchAct {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub process: Option<String>,
    pub pipeline: Option<String>,
}

/// Starts a Council over a subject, as the person's setting lets agents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CouncilAct {
    pub mode: String,
    pub over: CouncilOver,
    /// The repo's path; the asking session's when left out.
    pub repo: Option<String>,
    /// Tokens after which the run pauses and asks.
    pub budget: Option<u64>,
    /// The decision the run informs; refused when missing.
    pub intent: Option<String>,
    /// What to look for; refused when missing.
    pub focus: Option<String>,
    pub criteria: Option<String>,
    #[serde(default)]
    pub paths: Vec<String>,
    /// Standard when left out.
    pub depth: Option<crate::council::mode::Depth>,
    #[serde(default)]
    pub lenses: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
pub struct AssembleAct {
    pub branch: Option<String>,
    pub repos: Vec<AssembleRepo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
    },
    Comment {
        key: String,
        body: String,
    },
    Assign {
        key: String,
        #[serde(alias = "to")]
        assignee: crate::jira::Assignee,
    },
    Create {
        project: String,
        #[serde(rename = "type")]
        issue_type: String,
        summary: String,
        #[serde(default)]
        description: String,
    },
}

/// Whom the tools serve, which decides the actions they advertise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Role {
    Chat,
    /// A chat of a named session: it also starts workers and plan loops.
    Session,
    /// The session's own chat, which conducts its mission.
    Mission,
    /// A worker or draft chat: no `define`, `council`, `tracker`, `jira` or `forge`.
    Worker,
    /// A plan step's worker: `proc` and `report_step` alone.
    Step,
    /// A Council participant or untrusted role: reports alone.
    Participant,
}

/// A plugin MCP tool advertised through `detached-host` as `<prefix>__<tool.name>`.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginTool {
    pub plugin: String,
    pub prefix: String,
    pub exposure: crate::plugins::Exposure,
    pub tool: crate::plugins::mcp::ToolInfo,
}

/// Plugin MCP bridge for `detached-host`: lists enabled plugin tools and dispatches calls.
pub trait PluginHost: Send + Sync + 'static {
    fn list(&self) -> Vec<PluginTool>;
    fn list_cached(&self) -> Vec<PluginTool> {
        self.list()
    }
    fn call(&self, prefix: &str, tool: &str, arguments: Value) -> Result<Value, String>;
}

/// The server: `answer` takes each tool call, and its error goes back to the agent as the call's.
pub fn server(answer: impl Fn(Call) -> Result<Value, String> + Send + Sync + 'static) -> Tools {
    server_as(Role::Chat, answer)
}

pub fn server_as(
    role: Role,
    answer: impl Fn(Call) -> Result<Value, String> + Send + Sync + 'static,
) -> Tools {
    server_with(role, None, answer)
}

pub fn server_with(
    role: Role,
    plugins: Option<Arc<dyn PluginHost>>,
    answer: impl Fn(Call) -> Result<Value, String> + Send + Sync + 'static,
) -> Tools {
    let step = role == Role::Step;
    let allow_plugins = role != Role::Participant;
    Arc::new(move |m: Value| {
        let p = &m["params"];
        let result = match m["method"].as_str().unwrap_or_default() {
            "initialize" => {
                let caps = if step {
                    json!({"tools": {}})
                } else {
                    json!({"tools": {}, "prompts": {}})
                };
                json!({"protocolVersion": p["protocolVersion"],
                    "capabilities": caps,
                    "serverInfo": {"name": "detached-host", "version": env!("CARGO_PKG_VERSION")}})
            }
            "tools/list" => {
                let mut listed = tools(role);
                if allow_plugins
                    && let Some(plugins) = &plugins
                    && let Some(arr) = listed["tools"].as_array_mut()
                {
                    let (direct, brokered) = partition(plugins.list());
                    for pt in direct {
                        arr.push(direct_tool(&pt));
                    }
                    if !brokered.is_empty() {
                        arr.push(broker_tool(&brokered));
                    }
                }
                listed
            }
            "prompts/list" if !step => match prompts_list(&answer) {
                Ok(v) => v,
                Err((code, message)) => {
                    return json!({"jsonrpc": "2.0", "id": m["id"],
                        "error": {"code": code, "message": message}});
                }
            },
            "prompts/get" if !step => match prompts_get(&answer, p) {
                Ok(v) => v,
                Err((code, message)) => {
                    return json!({"jsonrpc": "2.0", "id": m["id"],
                        "error": {"code": code, "message": message}});
                }
            },
            "tools/call" => {
                let (name, args) = (p["name"].as_str().unwrap_or_default(), &p["arguments"]);
                if allow_plugins
                    && name == TOOL
                    && let Some(plugins) = &plugins
                {
                    handle_broker(plugins.as_ref(), args)
                } else if allow_plugins
                    && name != READ
                    && name != ACT
                    && let Some(plugins) = &plugins
                    && let Some((prefix, tool_name)) = name.split_once("__")
                {
                    call_plugin(plugins.as_ref(), prefix, tool_name, args)
                } else {
                    let call = match name {
                        READ if !step => args["query"]
                            .as_str()
                            .map(|q| Call::Read(q.into()))
                            .ok_or_else(|| "detached_read takes a `query` string".to_string()),
                        ACT => serde_json::from_value(args.clone())
                            .map(Call::Act)
                            .map_err(|e| format!("detached_act: {e}")),
                        _ => Err(format!("No tool {name}")),
                    };
                    let (text, error) = match call.and_then(|call| {
                        if step && !matches!(call, Call::Act(Act::Proc(_) | Act::ReportStep(_))) {
                            return Err("A plan step can only call proc or report_step.".into());
                        }
                        if matches!(role, Role::Participant | Role::Worker)
                            && matches!(
                                call,
                                Call::Act(Act::Jira(_) | Act::Tracker(_) | Act::Forge(_))
                            )
                        {
                            return Err(format!(
                                "This session cannot {}.",
                                match call {
                                    Call::Act(a) => a.name(),
                                    _ => "act",
                                }
                            ));
                        }
                        answer(call)
                    }) {
                        Ok(Value::String(s)) => (s, false),
                        Ok(v) => (v.to_string(), false),
                        Err(e) => (e, true),
                    };
                    json!({"content": [{"type": "text", "text": text}], "isError": error})
                }
            }
            _ if m.get("id").is_none() => json!({}),
            "ping" => json!({}),
            method => {
                return json!({"jsonrpc": "2.0", "id": m["id"],
                    "error": {"code": -32601, "message": format!("No method {method}")}});
            }
        };
        let id = m.get("id").cloned().unwrap_or(json!(0));
        json!({"jsonrpc": "2.0", "id": id, "result": result})
    })
}

fn skills_array(out: &Value) -> Result<Option<&[Value]>, (i32, String)> {
    if let Some(list) = out["data"]["skills"].as_array() {
        return Ok(Some(list.as_slice()));
    }
    if let Some(msg) = out["errors"][0]["message"].as_str() {
        return Err((-32603, msg.to_string()));
    }
    Ok(None)
}

fn prompts_list(answer: &impl Fn(Call) -> Result<Value, String>) -> Result<Value, (i32, String)> {
    let out =
        answer(Call::Read("{ skills { name description } }".into())).map_err(|e| (-32603, e))?;
    let prompts: Vec<Value> = skills_array(&out)?
        .unwrap_or(&[])
        .iter()
        .filter_map(|s| {
            let name = s["name"].as_str()?;
            let mut item = serde_json::Map::new();
            item.insert("name".into(), json!(name));
            if let Some(desc) = s["description"].as_str() {
                item.insert("description".into(), json!(desc));
            }
            Some(Value::Object(item))
        })
        .collect();
    Ok(json!({"prompts": prompts}))
}

fn prompts_get(
    answer: &impl Fn(Call) -> Result<Value, String>,
    params: &Value,
) -> Result<Value, (i32, String)> {
    let name = params["name"]
        .as_str()
        .filter(|n| !n.is_empty())
        .ok_or_else(|| (-32602, "prompts/get needs a prompt `name`".to_string()))?;
    let query = format!(
        "{{ skills(name: {}) {{ name description body }} }}",
        json!(name)
    );
    let out = answer(Call::Read(query)).map_err(|e| (-32603, e))?;
    let skill = skills_array(&out)?
        .and_then(|list| list.first())
        .ok_or_else(|| (-32602, format!("No prompt {name}")))?;
    let body = skill["body"].as_str().ok_or_else(|| {
        let err = out["errors"][0]["message"]
            .as_str()
            .unwrap_or("Skill body could not be read");
        (-32603, err.to_string())
    })?;
    let mut res = serde_json::Map::new();
    if let Some(desc) = skill["description"].as_str() {
        res.insert("description".into(), json!(desc));
    }
    res.insert(
        "messages".into(),
        json!([{"role": "user", "content": {"type": "text", "text": body}}]),
    );
    Ok(Value::Object(res))
}

fn partition(tools: Vec<PluginTool>) -> (Vec<PluginTool>, Vec<PluginTool>) {
    let mut direct = Vec::new();
    let mut brokered = Vec::new();
    for pt in tools {
        if pt.exposure == crate::plugins::Exposure::Direct && direct.len() < DIRECT_TOOL_BUDGET {
            direct.push(pt);
        } else {
            brokered.push(pt);
        }
    }
    (direct, brokered)
}

fn direct_tool(pt: &PluginTool) -> Value {
    json!({
        "name": format!("{}__{}", pt.prefix, pt.tool.name),
        "description": pt.tool.description,
        "inputSchema": pt.tool.input_schema,
        "annotations": {
            "readOnlyHint": pt.tool.read_only,
            "destructiveHint": pt.tool.always_confirm,
        },
    })
}

fn broker_tool(brokered: &[PluginTool]) -> Value {
    let mut plugins: Vec<&str> = Vec::new();
    for pt in brokered {
        if !plugins.contains(&pt.plugin.as_str()) {
            plugins.push(&pt.plugin);
        }
    }
    let summary = match plugins.len() {
        ..=SEARCH_LIMIT => plugins.join(", "),
        n => format!(
            "{}, +{} more",
            plugins[..SEARCH_LIMIT].join(", "),
            n - SEARCH_LIMIT
        ),
    };
    let description = format!(
        "Search and call {} deferred plugin tool(s) ({summary}). \
         Call with {{\"op\": \"search\", \"query\": \"...\"}} (optional \"plugin\") for up to \
         {SEARCH_LIMIT} matching tool definitions with inputSchema, then \
         {{\"op\": \"call\", \"tool\": \"<prefix>__<name>\", \"arguments\": {{...}}}} to run one.",
        brokered.len()
    );
    json!({
        "name": TOOL,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": {
                "op": {"type": "string", "enum": ["search", "call"], "description": "search cached deferred tools or call one"},
                "query": {"type": "string", "description": "Keywords for op=search"},
                "plugin": {"type": "string", "description": "Optional plugin id or prefix filter for op=search"},
                "tool": {"type": "string", "description": "Full <prefix>__<name> tool name for op=call"},
                "arguments": {"type": "object", "description": "Arguments for op=call"},
            },
            "required": ["op"],
        },
    })
}

fn handle_broker(plugins: &dyn PluginHost, args: &Value) -> Value {
    match args["op"].as_str() {
        Some("search") => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim();
            let plugin = args
                .get("plugin")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let (_, brokered) = partition(plugins.list_cached());
            let filtered: Vec<PluginTool> = brokered
                .into_iter()
                .filter(|pt| {
                    plugin.is_none_or(|f| {
                        pt.plugin.eq_ignore_ascii_case(f) || pt.prefix.eq_ignore_ascii_case(f)
                    })
                })
                .collect();
            let matched: Vec<PluginTool> = if query.is_empty() {
                filtered
            } else {
                let mut scored: Vec<(u32, PluginTool)> = filtered
                    .into_iter()
                    .filter_map(|pt| {
                        let score = search_score(&pt, query);
                        (score > 0).then_some((score, pt))
                    })
                    .collect();
                scored.sort_by_key(|a| std::cmp::Reverse(a.0));
                scored.into_iter().map(|(_, pt)| pt).collect()
            };
            let total = matched.len();
            let tools: Vec<Value> = matched
                .into_iter()
                .take(SEARCH_LIMIT)
                .map(|pt| {
                    json!({
                        "name": format!("{}__{}", pt.prefix, pt.tool.name),
                        "plugin": pt.plugin,
                        "description": pt.tool.description,
                        "inputSchema": pt.tool.input_schema,
                        "readOnly": pt.tool.read_only,
                    })
                })
                .collect();
            let text = json!({"tools": tools, "total": total}).to_string();
            json!({"content": [{"type": "text", "text": text}], "isError": false})
        }
        Some("call") => {
            let Some(full) = args.get("tool").and_then(Value::as_str) else {
                return tool_err("detached_tool call requires a `tool` string");
            };
            let Some((prefix, tool_name)) = full
                .split_once("__")
                .filter(|(p, t)| !p.is_empty() && !t.is_empty())
            else {
                return tool_err(format!("Invalid plugin tool name {full:?}"));
            };
            let call_args = match args.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v) if v.is_object() => v.clone(),
                Some(_) => return tool_err("detached_tool call `arguments` must be an object"),
            };
            call_plugin(plugins, prefix, tool_name, &call_args)
        }
        _ => tool_err("detached_tool `op` must be \"search\" or \"call\""),
    }
}

fn search_score(pt: &PluginTool, query: &str) -> u32 {
    let q = query.to_ascii_lowercase();
    let full = format!("{}__{}", pt.prefix, pt.tool.name).to_ascii_lowercase();
    let name = pt.tool.name.to_ascii_lowercase();
    let plugin = pt.plugin.to_ascii_lowercase();
    let prefix = pt.prefix.to_ascii_lowercase();
    let desc = pt.tool.description.to_ascii_lowercase();
    let mut score = 0u32;
    if full == q || name == q {
        score += 100;
    } else if full.contains(&q) {
        score += 40;
    } else if desc.contains(&q) {
        score += 20;
    }
    for term in q
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
    {
        if name.contains(term) {
            score += 15;
        } else if prefix.contains(term) || plugin.contains(term) {
            score += 10;
        } else if desc.contains(term) {
            score += 5;
        }
    }
    score
}

fn call_plugin(plugins: &dyn PluginHost, prefix: &str, tool: &str, args: &Value) -> Value {
    let args = if args.is_null() {
        json!({})
    } else {
        args.clone()
    };
    match plugins.call(prefix, tool, args) {
        Ok(raw) => raw,
        Err(e) => tool_err(e),
    }
}

fn tool_err(msg: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": msg.into()}], "isError": true})
}

fn tools(role: Role) -> Value {
    let s = |d: &str| json!({"type": "string", "description": d});
    let one_of = |v: &[&str]| json!({"type": "string", "enum": v});
    let object = |props: Value, required: &[&str]| json!({"type": "object", "properties": props, "required": required});
    let finding = object(
        json!({"severity": one_of(&["critical", "major", "minor"]),
            "class": one_of(&["correctness", "security", "performance", "design", "docs", "tests"]),
            "title": s("One line"), "body": s("Markdown"), "fix": s("How to fix it"),
            "file": s("Relative to the tree"), "line": {"type": "integer"},
            "end_line": {"type": "integer"}, "quote": s("The code as it is at file:line"),
            "lenses": {"type": "array", "items": {"type": "string"}}}),
        &[
            "severity", "class", "title", "body", "file", "line", "quote", "lenses",
        ],
    );
    let verdict = object(
        json!({"finding": s("The finding's id"),
            "verdict": one_of(&["confirmed", "refined", "rejected", "immaterial", "pre_existing"]),
            "quote": s("The code as it is"), "body": s("Why"),
            "same_as": s("When the brief shows earlier findings: the `ref` of the one this is the \
                same issue as; left out when it is none of them")}),
        &["finding", "verdict", "quote"],
    );
    let group = object(
        json!({"ids": {"type": "array", "items": {"type": "string"},
            "description": "The findings' ids, the best-described first"}}),
        &["ids"],
    );
    let answer = |d: &str| s(&format!("The case for {d}"));
    let outcome = object(
        json!({"recommend": one_of(&["accept", "decline", "defer", "ask_author", "split", "duplicate"]),
            "accept": answer("accepting it"), "decline": answer("declining it"),
            "defer": answer("deferring it"), "ask_author": answer("asking its author first"),
            "split": answer("splitting it"), "duplicate": answer("closing it as a duplicate, and of what")}),
        &[
            "recommend",
            "accept",
            "decline",
            "defer",
            "ask_author",
            "split",
            "duplicate",
        ],
    );
    let synthesis = object(
        json!({"recommendation": s("What to do, in a sentence or two"),
            "why": s("How both cases and their rebuttals weigh")}),
        &["recommendation", "why"],
    );
    let idea = object(
        json!({"title": s("One line"), "body": s("What it is and how it would work")}),
        &["title", "body"],
    );
    let score = |d: &str| json!({"type": "integer", "minimum": 1, "maximum": 5, "description": d});
    let rank = object(
        json!({"idea": s("The idea's id"), "value": score("1 to 5, 5 the most worth"),
            "cost": score("1 to 5, 5 the most costly"), "reason": s("Why this value and cost")}),
        &["idea", "value", "cost", "reason"],
    );
    let done = object(
        json!({"nothing_found": {"type": "boolean"}, "note": s("Your case or rebuttal, or anything to add")}),
        &["nothing_found"],
    );
    let proc = object(
        json!({"op": one_of(&["start", "stop", "restart"]),
            "repo": s("The repo's path; this session's when left out"),
            "name": s("The process's name")}),
        &["op", "name"],
    );
    if role == Role::Step {
        let report = object(
            json!({"sha": s("The full stage commit SHA"), "summary": s("What changed and what you checked")}),
            &["sha", "summary"],
        );
        let act = object(
            json!({"action": one_of(&["proc", "report_step"]), "args": {"anyOf": [proc, report]}}),
            &["action", "args"],
        );
        return json!({"tools": [{"name": ACT, "inputSchema": act,
            "description": "Manage a defined process with proc or report the step's committed SHA and summary."}]});
    }
    let send = object(
        json!({"to": s("A session's id from `group`"), "text": s("The message"),
            "reply_to": s("The id of the message this answers")}),
        &["to", "text"],
    );
    let watch = object(
        json!({"repo": s("The repo's path; this session's when left out"),
            "process": s("A running process's name"),
            "pipeline": s("A pipeline's id; the branch's newest when neither is given")}),
        &[],
    );
    let council = object(
        json!({"mode": one_of(&["review", "gate", "triage", "plan-review", "dialectic", "brainstorm"]),
            "over": {"type": "object", "description": "What the run is over, as one of: {\"branch\": {\"branch\": \"feat/x\", \
                \"base\": \"main\"}} (review, gate), {\"mr\": 7} (triage, review, gate), {\"issue\": 3} \
                (triage), {\"document\": \"PLAN.md\"} (plan-review), {\"question\": \"...\"} (dialectic, \
                brainstorm)"},
            "repo": s("The repo's path; this session's when left out"),
            "budget": {"type": "integer", "description": "Tokens after which the run pauses and asks"},
            "intent": s("The decision the run informs, e.g. \"gate before opening the MR for step 2\""),
            "focus": s("What to look for"),
            "criteria": s("Acceptance criteria to check the subject against"),
            "paths": {"type": "array", "items": {"type": "string"}, "description": "The files or folders in scope"},
            "depth": {"type": "string", "enum": ["quick", "standard", "deep"],
                "description": "quick: one finder on Sonnet at medium effort; standard (default): first two finders or given lenses at medium effort; deep: full roster at high effort; debate and triage keep all sides"},
            "lenses": {"type": "array", "items": {"type": "string"},
                "description": "Which roles sit as finders, e.g. [\"bugs\", \"docs\"]; the mode's own when left out"}}),
        &["mode", "over", "intent", "focus"],
    );
    let checkout = object(
        json!({"repo": s("The main checkout's absolute path from the workspace list"),
            "branch": s("Override the shared branch for this repo"),
            "base": s("Starting ref for a new branch; defaults to the worktree recipe or HEAD")}),
        &["repo"],
    );
    let count =
        |description: &str| json!({"type": "integer", "minimum": 0, "description": description});
    let scope = object(
        json!({"items": count("Work items"), "files": count("Files likely to change"),
            "repos": count("Repositories likely to change"), "owner_decisions": count("Decisions for the owner"),
            "fits_context": {"type": "boolean", "description": "Whether the work fits in one agent context"}}),
        &["items", "files", "repos", "owner_decisions", "fits_context"],
    );
    let assemble = object(
        json!({"branch": s("Shared branch name; defaults to the session's branch once set"),
            "repos": {"type": "array", "items": checkout,
                "description": "Repositories to add; pass [] to list the workspace's repositories"},
            "scope": scope}),
        &["repos"],
    );
    let read = object(
        json!({"query": s("A GraphQL query, such as { schema }")}),
        &["query"],
    );
    let mut read_description = String::from(
        "Reads Detached's data: its repos, their status, merge requests (with threads, pipelines \
         and paged diff), forge issues (`issue`), CI pipelines with jobs and job logs (`pipelines`), \
         tracker issues (`trackerIssue`, `trackerSearch`, `trackerProjects`, with `jiraIssue`/`jiraSearch`/`jiraProjects` aliases), \
         external docs plugins (`externalDocs`, `externalDoc`), skills, docs and defined processes with their logs, the agent sessions, \
         and this session's `inbox` and `group`. \
         Check skills for the task at hand with `{ skills(query: \"...\") { name description body files } }` \
         (or `{ skills { name source plugin description } }` to list all), and read extra files with `file(path)`. \
         Use `inboxPage` for large queues and reports. \
         A repo's `docs(query)` routes module docs by their index and searches plans and decisions \
         by text. `{ schema }` returns the schema. Recipes: `{ playbook(name: \"cookbook\") }`. \
         Queries only, without fragments, variables, directives or introspection; at most 8 deep \
         and 256 KB of result.",
    );
    if role == Role::Participant {
        let actions = [
            "report_finding",
            "report_verdict",
            "report_group",
            "report_outcome",
            "report_synthesis",
            "report_idea",
            "report_rank",
            "done",
        ];
        let args = vec![
            finding, verdict, group, outcome, synthesis, idea, rank, done,
        ];
        let act = object(
            json!({"action": one_of(&actions), "args": {"anyOf": args, "description": "The action's arguments"}}),
            &["action", "args"],
        );
        return json!({"tools": [
            {"name": READ, "inputSchema": read, "description": read_description},
            {"name": ACT, "inputSchema": act, "description": "Reports to Detached: a finding, a verdict on a finding, a group of duplicate findings or ideas, a triage's outcome, a dialectic's synthesis, an idea, an idea's rank, or `done` at the end of the work."},
        ]});
    }
    let gate = object(
        json!({"repo": s("The scoped checkout's absolute path; this session's when left out")}),
        &[],
    );
    let title = object(
        json!({"title": s("A few words, like a task title")}),
        &["title"],
    );
    if role == Role::Worker {
        let actions = ["proc", "gate", "send", "watch", "title"];
        let args = vec![proc, gate, send, watch, title];
        let act = object(
            json!({"action": one_of(&actions), "args": {"anyOf": args, "description": "The action's arguments"}}),
            &["action", "args"],
        );
        return json!({"tools": [
            {"name": READ, "inputSchema": read, "description": read_description},
            {"name": ACT, "inputSchema": act, "description": "`proc` starts, stops or restarts a defined process where its definition lets agents; `gate` runs a trusted checkout's agent-enabled `check` process and waits for its exit result and failure summary; `send` messages a session of this one's group; `watch` puts one message into this session's inbox when a process is ready or a pipeline ends; `title` titles this chat in Detached's lists."},
        ]});
    }
    let define = object(
        json!({"repo": s("The repo's path; this session's when left out"),
            "name": s("The process's name: letters, digits, '.', '_' or '-'"),
            "command": s("The shell command that runs it"),
            "folder": s("Where it runs, relative to the repo; the repo when left out"),
            "ready": s("A regex: the first line of output it matches makes the process ready"),
            "profile": s("The env profile it runs with")}),
        &["name", "command"],
    );
    let tracker = object(
        json!({"op": one_of(&["transition", "comment", "assign", "create"]),
            "key": s("Issue key, e.g. PROJ-123 (for transition, comment, assign)"),
            "to": s("Transition id, transition name or target status name, case-insensitive (for transition)"),
            "body": s("Comment body in Markdown (for comment)"),
            "assignee": one_of(&["me", "none"]),
            "project": s("Project key from trackerProjects (for create)"),
            "type": s("Issue type name from TrackerProject.issueTypes (for create)"),
            "summary": s("Issue summary (for create)"),
            "description": s("Issue description in Markdown (for create)")}),
        &["op"],
    );
    let jira = tracker.clone();
    let mut actions = vec![
        "report_finding",
        "report_verdict",
        "report_group",
        "report_outcome",
        "report_synthesis",
        "report_idea",
        "report_rank",
        "done",
        "proc",
        "define",
        "gate",
        "send",
        "watch",
        "council",
        "assemble",
        "title",
        "tracker",
        "jira",
    ];
    let mut args = vec![
        finding, verdict, group, outcome, synthesis, idea, rank, done, proc, define, gate, send,
        watch, council, assemble, title, tracker, jira,
    ];
    let mut act_description = String::from(
        "Reports to Detached: a finding, a verdict on a finding, a group of duplicate findings \
         or ideas, a triage's outcome, a dialectic's synthesis, an idea, an idea's rank, or `done` \
         at the end of the work, which every turn of a council ends with; `proc` starts, stops or \
         restarts a defined process where its definition lets agents; `define` creates a repo's \
         defined process that agents may start, or changes one that already lets them; one its \
         owner keeps from agents is refused; `gate` runs a trusted checkout's agent-enabled \
         `check` process and waits for its exit result and failure summary. Use the returned \
         `logQuery` in `detached_read` for its log. `send` messages a session of \
         this one's group; `watch` puts one message into this session's inbox when a process is \
         ready or a pipeline ends; `council` starts a Council, several agents that review a branch, \
         MR, issue or document or argue a question, as the person's setting allows: it may ask them \
         first. Give the decision it informs (`intent`) and what to look for (`focus`); `depth` \
         sizes it. A run on the same head, mode, depth and lenses is reused, and the result \
         arrives in this session's inbox when the run ends: do not poll `councils`. A \
         Council's own participants cannot. `assemble` adds repositories in managed worktrees \
         to this chat's named session after the user confirms, unless this chat is in Auto or Full \
         mode. Call it with `repos: []` to list \
         its workspace's repositories. Include the proposed work's `scope` when assembling for a mission. \
         `tracker` (alias `jira`) acts on any connected issue tracker (`transition`, `comment`, `assign`, `create`) and \
         returns the issue key and new status. \
         The user confirms `council`, `assemble`, `tracker`/`jira` and a new `define` first unless this chat is in \
         Auto or Full mode; in those modes they run at once, so use them on your own whenever they \
         serve the task, without asking first. Changing a defined process, giving one a `profile` or defining `check`, \
         and a Council blocked on unaccepted agent settings wait for the user in every mode. \
         `title` titles this chat in Detached's lists; retitle it when its work changes.",
    );
    actions.push("forge");
    let forge = object(
        json!({
            "op": one_of(&[
                "open_mr", "comment", "reply", "resolve", "unresolve",
                "retry_job", "cancel_pipeline", "run_pipeline", "approve", "merge"
            ]),
            "repo": s("The repo's path; this session's when left out"),
            "mr": {"type": "integer", "description": "Merge request number"},
            "issue": {"type": "integer", "description": "Forge issue number (for comment)"},
            "thread": s("Review thread id (for reply, resolve, unresolve)"),
            "pipeline": {"type": "integer", "description": "Pipeline id"},
            "job": {"type": "integer", "description": "Job id (for retry_job)"},
            "title": s("MR title (for open_mr)"),
            "description": s("MR description (for open_mr)"),
            "target": s("Target branch (for open_mr; repo default when left out)"),
            "draft": {"type": "boolean", "description": "Open as draft (for open_mr)"},
            "body": s("Comment or reply markdown text"),
            "ref": s("Branch or tag ref (for run_pipeline; current branch when left out)"),
            "workflow": s("GitHub workflow id or name (for run_pipeline)"),
            "variables": {"type": "object", "additionalProperties": {"type": "string"},
                "description": "Pipeline variables or workflow inputs (for run_pipeline)"}
        }),
        &["op"],
    );
    args.push(forge);
    act_description.push_str(
        " `forge` runs forge ops (`open_mr`, `comment`, `reply`, `resolve`, `unresolve`, \
         `retry_job`, `cancel_pipeline`, `run_pipeline`, `approve`, `merge`) through Detached's \
         account; `open_mr` needs the branch pushed already. Ops confirm unless Auto or Full, \
         except `approve` and `merge` which wait for the user in every mode.",
    );
    if matches!(role, Role::Session | Role::Mission) {
        actions.extend(["work", "loop", "resume_loop", "stop_loop", "finish_session"]);
        let agent = object(
            json!({"provider": one_of(&crate::adapters::PROVIDERS.map(|p| p.id)),
                "model": s("A model id of that provider"),
                "effort": s("A reasoning effort of that model")}),
            &[],
        );
        let request = s(
            "Optional mission request ID. Reuse it for retries; use a new ID for a distinct launch within the approved scope.",
        );
        let step = object(
            json!({"item": s("The change to make"), "check": s("The step's acceptance check"),
                "paths": {"type": "array", "items": {"type": "string"},
                    "description": "Expected changed paths, relative to the checkout, for doc lookup"}}),
            &["item", "check"],
        );
        let plugins_arg = json!({"type": "array", "items": {"type": "string"},
            "description": "Plugin ids this worker may use; defaults to this session's selection"});
        args.extend([
            object(
                json!({"repo": s("The session worktree's absolute path; this session's when left out"),
                    "brief": s("Goal, allowed changes, expected result and check"),
                    "agent": agent, "scope": scope, "requestId": request, "plugins": plugins_arg}),
                &["brief"],
            ),
            object(
                json!({"repo": s("The stage worktree's absolute path"), "branch": s("Its stage branch"),
                    "steps": {"type": "array", "items": step, "minItems": 1},
                    "requestId": request,
                    "budget": {"type": "integer", "minimum": 1,
                        "description": "Reported input plus output tokens after which the plan pauses for approval"},
                    "agent": agent, "plugins": plugins_arg}),
                &["repo", "branch", "steps"],
            ),
            object(
                json!({"plan": s("The loop id"), "hint": s("Optional guidance for retrying the paused step; the summary when `commit` is given"),
                    "commit": s("Full SHA of a commit that already finishes the paused step: Detached verifies it like a reported step and goes on to the next one")}),
                &["plan"],
            ),
            object(json!({"plan": s("The loop id")}), &["plan"]),
            object(
                json!({"force": {"type": "boolean",
                    "description": "Discard uncommitted, untracked or ignored files when removing worktrees; defaults to false"}}),
                &[],
            ),
        ]);
        act_description.push_str(
            " `work` launches a worker in a trusted worktree of this session under the Council \
             launch policy (Settings › Agents). Include the brief's `scope` to show Detached's \
             estimate from comparable runs. The action returns the worker's conversation id and \
             any estimate on dispatch. Read its final report through `detached_read`'s `inbox`. \
             `agent` picks the provider, model and effort of a worker or of every plan step; what \
             it leaves out comes from this chat, and another provider starts on its defaults. \
             `plugins` limits a worker or plan step to the listed plugin ids; omit it to inherit \
             this session's selection. \
             `loop` starts a sequential plan in a stage worktree and returns its plan id. Its \
             progress and any pause arrive as inbox reports. Use `resume_loop` to retry a paused \
             step with the same worker conversation, or with `commit` to accept a step that is \
             already done. `stop_loop` stops a plan of this session and frees its checkout. \
             `finish_session` removes this session's managed worktrees through Detached and \
             archives the session; never remove managed worktrees with git or shell commands. It \
             refuses if any worktree has uncommitted, untracked or ignored files unless `force: true` \
             is passed. The user confirms `work`, `loop`, `resume_loop`, `stop_loop` and clean \
             `finish_session` unless this chat is in Auto or Full mode; `finish_session` with \
             `force: true` and resuming after a trust checkpoint always wait for the user.",
        );
    }
    if role == Role::Mission {
        actions.extend(["track", "name", "mission", "finish"]);
        args.extend([
            object(
                json!({"items": {"type": "array", "items": object(
                    json!({"id": {"type": "integer", "description": "A task's id; leave out to add one"},
                        "title": s("Required for a new task"), "done": {"type": "boolean"},
                        "by": s("Who does it: a worker id or loop:<plan id>")}), &[])},
                    "remove": {"type": "array", "items": {"type": "integer"}, "description": "Ids to remove"}}),
                &[],
            ),
            object(json!({"name": s("A few words, like a task title")}), &["name"]),
            object(json!({
                "brief": object(json!({
                    "goal": s("What the owner wants"),
                    "limits": s("What may change and what is excluded"),
                    "acceptance": s("What counts as done"),
                    "verification": s("How to check it"),
                    "playbook": s("work, brainstorm, plan-review, loop, or <plugin-id>:<name>"),
                    "decisions": {"type": "array", "items": {"type": "string"}},
                    "workers": {"type": "array", "items": {"type": "object"}, "description": "The exact work arguments for each assignment"},
                    "loops": {"type": "array", "items": {"type": "object"}, "description": "The exact loop arguments for each plan"}
                }), &[]),
                "requestApproval": {"type": "boolean", "description": "Ask the owner to agree to the current brief"}
            }), &["brief"]),
            object(
                json!({"goal": s("What the session set out to do"), "result": s("What was actually done"),
                    "checks": s("The checks run and their outcomes"), "remaining": s("Work left undone")}),
                &[],
            ),
        ]);
        act_description.push_str(
            " As the mission conductor, follow detached_read's `{ playbook(name: \"conductor\") }` \
             and use the scope the owner agreed to. Auto or Full skips eligible action confirmations. \
             The owner approves the mission scope once, in every mode: record the brief and the exact `work` and `loop` arguments with `mission` and request the approval. After it, launch what it covers at once instead of proposing it and waiting; a launch that differs from it is refused. Repeating the same launch returns its original id. Use a new `requestId` only for a distinct intended launch within that scope. `track` keeps this \
             session's task checklist: add items, tick them done, name who does one (`by`: a \
             worker id or `loop:<plan id>`), remove; returns the list. Keep it current as work \
             moves. `name` names this mission once, while it is still \"New mission\"; the \
             owner's name stays. `finish` proposes ending this session: it opens the owner's Finish \
             work form filled with `goal`, `result`, `checks` and `remaining` and waits for the owner \
             in every mode. It answers `finished` once the owner confirms, or says that the owner declined or cancelled. Without a desktop to show the form it errors at once: report your summary instead.",
        );
        read_description.push_str(
            " As the mission conductor, follow \
             `{ playbook(name: \"conductor\") }`; recipes are in `{ playbook(name: \"cookbook\") }`. Answer a question directly when it only needs a reply. \
             Ask the owner only for goals, limits, acceptance or verification that the repos, tracker and docs do not answer. \
             Auto or Full skips eligible action confirmations. The owner approves the mission \
             scope once, in every mode; then act until the acceptance is met. Read the chosen playbook, for example `{ playbook(name: \"work\") }`. Pass `repo` with \
             a session checkout's path for its override, or omit it for the built-in.",
        );
    }
    let act = object(
        json!({"action": one_of(&actions), "args": {"anyOf": args, "description": "The action's arguments"}}),
        &["action", "args"],
    );
    json!({"tools": [
        {"name": READ, "inputSchema": read, "description": read_description},
        {"name": ACT, "inputSchema": act, "description": act_description},
    ]})
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    fn call(tools: &Tools, name: &str, arguments: Value) -> Value {
        let m = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}});
        tools(m)["result"].clone()
    }

    #[test]
    fn a_mission_s_read_tool_advertises_the_playbooks() {
        let description = |role| {
            let tools = server_as(role, |_| Ok(Value::Null));
            tools(json!({"id": 1, "method": "tools/list"}))["result"]["tools"][0]["description"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert!(description(Role::Mission).contains(r#"{ playbook(name: "work") }"#));
        assert!(!description(Role::Session).contains("mission conductor"));
    }

    #[test]
    fn the_cookbook_s_actions_exist_with_their_required_args() {
        let listed = tools(Role::Mission);
        let act = &listed["tools"][1]["inputSchema"]["properties"];
        let names = act["action"]["enum"].as_array().unwrap();
        let schemas = act["args"]["anyOf"].as_array().unwrap();
        let book = crate::playbooks::load("cookbook", None).unwrap();
        let guide = crate::playbooks::load("conductor", None).unwrap();
        let blocks: Vec<&str> = book
            .split("```json\n")
            .skip(1)
            .chain(guide.split("```json\n").skip(1))
            .map(|b| b.split("```").next().unwrap())
            .collect();
        assert!(blocks.len() > 10);
        for block in blocks {
            let call: Value = serde_json::from_str(block).unwrap_or_else(|e| panic!("{block}{e}"));
            let i = (names.iter().position(|n| *n == call["action"]))
                .unwrap_or_else(|| panic!("no such action: {block}"));
            for key in schemas[i]["required"].as_array().unwrap() {
                let key = key.as_str().unwrap();
                assert!(call["args"].get(key).is_some(), "{block} lacks {key}");
            }
            serde_json::from_value::<Act>(call).unwrap_or_else(|e| panic!("{block}{e}"));
        }
        let read = listed["tools"][0]["description"].as_str().unwrap();
        let act = listed["tools"][1]["description"].as_str().unwrap();
        for entry in [read, act, crate::backend::SESSION_CHAT_INSTRUCTIONS] {
            assert!(entry.contains(r#"playbook(name: "conductor")"#));
            assert!(entry.contains("Auto or Full skips eligible action confirmations"));
            assert!(entry.contains("approves the mission scope once, in every mode"));
        }
        let opening = book
            .split("## Look around")
            .next()
            .unwrap()
            .replace('\n', " ");
        assert!(opening.contains("Auto or Full skips eligible action confirmations"));
        assert!(opening.contains("approves the mission scope once, in every mode"));
    }

    #[test]
    fn assemble_lists_its_schema_and_passes_the_requested_branch_overrides() {
        let tools = server(|call| match call {
            Call::Act(act @ Act::Assemble(_)) => Ok(json!(act)),
            _ => Err("Expected assemble".into()),
        });
        let schema = tools(json!({"id": 1, "method": "tools/list"}));
        let actions = schema["result"]["tools"][1]["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert!(actions.contains(&json!("assemble")));
        let args = json!({"action": "assemble", "args": {"branch": "topic",
            "repos": [{"repo": "/api", "branch": "api/topic", "base": "origin/main"}]}});
        let answer = call(&tools, ACT, args.clone());
        assert_eq!(answer["isError"], false);
        let sent: Value =
            serde_json::from_str(answer["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(sent, args);
    }

    #[test]
    fn the_gate_action_takes_only_the_checkout_path() {
        let tools = server(|call| match call {
            Call::Act(Act::Gate(gate)) => Ok(json!(gate.repo)),
            _ => Err("Expected gate".into()),
        });
        let described = tools(json!({"id": 1, "method": "tools/list"}));
        let action = &described["result"]["tools"][1];
        let actions = action["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert!(actions.contains(&json!("gate")));
        assert!(action["description"].as_str().unwrap().contains("logQuery"));
        let args = json!({"action": "gate", "args": {"repo": "/api"}});
        assert_eq!(call(&tools, ACT, args)["content"][0]["text"], "/api");
        let omitted = json!({"action": "gate", "args": {}});
        assert_eq!(call(&tools, ACT, omitted)["isError"], false);
        let extra = json!({"action": "gate", "args": {"repo": "/api", "command": "echo replaced"}});
        assert_eq!(call(&tools, ACT, extra)["isError"], true);
    }

    #[test]
    fn work_is_advertised_to_session_chats_and_requires_a_checkout_and_brief() {
        let server = |role| {
            server_as(role, |call| match call {
                Call::Act(act @ Act::Work(_)) => Ok(json!(act)),
                _ => Err("Expected work".into()),
            })
        };
        for (role, work) in [
            (Role::Chat, false),
            (Role::Session, true),
            (Role::Mission, true),
        ] {
            let listed = server(role)(json!({"id": 1, "method": "tools/list"}));
            let tool = &listed["result"]["tools"][1];
            let actions = tool["inputSchema"]["properties"]["action"]["enum"]
                .as_array()
                .unwrap();
            assert_eq!(actions.contains(&json!("work")), work);
            assert_eq!(actions.contains(&json!("resume_loop")), work);
            assert_eq!(actions.contains(&json!("stop_loop")), work);
            let description = tool["description"].as_str().unwrap();
            assert_eq!(
                description.contains("mission conductor"),
                role == Role::Mission
            );
        }
        let tools = server(Role::Session);
        let stop =
            |args| serde_json::from_value::<Act>(json!({"action": "stop_loop", "args": args}));
        assert!(stop(json!({"plan": "p1"})).is_ok());
        assert!(stop(json!({"plan": "p1", "hint": "x"})).is_err());
        let accept =
            json!({"action": "resume_loop", "args": {"plan": "p1", "commit": "ab", "hint": "h"}});
        assert!(
            matches!(serde_json::from_value(accept), Ok(Act::ResumeLoop(r)) if r.commit.as_deref() == Some("ab"))
        );
        let args = json!({"action": "work", "args": {"repo": "/checkout", "brief": "Change it\nCheck it"}});
        let answer = call(&tools, ACT, args.clone());
        assert_eq!(answer["isError"], false);
        let got: Value =
            serde_json::from_str(answer["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(got, args);
        let missing = json!({"action": "work", "args": {"repo": "/checkout"}});
        assert_eq!(call(&tools, ACT, missing)["isError"], true);
        let default_repo = json!({"action": "work", "args": {"brief": "Change it"}});
        assert_eq!(call(&tools, ACT, default_repo)["isError"], false);
        let mut scoped = args;
        scoped["args"]["scope"] = json!({
            "items": 1, "files": 2, "repos": 1, "owner_decisions": 1, "fits_context": true
        });
        let sent = call(&tools, ACT, scoped.clone());
        let got: Value =
            serde_json::from_str(sent["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(got, scoped);
        scoped["args"]["scope"]["duration_ms"] = json!(1_000);
        assert_eq!(call(&tools, ACT, scoped)["isError"], true);
        let extra = json!({"action": "work", "args": {"repo": "/checkout", "brief": "Check it",
            "mode": "full"}});
        assert_eq!(call(&tools, ACT, extra)["isError"], true);
    }

    #[test]
    fn define_lists_its_schema_and_refuses_unknown_fields() {
        let tools = server(|call| match call {
            Call::Act(Act::Define(d)) => Ok(json!([d.name, d.folder, d.ready])),
            _ => Err("Expected define".into()),
        });
        let listed = tools(json!({"id": 1, "method": "tools/list"}));
        let act = &listed["result"]["tools"][1]["inputSchema"]["properties"];
        let names = act["action"]["enum"].as_array().unwrap();
        let i = names.iter().position(|n| n == "define").unwrap();
        assert_eq!(
            act["args"]["anyOf"][i]["required"],
            json!(["name", "command"])
        );
        let args = json!({"action": "define", "args": {"repo": "/api", "name": "dev",
            "command": "npm run dev", "ready": "listening"}});
        let answer = call(&tools, ACT, args);
        assert_eq!(answer["content"][0]["text"], r#"["dev",null,"listening"]"#);
        let omitted =
            json!({"action": "define", "args": {"name": "dev", "command": "npm run dev"}});
        assert_eq!(call(&tools, ACT, omitted)["isError"], false);
        let extra = json!({"action": "define", "args": {"repo": "/api", "name": "dev",
            "command": "npm run dev", "agents": "start"}});
        assert_eq!(call(&tools, ACT, extra)["isError"], true);
    }

    #[test]
    fn track_and_name_are_advertised_to_missions_alone() {
        for (role, mission) in [(Role::Session, false), (Role::Mission, true)] {
            let listed =
                server_as(role, |_| Ok(Value::Null))(json!({"id": 1, "method": "tools/list"}));
            let actions = &listed["result"]["tools"][1]["inputSchema"]["properties"]["action"];
            for act in ["track", "name", "finish"] {
                assert_eq!(
                    actions["enum"].as_array().unwrap().contains(&json!(act)),
                    mission
                );
            }
        }
        let tools = server_as(Role::Mission, |call| match call {
            Call::Act(act @ (Act::Track(_) | Act::Name(_) | Act::Finish(_))) => Ok(json!(act)),
            _ => Err("Expected track, name or finish".into()),
        });
        let list = call(&tools, ACT, json!({"action": "track", "args": {}}));
        let got: Value =
            serde_json::from_str(list["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(got["args"], json!({"items": [], "remove": []}));
        let tick = json!({"action": "track", "args": {"items": [{"id": 2, "done": true}]}});
        assert_eq!(call(&tools, ACT, tick)["isError"], false);
        let extra = json!({"action": "track", "args": {"items": [{"id": 2, "state": "done"}]}});
        assert_eq!(call(&tools, ACT, extra)["isError"], true);
        let name = json!({"action": "name", "args": {"name": "Faster search"}});
        assert_eq!(call(&tools, ACT, name)["isError"], false);
        let finish = json!({"action": "finish", "args": {"goal": "Ship", "remaining": "Docs"}});
        assert_eq!(call(&tools, ACT, finish)["isError"], false);
        let bad = json!({"action": "finish", "args": {"outcome": "Shipped"}});
        assert_eq!(call(&tools, ACT, bad)["isError"], true);
        assert_eq!(
            call(&tools, ACT, json!({"action": "name", "args": {}}))["isError"],
            true
        );
    }

    #[test]
    fn every_chat_may_title_itself() {
        for role in [Role::Chat, Role::Session, Role::Mission] {
            let tools = server_as(role, |call| match call {
                Call::Act(act @ Act::Title(_)) => Ok(json!(act)),
                _ => Err("Expected title".into()),
            });
            let listed = tools(json!({"id": 1, "method": "tools/list"}));
            let actions = &listed["result"]["tools"][1]["inputSchema"]["properties"]["action"];
            assert!(
                actions["enum"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("title"))
            );
            let title = json!({"action": "title", "args": {"title": "Faster search"}});
            assert_eq!(call(&tools, ACT, title)["isError"], false);
        }
    }

    #[test]
    fn only_the_step_worker_lists_the_typed_step_report() {
        let worker = server_as(Role::Step, |call| match call {
            Call::Act(Act::ReportStep(report)) => {
                report.check()?;
                Ok(json!(report))
            }
            Call::Act(Act::Proc(_)) => Ok(Value::Null),
            _ => panic!("The step server dispatched a forbidden call"),
        });
        let list = json!({"id": 1, "method": "tools/list"});
        let schema = worker(list.clone());
        let tools = schema["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], ACT);
        assert_eq!(
            tools[0]["inputSchema"]["properties"]["action"]["enum"],
            json!(["proc", "report_step"]),
        );
        let mission = server_as(Role::Mission, |_| Ok(Value::Null));
        let schema = mission(list);
        let actions = schema["result"]["tools"][1]["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert!(actions.contains(&json!("loop")) && actions.contains(&json!("resume_loop")));
        assert!(!actions.contains(&json!("report_step")));
        let mut args = json!({"action": "report_step", "args": {
            "sha": "ab".repeat(20), "summary": "Step finished"
        }});
        assert_eq!(call(&worker, ACT, args.clone())["isError"], false);
        args["args"]["sha"] = json!("HEAD");
        assert_eq!(call(&worker, ACT, args)["isError"], true);
        let proc =
            json!({"action": "proc", "args": {"op": "start", "repo": "/stage", "name": "dev"}});
        assert_eq!(call(&worker, ACT, proc)["isError"], false);
        assert_eq!(
            call(&worker, READ, json!({"query": "{ schema }"}))["isError"],
            true
        );
        let gate = json!({"action": "gate", "args": {"repo": "/stage"}});
        assert_eq!(call(&worker, ACT, gate)["isError"], true);
    }

    #[test]
    fn answers_the_handshake_lists_two_tools_and_dispatches_their_calls() {
        let got = Arc::new(Mutex::new(vec![]));
        let seen = got.clone();
        let tools = server(move |c| {
            seen.lock().unwrap().push(c.clone());
            match c {
                Call::Read(q) if q == "{ bad }" => Err("refused: bad".into()),
                Call::Read(_) => Ok(json!({"data": {"schema": "type Query"}})),
                Call::Act(_) => Ok(json!("recorded")),
            }
        });
        let init = tools(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18"}}));
        assert_eq!(init["id"], 0);
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        let note = tools(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        assert_eq!(note["result"], json!({}));
        let list = tools(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
        let names: Vec<&str> = (list["result"]["tools"].as_array().unwrap().iter())
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, [READ, ACT]);
        let read = call(&tools, READ, json!({"query": "{ schema }"}));
        assert_eq!(read["isError"], false);
        assert_eq!(
            read["content"][0]["text"],
            r#"{"data":{"schema":"type Query"}}"#
        );
        let refused = call(&tools, READ, json!({"query": "{ bad }"}));
        assert_eq!(refused["isError"], true);
        assert_eq!(refused["content"][0]["text"], "refused: bad");
        let done = json!({"action": "done", "args": {"nothing_found": true}});
        assert_eq!(call(&tools, ACT, done)["content"][0]["text"], "recorded");
        let bad = call(&tools, ACT, json!({"action": "done", "args": {}}));
        assert_eq!(bad["isError"], true);
        let said = bad["content"][0]["text"].as_str().unwrap();
        assert!(said.contains("nothing_found"), "{said}");
        let unknown = tools(json!({"jsonrpc": "2.0", "id": 9, "method": "resources/list"}));
        assert_eq!(unknown["error"]["code"], -32601);
        let finding = json!({"action": "report_finding", "args": {"severity": "major",
            "class": "correctness", "title": "t", "body": "b", "file": "a.rs", "line": 3,
            "quote": "q", "lenses": []}});
        call(&tools, ACT, finding);
        let got = got.lock().unwrap();
        assert_eq!(got[0], Call::Read("{ schema }".into()));
        assert_eq!(
            got[2],
            Call::Act(Act::Done(Done {
                nothing_found: true,
                note: None
            }))
        );
        let Call::Act(f) = &got[3] else {
            panic!("{got:?}")
        };
        assert_eq!(f.name(), "report_finding");
    }

    #[test]
    fn a_council_act_names_its_subject() {
        let act =
            |args: Value| serde_json::from_value::<Act>(json!({"action": "council", "args": args}));
        let Ok(Act::Council(c)) =
            act(json!({"mode": "review", "over": {"branch": {"branch": "feat/x"}}, "budget": 9}))
        else {
            panic!()
        };
        let over = CouncilOver::Branch {
            branch: "feat/x".into(),
            base: None,
        };
        assert_eq!(
            (c.over.clone(), c.budget, c.repo.clone()),
            (over, Some(9), None)
        );
        assert_eq!(Act::Council(c).name(), "council");
        let mr = act(json!({"mode": "triage", "over": {"mr": 7}, "repo": "/r"}));
        assert!(matches!(mr, Ok(Act::Council(c)) if c.over == CouncilOver::Mr(7)));
        assert!(act(json!({"mode": "review", "over": {"tag": "v1"}})).is_err());
        let asked = act(
            json!({"mode": "gate", "over": {"mr": 7}, "intent": "i", "focus": "f",
            "paths": ["src"], "depth": "quick", "lenses": ["bugs"]}),
        );
        let Ok(Act::Council(c)) = asked else { panic!() };
        let depth = Some(crate::council::mode::Depth::Quick);
        assert_eq!(
            (c.depth, &c.paths[..], &c.lenses[..]),
            (depth, &["src".to_string()][..], &["bugs".to_string()][..])
        );
        assert!(act(json!({"mode": "gate", "over": {"mr": 7}, "depth": "huge"})).is_err());
        let listed = tools(Role::Chat);
        let schemas = &listed["tools"][1]["inputSchema"]["properties"]["args"]["anyOf"];
        let council = (schemas.as_array().unwrap().iter())
            .find(|s| s["properties"].get("intent").is_some())
            .unwrap();
        assert_eq!(
            council["required"],
            json!(["mode", "over", "intent", "focus"])
        );
    }

    #[test]
    fn an_outcome_argues_all_six_answers() {
        let mut args = json!({"recommend": "split", "accept": "a", "decline": "d", "defer": "f",
            "ask_author": "q", "split": "s", "duplicate": "none"});
        let act = |args: &Value| {
            serde_json::from_value::<Act>(json!({"action": "report_outcome", "args": args}))
        };
        let Ok(Act::ReportOutcome(o)) = act(&args) else {
            panic!("{:?}", act(&args))
        };
        assert_eq!(o.check(), Ok(()));
        assert_eq!(o.answers()[4], (Answer::Split, "s"));
        let blank = Outcome {
            ask_author: " ".into(),
            ..o
        };
        assert!(blank.check().unwrap_err().starts_with("Ask the author"));
        args.as_object_mut().unwrap().remove("duplicate");
        assert!(act(&args).unwrap_err().to_string().contains("duplicate"));
    }

    #[test]
    fn a_rank_without_a_reason_is_refused() {
        let act = |args: Value| {
            serde_json::from_value::<Act>(json!({"action": "report_rank", "args": args}))
        };
        let Ok(Act::ReportRank(r)) =
            act(json!({"idea": "a-1", "value": 4, "cost": 2, "reason": "cheap"}))
        else {
            panic!()
        };
        assert_eq!(r.check(), Ok(()));
        let missing = act(json!({"idea": "a-1", "value": 4, "cost": 2}));
        assert!(missing.unwrap_err().to_string().contains("reason"));
        let blank = Rank {
            reason: " ".into(),
            ..r.clone()
        };
        assert!(blank.check().unwrap_err().contains("reason"));
        assert!(Rank { value: 6, ..r }.check().is_err());
        let s = Synthesis {
            recommendation: "Do it".into(),
            why: "\n".into(),
        };
        assert!(s.check().is_err());
    }

    #[test]
    fn finish_session_is_advertised_to_session_and_mission_chats_alone() {
        for (role, expected) in [
            (Role::Chat, false),
            (Role::Session, true),
            (Role::Mission, true),
            (Role::Step, false),
        ] {
            let listed =
                server_as(role, |_| Ok(Value::Null))(json!({"id": 1, "method": "tools/list"}));
            let tools = listed["result"]["tools"].as_array().unwrap();
            let act_tool = tools.iter().find(|t| t["name"] == ACT).unwrap();
            let actions = act_tool["inputSchema"]["properties"]["action"]["enum"]
                .as_array()
                .unwrap();
            assert_eq!(actions.contains(&json!("finish_session")), expected);
        }
        let tools = server_as(Role::Session, |call| match call {
            Call::Act(Act::FinishSession(a)) => Ok(json!({"force": a.force})),
            _ => Err("Expected finish_session".into()),
        });
        let clean = call(&tools, ACT, json!({"action": "finish_session", "args": {}}));
        assert_eq!(clean["isError"], false);
        assert_eq!(clean["content"][0]["text"], r#"{"force":false}"#);
        let forced = call(
            &tools,
            ACT,
            json!({"action": "finish_session", "args": {"force": true}}),
        );
        assert_eq!(forced["isError"], false);
        assert_eq!(forced["content"][0]["text"], r#"{"force":true}"#);
        let bad = call(
            &tools,
            ACT,
            json!({"action": "finish_session", "args": {"deleteBranch": true}}),
        );
        assert_eq!(bad["isError"], true);
    }

    #[test]
    fn jira_action_is_listed_for_chats_and_hidden_from_council_participants() {
        for (role, expected) in [
            (Role::Chat, true),
            (Role::Session, true),
            (Role::Mission, true),
            (Role::Worker, false),
            (Role::Participant, false),
            (Role::Step, false),
        ] {
            let listed =
                server_as(role, |_| Ok(Value::Null))(json!({"id": 1, "method": "tools/list"}));
            let tools = listed["result"]["tools"].as_array().unwrap();
            let act_tool = tools.iter().find(|t| t["name"] == ACT).unwrap();
            let actions = act_tool["inputSchema"]["properties"]["action"]["enum"]
                .as_array()
                .unwrap();
            assert_eq!(actions.contains(&json!("jira")), expected, "{role:?}");
            assert_eq!(actions.contains(&json!("tracker")), expected, "{role:?}");
        }
        let participant = server_as(Role::Participant, |_| Ok(Value::Null));
        let refused = call(
            &participant,
            ACT,
            json!({"action": "jira", "args": {"op": "transition", "key": "DET-1", "to": "Done"}}),
        );
        assert_eq!(refused["isError"], true);
        let refused_tracker = call(
            &participant,
            ACT,
            json!({"action": "tracker", "args": {"op": "transition", "key": "ENG-1", "to": "Done"}}),
        );
        assert_eq!(refused_tracker["isError"], true);

        let chat = server_as(Role::Chat, |call| match call {
            Call::Act(act @ (Act::Jira(_) | Act::Tracker(_))) => Ok(json!(act)),
            _ => Err("Expected tracker or jira".into()),
        });
        for action in ["jira", "tracker"] {
            for args in [
                json!({"op": "transition", "key": "DET-101", "to": "In Review"}),
                json!({"op": "comment", "key": "DET-101", "body": "Opened MR !1"}),
                json!({"op": "assign", "key": "DET-101", "assignee": "me"}),
                json!({"op": "assign", "key": "DET-101", "assignee": "none"}),
                json!({"op": "create", "project": "DET", "type": "Bug", "summary": "Fix it"}),
                json!({"op": "create", "project": "DET", "type": "Bug", "summary": "Fix it", "description": "Steps"}),
            ] {
                let res = call(&chat, ACT, json!({"action": action, "args": args}));
                assert_eq!(res["isError"], false, "{action}: {res}");
            }
        }
        let unknown = call(
            &chat,
            ACT,
            json!({"action": "jira", "args": {"op": "comment", "key": "DET-101", "body": "x", "extra": 1}}),
        );
        assert_eq!(unknown["isError"], true);
    }

    #[test]
    fn prompts_list_and_get_expose_skills_and_read_description_mentions_skills() {
        let server = server(|call| match call {
            Call::Read(q) if q.contains("name: \"find-docs\"") => Ok(json!({
                "data": {"skills": [{"name": "find-docs", "description": "Search docs", "body": "Search Outline first."}]}
            })),
            Call::Read(q) if q.contains("name: \"missing\"") => Ok(json!({"data": {"skills": []}})),
            Call::Read(q) if q.contains("skills") => Ok(json!({
                "data": {"skills": [{"name": "find-docs", "description": "Search docs"}]}
            })),
            _ => Err("unexpected".into()),
        });
        let init = server(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18"}}));
        assert_eq!(init["result"]["capabilities"]["prompts"], json!({}));
        let listed_tools = server(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
        let read_desc = listed_tools["result"]["tools"][0]["description"]
            .as_str()
            .unwrap();
        assert!(read_desc.contains("skills(query:"), "{read_desc}");

        let list = server(json!({"jsonrpc": "2.0", "id": 3, "method": "prompts/list"}));
        assert_eq!(
            list["result"]["prompts"],
            json!([{"name": "find-docs", "description": "Search docs"}])
        );

        let got = server(json!({"jsonrpc": "2.0", "id": 4, "method": "prompts/get",
            "params": {"name": "find-docs"}}));
        assert_eq!(got["result"]["description"], "Search docs");
        assert_eq!(
            got["result"]["messages"],
            json!([{"role": "user", "content": {"type": "text", "text": "Search Outline first."}}])
        );

        let missing = server(json!({"jsonrpc": "2.0", "id": 5, "method": "prompts/get",
            "params": {"name": "missing"}}));
        assert_eq!(missing["error"]["code"], -32602);

        let step = server_as(Role::Step, |_| Ok(Value::Null));
        let step_init = step(json!({"jsonrpc": "2.0", "id": 6, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18"}}));
        assert!(step_init["result"]["capabilities"].get("prompts").is_none());
        let step_prompts = step(json!({"jsonrpc": "2.0", "id": 7, "method": "prompts/list"}));
        assert_eq!(step_prompts["error"]["code"], -32601);

        let failing = super::server(|_| {
            Ok(json!({
                "data": {"skills": null},
                "errors": [{"message": "skills did not load in time"}]
            }))
        });
        let list_err = failing(json!({"jsonrpc": "2.0", "id": 8, "method": "prompts/list"}));
        assert_eq!(list_err["error"]["code"], -32603);
        assert_eq!(list_err["error"]["message"], "skills did not load in time");
        let get_err = failing(json!({"jsonrpc": "2.0", "id": 9, "method": "prompts/get",
            "params": {"name": "find-docs"}}));
        assert_eq!(get_err["error"]["code"], -32603);
        assert_eq!(get_err["error"]["message"], "skills did not load in time");
    }

    #[test]
    fn forge_is_advertised_to_chats_and_withheld_from_participants_and_steps() {
        for (role, expected) in [
            (Role::Chat, true),
            (Role::Session, true),
            (Role::Mission, true),
            (Role::Worker, false),
            (Role::Participant, false),
            (Role::Step, false),
        ] {
            let listed =
                server_as(role, |_| Ok(Value::Null))(json!({"id": 1, "method": "tools/list"}));
            let tools = listed["result"]["tools"].as_array().unwrap();
            let act_tool = tools.iter().find(|t| t["name"] == ACT).unwrap();
            let actions = act_tool["inputSchema"]["properties"]["action"]["enum"]
                .as_array()
                .unwrap();
            assert_eq!(actions.contains(&json!("forge")), expected, "role {role:?}");
            assert_eq!(
                act_tool["description"]
                    .as_str()
                    .unwrap()
                    .contains("`forge`"),
                expected,
                "description for {role:?}"
            );
        }
        let participant = server_as(Role::Participant, |_| Ok(Value::Null));
        let reply = json!({"action": "forge", "args": {"op": "reply", "mr": 1, "thread": "t1", "body": "ok"}});
        assert_eq!(call(&participant, ACT, reply.clone())["isError"], true);

        let chat = server_as(Role::Chat, |c| match c {
            Call::Act(Act::Forge(f)) => Ok(json!(f)),
            _ => Err("Expected forge".into()),
        });
        assert_eq!(call(&chat, ACT, reply)["isError"], false);
        let extra = json!({"action": "forge", "args": {"op": "merge", "mr": 1, "delete_source_branch": true}});
        assert_eq!(call(&chat, ACT, extra)["isError"], true);
    }

    #[test]
    fn broker_enforces_direct_budget_searches_cached_and_dispatches_calls() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use crate::plugins::Exposure;
        use crate::plugins::mcp::ToolInfo;

        struct MockPlugins {
            tools: Vec<PluginTool>,
            live_lists: AtomicUsize,
            called: Mutex<Vec<(String, String, Value)>>,
        }

        impl PluginHost for MockPlugins {
            fn list(&self) -> Vec<PluginTool> {
                self.live_lists.fetch_add(1, Ordering::SeqCst);
                self.tools.clone()
            }

            fn list_cached(&self) -> Vec<PluginTool> {
                self.tools.clone()
            }

            fn call(&self, prefix: &str, tool: &str, arguments: Value) -> Result<Value, String> {
                self.called
                    .lock()
                    .unwrap()
                    .push((prefix.into(), tool.into(), arguments.clone()));
                Ok(json!({
                    "content": [{"type": "text", "text": format!("{prefix}:{tool}:{arguments}")}],
                    "isError": false,
                }))
            }
        }

        let make = |plugin: &str, prefix: &str, exposure: Exposure, name: &str, read_only: bool| {
            PluginTool {
                plugin: plugin.into(),
                prefix: prefix.into(),
                exposure,
                tool: ToolInfo {
                    name: name.into(),
                    description: format!("Run {name} in {plugin}"),
                    input_schema: json!({"type": "object", "properties": {"id": {"type": "string"}}}),
                    read_only,
                    always_confirm: false,
                },
            }
        };

        // 12 direct tools: all direct, no detached_tool.
        let twelve: Vec<_> = (1..=12)
            .map(|i| make("alpha", "alpha", Exposure::Direct, &format!("t{i}"), true))
            .collect();
        let host = Arc::new(MockPlugins {
            tools: twelve.clone(),
            live_lists: AtomicUsize::new(0),
            called: Mutex::new(vec![]),
        });
        let srv = server_with(Role::Chat, Some(host), |_| Ok(Value::Null));
        let listed = srv(json!({"id": 1, "method": "tools/list"}));
        let names: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names.len(), 2 + 12);
        assert!(!names.contains(&TOOL));

        // 13th direct tool + 9 search-only tools: 12 direct + detached_tool; search caps at 8 and never calls live list().
        let mut many = twelve;
        many.push(make("alpha", "alpha", Exposure::Direct, "t13_write", false));
        for i in 1..=9 {
            many.push(make(
                "sentry",
                "sn",
                Exposure::Search,
                &format!("issue_{i}"),
                true,
            ));
        }
        let host = Arc::new(MockPlugins {
            tools: many,
            live_lists: AtomicUsize::new(0),
            called: Mutex::new(vec![]),
        });
        let srv = server_with(Role::Chat, Some(host.clone()), |_| Ok(Value::Null));
        let listed = srv(json!({"id": 1, "method": "tools/list"}));
        let names: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names.len(), 2 + 12 + 1);
        assert!(names.contains(&"alpha__t12"));
        assert!(!names.contains(&"alpha__t13_write"));
        assert!(!names.contains(&"sn__issue_1"));
        assert!(names.contains(&TOOL));
        assert_eq!(host.live_lists.load(Ordering::SeqCst), 1);

        let search_13 = call(&srv, TOOL, json!({"op": "search", "query": "t13_write"}));
        assert_eq!(search_13["isError"], false);
        assert_eq!(
            host.live_lists.load(Ordering::SeqCst),
            1,
            "search must read cached tools without live list()"
        );
        let found: Value =
            serde_json::from_str(search_13["content"][0]["text"].as_str().unwrap()).unwrap();
        let found_tools = found["tools"].as_array().unwrap();
        assert_eq!(found_tools.len(), 1);
        assert_eq!(found_tools[0]["name"], "alpha__t13_write");
        assert_eq!(found_tools[0]["readOnly"], false);
        assert_eq!(
            found_tools[0]["inputSchema"]["properties"]["id"]["type"],
            "string"
        );

        let search_sentry = call(
            &srv,
            TOOL,
            json!({"op": "search", "query": "issue", "plugin": "sentry"}),
        );
        let found_sentry: Value =
            serde_json::from_str(search_sentry["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(found_sentry["total"], 9);
        assert_eq!(found_sentry["tools"].as_array().unwrap().len(), 8);

        let ran = call(
            &srv,
            TOOL,
            json!({"op": "call", "tool": "alpha__t13_write", "arguments": {"id": "42"}}),
        );
        assert_eq!(ran["isError"], false);
        assert_eq!(
            host.called.lock().unwrap().as_slice(),
            &[(
                "alpha".to_string(),
                "t13_write".to_string(),
                json!({"id": "42"})
            )]
        );
    }

    #[test]
    fn work_and_loop_accept_optional_plugins() {
        let work: Act = serde_json::from_value(json!({
            "action": "work",
            "args": {"brief": "Do it", "plugins": ["outline", "sentry"]}
        }))
        .unwrap();
        let Act::Work(w) = work else { panic!() };
        assert_eq!(w.plugins, Some(vec!["outline".into(), "sentry".into()]));

        let plan: Act = serde_json::from_value(json!({
            "action": "loop",
            "args": {
                "repo": "/stage",
                "branch": "feat/x",
                "steps": [{"item": "Step 1", "check": "cargo test"}],
                "plugins": ["outline"]
            }
        }))
        .unwrap();
        let Act::Loop(p) = plan else { panic!() };
        assert_eq!(p.plugins, Some(vec!["outline".into()]));

        let listed = tools(Role::Session);
        let schemas = listed["tools"][1]["inputSchema"]["properties"]["args"]["anyOf"]
            .as_array()
            .unwrap();
        let names = listed["tools"][1]["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        for action in ["work", "loop"] {
            let idx = names.iter().position(|n| n == action).unwrap();
            assert!(
                schemas[idx]["properties"].get("plugins").is_some(),
                "{action} schema missing plugins"
            );
        }
    }

    #[test]
    fn step_role_exposes_scoped_plugin_tools_and_keeps_step_restrictions() {
        use crate::plugins::Exposure;
        use crate::plugins::mcp::ToolInfo;

        struct StepPlugins(Vec<PluginTool>);

        impl PluginHost for StepPlugins {
            fn list(&self) -> Vec<PluginTool> {
                self.0.clone()
            }

            fn call(&self, prefix: &str, tool: &str, arguments: Value) -> Result<Value, String> {
                Ok(json!({
                    "content": [{"type": "text", "text": format!("{prefix}:{tool}:{arguments}")}],
                    "isError": false,
                }))
            }
        }

        let plugin_tool = |plugin: &str, exposure: Exposure, name: &str| PluginTool {
            plugin: plugin.into(),
            prefix: plugin.into(),
            exposure,
            tool: ToolInfo {
                name: name.into(),
                description: format!("Run {name}"),
                input_schema: json!({"type": "object"}),
                read_only: true,
                always_confirm: false,
            },
        };
        let host = Arc::new(StepPlugins(vec![
            plugin_tool("alpha", Exposure::Direct, "read_item"),
            plugin_tool("docs", Exposure::Search, "lookup"),
        ]));
        let srv = server_with(Role::Step, Some(host), |call| match call {
            Call::Act(Act::ReportStep(r)) => Ok(json!({"sha": r.sha})),
            _ => Err("unexpected".into()),
        });

        let listed = srv(json!({"id": 1, "method": "tools/list"}));
        let names: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, [ACT, "alpha__read_item", TOOL]);

        let direct = call(&srv, "alpha__read_item", json!({"id": "1"}));
        assert_eq!(direct["isError"], false);
        assert_eq!(
            direct["content"][0]["text"],
            r#"alpha:read_item:{"id":"1"}"#
        );

        let broker_call = call(
            &srv,
            TOOL,
            json!({"op": "call", "tool": "docs__lookup", "arguments": {"q": "x"}}),
        );
        assert_eq!(broker_call["isError"], false);
        assert_eq!(
            broker_call["content"][0]["text"],
            r#"docs:lookup:{"q":"x"}"#
        );

        let blocked_read = call(&srv, READ, json!({"query": "{ version }"}));
        assert_eq!(blocked_read["isError"], true);
        let blocked_act = call(
            &srv,
            ACT,
            json!({"action": "work", "args": {"brief": "nope"}}),
        );
        assert_eq!(blocked_act["isError"], true);
        assert!(
            blocked_act["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("proc or report_step")
        );

        let step_ok = call(
            &srv,
            ACT,
            json!({"action": "report_step", "args": {"sha": "abc123", "summary": "done"}}),
        );
        assert_eq!(step_ok["isError"], false);
    }
}
